use crate::model::Game;
use serde::Deserialize;
use sha2::Digest;
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder};

const ERROR: &str = "The library could not be synchronized";

// Playnite's BattleNetGames.cs maps Blizzard account title IDs to install UIDs.
const BATTLE_PRODUCTS: &[(u64, &str)] = &[
    (5730135, "wow"),
    (17459, "diablo3"),
    (21298, "s2"),
    (21297, "s1"),
    (1465140039, "hs_beta"),
    (1214607983, "heroes"),
    (5272175, "prometheus"),
    (1447645266, "viper"),
    (1329875278, "odin"),
    (22323, "w3"),
    (1279351378, "lazarus"),
    (1514493267, "zeus"),
    (1464615513, "wlby"),
    (5198665, "osi"),
    (1381257807, "rtro"),
    (1179603525, "fore"),
    (1095647827, "anbs"),
    (1096108883, "auks"),
    (4613486, "fen"),
    (1146246220, "d1"),
    (5714258, "w1r"),
    (5714514, "w2r"),
    (1463898673, "w1"),
    (1462911566, "w2"),
    (4674137, "gryphon"),
    (1095911763, "aris"),
    (1396920146, "scorpio"),
    (4280907, "arkansas"),
    (1279414849, "libra"),
    (1095849281, "aqua"),
];

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Store {
    Gog,
    BattleNet,
}
impl Store {
    fn label(self) -> &'static str {
        match self {
            Self::Gog => "gog-account-web",
            Self::BattleNet => "battlenet-account-web",
        }
    }
    fn provider(self) -> &'static str {
        match self {
            Self::Gog => "gog",
            Self::BattleNet => "battlenet",
        }
    }
    fn origin(self) -> &'static str {
        match self {
            Self::Gog => "www.gog.com",
            Self::BattleNet => "account.battle.net",
        }
    }
    fn landing(self) -> &'static str {
        match self {
            Self::Gog => "https://www.gog.com/account",
            Self::BattleNet => "https://account.battle.net/overview",
        }
    }
    pub(crate) fn allows(self, url: &Url, interactive: bool) -> bool {
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
        {
            return false;
        }
        let host = url.host_str().unwrap_or_default();
        match self {
            Self::Gog => host == "gog.com" || host.ends_with(".gog.com"),
            Self::BattleNet => {
                host == "battle.net"
                    || host.ends_with(".battle.net")
                    || host == "blizzard.com"
                    || host.ends_with(".blizzard.com")
                    || (interactive && battle_signin_host(host))
            }
        }
    }
}

fn battle_signin_host(host: &str) -> bool {
    // These are the top-level destinations reached from Battle.net's public sign-in buttons.
    matches!(
        host,
        "accounts.google.com"
            | "www.facebook.com"
            | "appleid.apple.com"
            | "discord.com"
            | "login.live.com"
            | "auth.api.sonyentertainmentnetwork.com"
            | "ca.account.sony.com"
            | "my.account.sony.com"
            | "accounts.nintendo.com"
            | "steamcommunity.com"
    )
}

#[derive(Deserialize)]
struct Item {
    id: String,
    title: String,
    cover: Option<String>,
    series: Option<String>,
}
#[derive(Deserialize)]
struct Snapshot {
    state: String,
    games: Option<Vec<Item>>,
}

fn catalog(store: Store, items: Vec<Item>) -> Result<Vec<Game>, String> {
    let mut seen = HashSet::new();
    let mut games = Vec::new();
    for item in items {
        let id = match store {
            Store::Gog => item.id,
            Store::BattleNet if item.id == "classic" => {
                let name = item.title.to_lowercase();
                let series = item.series.unwrap_or_default();
                if series.contains("warcraft-iii") {
                    if name.contains("frozen") {
                        "classic-w3x"
                    } else {
                        "classic-w3c"
                    }
                    .into()
                } else if series.contains("diablo-ii") {
                    if name.contains("destruction") {
                        "classic-d2x"
                    } else {
                        "classic-d2"
                    }
                    .into()
                } else {
                    // The classic endpoint supplies no numeric ID for these titles.
                    let digest = sha2::Sha256::digest(format!("{series}\0{name}").as_bytes());
                    format!("classic-{digest:x}")
                }
            }
            Store::BattleNet
                if item.id == "1096108883"
                    && item
                        .title
                        .to_ascii_lowercase()
                        .contains("modern warfare iii") =>
            {
                "pinta".to_string()
            }
            Store::BattleNet => {
                let num: u64 = item.id.parse().map_err(|_| ERROR)?;
                BATTLE_PRODUCTS
                    .iter()
                    .find(|(id, _)| *id == num)
                    .map(|(_, uid)| (*uid).to_string())
                    .unwrap_or_else(|| format!("title-{num}"))
            }
        };
        if seen.insert(id.clone()) {
            let game = crate::external_stores::entry(
                store.provider(),
                id,
                &item.title,
                item.cover.as_deref(),
            )
            .ok_or(ERROR)?;
            games.push(game);
        }
    }
    Ok(games)
}

pub(crate) async fn read_collection(
    app: &AppHandle,
    store: Store,
    interactive: bool,
) -> Result<Vec<Game>, String> {
    let label = store.label();
    let target = Url::parse(store.landing()).map_err(|_| ERROR)?;
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::External(target))
        .title(if store == Store::Gog {
            "GOG"
        } else {
            "Battle.net"
        })
        .data_directory(crate::paths::get().webview(label))
        .visible(interactive)
        .focused(interactive)
        .skip_taskbar(!interactive)
        .devtools(false)
        .initialization_script(include_str!("store_web_catalog.js"))
        .on_navigation(move |url| store.allows(url, interactive));
    if interactive {
        builder = crate::login_window::configure(app, builder);
    }
    let view = builder.build().map_err(|_| ERROR)?;
    if interactive {
        crate::login_window::track(&view);
    }
    let started = Instant::now();
    let outcome = loop {
        if app.get_webview_window(label).is_none() {
            break Err("Sign-in was closed before it finished".into());
        }
        if started.elapsed() > Duration::from_secs(if interactive { 600 } else { 75 }) {
            break Err(ERROR.into());
        }
        if let Ok(url) = view.url() {
            if url.host_str() == Some(store.origin()) {
                let (tx, rx) = tokio::sync::mpsc::channel(1);
                if view
                    .eval_with_callback("window.__asterStoreCatalog?.() ?? null", move |raw| {
                        let _ = tx.try_send(serde_json::from_str::<Snapshot>(&raw).ok());
                    })
                    .is_ok()
                {
                    let mut rx = rx;
                    if let Ok(Some(Some(snapshot))) =
                        tokio::time::timeout(Duration::from_secs(2), rx.recv()).await
                    {
                        match snapshot.state.as_str() {
                            "ready" => {
                                break snapshot
                                    .games
                                    .ok_or_else(|| ERROR.to_owned())
                                    .and_then(|games| catalog(store, games))
                            }
                            "error" => break Err(ERROR.into()),
                            "login" if !interactive => {
                                break Err("Sign in to sync your games.".into())
                            }
                            _ => {}
                        }
                    }
                }
            } else if !interactive && url.scheme() == "https" {
                break Err("Sign in to sync your games.".into());
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let _ = view.close();
    outcome
}

pub(crate) async fn disconnect(app: &AppHandle, store: Store) -> Result<(), String> {
    clear_profile(app, store.label()).await
}

pub(crate) async fn clear_profile(app: &AppHandle, label: &str) -> Result<(), String> {
    let path = crate::paths::get().webview(label);
    if !path.exists() {
        return Ok(());
    }
    let view = WebviewWindowBuilder::new(
        app,
        format!("{}-clear", label),
        WebviewUrl::External(Url::parse("about:blank").unwrap()),
    )
    .data_directory(path)
    .visible(false)
    .focused(false)
    .skip_taskbar(true)
    .devtools(false)
    .build()
    .map_err(|_| ERROR)?;
    let result = view.clear_all_browsing_data().map_err(|_| ERROR.to_owned());
    let _ = view.close();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battle_social_auth_is_only_allowed_for_visible_sign_in() {
        for destination in [
            "https://accounts.google.com/v3/signin/identifier",
            "https://www.facebook.com/v17.0/dialog/oauth",
            "https://appleid.apple.com/auth/authorize",
            "https://discord.com/oauth2/authorize",
            "https://login.live.com/oauth20_authorize.srf",
            "https://auth.api.sonyentertainmentnetwork.com/2.0/oauth/authorize",
            "https://ca.account.sony.com/api/v1/oauth/authorize",
            "https://my.account.sony.com/sonyacct/signin/",
            "https://accounts.nintendo.com/connect/1.0.0/authorize",
            "https://steamcommunity.com/openid/login",
        ] {
            let url = Url::parse(destination).unwrap();
            assert!(Store::BattleNet.allows(&url, true), "{destination}");
            assert!(!Store::BattleNet.allows(&url, false), "{destination}");
            assert!(!Store::Gog.allows(&url, true), "{destination}");
        }
        for destination in [
            "https://account.battle.net/overview",
            "https://eu.account.battle.net/login/signin/google",
            "https://oauth.battle.net/authorize",
        ] {
            let url = Url::parse(destination).unwrap();
            assert!(Store::BattleNet.allows(&url, true));
            assert!(Store::BattleNet.allows(&url, false));
        }
        for destination in [
            "http://accounts.google.com",
            "https://accounts.google.com:1234/",
            "https://user@accounts.google.com/",
            "https://accounts.google.com.evil.test/",
            "https://evil.test/?redirect=https://account.battle.net",
        ] {
            assert!(!Store::BattleNet.allows(&Url::parse(destination).unwrap(), true));
        }
    }

    fn item(id: &str, title: &str) -> Item {
        Item {
            id: id.into(),
            title: title.into(),
            cover: None,
            series: None,
        }
    }

    #[test]
    fn separates_titles_sharing_an_account_id() {
        let games = catalog(
            Store::BattleNet,
            vec![
                item("1096108883", "Call of Duty: Modern Warfare II"),
                item("1096108883", "Call of Duty: Modern Warfare III"),
                item("1096108883", "Call of Duty: Modern Warfare II"),
                item("99999", "New release"),
            ],
        )
        .unwrap();
        assert_eq!(
            games.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            ["battlenet:auks", "battlenet:pinta", "battlenet:title-99999"]
        );
        assert!(games.iter().all(|g| !g.installed));
    }
}
