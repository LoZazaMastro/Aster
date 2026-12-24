//! Steam's launch options window, through Steam's own page (steam_options.js). Batman: Arkham City, 23 Dec: the
//! window answers accessibility with three empty panes, so it was always left to the player in Steam's style.
use super::{connect, evaluate_value, steam_owner, Value, PAGE};
use crate::steam_dialog_uia::{Control, Failure, Kind, Snapshot, Target};
use serde_json::json;
use std::sync::Mutex;
use std::time::Duration;

/// Snapshots read here are numbered from this one on, so an answer finds its way back to the page.
const FIRST: u64 = 1 << 40;
const BUDGET: Duration = Duration::from_millis(1400);

struct Read { target: Target, appid: u32, snapshot: Snapshot }
static LAST: Mutex<Option<Read>> = Mutex::new(None);

pub(crate) fn owns(version: u64) -> bool { version >= FIRST }

fn run(appid: u32, press: Option<usize>, expected: &Value) -> Option<Value> {
    let expression = format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && ({})({})",
        include_str!("steam_options.js"), json!({"appid": appid, "press": press, "expected": expected}),
    );
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(BUDGET, async {
            evaluate_value(connect(steam_owner()?).await?, &expression).await
        }).await.ok().flatten()
    })
}

fn controls(value: &Value) -> Option<Vec<Control>> {
    value.as_array()?.iter().enumerate().map(|(index, item)| Some(Control {
        id: index as u32 + 1,
        name: item["name"].as_str()?.to_owned(),
        kind: match item["kind"].as_str()? { "radio" => Kind::Radio, "button" => Kind::Button, _ => return None },
        selected: item["selected"].as_bool(),
        enabled: item["enabled"].as_bool()?,
    })).collect()
}

/// What the page is asked to find again before it presses anything.
fn expected(controls: &[Control]) -> Value {
    controls.iter().map(|control| json!({
        "name": control.name, "kind": control.kind, "selected": control.selected, "enabled": control.enabled,
    })).collect()
}

/// On a plain thread. None: this Steam has no page to ask, or the window is not in it yet.
pub(crate) fn read(target: Target, appid: u32) -> Option<Snapshot> {
    let reply = run(appid, None, &Value::Null)?;
    if reply["status"] != "read" { return None; }
    let (title, controls) = (reply["title"].as_str()?.to_owned(), controls(&reply["controls"])?);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let version = match last.as_ref() {
        Some(old) if old.target == target && old.snapshot.controls == controls => old.snapshot.version,
        Some(old) => old.snapshot.version + 1,
        None => FIRST,
    };
    let snapshot = Snapshot { launch: target.launch, version, title, text: Vec::new(), controls };
    *last = Some(Read { target, appid, snapshot: snapshot.clone() });
    Some(snapshot)
}

pub(crate) fn respond(launch: u64, version: u64, id: u32) -> Result<(), Failure> {
    let (target, appid, wanted) = {
        let last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let read = last.as_ref().filter(|read| read.snapshot.launch == launch && read.snapshot.version == version)
            .ok_or(Failure::Stale)?;
        (read.target, read.appid, expected(&read.snapshot.controls))
    };
    if !target.is_live() || !crate::steam_dialog_frame::allows_action(target) { return Err(Failure::Stale); }
    let reply = run(appid, Some((id as usize).checked_sub(1).ok_or(Failure::Stale)?), &wanted);
    match reply.as_ref().and_then(|reply| reply["status"].as_str()) {
        Some("pressed") => Ok(()),
        Some(status) => {
            crate::log::warn(&format!("Steam start options {appid}: the choice was not pressed, Steam's window answered «{status}»"));
            Err(Failure::Stale)
        }
        // The press may have closed the window before the page could answer.
        None => Err(Failure::StatusUnknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_asked_to_find_exactly_what_was_shown() {
        let page = json!([
            {"name": "Play Batman", "kind": "radio", "selected": true, "enabled": true},
            {"name": "Configure", "kind": "radio", "selected": false, "enabled": true},
            {"name": "Play", "kind": "button", "selected": null, "enabled": true},
        ]);
        let read = controls(&page).unwrap();
        assert_eq!(read.iter().map(|control| control.id).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(expected(&read), page);
        assert!(controls(&json!([{"name": "x", "kind": "link", "enabled": true}])).is_none());
        assert!(owns(FIRST) && !owns(12));
    }
}
