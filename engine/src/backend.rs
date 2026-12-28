//! Backend selection: FFmpeg when the `ffmpeg` feature is on, otherwise a
//! null source so the rest of the engine stays type-checkable.

#[cfg(feature = "ffmpeg")]
use crate::ffmpeg_backend as imp;
#[cfg(not(feature = "ffmpeg"))]
use crate::stub_backend as imp;

pub use imp::open_source;
