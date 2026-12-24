//! The add-ons of an installed Xbox game, for the DLC list in its details, the same list GOG and
//! Steam games have.
//!
//! The list is the Store's own (`/products/<game>/addons`, what the Microsoft Store shows on a
//! game's page), for the product that holds the game's files: MicrosoftGame.config names it. An
//! add-on is either a licence for something the game already has, or a package of its own; the
//! Store's catalog says which. Packages on this PC are read from Windows, and an add-on's own
//! MicrosoftGame.config names the game it belongs to, so the ones installed show even after the
//! Store stopped selling them. Consumables (coins, credits) aren't DLC and are left out.
//!
//! The Store takes seconds to say what the account owns, so the list never waits for it: it goes
//! out with what is known, and `game-dlcs` tells the page when the rest has arrived.
//!
//! Part of Aster, GPL-3.0-or-later.
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, State};

use crate::failure::{Code, Failure};
use crate::install::{self, Ownership};
use crate::model::Game;
use crate::store::AppState;
use crate::{art, gamepass, xbox_store};

const ADD_ONS: &str = "https://storeedgefd.dsx.mp.microsoft.com/v9.0/products";
/// The most the Store gives in one page.
const PAGE: usize = 25;
/// A game with more add-ons than this shows the first ones.
const MOST: usize = 500;
const NOT_FOUND: &str = "Game not found — refresh the library";
const NOT_INSTALLABLE: Failure = Failure::fixed(Code::XboxDlcUnavailable, install::DLC_NOT_INSTALLED);
/// How long an answer about the account stands. One that says «not owned» is asked again soon:
/// the player may have just bought it.
const OWNED_FOR: Duration = Duration::from_secs(20 * 60);
const NOT_OWNED_FOR: Duration = Duration::from_secs(2 * 60);
const ASK_BUDGET: Duration = Duration::from_secs(90);

/// One add-on, shaped like a Steam DLC (steam_dlc::Dlc).
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Dlc {
    /// Its Store product.
    id: String,
    title: String,
    /// Null until the Store has answered.
    owned: Option<bool>,
    installed: bool,
    art: Option<String>,
}

/// An add-on package on this PC, from its own MicrosoftGame.config.
#[derive(Debug, Clone, PartialEq)]
struct Local {
    product: String,
    title: Option<String>,
    games: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct AddOn {
    id: String,
    title: String,
    art: Option<String>,
    /// The packages it brings on a PC; none for a plain licence.
    families: Vec<String>,
}

fn local_from(config: &str) -> Option<Local> {
    let document = roxmltree::Document::parse(config).ok()?;
    let root = document.root_element();
    let child = |name: &str| root.children().find(|node| node.has_tag_name(name));
    let product = |text: Option<&str>| text.map(str::trim).filter(|id| xbox_store::checked(id).is_ok()).map(str::to_ascii_uppercase);
    let games: Vec<String> = child("AllowedProducts")?.children().filter(|node| node.has_tag_name("AllowedProduct"))
        .filter_map(|node| product(node.text())).collect();
    if games.is_empty() { return None; }
    let title = child("ShellVisuals").and_then(|node| node.attribute("DefaultDisplayName")).map(str::trim)
        .filter(|name| !name.is_empty() && !name.starts_with("ms-resource:")).map(str::to_owned);
    Some(Local { product: product(child("StoreId").and_then(|node| node.text()))?, title, games })
}

/// The packages of this user, games and add-ons alike: some add-ons register as optional packages
/// and some as packages of their own. Nothing when Windows can't be asked.
#[cfg(windows)]
fn packages(mut each: impl FnMut(String, &windows::ApplicationModel::Package)) -> windows::core::Result<()> {
    use windows::core::HSTRING;
    use windows::Management::Deployment::{PackageManager, PackageTypes};
    static MTA: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    MTA.get_or_init(|| unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() }.is_ok());
    let list = PackageManager::new()?
        .FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main | PackageTypes::Optional)?;
    for package in list {
        if let Ok(family) = package.Id().and_then(|id| id.FamilyName()) { each(family.to_string().to_ascii_lowercase(), &package); }
    }
    Ok(())
}

/// The families of the packages on this PC, in lower case.
#[cfg(windows)]
pub(crate) fn installed_families() -> Option<HashSet<String>> {
    let mut families = HashSet::new();
    packages(|family, _| { families.insert(family); }).ok()?;
    Some(families)
}

#[cfg(windows)]
fn on_this_pc() -> (HashSet<String>, Vec<Local>) {
    let (mut families, mut local) = (HashSet::new(), Vec::new());
    let read = packages(|family, package| {
        families.insert(family);
        let Ok(folder) = package.InstalledPath() else { return };
        let config = std::path::Path::new(&folder.to_string()).join("MicrosoftGame.config");
        if !config.metadata().is_ok_and(|meta| meta.is_file() && meta.len() <= 256 * 1024) { return; }
        local.extend(std::fs::read_to_string(config).ok().and_then(|text| local_from(&text)));
    });
    if let Err(error) = read { crate::log::warn(&format!("[xbox.dlc] Windows' package list couldn't be read: {error}")); }
    (families, local)
}

#[cfg(not(windows))]
fn on_this_pc() -> (HashSet<String>, Vec<Local>) { (HashSet::new(), Vec::new()) }

/// The lasting add-ons on one page, with their names, and how many add-ons there are in all.
fn page_of(answer: &Value) -> Option<(Vec<(String, String)>, usize)> {
    let payload = answer.get("Payload")?;
    let list = payload.get("AddOns").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let found = list.iter().filter(|add_on| add_on.get("ProductType").and_then(Value::as_str) == Some("Durable"))
        .filter_map(|add_on| {
            let id = add_on.get("ProductId")?.as_str().filter(|id| xbox_store::checked(id).is_ok())?;
            Some((id.to_ascii_uppercase(), add_on.get("Title").and_then(Value::as_str).unwrap_or_default().trim().to_owned()))
        }).collect();
    Some((found, payload.get("TotalItems").and_then(Value::as_u64).unwrap_or_default() as usize))
}

/// Every lasting add-on the Store lists for the game. Pages come shorter than asked, so the next
/// one starts after what was asked, not after what came. None when the Store didn't answer.
async fn listed(http: &reqwest::Client, game: &str, market: &str, locale: &str) -> Option<Vec<(String, String)>> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut skip = 0;
    loop {
        let (page, skipped) = (PAGE.to_string(), skip.to_string());
        let request = http.get(format!("{ADD_ONS}/{game}/addons")).query(&[("market", market), ("locale", locale),
            ("deviceFamily", "Windows.Desktop"), ("pageSize", &page), ("skipItems", &skipped)]);
        let (page, total) = page_of(&art::get_json(request).await?)?;
        for add_on in page {
            if !found.iter().any(|(id, _)| *id == add_on.0) { found.push(add_on); }
        }
        skip += PAGE;
        if skip >= total.min(MOST) { return Some(found); }
    }
}

fn picture(product: &Value) -> Option<String> {
    let images = product.pointer("/LocalizedProperties/0/Images")?.as_array()?;
    let uri = ["TitledHeroArt", "SuperHeroArt", "BoxArt", "Poster", "Tile", "Logo"].iter()
        .find_map(|purpose| images.iter().find(|image| image.get("ImagePurpose").and_then(Value::as_str) == Some(purpose)))?
        .get("Uri")?.as_str()?;
    let uri = if uri.starts_with("//") { format!("https:{uri}") } else { uri.to_owned() };
    uri.starts_with("https://").then(|| if uri.contains('?') { uri } else { format!("{uri}?w=460") })
}

/// None for an add-on that only has console packages.
fn add_on(id: &str, name: &str, product: Option<&Value>) -> Option<AddOn> {
    let packages = product.map(gamepass::all_packages).unwrap_or_default();
    if !packages.is_empty() && !packages.iter().any(|package| gamepass::for_pc(package)) { return None; }
    let mut families: Vec<String> = packages.into_iter().filter(|package| gamepass::for_pc(package))
        .filter_map(|package| package.get("PackageFamilyName")?.as_str().filter(|family| !family.is_empty()).map(str::to_ascii_lowercase)).collect();
    families.sort();
    families.dedup();
    let title = product.map(gamepass::product_title).filter(|title| !title.is_empty()).unwrap_or_else(|| name.to_owned());
    (!title.is_empty()).then(|| AddOn { id: id.to_owned(), title, art: product.and_then(picture), families })
}

/// On the PC, or a licence with nothing to download, is installed.
fn state(add_on: &AddOn, on_pc: &HashSet<String>, local: bool, account: Option<Ownership>) -> (Option<bool>, bool) {
    if local || (!add_on.families.is_empty() && add_on.families.iter().all(|family| on_pc.contains(family))) { return (Some(true), true); }
    let owned = account.map(Ownership::on_account);
    (owned, owned == Some(true) && add_on.families.is_empty())
}

/// What the Store said of each product, and when it was last asked.
#[derive(Default)]
struct Account {
    answers: HashMap<String, (Ownership, Instant)>,
    asked: HashMap<String, Instant>,
}

impl Account {
    fn known(&self, product: &str) -> Option<Ownership> { self.answers.get(product).map(|(answer, _)| *answer) }

    /// Whether to ask now. A question without an answer isn't repeated at once either.
    fn due(&self, product: &str) -> bool {
        let fresh = self.answers.get(product).is_some_and(|(answer, at)|
            at.elapsed() < if answer.on_account() { OWNED_FOR } else { NOT_OWNED_FOR });
        !fresh && self.asked.get(product).is_none_or(|at| at.elapsed() >= NOT_OWNED_FOR)
    }
}

static ACCOUNT: LazyLock<Mutex<Account>> = LazyLock::new(Default::default);

/// Asks the Store about `products` away from the page, then tells it the list has more to say.
fn ask_account(app: &AppHandle, game: &str, products: Vec<String>) {
    let due: Vec<String> = {
        let mut account = ACCOUNT.lock().unwrap_or_else(|e| e.into_inner());
        let due: Vec<String> = products.into_iter().filter(|product| account.due(product)).collect();
        for product in &due { account.asked.insert(product.clone(), Instant::now()); }
        due
    };
    if due.is_empty() { return; }
    let (app, game) = (app.clone(), game.to_owned());
    std::thread::spawn(move || {
        let mut news = false;
        install::ownership_each(&due, ASK_BUDGET, |product, answer| {
            let product = product.to_ascii_uppercase();
            let mut account = ACCOUNT.lock().unwrap_or_else(|e| e.into_inner());
            news |= account.known(&product) != Some(answer);
            account.answers.insert(product, (answer, Instant::now()));
        });
        if news { let _ = app.emit("game-dlcs", &game); }
    });
}

/// The product that holds the installed game's files. The library may know the game by an edition,
/// which the Store lists no add-ons for.
async fn product_of(state: &AppState, game: &Game, language: &str) -> Option<String> {
    let folder = game.install_dir.clone();
    let named = tauri::async_runtime::spawn_blocking(move || folder.and_then(|dir| crate::accounts::installed_xbox_identity(&dir).1)).await.ok().flatten();
    if let Some(product) = named { return Some(product.to_ascii_uppercase()); }
    let product = crate::store_product(state, &game.id)?;
    Some(xbox_store::editions(&product, language).await.map_or(product, |found| found.game).to_ascii_uppercase())
}

fn installed(state: &AppState, id: &str) -> Result<Game, String> {
    crate::find_game(state, id).filter(|game| game.installed && game.source == "xbox").ok_or_else(|| NOT_FOUND.into())
}

/// The add-ons of an installed Xbox game.
#[tauri::command]
pub(crate) async fn xbox_dlcs(app: AppHandle, state: State<'_, AppState>, id: String, locale: String) -> Result<Vec<Dlc>, String> {
    let game = installed(&state, &id)?;
    let locale = if !locale.is_empty() && locale.len() <= 16 && locale.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { locale } else { "en-US".into() };
    let Some(product) = product_of(&state, &game, &locale).await else { return Ok(Vec::new()) };
    let (on_pc, local) = tauri::async_runtime::spawn_blocking(on_this_pc).await.map_err(|e| e.to_string())?;
    let local: Vec<Local> = local.into_iter().filter(|add_on| add_on.games.contains(&product)).collect();
    let http = art::client();
    let market = gamepass::market(&locale);
    let sold = listed(&http, &product, &market, &locale).await;
    // Offline the list kept from last time stays, unless this PC itself has something to show.
    if sold.is_none() && local.is_empty() { return Err(NOT_INSTALLABLE.into()); }
    let mut names = sold.unwrap_or_default();
    for add_on in &local {
        if !names.iter().any(|(id, _)| *id == add_on.product) { names.push((add_on.product.clone(), add_on.title.clone().unwrap_or_default())); }
    }
    if names.is_empty() { return Ok(Vec::new()); }
    let ids: Vec<String> = names.iter().map(|(id, _)| id.clone()).collect();
    let details = gamepass::products(&http, &ids, &market, &locale).await;
    let detail = |id: &str| details.iter().find(|p| p.get("ProductId").and_then(Value::as_str).is_some_and(|known| known.eq_ignore_ascii_case(id)));
    let mut unknown = Vec::new();
    let mut dlcs: Vec<Dlc> = names.iter().filter_map(|(id, name)| {
        let here = local.iter().any(|add_on| add_on.product == *id);
        let product = detail(id);
        // Without its catalog entry nothing says whether it has files: its state stays open.
        let add_on = add_on(id, name, product).or_else(|| here.then(|| AddOn { id: id.clone(), title: name.clone(), art: None, families: Vec::new() })
            .filter(|add_on| !add_on.title.is_empty()))?;
        let account = ACCOUNT.lock().unwrap_or_else(|e| e.into_inner()).known(id).filter(|_| product.is_some());
        let (owned, installed) = self::state(&add_on, &on_pc, here, account);
        if !installed || !here { unknown.push(id.clone()); }
        Some(Dlc { id: add_on.id, title: add_on.title, owned, installed, art: add_on.art })
    }).collect();
    dlcs.sort_by_key(|dlc| if dlc.installed { 0 } else if dlc.owned == Some(true) { 1 } else { 2 });
    ask_account(&app, &game.id, unknown);
    Ok(dlcs)
}

/// Has Windows install add-ons the account owns, with progress and cancel in the RS menu.
#[tauri::command]
pub(crate) async fn xbox_install_dlc(app: AppHandle, state: State<'_, AppState>, id: String, dlcs: Vec<String>) -> Result<(), String> {
    let game = installed(&state, &id)?;
    if state.running.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|running| running.id == game.id) {
        return Err("Close the game first".into());
    }
    let mut wanted: Vec<String> = dlcs.iter().filter(|id| xbox_store::checked(id).is_ok()).map(|id| id.to_ascii_uppercase()).collect();
    wanted.sort();
    wanted.dedup();
    wanted.truncate(64);
    let details = gamepass::products(&art::client(), &wanted, "US", "en-US").await;
    let mut families = Vec::new();
    let targets: Vec<String> = details.iter().filter_map(|product| {
        let id = product.get("ProductId")?.as_str()?.to_ascii_uppercase();
        let found = add_on(&id, &id, Some(product)).filter(|add_on| wanted.contains(&add_on.id) && !add_on.families.is_empty())?;
        families.extend(found.families);
        Some(found.id)
    }).collect();
    if targets.is_empty() { return Err(NOT_INSTALLABLE.into()); }
    crate::log::info(&format!("[xbox.dlc] {}: installing {targets:?}", game.id));
    begin(app, game.id, targets, families).await
}

#[cfg(windows)]
async fn begin(app: AppHandle, id: String, targets: Vec<String>, families: Vec<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || install::start_dlc(&app, &id, &targets, families)).await.map_err(|e| e.to_string())?
}

#[cfg(not(windows))]
async fn begin(_app: AppHandle, _id: String, _targets: Vec<String>, _families: Vec<String>) -> Result<(), String> { Err(NOT_INSTALLABLE.into()) }

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pages_keep_lasting_add_ons_and_the_total() {
        let page = json!({ "Payload": { "TotalItems": 58, "AddOns": [
            { "ProductId": "9NTEST000001", "Title": " Car Pack ", "ProductType": "Durable" },
            { "ProductId": "9NTEST000002", "Title": "Credits", "ProductType": "UnmanagedConsumable" },
            { "ProductId": "../x", "Title": "Bad", "ProductType": "Durable" } ] } });
        assert_eq!(page_of(&page), Some((vec![("9NTEST000001".into(), "Car Pack".into())], 58)));
        assert_eq!(page_of(&json!({ "Payload": { "TotalItems": 0 } })), Some((vec![], 0)));
        assert_eq!(page_of(&json!({ "Message": "no" })), None);
    }

    fn product(packages: Value) -> Value {
        json!({ "ProductId": "9NTEST000001", "LocalizedProperties": [{ "ProductTitle": "Pack", "Images": [
            { "ImagePurpose": "Logo", "Uri": "//store-images.example/logo" }, { "ImagePurpose": "SuperHeroArt", "Uri": "//store-images.example/hero" }] }],
            "DisplaySkuAvailabilities": [{ "Sku": { "Properties": { "Packages": packages } } }] })
    }

    #[test]
    fn a_package_of_its_own_is_told_from_a_licence() {
        let licence = add_on("9NTEST000001", "Name", Some(&product(json!([])))).unwrap();
        assert!(licence.families.is_empty());
        assert_eq!(licence.title, "Pack");
        assert_eq!(licence.art.as_deref(), Some("https://store-images.example/hero?w=460"));
        let own = add_on("9NTEST000001", "Name", Some(&product(json!([
            { "PackageFamilyName": "Studio.Pack_abc", "PlatformDependencies": [{ "PlatformName": "Windows.Desktop" }] },
            { "PackageFamilyName": "Studio.Console_abc", "PlatformDependencies": [{ "PlatformName": "Windows.Xbox" }] }])))).unwrap();
        assert_eq!(own.families, ["studio.pack_abc"]);
        assert!(add_on("9NTEST000001", "Name", Some(&product(json!([
            { "PackageFamilyName": "Studio.Console_abc", "PlatformDependencies": [{ "PlatformName": "Windows.Xbox" }] }])))).is_none(), "console only");
        assert_eq!(add_on("9NTEST000001", "Name", None).unwrap().title, "Name");
    }

    #[test]
    fn the_pc_the_licence_and_the_account_decide_the_state() {
        let of = |families: &[&str]| AddOn { id: "x".into(), title: "X".into(), art: None, families: families.iter().map(|f| (*f).to_owned()).collect() };
        let pc = HashSet::from(["a_1".to_owned()]);
        assert_eq!(state(&of(&["a_1"]), &pc, false, None), (Some(true), true));
        assert_eq!(state(&of(&["a_1", "b_1"]), &pc, false, Some(Ownership::Owned)), (Some(true), false), "one package is missing");
        assert_eq!(state(&of(&["b_1"]), &pc, false, Some(Ownership::Owned)), (Some(true), false));
        assert_eq!(state(&of(&["b_1"]), &pc, true, None), (Some(true), true), "its own files name the game");
        assert_eq!(state(&of(&[]), &pc, false, Some(Ownership::Pass)), (Some(true), true));
        assert_eq!(state(&of(&[]), &pc, false, Some(Ownership::None)), (Some(false), false));
        assert_eq!(state(&of(&[]), &pc, false, None), (None, false), "not answered yet");
    }

    #[test]
    fn an_add_on_on_the_pc_names_its_game() {
        let config = r#"<?xml version="1.0"?><Game configVersion="0"><Identity Name="Studio.Pack" Version="1.0.0.0"/>
            <ShellVisuals DefaultDisplayName="Energy Pack"/><StoreId>9NTEST000001</StoreId>
            <AllowedProducts><AllowedProduct>9NTEST000009</AllowedProduct></AllowedProducts></Game>"#;
        assert_eq!(local_from(config), Some(Local { product: "9NTEST000001".into(), title: Some("Energy Pack".into()), games: vec!["9NTEST000009".into()] }));
        assert_eq!(local_from("<Game><StoreId>9NTEST000009</StoreId></Game>"), None, "a game, not an add-on");
        assert_eq!(local_from("not xml"), None);
    }

    #[test]
    fn answers_age_and_questions_are_not_repeated_at_once() {
        let mut account = Account::default();
        assert!(account.due("A"));
        account.asked.insert("A".into(), Instant::now());
        assert!(!account.due("A"), "just asked");
        account.asked.clear();
        account.answers.insert("A".into(), (Ownership::Owned, Instant::now()));
        assert!(!account.due("A") && account.known("A") == Some(Ownership::Owned));
        if let Some(earlier) = Instant::now().checked_sub(Duration::from_secs(5 * 60)) {
            account.answers.insert("A".into(), (Ownership::Owned, earlier));
            account.answers.insert("B".into(), (Ownership::None, earlier));
            assert!(!account.due("A") && account.due("B"), "a DLC not owned may have been bought since");
        }
    }
}
