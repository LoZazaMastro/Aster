//! Versioned, digest-checked data files shared across games. A missing network connection
//! leaves local records usable and never causes an emulator profile to be rewritten.
use super::ppsspp;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

pub(super) struct Catalog<T> {
    url: &'static str,
    sha256: &'static str,
    size: usize,
    parse: fn(Vec<u8>) -> Option<T>,
    data: OnceLock<T>,
    attempt: tokio::sync::Mutex<Option<Instant>>,
}

impl<T: Send + Sync + 'static> Catalog<T> {
    pub(super) const fn new(
        url: &'static str,
        sha256: &'static str,
        size: usize,
        parse: fn(Vec<u8>) -> Option<T>,
    ) -> Self {
        Self {
            url,
            sha256,
            size,
            parse,
            data: OnceLock::new(),
            attempt: tokio::sync::Mutex::const_new(None),
        }
    }

    pub(super) fn get(&self) -> Option<&T> {
        self.data.get()
    }

    pub(super) fn verified(&self, bytes: Vec<u8>) -> Option<Vec<u8>> {
        if bytes.len() != self.size || format!("{:x}", Sha256::digest(&bytes)) != self.sha256 {
            return None;
        }
        Some(bytes)
    }

    fn cached(&self, path: &Path) -> Option<T> {
        if !ppsspp::safe_path(path) {
            return None;
        }
        let mut bytes = Vec::new();
        File::open(path)
            .ok()?
            .take(self.size as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        self.verified(bytes).and_then(self.parse)
    }

    pub(super) async fn load(&'static self, app: &AppHandle) -> Option<()> {
        let path = app
            .path()
            .app_cache_dir()
            .ok()?
            .join(format!("patch-{}.db", self.sha256));
        let mut last_attempt = self.attempt.lock().await;
        if self.get().is_some()
            || last_attempt.is_some_and(|t| t.elapsed() < Duration::from_secs(300))
        {
            return None;
        }
        let cache = path.clone();
        if let Some(data) = tauri::async_runtime::spawn_blocking(move || self.cached(&cache))
            .await
            .ok()?
        {
            return self.data.set(data).ok();
        }
        *last_attempt = Some(Instant::now());
        let mut response = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?
            .get(self.url)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut bytes = Vec::with_capacity(self.size);
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > self.size {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        tauri::async_runtime::spawn_blocking(move || {
            let data = self.verified(bytes)?;
            if let Some(parent) = path.parent().filter(|_| ppsspp::safe_path(&path)) {
                if std::fs::create_dir_all(parent).is_ok() {
                    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
                    if let Ok(mut file) = File::create_new(&tmp) {
                        let written = file.write_all(&data).is_ok();
                        drop(file);
                        if !written || std::fs::rename(&tmp, &path).is_err() {
                            let _ = std::fs::remove_file(tmp);
                        }
                    }
                }
            }
            self.data.set((self.parse)(data)?).ok()
        })
        .await
        .ok()?
    }
}
