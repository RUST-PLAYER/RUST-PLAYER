//! Player orchestration: source thread, bounded frame queues, the audio-clock
//! video scheduler, and the command surface the IPC layer drives.

use crate::audio::AudioOutput;
pub use crate::proto::Property;
use crate::proto::{Command, Event, PropertyValue, SeekTarget};
use crate::{AudioFrame, BoundedQueue, MediaInfo, StreamOptions, VideoFrame};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    /// Seconds between the callback consuming samples and those samples being
    /// audible at the output device. Subtracted so video follows what is heard.
    pub latency: Mutex<f64>,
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
            latency: Mutex::new(0.0),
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
            let latency = *self.latency.lock().unwrap();
            base + played as f64 / rate as f64 - latency
        } else {
            f64::NAN
        }
    }
}

/// Used for video-only/wall-clock pacing.
const PRESENT_LEAD: f64 = 0.012;
/// Deliberately present audio-tracked video a little after the audible sample
/// so device/OS output latency can only make video late, never early.
const AUDIO_VIDEO_DELAY: f64 = 0.030;
const WALL_PTS_JUMP: f64 = 0.5;
const AUDIO_STALL_TIMEOUT: Duration = Duration::from_millis(400);

/// Wall-clock pacing used for video-only sources and whenever the audio device
/// cannot serve as the master clock. It re-anchors on live PTS jumps.
#[derive(Default)]
struct WallClock {
    anchor: Option<(f64, Instant)>,
    last_pts: Option<f64>,
    paused_at: Option<Instant>,
}

impl WallClock {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn set_paused(&mut self, paused: bool) {
        if paused {
            if self.paused_at.is_none() {
                self.paused_at = Some(Instant::now());
            }
        } else if let Some(at) = self.paused_at.take() {
            let paused_for = at.elapsed();
            if let Some((_, anchor)) = self.anchor.as_mut() {
                *anchor += paused_for;
            }
        }
    }

    fn due(&mut self, pts: f64, now: Instant, lead: f64) -> bool {
        if self.paused_at.is_some() {
            return false;
        }
        let jumped = self
            .last_pts
            .is_some_and(|last| (pts - last).abs() > WALL_PTS_JUMP);
        if self.anchor.is_none() || jumped {
            self.anchor = Some((pts, now));
        }
        self.last_pts = Some(pts);
        let Some((base, anchor)) = self.anchor else {
            return true;
        };
        let elapsed = now.saturating_duration_since(anchor).as_secs_f64();
        pts - base <= elapsed + lead
    }

    fn remaining(&self, pts: f64, now: Instant, lead: f64) -> f64 {
        let Some((base, anchor)) = self.anchor else {
            return 0.0;
        };
        let elapsed = now.saturating_duration_since(anchor).as_secs_f64();
        (pts - base - elapsed - lead).max(0.0)
    }
}

/// Smooths the device audio clock between callbacks and detects a stalled
/// device so video can fall back to wall-clock pacing instead of freezing.
///
/// Device callbacks land in chunks (often ~10 ms) with scheduling jitter, so
/// snapping the video clock to each raw update produces visible cadence
/// jitter. Instead, extrapolate continuously from an anchor and gently slew
/// toward the audio clock; only re-anchor on a large discontinuity (seek, live
/// splice or clock recovery after a stall).
#[derive(Default)]
struct AudioClockTracker {
    anchor_pos: f64,
    anchor_at: Option<Instant>,
    last_raw: Option<f64>,
    raw_changed_at: Option<Instant>,
    stalled: bool,
}

const AUDIO_CLOCK_RESYNC: f64 = 0.35;
const AUDIO_CLOCK_CORRECTION_SECONDS: f64 = 2.0;

impl AudioClockTracker {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn position(&mut self, raw: f64, now: Instant, stall_after: Duration) -> Option<f64> {
        if raw.is_nan() {
            self.reset();
            return None;
        }

        let raw_changed = self.last_raw.is_none_or(|last| (raw - last).abs() > 0.0005);
        if raw_changed {
            let previous_update = self.raw_changed_at;
            self.last_raw = Some(raw);
            self.raw_changed_at = Some(now);

            if self.anchor_at.is_none() || self.stalled {
                self.stalled = false;
                self.anchor_pos = raw;
                self.anchor_at = Some(now);
                return Some(raw);
            }

            let anchor_at = self.anchor_at.unwrap();
            let predicted =
                self.anchor_pos + now.saturating_duration_since(anchor_at).as_secs_f64();
            let error = raw - predicted;
            if error.abs() > AUDIO_CLOCK_RESYNC {
                self.anchor_pos = raw;
                self.anchor_at = Some(now);
                return Some(raw);
            }
            // Follow the audio clock's long-term drift without snapping to
            // each quantised callback sample.
            if let Some(previous) = previous_update {
                let dt = now.saturating_duration_since(previous).as_secs_f64();
                let gain = (dt / AUDIO_CLOCK_CORRECTION_SECONDS).min(0.1);
                self.anchor_pos += error * gain;
            }
        }

        let anchor_at = self.anchor_at?;
        if !raw_changed
            && self
                .raw_changed_at
                .is_some_and(|at| now.saturating_duration_since(at) > stall_after)
        {
            self.stalled = true;
            tracing::warn!("audio clock stalled; using wall clock");
            return None;
        }
        Some(self.anchor_pos + now.saturating_duration_since(anchor_at).as_secs_f64())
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
    pending_video: Option<VideoFrame>,
    next_present_at: Option<Instant>,
    wall_clock: WallClock,
    audio_clock: AudioClockTracker,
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
    loop_started: Instant,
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
            pending_video: None,
            next_present_at: None,
            wall_clock: WallClock::default(),
            audio_clock: AudioClockTracker::default(),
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
            loop_started: Instant::now(),
        }
    }

    pub fn state(&self) -> &PlaybackState {
        &self.state
    }

    pub fn media_info(&self) -> &MediaInfo {
        &self.media
    }

    /// Time until the next queued video frame is due for presentation.
    pub fn next_wakeup_in(&self) -> Option<Duration> {
        self.next_present_at
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    // ---- command surface -------------------------------------------------

    pub fn load(&mut self, url: &str) {
        self.stop_worker();
        self.video_q.clear();
        self.audio_q.clear();
        self.pending_video = None;
        self.next_present_at = None;
        self.wall_clock.reset();
        self.audio_clock.reset();
        self.video_sink.clear();
        self.last_drawn_pts = None;
        self.media = MediaInfo::default();
        self.state = PlaybackState::Loading;
        self.load_started = Some(Instant::now());
        self.clock.epoch.fetch_add(1, Ordering::SeqCst);
        if let Some(audio) = self.audio.as_ref() {
            audio.reset();
        }
        self.start_worker(url.to_string());
    }

    pub fn stop(&mut self) {
        self.stop_worker();
        self.video_q.clear();
        self.audio_q.clear();
        self.pending_video = None;
        self.next_present_at = None;
        self.wall_clock.reset();
        self.audio_clock.reset();
        self.last_drawn_pts = None;
        self.video_sink.clear();
        self.clock.epoch.fetch_add(1, Ordering::SeqCst);
        if let Some(audio) = self.audio.as_ref() {
            audio.reset();
        }
        self.state = PlaybackState::Idle;
        self.event_tx
            .send(Event::EndFile {
                reason: "stop".into(),
            })
            .ok();
    }

    pub fn set_paused(&mut self, paused: bool) {
        let active = !matches!(self.state, PlaybackState::Idle | PlaybackState::Ended);
        self.state = match (&self.state, paused) {
            (PlaybackState::Idle | PlaybackState::Ended, _) => self.state.clone(),
            (_, true) => PlaybackState::Paused,
            (_, false) => PlaybackState::Playing,
        };
        if let Some(audio) = self.audio.as_mut() {
            audio.set_paused(paused);
        }
        if active {
            self.wall_clock.set_paused(paused);
            self.audio_clock.reset();
            self.next_present_at = None;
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
            SeekTarget::AbsolutePercent(p) => {
                self.media.duration.map(|d| (p / 100.0).clamp(0.0, 1.0) * d)
            }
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
        self.next_present_at = None;
        if matches!(
            self.state,
            PlaybackState::Paused | PlaybackState::Idle | PlaybackState::Ended
        ) {
            return;
        }
        let raw_audio_pos = self.clock.position();
        let now = Instant::now();
        let audio_pos = self
            .audio_clock
            .position(raw_audio_pos, now, AUDIO_STALL_TIMEOUT);
        let mut latest: Option<VideoFrame> = None;
        let mut due_count = 0u32;
        let mut pending = self.pending_video.take();
        loop {
            let frame = match pending.take() {
                Some(frame) => frame,
                None => match self.video_q.try_pop() {
                    Some(frame) => frame,
                    None => break,
                },
            };
            let due = match audio_pos {
                Some(pos) => frame.pts + AUDIO_VIDEO_DELAY <= pos,
                None => self.wall_clock.due(frame.pts, now, PRESENT_LEAD),
            };
            if due {
                due_count += 1;
                latest = Some(frame);
            } else {
                self.pending_video = Some(frame);
                break;
            }
        }
        if let Some(frame) = latest {
            tracing::debug!(
                at_ms = self.loop_started.elapsed().as_millis() as u64,
                pts = frame.pts,
                audio_pos = audio_pos.unwrap_or(f64::NAN),
                raw_audio_pos = raw_audio_pos,
                due_frames = due_count,
                "present video frame"
            );
            self.last_drawn_pts = Some(frame.pts);
            self.video_sink.draw(&frame);
        }
        if let Some(pending) = self.pending_video.as_ref() {
            let remaining = match audio_pos {
                Some(pos) => (pending.pts + AUDIO_VIDEO_DELAY - pos).max(0.0),
                None => self.wall_clock.remaining(pending.pts, now, PRESENT_LEAD),
            };
            self.next_present_at = Some(now + Duration::from_secs_f64(remaining));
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
            let mut source = match crate::backend::open_source(&url, &opts, &closed) {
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
        self.pending_video = None;
        self.next_present_at = None;
        self.wall_clock.reset();
        self.audio_clock.reset();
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
                    (crate::proto::Property::UserAgent, PropertyValue::Str(value)) => {
                        self.opts.user_agent = (!value.is_empty()).then_some(value);
                    }
                    (crate::proto::Property::Referrer, PropertyValue::Str(value)) => {
                        self.opts.referer = (!value.is_empty()).then_some(value);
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

#[cfg(test)]
mod tests {
    use super::{AudioClockTracker, SharedClock, WallClock, AUDIO_STALL_TIMEOUT, PRESENT_LEAD};
    use std::time::{Duration, Instant};

    #[test]
    fn shared_clock_subtracts_audio_output_latency() {
        let clock = SharedClock::new();
        *clock.base.lock().unwrap() = 10.0;
        *clock.rate.lock().unwrap() = 48_000;
        *clock.played.lock().unwrap() = 4800;
        *clock.latency.lock().unwrap() = 0.02;
        *clock.active.lock().unwrap() = true;
        let position = clock.position();
        assert!((position - 10.08).abs() < 1e-9, "{position}");
    }

    #[test]
    fn wall_clock_paces_frames_instead_of_presenting_all_immediately() {
        let mut clock = WallClock::default();
        let start = Instant::now();
        assert!(clock.due(12.0, start, PRESENT_LEAD));
        assert!(!clock.due(12.04, start + Duration::from_millis(5), PRESENT_LEAD));
        assert!(clock.due(12.04, start + Duration::from_millis(40), PRESENT_LEAD));
        assert!(clock.due(12.08, start + Duration::from_millis(80), PRESENT_LEAD));
    }

    #[test]
    fn wall_clock_reanchors_on_live_pts_jump() {
        let mut clock = WallClock::default();
        let start = Instant::now();
        assert!(clock.due(10.0, start, PRESENT_LEAD));
        assert!(clock.due(500.0, start + Duration::from_millis(50), PRESENT_LEAD));
        assert!(!clock.due(500.04, start + Duration::from_millis(70), PRESENT_LEAD));
        assert!(clock.due(500.04, start + Duration::from_millis(110), PRESENT_LEAD));
    }

    #[test]
    fn audio_clock_interpolates_between_device_callbacks() {
        let mut tracker = AudioClockTracker::default();
        let start = Instant::now();
        assert_eq!(tracker.position(f64::NAN, start, AUDIO_STALL_TIMEOUT), None);
        assert_eq!(
            tracker.position(10.0, start, AUDIO_STALL_TIMEOUT),
            Some(10.0)
        );
        let mid = tracker
            .position(10.0, start + Duration::from_millis(10), AUDIO_STALL_TIMEOUT)
            .unwrap();
        assert!((mid - 10.01).abs() < 1e-9);
        assert_eq!(
            tracker.position(
                10.022,
                start + Duration::from_millis(22),
                AUDIO_STALL_TIMEOUT
            ),
            Some(10.022)
        );
    }

    #[test]
    fn audio_clock_falls_back_when_device_stalls() {
        let mut tracker = AudioClockTracker::default();
        let start = Instant::now();
        assert_eq!(tracker.position(5.0, start, AUDIO_STALL_TIMEOUT), Some(5.0));
        assert!(tracker
            .position(5.0, start + Duration::from_millis(200), AUDIO_STALL_TIMEOUT)
            .is_some());
        assert_eq!(
            tracker.position(
                5.0,
                start + AUDIO_STALL_TIMEOUT + Duration::from_millis(10),
                AUDIO_STALL_TIMEOUT
            ),
            None
        );
    }

    #[test]
    fn audio_clock_smooths_callback_jitter_and_resyncs_on_jump() {
        let mut tracker = AudioClockTracker::default();
        let start = Instant::now();
        assert_eq!(tracker.position(5.0, start, AUDIO_STALL_TIMEOUT), Some(5.0));
        let mid = tracker
            .position(
                5.010,
                start + Duration::from_millis(12),
                AUDIO_STALL_TIMEOUT,
            )
            .unwrap();
        assert!((mid - 5.012).abs() < 0.005);
        assert_eq!(
            tracker.position(
                7.010,
                start + Duration::from_millis(20),
                AUDIO_STALL_TIMEOUT
            ),
            Some(7.010)
        );
        assert_eq!(
            tracker.position(
                7.010,
                start + Duration::from_millis(500),
                AUDIO_STALL_TIMEOUT
            ),
            None
        );
    }

    #[test]
    fn wall_clock_reset_clears_previous_timeline() {
        let mut clock = WallClock::default();
        let start = Instant::now();
        assert!(clock.due(100.0, start, PRESENT_LEAD));
        clock.reset();
        assert!(clock.due(1.0, start + Duration::from_millis(20), PRESENT_LEAD));
        assert!(!clock.due(1.04, start + Duration::from_millis(30), PRESENT_LEAD));
    }
}
