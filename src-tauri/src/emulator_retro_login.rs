//! Andrea, 11 Dec (E59): «se faccio un collegamento a RetroAchievements in Aster, io mi aspetto che questo collegamento
//! venga applicato automaticamente a tutti gli emulatori… esattamente come fa EmuDeck». The RetroAchievements sign-in is
//! written into each emulator's own configuration, as the emulator itself would after signing in: user name and
//! login token, never the password. Signing out of Aster takes it out of every emulator again.
use std::{fs, path::Path};

use super::{emulator_ini, native_settings, Profile};
use crate::emulator_bios::write_emulator_config;

const WRITE_ERROR: &str = "Could not save the emulator settings";

/// What one emulator needs, in its own file and format.
enum Target {
    /// `key = "value"` lines (RetroArch).
    Flat(&'static str, &'static [(&'static str, Value)]),
    /// `[section]` + `Key = value` (DuckStation, PCSX2, Dolphin, PPSSPP).
    Ini(&'static str, &'static str, &'static [(&'static str, Value)]),
}

#[derive(Clone, Copy)]
enum Value { Enabled(&'static str, &'static str), User, Token, Timestamp }

fn targets(preset: &str) -> &'static [Target] {
    use Value::*;
    match preset {
        "retroarch" => &[Target::Flat("retroarch.cfg", &[
            ("cheevos_enable", Enabled("true", "false")), ("cheevos_username", User), ("cheevos_token", Token)])],
        "duckstation" => &[Target::Ini("settings.ini", "Cheevos", &[
            ("Enabled", Enabled("true", "false")), ("ChallengeMode", Enabled("true", "true")), ("Username", User),
            ("Token", Token), ("LoginTimestamp", Timestamp)])],
        // Andrea, 14 Dec: hardcore («modalità estrema») is always on, with no switch in Aster: it is what
        // RetroAchievements counts. PCSX2 moves the token to its `secrets.ini` by itself at its next start.
        "pcsx2" => &[Target::Ini("inis/PCSX2.ini", "Achievements", &[
            ("Enabled", Enabled("true", "false")), ("ChallengeMode", Enabled("true", "true")), ("Username", User),
            ("Token", Token), ("LoginTimestamp", Timestamp)])],
        // Andrea, 14 Dec: Flycast had «Enable RetroAchievements» off, so no hardcore and no sign-in.
        "flycast" => &[Target::Ini("emu.cfg", "achievements", &[
            ("Enabled", Enabled("yes", "no")), ("HardcoreMode", Enabled("yes", "yes")), ("UserName", User), ("Token", Token)])],
        "dolphin" => &[Target::Ini("User/Config/RetroAchievements.ini", "Achievements", &[
            ("Enabled", Enabled("True", "False")), ("Username", User), ("ApiToken", Token)])],
        "ppsspp" => &[Target::Ini("memstick/PSP/SYSTEM/ppsspp.ini", "Achievements", &[
            ("AchievementsEnable", Enabled("True", "False")), ("AchievementsUserName", User)])],
        _ => &[],
    }
}

/// PPSSPP keeps the token beside its settings, in its own file.
const PPSSPP_TOKEN: &str = "memstick/PSP/SYSTEM/ppsspp_retroachievements.dat";

pub(crate) struct Login<'a> { pub user: &'a str, pub token: &'a str }

fn value(value: Value, login: Option<&Login>, now: u64) -> String {
    match (value, login) {
        (Value::Enabled(on, _), Some(_)) => on.to_owned(),
        (Value::Enabled(_, off), None) => off.to_owned(),
        (Value::User, Some(login)) => login.user.to_owned(),
        (Value::Token, Some(login)) => login.token.to_owned(),
        (Value::Timestamp, Some(_)) => now.to_string(),
        (_, None) => String::new(),
    }
}

/// Andrea, 14 Dec: «su DuckStation… non mi ha preso il login». DuckStation does not keep the token as it is:
/// it stores it encrypted (AES-128-CBC, zero padded, base64) with a key made from the user name, hashed with
/// SHA-256 and 100 more rounds; a plain token is refused as invalid. This is the portable form, the one Aster's
/// own DuckStation uses (`portable.txt`): outside portable mode the key also takes a machine identifier.
fn duckstation_token(user: &str, token: &str) -> String {
    use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let mut key: [u8; 32] = Sha256::digest(user.as_bytes()).into();
    for _ in 0..100 { key = Sha256::digest(key).into(); }
    let cipher = aes::Aes128::new(GenericArray::from_slice(&key[..16]));
    let mut data = token.as_bytes().to_vec();
    data.resize(data.len().div_ceil(16).max(1) * 16, 0);
    let mut previous = [0u8; 16];
    previous.copy_from_slice(&key[16..]);
    for block in data.chunks_exact_mut(16) {
        for (byte, mask) in block.iter_mut().zip(previous) { *byte ^= mask; }
        cipher.encrypt_block(GenericArray::from_mut_slice(block));
        previous.copy_from_slice(block);
    }
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// Plain values only: a name or token that could break the file is refused.
fn safe(text: &str) -> bool {
    text.len() <= 256 && !text.chars().any(|c| c.is_control() || c == '"' || c == '[' || c == ']')
}

fn set_flat(text: &mut String, key: &str, value: &str) {
    let line = format!("{key} = \"{value}\"");
    let mut found = false;
    let mut out: Vec<String> = text.lines().map(|current| {
        let name = current.split('=').next().unwrap_or_default().trim();
        if !found && name == key { found = true; line.clone() } else { current.to_owned() }
    }).collect();
    if !found { out.push(line); }
    *text = out.join("\n") + "\n";
}

/// Writes (or clears, with `None`) the sign-in for one emulator. Returns whether a file changed.
pub(crate) fn apply(profile: &Profile, login: Option<&Login>) -> Result<bool, &'static str> {
    apply_for_game(profile, login, true)
}

/// Andrea, 14 Dec: hardcore «in generale deve rimanere abilitato», but a game with a cheat or a patch on that
/// hardcore forbids starts without it («si va di gioco in gioco»). The emulator plays one game at a time, so the
/// value is written before each launch: `hardcore` is false for such a game and true for every other.
pub(crate) fn apply_for_game(profile: &Profile, login: Option<&Login>, hardcore: bool) -> Result<bool, &'static str> {
    let targets = targets(&profile.preset);
    if targets.is_empty() { return Ok(false); }
    if login.is_some_and(|login| !safe(login.user) || !safe(login.token)) { return Err(WRITE_ERROR); }
    let binary = crate::library::real_path(&profile.executable);
    let Some(root) = native_settings::configuration_root(profile, Path::new(&binary)) else { return Ok(false) };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs());
    let mut changed = false;
    let encrypted = login.filter(|_| profile.preset == "duckstation" && root.join("portable.txt").is_file())
        .map(|login| duckstation_token(login.user, login.token));
    let stored = login.map(|login| Login { user: login.user, token: encrypted.as_deref().unwrap_or(login.token) });
    let login = stored.as_ref();
    for target in targets {
        let (file, rows) = match target { Target::Flat(file, rows) | Target::Ini(file, _, rows) => (*file, *rows) };
        let path = root.join(file);
        let original = match fs::read_to_string(&path) {
            Ok(text) => Some(text),
            // No settings yet: the emulator makes its file on first start; signing out has nothing to take away.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => { if login.is_none() { continue; } None }
            Err(_) => return Err(WRITE_ERROR),
        };
        let mut next = original.clone().unwrap_or_default();
        for (key, kind) in rows {
            let mut text = value(*kind, login, now);
            if !hardcore && matches!(*key, "ChallengeMode" | "HardcoreMode") {
                text = if profile.preset == "flycast" { "no" } else { "false" }.to_owned();
            }
            match target {
                Target::Flat(..) => set_flat(&mut next, key, &text),
                Target::Ini(_, section, _) => {
                    emulator_ini::set_or_add_windows(&mut next, section, key, &text).ok_or(WRITE_ERROR)?;
                }
            }
        }
        if let Some(parent) = path.parent() { fs::create_dir_all(parent).map_err(|_| WRITE_ERROR)?; }
        changed |= write_emulator_config(&path, original.as_deref(), &next, WRITE_ERROR)?;
    }
    if profile.preset == "ppsspp" {
        let path = root.join(PPSSPP_TOKEN);
        let original = fs::read_to_string(&path).ok();
        let next = login.map(|login| login.token.to_owned()).unwrap_or_default();
        if original.is_some() || login.is_some() {
            if let Some(parent) = path.parent() { fs::create_dir_all(parent).map_err(|_| WRITE_ERROR)?; }
            changed |= write_emulator_config(&path, original.as_deref(), &next, WRITE_ERROR)?;
        }
    }
    Ok(changed)
}

/// Every emulator Aster set up, at sign-in or sign-out. A running emulator is left alone: it would write its
/// own settings back when it closes, and the next launch applies the sign-in anyway.
pub(crate) fn apply_all(settings: &crate::store::Settings, login: Option<&Login>) -> (usize, usize) {
    let _lock = native_settings::lock_launch();
    let (mut done, mut failed) = (0, 0);
    for profile in super::saved_profiles(settings) {
        if targets(&profile.preset).is_empty() { continue; }
        let binary = crate::library::real_path(&profile.executable);
        if super::managed_binary_running(Path::new(&binary)).unwrap_or(true) { continue; }
        match apply(&profile, login) {
            Ok(true) => done += 1,
            Ok(false) => {}
            Err(_) => failed += 1,
        }
    }
    crate::log::info(&format!("retroachievements: emulator sign-in {} for {done} emulator(s), {failed} failed",
        if login.is_some() { "applied" } else { "removed" }));
    (done, failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retroarch_lines_are_replaced_or_added() {
        let mut text = "video_driver = \"vulkan\"\ncheevos_enable = \"false\"\n".to_owned();
        set_flat(&mut text, "cheevos_enable", "true");
        set_flat(&mut text, "cheevos_token", "abc");
        assert_eq!(text, "video_driver = \"vulkan\"\ncheevos_enable = \"true\"\ncheevos_token = \"abc\"\n");
    }

    #[test]
    fn duckstation_token_is_one_encrypted_block_in_base64() {
        let stored = duckstation_token("player", "0123456789abcdef");
        assert_eq!(stored.len(), 24);
        assert!(stored.ends_with("=="));
        assert_ne!(stored, duckstation_token("other", "0123456789abcdef"));
        assert_eq!(stored, duckstation_token("player", "0123456789abcdef"));
    }

    #[test]
    fn values_that_could_break_a_file_are_refused() {
        assert!(safe("Andrea_87"));
        assert!(!safe("a\"b"));
        assert!(!safe("a\nb"));
        assert!(!safe("[x]"));
    }

    #[test]
    fn signing_out_clears_every_value() {
        assert_eq!(value(Value::Enabled("true", "false"), None, 5), "false");
        assert_eq!(value(Value::Token, None, 5), "");
        let login = Login { user: "u", token: "t" };
        assert_eq!(value(Value::Timestamp, Some(&login), 5), "5");
    }
}
