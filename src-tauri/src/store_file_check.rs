//! Checks the files of an Epic or GOG game Aster installed, and repairs the ones that differ.
//!
//! The check needs nothing from the store: every install ends with an inventory of the store's
//! files and their digests, and the folder is read against it. Files the inventory doesn't list
//! (saves, settings, mods) are the player's and are never read or touched.
//!
//! A file that differs is fetched again from the build that is installed, as Legendary and gogdl
//! repair a game from the installed build's manifest, into a folder of its own beside the game.
//! It replaces the installed one only when it is the very file the inventory lists, so a repair
//! can never mix in a file of another build. What can't be fetched that way stays as it is, and
//! the player is told the files differ.
use super::*;

const CLOSE: &str = "Close the game first";

/// What a check found, for the notice the page shows.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Checked {
    id: String,
    bad: usize,
    repaired: usize,
    ok: bool,
}

/// Whether `path` is the file the inventory lists under `expected`. A file that is missing or
/// can't be read is not.
fn same_file(path: &Path, expected: &str, cancel: &AtomicBool) -> Result<bool, Failure> {
    if !ordinary(path) || !path.is_file() { return Ok(false); }
    let digest = if expected.len() == 40 { digest_with::<sha1::Sha1>(path, cancel) } else { digest_with::<Sha256>(path, cancel) };
    match digest {
        Ok(digest) => Ok(digest.eq_ignore_ascii_case(expected)),
        Err(error) if error.is(Code::StoreCanceled) => Err(error),
        Err(_) => Ok(false),
    }
}

/// The inventory's files that are missing from `dir` or no longer what was installed, by their
/// inventory name. `report` gets the bytes read so far and the bytes to read.
fn differing(dir: &Path, inventory: &Inventory, cancel: &AtomicBool, report: &mut dyn FnMut(u64, u64)) -> Result<Vec<String>, Failure> {
    let sizes: Vec<u64> = inventory.keys().map(|name| fs::metadata(dir.join(name)).map_or(0, |info| info.len())).collect();
    let total: u64 = sizes.iter().sum();
    let mut read = 0u64;
    let mut bad = Vec::new();
    for ((name, expected), size) in inventory.iter().zip(sizes) {
        if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
        if !same_file(&dir.join(name), expected, cancel)? { bad.push(name.clone()); }
        read += size;
        report(read, total);
    }
    Ok(bad)
}

/// Where a file of the game goes: inside `dir`, through plain folders only, and never onto
/// something that isn't a plain file.
fn destination(dir: &Path, name: &str) -> Option<PathBuf> {
    let parts = crate::epic_manifest::safe_relative(name)?;
    let mut path = dir.to_owned();
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        let last = index + 1 == parts.len();
        match fs::symlink_metadata(&path) {
            Ok(info) if crate::replaced_media::reparse_point(&info) || info.is_dir() == last => return None,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some(path)
}

/// Moves each fetched file into the game's folder, in the place of the one that differs, when
/// it is the very file the inventory lists. Returns how many went in. A file that can't be
/// replaced (another program holds it) stays as it was.
fn put_back(stage: &Path, dir: &Path, inventory: &Inventory, fetched: &[String], bad: &HashSet<String>, cancel: &AtomicBool) -> Result<usize, Failure> {
    let mut done = HashSet::new();
    for name in fetched {
        if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
        let from = stage.join(name.replace('\\', "/"));
        let Ok((_, key)) = relative(stage, &from) else { continue };
        if !bad.contains(&key) || done.contains(&key) { continue; }
        let Some(expected) = inventory.get(&key) else { continue };
        if !same_file(&from, expected, cancel)? { continue; }
        let Some(to) = destination(dir, name) else { continue };
        if to.parent().is_some_and(|parent| fs::create_dir_all(parent).is_err()) { continue; }
        // One step: the game never has half a file, and the old one goes only as the new arrives.
        if fs::rename(&from, &to).is_ok() { done.insert(key); }
    }
    Ok(done.len())
}

/// Fetches the differing files from the installed build and puts them in. Returns how many
/// were repaired.
async fn repair(app: &AppHandle, g: &Game, store: Store, dir: &Path, row: &Value, inventory: &Inventory,
    bad: &[String], cancel: &Arc<AtomicBool>) -> Result<usize, Failure> {
    if !signed_in(app, g) { return Err(BAD.into()); }
    let root = install_roots(app).into_iter().find(|base| checked_path(base, g, row).as_deref() == Some(dir)).ok_or(BAD)?;
    // The same kind of folder an update is prepared in: on the game's drive, removed when this
    // ends, and cleared by the sweep if Aster stops half way.
    let (stage, _) = Staging::new(g, &root)?;
    let wanted: HashSet<String> = bad.iter().cloned().collect();
    progress(app, g, "downloading", 0.0, 0, 0, None);
    let mut last = Instant::now();
    let mut report = |percent: f32, done: u64, total: u64| {
        if last.elapsed().as_millis() >= 250 {
            last = Instant::now();
            progress(app, g, "downloading", percent.min(99.9), done, total, None);
        }
    };
    let fetched = install::for_transfer(app, &g.id, async {
        match store {
            Store::Epic => crate::epic_install::fetch_installed_files(app, g, row, &stage.dir, &wanted, cancel, &mut report).await,
            Store::Gog => crate::gog_install::fetch_installed_files(app, g, row, &stage.dir, &wanted, cancel, &mut report).await,
            Store::Amazon | Store::Ubisoft => Err(BAD.into()),
        }
    }).await;
    let result = match fetched {
        Ok(_) if game_running(app, g, dir) => Err(CLOSE.into()),
        Ok(fetched) => {
            let (stage, dir, inventory, stopped) = (stage.dir.clone(), dir.to_owned(), inventory.clone(), Arc::clone(cancel));
            tauri::async_runtime::spawn_blocking(move || put_back(&stage, &dir, &inventory, &fetched, &wanted, &stopped))
                .await.map_err(|_| WRITE).and_then(|done| done)
        }
        Err(error) => Err(error),
    };
    drop(stage);
    // The folders made for the stage go with it; they stay when the game itself lives there.
    let versions = root.join(&g.source).join(".aster-versions");
    let game_versions = versions.join(&g.source_id);
    if ordinary(&versions) && ordinary(&game_versions) {
        let _ = fs::remove_dir(&game_versions);
        let _ = fs::remove_dir(&versions);
    }
    result
}

async fn run_check(app: &AppHandle, g: &Game, store: Store, cancel: &Arc<AtomicBool>) -> Result<Checked, Failure> {
    let _store = store.wait(cancel, &g.id).await?;
    let (dir, row) = managed_row(app, g).ok_or(BAD)?;
    if game_running(app, g, &dir) { return Err(CLOSE.into()); }
    if !owns_tree(&dir, &g.id) { return Err(BAD.into()); }
    progress(app, g, "installing", 0.0, 0, 0, None);
    install::show_phase(app, &g.id, Some(install::Phase::Verifying));
    // Reading a whole game takes minutes: it happens off the async threads, and stops at the
    // player's cancel between two blocks of a file.
    let (inventory, bad) = {
        let (dir, stopped, app, g) = (dir.clone(), Arc::clone(cancel), app.clone(), g.clone());
        tauri::async_runtime::spawn_blocking(move || {
            let inventory = read_inventory(&dir).ok_or(BAD)?;
            let mut last = Instant::now();
            let bad = differing(&dir, &inventory, &stopped, &mut |read, total| {
                if total > 0 && last.elapsed().as_millis() >= 250 {
                    last = Instant::now();
                    progress(&app, &g, "installing", (read as f64 / total as f64 * 100.0).min(99.9) as f32, read, total, None);
                }
            })?;
            Ok::<_, Failure>((inventory, bad))
        }).await.map_err(|_| Failure::from(BAD))??
    };
    if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
    let count = bad.len();
    if count == 0 { return Ok(Checked { id: g.id.clone(), bad: 0, repaired: 0, ok: true }); }
    let repaired = match repair(app, g, store, &dir, &row, &inventory, &bad, cancel).await {
        Ok(repaired) => repaired,
        Err(error) if error.is(Code::StoreCanceled) => return Err(error),
        // Nothing was replaced: the check's answer stands, and the player is told the files differ.
        Err(error) => {
            crate::failure::warn(error.code.or(Code::StoreUpdateFailed), &format!("install {} file repair not done: {error}", g.id));
            0
        }
    };
    Ok(Checked { id: g.id.clone(), bad: count, repaired, ok: repaired == count })
}

/// Whether Aster can check this game's files: an Epic or GOG game it installed itself, with the
/// inventory of that install in its folder.
pub(crate) fn can_check_files(app: &AppHandle, g: &Game) -> bool {
    matches!(provider(g), Some(Store::Epic | Store::Gog))
        && managed_row(app, g).is_some_and(|(dir, _)| ordinary(&dir.join(INVENTORY)))
}

/// Checks the files of an Epic or GOG game Aster installed and downloads again only what differs,
/// through the store queue. Progress comes as "install-progress"; the result as
/// "ubisoft-files-checked", the one event the page shows a file check's result from.
pub(crate) fn start_file_check(app: &AppHandle, g: &Game) -> Result<(), String> {
    let store = provider(g).filter(|store| matches!(store, Store::Epic | Store::Gog)).ok_or(BAD)?;
    if !can_check_files(app, g) { return Err(BAD.into()); }
    if app.state::<AppState>().running.lock().unwrap().iter().any(|r| r.id == g.id) { return Err(CLOSE.into()); }
    let source = if store == Store::Epic { "epic" } else { "gog" };
    let token = Arc::new(AtomicBool::new(false));
    let ticket = {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&g.id) { return Err(install::TRANSFER_BUSY.into()); }
        jobs.insert(g.id.clone(), token.clone());
        StoreTicket::enqueue(app, store, &g.id, Some(source))
    };
    let (app, g) = (app.clone(), g.clone());
    tauri::async_runtime::spawn(async move {
        let _job = GameOperation(Some(g.id.clone()));
        let result = match ticket.wait(&token).await {
            Ok(()) => run_check(&app, &g, store, &token).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(checked) => {
                crate::log::info(&format!("install {} files checked: {} differed, {} repaired", g.id, checked.bad, checked.repaired));
                progress(&app, &g, "done", 100.0, 0, 0, None);
                let _ = app.emit("ubisoft-files-checked", checked);
            }
            Err(error) if error.is(Code::StoreCanceled) => progress(&app, &g, "canceled", 0.0, 0, 0, None),
            Err(error) => {
                crate::failure::warn(error.code.or(Code::StoreUpdateFailed), &format!("install {} file check failed: {error}", g.id));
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

    fn folder(name: &str) -> PathBuf {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("aster-check-{name}-{}-{now}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    fn installed(dir: &Path) -> Inventory {
        fs::create_dir(dir.join("Data")).unwrap();
        fs::write(dir.join("Game.exe"), b"program").unwrap();
        fs::write(dir.join("Data").join("Level.pak"), b"level").unwrap();
        fs::write(dir.join("Data").join("Sound.pak"), b"sound").unwrap();
        let files = ["Game.exe".to_owned(), "Data/Level.pak".into(), "Data/Sound.pak".into()];
        record_inventory_blocking(dir, &files, &AtomicBool::new(false)).unwrap();
        read_inventory(dir).unwrap()
    }

    #[test]
    fn a_check_names_changed_and_missing_files_and_leaves_the_players_own_alone() {
        let dir = folder("differing");
        let inventory = installed(&dir);
        let still = AtomicBool::new(false);
        fs::write(dir.join("save.dat"), b"the player's").unwrap();
        let mut seen = (0, 0);
        assert!(differing(&dir, &inventory, &still, &mut |read, total| seen = (read, total)).unwrap().is_empty());
        assert_eq!(seen, (17, 17));
        fs::write(dir.join("Data").join("Level.pak"), b"lev3l").unwrap();
        fs::remove_file(dir.join("Game.exe")).unwrap();
        assert_eq!(differing(&dir, &inventory, &still, &mut |_, _| {}).unwrap(), ["data/level.pak", "game.exe"]);
        assert_eq!(differing(&dir, &inventory, &AtomicBool::new(true), &mut |_, _| {}), Err(Failure::canceled()));
        assert_eq!(fs::read(dir.join("save.dat")).unwrap(), b"the player's");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn digests_of_either_length_are_compared() {
        let dir = folder("digest");
        let path = dir.join("a.bin");
        fs::write(&path, b"payload").unwrap();
        let still = AtomicBool::new(false);
        assert!(same_file(&path, &format!("{:x}", Sha256::digest(b"payload")), &still).unwrap());
        assert!(same_file(&path, &format!("{:X}", sha1::Sha1::digest(b"payload")), &still).unwrap());
        assert!(!same_file(&path, &format!("{:x}", Sha256::digest(b"other")), &still).unwrap());
        assert!(!same_file(&dir.join("missing.bin"), &format!("{:x}", Sha256::digest(b"payload")), &still).unwrap());
        assert!(!same_file(&dir, &format!("{:x}", Sha256::digest(b"payload")), &still).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_installed_builds_own_file_replaces_one_that_differs() {
        let dir = folder("repair");
        let inventory = installed(&dir);
        let stage = folder("stage");
        fs::create_dir(stage.join("Data")).unwrap();
        // What was installed, a file of another build, and one nobody asked for.
        fs::write(stage.join("Data").join("Level.pak"), b"level").unwrap();
        fs::write(stage.join("Game.exe"), b"newer program").unwrap();
        fs::write(stage.join("Data").join("Sound.pak"), b"sound").unwrap();
        fs::write(dir.join("Data").join("Level.pak"), b"broken").unwrap();
        fs::remove_file(dir.join("Game.exe")).unwrap();
        fs::write(dir.join("Data").join("Sound.pak"), b"mine").unwrap();
        let bad = HashSet::from(["data/level.pak".to_owned(), "game.exe".into()]);
        let fetched = ["Data/Level.pak".to_owned(), "Game.exe".into(), "Data/Sound.pak".into(), "../outside".into()];
        let still = AtomicBool::new(false);
        assert_eq!(put_back(&stage, &dir, &inventory, &fetched, &bad, &AtomicBool::new(true)), Err(Failure::canceled()));
        assert_eq!(put_back(&stage, &dir, &inventory, &fetched, &bad, &still), Ok(1));
        assert_eq!(fs::read(dir.join("Data").join("Level.pak")).unwrap(), b"level");
        assert!(!dir.join("Game.exe").exists(), "a file of another build never goes in");
        assert_eq!(fs::read(dir.join("Data").join("Sound.pak")).unwrap(), b"mine", "a file the check didn't name stays");
        assert_eq!(differing(&dir, &inventory, &still, &mut |_, _| {}).unwrap(), ["data/sound.pak", "game.exe"]);
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(stage).unwrap();
    }

    #[test]
    fn a_repaired_file_goes_inside_the_game_onto_a_file_or_nothing() {
        let dir = folder("destination");
        fs::create_dir(dir.join("Data")).unwrap();
        fs::write(dir.join("Data").join("a.pak"), b"a").unwrap();
        assert_eq!(destination(&dir, "Data/a.pak"), Some(dir.join("Data").join("a.pak")));
        assert_eq!(destination(&dir, "Data\\New\\b.pak"), Some(dir.join("Data").join("New").join("b.pak")));
        // A folder where the file should be, a file where a folder should be, a way out.
        assert_eq!(destination(&dir, "Data"), None);
        assert_eq!(destination(&dir, "Data/a.pak/b.pak"), None);
        assert_eq!(destination(&dir, "../a.pak"), None);
        assert_eq!(destination(&dir, "C:/a.pak"), None);
        fs::remove_dir_all(dir).unwrap();
    }
}
