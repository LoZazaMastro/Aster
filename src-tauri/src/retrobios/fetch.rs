//! One catalog file in Aster's private cache. The caller validates the origin and redirects.
use crate::emulators::rom_discovery::plain_path;
use sha2::{Digest, Sha256};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use tokio::sync::mpsc;

const LIMIT: u64 = 300 * 1024 * 1024;
const REQUEST: &str = "Could not download the BIOS file";
const INVALID: &str = "The BIOS file failed verification";
const SAVE: &str = "Could not save the BIOS file";

fn expected(size: u64, hash: &str) -> bool {
    (1..=LIMIT).contains(&size) && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

fn cache_path(path: &Path) -> bool {
    path.is_absolute()
        && path.file_name().is_some()
        && path.components().all(|part| match part {
            Component::ParentDir => false,
            Component::Normal(name) => !name.to_string_lossy().contains(':'),
            _ => true,
        })
        && path.ancestors().skip(1).all(|p| plain_path(p) && p.is_dir())
}

pub(super) fn verified(path: &Path, size: u64, sha256: &str) -> bool {
    if !expected(size, sha256) || !cache_path(path) || !plain_path(path) || !path.is_file() {
        return false;
    }
    let Ok(file) = File::open(path) else { return false };
    if !file.metadata().is_ok_and(|m| m.is_file() && m.len() == size) {
        return false;
    }
    let mut digest = Sha256::new();
    let mut reader = file.take(size + 1);
    let mut buf = vec![0; 128 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => digest.update(&buf[..n]),
            Err(_) => return false,
        }
    }
    reader.limit() == 1 && format!("{:x}", digest.finalize()).eq_ignore_ascii_case(sha256)
}

struct Temporary {
    path: PathBuf,
    original: Metadata,
}

impl Temporary {
    fn create(target: &Path) -> Result<(Self, File), &'static str> {
        if !cache_path(target) {
            return Err(SAVE);
        }
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| SAVE)?;
        let path = target.with_file_name(format!(".aster-{:032x}.part", u128::from_le_bytes(nonce)));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| SAVE)?;
        let original = file.metadata().map_err(|_| SAVE)?;
        Ok((Self { path, original }, file))
    }

    fn ours(&self) -> bool {
        if !cache_path(&self.path) || !plain_path(&self.path) {
            return false;
        }
        let Ok(current) = fs::symlink_metadata(&self.path) else {
            return false;
        };
        if !current.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            (self.original.dev(), self.original.ino()) == (current.dev(), current.ino())
        }
        #[cfg(not(unix))]
        {
            self.original
                .created()
                .is_ok_and(|time| current.created().ok() == Some(time))
        }
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if self.ours() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

// A closed channel is an interrupted request, even if the last chunk matched the expected size.
// Only an explicit end of body may publish a verified file.
fn receive<B: AsRef<[u8]>>(
    mut chunks: mpsc::Receiver<Option<B>>,
    target: &Path,
    size: u64,
    hash: &str,
) -> Result<(), &'static str> {
    if !expected(size, hash) {
        return Err(INVALID);
    }
    let (temp, file) = Temporary::create(target)?;
    let mut output = io::BufWriter::with_capacity(128 * 1024, file);
    let mut remaining = size;
    while let Some(chunk) = chunks.blocking_recv().ok_or(REQUEST)? {
        let bytes = chunk.as_ref();
        remaining = remaining.checked_sub(bytes.len() as u64).ok_or(INVALID)?;
        output.write_all(bytes).map_err(|_| SAVE)?;
    }
    if remaining != 0 {
        return Err(INVALID);
    }
    output
        .flush()
        .and_then(|_| output.get_ref().sync_all())
        .map_err(|_| SAVE)?;
    drop(output);
    if !temp.ours() || !verified(&temp.path, size, hash) || !temp.ours() {
        return Err(INVALID);
    }
    // A competing transfer may already have published exactly these bytes.
    match crate::emulator_bios::publish_file(&temp.path, target, false) {
        Ok(()) => Ok(()),
        Err(_) if verified(target, size, hash) => Ok(()),
        Err(_) => Err(SAVE),
    }
}

pub(super) async fn download(
    client: &reqwest::Client,
    url: reqwest::Url,
    target: &Path,
    size: u64,
    sha256: &str,
) -> Result<(), &'static str> {
    if !expected(size, sha256) {
        return Err(INVALID);
    }
    if !cache_path(target) {
        return Err(SAVE);
    }
    let path = target.to_owned();
    let hash = sha256.to_owned();
    match fs::symlink_metadata(target) {
        Ok(_) => {
            return tokio::task::spawn_blocking(move || verified(&path, size, &hash))
                .await
                .map_err(|_| SAVE)?
                .then_some(())
                .ok_or(INVALID)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(SAVE),
    }
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(|_| REQUEST)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(REQUEST);
    }
    if response.content_length().is_some_and(|length| length != size) {
        return Err(INVALID);
    }
    let (send, chunks) = mpsc::channel(2);
    let writer = tokio::task::spawn_blocking(move || receive(chunks, &path, size, &hash));
    let mut left = size;
    while let Ok(chunk) = response.chunk().await {
        let Some(bytes) = chunk else {
            let _ = send.send(None).await;
            break;
        };
        let Some(rest) = left.checked_sub(bytes.len() as u64) else {
            drop(send);
            let _ = writer.await;
            return Err(INVALID);
        };
        left = rest;
        if send.send(Some(bytes)).await.is_err() {
            break;
        }
    }
    drop(send);
    writer.await.map_err(|_| SAVE)?
}

#[cfg(test)]
mod tests {
    use super::*;
    const SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn directory() -> PathBuf {
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let dir = std::env::temp_dir().join(format!("aster-bios-{:032x}", u128::from_le_bytes(nonce)));
        fs::create_dir(&dir).unwrap();
        dir
    }

    fn test_body(path: &Path, chunks: &[Option<&[u8]>]) -> Result<(), &'static str> {
        let (tx, rx) = mpsc::channel(chunks.len().max(1));
        for chunk in chunks {
            tx.try_send(*chunk).unwrap();
        }
        drop(tx);
        receive(rx, path, 3, SHA256)
    }

    #[test]
    fn exact_body_is_published_without_overwriting_other_data() {
        let dir = directory();
        let path = dir.join("cache");
        let body: &[Option<&[u8]>] = &[Some(b"a"), Some(b"bc"), None];
        test_body(&path, body).unwrap();
        assert!(verified(&path, 3, &SHA256.to_uppercase()));
        test_body(&path, body).unwrap();
        fs::write(&path, b"old").unwrap();
        assert!(test_body(&path, body).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn failed_transfers_clean_up_only_their_own_staging_file() {
        let dir = directory();
        let other = dir.join(".aster-other.part");
        fs::write(&other, b"keep").unwrap();
        let path = dir.join("cache");
        assert_eq!(test_body(&path, &[Some(b"ab"), None]), Err(INVALID));
        assert_eq!(test_body(&path, &[Some(b"abcd"), None]), Err(INVALID));
        assert_eq!(test_body(&path, &[Some(b"xyz"), None]), Err(INVALID));
        assert_eq!(test_body(&path, &[Some(b"abc")]), Err(REQUEST));
        assert!(!path.exists());
        assert_eq!(fs::read(&other).unwrap(), b"keep");
        fs::remove_file(other).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn redirected_parent_is_never_used_for_the_cache() {
        let dir = directory();
        let link = dir.join("link");
        let target = dir.join("real");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("cache"), b"abc").unwrap();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&target, &link);
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&target, &link);
        match linked {
            Ok(()) => {
                assert!(!verified(&link.join("cache"), 3, SHA256));
                assert_eq!(test_body(&link.join("new"), &[Some(b"abc"), None]), Err(SAVE));
                #[cfg(windows)]
                fs::remove_dir(link).unwrap();
                #[cfg(unix)]
                fs::remove_file(link).unwrap();
            }
            Err(e) if cfg!(windows) && e.raw_os_error() == Some(1314) => {} // No symlink privilege.
            Err(e) => panic!("test link creation failed: {e}"),
        }
        fs::remove_file(target.join("cache")).unwrap();
        fs::remove_dir(target).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn rejects_invalid_limits_and_escape_paths() {
        assert!(expected(LIMIT, SHA256));
        assert!(!expected(0, SHA256));
        assert!(!expected(LIMIT + 1, SHA256));
        assert!(!expected(3, &"x".repeat(64)));
        assert!(!cache_path(Path::new("relative")));
        assert!(!cache_path(&std::env::temp_dir().join("../outside")));
        assert!(!cache_path(&std::env::temp_dir().join("valid:alternate")));
    }
}
