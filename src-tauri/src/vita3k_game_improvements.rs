//! Vita3K uses a title/version/ELF/NID/name tuple as the native patch key.
//! The emulator validates the actual module NID at launch, including after updates.
use super::{
    pinned, ppsspp, read_optional, write_game_config, Compatibility, Improvement, READ,
    UNAVAILABLE, WRITE,
};
use crate::vita3k_launch::{self, Title};
use sha1::{Digest, Sha1};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

static OFFICIAL: pinned::Catalog<String> = pinned::Catalog::new(
    "https://raw.githubusercontent.com/Vita3K/vita3k-patches/2e5b22c9803301bcab0a7fc5d462fd03ab34649d/patch/patchlist.xml",
    "df6da25bacc4db2bdd0d344a90e66c20068b9024ead79bcfcfe7086985854360",
    28_891, |bytes| String::from_utf8(bytes).ok(),
);

pub(super) struct Game {
    pub binary: PathBuf,
    rom: PathBuf,
    stored: Option<String>,
    directory: PathBuf,
}

pub(super) fn target(app: &AppHandle, id: &str) -> Option<Game> {
    use crate::emulators::{emulated_title, game_profile, managed_emulator, saved_profiles};
    let state = app.state::<crate::store::AppState>();
    let user = state.user.lock().ok()?;
    let game = emulated_title(&user, id)?;
    let profiles = saved_profiles(&user.settings);
    let profile = game_profile(game, &profiles)?;
    if profile.preset != "vita3k"
        || !crate::launch_arguments::configured_text(&user.settings, id)
            .trim()
            .is_empty()
    {
        return None;
    }
    let binary = PathBuf::from(&profile.executable);
    if !managed_emulator(&binary, "vita3k", "Vita3K.exe", ".aster-package") {
        return None;
    }
    let root = binary.parent()?;
    let portable = root.join("portable");
    let directory = if portable.is_dir() {
        portable.join("patch")
    } else {
        root.join("patch")
    };
    if !ppsspp::safe_path(&directory) {
        return None;
    }
    let stored = vita3k_launch::stored_title(&game.args).map(str::to_owned);
    Some(Game {
        binary,
        rom: PathBuf::from(game.rom_path.as_ref()?),
        stored,
        directory,
    })
}

fn version_parts(value: &str) -> Option<Vec<u32>> {
    let mut parts = value
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<u32>>>()?;
    while parts.len() > 1 && parts.last() == Some(&0) {
        parts.pop();
    }
    Some(parts)
}

struct Choice {
    name: String,
    key: String,
    id: String,
}

fn choices(xml: &str, title: &Title) -> Result<Vec<Choice>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|_| READ)?;
    let root = doc.root_element();
    if !root.has_tag_name("Patch") {
        return Err(READ.into());
    }
    let version = title.version.as_deref().and_then(version_parts);
    let mut result = Vec::new();
    let mut ids = Vec::new();
    for node in root.children().filter(|n| n.is_element()) {
        if node.has_tag_name("TitleID") {
            ids = node
                .children()
                .filter(|n| n.has_tag_name("ID"))
                .filter_map(|n| n.text())
                .collect();
            continue;
        }
        if !node.has_tag_name("Metadata")
            || !ids.contains(&title.id.as_str())
            || !ids.iter().all(|id| crate::vita3k_trophies::valid_title(id))
        {
            continue;
        }
        let name = node.attribute("Name").unwrap_or("");
        let app = node.attribute("AppVer").unwrap_or("");
        let elf = node.attribute("AppElf").unwrap_or("");
        let nid = node.attribute("NID").unwrap_or("");
        if name.is_empty()
            || name.len() > 200
            || name.chars().any(char::is_control)
            || name.contains('|')
            || !elf.eq_ignore_ascii_case("eboot.bin")
            || (!app.is_empty() && (version.is_none() || version_parts(app) != version))
            || !nid
                .strip_prefix("0x")
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .is_some_and(|id| id > 0)
            || !node
                .descendants()
                .any(|n| n.has_tag_name("Line") && n.attribute("Type") == Some("bytes"))
        {
            continue;
        }
        // Vita3K deliberately uses the first regional ID, even when a later ID matched.
        let key = format!("{}|{app}|{elf}|{nid}|{name}", ids[0]);
        let id = format!("vita:{:x}", Sha1::digest(key.as_bytes()));
        result.push(Choice {
            name: name.into(),
            key,
            id,
        });
    }
    let mut names = std::collections::BTreeMap::new();
    for entry in &result {
        *names.entry(entry.name.clone()).or_insert(0) += 1;
    }
    result.retain(|entry| names[&entry.name] == 1);
    Ok(result)
}

fn config(text: &str) -> Result<roxmltree::Document<'_>, String> {
    let doc = roxmltree::Document::parse(text).map_err(|_| READ)?;
    if !doc.root_element().has_tag_name("PatchConfig") {
        return Err(READ.into());
    }
    Ok(doc)
}

fn change(text: &str, key: &str, enable: bool) -> Result<String, String> {
    let doc = config(text)?;
    let root = doc.root_element();
    let mut matches = root
        .children()
        .filter(|n| n.has_tag_name("Enabled") && n.attribute("Key") == Some(key));
    let entry = matches.next();
    if matches.next().is_some() {
        return Err(WRITE.into());
    }
    let mut next = text.to_owned();
    if enable && entry.is_none() {
        let escaped = quick_xml::escape::escape(key);
        let tag = format!("<Enabled Key=\"{escaped}\" />");
        let range = root.range();
        if text[range.clone()].ends_with("/>") {
            next.replace_range(range.end - 2..range.end, &format!(">{tag}</PatchConfig>"));
        } else {
            let at = text[range.clone()].rfind("</PatchConfig").ok_or(WRITE)?;
            next.insert_str(range.start + at, &tag);
        }
    } else if let Some(node) = entry.filter(|_| !enable) {
        next.replace_range(node.range(), "");
    }
    config(&next)?;
    Ok(next)
}

impl Game {
    fn title(&self) -> Option<Title> {
        let launch = vita3k_launch::launch(&self.binary, &self.rom, self.stored.as_deref()).ok()?;
        if let Some(title) = vita3k_launch::stored_title(&launch) {
            let root = crate::vita3k_trophies::app_directory(&self.binary)?;
            return vita3k_launch::installed(&root.join(title));
        }
        vita3k_launch::title(&self.rom)
    }

    fn list(&self) -> PathBuf {
        self.directory.join("patchlist.xml")
    }
    fn config_path(&self) -> PathBuf {
        self.directory.join("patch_config.xml")
    }

    fn records(&self, local: Option<&str>) -> Result<Vec<Choice>, String> {
        let Some(xml) = local.or_else(|| OFFICIAL.get().map(String::as_str)) else {
            return Ok(Vec::new());
        };
        let Some(title) = self.title() else {
            return Ok(Vec::new());
        };
        choices(xml, &title)
    }

    pub(super) async fn rows(self, app: &AppHandle) -> Result<Vec<Improvement>, String> {
        if !self.list().exists() && !self.config_path().exists() {
            let _ = OFFICIAL.load(app).await;
        }
        tauri::async_runtime::spawn_blocking(move || {
            let list = read_optional(&self.list())?;
            let saved = read_optional(&self.config_path())?;
            if list.is_none() && saved.is_some() {
                return Ok(Vec::new());
            }
            let doc = config(saved.as_deref().unwrap_or("<PatchConfig/>"))?;
            let keys = doc
                .root_element()
                .children()
                .filter(|node| node.has_tag_name("Enabled"))
                .filter_map(|node| node.attribute("Key"))
                .collect::<std::collections::BTreeSet<_>>();
            Ok(self
                .records(list.as_deref())?
                .into_iter()
                .map(|choice| Improvement {
                    id: choice.id,
                    name: choice.name,
                    enabled: keys.contains(choice.key.as_str()),
                    retro_achievements: Compatibility::Unknown,
                })
                .collect())
        })
        .await
        .map_err(|_| READ.to_owned())?
    }

    pub(super) fn toggle(&self, id: &str, enable: bool) -> Result<(), String> {
        let list = read_optional(&self.list())?;
        let saved = read_optional(&self.config_path())?;
        let selected = self
            .records(list.as_deref())?
            .into_iter()
            .find(|choice| choice.id == id)
            .ok_or(UNAVAILABLE)?;
        let next = change(
            saved.as_deref().unwrap_or("<PatchConfig/>"),
            &selected.key,
            enable,
        )?;
        if list.is_none() {
            if saved.is_some() || !enable {
                return Err(UNAVAILABLE.into());
            }
            write_game_config(&self.list(), None, OFFICIAL.get().ok_or(UNAVAILABLE)?)?;
        }
        write_game_config(&self.config_path(), saved.as_deref(), &next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_title_and_version_are_required_and_nid_must_be_present() {
        let xml = r#"<Patch><TitleID><ID>PCSA00001</ID><ID>PCSB00002</ID></TitleID>
             <Metadata AppVer="1.00" Name="60FPS" NID="0x12345678" AppElf="eboot.bin"><PatchList><Line Type="bytes"/></PatchList></Metadata>
             <Metadata AppVer="1.01" Name="Other" NID="0x12345678" AppElf="eboot.bin"><PatchList><Line Type="bytes"/></PatchList></Metadata>
             <Metadata AppVer="1.00" Name="Unknown" NID="" AppElf="eboot.bin"><PatchList><Line Type="bytes"/></PatchList></Metadata></Patch>"#;
        let mut title = Title {
            id: "PCSB00002".into(),
            name: "Test".into(),
            version: Some("01.00".into()),
        };
        let list = choices(xml, &title).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].key, "PCSA00001|1.00|eboot.bin|0x12345678|60FPS");
        title.id = "PCSB00003".into();
        assert!(choices(xml, &title).unwrap().is_empty());
    }

    #[test]
    fn config_edit_preserves_unrelated_patches_and_escapes_keys() {
        let original = r#"<PatchConfig><Enabled Key="Other" /></PatchConfig>"#;
        let on = change(original, "A & B", true).unwrap();
        assert!(on.contains("A &amp; B"));
        assert_eq!(on, change(&on, "A & B", true).unwrap());
        assert_eq!(change(&on, "A & B", false).unwrap(), original);
        assert!(change("<PatchConfig />", "One", true)
            .unwrap()
            .contains("One"));
    }
}
