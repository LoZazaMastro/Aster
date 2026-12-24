use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::model::{Art, Game};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sources {
    pub steam: bool,
    pub epic: bool,
    pub gog: bool,
    pub xbox: bool,
    pub ubisoft: bool,
    pub amazon: bool,
    pub ea: bool,
    pub battlenet: bool,
    pub itch: bool,
}

impl Default for Sources {
    fn default() -> Self {
        Sources { steam: true, epic: true, gog: true, xbox: true, ubisoft: true,
            amazon: true, ea: true, battlenet: true, itch: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub sources: Sources,
    pub steamgriddb_key: String,
    pub sounds: bool,
    pub minimize_on_launch: bool,
    /// Muted trailers behind the focused game on Home.
    pub trailers: bool,
    /// Interface language ("en", "fr"); empty follows Windows.
    pub language: String,
    /// The Game Pass tab: the catalog is public, so it's on until the player hides it.
    pub game_pass: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aster: Option<serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            sources: Sources::default(),
            steamgriddb_key: String::new(),
            sounds: true,
            minimize_on_launch: true,
            trailers: false,
            language: String::new(),
            game_pass: true,
            aster: Some(serde_json::from_str(include_str!("../../src/firstRun.json"))
                .expect("Invalid first-run settings")),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GameMeta {
    pub favorite: bool,
    pub hidden: bool,
    /// Minutes Aster measured itself, summed across sessions.
    pub tracked_minutes: u64,
    pub last_played: Option<i64>,
    pub added_at: Option<i64>,
    /// Completion of a witnessed install, independent of the first library scan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_at: Option<i64>,
    /// Images the player picked, shown ahead of everything the stores offer.
    pub art: Art,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub association: Option<GameAssociation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// «Sort as» (Steam's name for it): alphabetical order uses it instead of the title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_as: Option<String>,
    /// The player's own note for the game («Tag»), shown over its cover in the Library.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emulation_graphics: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emulation_catalog: Option<EmulationCatalogMatch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmulationCatalogMatch {
    pub id: u64,
    pub console: String,
    pub title: String,
    pub year: Option<u16>,
}

impl GameMeta {
    pub fn displayed_title(&self) -> Option<&str> {
        self.display_name.as_deref().or_else(|| self.association.as_ref().map(|entry| entry.title.as_str()))
    }
}

/// Where a corrected association points. Associations saved before sources existed carry no
/// source and are Steam's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssociationSource {
    #[default]
    Steam,
    Xbox,
    Playstation,
    Nintendo,
    Gog,
    Epic,
    Ign,
    Igdb,
    Launchbox,
    Wikipedia,
}

impl AssociationSource {
    pub fn name(self) -> &'static str {
        match self {
            Self::Steam => "steam", Self::Xbox => "xbox", Self::Playstation => "playstation", Self::Nintendo => "nintendo",
            Self::Gog => "gog", Self::Epic => "epic", Self::Ign => "ign", Self::Igdb => "igdb",
            Self::Launchbox => "launchbox", Self::Wikipedia => "wikipedia",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameAssociation {
    #[serde(default)]
    pub source: AssociationSource,
    /// The Steam app id; 0 for the other sources, which use `key`.
    #[serde(default)]
    pub id: u32,
    /// The Xbox Store product id, the PlayStation Store concept or product id, or the IGN slug.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
}

impl GameAssociation {
    pub fn steam(id: u32, title: String, year: Option<u16>) -> Self {
        Self { source: AssociationSource::Steam, id, key: None, title, year }
    }

    /// The Steam app this association stands for: only Steam associations drive Steam's art,
    /// genres and store page.
    pub fn steam_id(&self) -> Option<u32> {
        (self.source == AssociationSource::Steam && self.id > 0).then_some(self.id)
    }

    pub fn checked(self) -> Result<Self, String> {
        let invalid = || "Invalid game association".to_string();
        let title = self.title.trim();
        if title.is_empty() || title.chars().count() > 180 || title.chars().any(char::is_control) {
            return Err(invalid());
        }
        let (id, key) = match self.source {
            AssociationSource::Steam => {
                if self.id == 0 { return Err(invalid()); }
                (self.id, None)
            }
            _ => {
                let key = self.key.as_deref().map(str::trim).unwrap_or_default();
                if key.is_empty() || key.len() > 160 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
                    return Err(invalid());
                }
                if self.source == AssociationSource::Igdb
                    && (key.len() > 16 || !key.bytes().all(|byte| byte.is_ascii_digit()) || key.parse::<u64>().unwrap_or(0) == 0) {
                    return Err(invalid());
                }
                (0, Some(key.to_owned()))
            }
        };
        Ok(Self {
            source: self.source,
            id,
            key,
            title: title.to_owned(),
            year: self.year.filter(|year| (1970..=2100).contains(year)),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomGame {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rom_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emulator_profile: Option<String>,
    /// For shortcuts: the exe they point at, which is what shows up as a running process.
    #[serde(default)]
    pub target: Option<String>,
}

/// Store sign-ins. Kept out of `Settings` so tokens never travel to the UI, and encrypted on
/// disk (see [`secret`]).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Accounts {
    /// Aster observed the official Discord client enter the signed-in workspace.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub discord_linked: bool,
    /// Signed in to Steam in Aster's WebView; the session itself lives in its cookie jar.
    pub steam_signed_in: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steam_account_id: Option<u64>,
    /// Changes on relink, not when the same player's session expires.
    pub steam_revision: u32,
    /// Signed in by the QR approval: the web session has no refresh cookie of Steam's and is
    /// renewed from the download session, so the two can only end together, with Sign out.
    /// Absent in profiles signed in on Steam's page, which keep Steam's own refresh.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub steam_qr: bool,
    /// Paired with the catalog, including after a partial profile restore.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) steam_catalog_tag: Option<[u8; 16]>,
    /// Legacy Web API token, retained for loading old profiles.
    #[serde(with = "secret")]
    pub steam_token: String,
    /// Microsoft refresh token for Xbox Live; rotated on every use.
    #[serde(with = "secret")]
    pub xbox_refresh: String,
    /// Which sign-in the refresh token belongs to: 0 Aster's own registration (profiles from before 1.1.1),
    /// 1 the one Microsoft lists the account's purchases for.
    pub xbox_client: u8,
    pub xbox_gamertag: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub stremio_session: String,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub external_store_sessions: HashMap<String, String>,
    /// Local identity of each link, independent of the rotating OAuth token.
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub external_store_links: HashMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gog_galaxy_account: Option<String>,
    /// The Ubisoft account's session (JSON, sealed on disk) from Aster's own sign-in, for the
    /// games Aster installs itself (ubisoft_direct/). Apart from external_store_sessions, so the
    /// library linked from Ubisoft Connect or Playnite keeps syncing as before.
    #[serde(with = "secret", default, skip_serializing_if = "String::is_empty")]
    pub ubisoft_session: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub amazon_linked: bool,
    /// Epic through the Legendary client in earlier versions; Epic now signs in with
    /// external_store_sessions. Read so old settings load, never written again.
    #[serde(default, skip_serializing)]
    #[allow(dead_code)]
    pub legendary_linked: bool,
    #[serde(skip_serializing_if = "std::collections::HashSet::is_empty")]
    pub linked_catalogs: std::collections::HashSet<String>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub artwork_secrets: HashMap<String, String>,
    pub retro_user: String,
    #[serde(with = "secret")]
    pub retro_key: String,
    /// RetroAchievements login token for the emulators (E59); the password itself is never kept.
    #[serde(with = "secret", default)]
    pub retro_token: String,
    /// Cached XSTS token, good for about a day.
    pub xbox_session: crate::accounts::XboxSession,
}

impl Accounts {
    pub(crate) fn has_external_library(&self, provider: &str) -> bool {
        match provider {
            "amazon" => self.amazon_linked,
            "ea" => self.linked_catalogs.contains(crate::ea_library::LINKED) || self.linked_catalogs.contains("ea"),
            "gog" if self.gog_galaxy_account.is_some() => true,
            "ubisoft" if !self.ubisoft_session.is_empty() => true,
            _ => self.linked_catalogs.contains(provider) || self.external_store_sessions.contains_key(provider),
        }
    }
}

/// Everything the user created: lost data here is lost for good.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UserData {
    pub settings: Settings,
    pub meta: HashMap<String, GameMeta>,
    pub custom: Vec<CustomGame>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub linked_game_folders: Vec<crate::linked_folders::FolderLink>,
    pub success_story_profiles: HashMap<String, std::path::PathBuf>,
    pub rpcs3_trophy_folder: String,
    pub retro_games: HashMap<String, u32>,
    pub accounts: Accounts,
    /// The Apps tab: apps the player added, and known ones that joined by themselves.
    pub apps: Vec<crate::apps::AppEntry>,
    /// Apps the player took off the tab, by what launches them, so they don't come back.
    pub dismissed_apps: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ResolvedArt {
    pub art: Art,
    pub steam_app_id: Option<u32>,
    pub at: i64,
    /// Looked up with the other names a game added from the PC goes by (local_metadata.rs), not
    /// its shown name alone. Entries saved before then are looked up once more.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub aliases: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub emulation_checked: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MeasuredSize {
    pub bytes: Option<u64>,
    pub at: i64,
}

/// Rebuildable data: the last scan and lookups against online services.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Cache {
    pub library: Vec<Game>,
    pub asset_dirs: Vec<PathBuf>,
    pub art: HashMap<String, ResolvedArt>,
    pub covers: HashMap<String, crate::cover_cache::SavedCovers>,
    pub details: HashMap<u32, serde_json::Value>,
    /// Last good answer from each store account, used when it can't be reached.
    pub owned_steam: Vec<crate::accounts::OwnedSteam>,
    pub steam_revision: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) steam_catalog_tag: Option<[u8; 16]>,
    pub owned_xbox: Vec<crate::accounts::XboxTitle>,
    pub owned_external: HashMap<String, Vec<Game>>,
    /// Install folder sizes for stores that don't report one, by install folder.
    pub sizes: HashMap<String, MeasuredSize>,
    pub gamepass: crate::gamepass::Catalog,
    pub steam_facts: crate::steam_store::Facts,
    /// Merged pages of games added from the PC, by game id (local_metadata.rs).
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub local_meta: HashMap<String, crate::local_metadata::LocalPage>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub linked_cover_sources: HashMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub linked_cover_associations: HashMap<String, String>,
}

pub struct AppState {
    dir: PathBuf,
    pub user: Mutex<UserData>,
    pub cache: Mutex<Cache>,
    /// Explicit removals during this session, so an already queued settings save
    /// cannot reattach media to one of them.
    pub(crate) removed_custom_media: Mutex<HashSet<String>>,
    /// Games running now, oldest first, including a launch still waiting for its process.
    pub running: Mutex<Vec<crate::launcher::Running>>,
    /// What "Add an app" offered last: adding takes an app from here, never a path from the UI.
    pub app_choices: Mutex<Vec<crate::apps::AppEntry>>,
}

const USER_FILE: &str = "user.json";
const CACHE_FILE: &str = "cache.json";

impl AppState {
    pub fn load(dir: PathBuf) -> Self {
        let user: UserData = read_json(&dir.join(USER_FILE));
        let mut cache: Cache = read_json(&dir.join(CACHE_FILE));
        crate::accounts::reconcile_steam_catalog(&mut cache, &user.accounts);
        let state = AppState {
            user: Mutex::new(user),
            cache: Mutex::new(cache),
            removed_custom_media: Mutex::new(HashSet::new()),
            running: Mutex::new(Vec::new()),
            app_choices: Mutex::new(Vec::new()),
            dir,
        };
        {
            let mut user = state.user.lock().unwrap();
            if recover_confirmed_plays(&state.dir, &mut user) {
                state.save_user(&user);
            }
        }
        // Tokens saved by older versions are plain text: encrypt them right away.
        if secret::found_plain() {
            state.save_user(&state.user.lock().unwrap());
            crate::log::info("account tokens encrypted");
        }
        state
    }

    /// Copies of image files the player picked as art, so they outlive the originals.
    pub fn art_dir(&self) -> PathBuf {
        self.dir.join("art")
    }

    /// Aster's data folder, `%LOCALAPPDATA%\Aster\Data` (paths.rs).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where app icons taken from programs and sites are kept.
    pub fn icons_dir(&self) -> PathBuf {
        self.dir.join("icons")
    }

    pub fn save_user(&self, user: &UserData) {
        write_json(&self.dir.join(USER_FILE), user);
    }

    pub fn save_user_checked(&self, user: &UserData) -> Result<(), String> {
        let path = self.dir.join(USER_FILE);
        let bytes = serde_json::to_vec(user).map_err(|error| error.to_string())?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, bytes).and_then(|()| fs::rename(&tmp, path))
            .map_err(|_| "Could not save changes".into())
    }

    /// Several saves close together become one: the file grows with the library (15 MB for a thousand games), and
    /// every page read in the background used to write it whole while everything else waited for the cache.
    pub fn save_cache(&self, cache: &Cache) {
        if CACHE_WRITER.load(Ordering::Acquire) { CACHE_CHANGED.store(true, Ordering::Release); }
        else { write_json(&self.dir.join(CACHE_FILE), cache); }
    }

    /// Writes what is still waiting. The cache is held only while it is read, not while the disk writes.
    fn flush_cache(&self, patience: Duration) {
        let _one = CACHE_WRITE.lock().unwrap_or_else(|error| error.into_inner());
        if !CACHE_CHANGED.load(Ordering::Acquire) { return; }
        let asked = Instant::now();
        let bytes = loop {
            match self.cache.try_lock() {
                Ok(cache) => {
                    CACHE_CHANGED.store(false, Ordering::Release);
                    break serde_json::to_vec(&*cache);
                }
                Err(std::sync::TryLockError::Poisoned(cache)) => {
                    CACHE_CHANGED.store(false, Ordering::Release);
                    break serde_json::to_vec(&**cache.get_ref());
                }
                Err(std::sync::TryLockError::WouldBlock) if asked.elapsed() < patience => std::thread::sleep(Duration::from_millis(5)),
                Err(std::sync::TryLockError::WouldBlock) => return,
            }
        };
        if let Ok(bytes) = bytes { write_bytes(&self.dir.join(CACHE_FILE), &bytes); }
    }
}

static CACHE_WRITER: AtomicBool = AtomicBool::new(false);
static CACHE_CHANGED: AtomicBool = AtomicBool::new(false);
static CACHE_WRITE: Mutex<()> = Mutex::new(());
const CACHE_WRITE_EVERY: Duration = Duration::from_secs(5);

/// From here on the cache is written at most every few seconds, by a thread of its own.
pub fn write_cache_in_background(app: &tauri::AppHandle) {
    use tauri::Manager;
    let app = app.clone();
    let started = std::thread::Builder::new().name("cache-writer".into()).spawn(move || loop {
        std::thread::sleep(CACHE_WRITE_EVERY);
        app.state::<AppState>().flush_cache(CACHE_WRITE_EVERY);
    });
    CACHE_WRITER.store(started.is_ok(), Ordering::Release);
}

/// Aster is closing: what waits is written now, and later saves go straight to the disk.
pub fn finish_cache(app: &tauri::AppHandle) {
    use tauri::Manager;
    CACHE_WRITER.store(false, Ordering::Release);
    if let Some(state) = app.try_state::<AppState>() { state.flush_cache(Duration::from_secs(2)); }
}

/// Account tokens in `user.json`, encrypted with DPAPI for the signed-in Windows user, so a
/// copy of the file is useless elsewhere. Plain values from before still load, and are
/// encrypted on the next save. Elsewhere (development on macOS) they stay plain.
pub mod secret {
    use std::sync::atomic::{AtomicBool, Ordering};

    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};

    const PREFIX: &str = "dpapi:";
    static PLAIN: AtomicBool = AtomicBool::new(false);

    /// Whether anything loaded so far was stored in plain text.
    pub fn found_plain() -> bool {
        cfg!(windows) && PLAIN.load(Ordering::Relaxed)
    }

    pub fn seal(value: &str) -> Option<String> {
        protect(value.as_bytes()).map(|bytes| format!("{PREFIX}{}", STANDARD.encode(bytes)))
    }

    pub fn open_sealed(value: &str) -> Option<String> {
        let bytes = STANDARD.decode(value.strip_prefix(PREFIX)?).ok()?;
        String::from_utf8(unprotect(&bytes)?).ok()
    }

    pub fn serialize<S: Serializer>(value: &str, s: S) -> Result<S::Ok, S::Error> {
        if value.is_empty() {
            return s.serialize_str("");
        }
        match protect(value.as_bytes()) {
            Some(blob) => s.serialize_str(&format!("{PREFIX}{}", STANDARD.encode(blob))),
            // Better on disk as it was than signed out.
            None => s.serialize_str(value),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let raw = String::deserialize(d)?;
        Ok(match raw.strip_prefix(PREFIX) {
            // Unreadable here (another user or PC): as good as signed out.
            Some(blob) => STANDARD.decode(blob).ok().and_then(|b| unprotect(&b)).and_then(|b| String::from_utf8(b).ok()).unwrap_or_default(),
            None => {
                if !raw.is_empty() {
                    PLAIN.store(true, Ordering::Relaxed);
                }
                raw
            }
        })
    }

    #[cfg(windows)]
    fn crypt(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
        let ok = unsafe {
            if encrypt {
                CryptProtectData(&input, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            } else {
                CryptUnprotectData(&input, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            }
        };
        if ok == 0 || out.pbData.is_null() {
            crate::log::warn(&format!("DPAPI {} failed", if encrypt { "encryption" } else { "decryption" }));
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe { LocalFree(out.pbData as _) };
        Some(bytes)
    }

    #[cfg(windows)]
    pub(crate) fn protect(data: &[u8]) -> Option<Vec<u8>> {
        crypt(data, true)
    }

    #[cfg(windows)]
    pub(crate) fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        crypt(data, false)
    }

    #[cfg(not(windows))]
    fn protect(_: &[u8]) -> Option<Vec<u8>> {
        None
    }

    #[cfg(not(windows))]
    fn unprotect(_: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

/// Older builds recorded activity only when a game closed. Their window-ready and
/// completed-session records can establish the last play, but never a missing duration.
fn recover_confirmed_plays(dir: &Path, user: &mut UserData) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let mut changed = false;
    // The log has its own folder now (paths.rs); a data folder that still has one is read too.
    let logs = crate::paths::get().logs();
    let folders: Vec<&Path> = if logs == dir { vec![dir] } else { vec![dir, logs] };
    for path in folders.iter().flat_map(|folder| ["aster.old.log", "aster.log"].map(|name| folder.join(name))) {
        let Ok(mut file) = fs::File::open(path) else { continue };
        let Ok(metadata) = file.metadata() else { continue };
        let offset = metadata.len().saturating_sub(4 * 1024 * 1024);
        if file.seek(SeekFrom::Start(offset)).is_err() { continue; }
        let mut bytes = Vec::new();
        if file.take(4 * 1024 * 1024).read_to_end(&mut bytes).is_err() { continue; }
        let text = String::from_utf8_lossy(&bytes);
        changed |= apply_confirmed_plays(&text, user, crate::model::now());
    }
    changed
}

fn apply_confirmed_plays(log: &str, user: &mut UserData, now: i64) -> bool {
    let mut changed = false;
    for line in log.lines() {
        let Some((timestamp, message)) = line.split_once(" INFO  ") else { continue };
        let Some(at) = timestamp.parse::<i64>().ok().filter(|time| (1..=now).contains(time)) else { continue };
        let id = if let Some(ready) = message.strip_prefix("launch window ready ") {
            ready.rsplit_once(" pid=").map(|(id, _)| id)
        } else {
            message.strip_prefix("session end ").and_then(|event| event.rsplit_once(" after "))
                .filter(|(_, seconds)| seconds.strip_suffix('s').and_then(|s| s.parse::<u64>().ok()).is_some_and(|value| value > 0))
                .map(|(id, _)| id)
        };
        if let Some(meta) = id.and_then(|id| user.meta.get_mut(id)) {
            if meta.last_played.unwrap_or_default() < at {
                meta.last_played = Some(at);
                changed = true;
            }
        }
    }
    changed
}

fn read_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(bytes) = fs::read(path) else { return T::default() };
    match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(error) => {
            // The next save would replace a file that can't be read with empty settings:
            // keep it aside so nothing is lost for good.
            if !bytes.is_empty() {
                let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let aside = path.with_extension(format!("corrupt-{stamp}.json"));
                let kept = fs::rename(path, &aside).is_ok();
                crate::log::warn(&format!("{} could not be read ({error}); kept aside: {kept}",
                    path.file_name().unwrap_or_default().to_string_lossy()));
            }
            T::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_association_is_steam_and_other_sources_need_a_key() {
        let legacy: GameAssociation = serde_json::from_str(r#"{"id":271590,"title":"GTA V","year":2015}"#).unwrap();
        assert_eq!(legacy.source, AssociationSource::Steam);
        assert_eq!(legacy.checked().unwrap().steam_id(), Some(271590));
        let ign: GameAssociation = serde_json::from_value(serde_json::json!({"source":"ign","id":9,"key":"dirt-5","title":"DIRT 5"})).unwrap();
        let ign = ign.checked().unwrap();
        assert_eq!((ign.id, ign.steam_id(), ign.key.as_deref()), (0, None, Some("dirt-5")));
        let keyless: GameAssociation = serde_json::from_value(serde_json::json!({"source":"xbox","id":0,"title":"Forza"})).unwrap();
        assert!(keyless.checked().is_err());
    }

    #[test]
    fn interrupted_and_completed_sessions_survive_reopening_the_profile() {
        let dir = std::env::temp_dir().join(format!("aster-history-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        let first = "xbox:PlayStack.Balatro_3wcqaesafpzfy";
        let second = "xbox:Microsoft.ForteBaseGame_8wekyb3d8bbwe";
        let mut user = UserData::default();
        user.meta.entry(first.into()).or_default().tracked_minutes = 54;
        user.meta.get_mut(first).unwrap().last_played = Some(1795790265);
        user.meta.entry(second.into()).or_default();
        fs::write(dir.join(USER_FILE), serde_json::to_vec(&user).unwrap()).unwrap();
        fs::write(dir.join("aster.log"), format!(
            "1795641774 INFO  session end {first} after 1712s\n1795790265 INFO  session end {first} after 1524s\n1795792633 INFO  session start {second} (from aster: true)\n1795792672 INFO  launch window ready {second} pid=99 fullscreen=true faded=true\n"
        )).unwrap();
        for _ in 0..2 {
            let state = AppState::load(dir.clone());
            let user = state.user.lock().unwrap();
            assert_eq!((user.meta[first].tracked_minutes, user.meta[first].last_played), (54, Some(1795790265)));
            assert_eq!((user.meta[second].tracked_minutes, user.meta[second].last_played), (0, Some(1795792672)));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn interrupted_play_recovers_once_without_inventing_minutes() {
        let mut user = UserData::default();
        user.meta.entry("xbox:game".into()).or_default().tracked_minutes = 54;
        let log = "100 INFO  session start xbox:game (from aster: true)\n110 INFO  launch window ready xbox:game pid=15 fullscreen=true faded=true\n120 INFO  session end xbox:game after 0s\n125 INFO  launch window ready xbox:unknown pid=15\n180 INFO  session end xbox:game after 18s";
        assert!(apply_confirmed_plays(log, &mut user, 150));
        assert_eq!(user.meta["xbox:game"].last_played, Some(110));
        assert!(!apply_confirmed_plays(log, &mut user, 150));
        assert!(apply_confirmed_plays(log, &mut user, 200));
        assert_eq!(user.meta["xbox:game"].tracked_minutes, 54);
        assert_eq!(user.meta.len(), 1);
    }

    #[test]
    fn audio_defaults_leave_explicit_settings_off() {
        let fresh: UserData = serde_json::from_str("{}").unwrap();
        assert!(fresh.settings.sounds);
        assert!(!fresh.settings.trailers);
        assert!(fresh.settings.language.is_empty() && fresh.settings.steamgriddb_key.is_empty());
        let preferences = fresh.settings.aster.unwrap();
        for key in ["accent", "theme", "weatherCity", "newsTopics", "newsFeeds", "emulation",
            "installFolder", "musicFolder", "musicMixChannels", "musicEqualizer", "gameMedia",
            "gameDualSenseAsXbox", "gameXboxPadType", "gamingStartupProcesses", "cinemaDownloadFolder", "homeMedia"] {
            assert!(preferences.get(key).is_none(), "Unexpected first-run field {key}");
        }
        assert_eq!(preferences["cinemaEngine"]["cacheSeconds"], 120);
        assert_eq!(preferences["cinemaEngine"]["passthrough"], serde_json::json!([]));
        assert_eq!(preferences["cinemaCaptions"]["automaticMode"], "foreign");
        assert_eq!(preferences["interfaceMusic"]["enabled"], true);
        assert_eq!(preferences["gameThemeNormalize"], true);
        assert_eq!(preferences["gameThemeAppMix"], true);

        let saved = serde_json::json!({"settings": {"sounds": false, "aster": {
            "interfaceMusic": { "enabled": false },
            "gameThemeNormalize": false,
            "gameThemeAppMix": false,
        }}});
        let reloaded: UserData = serde_json::from_value(saved.clone()).unwrap();
        assert!(!reloaded.settings.sounds);
        assert_eq!(serde_json::to_value(reloaded).unwrap()["settings"]["aster"], saved["settings"]["aster"]);
    }

    #[test]
    fn keeps_tokens_secret() {
        let mut user = UserData::default();
        user.accounts.steam_token = "steam-jwt".into();
        user.accounts.xbox_refresh = "M.refresh".into();
        user.accounts.xbox_session.token = "xsts".into();
        let json = serde_json::to_string(&user).unwrap();
        if cfg!(windows) {
            assert!(!json.contains("steam-jwt") && !json.contains("M.refresh") && !json.contains("\"xsts\""));
        }
        let back: UserData = serde_json::from_str(&json).unwrap();
        assert_eq!(back.accounts.steam_token, "steam-jwt");
        assert_eq!(back.accounts.xbox_refresh, "M.refresh");
        assert_eq!(back.accounts.xbox_session.token, "xsts");

        // Plain values from older versions load as they are; broken blobs mean signed out.
        let old: UserData = serde_json::from_str(r#"{"accounts":{"steamToken":"plain","xboxRefresh":"dpapi:!!"}}"#).unwrap();
        assert_eq!(old.accounts.steam_token, "plain");
        assert_eq!(old.accounts.xbox_refresh, "");
    }
}

/// Writes through a temp file so a crash mid-write never truncates the original.
pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) {
    if let Ok(bytes) = serde_json::to_vec(value) { write_bytes(path, &bytes); }
}

fn write_bytes(path: &Path, bytes: &[u8]) {
    let tmp = path.with_extension("json.tmp");
    // Flushed to the disk before it takes the original's place: a power cut must not leave an empty file.
    let written = fs::File::create(&tmp).and_then(|mut file| {
        use std::io::Write;
        file.write_all(bytes)?;
        // The large cache can be rebuilt and is written often; settings can't.
        if bytes.len() < 1024 * 1024 { file.sync_all() } else { Ok(()) }
    });
    if written.is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}
