//! Launch details and names from a Ubisoft product configuration (the YAML document the
//! ownership service sends with each game).
//!
//! Ported from Efxlve Launcher (GPL-3.0, https://github.com/efxlve/efxlve_launcher),
//! src-tauri/src/companion/ubisoft.rs.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LaunchSpec {
    /// Executable path relative to the install root (`\` separated).
    pub exe: String,
    /// Working directory relative to the install root (`\` separated); empty when root.
    pub working_dir: String,
    /// Command-line arguments from the configuration, excluding Steam-only flags.
    pub arguments: String,
    /// Registry value path from `working_directory: register:`.
    pub install_reg: String,
}

#[derive(Default)]
struct ExecCandidate {
    exe: String,
    working_dir: String,
    arguments: String,
    label: String,
}

/// Parse the primary executable, working directory, launch arguments, and
/// install registry key from a Ubisoft product YAML configuration.
pub(crate) fn launch_spec(yaml: &str) -> LaunchSpec {
    let install_reg = parse_install_register(yaml);
    let mut candidates: Vec<ExecCandidate> = Vec::new();
    let mut start_indent: Option<usize> = None;
    let mut mode_indent: Option<usize> = None;
    let mut skip_mode = false;
    let mut execs_indent: Option<usize> = None;
    let mut item_indent: Option<usize> = None;
    let mut sub_block: Option<(&str, usize)> = None;

    for line in yaml.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = indent_of(line);
        if let Some(root_indent) = start_indent {
            if indent <= root_indent {
                start_indent = None;
                mode_indent = None;
                execs_indent = None;
                item_indent = None;
                sub_block = None;
            }
        }
        if start_indent.is_none() {
            if trimmed == "start_game:" {
                start_indent = Some(indent);
            }
            continue;
        }

        if let Some(m_indent) = mode_indent {
            if indent <= m_indent {
                mode_indent = None;
                execs_indent = None;
                item_indent = None;
                sub_block = None;
            }
        }
        if mode_indent.is_none() {
            if let Some(mode) = trimmed.strip_suffix(':') {
                let low = mode.trim().to_ascii_lowercase();
                mode_indent = Some(indent);
                skip_mode = low == "steam" || low == "epic";
            }
            continue;
        }
        if skip_mode {
            continue;
        }

        if let Some(e_indent) = execs_indent {
            if indent <= e_indent {
                execs_indent = None;
                item_indent = None;
                sub_block = None;
            }
        }
        if execs_indent.is_none() {
            if trimmed == "executables:" {
                execs_indent = Some(indent);
            }
            continue;
        }

        let mut active_indent = indent;
        let mut active_line = trimmed;
        if trimmed == "-" || trimmed.starts_with("- ") {
            if item_indent.map(|prev| indent <= prev).unwrap_or(true) {
                item_indent = Some(indent);
                sub_block = None;
                candidates.push(ExecCandidate::default());
                active_line = trimmed.trim_start_matches('-').trim();
                active_indent = indent + 2;
                if active_line.is_empty() {
                    continue;
                }
            }
        } else if let Some(i_indent) = item_indent {
            if indent <= i_indent {
                item_indent = None;
                sub_block = None;
                continue;
            }
        } else {
            continue;
        }

        let Some(current) = candidates.last_mut() else {
            continue;
        };

        if let Some((_, b_indent)) = sub_block {
            if active_indent <= b_indent {
                sub_block = None;
            }
        }

        if let Some((block_name, _)) = sub_block {
            if block_name == "path" {
                if let Some(rel) = active_line.strip_prefix("relative:") {
                    let norm = normalize_rel_path(rel);
                    if !norm.is_empty() {
                        current.exe = norm;
                    }
                }
            } else if block_name == "working_directory" {
                if let Some(rel) = active_line
                    .strip_prefix("relative:")
                    .or_else(|| active_line.strip_prefix("append:"))
                {
                    let norm = normalize_rel_path(rel);
                    if !norm.is_empty() && current.working_dir.is_empty() {
                        current.working_dir = norm;
                    }
                }
            }
            continue;
        }

        if active_line == "path:" {
            sub_block = Some(("path", active_indent));
        } else if let Some(inline_path) = active_line.strip_prefix("path:") {
            let norm = normalize_rel_path(inline_path);
            if !norm.is_empty() {
                current.exe = norm;
            }
        } else if active_line == "working_directory:" {
            sub_block = Some(("working_directory", active_indent));
        } else if let Some(args) = active_line.strip_prefix("arguments:") {
            let cleaned = clean_launch_arguments(args);
            if !cleaned.is_empty() {
                current.arguments = cleaned;
            }
        } else if let Some(desc) = active_line
            .strip_prefix("description:")
            .or_else(|| active_line.strip_prefix("shortcut_name:"))
            .or_else(|| active_line.strip_prefix("internal_description:"))
        {
            let cleaned = clean_value(desc);
            if !cleaned.is_empty() {
                if !current.label.is_empty() {
                    current.label.push(' ');
                }
                current.label.push_str(&cleaned);
            }
        }
    }

    let valid: Vec<&ExecCandidate> = candidates
        .iter()
        .filter(|c| !c.exe.is_empty() && c.exe.to_ascii_lowercase().ends_with(".exe"))
        .collect();
    let chosen = valid
        .iter()
        .copied()
        .find(|c| !is_secondary_exec(c))
        .or_else(|| valid.first().copied());

    match chosen {
        Some(c) => LaunchSpec {
            exe: c.exe.clone(),
            working_dir: c.working_dir.clone(),
            arguments: c.arguments.clone(),
            install_reg,
        },
        None => LaunchSpec {
            install_reg,
            ..Default::default()
        },
    }
}

fn is_secondary_exec(candidate: &ExecCandidate) -> bool {
    let exe_low = candidate.exe.to_ascii_lowercase();
    let label_low = candidate.label.to_ascii_lowercase();
    const SECONDARY: &[&str] = &[
        "benchmark",
        "editor",
        "config",
        "setting",
        "server",
        "dedicated",
        "crash",
        "unins",
        "setup",
        "dxsetup",
        "vcredist",
    ];
    SECONDARY
        .iter()
        .any(|needle| exe_low.contains(needle) || label_low.contains(needle))
}

fn normalize_rel_path(raw: &str) -> String {
    let cleaned = clean_value(raw).replace('/', "\\");
    let trimmed = cleaned
        .trim_start_matches(".\\")
        .trim_matches('\\')
        .trim();
    if trimmed.is_empty() || trimmed.contains(':') {
        return String::new();
    }
    let mut parts = Vec::new();
    for part in trimmed.split('\\').filter(|part| !part.is_empty() && *part != ".") {
        if part == ".." {
            return String::new();
        }
        parts.push(part);
    }
    parts.join("\\")
}

/// Split a command-line string into tokens while preserving quoted arguments
/// and stripping Steam-only flags (`-uplay_steam_mode`).
pub(crate) fn split_launch_arguments(raw: &str) -> Vec<String> {
    let cleaned = clean_value(raw);
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in cleaned.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if ch.is_whitespace() && !in_quotes {
            if !current.is_empty() {
                push_filtered_arg(&mut out, std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        push_filtered_arg(&mut out, current);
    }
    out
}

fn push_filtered_arg(out: &mut Vec<String>, token: String) {
    let low = token.trim().to_ascii_lowercase();
    if low == "-uplay_steam_mode" || low == "/uplay_steam_mode" {
        return;
    }
    out.push(token);
}

fn clean_launch_arguments(raw: &str) -> String {
    split_launch_arguments(raw)
        .into_iter()
        .map(|arg| {
            if arg.contains(char::is_whitespace) {
                format!("\"{arg}\"")
            } else {
                arg
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_install_register(config: &str) -> String {
    let mut in_working_directory = false;
    let mut base_indent = 0usize;
    let mut fallback = String::new();
    for line in config.lines() {
        let trimmed = line.trim();
        let indent = indent_of(line);
        if trimmed == "working_directory:" {
            in_working_directory = true;
            base_indent = indent;
            continue;
        }
        if !in_working_directory {
            continue;
        }
        if !trimmed.is_empty() && indent <= base_indent {
            in_working_directory = false;
            continue;
        }
        if let Some(value) = trimmed.strip_prefix("register:") {
            let cleaned = clean_value(value);
            if cleaned.is_empty() {
                continue;
            }
            if !cleaned.to_ascii_lowercase().contains("\\launcher\\installs\\") {
                return cleaned;
            }
            if fallback.is_empty() {
                fallback = cleaned;
            }
        }
    }
    fallback
}

/// First `key: value` line anywhere in the YAML document.
pub(crate) fn yaml_value(yaml: &str, key: &str) -> String {
    let prefix = format!("{key}:");
    for line in yaml.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix(&prefix) {
            let value = clean_value(value);
            if !value.is_empty() {
                return value;
            }
        }
    }
    String::new()
}

fn is_other_store(yaml: &str) -> bool {
    let Some(name) = child_value(yaml, "third_party_platform", "name") else {
        return false;
    };
    let name = name.to_lowercase();
    name == "steam" || name == "epic"
}

/// Whether the product can be started at all: add-on and content rows have no `start_game`.
pub(crate) fn has_start_game(yaml: &str) -> bool {
    yaml.lines().any(|line| line.trim() == "start_game:")
}

/// A product that belongs to another store's copy of the game (Steam, Epic).
pub(crate) fn third_party(yaml: &str) -> bool {
    child_value(yaml, "root", "third_party_platform").is_some()
}

/// A row Ubisoft marks as downloadable content of another game.
pub(crate) fn is_addon(yaml: &str) -> bool {
    child_value(yaml, "root", "is_ulc")
        .is_some_and(|value| matches!(value.to_ascii_lowercase().as_str(), "true" | "yes"))
}

/// The product ids a game lists as its add-ons (`root: addons: - id: …`).
pub(crate) fn addon_ids(yaml: &str) -> Vec<u32> {
    let lines: Vec<&str> = yaml.lines().collect();
    let Some(root) = lines.iter().position(|line| line.trim() == "root:") else {
        return Vec::new();
    };
    let root_indent = indent_of(lines[root]);
    let mut child_indent = None;
    let mut addons: Option<usize> = None;
    let mut item_indent: Option<usize> = None;
    let mut key_indent: Option<usize> = None;
    let mut ids = Vec::new();
    for line in lines.iter().skip(root + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = indent_of(line);
        if indent <= root_indent {
            break;
        }
        let child = *child_indent.get_or_insert(indent);
        let Some(base) = addons else {
            if indent == child && trimmed == "addons:" {
                addons = Some(indent);
            }
            continue;
        };
        let dash = trimmed.starts_with('-');
        if indent < base || (indent == base && !dash) {
            break;
        }
        // Only the list's own items count: an item may hold lists of its own.
        let mut text = trimmed;
        let mut at = indent;
        if dash && item_indent.map_or(true, |known| known == indent) {
            item_indent = Some(indent);
            text = trimmed[1..].trim_start();
            at = indent + (trimmed.len() - text.len());
            key_indent = Some(at);
        }
        if Some(at) != key_indent {
            continue;
        }
        if let Some(id) = text.strip_prefix("id:").and_then(|value| clean_value(value).parse().ok()) {
            ids.push(id);
        }
    }
    ids
}

/// The title behind a name key (`name: l1`), from the default localization.
fn localized(yaml: &str, key: &str) -> Option<String> {
    let lines: Vec<&str> = yaml.lines().collect();
    let top = lines.iter().position(|line| line.trim() == "localizations:")?;
    let top_indent = indent_of(lines[top]);
    let mut default_indent = None;
    let prefix = format!("{key}:");
    for line in lines.iter().skip(top + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = indent_of(line);
        if indent <= top_indent {
            break;
        }
        match default_indent {
            None => {
                if trimmed == "default:" {
                    default_indent = Some(indent);
                }
            }
            Some(base) if indent <= base => break,
            Some(_) => {
                if let Some(value) = trimmed.strip_prefix(&prefix) {
                    let value = clean_value(value);
                    if !value.is_empty() {
                        return Some(value);
                    }
                }
            }
        }
    }
    None
}

pub(crate) fn game_name(yaml: &str) -> Option<String> {
    let direct = child_value(yaml, "root", "name").unwrap_or_default();
    // Most products name a key of the default localization, not the title itself.
    if !direct.is_empty() {
        if let Some(title) = localized(yaml, &direct).filter(|title| usable(title)) {
            return Some(title);
        }
    }
    if usable(&direct) {
        return Some(direct);
    }
    for line in yaml.lines() {
        let trimmed = line.trim();
        let Some(value) = trimmed.strip_prefix("GAMENAME:") else {
            continue;
        };
        let name = clean_value(value);
        if usable(&name) {
            return Some(name);
        }
    }
    None
}

fn usable(name: &str) -> bool {
    let low = name.to_lowercase();
    !name.is_empty()
        && low != "gamename"
        && low != "l1"
        && low != "name"
        && low != "game_identifier"
        && !is_component_row(&low)
}

/// Rows that name a launcher or a runtime instead of a game.
fn is_component_row(name: &str) -> bool {
    name.contains("ubisoft connect")
        || name.contains("ubisoft game launcher")
        || name == "uplay"
        || name.contains("anticheat")
        || name.contains("anti-cheat")
        || name.contains("overlay")
        || name.contains("redistributable")
        || name.contains("vcredist")
        || name.ends_with("launcher")
}

/// Direct child `key:` under the first `block:` line.
fn child_value(yaml: &str, block: &str, key: &str) -> Option<String> {
    let lines: Vec<&str> = yaml.lines().collect();
    let header = format!("{block}:");
    let mut start = None;
    for (i, line) in lines.iter().enumerate() {
        if line.trim() == header {
            start = Some(i);
            break;
        }
    }
    let start = start?;
    let root_indent = indent_of(lines[start]);
    let mut child_indent = None;
    let prefix = format!("{key}:");
    for line in lines.iter().skip(start + 1) {
        if line.trim().is_empty() {
            continue;
        }
        let indent = indent_of(line);
        if indent <= root_indent {
            break;
        }
        if child_indent.is_none() {
            child_indent = Some(indent);
        }
        if Some(indent) == child_indent && line.trim().starts_with(&prefix) {
            return Some(clean_value(line.trim().trim_start_matches(&prefix)));
        }
    }
    None
}

fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

fn clean_value(value: &str) -> String {
    let value = value.trim();
    let value = value.split(" #").next().unwrap_or(value).trim();
    value.trim_matches(|c| c == '"' || c == '\'').trim().to_string()
}
