//! Rust Player playback engine.
//!
//! One binary/lib for Windows, macOS, Linux and Android. Demuxes and decodes
//! with FFmpeg (compiled from source, statically linked in release builds) and
//! renders software-composited video into an embedded or standalone surface,
//! with audio through cpal. Commands arrive as mpv-style JSON over stdin so the
//! Tauri host app and the HTML UI work unchanged.

pub mod backend;
pub mod core;
pub mod proto;

#[cfg(feature = "ffmpeg")]
pub mod ffmpeg_backend;

#[cfg(not(feature = "ffmpeg"))]
pub mod stub_backend;

pub mod audio;

#[cfg(not(target_os = "android"))]
pub mod video_desktop;

#[cfg(target_os = "android")]
pub mod video_android;

pub use core::{PlaybackState, Player, Source, SourceError, VideoSink};

/// Flushes one JSON line to stdout (the IPC channel to the host app).
pub fn emit_line(line: &str) {
    println!("{line}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

/// CLI arguments shared between the binary and the desktop window app.
#[derive(Debug, Clone, Default)]
pub struct Args {
    pub url: Option<String>,
    pub wid: Option<u64>,
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
    pub title: Option<String>,
    pub muted: bool,
    pub volume: Option<f64>,
    pub allow_local: bool,
    pub allow_http: bool,
}

fn parse_bool_flag(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn parse_wid(value: &str) -> Option<u64> {
    let value = value.trim();
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        return u64::from_str_radix(hex, 16).ok();
    }
    value
        .parse::<u64>()
        .ok()
        .or_else(|| u64::from_str_radix(value, 16).ok())
}

/// Parses engine CLI arguments. Both `--name value` and `--name=value` forms
/// are accepted because the Tauri host passes embedded options with `=`.
pub fn parse_args_from<I>(args: I) -> Args
where
    I: IntoIterator<Item = String>,
{
    let mut parsed = Args::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if let Some(value) = arg.strip_prefix("--wid=") {
            parsed.wid = parse_wid(value);
        } else if let Some(value) = arg.strip_prefix("--user-agent=") {
            parsed.user_agent = Some(value.to_string());
        } else if let Some(value) = arg.strip_prefix("--referrer=") {
            parsed.referrer = Some(value.to_string());
        } else if let Some(value) = arg.strip_prefix("--title=") {
            parsed.title = Some(value.to_string());
        } else if let Some(value) = arg.strip_prefix("--volume=") {
            parsed.volume = value.parse().ok();
        } else if let Some(value) = arg.strip_prefix("--mute=") {
            parsed.muted = parse_bool_flag(value);
        } else if let Some(value) = arg.strip_prefix("--allow-local=") {
            parsed.allow_local = parse_bool_flag(value);
        } else if let Some(value) = arg.strip_prefix("--allow-http=") {
            parsed.allow_http = parse_bool_flag(value);
        } else {
            match arg.as_str() {
                "--wid" => {
                    if let Some(value) = args.next() {
                        parsed.wid = parse_wid(&value);
                    }
                }
                "--user-agent" => parsed.user_agent = args.next(),
                "--referrer" => parsed.referrer = args.next(),
                "--title" => parsed.title = args.next(),
                "--mute" => parsed.muted = true,
                "--allow-local" => parsed.allow_local = true,
                "--allow-http" => parsed.allow_http = true,
                "--volume" => {
                    parsed.volume = args.next().and_then(|value| value.parse().ok());
                }
                other if !other.starts_with("--") => parsed.url = Some(other.to_string()),
                _ => {}
            }
        }
    }
    parsed
}

use std::sync::Mutex;
use std::time::Duration;

/// Options taken from the Tauri host's spawn arguments.
#[derive(Debug, Clone, Default)]
pub struct StreamOptions {
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    pub network_timeout: Duration,
    pub policy: playback_policy::PlaybackPolicy,
}

/// Description of a demuxed media stream.
#[derive(Debug, Clone, Default)]
pub struct MediaInfo {
    pub has_video: bool,
    pub has_audio: bool,
    pub duration: Option<f64>,
    pub seekable: bool,
}

/// Decoded video frame, ready for blitting (RGBA, tightly packed).
#[derive(Clone, Debug)]
pub struct VideoFrame {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Presentation timestamp in seconds.
    pub pts: f64,
}

/// Decoded audio, interleaved stereo f32 at `sample_rate`.
#[derive(Debug)]
pub struct AudioFrame {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    /// Presentation timestamp in seconds.
    pub pts: f64,
}

pub enum DecodedFrame {
    Video(VideoFrame),
    Audio(AudioFrame),
}

/// A packet queue with a hard cap so decoding keeps ~2s of slack and the
/// demux loop blocks (instead of unbounded memory growth on live streams).
pub struct BoundedQueue<T> {
    sender: std::sync::mpsc::SyncSender<T>,
    receiver: Mutex<std::sync::mpsc::Receiver<T>>,
}

impl<T> BoundedQueue<T> {
    pub fn new(cap: usize) -> Self {
        let (sender, receiver) = std::sync::mpsc::sync_channel(cap);
        Self {
            sender,
            receiver: Mutex::new(receiver),
        }
    }

    /// Blocks while full; gives up if `closed` flips (shutdown path).
    pub fn push(&self, mut value: T, closed: &std::sync::atomic::AtomicBool) -> bool {
        use std::sync::atomic::Ordering;
        loop {
            if closed.load(Ordering::Relaxed) {
                return false;
            }
            match self.sender.try_send(value) {
                Ok(()) => return true,
                Err(std::sync::mpsc::TrySendError::Full(returned)) => {
                    value = returned;
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => return false,
            }
        }
    }

    /// Blocks until a frame arrives or the queue closes.
    pub fn pop(&self) -> Option<T> {
        self.receiver.lock().unwrap().recv().ok()
    }

    /// Returns a queued item immediately when one is ready.
    pub fn try_pop(&self) -> Option<T> {
        self.receiver.lock().unwrap().try_recv().ok()
    }

    /// Drops every queued item (used after a seek).
    pub fn clear(&self) {
        while self.receiver.lock().unwrap().try_recv().is_ok() {}
    }
}

#[cfg(test)]
mod args_tests {
    use super::parse_args_from;

    fn parse(args: &[&str]) -> super::Args {
        parse_args_from(args.iter().map(|value| value.to_string()))
    }

    #[test]
    fn parses_equals_form_used_by_tauri_embedded_launch() {
        let args = parse(&[
            "https://provider/live/u/p/1.m3u8",
            "--wid=0x1a30754",
            "--user-agent=Test UA",
            "--referrer=https://example.com/ref",
            "--title=Rust Player — News",
            "--mute",
            "--volume=42",
        ]);
        assert_eq!(
            args.url.as_deref(),
            Some("https://provider/live/u/p/1.m3u8")
        );
        assert_eq!(args.wid, Some(0x1a30754));
        assert_eq!(args.user_agent.as_deref(), Some("Test UA"));
        assert_eq!(args.referrer.as_deref(), Some("https://example.com/ref"));
        assert_eq!(args.title.as_deref(), Some("Rust Player — News"));
        assert!(args.muted);
        assert_eq!(args.volume, Some(42.0));
    }

    #[test]
    fn keeps_space_separated_form_working() {
        let args = parse(&[
            "--wid",
            "0x2b",
            "--user-agent",
            "UA",
            "--referrer",
            "REF",
            "--title",
            "Title",
            "--volume",
            "75",
            "https://provider/live/u/p/1.ts",
        ]);
        assert_eq!(args.wid, Some(0x2b));
        assert_eq!(args.user_agent.as_deref(), Some("UA"));
        assert_eq!(args.referrer.as_deref(), Some("REF"));
        assert_eq!(args.title.as_deref(), Some("Title"));
        assert_eq!(args.volume, Some(75.0));
        assert_eq!(args.url.as_deref(), Some("https://provider/live/u/p/1.ts"));
    }

    #[test]
    fn parses_decimal_windows_handle() {
        let args = parse(&["--wid=12345", "https://provider/live/1.m3u8"]);
        assert_eq!(args.wid, Some(12345));
    }

    #[test]
    fn defaults_to_strict_media_policy_and_parses_consent_flags() {
        let strict = parse(&["https://provider/live/1.m3u8"]);
        assert!(!strict.allow_local);
        assert!(!strict.allow_http);
        let allowed = parse(&[
            "--allow-local",
            "--allow-http=true",
            "https://provider/live/1.m3u8",
        ]);
        assert!(allowed.allow_local);
        assert!(allowed.allow_http);
    }
}
