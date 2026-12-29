//! Android video presentation into a native `Surface`.
//!
//! `MpvNativeActivity`/the Android host must hand the engine the activity's
//! `android.view.Surface` (or an owned `ANativeWindow*`). The Tauri WebView is
//! not itself a video surface; this sink draws into the separate native player
//! activity's surface.

use crate::{VideoFrame, VideoSink};
use ndk::hardware_buffer_format::HardwareBufferFormat;
use ndk::native_window::{NativeWindow, Rect};
use std::ptr::NonNull;

pub struct AndroidSink {
    window: NativeWindow,
    buffer_size: (u32, u32),
}

impl AndroidSink {
    /// Takes ownership of an already-acquired `ANativeWindow*` reference.
    ///
    /// Prefer [`from_surface`](Self::from_surface) when called from JNI. If the
    /// host obtains the pointer itself, it must pass an owned reference (for
    /// example the result of `ANativeWindow_fromSurface`), not a borrowed
    /// pointer from an `AndroidApp` that may be invalidated during lifecycle
    /// changes.
    ///
    /// # Safety
    /// `surface_ptr` must be a valid, owned `ANativeWindow*` reference. This
    /// sink consumes that reference and releases it when dropped.
    pub unsafe fn from_ptr(surface_ptr: *mut std::ffi::c_void) -> Result<Self, String> {
        let ptr = NonNull::new(surface_ptr.cast())
            .ok_or_else(|| "Android surface returned a null native window".to_string())?;
        // SAFETY: upheld by this function's caller contract.
        let window = unsafe { NativeWindow::from_ptr(ptr) };
        Ok(Self {
            window,
            buffer_size: (0, 0),
        })
    }

    /// Acquires an owned native-window reference from a JNI `Surface`.
    ///
    /// # Safety
    /// `env` must be the current thread's valid JNI environment and `surface`
    /// must be a live `android.view.Surface` object for the duration of this
    /// call. Call from the Android UI/native-activity thread while its surface
    /// is valid, and recreate the sink after surface recreation.
    pub unsafe fn from_surface(
        env: *mut jni::sys::JNIEnv,
        surface: jni::sys::jobject,
    ) -> Result<Self, String> {
        // SAFETY: upheld by this function's caller contract. from_surface
        // acquires an ANativeWindow reference that NativeWindow releases.
        let window = unsafe { NativeWindow::from_surface(env, surface) }
            .ok_or_else(|| "could not acquire ANativeWindow from Surface".to_string())?;
        Ok(Self {
            window,
            buffer_size: (0, 0),
        })
    }

    fn configure(&mut self, width: u32, height: u32) -> Result<(), String> {
        let size = (width.max(1), height.max(1));
        if self.buffer_size == size {
            return Ok(());
        }
        self.window
            .set_buffers_geometry(
                size.0 as i32,
                size.1 as i32,
                Some(HardwareBufferFormat::R8G8B8A8_UNORM),
            )
            .map_err(|error| format!("configure Android video surface: {error}"))?;
        self.buffer_size = size;
        Ok(())
    }
}

impl VideoSink for AndroidSink {
    fn draw(&mut self, frame: &VideoFrame) {
        let width = frame.width.max(1) as usize;
        let height = frame.height.max(1) as usize;
        let Some(required) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
            tracing::warn!("ignoring Android video frame with invalid dimensions");
            return;
        };
        if width > i32::MAX as usize || height > i32::MAX as usize {
            tracing::warn!("ignoring Android video frame with oversized dimensions");
            return;
        }
        if frame.rgba.len() < required {
            tracing::warn!("ignoring truncated Android RGBA frame");
            return;
        }
        if let Err(error) = self.configure(width as u32, height as u32) {
            tracing::warn!("{error}");
            return;
        }

        let mut dirty = Rect {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let mut buffer = match self.window.lock(Some(&mut dirty)) {
            Ok(buffer) => buffer,
            Err(error) => {
                tracing::warn!("lock Android video surface: {error}");
                return;
            }
        };
        if buffer.format() != HardwareBufferFormat::R8G8B8A8_UNORM {
            tracing::warn!("Android surface returned a non-RGBA buffer");
            return;
        }
        let copy_width = width.min(buffer.width());
        let copy_height = height.min(buffer.height());
        let stride = buffer.stride();
        let Some(dst) = buffer.bytes() else {
            tracing::warn!("unsupported Android surface pixel format");
            return;
        };
        for y in 0..copy_height {
            let src_start = y * width * 4;
            let dst_start = y * stride * 4;
            let bytes = copy_width * 4;
            // NativeWindowBufferLockGuard::bytes() is the safe writable view
            // for the locked buffer, including its stride padding.
            for (offset, value) in frame.rgba[src_start..src_start + bytes]
                .iter()
                .copied()
                .enumerate()
            {
                dst[dst_start + offset].write(value);
            }
        }
        // The lock guard unlocks and posts the completed frame on drop.
    }

    fn clear(&mut self) {
        let (width, height) = if self.buffer_size == (0, 0) {
            (1, 1)
        } else {
            self.buffer_size
        };
        let mut dirty = Rect {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let Ok(mut buffer) = self.window.lock(Some(&mut dirty)) else {
            return;
        };
        if buffer.format() != HardwareBufferFormat::R8G8B8A8_UNORM {
            tracing::warn!("Android surface returned a non-RGBA buffer");
            return;
        }
        if let Some(bytes) = buffer.bytes() {
            for pixel in bytes.chunks_exact_mut(4) {
                pixel[0].write(0);
                pixel[1].write(0);
                pixel[2].write(0);
                pixel[3].write(255);
            }
        }
        // Dropping the guard unlocks and posts the cleared frame.
    }
}
