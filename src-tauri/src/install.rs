//! Installing Store games from inside Aster through Windows' own installer (AppInstallManager,
//! what the Microsoft Store and the Xbox app use), so Game Pass games install on the player's
//! subscription without either. The windows crate leaves that WinRT namespace out, so a hidden
//! PowerShell drives it and reports progress as lines on stdout.

use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// The game's id in Aster.
    pub id: String,
    /// Pending, client confirmation, downloading, installing, paused or a terminal state.
    pub state: String,
    pub percent: f32,
    /// Bytes so far and in all; 0 until Windows knows.
    pub downloaded: u64,
    pub total: u64,
    pub error: Option<String>,
}

/// This is the progress sent to a renderer, including on its first snapshot.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProgressEvent {
    #[serde(flatten)]
    pub(crate) progress: Progress,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    update: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    update_source: Option<&'static str>,
}

impl From<Progress> for ProgressEvent {
    fn from(progress: Progress) -> Self {
        Self { progress, update: false, update_source: None }
    }
}

pub(crate) const TRANSFER_BUSY: &str = "A transfer for this game is already in progress";
const NOT_INSTALLED: &str = "Windows ended the install without installing the game. The Microsoft Store may no longer offer it";

/// Whether Windows has a package of `family` registered for this user, asked three times over about 4 s:
/// the registration can land a moment after the Store says Completed.
#[cfg(windows)]
fn package_present(family: &str) -> bool {
    let script = format!("[Windows.Management.Deployment.PackageManager, Windows.Management.Deployment, ContentType = WindowsRuntime] | Out-Null\n\
        @([Windows.Management.Deployment.PackageManager]::new().FindPackagesForUser('', '{family}')).Count");
    for attempt in 0..3 {
        if attempt > 0 { std::thread::sleep(std::time::Duration::from_secs(2)); }
        let Ok(out) = powershell(&script).output() else { continue };
        match String::from_utf8_lossy(&out.stdout).trim().parse::<u32>() {
            Ok(count) if count > 0 => return true,
            Ok(_) => {}
            // Windows could not be asked: the Store's word stands, as before.
            Err(_) => return true,
        }
    }
    false
}

/// Installs Aster started or follows, by game id; finished ones drop out.
static ACTIVE: Mutex<Vec<ProgressEvent>> = Mutex::new(Vec::new());
/// The packages of each install started this run, to cancel the same ones.
static STARTED: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());

/// The packages an install was started with.
pub fn started(id: &str) -> Option<Vec<String>> {
    STARTED.lock().unwrap().iter().find(|(known, _)| known == id).map(|(_, packages)| packages.clone())
}

#[derive(Debug, serde::Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallVolume {
    id: String,
    path: String,
    free_bytes: u64,
    is_default: bool,
}

#[cfg(windows)]
const PACKAGE_VOLUMES: &str = r#"
[Windows.Management.Deployment.PackageManager, Windows.Management.Deployment, ContentType = WindowsRuntime] | Out-Null
$pm = [Windows.Management.Deployment.PackageManager]::new()
function Get-ReadyXboxDrive($volume) {
  if (-not $volume -or $volume.IsOffline -or -not $volume.IsAppxInstallSupported -or -not $volume.IsFullTrustPackageSupported) { return }
  try {
    $drive = [System.IO.DriveInfo]::new($volume.MountPoint)
    if ($drive.IsReady) { $drive }
  } catch { }
}
"#;

pub(crate) fn volumes() -> Result<Vec<InstallVolume>, String> {
    #[cfg(windows)]
    {
        let script = format!("$ErrorActionPreference = 'Stop'\n[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\n{PACKAGE_VOLUMES}{}", r#"
$default = $pm.GetDefaultPackageVolume()
$volumes = @(foreach ($volume in $pm.FindPackageVolumes()) {
  $drive = Get-ReadyXboxDrive $volume
  if ($drive) {
    [pscustomobject]@{ id = $volume.Name; path = $drive.Name; freeBytes = $drive.AvailableFreeSpace; isDefault = $volume.Name -eq $default.Name }
  }
})
ConvertTo-Json -InputObject $volumes -Compress
"#);
        let out = powershell(&script).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            return serde_json::from_slice::<Vec<InstallVolume>>(&out.stdout)
                .map(|mut volumes| {
                    volumes.sort_by(|a, b| b.is_default.cmp(&a.is_default).then_with(|| a.path.cmp(&b.path)));
                    volumes
                })
                .map_err(|_| "Couldn't read Xbox installation drives".into());
        }
    }
    Err("Couldn't read Xbox installation drives".into())
}

#[cfg(windows)]
fn volume_literal(id: Option<&str>) -> Result<String, String> {
    let Some(id) = id else { return Ok("$null".into()) };
    let guid = id.strip_prefix(r"\\?\Volume{").and_then(|value| value.trim_end_matches('\\').strip_suffix('}'));
    if !guid.is_some_and(|guid| guid.len() == 36 && guid.bytes().enumerate().all(|(i, byte)| {
        if matches!(i, 8 | 13 | 18 | 23) { byte == b'-' } else { byte.is_ascii_hexdigit() }
    })) {
        return Err("This Xbox installation drive is unavailable".into());
    }
    Ok(format!("'{id}'"))
}

/// Prints "<state> <percent> <downloaded> <total>" every moment until the install ends, or
/// "error <hresult> <message>". A bundle installs as several packages, reported as one.
/// An install already under way (from the Store, the Xbox app or an earlier run) is followed,
/// not started again.
#[cfg(windows)]
const INSTALL: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
try {
  Add-Type -AssemblyName System.Runtime.WindowsRuntime
  $asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
  function Await($op, [Type]$t) { $task = $asTask.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(-1) | Out-Null; $task.Result }
  [Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager, Windows.ApplicationModel.Store.Preview, ContentType = WindowsRuntime] | Out-Null
  [Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallOptions, Windows.ApplicationModel.Store.Preview, ContentType = WindowsRuntime] | Out-Null
  $targets = {targets}
  $packages = {packages}
  $volumeName = {volume}
  $m = [Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager]::new()
  $items = @(@($m.AppInstallItems) | Where-Object {
    ($packages -contains $_.ProductId -or $targets -contains $_.ProductId) -and
    "$($_.GetCurrentStatus().InstallState)" -notin 'Completed', 'Canceled', 'Error'
  })
  if (-not $items) {
    $options = [Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallOptions]::new()
    if ($volumeName) {
      {package_volumes}
      $volume = $pm.FindPackageVolume($volumeName)
      if (-not (Get-ReadyXboxDrive $volume)) { throw 'This Xbox installation drive is unavailable' }
      $options.TargetVolume = $volume
    }
    $list = [System.Collections.Generic.IReadOnlyList[Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallItem]]
    $items = @(foreach ($target in $targets) {
      try { Await ($m.StartProductInstallAsync($target, '', 'Aster', '', $options)) $list }
      catch {
        if ($volumeName) { throw }
        Await ($m.StartAppInstallAsync($target, '', $false, $false)) ([Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallItem])
      }
    })
  }
  if (-not $items) { 'error 0 Windows has nothing to install for this game'; exit }
  {track}
} catch {
  'error 0 {0}' -f $(if ($_.Exception.InnerException) { $_.Exception.InnerException.Message } else { $_.Exception.Message })
}
"#;

#[cfg(windows)]
const TRACK: &str = r#"
  while ($true) {
    $all = @($items | ForEach-Object { $_.GetCurrentStatus() })
    $failed = @($all | Where-Object { "$($_.InstallState)" -eq 'Error' })
    if ($failed) { 'error {0:X8} {1}' -f $failed[0].ErrorCode.HResult, $failed[0].ErrorCode.Message; exit }
    $states = @($all | ForEach-Object { "$($_.InstallState)" })
    $active = @($states | Where-Object { $_ -notin 'Completed', 'Canceled' })
    $state = if ($active -contains 'Downloading') { 'Downloading' } elseif ($active) { $active[0] } elseif ($states -contains 'Canceled') { 'Canceled' } else { 'Completed' }
    # Windows says 1 until it knows a package's size.
    $sized = @($all | Where-Object { $_.DownloadSizeInBytes -gt 1 })
    [uint64]$done = 0; [uint64]$total = 0; [double]$weighted = 0
    foreach ($s in $sized) { $done += $s.BytesDownloaded; $total += $s.DownloadSizeInBytes; $weighted += $s.PercentComplete * $s.DownloadSizeInBytes }
    $percent = if ($total) { $weighted / $total } else { ($all | Measure-Object PercentComplete -Average).Average }
    # Invariant: a Windows set to French or Russian writes 34,5.
    '{0} {1} {2} {3}' -f $state, ([double]$percent).ToString('0.0', [cultureinfo]::InvariantCulture), $done, $total
    if (-not $active) { exit }
    Start-Sleep -Milliseconds 700
  }
"#;

/// Find available updates without enabling Windows' download-on-discovery option.
#[cfg(windows)]
const SCAN_UPDATES: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
[Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager, Windows.ApplicationModel.Store.Preview, ContentType = WindowsRuntime] | Out-Null
[Windows.ApplicationModel.Store.Preview.InstallControl.AppUpdateOptions, Windows.ApplicationModel.Store.Preview, ContentType = WindowsRuntime] | Out-Null
$options = [Windows.ApplicationModel.Store.Preview.InstallControl.AppUpdateOptions]::new()
$options.AutomaticallyDownloadAndInstallUpdateIfFound = $false
$options.AllowForcedAppRestart = $false
$manager = [Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager]::new()
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
$type = [System.Collections.Generic.IReadOnlyList[Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallItem]]
$operation = $manager.SearchForAllUpdatesAsync('', 'Aster', $options)
$task = $asTask.MakeGenericMethod($type).Invoke($null, @($operation))
if (-not $task.Wait(20000)) { try { $operation.Cancel() } catch { }; exit 2 }
$task.Result | ForEach-Object { $_.PackageFamilyName }
"#;

#[cfg(windows)]
fn checked_family(family: &str) -> bool {
    let Some((name, publisher)) = family.rsplit_once('_') else { return false };
    !name.is_empty() && name.len() <= 50 && name.bytes().all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)) &&
        publisher.len() == 13 && publisher.bytes().all(|c| c.is_ascii_alphanumeric())
}

pub(crate) fn update_families() -> Result<Vec<String>, String> {
    #[cfg(windows)]
    {
        let out = powershell(SCAN_UPDATES).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).lines().map(str::trim).filter(|id| checked_family(id)).map(str::to_owned).collect());
        }
    }
    Err("Couldn't check for Xbox game updates".into())
}

#[cfg(windows)]
const UPDATE: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
try {
  Add-Type -AssemblyName System.Runtime.WindowsRuntime
  [Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager, Windows.ApplicationModel.Store.Preview, ContentType = WindowsRuntime] | Out-Null
  [Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallItem, Windows.ApplicationModel.Store.Preview, ContentType = WindowsRuntime] | Out-Null
  $asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
  $m = [Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager]::new()
  $family = '{family}'
  $items = @(@($m.AppInstallItems) | Where-Object {
    $_.PackageFamilyName -eq $family -and "$($_.GetCurrentStatus().InstallState)" -notin 'Completed', 'Canceled', 'Error'
  })
  if (-not $items) {
    $operation = $m.UpdateAppByPackageFamilyNameAsync($family)
    $task = $asTask.MakeGenericMethod([Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallItem]).Invoke($null, @($operation))
    if (-not $task.Wait(25000)) { try { $operation.Cancel() } catch { }; throw 'Windows took too long to start the Xbox update' }
    $items = @($task.Result | Where-Object { $_.PackageFamilyName -eq $family })
  }
  if (-not $items) {
    # Andrea, 10 Dec: «Gli aggiornamenti dei giochi XBOX non partono». Windows answered the update by family
    # with nothing. Ask the Store which update it has for this game, then start that one by its product.
    [Windows.ApplicationModel.Store.Preview.InstallControl.AppUpdateOptions, Windows.ApplicationModel.Store.Preview, ContentType = WindowsRuntime] | Out-Null
    $options = [Windows.ApplicationModel.Store.Preview.InstallControl.AppUpdateOptions]::new()
    $options.AutomaticallyDownloadAndInstallUpdateIfFound = $false
    $options.AllowForcedAppRestart = $false
    $list = [System.Collections.Generic.IReadOnlyList[Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallItem]]
    $search = $m.SearchForAllUpdatesAsync('', 'Aster', $options)
    $found = $asTask.MakeGenericMethod($list).Invoke($null, @($search))
    if (-not $found.Wait(25000)) { try { $search.Cancel() } catch { }; throw 'Windows took too long to start the Xbox update' }
    $pending = @($found.Result | Where-Object { $_.PackageFamilyName -eq $family })
    if (-not $pending) { throw 'This game is already up to date' }
    $options.AutomaticallyDownloadAndInstallUpdateIfFound = $true
    $operation = $m.SearchForUpdatesAsync($pending[0].ProductId, '', '', 'Aster', $options)
    $task = $asTask.MakeGenericMethod([Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallItem]).Invoke($null, @($operation))
    if (-not $task.Wait(25000)) { try { $operation.Cancel() } catch { }; throw 'Windows took too long to start the Xbox update' }
    $items = @(@($task.Result) + @(@($m.AppInstallItems) | Where-Object {
      $_.PackageFamilyName -eq $family -and "$($_.GetCurrentStatus().InstallState)" -notin 'Completed', 'Canceled', 'Error'
    }) | Where-Object { $_ -and $_.PackageFamilyName -eq $family } | Select-Object -First 1)
  }
  if (-not $items) { throw 'Windows did not start an update for this game' }
  {track}
} catch {
  'error 0 {0}' -f $(if ($_.Exception.InnerException) { $_.Exception.InnerException.Message } else { $_.Exception.Message })
}
"#;

#[cfg(windows)]
const CANCEL: &str = r#"
[Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager, Windows.ApplicationModel.Store.Preview, ContentType = WindowsRuntime] | Out-Null
$m = [Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager]::new()
$packages = {packages}
$family = {family}
$items = @(@($m.AppInstallItems) | Where-Object { ($family -and $_.PackageFamilyName -eq $family) -or $packages -contains $_.ProductId })
$items | ForEach-Object { $_.Cancel() }
$items.Count
"#;

/// Prints the product id of every install under way, whoever started it.
#[cfg(windows)]
const UNDER_WAY: &str = r#"
[Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager, Windows.ApplicationModel.Store.Preview, ContentType = WindowsRuntime] | Out-Null
$m = [Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager]::new()
@($m.AppInstallItems) | Where-Object { "$($_.GetCurrentStatus().InstallState)" -notin 'Completed', 'Canceled', 'Error' } | ForEach-Object { $_.ProductId }
"#;

#[cfg(windows)]
/// How a product sits on the account, read from each licence's own record (`ExtendedJsonData`):
/// - a licence tied to a subscription carries a `recurrenceId` (and renews itself): `Pass`;
/// - a lasting licence, bought, ends on 31 December 9999 (WinRT shows that date as empty, which
///   once made bought games look like Game Pass): `Owned`;
/// - a licence that ends without a subscription is a trial, a free weekend or a loan: not owned.
/// Inactive licences, trials and the subscription products themselves are skipped. Only when a
/// licence has no record of its own does the end date alone decide.
const LICENCE_STATE: &str = r#"
function Get-LicenceState($p) {
  if (-not $p.IsInUserCollection) { return 'False' }
  $state = 'False'
  foreach ($sku in $p.Skus) {
    if (-not $sku.IsInUserCollection -or $sku.IsTrial -or $sku.IsSubscription) { continue }
    $c = $sku.CollectionData
    if ($c -eq $null -or $c.IsTrial) { continue }
    $j = $null
    try { if ($c.ExtendedJsonData) { $j = $c.ExtendedJsonData | ConvertFrom-Json } } catch { $j = $null }
    if ($j -ne $null) {
      if ($j.status -and $j.status -ne 'Active') { continue }
      if ($j.recurrenceId) { $state = 'Pass'; continue }
      $end = [datetimeoffset]::MinValue
      if (-not $j.endDate -or ([datetimeoffset]::TryParse([string]$j.endDate, [ref]$end) -and $end.Year -ge 9000)) { return 'Owned' }
      continue
    }
    if ($c.EndDate -eq $null -or $c.EndDate.Year -ge 9000) { return 'Owned' }
    $state = 'Pass'
  }
  $state
}
"#;

/// Prints True or False, or nothing when the Store can't say.
#[cfg(windows)]
/// What the Store says about each product in `{products}`, one line each: its id, then `Owned`
/// (a lasting licence on the account: bought), `Pass` (on the account through a subscription, a
/// licence with an end date: Game Pass) or `False`. A Store that doesn't answer within its time
/// prints `Timeout`, so the question never hangs the page. Trials count as not owned.
const ON_ACCOUNT: &str = r#"
{licence_state}
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
[Windows.Services.Store.StoreContext, Windows.Services.Store, ContentType = WindowsRuntime] | Out-Null
[Windows.Services.Store.StoreProductQueryResult, Windows.Services.Store, ContentType = WindowsRuntime] | Out-Null
$op = [Windows.Services.Store.StoreContext]::GetDefault().GetStoreProductsAsync([string[]]@('Game', 'Application', 'Durable'), [string[]]{products})
$task = $asTask.MakeGenericMethod([Windows.Services.Store.StoreProductQueryResult]).Invoke($null, @($op))
if (-not $task.Wait(20000)) { 'Timeout'; return }
if ($task.Result.ExtendedError) { 'Timeout'; return }
foreach ($kv in $task.Result.Products) { "$($kv.Key) $(Get-LicenceState $kv.Value)" }
"#;

#[cfg(windows)]
/// The same question as `ON_ACCOUNT`, asked one product per query (batched answers aren't
/// reliable) inside one PowerShell: starting a PowerShell per product took minutes for a whole
/// Xbox history. The queries go out 32 at a time rather than one after the other: on a real
/// 248-title history that took 21–25 s instead of 171 s, with the same answers. Each answer is
/// written and flushed as soon as it is read (`id Owned|Pass|False`, or `id Timeout`), so the
/// caller can keep it even if Aster closes before the last one.
const ON_ACCOUNT_EACH: &str = r#"
$ids = @([Console]::In.ReadToEnd().Split([char]10, [StringSplitOptions]::RemoveEmptyEntries))
{licence_state}
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
[Windows.Services.Store.StoreContext, Windows.Services.Store, ContentType = WindowsRuntime] | Out-Null
[Windows.Services.Store.StoreProductQueryResult, Windows.Services.Store, ContentType = WindowsRuntime] | Out-Null
$context = [Windows.Services.Store.StoreContext]::GetDefault()
$generic = $asTask.MakeGenericMethod([Windows.Services.Store.StoreProductQueryResult])
for ($first = 0; $first -lt $ids.Count; $first += 32) {
  $wave = @(foreach ($id in $ids[$first..([Math]::Min($first + 32, $ids.Count) - 1)]) {
    $task = $null
    try { $task = $generic.Invoke($null, @($context.GetStoreProductsAsync([string[]]@('Game', 'Application', 'Durable'), [string[]]@($id)))) } catch { $task = $null }
    ,@($id, $task)
  })
  foreach ($pair in $wave) {
    $id = $pair[0]
    $task = $pair[1]
    $state = 'Timeout'
    try {
      if ($task -ne $null -and $task.Wait(8000) -and -not $task.Result.ExtendedError) {
        foreach ($kv in $task.Result.Products) {
          if ($kv.Key -ieq $id) {
            $state = Get-LicenceState $kv.Value
            break
          }
        }
      }
    } catch { $state = 'Timeout' }
    [Console]::Out.WriteLine("$id $state")
    [Console]::Out.Flush()
  }
}
"#;

/// Asks the Store about each product, in one PowerShell, and hands every answer to `answer` as it
/// arrives. Products the Store didn't answer in time are left out, to be asked another time.
/// Gives up after `budget`, keeping what was answered until then.
#[cfg(windows)]
pub fn ownership_each(products: &[String], budget: std::time::Duration, mut answer: impl FnMut(&str, Ownership)) {
    use std::io::{BufRead, Write};
    let asked: Vec<&str> = products.iter().filter_map(|p| checked(p).ok()).collect();
    if asked.is_empty() { return; }
    // The full library can exceed Windows' limit if put in the encoded command line.
    let Ok(mut child) = powershell(&ON_ACCOUNT_EACH.replace("{licence_state}", LICENCE_STATE))
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null()).spawn() else { return };
    let Some(stdout) = child.stdout.take() else { let _ = child.kill(); return };
    // The budget is kept by a watcher, as a line read can't time out by itself.
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pid = child.id();
    {
        let done = done.clone();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                if started.elapsed() > budget {
                    crate::log::warn("store ownership: time budget reached, the rest is asked next time");
                    let _ = powershell(&format!("Stop-Process -Id {pid} -Force -ErrorAction SilentlyContinue")).output();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        });
    }
    let input = asked.join("\n");
    if !child.stdin.take().is_some_and(|mut stdin| stdin.write_all(input.as_bytes()).is_ok()) {
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = child.kill();
        let _ = child.wait();
        return;
    }
    for line in std::io::BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let Some((product, state)) = line.trim().split_once(' ') else { continue };
        let Some(product) = asked.iter().find(|asked| asked.eq_ignore_ascii_case(product)) else { continue };
        let state = match state.trim() { "Owned" => Ownership::Owned, "Pass" => Ownership::Pass, "False" => Ownership::None, _ => continue };
        ANSWERS.lock().unwrap().insert(product.to_ascii_uppercase(), (state, std::time::Instant::now()));
        answer(product, state);
    }
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = child.wait();
}

#[cfg(not(windows))]
pub fn ownership_each(products: &[String], _budget: std::time::Duration, mut answer: impl FnMut(&str, Ownership)) {
    for product in products { if let Some(state) = remembered(product) { answer(product, state); } }
}

/// The PC Game Pass and Game Pass Ultimate subscriptions, as the Store sells them.
pub const GAME_PASS_PRODUCTS: [&str; 2] = ["CFQ7TTC0KGQ8", "CFQ7TTC0KHS0"];

/// Where a product stands on the signed-in account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Ownership {
    /// Bought: a licence without an end date.
    Owned,
    /// Playable through a subscription (Game Pass), not bought.
    Pass,
    /// Not on the account.
    None,
}

impl Ownership {
    pub fn on_account(self) -> bool { self != Ownership::None }
}

/// Reads the script's lines for `asked`; nothing at all when the Store timed out.
fn parse_ownership(out: &str, asked: &[&str]) -> Option<Vec<(String, Ownership)>> {
    let mut found = Vec::new();
    for line in out.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line == "Timeout" { return None; }
        let Some((product, state)) = line.split_once(' ') else { continue };
        let Some(product) = asked.iter().find(|asked| asked.eq_ignore_ascii_case(product)) else { continue };
        let state = match state.trim() { "Owned" => Ownership::Owned, "Pass" => Ownership::Pass, "False" => Ownership::None, _ => continue };
        found.push((product.to_string(), state));
    }
    Some(found)
}

/// Answers kept for a while: the Store is slow to ask and its answer rarely changes. A product
/// the Store left out of its answer isn't remembered, so it's asked again next time.
static ANSWERS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, (Ownership, std::time::Instant)>>> =
    std::sync::LazyLock::new(Default::default);
const ANSWER_FOR: std::time::Duration = std::time::Duration::from_secs(20 * 60);

fn remembered(product: &str) -> Option<Ownership> {
    let answers = ANSWERS.lock().unwrap();
    let (state, at) = answers.get(&product.to_ascii_uppercase())?;
    (at.elapsed() < ANSWER_FOR).then_some(*state)
}

/// Store product ids are 12 letters and digits; anything else never reaches a script.
fn checked(product: &str) -> Result<&str, String> {
    (product.len() == 12 && product.chars().all(|c| c.is_ascii_alphanumeric())).then_some(product).ok_or_else(|| format!("Not a Store product: {product}"))
}

/// Packages as a PowerShell list, checked like the product they come from.
#[cfg_attr(not(windows), allow(dead_code))]
fn script_list(packages: &[String]) -> String {
    let quoted: Vec<String> = packages.iter().filter_map(|p| checked(p).ok()).map(|p| format!("'{p}'")).collect();
    format!("@({})", quoted.join(","))
}

/// AppInstallState names, folded into what the UI shows.
#[cfg_attr(not(windows), allow(dead_code))]
fn state_of(install_state: &str) -> &'static str {
    match install_state {
        "Downloading" => "downloading",
        "Installing" | "RestoringData" => "installing",
        "Completed" => "done",
        "Canceled" => "canceled",
        s if s.starts_with("Paused") => "paused",
        _ => "pending",
    }
}

/// A progress line: state, percent, bytes downloaded, bytes in all.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_line(line: &str) -> Option<(&str, f32, u64, u64)> {
    let mut parts = line.split_whitespace();
    Some((parts.next()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn publish(app: &AppHandle, p: Progress) {
    publish_progress(app, p, None);
}

pub(crate) fn publish_update(app: &AppHandle, p: Progress, source: &'static str) {
    publish_progress(app, p, Some(source));
}

fn publish_progress(app: &AppHandle, p: Progress, source: Option<&'static str>) {
    let event = record_progress(&mut ACTIVE.lock().unwrap(), p, source);
    let _ = app.emit("install-progress", &event);
}

fn record_progress(active: &mut Vec<ProgressEvent>, progress: Progress, source: Option<&'static str>) -> ProgressEvent {
    let update_source = source.or_else(|| active.iter().find(|event| event.progress.id == progress.id)?.update_source);
    active.retain(|event| event.progress.id != progress.id);
    let event = ProgressEvent { progress, update: update_source.is_some(), update_source };
    if !matches!(event.progress.state.as_str(), "done" | "canceled" | "error" | "untracked") {
        active.push(event.clone());
    }
    event
}

pub(crate) fn updating(id: &str) -> bool {
    ACTIVE.lock().unwrap().iter().any(|event| event.update && event.progress.id == id)
}

pub fn active() -> Vec<Progress> {
    ACTIVE.lock().unwrap().iter().map(|event| event.progress.clone()).collect()
}

pub(crate) fn active_events() -> Vec<ProgressEvent> {
    ACTIVE.lock().unwrap().clone()
}

#[cfg(test)]
#[test]
fn renderer_snapshots_keep_the_store_only_until_the_update_ends() {
    let mut active = Vec::new();
    let transfer = |id: &str, state: &str| Progress { id: id.into(), state: state.into(), ..Default::default() };
    record_progress(&mut active, transfer("steam:one", "pending"), Some("steam"));
    record_progress(&mut active, transfer("steam:one", "downloading"), None);
    record_progress(&mut active, transfer("steam:two", "downloading"), None);
    let snapshot = serde_json::to_value(&active).unwrap();
    assert_eq!(snapshot[0]["id"], "steam:one");
    assert_eq!(snapshot[0]["state"], "downloading");
    assert_eq!(snapshot[0]["update"], true);
    assert_eq!(snapshot[0]["updateSource"], "steam");
    assert!(snapshot[1].get("update").is_none());
    let terminal = record_progress(&mut active, transfer("steam:one", "untracked"), None);
    assert!(terminal.update);
    assert_eq!(active.len(), 1);
    let next = record_progress(&mut active, transfer("steam:one", "pending"), None);
    assert!(!next.update);
    assert!(serde_json::to_value(ProgressEvent::from(transfer("gog:two", "paused"))).unwrap().get("update").is_none());
}

#[cfg(windows)]
pub(crate) fn powershell(script: &str) -> std::process::Command {
    use base64::Engine;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let wide: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand"])
        .arg(base64::engine::general_purpose::STANDARD.encode(wide))
        .creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Starts installing game `id`, asking Windows for `targets` (the product, or the packages the
/// player chose), or follows it if `packages` are under way already. Reports progress as
/// "install-progress" events until it ends.
#[cfg(windows)]
pub fn start(app: &AppHandle, id: &str, targets: &[String], packages: &[String], volume: Option<&str>) -> Result<(), String> {
    if targets.is_empty() || targets.iter().any(|t| checked(t).is_err()) {
        return Err(format!("Not Store products: {targets:?}"));
    }
    let script = INSTALL.replace("{targets}", &script_list(targets))
        .replace("{packages}", &script_list(packages))
        .replace("{volume}", &volume_literal(volume)?)
        .replace("{package_volumes}", PACKAGE_VOLUMES);
    track_job(app, id, packages, &script, false)
}

pub(crate) fn start_update(app: &AppHandle, id: &str, family: &str) -> Result<(), String> {
    #[cfg(windows)]
    if checked_family(family) {
        return track_job(app, id, &[], &UPDATE.replace("{family}", family), true);
    }
    Err("Windows can't update this Xbox game".into())
}

#[cfg(windows)]
fn track_job(app: &AppHandle, id: &str, packages: &[String], script: &str, update: bool) -> Result<(), String> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let mut started = STARTED.lock().unwrap();
    if let Some(active) = ACTIVE.lock().unwrap().iter().find(|event| event.progress.id == id) {
        return if update && !active.update { Err(TRANSFER_BUSY.into()) } else { Ok(()) };
    }
    let mut child = powershell(&script.replace("{track}", TRACK))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't start the installer: {e}"))?;
    let stdout = child.stdout.take().ok_or("no installer output")?;
    started.retain(|(known, _)| known != id);
    started.push((id.to_string(), packages.to_vec()));
    let pending = Progress { id: id.to_string(), state: "pending".into(), ..Default::default() };
    if update { publish_update(app, pending, "xbox"); } else { publish(app, pending); }
    drop(started);
    let (app, id) = (app.clone(), id.to_string());
    std::thread::spawn(move || {
        let mut last = "pending".to_string();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("error ") {
                let message = rest.split_once(' ').map(|(_, m)| m.trim()).unwrap_or(rest).to_string();
                crate::log::warn(&format!("install {id}: {rest}"));
                last = "error".into();
                publish(&app, Progress { id: id.clone(), state: last.clone(), error: Some(message), ..Default::default() });
                continue;
            }
            let Some((install_state, percent, downloaded, total)) = parse_line(line) else { continue };
            let state = state_of(install_state);
            // Andrea, 11 Dec: Forza Horizon 3 was «installed» under 3 s after Install, with nothing in the Xbox app
            // or the Store. Windows had answered «Completed» at once (the game is no longer sold) and Aster believed
            // it. A finished install counts only when Windows really has the game.
            if state == "done" && !update && last != "done" {
                if let Some(family) = id.strip_prefix("xbox:").filter(|family| checked_family(family)) {
                    if !package_present(family) {
                        crate::log::warn(&format!("install {id}: Windows said Completed after {} but the game is not installed{}",
                            if last == "pending" { "no download at all" } else { "the download" },
                            if total == 0 { " (nothing was downloaded)" } else { "" }));
                        last = "error".into();
                        publish(&app, Progress { id: id.clone(), state: last.clone(),
                            error: Some(NOT_INSTALLED.into()), ..Default::default() });
                        continue;
                    }
                }
            }
            if state != last {
                crate::log::info(&format!("install {id}: {install_state}"));
            }
            last = state.to_string();
            publish(&app, Progress { id: id.clone(), state: last.clone(), percent, downloaded, total, error: None });
        }
        let _ = child.wait();
        // The script always ends on a final state; anything else means it died.
        if !matches!(last.as_str(), "done" | "canceled" | "error" | "untracked") {
            publish(&app, Progress { id, state: "error".into(), error: Some("The installer stopped unexpectedly".into()), ..Default::default() });
        }
    });
    Ok(())
}

#[cfg(windows)]
pub fn cancel(packages: &[String], family: Option<&str>) -> Result<(), String> {
    let family = family.filter(|family| checked_family(family)).map_or_else(|| "$null".into(), |family| format!("'{family}'"));
    let script = CANCEL.replace("{packages}", &script_list(packages)).replace("{family}", &family);
    let out = powershell(&script).output().map_err(|e| e.to_string())?;
    // Between pressing Install and Windows taking it on there's nothing to cancel yet.
    match String::from_utf8_lossy(&out.stdout).trim() {
        "0" => Err("Windows hasn't started this install yet. Try again in a moment.".into()),
        _ => Ok(()),
    }
}

/// Where each product stands on the account signed in to the Store: bought, included with its
/// Game Pass, or neither. Windows downloads a game either way and only refuses it at launch, so
/// this is the one warning a player gets beforehand. Asked one product per query (in batches a
/// few Game Pass games read false), each with a time limit and one retry, and remembered for a
/// while; products the Store doesn't answer for are left out.
#[cfg(windows)]
pub fn ownership(products: &[String]) -> std::collections::HashMap<String, Ownership> {
    let mut out = std::collections::HashMap::new();
    for product in products.iter().filter_map(|p| checked(p).ok()) {
        if let Some(state) = remembered(product) { out.insert(product.to_string(), state); continue; }
        for _attempt in 0..2 {
            let script = ON_ACCOUNT.replace("{licence_state}", LICENCE_STATE).replace("{products}", &format!("@('{product}')"));
            let Ok(result) = powershell(&script).output() else { continue };
            let Some(found) = parse_ownership(&String::from_utf8_lossy(&result.stdout), &[product]) else { continue };
            if let Some((_, state)) = found.into_iter().next() {
                ANSWERS.lock().unwrap().insert(product.to_ascii_uppercase(), (state, std::time::Instant::now()));
                out.insert(product.to_string(), state);
                break;
            }
        }
    }
    out
}

#[cfg(not(windows))]
pub fn ownership(products: &[String]) -> std::collections::HashMap<String, Ownership> {
    products.iter().filter_map(|p| Some((p.clone(), remembered(p)?))).collect()
}

/// Whether a product is on the player's Microsoft account; nothing when the Store can't say.
pub fn on_account(product: &str) -> Option<bool> {
    ownership(&[product.to_string()]).values().next().map(|state| state.on_account())
}

/// Whether the account has PC Game Pass or Game Pass Ultimate; nothing when the Store can't say.
pub fn game_pass_subscription() -> Option<bool> {
    let products: Vec<String> = GAME_PASS_PRODUCTS.iter().map(|p| p.to_string()).collect();
    let found = ownership(&products);
    if found.values().any(|state| state.on_account()) { return Some(true); }
    (found.len() == products.len()).then_some(false)
}

/// Product ids of the installs under way on this PC.
#[cfg(windows)]
pub fn under_way() -> Vec<String> {
    let Ok(out) = powershell(UNDER_WAY).output() else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout).lines().map(str::trim).filter(|l| checked(l).is_ok()).map(String::from).collect()
}

#[cfg(not(windows))]
pub fn under_way() -> Vec<String> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn start(_app: &AppHandle, _id: &str, _targets: &[String], _packages: &[String], _volume: Option<&str>) -> Result<(), String> {
    Err("Installing needs Windows".into())
}

#[cfg(not(windows))]
pub fn cancel(_packages: &[String], _family: Option<&str>) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ownership_lines() {
        let asked = ["9P7Z1D3N8KR7", "9NBLGGH4R315", "9PGW18NPBZV5"];
        let found = parse_ownership("9p7z1d3n8kr7 Owned\r\n9NBLGGH4R315 Pass\n9PGW18NPBZV5 False\nEVIL0000000X Owned\n", &asked).unwrap();
        assert_eq!(found, vec![("9P7Z1D3N8KR7".into(), Ownership::Owned), ("9NBLGGH4R315".into(), Ownership::Pass), ("9PGW18NPBZV5".into(), Ownership::None)]);
        assert_eq!(parse_ownership("Timeout\n", &asked), None);
        assert_eq!(parse_ownership("", &asked), Some(vec![]));
        assert!(Ownership::Pass.on_account() && Ownership::Owned.on_account() && !Ownership::None.on_account());
        assert!(GAME_PASS_PRODUCTS.iter().all(|p| checked(p).is_ok()));
    }

    #[test]
    fn checks_product_ids() {
        assert!(checked("9P7Z1D3N8KR7").is_ok());
        assert!(checked("9P7Z1D3N8KR'").is_err());
        assert!(checked("9P7Z").is_err());
    }

    #[test]
    fn lists_only_real_packages() {
        assert_eq!(script_list(&["9P5786PJB9RP".into(), "x'; evil".into(), "9PGW18NPBZV5".into()]), "@('9P5786PJB9RP','9PGW18NPBZV5')");
    }

    #[test]
    fn reads_progress_lines() {
        assert_eq!(parse_line("Downloading 34.5 1024 4096"), Some(("Downloading", 34.5, 1024, 4096)));
        assert_eq!(parse_line("Downloading 34,5 1024 4096"), None);
        assert_eq!(parse_line("True"), None);
    }

    #[test]
    fn folds_states() {
        assert_eq!(state_of("AcquiringLicense"), "pending");
        assert_eq!(state_of("PausedLowBattery"), "paused");
        assert_eq!(state_of("RestoringData"), "installing");
    }
}
