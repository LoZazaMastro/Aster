use tauri::State;

use crate::spotify_connect::{MusicQueue, PlayerChange, PlayerControls, QueueChange, SpotifyConnect, SpotifyMedia, SpotifyQuality, SpotifyRecentTrack, SpotifyStatus};
use crate::spotify_pcm::PlaybackLevels;

#[tauri::command]
pub fn spotify_connect_status(state: State<'_, SpotifyConnect>) -> SpotifyStatus {
    state.status()
}

#[tauri::command]
pub fn spotify_connect_prepare(state: State<'_, SpotifyConnect>) -> SpotifyStatus {
    state.prepare_playback()
}

#[tauri::command]
pub async fn spotify_connect_quality(state: State<'_, SpotifyConnect>, quality: Option<SpotifyQuality>) -> Result<SpotifyQuality, &'static str> {
    state.quality(quality).await
}

#[tauri::command]
pub fn spotify_connect_pair(state: State<'_, SpotifyConnect>) -> SpotifyStatus {
    state.pair()
}

#[tauri::command]
pub fn spotify_connect_network_settings() -> Result<(), &'static str> {
    crate::spotify_network::open_allowed_apps()
}

#[tauri::command]
pub fn spotify_connect_cancel(state: State<'_, SpotifyConnect>) {
    state.cancel();
}

#[tauri::command]
pub fn spotify_connect_disconnect(state: State<'_, SpotifyConnect>) -> Result<SpotifyStatus, &'static str> {
    state.disconnect()
}

#[tauri::command]
pub fn spotify_connect_media(state: State<'_, SpotifyConnect>, action: Option<String>, include_cover: Option<bool>) -> Result<Option<SpotifyMedia>, &'static str> {
    state.media(action.as_deref(), include_cover.unwrap_or(false))
}

#[tauri::command]
pub async fn spotify_connect_beats(state: State<'_, SpotifyConnect>, known: Option<String>) -> Result<Option<crate::spotify_connect::TrackBeats>, ()> {
    Ok(state.beats(known).await)
}

#[tauri::command]
pub fn spotify_connect_levels(state: State<'_, SpotifyConnect>) -> PlaybackLevels {
    state.playback_levels()
}

#[tauri::command]
pub fn spotify_connect_recent(state: State<'_, SpotifyConnect>) -> Vec<SpotifyRecentTrack> {
    state.recent()
}

#[tauri::command]
pub async fn spotify_connect_replay(state: State<'_, SpotifyConnect>, uri: String) -> Result<(), &'static str> {
    state.replay(uri).await?;
    Ok(())
}

#[tauri::command]
pub async fn spotify_connect_play_catalog(state: State<'_, SpotifyConnect>, uris: Vec<String>, start_index: Option<usize>, shuffle: Option<bool>) -> Result<(), &'static str> {
    state.play_catalog(uris, start_index.unwrap_or(0), shuffle).await?;
    Ok(())
}

#[tauri::command]
pub async fn spotify_connect_player(state: State<'_, SpotifyConnect>, change: Option<PlayerChange>) -> Result<Option<PlayerControls>, &'static str> {
    state.player(change).await
}
#[tauri::command]
pub async fn spotify_connect_queue(state: State<'_, SpotifyConnect>, change: Option<QueueChange>) -> Result<Option<MusicQueue>, &'static str> {
    state.queue(change).await
}
