use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginType {
    Xtream,
    M3uUrl,
    Stalker,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Playlist {
    pub name: String,
    pub login_type: LoginType,
    pub url: String,
    pub user: String,
    pub pass: String,
    #[serde(default)]
    pub mac: String,
    #[serde(default)]
    pub guide_url: String,
}

#[derive(Clone, Debug)]
pub struct Category {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct StreamItem {
    pub id: String,
    pub name: String,
    pub category_id: String,
    pub icon: String,
    pub direct_url: Option<String>,
    pub container_ext: String,
}

#[derive(Clone, Debug)]
pub struct EpgEntry {
    pub start: String,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Playlists,
    Home,
    Browse(Tab),
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Live,
    Vod,
    Series,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveFormat {
    Hls,
    Ts,
    Flv,
}

impl LiveFormat {
    pub fn ext(self) -> &'static str {
        match self {
            LiveFormat::Hls => "m3u8",
            LiveFormat::Ts => "ts",
            LiveFormat::Flv => "flv",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LiveFormat::Hls => "HLS (.m3u8)",
            LiveFormat::Ts => "MPEG-TS (.ts)",
            LiveFormat::Flv => "HTTP-FLV (.flv)",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppSettings {
    pub live_format: LiveFormat,
    pub user_agent: String,
    pub referer: String,
    pub use_12h: bool,
    #[serde(default)]
    pub parental_pin: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            live_format: LiveFormat::Hls,
            user_agent: "RustPlayer/1.0".into(),
            referer: String::new(),
            use_12h: false,
            parental_pin: String::new(),
        }
    }
}
