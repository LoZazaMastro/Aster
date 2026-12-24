//! Everything the Xbox account owns, from Microsoft's own list of purchases: the one the Xbox app
//! shows as «owned». The title history holds only what was started at least once, so a game
//! bought and never opened was missing from the Library however well the history was read.

use super::*;

/// Microsoft's purchases answer to a token of their own, made from the same Xbox sign-in.
const AUDIENCE: &str = "http://mp.microsoft.com/";
const QUERY: &str = "https://collections.mp.microsoft.com/v7.0/collections/query";
/// Microsoft's documented largest page («default and maximum value is 100»).
const PAGE: usize = 100;
/// Every Game Pass and Xbox subscription is sold under an id that begins like this.
const SUBSCRIPTION: &str = "CFQ7";

/// The Xbox Live user token of this run, by account: what tokens for other services are made from.
static USER_TOKEN: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);
/// The Authorization header for the purchases, by account, and when it expires.
static AUTH: std::sync::Mutex<Option<(String, String, i64)>> = std::sync::Mutex::new(None);
/// Until when the purchases are not asked again: Microsoft refused the token, and every new attempt would
/// renew the whole Xbox sign-in at each reading of the Library.
static REFUSED: std::sync::Mutex<i64> = std::sync::Mutex::new(0);

/// A new sign-in: nothing kept from the one before answers for it.
pub(super) fn forget() {
    *AUTH.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *REFUSED.lock().unwrap_or_else(|e| e.into_inner()) = 0;
}

pub(super) fn keep_user_token(xuid: &str, token: &str) {
    if xuid.is_empty() || token.is_empty() { return; }
    *USER_TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some((xuid.to_owned(), token.to_owned()));
}

fn user_token(xuid: &str) -> Option<String> {
    USER_TOKEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(of, _)| of == xuid).map(|(_, token)| token.clone())
}

async fn authorize(http: &reqwest::Client, user_token: &str) -> Result<(String, i64), String> {
    let response = xbox_xsts(http, user_token, AUDIENCE).await?;
    if !response.status().is_success() { return Err(format!("no token for the purchases, HTTP {}", response.status().as_u16())); }
    let body: Value = response.json().await.map_err(|_| "unreadable token answer".to_string())?;
    let token = body.get("Token").and_then(Value::as_str).filter(|token| !token.is_empty());
    let user = body.pointer("/DisplayClaims/xui/0/uhs").and_then(Value::as_str).filter(|user| !user.is_empty());
    let (Some(token), Some(user)) = (token, user) else { return Err("no token for the purchases".into()) };
    let until = body.get("NotAfter").and_then(Value::as_str).and_then(parse_iso).unwrap_or_else(|| now() + 3600);
    Ok((format!("XBL3.0 x={user};{token}"), until))
}

async fn auth(app: &AppHandle, http: &reqwest::Client) -> Result<String, String> {
    if *REFUSED.lock().unwrap_or_else(|e| e.into_inner()) > now() { return Err("refused a short while ago, asked again later".into()); }
    let session = xbox_session(app).await?;
    let kept = AUTH.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some((_, header, _)) = kept.filter(|(of, _, until)| *of == session.xuid && *until > now() + 300) { return Ok(header); }
    let mut answer = Err("no user token".to_string());
    if let Some(token) = user_token(&session.xuid) { answer = authorize(http, &token).await; }
    let mut xuid = session.xuid;
    if answer.is_err() {
        // A session kept from an earlier run has no user token: one renewal gives it.
        xuid = xbox_session_renewed(app, true).await?.xuid;
        answer = authorize(http, &user_token(&xuid).ok_or("no user token")?).await;
    }
    if answer.is_err() { *REFUSED.lock().unwrap_or_else(|e| e.into_inner()) = now() + 3600; }
    let (header, until) = answer?;
    *AUTH.lock().unwrap_or_else(|e| e.into_inner()) = Some((xuid, header.clone(), until));
    Ok(header)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing { Bought, Subscription, Other }

/// The same rule as the Store's licences on this PC (`LICENCE_STATE` in install.rs): a lasting licence is a
/// purchase, one tied to a subscription is Game Pass, one that ends by itself is a trial or a loan.
fn standing(item: &Value) -> Standing {
    let text = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default();
    if !text("status").is_empty() && !text("status").eq_ignore_ascii_case("Active") { return Standing::Other; }
    if text("skuType").eq_ignore_ascii_case("Trial") || item.get("isTrial").and_then(Value::as_bool) == Some(true) { return Standing::Other; }
    let through: Vec<&str> = item.get("satisfiedByProductIds").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    if !text("recurrenceId").is_empty() || !through.is_empty() && through.iter().all(|id| id.to_ascii_uppercase().starts_with(SUBSCRIPTION)) {
        return Standing::Subscription;
    }
    let end = text("endDate");
    if end.is_empty() || end.get(..4).and_then(|year| year.parse::<u32>().ok()).is_some_and(|year| year >= 9000) { Standing::Bought } else { Standing::Other }
}

/// Store ids (upper case) of every game bought on the account, on any platform.
async fn bought(app: &AppHandle, http: &reqwest::Client) -> Result<Vec<String>, String> {
    let header = auth(app, http).await?;
    let market = crate::gamepass::market("en-US");
    let (mut ids, mut items, mut subscription, mut other) = (Vec::new(), 0, 0, 0);
    let mut next = String::new();
    for _ in 0..100 {
        let response = http.post(QUERY).header("Authorization", &header).json(&serde_json::json!({
            "beneficiaries": [], "market": market, "includeDuplicates": true, "checkSatisfyingEntitlements": true,
            "expandSatisfyingItems": true, "showSatisfiedBy": true, "maxPageSize": PAGE, "validityType": "Valid",
            "entitlementFilters": ["*:Game"], "continuationToken": next,
        })).send().await.map_err(|_| "the purchases could not be reached".to_string())?;
        if !response.status().is_success() {
            // A refused header is not kept: the next scan makes another.
            *AUTH.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return Err(format!("the purchases answered HTTP {}", response.status().as_u16()));
        }
        let body: Value = response.json().await.map_err(|_| "unreadable purchases".to_string())?;
        let page = body.get("items").and_then(Value::as_array).ok_or("the purchases have no list")?;
        items += page.len();
        for item in page {
            match standing(item) {
                Standing::Bought => ids.extend(item.get("productId").and_then(Value::as_str)
                    .filter(|id| crate::xbox_store::checked(id).is_ok()).map(str::to_ascii_uppercase)),
                Standing::Subscription => subscription += 1,
                Standing::Other => other += 1,
            }
        }
        next = body.get("continuationToken").and_then(Value::as_str).unwrap_or_default().to_owned();
        // Only the token says whether more follows: a page can come shorter than asked.
        if next.is_empty() || page.is_empty() { break; }
    }
    ids.sort();
    ids.dedup();
    crate::log::info(&format!("xbox purchases: {items} entries; {} games bought, {subscription} entries through a subscription, {other} trials, loans or ended", ids.len()));
    Ok(ids)
}

#[derive(Default)]
struct Joined { confirmed: usize, added: Vec<String>, console: Vec<String>, silent: usize, unpackaged: usize }

/// Puts the bought games on the list: the ones the history has become bought, the others join it.
fn join(titles: &mut Vec<XboxTitle>, bought: &[String], facts: &BTreeMap<String, XboxProductFacts>) -> Joined {
    let mut done = Joined::default();
    let confirm = |title: &mut XboxTitle, id: &str| {
        if !title.local_only || title.store_owned == Some(true) { return false; }
        prefer_xbox_product(title, id);
        title.store_owned = Some(true);
        title.store_checked = now();
        title.store_answer_schema = XBOX_OWNERSHIP_SCHEMA;
        true
    };
    for title in titles.iter_mut() {
        let Some(id) = xbox_title_products(title).find(|id| bought.iter().any(|own| own.eq_ignore_ascii_case(id))).map(str::to_owned) else { continue };
        if confirm(title, &id) { done.confirmed += 1; }
    }
    // A bundle gives the games inside it: each is a game of its own in the Library.
    let mut ids: Vec<&String> = Vec::new();
    for id in bought {
        let parts: Vec<&String> = facts.get(id).into_iter().flat_map(|fact| fact.parts.iter())
            .filter(|part| facts.get(*part).is_some_and(|fact| fact.game)).collect();
        if parts.is_empty() { ids.push(id) } else { ids.extend(parts) }
    }
    ids.sort();
    ids.dedup();
    for id in ids {
        let Some(fact) = facts.get(id) else { done.silent += 1; continue };
        if !fact.game { continue; }
        if !fact.desktop && !fact.universal { done.console.push(fact.title.clone()); continue; }
        if fact.pfn.is_empty() || fact.title.is_empty() { done.unpackaged += 1; continue; }
        if let Some(title) = titles.iter_mut().find(|title| title.pfn.eq_ignore_ascii_case(&fact.pfn)
            || xbox_title_products(title).any(|own| own.eq_ignore_ascii_case(id))) {
            if confirm(title, id) { done.confirmed += 1; }
            continue;
        }
        done.added.push(fact.title.clone());
        titles.push(XboxTitle {
            pfn: fact.pfn.clone(), name: fact.title.replace("(PC)", "").trim().to_owned(), minutes: 0, last_played: 0,
            image: fact.image.clone(), product_id: Some(id.clone()), achievements: None, title_id: String::new(),
            local_only: true, store_owned: Some(true), store_checked: now(), store_answer_schema: XBOX_OWNERSHIP_SCHEMA,
            other_products: Vec::new(), pc_per_catalog: true, from_purchases: true, played_on_pc: false, store_pass: false,
        });
    }
    done
}

/// Game names only, so a missing game can be looked for in the log.
fn names(list: &mut [String]) -> String {
    list.sort_by_key(|name| name.to_lowercase());
    let shown = list.iter().take(150).map(String::as_str).collect::<Vec<_>>().join(", ");
    if list.len() > 150 { shown + ", …" } else { shown }
}

/// Adds what was bought to the titles of the history. Without an answer the games learned this
/// way before stay, and the Library is what the history and the Store say, as it was.
pub(super) async fn complete(app: &AppHandle, http: &reqwest::Client, titles: &mut Vec<XboxTitle>) {
    let ids = match bought(app, http).await {
        Ok(ids) => ids,
        Err(error) => {
            crate::log::warn(&format!("xbox purchases: {error}; the games known from before stay"));
            let state = app.state::<AppState>();
            let known = state.cache.lock().unwrap().owned_xbox.clone();
            keep_known(titles, &known);
            return;
        }
    };
    // Microsoft answers «nothing» to an application it does not list the purchases for: that is no answer,
    // never the news that every game was given back.
    if ids.is_empty() {
        crate::log::warn("xbox purchases: no game in the answer; the games known from before stay");
        let state = app.state::<AppState>();
        let known = state.cache.lock().unwrap().owned_xbox.clone();
        keep_known(titles, &known);
        return;
    }
    let facts = xbox_product_facts(http, &ids).await;
    let mut done = join(titles, &ids, &facts);
    crate::log::info(&format!("xbox purchases: {} games of the history confirmed, {} added; left out: {} console only, {} the catalog didn't answer for, {} without a package name",
        done.confirmed, done.added.len(), done.console.len(), done.silent, done.unpackaged));
    if !done.added.is_empty() { crate::log::info(&format!("xbox purchases added: {}", names(&mut done.added))); }
    if !done.console.is_empty() { crate::log::info(&format!("xbox purchases with no PC version: {}", names(&mut done.console))); }
}

fn keep_known(titles: &mut Vec<XboxTitle>, known: &[XboxTitle]) {
    for title in known.iter().filter(|title| title.from_purchases) {
        if !titles.iter().any(|own| own.pfn.eq_ignore_ascii_case(&title.pfn)) { titles.push(title.clone()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(title: &str, desktop: bool, pfn: &str) -> XboxProductFacts {
        XboxProductFacts { game: true, desktop, title: title.into(), pfn: pfn.into(), ..Default::default() }
    }

    #[test]
    fn purchases_are_told_from_subscriptions_and_trials() {
        let item = |extra: Value| {
            let mut item = serde_json::json!({ "productId": "9N26X2PMTWBT", "status": "Active", "endDate": "9999-12-31T23:59:59.9999999+00:00" });
            for (key, value) in extra.as_object().unwrap() { item[key] = value.clone(); }
            standing(&item)
        };
        assert_eq!(item(serde_json::json!({})), Standing::Bought);
        assert_eq!(item(serde_json::json!({ "satisfiedByProductIds": ["9NBLGGH4V0FR"] })), Standing::Bought);
        assert_eq!(item(serde_json::json!({ "recurrenceId": "mdr:0:1" })), Standing::Subscription);
        assert_eq!(item(serde_json::json!({ "satisfiedByProductIds": ["CFQ7TTC0KGQ8"] })), Standing::Subscription);
        assert_eq!(item(serde_json::json!({ "skuType": "Trial" })), Standing::Other);
        assert_eq!(item(serde_json::json!({ "status": "Revoked" })), Standing::Other);
        assert_eq!(item(serde_json::json!({ "endDate": "2027-01-02T00:00:00Z" })), Standing::Other);
    }

    #[test]
    fn a_game_bought_and_never_started_joins_and_a_console_one_does_not() {
        let mut bundle = fact("Two Games", true, "One_x");
        bundle.parts = vec!["PARTONE00001".into(), "PARTTWO00002".into()];
        let facts = BTreeMap::from([
            ("NEVERPLAYED1".to_string(), fact("Never Played (PC)", true, "Never_x")),
            ("CONSOLEONLY1".to_string(), fact("Console Only", false, "Console_x")),
            ("BUNDLE000001".to_string(), bundle),
            ("PARTONE00001".to_string(), fact("One", true, "One_x")),
            ("PARTTWO00002".to_string(), fact("Two", true, "Two_x")),
        ]);
        let ids: Vec<String> = ["BUNDLE000001", "CONSOLEONLY1", "NEVERPLAYED1"].map(String::from).to_vec();
        let mut titles = Vec::new();
        let done = join(&mut titles, &ids, &facts);
        assert_eq!(titles.iter().map(|title| title.name.as_str()).collect::<Vec<_>>(), ["Never Played", "One", "Two"]);
        assert_eq!(done.console, ["Console Only"]);
        // The second scan has nothing to add, and a scan without an answer keeps them.
        assert!(join(&mut titles, &ids, &facts).added.is_empty());
        let mut history = Vec::new();
        keep_known(&mut history, &titles);
        assert_eq!(history.len(), 3);
        let mut games = Vec::new();
        merge_xbox(&mut games, &titles);
        assert_eq!(games.len(), 3);
    }
}
