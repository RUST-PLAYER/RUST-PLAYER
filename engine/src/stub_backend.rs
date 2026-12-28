//! Null backend used when the engine is built without FFmpeg (dev
//! type-checking). Produces a short black + silent synthetic stream.

use crate::core::{Source, SourceError};
use crate::{AudioFrame, DecodedFrame, MediaInfo, StreamOptions, VideoFrame};

pub fn open_source(_url: &str, _opts: &StreamOptions) -> Result<Box<dyn Source>, String> {
    Ok(Box::new(StubSource { frames_left: 150 }))
}

struct StubSource {
    frames_left: u32,
}

impl Default for StubSource {
    fn default() -> Self {
        Self { frames_left: 150 }
    }
}

impl Source for StubSource {
    fn info(&self) -> &MediaInfo {
        static INFO: std::sync::OnceLock<MediaInfo> = std::sync::OnceLock::new();
        INFO.get_or_init(|| MediaInfo {
            has_video: true,
            has_audio: true,
            duration: Some(5.0),
            seekable: false,
        })
    }

    fn next_frame(&mut self) -> Result<DecodedFrame, SourceError> {
        if self.frames_left == 0 {
            return Err(SourceError::Eof);
        }
        self.frames_left -= 1;
        let pts = (150 - self.frames_left) as f64 / 30.0;
        if self.frames_left % 2 == 0 {
            Ok(DecodedFrame::Video(VideoFrame {
                rgba: vec![16; (640 * 360 * 4) as usize],
                width: 640,
                height: 360,
                pts,
            }))
        } else {
            Ok(DecodedFrame::Audio(AudioFrame {
                samples: vec![0.0; 1600],
                sample_rate: 48_000,
                pts,
            }))
        }
    }

    fn seek(&mut self, _seconds: f64) -> Result<(), SourceError> {
        Err(SourceError::Failed("stub source is not seekable".into()))
    }
}
