//! Catalog and authenticated transport for Epic cloud saves.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::Duration,
};

use reqwest::{Client, Response, StatusCode, Url};
use serde::Deserialize;
use serde_json::Value;

const DATA: &str = "datastorage-public-service-liveegs.live.use1a.on.epicgames.com";
const CATALOG: &str = "catalog-public-service-prod06.ol.epicgames.com";
const OBJECTS: &str = "eos-cloudsaves-live.s3.amazonaws.com";
const USER_AGENT: &str = "Aster/0.1 (game launcher)";
const LIST_LIMIT: usize = 32 * 1024 * 1024;
const CATALOG_LIMIT: usize = 2 * 1024 * 1024;
const MAX_OBJECTS: usize = 20_000;

// Restrict the latch to the account that received a refusal, until Aster restarts.
static DENIED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    Disabled,
    PermissionDenied,
    Unavailable,
    InvalidResponse,
    Limit,
    Incomplete,
    AlreadyExists,
}

#[derive(Clone)]
pub(super) struct CloudAttributes {
    pub folder: String,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

// No Debug implementation. Signed URLs must stay out of logs and UI.
#[derive(Clone)]
pub(super) struct SignedUrl(Url);

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireObject {
    #[serde(default)]
    hash: Option<String>,
    #[serde(default)]
    last_modified: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    file_locked: bool,
    #[serde(default)]
    read_link: Option<String>,
    #[serde(default)]
    write_link: Option<String>,
}

#[derive(Deserialize)]
struct WireListing {
    files: BTreeMap<String, WireObject>,
}

#[derive(Clone)]
pub(super) struct Object {
    pub hash: Option<String>,
    pub last_modified: Option<String>,
    pub size: Option<u64>,
    pub locked: bool,
    pub read: Option<SignedUrl>,
}

impl Object {
    /// When Epic stored it (Unix seconds), as its server says; nothing when it doesn't say.
    pub(super) fn modified(&self) -> Option<i64> {
        self.last_modified.as_deref().and_then(server_stamp).map(|(seconds, _)| seconds)
    }
}

pub(super) struct Listing {
    files: BTreeMap<String, Object>,
}

type ManifestSnapshot = Vec<(String, Option<String>, Option<String>, Option<u64>, bool)>;

impl Listing {
    pub(super) fn latest(&self) -> Result<Option<(&str, &Object)>, Error> {
        let mut newest = None;
        let mut newest_incomplete = None;
        for (key, object) in self.files.iter().filter(|(key, _)| key.starts_with("manifests/")) {
            let stamp = &key["manifests/".len()..][..19];
            let order = object.last_modified.as_deref().map(server_stamp)
                .unwrap_or_else(|| stamp_time(stamp)).ok_or(Error::InvalidResponse)?;
            let incomplete = object.locked || object.read.is_none() || object.size == Some(0)
                || (object.size.is_none() && object.last_modified.is_none() && object.hash.is_none());
            if incomplete {
                newest_incomplete = newest_incomplete.max(Some((order, key)));
            } else if newest.is_none_or(|(time, name, _)| (order, key) > (time, name)) {
                newest = Some((order, key, object));
            }
        }
        if newest_incomplete.is_some_and(|pending| newest.is_none_or(|(order, key, _)| pending >= (order, key))) {
            return Err(Error::Incomplete);
        }
        Ok(newest.map(|(_, key, object)| (key.as_str(), object)))
    }

    pub(super) fn object(&self, key: &str) -> Option<&Object> {
        self.files.get(key)
    }

    // Snapshot all manifest metadata, without retaining volatile signed links.
    // Re-read before committing an upload. A concurrent reservation should also change the snapshot.
    pub(super) fn manifest_snapshot(&self) -> ManifestSnapshot {
        self.files.iter().filter(|(key, _)| key.starts_with("manifests/"))
            .map(|(key, object)| (key.clone(), object.hash.clone(), object.last_modified.clone(), object.size, object.locked))
            .collect()
    }

    pub(super) fn unchanged_except(&self, before: &ManifestSnapshot, key: &str) -> bool {
        let mut current = self.manifest_snapshot();
        current.retain(|entry| entry.0 != key);
        current == *before
    }

    pub(super) fn unchanged_for_publish(&self, before: &ManifestSnapshot, key: &str) -> bool {
        self.unchanged_except(before, key) && self.files.get(key).is_none_or(|pending| {
            !pending.locked && pending.hash.is_none()
                && (pending.size == Some(0) || pending.size.is_none() && pending.read.is_none())
        })
    }
}

pub(super) struct Transport {
    api: Client,
    objects: Client,
}

impl Transport {
    pub(super) fn new() -> Result<Self, Error> {
        let client = || Client::builder()
            .user_agent(USER_AGENT)
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(35))
            .build().map_err(|_| Error::Unavailable);
        Ok(Self { api: client()?, objects: client()? })
    }

    #[cfg(test)]
    fn clear_permission_latch(account: &str) {
        DENIED.lock().unwrap_or_else(|error| error.into_inner()).remove(account);
    }

    pub(super) async fn catalogue(
        &self, token: &str, account: &str, namespace: &str, item: &str,
    ) -> Result<Option<CloudAttributes>, Error> {
        check_account(account)?;
        if !plain_id(namespace) || !plain_id(item) {
            return Err(Error::InvalidResponse);
        }
        let url = format!("https://{CATALOG}/catalog/api/shared/namespace/{namespace}/bulk/items");
        let answer = self.api.get(url).bearer_auth(token)
            .query(&[("id", item), ("includeDLCDetails", "false"), ("includeMainGameDetails", "false"),
                     ("country", "US"), ("locale", "en")])
            .send().await.map_err(|_| Error::Unavailable)?;
        let bytes = checked_api_response(answer, account, CATALOG_LIMIT).await?;
        let data: Value = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)?;
        parse_attributes(&data, item)
    }

    pub(super) async fn list(&self, token: &str, account: &str, app: &str) -> Result<Listing, Error> {
        let url = endpoint(account, app)?;
        let answer = self.api.get(url).bearer_auth(token).send().await.map_err(|_| Error::Unavailable)?;
        let bytes = checked_api_response(answer, account, LIST_LIMIT).await?;
        let entries = wire_listing(&bytes)?;
        parse_listing(entries, account, app)
    }

    pub(super) async fn reserve_upload(
        &self, token: &str, account: &str, app: &str, keys: &[String],
    ) -> Result<BTreeMap<String, SignedUrl>, Error> {
        let url = endpoint(account, app)?;
        if keys.is_empty() || keys.len() > MAX_OBJECTS || keys.iter().any(|key| !object_key(key)) {
            return Err(Error::InvalidResponse);
        }
        let requested: BTreeSet<&str> = keys.iter().map(String::as_str).collect();
        if requested.len() != keys.len() {
            return Err(Error::InvalidResponse);
        }
        let answer = self.api.post(url).bearer_auth(token).json(&serde_json::json!({ "files": keys }))
            .send().await.map_err(|_| Error::Unavailable)?;
        let bytes = checked_api_response(answer, account, LIST_LIMIT).await?;
        parse_upload_links(wire_listing(&bytes)?, account, app, &requested)
    }

    pub(super) async fn read(&self, link: &SignedUrl, limit: usize) -> Result<Vec<u8>, Error> {
        let answer = self.objects.get(link.0.clone()).send().await.map_err(|_| Error::Unavailable)?;
        // A 403 here can be an expired signature. It is not a refusal from the account API.
        if !answer.status().is_success() {
            return Err(Error::Unavailable);
        }
        capped_body(answer, limit).await
    }

    pub(super) async fn write(&self, link: &SignedUrl, bytes: Vec<u8>) -> Result<(), Error> {
        let answer = self.objects.put(link.0.clone()).header(reqwest::header::IF_NONE_MATCH, "*")
            .body(bytes).send().await.map_err(|_| Error::Unavailable)?;
        match answer.status() {
            status if status.is_success() => Ok(()),
            StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => Err(Error::AlreadyExists),
            _ => Err(Error::Unavailable),
        }
    }
}

fn check_account(account: &str) -> Result<(), Error> {
    if !plain_id(account) {
        return Err(Error::InvalidResponse);
    }
    if DENIED.lock().unwrap_or_else(|error| error.into_inner()).contains(account) {
        return Err(Error::Disabled);
    }
    Ok(())
}

fn endpoint(account: &str, app: &str) -> Result<String, Error> {
    check_account(account)?;
    if !plain_id(app) {
        return Err(Error::InvalidResponse);
    }
    Ok(format!("https://{DATA}/api/v1/access/egstore/savesync/{account}/{app}/"))
}

async fn checked_api_response(answer: Response, account: &str, limit: usize) -> Result<Vec<u8>, Error> {
    api_status(answer.status(), account)?;
    capped_body(answer, limit).await
}

fn api_status(status: StatusCode, account: &str) -> Result<(), Error> {
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        DENIED.lock().unwrap_or_else(|error| error.into_inner()).insert(account.to_owned());
        return Err(Error::PermissionDenied);
    }
    if status.is_success() { Ok(()) } else { Err(Error::Unavailable) }
}

async fn capped_body(mut answer: Response, limit: usize) -> Result<Vec<u8>, Error> {
    if answer.content_length().is_some_and(|size| size > limit as u64) {
        return Err(Error::Limit);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|_| Error::Unavailable)? {
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(Error::Limit);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn parse_attributes(data: &Value, item: &str) -> Result<Option<CloudAttributes>, Error> {
    let details = data.as_object().and_then(|items| items.get(item)).ok_or(Error::InvalidResponse)?;
    let Some(attributes) = details.get("customAttributes").and_then(Value::as_object) else {
        return Ok(None);
    };
    let value = |key| -> Result<Option<&str>, Error> {
        let Some(attribute) = attributes.get(key) else { return Ok(None); };
        let text = attribute.get("value").and_then(Value::as_str).ok_or(Error::InvalidResponse)?.trim();
        if text.len() > 8192 || text.chars().any(char::is_control) { return Err(Error::Limit); }
        Ok((!text.is_empty()).then_some(text))
    };
    let Some(folder) = value("CloudSaveFolder")? else { return Ok(None); };
    let filters = |key| -> Result<Vec<String>, Error> {
        Ok(value(key)?.into_iter().flat_map(|text| text.split(','))
            .map(str::trim).filter(|pattern| !pattern.is_empty())
            .map(|pattern| pattern.replace('\\', "/")).collect())
    };
    Ok(Some(CloudAttributes {
        folder: folder.to_owned(), include: filters("CloudIncludeList")?, exclude: filters("CloudExcludeList")?,
    }))
}

fn wire_listing(bytes: &[u8]) -> Result<BTreeMap<String, WireObject>, Error> {
    let wire: WireListing = serde_json::from_slice(bytes).map_err(|_| Error::InvalidResponse)?;
    if wire.files.len() > MAX_OBJECTS {
        return Err(Error::Limit);
    }
    Ok(wire.files)
}

fn parse_listing(files: BTreeMap<String, WireObject>, account: &str, app: &str) -> Result<Listing, Error> {
    let mut objects = BTreeMap::new();
    for (name, wire) in files {
        let key = scoped_path(&name, account, app).ok_or(Error::InvalidResponse)?;
        // Full listings may retain unused chunks from older or newer BuildPatch layouts.
        // The selected manifest's referenced chunks still have to be present and verifiable.
        if ["Chunks/", "ChunksV2/", "ChunksV3/", "ChunksV5/"].iter().any(|prefix| key.starts_with(prefix)) {
            continue;
        }
        if !object_key(key) { return Err(Error::InvalidResponse); }
        let read = wire.read_link.as_deref().map(|url| signed_link(url, account, app, key)).transpose()?;
        let object = Object {
            hash: wire.hash, last_modified: wire.last_modified, size: wire.size, locked: wire.file_locked, read,
        };
        if objects.insert(key.to_owned(), object).is_some() {
            return Err(Error::InvalidResponse);
        }
    }
    Ok(Listing { files: objects })
}

fn parse_upload_links(
    files: BTreeMap<String, WireObject>, account: &str, app: &str, requested: &BTreeSet<&str>,
) -> Result<BTreeMap<String, SignedUrl>, Error> {
    let mut links = BTreeMap::new();
    for (name, wire) in files {
        let key = scoped_key(&name, account, app).ok_or(Error::InvalidResponse)?;
        if !requested.contains(key) || wire.file_locked {
            return Err(Error::InvalidResponse);
        }
        let url = wire.write_link.as_deref().ok_or(Error::Incomplete)?;
        let link = signed_link(url, account, app, key)?;
        if links.insert(key.to_owned(), link).is_some() {
            return Err(Error::InvalidResponse);
        }
    }
    if links.len() == requested.len() { Ok(links) } else { Err(Error::Incomplete) }
}

fn plain_id(value: &str) -> bool {
    !matches!(value, "" | "." | "..")
        && value.len() < 128
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

fn scoped_key<'a>(name: &'a str, account: &str, app: &str) -> Option<&'a str> {
    let key = scoped_path(name, account, app)?;
    object_key(key).then_some(key)
}

fn scoped_path<'a>(name: &'a str, account: &str, app: &str) -> Option<&'a str> {
    if let Some(full) = name.strip_prefix("savesync/")
        .or_else(|| name.strip_prefix("egstore/savesync/"))
    {
        let (stored_account, after_account) = full.split_once('/')?;
        let (stored_app, relative) = after_account.split_once('/')?;
        if stored_account != account || stored_app != app { return None; }
        Some(relative)
    } else {
        Some(name)
    }
}

fn object_key(name: &str) -> bool {
    if let Some(date) = name.strip_prefix("manifests/").and_then(|rest| rest.strip_suffix(".manifest")) {
        return manifest_stamp(date);
    }
    let Some(rest) = name.strip_prefix("ChunksV4/") else { return false; };
    let Some((group, file)) = rest.split_once('/') else { return false; };
    let Some((hash, guid)) = file.strip_suffix(".chunk").and_then(|stem| stem.split_once('_')) else {
        return false;
    };
    group.len() == 2 && group.bytes().all(|digit| digit.is_ascii_digit())
        && hash.len() == 16 && hash.bytes().all(|digit| digit.is_ascii_hexdigit())
        && guid.len() == 32 && guid.bytes().all(|digit| digit.is_ascii_hexdigit())
}

fn manifest_stamp(stamp: &str) -> bool {
    let bytes = stamp.as_bytes();
    if bytes.len() != 19 || [4, 7, 13, 16].into_iter().any(|index| bytes[index] != b'.') || bytes[10] != b'-'
        || bytes.iter().enumerate().any(|(index, byte)| ![4, 7, 10, 13, 16].contains(&index) && !byte.is_ascii_digit())
    {
        return false;
    }
    stamp_time(stamp).is_some()
}

fn stamp_time(stamp: &str) -> Option<(i64, u32)> {
    let year = stamp.get(..4)?.parse::<i32>().ok()?;
    if year < 1 { return None; }
    let month = time::Month::try_from(stamp.get(5..7)?.parse::<u8>().ok()?).ok()?;
    let day = stamp.get(8..10)?.parse().ok()?;
    let date = time::Date::from_calendar_date(year, month, day).ok()?;
    let when = date.with_hms(stamp.get(11..13)?.parse().ok()?, stamp.get(14..16)?.parse().ok()?,
        stamp.get(17..19)?.parse().ok()?).ok()?;
    Some((when.assume_utc().unix_timestamp(), 0))
}

fn server_stamp(stamp: &str) -> Option<(i64, u32)> {
    let bytes = stamp.as_bytes();
    if bytes.get(4) != Some(&b'-') || bytes.get(7) != Some(&b'-')
        || bytes.get(10) != Some(&b'T') || bytes.get(13) != Some(&b':') || bytes.get(16) != Some(&b':')
    {
        return None;
    }
    let tail = stamp.get(19..)?;
    let fraction = tail.strip_suffix('Z').or_else(|| tail.strip_suffix("+00:00"))?;
    let nanos = if let Some(fraction) = fraction.strip_prefix('.') {
        if fraction.is_empty() || fraction.len() > 9 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        fraction.parse::<u32>().ok()? * 10u32.pow(9 - fraction.len() as u32)
    } else if fraction.is_empty() { 0 } else { return None; };
    Some((stamp_time(stamp)?.0, nanos))
}

fn signed_link(raw: &str, account: &str, app: &str, key: &str) -> Result<SignedUrl, Error> {
    if raw.len() > 8192 {
        return Err(Error::Limit);
    }
    let url = Url::parse(raw).map_err(|_| Error::InvalidResponse)?;
    let expected = format!("/savesync/{account}/{app}/{key}");
    // Exact read/write object binding. Comparing the serialized URL to the original rejects a
    // path URL parsing normalized, while leaving its presigned query byte-for-byte unchanged.
    if url.scheme() != "https" || url.host_str() != Some(OBJECTS) || url.port().is_some()
        || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some()
        || url.path() != expected || url.query().is_none_or(str::is_empty) || url.as_str() != raw
    {
        return Err(Error::InvalidResponse);
    }
    Ok(SignedUrl(url))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ACCOUNT: &str = "account";
    const APP: &str = "Game";
    const MANIFEST: &str = "manifests/2026.12.09-12.14.59.manifest";
    const CHUNK: &str = "ChunksV4/00/0123456789ABCDEF_0123456789ABCDEF0123456789ABCDEF.chunk";

    fn object_url(account: &str, key: &str) -> String {
        format!("https://{OBJECTS}/savesync/{account}/{APP}/{key}?X-Amz-Signature=synthetic")
    }

    #[test]
    fn only_known_cloud_objects_inside_our_account_and_app() {
        let full = format!("egstore/savesync/{ACCOUNT}/{APP}/{MANIFEST}");
        assert_eq!(scoped_key(&full, ACCOUNT, APP), Some(MANIFEST));
        assert_eq!(scoped_key(full.strip_prefix("egstore/").unwrap(), ACCOUNT, APP), Some(MANIFEST));
        assert_eq!(scoped_key(CHUNK, ACCOUNT, APP), Some(CHUNK));
        assert_eq!(scoped_key(&full, ACCOUNT, "Other"), None);
        assert!(scoped_key("manifests/2026.02.29-12.14.59.manifest", ACCOUNT, APP).is_none());
        assert!(scoped_key("manifests/../2026.12.09-12.14.59.manifest", ACCOUNT, APP).is_none());
    }

    #[test]
    fn object_url_requires_exact_https_host_and_identity() {
        let good = object_url(ACCOUNT, CHUNK);
        assert!(signed_link(&good, ACCOUNT, APP, CHUNK).is_ok());
        for url in [
            object_url("other", CHUNK), good.replace(OBJECTS, "other.s3.amazonaws.com"),
            good.replace(OBJECTS, &format!("{OBJECTS}.other.test")),
            good.replace(OBJECTS, &format!("name@{OBJECTS}")),
            good.replace("https://", "http://"),
            good.replace("/ChunksV4/", "/false/../ChunksV4/"),
            format!("{good}#untrusted"), object_url(ACCOUNT, MANIFEST),
        ] {
            assert!(signed_link(&url, ACCOUNT, APP, CHUNK).is_err());
        }
    }

    #[test]
    fn latest_reservation_must_never_look_like_empty_cloud() {
        let fixture = json!({ "files": {
            (MANIFEST): { "hash": null, "lastModified": null, "size": 0, "readLink": object_url(ACCOUNT, MANIFEST) },
            (CHUNK): { "readLink": object_url(ACCOUNT, CHUNK) },
        }});
        let from = || wire_listing(&serde_json::to_vec(&fixture).unwrap()).unwrap();
        let cloud = parse_listing(from(), ACCOUNT, APP).unwrap();
        assert_eq!(cloud.latest().err(), Some(Error::Incomplete));
        assert!(cloud.object(CHUNK).is_some());
        let mut files = from();
        files.get_mut(MANIFEST).unwrap().size = Some(150);
        let cloud = parse_listing(files, ACCOUNT, APP).unwrap();
        assert_eq!(cloud.latest().unwrap().map(|(key, _)| key), Some(MANIFEST));
    }

    #[test]
    fn newest_server_revision_wins_and_extra_chunk_versions_do_not_hide_it() {
        let newer_name = "manifests/2026.12.09-12.15.00.manifest";
        let fixture = json!({ "files": {
            (MANIFEST): { "lastModified": "2026-12-09T14:00:00.010Z", "size": 240, "readLink": object_url(ACCOUNT, MANIFEST) },
            (newer_name): { "lastModified": "2026-12-09T14:00:00.000+00:00", "size": 500, "readLink": object_url(ACCOUNT, newer_name) },
            "ChunksV3/00/old.chunk": {},
            "ChunksV5/00/new.chunk": {},
        }});
        let listed = parse_listing(wire_listing(&serde_json::to_vec(&fixture).unwrap()).unwrap(), ACCOUNT, APP).unwrap();
        assert_eq!(listed.latest().unwrap().map(|(key, _)| key), Some(MANIFEST));
        assert!(listed.object("ChunksV5/00/new.chunk").is_none());
    }

    #[test]
    fn only_our_empty_reservation_may_change_before_publish() {
        let next = "manifests/2026.12.09-12.15.00.manifest";
        let another = "manifests/2026.12.09-12.16.00.manifest";
        let fixture = json!({ "files": {
            (MANIFEST): { "size": 240, "readLink": object_url(ACCOUNT, MANIFEST) },
            (next): { "size": 0 },
            (another): { "size": 312, "readLink": object_url(ACCOUNT, another) },
        }});
        let mut files = wire_listing(&serde_json::to_vec(&fixture).unwrap()).unwrap();
        let mut previous = files.clone();
        previous.remove(next);
        previous.remove(another);
        let before = parse_listing(previous, ACCOUNT, APP).unwrap().manifest_snapshot();
        assert!(!parse_listing(files.clone(), ACCOUNT, APP).unwrap().unchanged_for_publish(&before, next));
        files.remove(another);
        assert!(parse_listing(files.clone(), ACCOUNT, APP).unwrap().unchanged_for_publish(&before, next));
        files.get_mut(next).unwrap().size = Some(100);
        assert!(!parse_listing(files, ACCOUNT, APP).unwrap().unchanged_for_publish(&before, next));
    }

    #[test]
    fn full_and_relative_aliases_cannot_claim_the_same_cloud_object() {
        let full = format!("egstore/savesync/{ACCOUNT}/{APP}/{MANIFEST}");
        let fixture = json!({ "files": {
            (MANIFEST): { "readLink": object_url(ACCOUNT, MANIFEST) },
            (full): { "readLink": object_url(ACCOUNT, MANIFEST) },
        }});
        let entries = wire_listing(&serde_json::to_vec(&fixture).unwrap()).unwrap();
        assert!(matches!(parse_listing(entries, ACCOUNT, APP), Err(Error::InvalidResponse)));
    }

    #[test]
    fn upload_requires_one_link_for_every_object() {
        let requested = BTreeSet::from([MANIFEST, CHUNK]);
        let fixture = json!({ "files": {
            (MANIFEST): { "writeLink": object_url(ACCOUNT, MANIFEST) },
            (CHUNK): { "writeLink": object_url(ACCOUNT, CHUNK) },
        }});
        let from = || wire_listing(&serde_json::to_vec(&fixture).unwrap()).unwrap();
        assert_eq!(parse_upload_links(from(), ACCOUNT, APP, &requested).unwrap().len(), 2);
        let mut missing = from();
        missing.remove(CHUNK);
        assert!(matches!(parse_upload_links(missing, ACCOUNT, APP, &requested), Err(Error::Incomplete)));
    }

    #[test]
    fn a_denied_account_does_not_disable_another_account() {
        assert_eq!(api_status(StatusCode::UNAUTHORIZED, "test-epic-A"), Err(Error::PermissionDenied));
        assert_eq!(check_account("test-epic-A"), Err(Error::Disabled));
        assert_eq!(check_account("test-epic-B"), Ok(()));
        Transport::clear_permission_latch("test-epic-A");
        assert_eq!(check_account("test-epic-A"), Ok(()));
    }

    #[test]
    fn catalogue_reads_both_filters_and_rejects_malformed_capability() {
        let fixture = json!({ "item": { "customAttributes": {
            "CloudSaveFolder": { "value": "{AppData}/AsterFixture" },
            "CloudIncludeList": { "value": " *.sav, slots\\" },
            "CloudExcludeList": { "value": "*.tmp" },
        }}});
        let attrs = parse_attributes(&fixture, "item").unwrap().unwrap();
        assert_eq!(attrs.folder, "{AppData}/AsterFixture");
        assert_eq!(attrs.include, ["*.sav", "slots/"]);
        assert_eq!(attrs.exclude, ["*.tmp"]);
        assert!(parse_attributes(&fixture, "other").is_err());
    }
}
