//! Updates for Amazon games Aster installed. They are written in place, as nile writes them
//! (an Amazon install has one folder, named by its registry row): the new build's manifest is
//! read, every file of the game is checked against it, and the ones that differ are downloaded
//! and verified in a folder inside the game's own (`.aster-update`). Only when all of them are
//! there do they take the place of the old ones. Files the previous build had and the new one
//! doesn't are removed; files of neither build (saves, settings, mods) are never touched.
//!
//! A cancel removes what was downloaded and leaves the installed build whole. So does a failure
//! or a crash during the download, and the next try goes on from the files already fetched.
//! The row takes the new version last: an update stopped while its files were moving in is
//! still offered, and finishes with the files that were left to move. The programs fuel.json
//! lists for after an install (PostInstall) are not run again.
use super::*;
use crate::amazon_download::{self as protocol, Counters};
use crate::amazon_manifest::Manifest;
use std::time::{Duration, Instant};

const RUNNING: &str = "Close the game before updating it";
const CHANGED: &str = "The available update changed. Check for updates again.";
const WRITE: &str = "Couldn't write the game files";
/// Where an update's files wait, inside the game's folder: the same drive, so each one moves
/// in at once.
const STAGE: &str = ".aster-update";
/// The program an install from an earlier version recorded (see `amazon_plan`).
const RECORDED_PROGRAM: &str = ".aster-managed-command";
const ASK_EVERY: Duration = Duration::from_secs(15 * 60);
const ASK_LIMIT: Duration = Duration::from_secs(20);

/// Amazon's last answer about live builds, and the products it was asked for.
struct Live {
    at: Instant,
    asked: Vec<String>,
    versions: HashMap<String, String>,
}
static LIVE: Mutex<Option<Live>> = Mutex::new(None);

/// A manifest path as Windows tells files apart: its parts, lower case.
fn key(path: &str) -> Option<String> {
    Some(amazon_manifest::safe_relative(path)?.join("/").to_lowercase())
}

fn place(dir: &Path, path: &str) -> Option<PathBuf> {
    Some(amazon_manifest::safe_relative(path)?.iter().fold(dir.to_owned(), |p, part| p.join(part)))
}

/// Aster's own names in a game's folder. No build may write or remove them.
fn reserved(key: &str) -> bool {
    let root = key.split('/').next().unwrap_or_default();
    [PREFIX, STAGE, amazon_games::BUILD_MANIFEST, RECORDED_PROGRAM].contains(&root)
}

/// A build an update can write: it has files, and every path stays inside the game's folder
/// and off Aster's own names.
fn usable(build: &Manifest) -> bool {
    !build.files.is_empty() && build.files.iter().all(|file| key(&file.path).is_some_and(|key| !reserved(&key)))
}

/// Paths of the previous build that the new one no longer has.
fn gone(old: &Manifest, new: &Manifest) -> Vec<String> {
    let kept: HashSet<String> = new.files.iter().filter_map(|file| key(&file.path)).collect();
    old.files.iter().filter(|file| key(&file.path).is_some_and(|key| !kept.contains(&key) && !reserved(&key)))
        .map(|file| file.path.clone()).collect()
}

/// Whether the game still starts on `build`: the program its launch plan names (fuel.json, or
/// what an earlier version recorded when the game has none) is one of the build's files.
fn starts(build: &Manifest, fuel: Option<&str>, recorded: Option<&str>) -> bool {
    let program = match fuel {
        Some(text) => amazon_manifest::fuel(text).map(|plan| plan.command),
        None => recorded.map(str::to_owned),
    };
    let Some(program) = program.and_then(|program| key(program.trim())) else { return false };
    program.ends_with(".exe") && build.files.iter().any(|file| key(&file.path).as_deref() == Some(program.as_str()))
}

/// The launch plan the folder will have once `changed` has moved in from `stage`.
fn starts_after(dir: &Path, stage: &Path, build: &Manifest, changed: &Manifest) -> bool {
    let listed = |manifest: &Manifest| manifest.files.iter().find(|file| key(&file.path).as_deref() == Some("fuel.json")).map(|file| file.path.clone());
    let text = |folder: &Path, path: &str| place(folder, path).and_then(|path| fs::read_to_string(path).ok());
    if let Some(path) = listed(build) {
        let fuel = if listed(changed).is_some() { text(stage, &path) } else { text(dir, &path) };
        return fuel.is_some_and(|fuel| starts(build, Some(&fuel), None));
    }
    // A build without fuel.json starts only as an earlier version recorded it.
    !dir.join("fuel.json").exists() && fs::read_to_string(dir.join(RECORDED_PROGRAM)).is_ok_and(|program| starts(build, None, Some(&program)))
}

/// What the new build left as it was and this PC has differently is the player's (a settings
/// file the game rewrote): it stays, as in nile, which fetches only what differs between the
/// two builds. A file that is not there any more is still fetched.
fn keeping_players_files(changed: Manifest, old: Option<&Manifest>, dir: &Path) -> Manifest {
    let Some(old) = old else { return changed };
    let before: HashMap<String, &amazon_manifest::File> = old.files.iter().filter_map(|file| Some((key(&file.path)?, file))).collect();
    let files = changed.files.into_iter().filter(|file| {
        let same = key(&file.path).and_then(|key| before.get(&key).copied())
            .is_some_and(|was| was.hash == file.hash && was.hash_algorithm == file.hash_algorithm && was.size == file.size);
        !(same && place(dir, &file.path).is_some_and(|path| path.is_file()))
    }).collect();
    Manifest { files, dirs: changed.dirs }
}

/// Installed games whose live build is another than the one their row names, as (game id,
/// live version). A game Amazon said nothing about, or with no version on record, has no
/// update known.
fn newer(installed: &[(String, String, String)], live: &HashMap<String, String>) -> Vec<(String, String)> {
    installed.iter().filter_map(|(game, product, version)| {
        let latest = live.get(product).filter(|latest| !latest.is_empty() && !version.is_empty() && *latest != version)?;
        Some((game.clone(), latest.clone()))
    }).collect()
}

/// One request for all the products. Any failure is «no answer»: nothing is shown to the
/// player and the next check asks again.
async fn ask(app: &AppHandle, products: &[String]) -> Option<HashMap<String, String>> {
    let client = amazon_games::http().ok()?;
    // The session is shared with the library sync and with installs: a check never waits for it.
    let account = crate::connected_catalogs::Catalog::Amazon.lock().try_lock().ok()?;
    let session = amazon_games::session(app, &client).await.ok()?;
    drop(account);
    tokio::time::timeout(ASK_LIMIT, protocol::live_versions(&client, &session, products)).await.ok()?.ok()
}

/// Amazon games Aster installed that have a newer build, as (game id, version id).
pub(super) async fn available_updates(app: &AppHandle) -> Vec<(String, String)> {
    let games: Vec<Game> = app.state::<AppState>().cache.lock().unwrap().library.iter()
        .filter(|g| g.installed && g.managed_install && provider(g) == Some(Store::Amazon)).cloned().collect();
    if !games.first().is_some_and(|g| signed_in(app, g)) { return Vec::new(); }
    let roots = install_roots(app);
    let rows = read_registry(app, Store::Amazon);
    let mut installed: Vec<(String, String, String)> = games.iter().filter_map(|g| {
        let row = rows.get(&g.source_id)?;
        install_info_any(&roots, g, row)?;
        let version = row["version"].as_str().filter(|version| !version.is_empty())?;
        Some((g.id.clone(), g.source_id.clone(), version.to_owned()))
    }).collect();
    if installed.is_empty() { return Vec::new(); }
    installed.sort();
    let asked: Vec<String> = installed.iter().map(|(_, product, _)| product.clone()).take(1000).collect();
    if let Some(live) = LIVE.lock().unwrap().as_ref().filter(|live| live.at.elapsed() < ASK_EVERY && live.asked == asked) {
        return newer(&installed, &live.versions);
    }
    let Some(versions) = ask(app, &asked).await else { return Vec::new() };
    let found = newer(&installed, &versions);
    *LIVE.lock().unwrap() = Some(Live { at: Instant::now(), asked, versions });
    found
}

/// Puts the update in place: files the new build dropped go, the downloaded ones move over
/// the old, the build's manifest is kept for the next update, the stage goes. Stopped
/// halfway, it leaves the files not yet moved in the stage, where the next try finds them.
fn apply(dir: &Path, stage: &Path, build: &Manifest, changed: &Manifest, listing: &[u8]) -> Result<(), String> {
    let record = dir.join(amazon_games::BUILD_MANIFEST);
    // Without the previous build's manifest (an install from before Aster kept it) nothing is
    // known to be the game's own and gone, so nothing is removed.
    let previous = fs::read(&record).ok().and_then(|data| amazon_manifest::parse(&data).ok());
    for path in previous.map(|old| gone(&old, build)).unwrap_or_default() {
        let Some(path) = place(dir, &path) else { continue };
        if ordinary(&path) && path.is_file() { let _ = retry(|| fs::remove_file(&path)); }
    }
    for folder in &build.dirs {
        if let Some(path) = place(dir, folder) { fs::create_dir_all(path).map_err(|_| WRITE)?; }
    }
    for file in &changed.files {
        let (from, to) = (place(stage, &file.path).ok_or(BAD)?, place(dir, &file.path).ok_or(BAD)?);
        if let Some(parent) = to.parent() { fs::create_dir_all(parent).map_err(|_| WRITE)?; }
        retry(|| fs::rename(&from, &to)).map_err(|_| WRITE)?;
    }
    let fresh = stage.join(amazon_games::BUILD_MANIFEST);
    fs::write(&fresh, listing).and_then(|_| fs::rename(&fresh, &record)).map_err(|_| WRITE)?;
    let _ = fs::remove_dir_all(stage);
    Ok(())
}

async fn run_update(app: &AppHandle, g: &Game, expected: &str, cancel: &Arc<AtomicBool>, staged: &mut Option<PathBuf>) -> Result<(), Failure> {
    let stopped = || if cancel.load(Ordering::Acquire) { Err(Failure::canceled()) } else { Ok(()) };
    let _store = Store::Amazon.wait(cancel, &g.id).await?;
    let old = row_for(app, g).ok_or(BAD)?;
    let (dir, _) = install_info_any(&install_roots(app), g, &old).ok_or(BAD)?;
    if managed_updates::game_running(app, g, &dir) { return Err(RUNNING.into()); }
    if !safe_tree(&dir) { return Err(BAD.into()); }
    if old["version"].as_str() == Some(expected) { return Err(CHANGED.into()); }
    progress(app, g, "downloading", 0.0, 0, 0, None);
    transfers::step(&g.id, Step::Account);
    let client = amazon_games::http()?;
    // Only session and entitlement lookups share state with library sync.
    let account = wait_for_store(crate::connected_catalogs::Catalog::Amazon.lock(), cancel, &g.id).await?;
    let session = amazon_games::session(app, &client).await?;
    stopped()?;
    let entitlement = old["entitlement_id"].as_str().filter(|id| !id.is_empty()).map(str::to_owned)
        .or_else(|| amazon_games::entitlement(app, &g.source_id).map(|(id, _)| id)).ok_or(BAD)?;
    transfers::step(&g.id, Step::Manifest);
    let (base, version) = protocol::game_download(&client, &session, &entitlement).await?;
    drop(account);
    stopped()?;
    if version != expected { return Err(CHANGED.into()); }
    let (build, listing) = protocol::manifest(&client, &base).await?;
    if !usable(&build) { return Err(BAD.into()); }
    // Every file of the game is read: what is not downloaded is known to be the new build's.
    install::show_phase(app, &g.id, Some(install::Phase::Verifying));
    let changed = protocol::differing(&build, &dir, cancel).await;
    install::show_phase(app, &g.id, None);
    let previous = fs::read(dir.join(amazon_games::BUILD_MANIFEST)).ok().and_then(|data| amazon_manifest::parse(&data).ok());
    let changed = keeping_players_files(changed?, previous.as_ref(), &dir);
    let stage = dir.join(STAGE);
    *staged = Some(stage.clone());
    match fs::create_dir(&stage) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(WRITE.into()),
        _ => if !ordinary(&stage) || !stage.is_dir() { return Err(BAD.into()); }
    }
    transfers::step(&g.id, Step::Space);
    let _space = disk_space::ensure_space(&stage, changed.size()).await?;
    transfers::step(&g.id, Step::Payload);
    let mut last = Instant::now();
    let counters = Arc::new(Counters::default());
    install::for_transfer(app, &g.id, async {
        let job = protocol::install(&client, &base, &changed, &stage, cancel, counters.clone());
        futures::pin_mut!(job);
        loop {
            tokio::select! {
                result = &mut job => break result,
                _ = tokio::time::sleep(Duration::from_millis(300)) => {
                    let (done, total) = (counters.done.load(Ordering::Relaxed), counters.total.load(Ordering::Relaxed));
                    if total > 0 && last.elapsed().as_millis() >= 250 {
                        last = Instant::now();
                        progress(app, g, "downloading", ((done as f64 / total as f64 * 100.0) as f32).min(99.9), done, total, None);
                    }
                }
            }
        }
    }).await?;
    stopped()?;
    progress(app, g, "installing", 100.0, 0, 0, None);
    // Only a build whose program is there replaces the old one, and never under a running game.
    if !starts_after(&dir, &stage, &build, &changed) { return Err(BAD.into()); }
    if managed_updates::game_running(app, g, &dir) { return Err(RUNNING.into()); }
    let size = build.size();
    let (folder, from) = (dir.clone(), stage.clone());
    tauri::async_runtime::spawn_blocking(move || apply(&folder, &from, &build, &changed, &listing)).await.map_err(|_| WRITE)??;
    let mut row = old;
    row["version"] = Value::String(version);
    row["size"] = Value::from(size);
    transfers::step(&g.id, Step::Registry);
    write_registry(app, Store::Amazon, &g.source_id, Some(row))?;
    update(app, g, true);
    Ok(())
}

/// Removes what a canceled update downloaded. The installed build was not touched.
async fn discard_stage(g: &Game, stage: PathBuf) {
    let removed = tauri::async_runtime::spawn_blocking(move || {
        !ordinary(&stage) || retry(|| fs::remove_dir_all(&stage)).is_ok()
    }).await.unwrap_or(false);
    if !removed {
        crate::failure::warn(Code::StoreCleanupFailed, &format!("install {} update staging cleanup unconfirmed", g.id));
    }
}

/// Starts a queued update to the build `expected` (from `available_updates`).
pub(super) fn start_update(app: &AppHandle, g: &Game, expected: String) -> Result<(), String> {
    if !g.installed || !g.managed_install || !managed(app, g) { return Err(BAD.into()); }
    if !signed_in(app, g) { return Err(sign_in_needed(g).into()); }
    if app.state::<AppState>().running.lock().unwrap().iter().any(|r| r.id == g.id) { return Err(RUNNING.into()); }
    if expected.is_empty() || expected.len() > 512 { return Err(CHANGED.into()); }
    let token = Arc::new(AtomicBool::new(false));
    let ticket = {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&g.id) {
            return if install::updating(&g.id) { Ok(()) } else { Err(install::TRANSFER_BUSY.into()) };
        }
        jobs.insert(g.id.clone(), token.clone());
        StoreTicket::enqueue(app, Store::Amazon, &g.id, Some("amazon"))
    };
    let (app, g) = (app.clone(), g.clone());
    tauri::async_runtime::spawn(async move {
        let _job = GameOperation(Some(g.id.clone()));
        let mut staged = None;
        let result = match ticket.wait(&token).await {
            Ok(()) => run_update(&app, &g, &expected, &token, &mut staged).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                crate::log::info(&format!("install {} update done", g.id));
                progress(&app, &g, "done", 100.0, 0, 0, None)
            }
            Err(error) if error.is(Code::StoreCanceled) => {
                if let Some(stage) = staged { discard_stage(&g, stage).await; }
                progress(&app, &g, "canceled", 0.0, 0, 0, None)
            }
            Err(error) => {
                crate::failure::warn(error.code.or(Code::StoreUpdateFailed), &format!("install {} update failed: {error}", g.id));
                progress_failure(&app, &g, "error", 0.0, 0, 0, &error)
            }
        }
        drop(ticket);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::amazon_manifest::File;

    fn build(paths: &[&str]) -> Manifest {
        Manifest { files: paths.iter().map(|path| File { path: (*path).into(), size: 1, hash_algorithm: 0, hash: vec![0; 32] }).collect(), dirs: Vec::new() }
    }

    #[test]
    fn a_file_the_new_build_left_alone_stays_as_the_player_has_it() {
        let dir = std::env::temp_dir().join(format!("aster-amazon-keep-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("settings.ini"), b"mine").unwrap();
        let file = |path: &str, hash: u8| amazon_manifest::File { path: path.into(), size: 4, hash_algorithm: 0, hash: vec![hash] };
        let old = Manifest { files: vec![file("settings.ini", 1), file("game.exe", 1), file("data.pak", 1)], dirs: Vec::new() };
        let changed = Manifest { files: vec![file("settings.ini", 1), file("game.exe", 2), file("data.pak", 1)], dirs: Vec::new() };
        // settings.ini is the same in both builds and is there: the player's stays. data.pak is missing.
        let fetched: Vec<_> = keeping_players_files(changed.clone(), Some(&old), &dir).files.into_iter().map(|file| file.path).collect();
        assert_eq!(fetched, ["game.exe", "data.pak"]);
        assert_eq!(keeping_players_files(changed, None, &dir).files.len(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_update_is_known_only_when_amazon_names_another_build() {
        let installed = vec![
            ("amazon:a".to_owned(), "a".to_owned(), "v1".to_owned()),
            ("amazon:b".to_owned(), "b".to_owned(), "v1".to_owned()),
            ("amazon:c".to_owned(), "c".to_owned(), "v1".to_owned()),
            ("amazon:d".to_owned(), "d".to_owned(), String::new()),
        ];
        let live = HashMap::from([("a".to_owned(), "v2".to_owned()), ("b".to_owned(), "v1".to_owned()),
            ("d".to_owned(), "v2".to_owned()), ("e".to_owned(), "v9".to_owned())]);
        assert_eq!(newer(&installed, &live), vec![("amazon:a".to_owned(), "v2".to_owned())]);
        // No answer is no update.
        assert!(newer(&installed, &HashMap::new()).is_empty());
    }

    #[test]
    fn only_files_of_the_old_build_missing_from_the_new_one_go() {
        let old = build(&["Bin\\Game.exe", "Data\\old.pak", "Data\\Kept.pak", "..\\outside.txt", ".aster-managed-install"]);
        let new = build(&["bin/game.exe", "data/kept.pak", "Data\\new.pak"]);
        assert_eq!(gone(&old, &new), vec!["Data\\old.pak".to_owned()]);
        assert!(gone(&new, &new).is_empty());
    }

    #[test]
    fn a_build_must_stay_in_the_folder_and_off_asters_own_names() {
        assert!(usable(&build(&["Bin\\Game.exe", "fuel.json"])));
        assert!(!usable(&build(&[])));
        for bad in ["..\\x.dll", ".aster-managed-install", ".ASTER-UPDATE\\x.bin", ".aster-amazon-manifest", ".aster-managed-command"] {
            assert!(!usable(&build(&["Bin\\Game.exe", bad])), "{bad}");
        }
    }

    #[test]
    fn the_new_build_must_carry_the_program_its_plan_names() {
        let new = build(&["Bin\\Game.exe", "fuel.json", "tool.bat"]);
        assert!(starts(&new, Some(r#"{"Main":{"Command":"bin/game.exe"}}"#), None));
        assert!(!starts(&new, Some(r#"{"Main":{"Command":"Bin\\Other.exe"}}"#), None));
        assert!(!starts(&new, Some(r#"{"Main":{"Command":"tool.bat"}}"#), None));
        assert!(!starts(&new, Some("not a plan"), Some("Bin\\Game.exe")));
        assert!(starts(&new, None, Some("Bin\\Game.exe\n")));
        assert!(!starts(&new, None, None));
    }

    #[test]
    fn an_update_moves_in_what_changed_and_leaves_the_players_files() {
        let root = std::env::temp_dir().join(format!("aster-amazon-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (dir, stage) = (root.join("game"), root.join("game").join(STAGE));
        fs::create_dir_all(dir.join("Bin")).unwrap();
        fs::create_dir_all(stage.join("Bin")).unwrap();
        fs::create_dir_all(stage.join("Data")).unwrap();
        fs::write(dir.join(PREFIX), "amazon:game").unwrap();
        fs::write(dir.join("Bin").join("Game.exe"), b"v1").unwrap();
        fs::write(dir.join("Bin").join("old.dll"), b"old").unwrap();
        fs::write(dir.join("Bin").join("same.dll"), b"same").unwrap();
        fs::write(dir.join("save.dat"), b"player").unwrap();
        fs::write(stage.join("Bin").join("Game.exe"), b"v2").unwrap();
        fs::write(stage.join("Data").join("new.pak"), b"new").unwrap();
        let new = Manifest { dirs: vec!["Empty".into()], ..build(&["Bin\\Game.exe", "Bin\\same.dll", "Data\\new.pak"]) };
        let changed = build(&["Bin\\Game.exe", "Data\\new.pak"]);

        // No manifest of the installed build: the new files go in and nothing is removed.
        apply(&dir, &stage, &new, &changed, b"listing").unwrap();
        assert_eq!(fs::read(dir.join("Bin").join("Game.exe")).unwrap(), b"v2");
        assert_eq!(fs::read(dir.join("Data").join("new.pak")).unwrap(), b"new");
        assert_eq!(fs::read(dir.join("Bin").join("same.dll")).unwrap(), b"same");
        assert_eq!(fs::read(dir.join("save.dat")).unwrap(), b"player");
        assert!(dir.join("Bin").join("old.dll").is_file() && dir.join("Empty").is_dir());
        assert_eq!(fs::read(dir.join(amazon_games::BUILD_MANIFEST)).unwrap(), b"listing");
        assert_eq!(fs::read_to_string(dir.join(PREFIX)).unwrap(), "amazon:game");
        assert!(!stage.exists());

        // A file still waiting in the stage stops nothing that already moved: the next try
        // has only that one left.
        fs::create_dir_all(&stage).unwrap();
        let missing = build(&["Bin\\Game.exe"]);
        assert_eq!(apply(&dir, &stage, &new, &missing, b"next"), Err(WRITE.into()));
        assert_eq!(fs::read(dir.join("Bin").join("Game.exe")).unwrap(), b"v2");
        assert_eq!(fs::read(dir.join(amazon_games::BUILD_MANIFEST)).unwrap(), b"listing");
        assert!(stage.is_dir());
        fs::remove_dir_all(root).unwrap();
    }
}
