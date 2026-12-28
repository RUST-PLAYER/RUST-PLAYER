//! Android video presentation. The engine is compiled as a cdylib; the host
//! (Kotlin plugin) hands us an ANativeWindow pointer from a SurfaceView and
//! we blit RGBA frames onto it.

use crate::{VideoFrame, VideoSink};
use std::sync::Arc;

pub struct AndroidSink {
    window: Arc<ndk::native_window::NativeWindow>,
}

impl AndroidSink {
    /// `surface_ptr` is an `ANativeWindow*` acquired on the JVM side via
    /// `ANativeWindow_fromSurface`.
    ///
    /// # Safety
    /// `surface_ptr` must be a valid ANativeWindow pointer kept alive by the
    /// caller for the lifetime of this sink.
    pub unsafe fn from_ptr(surface_ptr: *mut std::ffi::c_void) -> Result<Self, String> {
        if surface_ptr.is_null() {
            return Err("null Android surface".into());
        }
        let window = ndk::native_window::NativeWindow::from_ptr(surface_ptr.cast());
        Ok(Self {
            window: Arc::new(window),
        })
    }
}

impl VideoSink for AndroidSink {
    fn draw(&mut self, frame: &VideoFrame) {
        let (w, h) = (frame.width.max(1) as i32, frame.height.max(1) as i32);
        let mut region = ndk::native_window::Rect::default();
        let format = ndk::native_window::NativeWindowFormat::RGBA8888;
        match self.window.lock(&mut region, format) {
            Ok(mut buffer) => {
                let (bw, bh) = (buffer.width() as usize, buffer.height() as usize);
                let stride = buffer.stride() as usize;
                for y in 0..bh.min(h as usize) {
                    let src_row = &frame.rgba[y * w as usize * 4..(y + 1) * w as usize * 4];
                    let dst_row = &mut buffer.as_mut()[y * stride..y * stride + bw * 4];
                    let copy_w = (bw.min(w as usize)) * 4;
                    dst_row[..copy_w].copy_from_slice(&src_row[..copy_w]);
                }
                drop(buffer);
                let _ = self.window.unlock_and_post();
            }
            Err(err) => {
                tracing::warn!("ANativeWindow lock failed: {err:?}");
            }
        }
    }

    fn clear(&mut self) {
        let mut region = ndk::native_window::Rect::default();
        if self
            .window
            .lock(
                &mut region,
                ndk::native_window::NativeWindowFormat::RGBA8888,
            )
            .is_ok()
        {
            let _ = self.window.unlock_and_post();
        }
    }
}
