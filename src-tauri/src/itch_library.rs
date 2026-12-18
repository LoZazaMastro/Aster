//! The signed-in itch desktop client owns the login and its Butler database.
//! Only the profile ID the player linked is persisted by Aster.
use crate::{
    model::{Game, Launch},
    store::AppState,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    time::timeout,
};

const INSTALL: &str = "Install the itch.io app, sign in, then link your library again.";
const LOGIN: &str = "Sign in to the itch.io app, then link your library again.";
const UNAVAILABLE: &str =
    "The itch.io library is unavailable. Update the itch.io app and try again.";
const INVALID: &str = "The itch.io library response was incomplete.";
const MAX_LINE: usize = 8 * 1024 * 1024;

fn client_paths(root: &Path) -> Option<(PathBuf, PathBuf)> {
    let base = root.join("broth/butler");
    let chosen = fs::read_to_string(base.join(".chosen-version")).ok()?;
    let version = chosen.trim();
    if version.is_empty()
        || version.len() > 80
        || !version.starts_with(|c: char| c.is_ascii_digit())
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'+'))
    {
        return None;
    }
    let directory = base.join("versions").canonicalize().ok()?;
    let exe = directory
        .join(version)
        .join("butler.exe")
        .canonicalize()
        .ok()?;
    let db = root.join("db/butler.db");
    (exe.starts_with(directory) && exe.is_file() && db.is_file()).then_some((exe, db))
}

#[cfg(windows)]
fn headless_game_id(game: &Game, uri: &str) -> Option<i64> {
    let dir = Path::new(game.install_dir.as_deref()?);
    if game.source != "itch" || !game.installed || game.is_app() || !dir.is_absolute() || !dir.is_dir() {
        return None;
    }
    let id: i64 = game.source_id.parse().ok()?;
    (id > 0 && uri == format!("itch://install?game_id={id}&launch")).then_some(id)
}

#[cfg(windows)]
fn launch_helper(local: &Path) -> Option<PathBuf> {
    if !local.is_absolute() { return None; }
    let root = local.join("itch").canonicalize().ok()?;
    let helper = root.join("itch-setup.exe").canonicalize().ok()?;
    if helper.parent() != Some(root.as_path()) || !helper.is_file() { return None; }
    // The first release deployed with --run-game was itch-setup 1.31.0.
    crate::emulator_maintenance::file_version_at_least(&helper, [1, 31, 0, 0]).then_some(helper)
}

#[cfg(windows)]
pub(crate) fn try_headless_launch(game: &Game, uri: &str) -> bool {
    let Some(id) = headless_game_id(game, uri) else { return false; };
    let Some(helper) = std::env::var_os("LOCALAPPDATA")
        .as_deref().map(Path::new).and_then(launch_helper) else { return false; };
    match std::process::Command::new(helper)
        .args(["--appname", "itch", "--run-game"])
        .arg(id.to_string())
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => true,
        Err(error) => {
            crate::log::info(&format!("itch.io launcher unavailable for {} ({error})", game.id));
            false
        }
    }
}

async fn message(input: &mut (impl AsyncBufRead + Unpin)) -> Result<Value, String> {
    let mut bytes = Vec::new();
    loop {
        let part = input.fill_buf().await.map_err(|_| UNAVAILABLE)?;
        if part.is_empty() {
            return Err(UNAVAILABLE.into());
        }
        let end = part.iter().position(|&b| b == b'\n');
        let len = end.unwrap_or(part.len());
        if bytes.len() + len > MAX_LINE {
            return Err(INVALID.into());
        }
        bytes.extend_from_slice(&part[..len]);
        input.consume(len + usize::from(end.is_some()));
        if end.is_some() {
            return serde_json::from_slice(&bytes).map_err(|_| INVALID.into());
        }
    }
}

struct Butler {
    connection: BufReader<TcpStream>,
    sequence: u64,
}

impl Butler {
    async fn start(exe: &Path, db: &Path) -> Result<(Child, Self), String> {
        let mut cmd = Command::new(exe);
        cmd.args(["daemon", "--json", "--transport", "tcp", "--dbpath"])
            .arg(db)
            .args(["--destiny-pid", &std::process::id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let mut child = cmd.spawn().map_err(|_| UNAVAILABLE)?;
        let mut output = BufReader::new(child.stdout.take().ok_or(UNAVAILABLE)?);
        let handshake = timeout(Duration::from_secs(15), async {
            loop {
                let notice = message(&mut output).await?;
                if notice["type"] == "butlerd/listen-notification" {
                    return Ok::<_, String>(notice);
                }
            }
        })
        .await
        .map_err(|_| UNAVAILABLE)??;
        let endpoint: SocketAddr = handshake
            .pointer("/tcp/address")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .filter(|a: &SocketAddr| a.ip().is_loopback())
            .ok_or(UNAVAILABLE)?;
        let secret = handshake["secret"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 512)
            .ok_or(UNAVAILABLE)?;
        // Drain status lines for the life of the process, without recording them.
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut output, &mut tokio::io::sink()).await;
        });
        let stream = TcpStream::connect(endpoint)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let mut service = Self {
            connection: BufReader::new(stream),
            sequence: 0,
        };
        let result = service
            .call("Meta.Authenticate", json!({"secret":secret}))
            .await?;
        if result["ok"] != true {
            return Err(UNAVAILABLE.into());
        }
        Ok((child, service))
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.sequence += 1;
        let id = self.sequence;
        let mut request =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
                .map_err(|_| INVALID)?;
        request.push(b'\n');
        let connection = &mut self.connection;
        timeout(Duration::from_secs(60), async {
            connection
                .get_mut()
                .write_all(&request)
                .await
                .map_err(|_| UNAVAILABLE)?;
            loop {
                let response = message(connection).await?;
                if response.get("method").is_some() && response.get("id").is_none() {
                    continue;
                }
                if response["id"] != id || response.get("error").is_some() {
                    return Err(UNAVAILABLE.into());
                }
                return response
                    .get("result")
                    .cloned()
                    .ok_or_else(|| INVALID.into());
            }
        })
        .await
        .map_err(|_| UNAVAILABLE)?
    }

    async fn pages(
        &mut self,
        method: &str,
        mut params: Value,
        mut read: impl FnMut(&Value) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut cursors = HashSet::new();
        params["limit"] = 100.into();
        params["fresh"] = true.into();
        loop {
            let page = self.call(method, params.clone()).await?;
            if page["stale"] == true {
                return Err(UNAVAILABLE.into());
            }
            match page.get("items") {
                Some(Value::Null) => (),
                Some(Value::Array(rows)) => {
                    for row in rows {
                        read(row)?;
                    }
                }
                _ => return Err(INVALID.into()),
            }
            let cursor = match page.get("nextCursor") {
                None | Some(Value::Null) => return Ok(()),
                Some(value) => value.as_str().ok_or(INVALID)?,
            };
            if cursor.is_empty() {
                return Ok(());
            }
            if cursor.len() > 4096 || cursors.len() >= 10000 || !cursors.insert(cursor.to_owned()) {
                return Err(INVALID.into());
            }
            params["cursor"] = cursor.into();
            params["fresh"] = false.into();
        }
    }
}

fn add_game(games: &mut BTreeMap<u64, Game>, row: &Value, only_free: bool) -> Result<(), String> {
    let game = row.get("game").ok_or(INVALID)?;
    if game
        .get("classification")
        .and_then(Value::as_str)
        .is_some_and(|v| !v.is_empty() && v != "game")
    {
        return Ok(());
    }
    if only_free && game["minPrice"].as_i64().unwrap_or(0) != 0 {
        return Ok(());
    }
    let id = game["id"].as_u64().filter(|n| *n > 0).ok_or(INVALID)?;
    let title = game["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 2048 && !s.chars().any(char::is_control))
        .ok_or(INVALID)?;
    let mut entry = Game::new(
        "itch",
        id.to_string(),
        title,
        Launch::Uri {
            uri: format!("itch://install?game_id={id}"),
        },
    );
    entry.installed = false;
    if let Some(url) = game["coverUrl"]
        .as_str()
        .and_then(|s| tauri::Url::parse(s).ok())
        .filter(|u| {
            u.scheme() == "https"
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
        })
    {
        entry.art.cover.push(url.to_string());
    }
    games.entry(id).or_insert(entry);
    Ok(())
}

async fn collection(service: &mut Butler, profile: u64) -> Result<Vec<Game>, String> {
    let mut games = BTreeMap::new();
    let params = json!({"profileId":profile});
    service
        .pages("Fetch.ProfileOwnedKeys", params.clone(), |row| {
            add_game(&mut games, row, false)
        })
        .await?;
    for (parent, key, child, child_key, only_free) in [
        (
            "Fetch.ProfileOwnedBundles",
            "bundleId",
            "Fetch.BundleGames",
            "bundleId",
            false,
        ),
        (
            "Fetch.ProfileCollections",
            "id",
            "Fetch.CollectionGames",
            "collectionId",
            true,
        ),
    ] {
        let mut ids = std::collections::BTreeSet::new();
        service
            .pages(parent, params.clone(), |row| {
                ids.insert(row[key].as_u64().filter(|n| *n > 0).ok_or(INVALID)?);
                Ok(())
            })
            .await?;
        for id in ids {
            let mut args = params.clone();
            args[child_key] = id.into();
            service
                .pages(child, args, |row| add_game(&mut games, row, only_free))
                .await?;
        }
    }
    Ok(games.into_values().collect())
}

fn select_profile(list: &Value, saved: Option<u64>) -> Result<u64, String> {
    let profiles = list.get("profiles").ok_or(INVALID)?;
    if profiles.is_null() {
        return Err(LOGIN.into());
    }
    let profiles = profiles.as_array().ok_or(INVALID)?;
    let profile = match saved {
        Some(id) => profiles.iter().find(|p| p["id"].as_u64() == Some(id)),
        None => profiles
            .iter()
            .max_by_key(|p| p["lastConnected"].as_str().unwrap_or("")),
    };
    profile
        .and_then(|p| p["id"].as_u64())
        .filter(|n| *n > 0)
        .ok_or_else(|| LOGIN.into())
}

fn profile_file(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().dir().join("itch-profile.txt")
}

pub(crate) async fn read_collection(
    app: &AppHandle,
    interactive: bool,
) -> Result<Vec<Game>, String> {
    let path = profile_file(app);
    let saved = match fs::read_to_string(&path) {
        Ok(text) => Some(text.trim().parse::<u64>().map_err(|_| INVALID)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && interactive => None,
        Err(_) => return Err(LOGIN.into()),
    };
    let root = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or(INSTALL)?
        .join("itch");
    let Some((exe, db)) = client_paths(&root) else {
        if interactive {
            crate::launcher::open_store_target(app, "https://itch.io/app")?;
        }
        return Err(INSTALL.into());
    };
    let (_process, mut service) = Butler::start(&exe, &db).await?;
    let profiles = service.call("Profile.List", json!({})).await?;
    let profile = match select_profile(&profiles, saved) {
        Ok(id) => id,
        Err(e) => {
            if interactive && e == LOGIN {
                crate::launcher::open_store_target(app, "itch://library")?;
            }
            return Err(e);
        }
    };
    let result = collection(&mut service, profile).await?;
    if saved != Some(profile) {
        fs::write(path, profile.to_string())
            .map_err(|_| "Could not save the itch.io connection")?;
    }
    Ok(result)
}

pub(crate) async fn disconnect(app: &AppHandle) -> Result<(), String> {
    match fs::remove_file(profile_file(app)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("Could not remove the itch.io connection".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_profile_the_user_linked() {
        let profiles = json!({"profiles":[{"id":1,"lastConnected":"2026-04-05"},{"id":2,"lastConnected":"2026-04-06"}]});
        assert_eq!(select_profile(&profiles, None).unwrap(), 2);
        assert_eq!(select_profile(&profiles, Some(1)).unwrap(), 1);
        assert!(select_profile(&profiles, Some(9)).is_err());
        assert!(select_profile(&json!({"profiles":null}), None).is_err());
    }

    #[test]
    fn consumes_all_owned_pages_bundles_and_free_collection_games() {
        tauri::async_runtime::block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let socket = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (server, _) = listener.accept().await.unwrap();
            let fixture = tokio::spawn(async move {
                let mut rpc = BufReader::new(server);
                let game = |id: u64| json!({"game":{"id":id,"title":format!("Fixture {id}"),"classification":"game"}});
                let responses = [
                    (
                        "Fetch.ProfileOwnedKeys",
                        json!({"items":[game(1)],"nextCursor":"page2"}),
                    ),
                    ("Fetch.ProfileOwnedKeys", json!({"items":[game(2)]})),
                    (
                        "Fetch.ProfileOwnedBundles",
                        json!({"items":[{"bundleId":90}]}),
                    ),
                    ("Fetch.BundleGames", json!({"items":[game(2),game(3)]})),
                    ("Fetch.ProfileCollections", json!({"items":[{"id":91}]})),
                    (
                        "Fetch.CollectionGames",
                        json!({"items":[game(4),{"game":{"id":5,"minPrice":500}},
                        {"game":{"id":6,"classification":"tool"}}]}),
                    ),
                ];
                for (n, (method, result)) in responses.into_iter().enumerate() {
                    let request = message(&mut rpc).await.unwrap();
                    assert_eq!(request["method"], method);
                    assert_eq!(request["params"]["profileId"], 8);
                    assert_eq!(request["params"]["fresh"], n != 1);
                    if n == 1 {
                        assert_eq!(request["params"]["cursor"], "page2");
                    }
                    let reply = json!({"jsonrpc":"2.0","id":request["id"],"result":result});
                    rpc.get_mut()
                        .write_all(format!("{reply}\n").as_bytes())
                        .await
                        .unwrap();
                }
            });
            let mut service = Butler {
                connection: BufReader::new(socket),
                sequence: 0,
            };
            let games = collection(&mut service, 8).await.unwrap();
            assert_eq!(
                games.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
                ["itch:1", "itch:2", "itch:3", "itch:4"]
            );
            assert!(games.iter().all(|g| !g.installed));
            fixture.await.unwrap();
        });
    }

    #[test]
    #[ignore = "requires the official itch Butler and an isolated temporary database"]
    fn queries_the_real_butler_without_a_personal_account() {
        let exe = PathBuf::from(std::env::var_os("ASTER_QA_ITCH_BUTLER").expect("official butler"));
        let temp = std::env::temp_dir().join(format!(
            "aster-itch-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&temp).unwrap();
        tauri::async_runtime::block_on(async {
            let (mut child, mut service) =
                Butler::start(&exe, &temp.join("butler.db")).await.unwrap();
            let profiles = service.call("Profile.List", json!({})).await.unwrap();
            assert_eq!(select_profile(&profiles, None).unwrap_err(), LOGIN);
            drop(service);
            let _ = child.kill().await;
        });
        fs::remove_dir_all(temp).unwrap();
    }
}
