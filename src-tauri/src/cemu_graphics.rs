//! Cemu's own graphics packs. The local index contains names and exact title IDs
//! from release Github991. Only the user's chosen pack is extracted, on opt-in.
use super::{
    ppsspp, read_optional, write_game_config, Compatibility, Improvement, READ, UNAVAILABLE, WRITE,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const URL: &str = "https://github.com/cemu-project/cemu_graphic_packs/releases/download/Github991/graphicPacks991.zip";
const DIGEST: &str = "c672f055263b4488112ca47618d1cf4d2105fd7f5f77035c5de6440286f53aca";
const SIZE: usize = 3_017_030;
static ZIP: tokio::sync::OnceCell<Vec<u8>> = tokio::sync::OnceCell::const_new();
static PACKS: LazyLock<Vec<Pack>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("cemu_graphics_991.json")).unwrap_or_default()
});

#[derive(Deserialize)]
struct Pack {
    ids: Vec<String>,
    path: String,
    name: String,
    default: bool,
}

impl Pack {
    fn relative(&self) -> String {
        format!("graphicPacks/downloadedGraphicPacks/{}", self.path)
    }
    fn key(&self, id: &str) -> String {
        format!("cemu:{id}:{}", self.path)
    }
}

pub(crate) struct Game {
    pub binary: PathBuf,
    pub root: PathBuf,
    pub rom: PathBuf,
}

// A WUA contains a base game, updates and add-ons. Only the root directories
// describe title identity. Read those small records directly without decompressing
// any of the game's contents or trusting the name of the archive.
fn wua_title(mut file: impl std::io::Read + std::io::Seek) -> Option<String> {
    use std::io::SeekFrom;
    let length = file.seek(SeekFrom::End(0)).ok()?;
    let end = length.checked_sub(144)?;
    file.seek(SeekFrom::Start(end)).ok()?;
    let mut footer = [0; 144];
    file.read_exact(&mut footer).ok()?;
    let value = |offset: usize| u64::from_be_bytes(footer[offset..offset + 8].try_into().unwrap());
    if value(136) != 0x61bf3a01169f52d6 || value(128) != length {
        return None;
    }
    let names = value(32);
    let name_bytes = value(40);
    let tree = value(48);
    let tree_bytes = value(56);
    if names.checked_add(name_bytes)? > tree
        || tree.checked_add(tree_bytes)? > end
        || tree_bytes < 32
        || tree_bytes % 16 != 0
    {
        return None;
    }
    let mut node = [0; 16];
    file.seek(SeekFrom::Start(tree)).ok()?;
    file.read_exact(&mut node).ok()?;
    let word = |n: &[u8; 16], offset: usize| {
        u64::from(u32::from_be_bytes(
            n[offset..offset + 4].try_into().unwrap(),
        ))
    };
    if node[0] & 0x80 != 0 {
        return None;
    }
    let first = word(&node, 4);
    let count = word(&node, 8);
    if first == 0 || count > 128 || first + count > tree_bytes / 16 {
        return None;
    }
    let mut base = None;
    for index in first..first + count {
        file.seek(SeekFrom::Start(tree + index * 16)).ok()?;
        file.read_exact(&mut node).ok()?;
        if node[0] & 0x80 != 0 {
            continue;
        }
        let offset = word(&node, 0);
        if offset >= name_bytes {
            return None;
        }
        file.seek(SeekFrom::Start(names + offset)).ok()?;
        let mut size = [0; 1];
        file.read_exact(&mut size).ok()?;
        let len = usize::from(size[0]);
        if !(19..=23).contains(&len) {
            continue;
        }
        if offset + 1 + len as u64 > name_bytes {
            return None;
        }
        let mut bytes = [0; 23];
        file.read_exact(&mut bytes[..len]).ok()?;
        let label = std::str::from_utf8(&bytes[..len]).ok()?;
        let Some((id, version)) = label.split_once("_v") else {
            continue;
        };
        if !id.starts_with("00050000") {
            continue;
        }
        if base.is_some()
            || id.len() != 16
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || version.parse::<u16>().is_err()
            || word(&node, 8) == 0
            || word(&node, 4) + word(&node, 8) > tree_bytes / 16
        {
            return None;
        }
        base = Some(id.to_ascii_uppercase());
    }
    base
}

pub(crate) fn title(rom: &Path) -> Option<String> {
    if rom.extension()?.eq_ignore_ascii_case("wua") {
        return wua_title(fs::File::open(rom).ok()?);
    }
    if !rom.extension()?.eq_ignore_ascii_case("rpx")
        || !rom.parent()?.file_name()?.eq_ignore_ascii_case("code")
        || crate::rom_signatures::detect_platform(rom, "rpx") != Some("wiiu")
    {
        return None;
    }
    let file = rom.parent()?.parent()?.join("meta/meta.xml");
    let source = read_optional(&file).ok()??;
    let doc = roxmltree::Document::parse(&source).ok()?;
    let mut ids = doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("title_id"));
    let id = ids.next()?.text()?.trim();
    (ids.next().is_none()
        && id.len() == 16
        && id.starts_with("00050000")
        && id.bytes().all(|c| c.is_ascii_hexdigit()))
    .then(|| id.to_ascii_uppercase())
}

fn config<'a>(doc: &'a roxmltree::Document<'a>) -> Option<roxmltree::Node<'a, 'a>> {
    let root = doc.root_element();
    let mut folders = root.children().filter(|n| n.has_tag_name("GraphicPack"));
    let section = folders.next().unwrap_or(root);
    (root.has_tag_name("content") && folders.next().is_none()).then_some(section)
}

fn entry<'a>(
    section: roxmltree::Node<'a, 'a>,
    root: &Path,
    pack: &Pack,
) -> Option<Option<roxmltree::Node<'a, 'a>>> {
    if !section.has_tag_name("GraphicPack") {
        return Some(None);
    }
    let rel = pack.relative();
    let full = root.join(&rel);
    let mut rows = section
        .children()
        .filter(|n| n.has_tag_name("Entry"))
        .filter(|n| {
            let path = n.attribute("filename").or_else(|| {
                n.children()
                    .find(|f| f.has_tag_name("filename"))
                    .and_then(|f| f.text())
            });
            path.is_some_and(|p| Path::new(p) == Path::new(&rel) || Path::new(p) == full)
        });
    let row = rows.next();
    if rows.next().is_some() || row.is_some_and(|r| r.attribute("filename").is_none()) {
        return None;
    }
    Some(row)
}

fn edit(text: &str, root: &Path, pack: &Pack, enabled: bool) -> Option<String> {
    let doc = roxmltree::Document::parse(text).ok()?;
    let section = config(&doc)?;
    let mut next = text.to_owned();
    if let Some(row) = entry(section, root, pack)? {
        // Preserve every category and preset the player has selected in Cemu.
        if let Some(attr) = row.attribute_node("disabled") {
            next.replace_range(attr.range_value(), if enabled { "false" } else { "true" });
        } else if !enabled {
            next.insert_str(row.range().start + "<Entry".len(), " disabled=\"true\"");
        }
    } else {
        let name = pack
            .relative()
            .replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;");
        let disabled = if enabled { "" } else { " disabled=\"true\"" };
        let row = format!("<Entry filename=\"{name}\"{disabled}/>");
        let range = section.range();
        let body = &text[range.clone()];
        if body.ends_with("/>") {
            if !section.has_tag_name("GraphicPack") {
                return None;
            }
            next.replace_range(range.end - 2..range.end, &format!(">{row}</GraphicPack>"));
        } else {
            let at = range.start + body.rfind("</")?;
            if section.has_tag_name("GraphicPack") {
                next.insert_str(at, &row);
            } else {
                next.insert_str(at, &format!("<GraphicPack>{row}</GraphicPack>"));
            }
        }
    }
    roxmltree::Document::parse(&next).ok()?;
    Some(next)
}

async fn archive() -> Result<&'static [u8], String> {
    let data = ZIP
        .get_or_try_init(|| async {
            let mut response = crate::art::client()
                .get(URL)
                .send()
                .await
                .map_err(|_| READ)?;
            if !response.status().is_success() {
                return Err(READ);
            }
            let mut bytes = Vec::with_capacity(SIZE);
            while let Some(chunk) = response.chunk().await.map_err(|_| READ)? {
                if bytes.len() + chunk.len() > SIZE {
                    return Err(READ);
                }
                bytes.extend_from_slice(&chunk);
            }
            if bytes.len() != SIZE || format!("{:x}", Sha256::digest(&bytes)) != DIGEST {
                return Err(READ);
            }
            Ok(bytes)
        })
        .await?;
    Ok(data)
}

fn install(bytes: &[u8], pack: &Pack, folder: &Path) -> Result<(), String> {
    let prefix = pack.path.strip_suffix("rules.txt").ok_or(WRITE)?;
    let parent = folder.parent().ok_or(WRITE)?;
    if !ppsspp::safe_path(parent) || folder.exists() {
        return Err(WRITE.into());
    }
    fs::create_dir_all(parent).map_err(|_| WRITE)?;
    let stage = parent.join(format!(".aster-pack-{}", std::process::id()));
    fs::create_dir(&stage).map_err(|_| WRITE)?;
    let result = (|| {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| READ)?;
        for index in 0..zip.len() {
            let mut item = zip.by_index(index).map_err(|_| READ)?;
            let name = item.name().map_err(|_| READ)?;
            if item.is_dir() || !name.starts_with(prefix) {
                continue;
            }
            if item.is_symlink() || item.enclosed_name().is_none() {
                return Err(READ.to_owned());
            }
            let relative = Path::new(&name[prefix.len()..]);
            if !matches!(
                relative.extension().and_then(|ext| ext.to_str()),
                Some("txt" | "asm" | "glsl" | "md")
            ) {
                continue;
            }
            let out = stage.join(relative);
            fs::create_dir_all(out.parent().ok_or(WRITE)?).map_err(|_| WRITE)?;
            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(out)
                .map_err(|_| WRITE)?;
            std::io::copy(&mut item, &mut file).map_err(|_| WRITE)?;
        }
        if !stage.join("rules.txt").is_file() {
            return Err(READ.into());
        }
        fs::rename(&stage, folder).map_err(|_| WRITE.to_owned())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

impl Game {
    pub(super) fn rows(&self) -> Result<Vec<Improvement>, String> {
        let Some(id) = title(&self.rom) else {
            return Ok(vec![]);
        };
        let text = read_optional(&self.root.join("settings.xml"))?;
        let source = text
            .as_deref()
            .unwrap_or(super::super::super::emulator_audio::CEMU_DEFAULT);
        let doc = roxmltree::Document::parse(source).map_err(|_| READ)?;
        let section = config(&doc).ok_or(READ)?;
        let mut rows = Vec::new();
        for pack in PACKS.iter().filter(|p| p.ids.contains(&id)) {
            let path = self.root.join(pack.relative());
            if !ppsspp::safe_path(&path) {
                continue;
            }
            let Some(row) = entry(section, &self.root, pack) else {
                continue;
            };
            let active = row.map_or(pack.default, |node| {
                !matches!(node.attribute("disabled"), Some("true" | "1"))
            });
            rows.push(Improvement {
                id: pack.key(&id),
                name: pack.name.clone(),
                enabled: active && path.is_file(),
                retro_achievements: Compatibility::Unknown,
            });
        }
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(rows)
    }

    pub(super) async fn toggle(self, key: String, enabled: bool) -> Result<(), String> {
        let id = title(&self.rom).ok_or(UNAVAILABLE)?;
        let pack = PACKS
            .iter()
            .find(|p| p.ids.contains(&id) && p.key(&id) == key)
            .ok_or(UNAVAILABLE)?;
        let path = self.root.join(pack.relative());
        let data = if enabled && !path.exists() {
            Some(archive().await?)
        } else {
            None
        };
        tauri::async_runtime::spawn_blocking(move || {
            let _guard = super::EDIT.lock().map_err(|_| WRITE)?;
            if super::managed_binary_running(&self.binary).map_err(|_| UNAVAILABLE)? {
                return Err(super::RUNNING.into());
            }
            if title(&self.rom) != Some(id) || !ppsspp::safe_path(&path) {
                return Err(UNAVAILABLE.into());
            }
            let settings = self.root.join("settings.xml");
            let original = read_optional(&settings)?;
            let source = original
                .as_deref()
                .unwrap_or(super::super::super::emulator_audio::CEMU_DEFAULT);
            let next = edit(source, &self.root, pack, enabled).ok_or(WRITE)?;
            let folder = path.parent().ok_or(WRITE)?;
            let installing = !path.is_file();
            if installing {
                install(data.ok_or(UNAVAILABLE)?, pack, folder)?;
            }
            let result = write_game_config(&settings, original.as_deref(), &next);
            if installing && result.is_err() {
                let _ = fs::remove_dir_all(folder);
            }
            result
        })
        .await
        .map_err(|_| WRITE.to_owned())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wua_reads_only_one_base_title_and_checks_bounds() {
        let mut bytes = vec![0; 128 + 144];
        let footer = &mut bytes[128..];
        for (offset, number) in [
            (32, 0u64),
            (40, 64),
            (48, 64),
            (56, 64),
            (128, 272),
            (136, 0x61bf3a01169f52d6),
        ] {
            footer[offset..offset + 8].copy_from_slice(&number.to_be_bytes());
        }
        bytes[0..20].copy_from_slice(b"\x1300050000101c9500_v0");
        bytes[20..40].copy_from_slice(b"\x130005000e101c9500_v1");
        bytes[71] = 1;
        bytes[75] = 2;
        bytes[87] = 3;
        bytes[91] = 1;
        bytes[99] = 20;
        bytes[103] = 3;
        bytes[107] = 1;
        assert_eq!(
            wua_title(Cursor::new(&bytes)).as_deref(),
            Some("00050000101C9500")
        );
        bytes[28] = b'0';
        assert_eq!(wua_title(Cursor::new(&bytes)), None);
        bytes[75] = 5;
        assert_eq!(wua_title(Cursor::new(&bytes)), None);
    }

    #[test]
    fn exact_title_and_presets_survive_toggle() {
        let pack = PACKS
            .iter()
            .find(|p| p.ids.iter().any(|id| id == "00050000101C9500") && p.name == "FPS++")
            .unwrap();
        let root = Path::new("portable");
        let text = edit("<content><GraphicPack/></content>", root, pack, true).unwrap();
        let category = "<Preset><category>FPS</category><preset>90</preset></Preset>";
        let text = text.replace(
            "/></GraphicPack>",
            &format!(">{category}</Entry></GraphicPack>"),
        );
        let off = edit(&text, root, pack, false).unwrap();
        assert!(off.contains(category) && off.contains("disabled=\"true\""));
        let on = edit(&off, root, pack, true).unwrap();
        assert!(on.contains(category) && on.contains("disabled=\"false\""));
        assert!(edit(
            "<content><GraphicPack/><GraphicPack/></content>",
            root,
            pack,
            true
        )
        .is_none());
    }
}
