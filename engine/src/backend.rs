//! Backend selection and bounded stream-format fallback.
//!
//! `Player::start_worker` calls `open_source` from its dedicated worker thread,
//! not from the UI/event-loop thread. Probing and fallback attempts therefore
//! continue without blocking Android's (or desktop's) rendering loop.

#[cfg(feature = "ffmpeg")]
use crate::ffmpeg_backend as imp;
#[cfg(not(feature = "ffmpeg"))]
use crate::stub_backend as imp;

use crate::StreamOptions;
use std::time::Duration;

/// Supported by the current FFmpeg build configuration.
const LIVE_FORMATS: [&str; 3] = ["m3u8", "ts", "flv"];
/// Five bounded attempts, cycling the supported formats for transient failures.
const MAX_FORMAT_ATTEMPTS: usize = 5;
const MAX_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Generates up to five candidate URLs, preserving the original query and
/// fragment. Supported formats rotate first; if all three fail, the sequence
/// retries earlier formats once for transient provider/network failures.
/// Unknown extensions are not rewritten because inventing a provider-specific
/// URL would likely be invalid.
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
    (0..MAX_FORMAT_ATTEMPTS)
        .map(|offset| {
            let format = LIVE_FORMATS[(start + offset) % LIVE_FORMATS.len()];
            format!("{prefix}{format}{suffix}")
        })
        .collect()
}

/// Opens a source, rotating through up to five known live formats after a
/// failed probe. Each attempt is bounded to five seconds (or the caller's
/// shorter timeout), avoiding a single dead provider URL holding the Android
/// player in Loading indefinitely. All errors are retained for diagnostics.
pub fn open_source(url: &str, opts: &StreamOptions) -> Result<Box<dyn crate::Source>, String> {
    let candidates = format_candidates(url);
    let attempt_timeout = if opts.network_timeout.is_zero() {
        MAX_PROBE_TIMEOUT
    } else {
        opts.network_timeout.min(MAX_PROBE_TIMEOUT)
    };
    let mut failures = Vec::with_capacity(candidates.len());

    for (index, candidate) in candidates.iter().enumerate() {
        match open_candidate(candidate, opts, attempt_timeout) {
            Ok(source) => {
                let info = source.info().clone();
                return Ok(Box::new(RotatingSource {
                    source,
                    candidates,
                    next_candidate: index + 1,
                    opts: opts.clone(),
                    attempt_timeout,
                    info,
                    failures,
                }));
            }
            Err(error) => {
                tracing::warn!(
                    attempt = index + 1,
                    max_attempts = candidates.len(),
                    format = %format_label(candidate),
                    %error,
                    "stream format probe failed"
                );
                failures.push(format!(
                    "attempt {} ({}): {error}",
                    index + 1,
                    format_label(candidate)
                ));
            }
        }
    }

    Err(format!(
        "Could not open stream after {} format attempt(s): {}",
        failures.len(),
        failures.join("; ")
    ))
}

fn format_label(url: &str) -> &str {
    let path_end = url.find(['?', '#']).unwrap_or(url.len());
    url[..path_end]
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or("unknown")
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

/// Keeps the alternative URLs alive after the initial probe. If decoding or a
/// live stream's first read fails, the same worker tries the next format rather
/// than ending playback after a false-positive probe.
struct RotatingSource {
    source: Box<dyn crate::Source>,
    candidates: Vec<String>,
    next_candidate: usize,
    opts: StreamOptions,
    attempt_timeout: Duration,
    info: crate::MediaInfo,
    failures: Vec<String>,
}

impl RotatingSource {
    fn next_source(&mut self, reason: &str) -> Result<bool, String> {
        while self.next_candidate < self.candidates.len() {
            let index = self.next_candidate;
            let candidate = self.candidates[index].clone();
            self.next_candidate += 1;
            match open_candidate(&candidate, &self.opts, self.attempt_timeout) {
                Ok(source) => {
                    self.info = source.info().clone();
                    self.source = source;
                    tracing::info!(
                        attempt = index + 1,
                        format = %format_label(&candidate),
                        reason,
                        "rotated stream format"
                    );
                    return Ok(true);
                }
                Err(error) => {
                    tracing::warn!(
                        attempt = index + 1,
                        format = %format_label(&candidate),
                        %error,
                        "fallback stream format probe failed"
                    );
                    self.failures.push(format!(
                        "attempt {} ({}): {error}",
                        index + 1,
                        format_label(&candidate)
                    ));
                }
            }
        }
        Ok(false)
    }
}

impl crate::Source for RotatingSource {
    fn info(&self) -> &crate::MediaInfo {
        &self.info
    }

    fn next_frame(&mut self) -> Result<crate::DecodedFrame, crate::SourceError> {
        loop {
            match self.source.next_frame() {
                Ok(frame) => return Ok(frame),
                Err(crate::SourceError::Eof) if !self.info.seekable => {
                    if self
                        .next_source("live stream ended during initial playback")
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    return Err(crate::SourceError::Eof);
                }
                Err(crate::SourceError::Failed(error)) => {
                    self.failures.push(error.clone());
                    if self.next_source(&error).unwrap_or(false) {
                        continue;
                    }
                    return Err(crate::SourceError::Failed(format!(
                        "all {} format attempt(s) failed: {}",
                        self.failures.len(),
                        self.failures.join("; ")
                    )));
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn seek(&mut self, seconds: f64) -> Result<(), crate::SourceError> {
        self.source.seek(seconds)
    }
}

#[cfg(test)]
mod tests {
    use super::format_candidates;

    #[test]
    fn keeps_requested_format_first_then_rotates_five_candidates() {
        assert_eq!(
            format_candidates("https://provider/live/u/p/123.ts?token=abc#x"),
            vec![
                "https://provider/live/u/p/123.ts?token=abc#x",
                "https://provider/live/u/p/123.flv?token=abc#x",
                "https://provider/live/u/p/123.m3u8?token=abc#x",
                "https://provider/live/u/p/123.ts?token=abc#x",
                "https://provider/live/u/p/123.flv?token=abc#x",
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
}
