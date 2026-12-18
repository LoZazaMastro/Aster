param([Parameter(Mandatory=$true)][string]$Msi, [string]$Output)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'ExternalBinaries.ps1')
$webView2Command = Get-AsterWebView2Command
$source = (Resolve-Path -LiteralPath $Msi).Path
if (!$Output) { $Output = Join-Path ([IO.Path]::GetDirectoryName($source)) 'Aster-Setup.exe' }
$outputFile = [IO.Path]::GetFullPath($Output)
$version = (Get-Content (Join-Path $PSScriptRoot '../../package.json') -Raw | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a three-part version.' }
if ($source -eq $outputFile -or [IO.Path]::GetExtension($outputFile) -ine '.exe') { throw 'Expected EXE output distinct from MSI.' }
$outDir = [IO.Path]::GetDirectoryName($outputFile)
$null = New-Item -ItemType Directory -Force -Path $outDir
$stage = Join-Path $outDir ('.aster-setup-' + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $stage
$framework = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319'
function Execute-Sql($db, [string]$sql, $record = $null) {
    $view = $db.OpenView($sql)
    try {
        if ($null -eq $record) { $null = $view.Execute() } else { $null = $view.Execute($record) }
    } finally { $null = $view.Close(); $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($view) }
}
function First-Value($db, [string]$sql) {
    $view = $db.OpenView($sql)
    try {
        $null = $view.Execute()
        $record = $view.Fetch()
        if ($record) { try { return $record.StringData(1) } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($record) } }
    } finally { $null = $view.Close(); $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($view) }
}
try {
    $payload = Join-Path $stage 'Aster.msi'
    Copy-Item -LiteralPath $source -Destination $payload
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.OpenDatabase($payload, 1)
    try {
        if ((First-Value $db "SELECT Value FROM Property WHERE Property='ProductVersion'") -ne $version -or
            (First-Value $db "SELECT Value FROM Property WHERE Property='ProductName'") -ne 'Aster') { throw 'The input MSI does not match this Aster release.' }
        $appVersion = First-Value $db "SELECT Version FROM File WHERE File='Path'"
        if ($appVersion -notin @($version, "$version.0")) { throw 'The Aster executable inside the MSI has a different version.' }
        $media = $db.OpenView('SELECT Cabinet FROM Media')
        try {
            $null = $media.Execute()
            while ($row = $media.Fetch()) {
                try { if (!$row.StringData(1).StartsWith('#')) { throw 'External cabinet files are not supported by this standalone setup.' } }
                finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($row) }
            }
        } finally { $null = $media.Close(); $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($media) }
        if (!(First-Value $db "SELECT Directory FROM Directory WHERE Directory='INSTALLDIR'")) { throw 'Missing INSTALLDIR.' }
        # Aster Setup finds every installed Aster through the upgrade code when it uninstalls (Setup.cs, Removal).
        $upgradeCode = First-Value $db "SELECT Value FROM Property WHERE Property='UpgradeCode'"
        if ($upgradeCode -notmatch '^\{[0-9A-Fa-f]{8}(-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}\}$') { throw 'Missing UpgradeCode.' }
        # Windows Settings lists Aster through Aster Setup's own entry (Setup.cs, Registration), which asks whether to
        # keep the data when uninstalling; Windows Installer's entry is hidden so Aster isn't listed twice.
        if ($null -ne (First-Value $db "SELECT Value FROM Property WHERE Property='ARPSYSTEMCOMPONENT'")) {
            Execute-Sql $db "UPDATE Property SET Value='1' WHERE Property='ARPSYSTEMCOMPONENT'"
        } else {
            Execute-Sql $db "INSERT INTO Property (Property, Value) VALUES ('ARPSYSTEMCOMPONENT', '1')"
        }
        foreach ($shortcut in @(@('ApplicationShortcutDesktop','AsterDesktop','Desktop'), @('ApplicationShortcut','AsterStartMenu','Start menu'))) {
            $component, $feature, $title = $shortcut
            $parent = First-Value $db "SELECT Feature_ FROM FeatureComponents WHERE Component_='$component'"
            if ($parent -ne 'ShortcutsFeature') { throw "Unexpected feature for $component." }
            Execute-Sql $db "INSERT INTO Feature (Feature, Feature_Parent, Title, Display, Level, Attributes) VALUES ('$feature', '$parent', '$title', 0, 1, 0)"
            Execute-Sql $db "DELETE FROM FeatureComponents WHERE Feature_='$parent' AND Component_='$component'"
            Execute-Sql $db "INSERT INTO FeatureComponents (Feature_, Component_) VALUES ('$feature', '$component')"
        }
        # Resolve the folder chosen in this wizard after stock AppSearch checks the previous install.
        if ((First-Value $db "SELECT Sequence FROM InstallExecuteSequence WHERE Action='AppSearch'") -ne '50' -or
            (First-Value $db "SELECT Action FROM InstallExecuteSequence WHERE Sequence=51")) { throw 'Unexpected Windows Installer search order.' }
        Execute-Sql $db "INSERT INTO CustomAction (Action,Type,Source,Target) VALUES ('AsterUseChosenFolder',51,'INSTALLDIR','[ASTER_INSTALL_DIR]')"
        Execute-Sql $db "INSERT INTO InstallExecuteSequence (Action,Condition,Sequence) VALUES ('AsterUseChosenFolder','ASTER_INSTALL_DIR',51)"
        # An unselected shortcut sets REMOVE to a feature name, not to ALL.
        $bootstrap = First-Value $db "SELECT Condition FROM InstallExecuteSequence WHERE Action='DownloadAndInvokeBootstrapper'"
        $prerequisite = 'NOT(REMOVE="ALL" OR INSTALLED_WEBVIEW2_VERSION)'
        if ($bootstrap -ne 'NOT(REMOVE OR INSTALLED_WEBVIEW2_VERSION)') { throw 'Unexpected WebView2 prerequisite condition.' }
        Execute-Sql $db "UPDATE InstallExecuteSequence SET Condition='$prerequisite' WHERE Action='DownloadAndInvokeBootstrapper'"
        $webView2Record = $installer.CreateRecord(1)
        try {
            $webView2Record.StringData(1) = $webView2Command
            Execute-Sql $db "UPDATE CustomAction SET Target=? WHERE Action='DownloadAndInvokeBootstrapper'" $webView2Record
        } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($webView2Record) }
        $null = $db.Commit()
    } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($db) }
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
    $check = $installer.OpenDatabase($payload, 0)
    try {
        $original = $installer.OpenDatabase($source, 0)
        $transform = Join-Path $stage 'AsterOptions.mst'
        try {
            if (!$check.GenerateTransform($original, $transform)) { throw 'Shortcut transform is empty.' }
            $null = $check.CreateTransformSummaryInfo($original, $transform, 0, 0x922)
        } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($original) }
    } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($check) }
    # Apply the exact transform as Windows Installer will, on an isolated database copy.
    $trial = Join-Path $stage 'verification.msi'
    Copy-Item -LiteralPath $source -Destination $trial
    $testDb = $installer.OpenDatabase($trial, 1)
    try {
        $null = $testDb.ApplyTransform($transform, 0)
        if ((First-Value $testDb "SELECT Condition FROM InstallExecuteSequence WHERE Action='DownloadAndInvokeBootstrapper'") -ne $prerequisite -or
            (First-Value $testDb "SELECT Target FROM CustomAction WHERE Action='DownloadAndInvokeBootstrapper'") -cne $webView2Command) {
            throw 'The verified WebView2 prerequisite did not persist.'
        }
        if ((First-Value $testDb "SELECT Value FROM Property WHERE Property='ARPSYSTEMCOMPONENT'") -ne '1') { throw 'Hidden Windows Installer entry did not persist.' }
        foreach ($pair in @(@('ApplicationShortcutDesktop','AsterDesktop'), @('ApplicationShortcut','AsterStartMenu'))) {
            if ((First-Value $testDb "SELECT Feature_ FROM FeatureComponents WHERE Component_='$($pair[0])'") -ne $pair[1]) { throw 'Shortcut transform did not apply.' }
        }
    } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($testDb) }
    $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($installer)
    $digest = Join-Path $stage 'package.sha256'
    $mstDigest = Join-Path $stage 'options.sha256'
    [IO.File]::WriteAllText($digest, (Get-FileHash -Algorithm SHA256 -LiteralPath $source).Hash)
    [IO.File]::WriteAllText($mstDigest, (Get-FileHash -Algorithm SHA256 -LiteralPath $transform).Hash)
    $upgradeFile = Join-Path $stage 'upgrade.code'
    [IO.File]::WriteAllText($upgradeFile, $upgradeCode)
    $assemblyInfo = Join-Path $stage 'ReleaseVersion.cs'
    [IO.File]::WriteAllText($assemblyInfo, ('[assembly: System.Reflection.AssemblyVersion("' + $version + '.0")]'))
    $exe = Join-Path $stage 'Aster-Setup.exe'
    $argsList = @('/nologo', '/target:winexe', '/platform:x64', '/optimize+', '/codepage:65001', "/out:$exe",
        ("/win32icon:" + (Join-Path $PSScriptRoot '../icons/setup.ico')), ("/win32manifest:" + (Join-Path $PSScriptRoot 'app.manifest')),
        ("/resource:" + (Join-Path $PSScriptRoot 'Window.xaml') + ',Window.xaml'),
        ("/resource:" + (Join-Path $PSScriptRoot '../icons/setup.ico') + ',setup.ico'),
        "/resource:$source,Aster.msi", "/resource:$digest,package.sha256",
        "/resource:$transform,AsterOptions.mst", "/resource:$mstDigest,options.sha256", "/resource:$upgradeFile,upgrade.code",
        '/r:System.dll', '/r:System.Core.dll', '/r:System.Xaml.dll', '/r:System.Windows.Forms.dll', '/r:System.Drawing.dll',
        "/r:$framework\WPF\PresentationCore.dll", "/r:$framework\WPF\PresentationFramework.dll", "/r:$framework\WPF\WindowsBase.dll",
        (Join-Path $PSScriptRoot 'Setup.cs'), $assemblyInfo)
    & (Join-Path $framework 'csc.exe') @argsList
    if ($LASTEXITCODE) { throw "C# compilation failed ($LASTEXITCODE)." }
    $validation = Start-Process -FilePath $exe -ArgumentList '--verify-package' -Wait -PassThru -WindowStyle Hidden
    if ($validation.ExitCode -ne 0) { throw 'Embedded MSI failed its SHA-256 check.' }
    # The previous installer can be held for a moment (antivirus scan, Explorer preview, still open):
    # replace it with a few retries instead of failing the whole build.
    $placed = $false
    for ($try = 1; $try -le 20 -and -not $placed; $try++) {
        try {
            if ([IO.File]::Exists($outputFile)) { [IO.File]::Delete($outputFile) }
            [IO.File]::Move($exe, $outputFile)
            $placed = $true
        } catch {
            if ($try -eq 20) { throw ("Impossibile sostituire '$outputFile': chiudi l'installer se e' aperto e riprova. " + $_.Exception.Message) }
            Start-Sleep -Milliseconds 500
        }
    }
    Get-Item -LiteralPath $outputFile | Select-Object FullName, Length
    Write-Output ("SHA256 " + (Get-FileHash -Algorithm SHA256 -LiteralPath $outputFile).Hash)
} finally {
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
    if ((Split-Path -Parent $stage) -eq $outDir -and (Split-Path -Leaf $stage) -match '^\.aster-setup-[0-9a-f]{32}$') {
        Get-ChildItem -LiteralPath $stage -File | Remove-Item -Force
        Remove-Item -LiteralPath $stage -Force
    }
}
