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
}

use std::sync::Mutex;
use std::time::Duration;

/// Options taken from the Tauri host's spawn arguments.
#[derive(Debug, Clone, Default)]
pub struct StreamOptions {
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    pub network_timeout: Duration,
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

    /// Drops every queued item (used after a seek).
    pub fn clear(&self) {
        while self.receiver.lock().unwrap().try_recv().is_ok() {}
    }
}
