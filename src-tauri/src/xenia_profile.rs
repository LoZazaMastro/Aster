//! Andrea, 14 Dec: «Xenia mi dice che non ci sono profili disponibili». Xenia Canary keeps achievements and saves
//! in a local profile, and a new installation has none («ProfileManager: Found 0 Profiles»): the player would
//! have to make one by hand in Xenia's own menu. Aster makes it, as Xenia's «Create profile» does, and signs it
//! in at every launch. With several profiles the choice stays the player's.
use std::{fs, path::Path};
use sha1::{Digest, Sha1};

const DASHBOARD: &str = "FFFE07D1";
const PROFILE_TYPE: &str = "00010000";
/// Xenia's `X_XAMACCOUNTINFO`.
const ACCOUNT_SIZE: usize = 0x17C;
/// The key Xenia Canary encrypts a new `Account` file with (key 0x19, retail).
const ACCOUNT_KEY: [u8; 16] = [0xE1, 0xBC, 0x15, 0x9C, 0x73, 0xB1, 0xEA, 0xE9, 0xAB, 0x31, 0x70, 0xF3, 0xAD, 0x47, 0xEB, 0xF3];
const GAMERTAG: &str = "Aster";

fn hmac_sha1(key: &[u8; 16], data: &[u8]) -> [u8; 20] {
    let mut inner = [0x36u8; 64];
    let mut outer = [0x5cu8; 64];
    for (index, byte) in key.iter().enumerate() {
        inner[index] ^= byte;
        outer[index] ^= byte;
    }
    let first = Sha1::new().chain_update(inner).chain_update(data).finalize();
    Sha1::new().chain_update(outer).chain_update(first).finalize().into()
}

fn rc4(key: &[u8], data: &mut [u8]) {
    let mut state: [u8; 256] = std::array::from_fn(|index| index as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(state[i]).wrapping_add(key[i % key.len()]);
        state.swap(i, j as usize);
    }
    let (mut i, mut j) = (0u8, 0u8);
    for byte in data {
        i = i.wrapping_add(1);
        j = j.wrapping_add(state[i as usize]);
        state.swap(i as usize, j as usize);
        *byte ^= state[state[i as usize].wrapping_add(state[j as usize]) as usize];
    }
}

/// The `Account` file as Xenia writes it: 16 bytes of HMAC, then RC4 over an 8-byte confounder and the account.
fn account_file(gamertag: &str) -> Vec<u8> {
    let mut file = vec![0u8; 0x18 + ACCOUNT_SIZE];
    file[0x10..0x18].fill(0xFD);
    // The gamertag: 15 UTF-16 units at most, big-endian as on the console, at offset 8 of the account.
    for (index, unit) in gamertag.encode_utf16().take(15).enumerate() {
        file[0x18 + 8 + index * 2..][..2].copy_from_slice(&unit.to_be_bytes());
    }
    let hash = hmac_sha1(&ACCOUNT_KEY, &file[0x10..]);
    let mut seed = [0u8; 16];
    seed.copy_from_slice(&hash[..16]);
    let key = hmac_sha1(&ACCOUNT_KEY, &seed);
    rc4(&key[..16], &mut file[0x10..]);
    file[..0x10].copy_from_slice(&seed);
    file
}

fn is_xuid(name: &str) -> bool {
    name.len() == 16 && name != "0000000000000000" && name.bytes().all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte))
}

/// The profiles Xenia would list: a folder named as a XUID that holds its profile package.
fn profiles(content: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(content) else { return Vec::new(); };
    entries.flatten().take(1024).filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        (is_xuid(&name) && entry.path().join(DASHBOARD).join(PROFILE_TYPE).join(&name).is_dir()).then_some(name)
    }).collect()
}

/// The XUID to sign in at this launch: the only profile there is, made first when there is none.
/// `None` with several profiles, or when the profile could not be written.
pub(crate) fn ensure(root: &Path) -> Option<String> {
    let content = root.join("content");
    let mut found = profiles(&content);
    match found.len() {
        1 => return found.pop(),
        0 => {}
        _ => return None,
    }
    let mut random = [0u8; 4];
    getrandom::getrandom(&mut random).ok()?;
    // Xenia's own offline XUIDs: 0xE03 in the top bits and 31 random bits.
    let xuid = format!("{:016X}", (0xE03u64 << 52) + u64::from(u32::from_le_bytes(random) & 0x7FFF_FFFF));
    let package = content.join(&xuid).join(DASHBOARD).join(PROFILE_TYPE).join(&xuid);
    let written = fs::create_dir_all(&package).and_then(|()| fs::write(package.join("Account"), account_file(GAMERTAG)));
    if written.is_err() {
        crate::log::warn("xenia: could not create the local profile");
        return None;
    }
    crate::log::info("xenia: local profile created");
    Some(xuid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_file_decrypts_as_xenia_reads_it() {
        let file = account_file("Aster");
        assert_eq!(file.len(), 0x194);
        // Xenia: the RC4 key comes from the stored hash; the decrypted bytes must hash back to it.
        let mut seed = [0u8; 16];
        seed.copy_from_slice(&file[..16]);
        let key = hmac_sha1(&ACCOUNT_KEY, &seed);
        let mut body = file[0x10..].to_vec();
        rc4(&key[..16], &mut body);
        assert_eq!(&hmac_sha1(&ACCOUNT_KEY, &body)[..16], &seed);
        assert_eq!(&body[..8], &[0xFD; 8]);
        assert_eq!(&body[8 + 8..8 + 8 + 10], &[0, b'A', 0, b's', 0, b't', 0, b'e', 0, b'r']);
    }

    #[test]
    fn known_vectors() {
        // The usual RC4 example: key «Key», text «Plaintext».
        let mut text = *b"Plaintext";
        rc4(b"Key", &mut text);
        assert_eq!(text, [0xBB, 0xF3, 0x16, 0xE8, 0xD9, 0x40, 0xAF, 0x0A, 0xD3]);
    }

    #[test]
    fn only_uppercase_xuids_count() {
        assert!(is_xuid("E030000012345678"));
        assert!(!is_xuid("e030000012345678"));
        assert!(!is_xuid("0000000000000000"));
    }
}
