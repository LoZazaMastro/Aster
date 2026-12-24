use std::{collections::HashMap, io::Write, sync::atomic::{AtomicU32, Ordering}, time::Duration};

/// Aster: the two bytes of Spotify's last key refusal (librespot #1649), kept for the player,
/// which tells a refusal that lasts from one that passes. Bit 16 marks that a refusal is stored.
static LAST_REFUSAL: AtomicU32 = AtomicU32::new(0);

/// Aster: the last key refusal since the previous call, as Spotify sent it.
pub fn take_last_refusal() -> Option<(u8, u8)> {
    let value = LAST_REFUSAL.swap(0, Ordering::AcqRel);
    (value & 0x1_0000 != 0).then(|| ((value >> 8) as u8, value as u8))
}

use byteorder::{BigEndian, ByteOrder, WriteBytesExt};
use bytes::Bytes;
use thiserror::Error;
use tokio::sync::oneshot;

use crate::{Error, FileId, SpotifyId, packet::PacketType, util::SeqGenerator};

#[derive(Debug, Hash, PartialEq, Eq, Copy, Clone)]
pub struct AudioKey(pub [u8; 16]);

#[derive(Debug, Error)]
pub enum AudioKeyError {
    #[error("audio key error")]
    AesKey,
    #[error("other end of channel disconnected")]
    Channel,
    #[error("unexpected packet type {0}")]
    Packet(u8),
    #[error("sequence {0} not pending")]
    Sequence(u32),
    #[error("audio key response timeout")]
    Timeout,
}

impl From<AudioKeyError> for Error {
    fn from(err: AudioKeyError) -> Self {
        match err {
            AudioKeyError::AesKey => Error::unavailable(err),
            AudioKeyError::Channel => Error::aborted(err),
            AudioKeyError::Sequence(_) => Error::aborted(err),
            AudioKeyError::Packet(_) => Error::unimplemented(err),
            AudioKeyError::Timeout => Error::aborted(err),
        }
    }
}

component! {
    AudioKeyManager : AudioKeyManagerInner {
        sequence: SeqGenerator<u32> = SeqGenerator::new(0),
        pending: HashMap<u32, oneshot::Sender<Result<AudioKey, Error>>> = HashMap::new(),
    }
}

// Aster: keys already received are kept, in memory and in a file of the player's own profile, so
// going back to a song or playing it again on another day never has to ask Spotify, which at times
// refuses key requests for a while (Andrea, 17 Dec). A file id always has the same key.
const RECORD: usize = 20 + 16;
/// About 7 MB; past this the store starts again from empty.
const KNOWN_KEYS: usize = 200_000;

#[derive(Default)]
struct KeyStore {
    keys: HashMap<FileId, AudioKey>,
    file: Option<std::path::PathBuf>,
}

static KEY_STORE: std::sync::LazyLock<std::sync::Mutex<KeyStore>> =
    std::sync::LazyLock::new(Default::default);

fn parse_records(bytes: &[u8]) -> HashMap<FileId, AudioKey> {
    bytes
        .chunks_exact(RECORD)
        .map(|record| {
            let mut file = [0u8; 20];
            let mut key = [0u8; 16];
            file.copy_from_slice(&record[..20]);
            key.copy_from_slice(&record[20..]);
            (FileId(file), AudioKey(key))
        })
        .collect()
}

/// Keeps the keys in this file from now on, and loads the ones already in it.
pub fn use_key_file(path: std::path::PathBuf) {
    let keys = std::fs::read(&path).map(|bytes| parse_records(&bytes)).unwrap_or_default();
    if let Ok(mut store) = KEY_STORE.lock() {
        if store.file.as_ref() == Some(&path) {
            return;
        }
        store.keys.extend(keys);
        store.file = Some(path);
    }
}

fn known_key(file: &FileId) -> Option<AudioKey> {
    KEY_STORE.lock().ok()?.keys.get(file).copied()
}

fn remember_key(file: FileId, key: AudioKey) {
    let Ok(mut store) = KEY_STORE.lock() else { return };
    let restart = store.keys.len() >= KNOWN_KEYS;
    if restart {
        store.keys.clear();
    }
    store.keys.insert(file, key);
    let Some(path) = store.file.clone() else { return };
    let mut record = [0u8; RECORD];
    record[..20].copy_from_slice(&file.0);
    record[20..].copy_from_slice(&key.0);
    let written = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!restart)
        .truncate(restart)
        .open(&path)
        .and_then(|mut out| out.write_all(&record));
    if let Err(e) = written {
        warn!("audio key store not written: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip_and_a_torn_tail_is_ignored() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&[1u8; 20]);
        bytes.extend_from_slice(&[2u8; 16]);
        bytes.extend_from_slice(&[3u8; 7]);
        let keys = parse_records(&bytes);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys.get(&FileId([1u8; 20])), Some(&AudioKey([2u8; 16])));
    }
}

impl AudioKeyManager {
    pub(crate) fn dispatch(&self, cmd: PacketType, mut data: Bytes) -> Result<(), Error> {
        let seq = BigEndian::read_u32(data.split_to(4).as_ref());

        let sender = self
            .lock(|inner| inner.pending.remove(&seq))
            .ok_or(AudioKeyError::Sequence(seq))?;

        match cmd {
            PacketType::AesKey => {
                let mut key = [0u8; 16];
                key.copy_from_slice(data.as_ref());
                sender
                    .send(Ok(AudioKey(key)))
                    .map_err(|_| AudioKeyError::Channel)?
            }
            PacketType::AesKeyError => {
                error!(
                    "error audio key {:x} {:x}",
                    data.as_ref()[0],
                    data.as_ref()[1]
                );
                let (first, second) = (data.as_ref()[0], data.as_ref()[1]);
                LAST_REFUSAL.store(0x1_0000 | (u32::from(first) << 8) | u32::from(second), Ordering::Release);
                sender
                    .send(Err(AudioKeyError::AesKey.into()))
                    .map_err(|_| AudioKeyError::Channel)?
            }
            _ => {
                trace!("Did not expect {cmd:?} AES key packet with data {data:#?}");
                return Err(AudioKeyError::Packet(cmd as u8).into());
            }
        }

        Ok(())
    }

    /// Aster: whether this file's key is already kept, so asking for it costs Spotify nothing.
    pub fn knows(&self, file: &FileId) -> bool {
        known_key(file).is_some()
    }

    pub async fn request(&self, track: SpotifyId, file: FileId) -> Result<AudioKey, Error> {
        if let Some(key) = known_key(&file) {
            return Ok(key);
        }
        let key = self.request_from_spotify(track, file).await?;
        remember_key(file, key);
        Ok(key)
    }

    async fn request_from_spotify(&self, track: SpotifyId, file: FileId) -> Result<AudioKey, Error> {
        let (tx, rx) = oneshot::channel();

        let seq = self.lock(move |inner| {
            let seq = inner.sequence.get();
            inner.pending.insert(seq, tx);
            seq
        });

        self.send_key_request(seq, track, file)?;
        const KEY_RESPONSE_TIMEOUT: Duration = Duration::from_millis(1500);
        match tokio::time::timeout(KEY_RESPONSE_TIMEOUT, rx).await {
            Err(_) => {
                error!("Audio key response timeout");
                Err(AudioKeyError::Timeout.into())
            }
            Ok(k) => k?,
        }
    }

    fn send_key_request(&self, seq: u32, track: SpotifyId, file: FileId) -> Result<(), Error> {
        let mut data: Vec<u8> = Vec::new();
        data.write_all(&file.0)?;
        data.write_all(&track.to_raw())?;
        data.write_u32::<BigEndian>(seq)?;
        data.write_u16::<BigEndian>(0x0000)?;

        self.session().send_packet(PacketType::RequestKey, data)
    }
}
