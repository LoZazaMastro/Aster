use std::path::PathBuf;
use crate::model::Game;

pub(super) fn database_path() -> Option<PathBuf> {
    if !cfg!(windows) { return None; }
    Some(PathBuf::from(std::env::var_os("ProgramData")?)
        .join("GOG.com/Galaxy/storage/galaxy-2.0.db"))
}

#[cfg(windows)]
type FileStamp = (u64, std::time::SystemTime);
#[cfg(windows)]
type DatabaseStamp = (FileStamp, Option<FileStamp>);
#[cfg(windows)]
type UnlockRows = Vec<(String, Option<String>)>;

pub(crate) struct AchievementFeed {
    #[cfg(windows)] path: PathBuf,
    #[cfg(windows)] wal: PathBuf,
    #[cfg(windows)] account: String,
    #[cfg(windows)] release: String,
    #[cfg(windows)] stamp: DatabaseStamp,
    #[cfg(windows)] unlocked: UnlockRows,
    #[cfg(windows)] last_read: std::time::Instant,
}

#[cfg(windows)]
fn file_stamp(path: &std::path::Path) -> Option<FileStamp> {
    let file = std::fs::metadata(path).ok()?;
    Some((file.len(), file.modified().ok()?))
}

#[cfg(windows)]
fn unlock_snapshot(path: &std::path::Path, wal: &std::path::Path, release: &str, account: &str,
    known: Option<DatabaseStamp>) -> Option<(DatabaseStamp, UnlockRows)> {
    let stamp = (file_stamp(path)?, file_stamp(wal));
    if known == Some(stamp) { return None; }
    // Galaxy indexes (gameReleaseKey, userId, apikey). Read just this save, and release the
    // file immediately so Galaxy can replace its database without an Aster handle in the way.
    let db = crate::library::sqlite::Database::read_only(path)?;
    let unlocked = db.query_args(c"SELECT apikey, unlockTime FROM UserAchievements
        WHERE gameReleaseKey=? AND userId=? AND isUnlocked=1 ORDER BY apikey", &[release, account], |row| {
        Some((row.text(0)?.to_owned(), row.text(1).map(str::to_owned)))
    })?;
    Some((stamp, unlocked))
}

#[cfg(windows)]
pub(super) async fn watch_database(path: PathBuf, account: String, release: String) -> Option<AchievementFeed> {
    let mut name = path.as_os_str().to_os_string();
    name.push("-wal");
    let wal = PathBuf::from(name);
    let read = {
        let path = path.clone();
        let wal = wal.clone();
        let release = release.clone();
        let account = account.clone();
        tokio::task::spawn_blocking(move || unlock_snapshot(&path, &wal, &release, &account, None))
    };
    let (stamp, unlocked) = tokio::time::timeout(std::time::Duration::from_millis(500), read)
        .await.ok()?.ok()??;
    Some(AchievementFeed { path, wal, account, release, stamp, unlocked, last_read: std::time::Instant::now() })
}

impl AchievementFeed {
    pub(crate) async fn wait(&mut self, fallback: std::time::Duration) {
        #[cfg(windows)]
        let _ = tokio::time::timeout(fallback, async {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                if self.changed().await { break; }
            }
        }).await;
        #[cfg(not(windows))]
        tokio::time::sleep(fallback).await;
    }

    #[cfg(windows)]
    async fn changed(&mut self) -> bool {
        // A commit can reuse the same WAL pages. Recheck even if Windows reports an unchanged
        // timestamp, keeping the full catalogue refresh on its existing retry interval.
        let known = (self.last_read.elapsed() < std::time::Duration::from_secs(8)).then_some(self.stamp);
        let path = self.path.clone();
        let wal = self.wal.clone();
        let release = self.release.clone();
        let account = self.account.clone();
        let read = tokio::task::spawn_blocking(move || unlock_snapshot(&path, &wal, &release, &account, known)).await;
        let Ok(Some((stamp, unlocked))) = read else { return false; };
        let changed = self.unlocked != unlocked;
        self.stamp = stamp;
        self.unlocked = unlocked;
        self.last_read = std::time::Instant::now();
        changed
    }
}

#[cfg(windows)]
fn catalog(db: &crate::library::sqlite::Database) -> Option<(String, Vec<Game>)> {
    // Bind a single local profile. Galaxy's cache can also hold other users,
    // other platforms, hidden products and DLC.
    db.query(c"BEGIN", |_| Some(()))?;
    let accounts = db.query(c"SELECT id FROM Users LIMIT 2", |row| Some(row.text(0)?.to_owned()))?;
    let [account] = accounts.as_slice() else { return None };
    if account.is_empty() { return None; }
    let mut seen = std::collections::HashSet::new();
    let games = db.query(c"SELECT substr(l.releaseKey,5), g.value
        FROM LibraryReleases l
        JOIN Users u ON u.id=l.userId
        JOIN LicensedReleases o ON o.libraryId=l.id AND o.isOwned=1
        JOIN ReleaseProperties p ON p.releaseKey=l.releaseKey AND p.isDlc=0 AND p.isVisibleInLibrary=1
        JOIN GamePieces g ON g.releaseKey=l.releaseKey AND (g.userId IS NULL OR g.userId=u.id)
        JOIN GamePieceTypes t ON t.id=g.gamePieceTypeId AND t.type='originalTitle'
        WHERE substr(l.releaseKey,1,4)='gog_'
        ORDER BY l.releaseKey, (g.userId IS NULL), g.value", |row| {
            let id = row.text(0)?;
            if !id.bytes().all(|ch| ch.is_ascii_digit()) || seen.contains(id) { return None; }
            let piece: serde_json::Value = serde_json::from_str(row.text(1)?).ok()?;
            let game = super::entry("gog", id.to_owned(), piece.get("title")?.as_str()?, None)?;
            seen.insert(id.to_owned());
            Some(game)
        })?;
    Some((account.clone(), games))
}

pub(super) async fn read() -> Result<(String, Vec<Game>), String> {
    #[cfg(windows)]
    if let Some(path) = database_path() {
        return tokio::task::spawn_blocking(move || {
            crate::library::sqlite::Database::read_only(&path).and_then(|db| catalog(&db))
        }).await.ok().flatten().ok_or_else(|| "The library could not be synchronized".into());
    }
    Err("Account linking unavailable".into())
}

pub(super) async fn achievements(account: String, game: String, language: String) -> Result<Vec<crate::model::Achievement>, String> {
    #[cfg(windows)]
    if let Some(path) = database_path() {
        return tokio::task::spawn_blocking(move || {
            let db = crate::library::sqlite::Database::read_only(&path)?;
            let key = format!("gog_{game}");
            let locale = language.split(['-', '_']).next().unwrap_or("en");
            let mut seen = std::collections::HashSet::new();
            db.query_args(c"SELECT a.apikey,l.name,l.description,a.imageUnlockedUrl,a.imageLockedUrl,
                u.isUnlocked,strftime('%s',u.unlockTime),a.rarity,a.isVisible
                FROM LibraryReleases r JOIN LicensedReleases o ON o.libraryId=r.id AND o.isOwned=1
                JOIN Achievements a ON a.gameReleaseKey=r.releaseKey
                LEFT JOIN UserAchievements u ON u.gameReleaseKey=a.gameReleaseKey AND u.apikey=a.apikey AND u.userId=r.userId
                JOIN LocalizedAchievements l ON l.gameReleaseKey=a.gameReleaseKey AND l.apikey=a.apikey
                JOIN Languages g ON l.languageId=g.id
                WHERE r.releaseKey=? AND r.userId=? ORDER BY a.apikey, (substr(g.code,1,2)=?) DESC,
                (g.code='en-US') DESC, g.id", &[&key,&account,locale], |row| {
                    let id = row.text(0)?;
                    if !seen.insert(id.to_owned()) { return None; }
                    let unlocked = row.text(5) == Some("1");
                    Some(crate::model::Achievement {
                        provider_id: Some(id.to_owned()),
                        name: row.text(1)?.to_owned(), description: row.text(2).unwrap_or_default().to_owned(),
                        unlocked, unlocked_at: row.text(6).and_then(|s| s.parse().ok()).filter(|_| unlocked),
                        icon: super::gog_achievement_icon(row.text(if unlocked {3} else {4})),
                        rarity: row.text(7).and_then(|s| s.parse::<f32>().ok()).filter(|x| (0.0..=100.0).contains(x)),
                        gamerscore: None, progress: None, secret: !unlocked && row.text(8) == Some("0"),
                    })
                })
        }).await.ok().flatten().ok_or_else(|| "GOG achievements are temporarily unavailable".into());
    }
    Err("GOG achievements are temporarily unavailable".into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn imports_only_owned_visible_base_games_from_one_galaxy_profile() {
        use crate::library::sqlite::Database;
        let db = Database::memory_fixture(&[
            c"CREATE TABLE Users(id INTEGER)", c"INSERT INTO Users VALUES(1)",
            c"CREATE TABLE LibraryReleases(id INTEGER,userId INTEGER,releaseKey TEXT)",
            c"INSERT INTO LibraryReleases VALUES(1,1,'gog_11'),(2,1,'gog_22'),(3,1,'gog_33'),(4,1,'gog_44'),(5,1,'xbox_55'),(6,2,'gog_66')",
            c"CREATE TABLE LicensedReleases(libraryId INTEGER,isOwned INTEGER)",
            c"INSERT INTO LicensedReleases VALUES(1,1),(2,0),(3,1),(4,1),(5,1),(6,1)",
            c"CREATE TABLE ReleaseProperties(releaseKey TEXT,isDlc INTEGER,isVisibleInLibrary INTEGER)",
            c"INSERT INTO ReleaseProperties SELECT releaseKey,id=3,id!=4 FROM LibraryReleases",
            c"CREATE TABLE GamePieceTypes(id INTEGER,type TEXT)", c"INSERT INTO GamePieceTypes VALUES(7,'originalTitle')",
            c"CREATE TABLE GamePieces(releaseKey TEXT,gamePieceTypeId INTEGER,userId INTEGER,value TEXT)",
            c"INSERT INTO GamePieces SELECT releaseKey,7,NULL,'{\"title\":\"Example\"}' FROM LibraryReleases",
        ]);
        let (account, games) = catalog(&db).unwrap();
        assert_eq!(account, "1");
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "gog:11");
        assert!(!games[0].installed);
    }

    #[test]
    #[ignore = "checks a real local GOG Galaxy catalog, read-only"]
    fn reports_local_galaxy_catalog_count() {
        let db = crate::library::sqlite::Database::read_only(&database_path().unwrap()).unwrap();
        let (_, games) = catalog(&db).unwrap();
        assert!(games.iter().all(|game| !game.installed));
        eprintln!("Visible owned GOG base games: {}", games.len());
    }
}
