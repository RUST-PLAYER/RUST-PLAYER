use crate::models::{AppSettings, Playlist};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SavedState {
    pub playlists: Vec<Playlist>,
    pub settings: AppSettings,
    pub history_live: Vec<String>,
    pub history_vod: Vec<String>,
    pub history_series: Vec<String>,
}

fn data_file() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .or_else(|| std::env::var_os("HOME").map(|h| {
            let mut p = PathBuf::from(h);
            p.push(".config");
            p.into_os_string()
        }))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("rust-player");
    let _ = fs::create_dir_all(&dir);
    dir.join("state.json")
}

pub fn load() -> SavedState {
    let path = data_file();
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(state: &SavedState) {
    let path = data_file();
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = fs::write(path, json);
    }
}
