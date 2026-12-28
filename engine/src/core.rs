//! Player orchestration: source thread, bounded frame queues, the audio-clock
//! video scheduler, and the command surface the IPC layer drives.

use crate::audio::AudioOutput;
use crate::proto::{Command, Event, PropertyValue, SeekTarget};
pub use crate::proto::Property;
use crate::{AudioFrame, MediaInfo, StreamOptions, VideoFrame, BoundedQueue};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Errors surfaced from a source backend.
#[derive(Debug)]
pub enum SourceError {
    /// Clean end of stream.
    Eof,
    /// Anything else.
    Failed(String),
}

/// A demux+decode source. One implementation per backend; the FFmpeg backend
/// is enabled with the `ffmpeg` feature.
pub trait Source: Send {
    fn info(&self) -> &MediaInfo;
    /// Returns the next decoded frame, blocking while decoding.
    fn next_frame(&mut self) -> Result<crate::DecodedFrame, SourceError>;
    /// Seeks to `seconds` (absolute). Live/non-seekable sources return an error.
    fn seek(&mut self, seconds: f64) -> Result<(), SourceError>;
}

pub trait VideoSink: Send {
    fn draw(&mut self, frame: &VideoFrame);
    fn clear(&mut self);
}

/// Shared transport for control messages toward the source thread.
#[derive(Default)]
struct SourceControl {
    pending_seek: Option<f64>,
}

#[derive(Debug, Clone)]
pub enum PlaybackState {
    Idle,
    Loading,
    Playing,
    Paused,
    Ended,
}

pub struct SharedClock {
    /// PTS (seconds) of the first sample currently buffered.
    pub base: Mutex<f64>,
    /// Samples actually consumed by the device since `base` was set.
    pub played: Mutex<u64>,
    pub rate: Mutex<u32>,
    /// False while paused or before the first audio frame of an epoch.
    pub active: Mutex<bool>,
    /// Bumped on load/seek so threads can reset their baselines.
    pub epoch: AtomicU64,
}

pub type ArcClock = Arc<SharedClock>;

impl SharedClock {
    fn new() -> Self {
        Self {
            base: Mutex::new(0.0),
            played: Mutex::new(0.0_f64 as u64),
            rate: Mutex::new(48_000),
            active: Mutex::new(false),
            epoch: AtomicU64::new(0),
        }
    }

    fn position(&self) -> f64 {
        let active = *self.active.lock().unwrap();
        if active {
            let base = *self.base.lock().unwrap();
            let played = *self.played.lock().unwrap();
            let rate = (*self.rate.lock().unwrap()).max(1);
            base + played as f64 / rate as f64
        } else {
            f64::NAN
        }
    }
}

pub struct Player {
    video_sink: Box<dyn VideoSink>,
    audio: Option<AudioOutput>,
    clock: Arc<SharedClock>,
    closed: Arc<AtomicBool>,
    control: Arc<Mutex<SourceControl>>,
    video_q: Arc<BoundedQueue<VideoFrame>>,
    audio_q: Arc<BoundedQueue<AudioFrame>>,
    event_tx: std::sync::mpsc::Sender<Event>,
    event_rx: std::sync::mpsc::Receiver<Event>,
    worker: Option<std::thread::JoinHandle<()>>,
    opts: StreamOptions,

    state: PlaybackState,
    media: MediaInfo,
    last_drawn_pts: Option<f64>,
    volume: f64,
    muted: bool,
    load_started: Option<Instant>,
}

impl Player {
    pub fn new(video_sink: Box<dyn VideoSink>, opts: StreamOptions) -> Self {
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        Self {
            video_sink,
            audio: None,
            clock: Arc::new(SharedClock::new()),
            closed: Arc::new(AtomicBool::new(false)),
            control: Arc::new(Mutex::new(SourceControl::default())),
            video_q: Arc::new(BoundedQueue::new(8)),
            audio_q: Arc::new(BoundedQueue::new(256)),
            event_tx,
            event_rx,
            worker: None,
            opts,
            state: PlaybackState::Idle,
            media: MediaInfo::default(),
            last_drawn_pts: None,
            volume: 100.0,
            muted: false,
            load_started: None,
        }
    }

    pub fn state(&self) -> &PlaybackState {
        &self.state
    }

    pub fn media_info(&self) -> &MediaInfo {
        &self.media
    }

    // ---- command surface -------------------------------------------------

    pub fn load(&mut self, url: &str) {
        self.stop_worker();
        self.video_q.clear();
        self.audio_q.clear();
        self.video_sink.clear();
        self.last_drawn_pts = None;
        self.media = MediaInfo::default();
        self.state = PlaybackState::Loading;
        self.load_started = Some(Instant::now());
        self.clock.epoch.fetch_add(1, Ordering::SeqCst);
        self.start_worker(url.to_string());
    }

    pub fn stop(&mut self) {
        self.stop_worker();
        self.video_sink.clear();
        self.clock.epoch.fetch_add(1, Ordering::SeqCst);
        self.state = PlaybackState::Idle;
        self.event_tx
            .send(Event::EndFile { reason: "stop".into() })
            .ok();
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.state = match (&self.state, paused) {
            (PlaybackState::Idle | PlaybackState::Ended, _) => self.state.clone(),
            (_, true) => PlaybackState::Paused,
            (_, false) => PlaybackState::Playing,
        };
        if let Some(audio) = self.audio.as_mut() {
            audio.set_paused(paused);
        }
        let _ = self.event_tx.send(Event::PropertyChange {
            name: "pause".into(),
            data: paused,
        });
    }

    pub fn set_volume(&mut self, volume: f64) {
        self.volume = volume.clamp(0.0, 100.0);
        self.update_gain();
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        let gain = self.gain();
        if let Some(audio) = self.audio.as_mut() {
            audio.set_gain(gain);
        }
        let _ = self.event_tx.send(Event::PropertyChange {
            name: "mute".into(),
            data: muted,
        });
    }

    pub fn seek(&mut self, target: SeekTarget) {
        if !self.media.seekable {
            return;
        }
        let absolute = match target {
            SeekTarget::AbsoluteSeconds(t) => Some(t),
            SeekTarget::RelativeSeconds(d) => Some(
                d + self
                    .clock
                    .position()
                    .max(self.last_drawn_pts.unwrap_or(0.0)),
            ),
            SeekTarget::AbsolutePercent(p) => self
                .media
                .duration
                .map(|d| (p / 100.0).clamp(0.0, 1.0) * d),
        };
        if let Some(t) = absolute {
            self.control.lock().unwrap().pending_seek = Some(t.max(0.0));
            self.after_seek_reset();
        }
    }

    pub fn get_number(&self, prop: &str) -> Option<f64> {
        match prop {
            "duration" => self.media.duration,
            "time-pos" => self.clock.position().max(0.0).into(),
            "percent-pos" => {
                let pos = self.clock.position().max(0.0);
                self.media
                    .duration
                    .filter(|d| *d > 0.0)
                    .map(|d| (pos / d * 100.0).clamp(0.0, 100.0))
            }
            "volume" => Some(self.volume),
            _ => None,
        }
    }

    // ---- event loop driving ----------------------------------------------

    /// Drains worker events and presents due video frames. Returns the events
    /// for the IPC layer to serialize.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        while let Ok(event) = self.event_rx.try_recv() {
            match &event {
                Event::MediaInfo(info) => {
                    self.media = info.clone();
                    if self.audio.is_none() && info.has_audio {
                        self.audio = match AudioOutput::open(
                            self.audio_q.clone(),
                            self.clock.clone(),
                            self.gain(),
                        ) {
                            Ok(out) => Some(out),
                            Err(err) => {
                                tracing::warn!("audio output unavailable: {err}");
                                None
                            }
                        };
                    }
                }
                Event::FileLoaded => {
                    self.state = PlaybackState::Playing;
                }
                Event::EndFile { .. } => {
                    self.state = PlaybackState::Ended;
                }
                _ => {}
            }
            events.push(event);
        }
        self.present_due_video();
        events
    }

    fn gain(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            (self.volume / 100.0).powi(2) as f32
        }
    }

    fn update_gain(&mut self) {
        let gain = self.gain();
        if let Some(audio) = self.audio.as_mut() {
            audio.set_gain(gain);
        }
    }

    /// Presents every frame whose PTS is due at the audio clock (or, for
    /// video-only/streaming sources without a live clock, on a wall-clock
    /// cadence), keeping only the latest due frame.
    fn present_due_video(&mut self) {
        let clock_pos = self.clock.position();
        let mut latest: Option<VideoFrame> = None;
        loop {
            match self.video_q.pop() {
                Some(frame) => {
                    let due = if clock_pos.is_nan() {
                        // Wall-clock fallback: pace by frame timestamps but do
                        // not block the loop; present what we have.
                        true
                    } else {
                        frame.pts <= clock_pos + 0.02
                    };
                    if due {
                        latest = Some(frame);
                    } else {
                        // Early frame: hold it by pushing it back.
                        self.video_q.push(frame, &self.closed);
                        break;
                    }
                }
                None => break,
            }
        }
        if let Some(frame) = latest {
            self.last_drawn_pts = Some(frame.pts);
            self.video_sink.draw(&frame);
        }
    }

    // ---- worker -----------------------------------------------------------

    fn start_worker(&mut self, url: String) {
        let video_q = self.video_q.clone();
        let audio_q = self.audio_q.clone();
        let closed = self.closed.clone();
        let control = self.control.clone();
        let clock = self.clock.clone();
        let event_tx = self.event_tx.clone();
        let opts = self.opts.clone();

        let handle = std::thread::spawn(move || {
            let mut source =
                match crate::backend::open_source(&url, &opts) {
                    Ok(source) => source,
                    Err(err) => {
                        let _ = event_tx.send(Event::EndFile {
                            reason: "error".into(),
                        });
                        tracing::error!("open failed: {err}");
                        return;
                    }
                };
            let _ = event_tx.send(Event::MediaInfo(source.info().clone()));
            let _ = event_tx.send(Event::FileLoaded);

            loop {
                if closed.load(Ordering::Relaxed) {
                    return;
                }
                // Serve pending seeks.
                let seek_to = control.lock().unwrap().pending_seek.take();
                if let Some(t) = seek_to {
                    video_q.clear();
                    audio_q.clear();
                    clock.epoch.fetch_add(1, Ordering::SeqCst);
                    match source.seek(t) {
                        Ok(()) => {
                            let _ = event_tx.send(Event::PlaybackRestart);
                            continue;
                        }
                        Err(err) => {
                            tracing::warn!("seek failed: {err:?}");
                            let _ = event_tx.send(Event::PlaybackRestart);
                            continue;
                        }
                    }
                }
                match source.next_frame() {
                    Ok(crate::DecodedFrame::Video(frame)) => {
                        if !video_q.push(frame, &closed) {
                            return;
                        }
                    }
                    Ok(crate::DecodedFrame::Audio(frame)) => {
                        if !audio_q.push(frame, &closed) {
                            return;
                        }
                    }
                    Err(SourceError::Eof) => {
                        let _ = event_tx.send(Event::EndFile {
                            reason: "eof".into(),
                        });
                        return;
                    }
                    Err(SourceError::Failed(err)) => {
                        tracing::error!("decode error: {err}");
                        let _ = event_tx.send(Event::EndFile {
                            reason: "error".into(),
                        });
                        return;
                    }
                }
            }
        });
        self.worker = Some(handle);
    }

    fn stop_worker(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        self.closed.store(false, Ordering::SeqCst);
    }

    fn after_seek_reset(&mut self) {
        self.last_drawn_pts = None;
        self.video_q.clear();
        self.audio_q.clear();
    }

    /// Applies a parsed IPC command; returns events produced synchronously
    /// (e.g. get_property replies).
    pub fn apply(&mut self, command: Command) -> Vec<Event> {
        use crate::proto::Property;
        match command {
            Command::LoadFile { url } => {
                self.load(&url);
                Vec::new()
            }
            Command::Stop => {
                self.stop();
                Vec::new()
            }
            Command::Seek { target } => {
                self.seek(target);
                Vec::new()
            }
            Command::SetProperty { name, value } => {
                match (name, value) {
                    (crate::proto::Property::Pause, PropertyValue::Bool(b)) => {
                        self.set_paused(b);
                    }
                    (crate::proto::Property::Pause, PropertyValue::Number(n)) => {
                        self.set_paused(n != 0.0);
                    }
                    (crate::proto::Property::Volume, PropertyValue::Number(n)) => {
                        self.set_volume(n);
                    }
                    (crate::proto::Property::Volume, PropertyValue::Str(s)) => {
                        if let Ok(n) = s.parse::<f64>() {
                            self.set_volume(n);
                        }
                    }
                    (crate::proto::Property::Mute, PropertyValue::Bool(b)) => {
                        self.set_muted(b);
                    }
                    (crate::proto::Property::Mute, PropertyValue::Number(n)) => {
                        self.set_muted(n != 0.0);
                    }
                    (other, _) => {
                        tracing::warn!("unhandled set_property: {other:?}");
                    }
                }
                Vec::new()
            }
            Command::GetProperty { name } => match name {
                Property::Duration | Property::TimePos | Property::PercentPos => {
                    let key = match name {
                        Property::Duration => "duration",
                        Property::TimePos => "time-pos",
                        _ => "percent-pos",
                    };
                    Event::GetPropertyReply {
                        value: self.get_number(key),
                    }
                }
                _ => Event::GetPropertyReply { value: None },
            }
            .into_events(),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

trait IntoEvents {
    fn into_events(self) -> Vec<Event>;
}
impl IntoEvents for Event {
    fn into_events(self) -> Vec<Event> {
        vec![self]
    }
}
