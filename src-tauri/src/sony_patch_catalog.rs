//! Supplemental PS1 and PS2 records from PeterDelta. Match exact native filenames and
//! import only the named section the player chose. Nothing is written while browsing.
use super::{pinned, section_header, write_game_config, MAX_TEXT, READ, UNAVAILABLE};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::Path;

static SOURCE: pinned::Catalog<Vec<u8>> = pinned::Catalog::new(
    "https://codeload.github.com/PeterDelta/PCSX2/zip/a70812a89913827fded98bb4d0df50e472bebdb1",
    "e403ec23a7bf956337d57dd95f709ff3fb28985560eb606877e8fc78216861ca",
    1_634_520,
    Some,
);

pub(super) async fn prepare(app: &tauri::AppHandle) {
    let _ = SOURCE.load(app).await;
}

pub(super) fn sections(stem: &str, ps1: bool) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    let Some(bytes) = SOURCE.get() else {
        return result;
    };
    let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(bytes)) else {
        return result;
    };
    let root = "PCSX2-a70812a89913827fded98bb4d0df50e472bebdb1";
    let name = if ps1 {
        format!("{root}/.Playstation PS1/{stem}.cht")
    } else {
        format!("{root}/patches/{stem}.pnach")
    };
    let Ok(file) = zip.by_name(&name) else {
        return result;
    };
    let mut text = String::new();
    if file.size() > MAX_TEXT
        || file.take(MAX_TEXT + 1).read_to_string(&mut text).is_err()
        || text.len() as u64 > MAX_TEXT
    {
        return result;
    }
    let mut entries = BTreeMap::<String, Option<String>>::new();
    for (name, body) in named_blocks(&text) {
        // Auto-selected patches and option lists need their own handling; never import those implicitly.
        if name == super::WS_PNACH
            || name == "No-Interlacing"
            || body
                .lines()
                .any(|line| line.trim_start().starts_with("OverrideAspectRatio"))
        {
            continue;
        }
        entries
            .entry(name)
            .and_modify(|previous| *previous = None)
            .or_insert(Some(body));
    }
    for (name, text) in entries {
        if let Some(text) = text {
            result.insert(name, text);
        }
    }
    result
}

fn named_blocks(text: &str) -> Vec<(String, String)> {
    let mut blocks = Vec::<(String, String)>::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        if let Some(name) = section_header(line.trim()) {
            blocks.push((name.into(), format!("[{name}]\n")));
        } else if let Some((_, body)) = blocks.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    blocks
}

pub(super) struct Import {
    pub folder: std::path::PathBuf,
    pub stem: String,
    pub text: String,
}

impl Import {
    pub fn publish(&self, root: &Path, extension: &str) -> Result<(), String> {
        if !self.folder.starts_with(root)
            || self
                .folder
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return Err(UNAVAILABLE.into());
        }
        let digest = Sha1::digest(self.text.as_bytes());
        let target = self
            .folder
            .join(format!("{}_Aster-{digest:x}.{extension}", self.stem));
        if target.try_exists().map_err(|_| READ)? {
            return Err(UNAVAILABLE.into());
        }
        write_game_config(&target, None, &self.text)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_requested_named_block_is_imported() {
        let sections = super::named_blocks(
            "patch=unlabelled\r\n[60 FPS]\r\npatch=one\r\n[Other]\npatch=two\n",
        );
        assert_eq!(
            sections[0],
            ("60 FPS".into(), "[60 FPS]\npatch=one\n".into())
        );
        assert_eq!(sections[1], ("Other".into(), "[Other]\npatch=two\n".into()));
    }
}
