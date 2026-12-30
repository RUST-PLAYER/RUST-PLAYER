//! Backend selection and bounded live-stream reconnection/format rotation.
//!
//! `Player::start_worker` calls `open_source` from its dedicated worker thread,
//! not from the UI/event-loop thread. Probing and reconnection attempts
//! therefore continue without blocking Android's (or desktop's) rendering loop.
//! A live stream is reconnected up to five times with backoff before rotating
//! to the next supported format.

#[cfg(feature = "ffmpeg")]
use crate::ffmpeg_backend as imp;
#[cfg(not(feature = "ffmpeg"))]
use crate::stub_backend as imp;

use crate::StreamOptions;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Supported by the current FFmpeg build configuration.
const LIVE_FORMATS: [&str; 3] = ["m3u8", "ts", "flv"];
/// Consecutive reconnect failures before switching to the next format.
const RECONNECT_ATTEMPTS: u32 = 5;
const MAX_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BACKOFF: Duration = Duration::from_secs(8);
const STABLE_PLAYBACK: Duration = Duration::from_secs(30);

/// Generates the supported format rotation, preserving the original query and
/// fragment. Unknown extensions are not rewritten because inventing a
/// provider-specific URL would likely be invalid.
pub fn format_candidates(url: &str) -> Vec<String> {
    let path_end = url.find(['?', '#']).unwrap_or(url.len());
    let path = &url[..path_end];
    let Some(dot) = path.rfind('.') else {
        return vec![url.to_string()];
    };
    let current = &path[dot + 1..];
    if current.is_empty() || current.contains('/') {
        return vec![url.to_string()];
    }
    let current_lower = current.to_ascii_lowercase();
    let Some(start) = LIVE_FORMATS
        .iter()
        .position(|format| *format == current_lower)
    else {
        return vec![url.to_string()];
    };

    let suffix = &url[path_end..];
    let prefix = &url[..dot + 1];
    (0..LIVE_FORMATS.len())
        .map(|offset| {
            let format = LIVE_FORMATS[(start + offset) % LIVE_FORMATS.len()];
            format!("{prefix}{format}{suffix}")
        })
        .collect()
}

fn format_label(url: &str) -> &str {
    let path_end = url.find(['?', '#']).unwrap_or(url.len());
    url[..path_end]
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or("unknown")
}

fn backoff_for_failure(attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(4);
    Duration::from_millis(1000u64 << shift).min(MAX_BACKOFF)
}

fn sleep_cancellable(delay: Duration, closed: &Arc<AtomicBool>) -> bool {
    let deadline = Instant::now() + delay;
    while Instant::now() < deadline {
        if closed.load(Ordering::Relaxed) {
            return false;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(remaining.min(Duration::from_millis(50)));
    }
    !closed.load(Ordering::Relaxed)
}

struct FailureAction {
    attempt: u32,
    delay: Duration,
    switched: bool,
}

/// Tracks consecutive failures for the current format and rotates formats only
/// after `RECONNECT_ATTEMPTS` failed reconnects.
struct RotationPlan {
    candidates: Vec<String>,
    index: usize,
    failures: u32,
}

impl RotationPlan {
    fn new(url: &str) -> Self {
        Self {
            candidates: format_candidates(url),
            index: 0,
            failures: 0,
        }
    }

    fn current(&self) -> &str {
        &self.candidates[self.index]
    }

    fn record_failure(&mut self) -> FailureAction {
        let attempt = self.failures + 1;
        let delay = backoff_for_failure(attempt);
        let mut switched = false;
        if attempt >= RECONNECT_ATTEMPTS {
            self.failures = 0;
            if self.candidates.len() > 1 {
                self.index = (self.index + 1) % self.candidates.len();
                switched = true;
            }
        } else {
            self.failures = attempt;
        }
        FailureAction {
            attempt,
            delay,
            switched,
        }
    }

    fn reset_failures(&mut self) {
        self.failures = 0;
    }
}

fn open_candidate(
    url: &str,
    opts: &StreamOptions,
    attempt_timeout: Duration,
) -> Result<Box<dyn crate::Source>, String> {
    let mut attempt_opts = opts.clone();
    attempt_opts.network_timeout = attempt_timeout;
    imp::open_source(url, &attempt_opts)
}

/// Opens a source, retrying the current format up to five times with backoff
/// before rotating to the next supported format. Reconnection continues until
/// playback succeeds or the worker is cancelled via `closed`.
pub fn open_source(
    url: &str,
    opts: &StreamOptions,
    closed: &Arc<AtomicBool>,
) -> Result<Box<dyn crate::Source>, String> {
    playback_policy::validate_media_url(url, opts.policy)?;
    let mut plan = RotationPlan::new(url);
    let attempt_timeout = if opts.network_timeout.is_zero() {
        MAX_PROBE_TIMEOUT
    } else {
        opts.network_timeout.min(MAX_PROBE_TIMEOUT)
    };

    loop {
        if closed.load(Ordering::Relaxed) {
            return Err("playback stopped".into());
        }
        let candidate = plan.current().to_string();
        match open_candidate(&candidate, opts, attempt_timeout) {
            Ok(source) => {
                let info = source.info().clone();
                return Ok(Box::new(RotatingSource {
                    source: Some(source),
                    plan,
                    opts: opts.clone(),
                    attempt_timeout,
                    info,
                    closed: closed.clone(),
                    stable_since: Some(Instant::now()),
                }));
            }
            Err(error) => {
                let action = plan.record_failure();
                if action.switched {
                    tracing::warn!(
                        reason = %error,
                        from = %format_label(&candidate),
                        to = %format_label(plan.current()),
                        "stream format switched after failed reconnect attempts"
                    );
                } else {
                    tracing::warn!(
                        attempt = action.attempt,
                        max_attempts = RECONNECT_ATTEMPTS,
                        format = %format_label(plan.current()),
                        %error,
                        "stream connection failed; reconnecting"
                    );
                }
                if !sleep_cancellable(action.delay, closed) {
                    return Err("playback stopped".into());
                }
            }
        }
    }
}

/// Keeps the source alive and handles live reconnection/format rotation in the
/// same worker thread after playback has started.
struct RotatingSource {
    source: Option<Box<dyn crate::Source>>,
    plan: RotationPlan,
    opts: StreamOptions,
    attempt_timeout: Duration,
    info: crate::MediaInfo,
    closed: Arc<AtomicBool>,
    stable_since: Option<Instant>,
}

impl RotatingSource {
    fn reset_failures_if_stable(&mut self) {
        if let Some(since) = self.stable_since {
            if since.elapsed() >= STABLE_PLAYBACK {
                self.plan.reset_failures();
                self.stable_since = None;
            }
        }
    }

    fn reconnect(&mut self, reason: &str) -> Result<(), crate::SourceError> {
        self.source = None;
        let mut reason = reason.to_string();
        loop {
            if self.closed.load(Ordering::Relaxed) {
                return Err(crate::SourceError::Eof);
            }
            self.reset_failures_if_stable();
            let action = self.plan.record_failure();
            let candidate = self.plan.current().to_string();
            if action.switched {
                tracing::info!(
                    reason = %reason,
                    format = %format_label(&candidate),
                    "switching live stream format after {RECONNECT_ATTEMPTS} reconnect attempts"
                );
            } else {
                tracing::warn!(
                    attempt = action.attempt,
                    max_attempts = RECONNECT_ATTEMPTS,
                    format = %format_label(&candidate),
                    reason = %reason,
                    "reconnecting live stream"
                );
            }
            if !sleep_cancellable(action.delay, &self.closed) {
                return Err(crate::SourceError::Eof);
            }
            match open_candidate(&candidate, &self.opts, self.attempt_timeout) {
                Ok(source) => {
                    self.info = source.info().clone();
                    self.source = Some(source);
                    self.stable_since = Some(Instant::now());
                    tracing::info!(
                        format = %format_label(&candidate),
                        "live stream reconnected"
                    );
                    return Ok(());
                }
                Err(error) => {
                    tracing::warn!(
                        format = %format_label(&candidate),
                        %error,
                        "live stream reconnect attempt failed"
                    );
                    reason = error;
                }
            }
        }
    }
}

impl crate::Source for RotatingSource {
    fn info(&self) -> &crate::MediaInfo {
        &self.info
    }

    fn next_frame(&mut self) -> Result<crate::DecodedFrame, crate::SourceError> {
        loop {
            if self.closed.load(Ordering::Relaxed) {
                return Err(crate::SourceError::Eof);
            }
            self.reset_failures_if_stable();
            let result = match self.source.as_mut() {
                Some(source) => source.next_frame(),
                None => return Err(crate::SourceError::Failed("stream is not open".into())),
            };
            match result {
                Ok(frame) => return Ok(frame),
                Err(crate::SourceError::Eof) if !self.info.seekable => {
                    self.reconnect("live stream ended")?;
                }
                Err(crate::SourceError::Failed(error)) => {
                    self.reconnect(&error)?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn seek(&mut self, seconds: f64) -> Result<(), crate::SourceError> {
        match self.source.as_mut() {
            Some(source) => source.seek(seconds),
            None => Err(crate::SourceError::Failed("stream is not open".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        backoff_for_failure, format_candidates, open_source, RotationPlan, RECONNECT_ATTEMPTS,
    };
    use crate::StreamOptions;
    use std::sync::{atomic::AtomicBool, Arc};
    use std::time::Duration;

    #[test]
    fn keeps_requested_format_first_then_rotates_supported_formats() {
        assert_eq!(
            format_candidates("https://provider/live/u/p/123.ts?token=abc#x"),
            vec![
                "https://provider/live/u/p/123.ts?token=abc#x",
                "https://provider/live/u/p/123.flv?token=abc#x",
                "https://provider/live/u/p/123.m3u8?token=abc#x",
            ]
        );
    }

    #[test]
    fn rotates_format_only_after_five_reconnect_failures() {
        let mut plan = RotationPlan::new("https://provider/live/u/p/123.ts");
        for attempt in 1..RECONNECT_ATTEMPTS {
            let action = plan.record_failure();
            assert_eq!(action.attempt, attempt);
            assert!(!action.switched);
            assert_eq!(plan.current(), "https://provider/live/u/p/123.ts");
        }
        let action = plan.record_failure();
        assert_eq!(action.attempt, RECONNECT_ATTEMPTS);
        assert!(action.switched);
        assert_eq!(plan.current(), "https://provider/live/u/p/123.flv");
    }

    #[test]
    fn reconnect_backoff_is_capped_and_matches_five_attempts() {
        let delays: Vec<Duration> = (1..=5).map(backoff_for_failure).collect();
        assert_eq!(
            delays,
            vec![
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::from_secs(4),
                Duration::from_secs(8),
                Duration::from_secs(8),
            ]
        );
    }

    #[test]
    fn fallback_logs_only_format_not_credentials() {
        assert_eq!(
            super::format_label("https://user:pass@provider/live/a.ts?token=secret"),
            "ts"
        );
    }

    #[test]
    fn unknown_extension_is_not_rewritten() {
        assert_eq!(
            format_candidates("https://provider/live/123.avi?token=x"),
            vec!["https://provider/live/123.avi?token=x"]
        );
    }

    #[test]
    fn open_source_enforces_media_policy_before_opening_backend() {
        let closed = Arc::new(AtomicBool::new(false));
        let strict = StreamOptions::default();
        for url in [
            "http://8.8.8.8/live/1.m3u8",
            "https://127.0.0.1/live/1.m3u8",
            "https://[::ffff:7f00:1]/live/1.m3u8",
            "rtsp://192.168.1.20/live",
        ] {
            assert!(open_source(url, &strict, &closed).is_err(), "{url}");
        }
        let mut local = StreamOptions::default();
        local.policy.allow_local = true;
        let mut http = StreamOptions::default();
        http.policy.allow_http = true;
        assert!(open_source("http://127.0.0.1/live/1.m3u8", &local, &closed).is_err());
        assert!(open_source("https://127.0.0.1/live/1.m3u8", &http, &closed).is_err());
        assert!(open_source("http://8.8.8.8/live/1.m3u8", &local, &closed).is_err());
        assert!(
            playback_policy::validate_media_url("https://127.0.0.1/live/1.m3u8", local.policy)
                .is_ok()
        );
        assert!(
            playback_policy::validate_media_url("http://8.8.8.8/live/1.m3u8", http.policy).is_ok()
        );
    }
}
