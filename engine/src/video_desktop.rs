//! Desktop video presentation (Windows, macOS, Linux).
//!
//! Two modes:
//! * Embedded: the host (Tauri) passes a native surface handle (`--wid`) and
//!   we blit directly into it — a re-parented child window on Windows.
//! * Standalone: the engine opens its own winit window.

use crate::{VideoFrame, VideoSink};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
#[cfg(target_os = "windows")]
use std::num::NonZeroIsize;
use std::num::NonZeroU32;
use std::sync::Arc;

fn rgba_to_rgbx(frame: &VideoFrame) -> Vec<u32> {
    frame
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| (px[0] as u32) << 16 | (px[1] as u32) << 8 | px[2] as u32)
        .collect()
}

struct RawDisplayProvider(raw_window_handle::RawDisplayHandle);
impl HasDisplayHandle for RawDisplayProvider {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        // Safety: the handle is valid for the lifetime of this object; we only
        // ever construct it from the live Win32 display.
        unsafe { Ok(raw_window_handle::DisplayHandle::borrow_raw(self.0)) }
    }
}
// Safety: we only ever construct this provider from valid OS display handles.
unsafe impl Send for RawDisplayProvider {}

struct RawWindowProvider(raw_window_handle::RawWindowHandle);
impl HasWindowHandle for RawWindowProvider {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        // Safety: the handle is valid for the lifetime of this object.
        unsafe { Ok(raw_window_handle::WindowHandle::borrow_raw(self.0)) }
    }
}
// Safety: we only ever construct this provider from the live embedded HWND.
unsafe impl Send for RawWindowProvider {}

fn present_frame<D: HasDisplayHandle, W: HasWindowHandle>(
    surface: &mut softbuffer::Surface<D, W>,
    frame: &VideoFrame,
    size: &mut (u32, u32),
) -> Result<(), String> {
    let (w, h) = (frame.width.max(1), frame.height.max(1));
    if size.0 != w || size.1 != h {
        surface
            .resize(NonZeroU32::new(w).unwrap(), NonZeroU32::new(h).unwrap())
            .map_err(|e| format!("surface resize failed: {e}"))?;
        *size = (w, h);
    }
    let pixels = rgba_to_rgbx(frame);
    let mut buffer = surface
        .buffer_mut()
        .map_err(|e| format!("surface buffer failed: {e}"))?;
    let n = buffer.len().min(pixels.len());
    buffer[..n].copy_from_slice(&pixels[..n]);
    buffer
        .present()
        .map_err(|e| format!("surface present failed: {e}"))
}

/// Scales `frame` into a softbuffer RGBX pixel slice, preserving aspect ratio
/// with black letterboxing. Writes directly into the presentation buffer to
/// avoid a per-frame intermediate allocation on the embedded path.
fn draw_scaled_pixels(buffer: &mut [u32], frame: &VideoFrame, dst_w: usize, dst_h: usize) {
    buffer.fill(0);
    let src_w = frame.width as usize;
    let src_h = frame.height as usize;
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return;
    }
    let scale = (dst_w as f64 / src_w as f64).min(dst_h as f64 / src_h as f64);
    let fit_w = ((src_w as f64 * scale).round() as usize).clamp(1, dst_w);
    let fit_h = ((src_h as f64 * scale).round() as usize).clamp(1, dst_h);
    let off_x = (dst_w - fit_w) / 2;
    let off_y = (dst_h - fit_h) / 2;
    let source_x: Vec<usize> = (0..fit_w)
        .map(|x| (((x as f64 / scale) as usize).min(src_w - 1)) * 4)
        .collect();
    let rgba = &frame.rgba;
    for y in 0..fit_h {
        let src_y = ((y as f64 / scale) as usize).min(src_h - 1);
        let src_row = src_y * src_w * 4;
        let dst_row = (y + off_y) * dst_w + off_x;
        let out_row = &mut buffer[dst_row..dst_row + fit_w];
        for (out_px, src_x) in out_row.iter_mut().zip(source_x.iter()) {
            let i = src_row + *src_x;
            let px = &rgba[i..i + 4];
            *out_px = (px[0] as u32) << 16 | (px[1] as u32) << 8 | px[2] as u32;
        }
    }
}

fn black_frame() -> VideoFrame {
    VideoFrame {
        rgba: vec![0; 4],
        width: 1,
        height: 1,
        pts: 0.0,
    }
}

/// Nearest-neighbour scale to the target size, preserving aspect by
/// letterboxing onto black.
fn scale_frame(frame: &VideoFrame, target_w: u32, target_h: u32) -> VideoFrame {
    let mut out = vec![0u8; (target_w * target_h * 4) as usize];
    let src_w = frame.width as usize;
    let src_h = frame.height as usize;
    let dst_w = target_w as usize;
    let dst_h = target_h as usize;
    if src_w == 0 || src_h == 0 {
        return VideoFrame {
            rgba: out,
            width: target_w,
            height: target_h,
            pts: frame.pts,
        };
    }
    let scale = (dst_w as f64 / src_w as f64).min(dst_h as f64 / src_h as f64);
    let fit_w = ((src_w as f64 * scale).round() as usize).clamp(1, dst_w);
    let fit_h = ((src_h as f64 * scale).round() as usize).clamp(1, dst_h);
    let off_x = (dst_w - fit_w) / 2;
    let off_y = (dst_h - fit_h) / 2;
    for y in 0..fit_h {
        let src_y = ((y as f64 / scale) as usize).min(src_h - 1);
        for x in 0..fit_w {
            let src_x = ((x as f64 / scale) as usize).min(src_w - 1);
            let src_i = (src_y * src_w + src_x) * 4;
            let dst_i = ((y + off_y) * dst_w + (x + off_x)) * 4;
            out[dst_i..dst_i + 4].copy_from_slice(&frame.rgba[src_i..src_i + 4]);
        }
    }
    VideoFrame {
        rgba: out,
        width: target_w,
        height: target_h,
        pts: frame.pts,
    }
}

/// Sink rendering into a foreign native surface (Windows embedded mode).
#[cfg(target_os = "windows")]
pub struct RawSink {
    hwnd: isize,
    surface: softbuffer::Surface<RawDisplayProvider, RawWindowProvider>,
    size: (u32, u32),
}

#[cfg(target_os = "windows")]
impl RawSink {
    pub fn new(hwnd: u64) -> Result<Self, String> {
        use raw_window_handle::{
            RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
        };
        let display_provider =
            RawDisplayProvider(RawDisplayHandle::Windows(WindowsDisplayHandle::new()));
        let window_provider = RawWindowProvider(RawWindowHandle::Win32(Win32WindowHandle::new(
            NonZeroIsize::new(hwnd as isize).ok_or("zero hwnd")?,
        )));
        let context = softbuffer::Context::new(display_provider)
            .map_err(|e| format!("softbuffer context: {e}"))?;
        let surface = softbuffer::Surface::new(&context, window_provider)
            .map_err(|e| format!("softbuffer surface: {e}"))?;
        Ok(Self {
            hwnd: hwnd as isize,
            surface,
            size: (0, 0),
        })
    }

    fn client_size(&self) -> (u32, u32) {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let ok = unsafe { GetClientRect(self.hwnd as *mut core::ffi::c_void, &mut rect) };
        if ok != 0 && rect.right > rect.left && rect.bottom > rect.top {
            (
                (rect.right - rect.left) as u32,
                (rect.bottom - rect.top) as u32,
            )
        } else {
            (0, 0)
        }
    }
}

#[cfg(target_os = "windows")]
impl VideoSink for RawSink {
    fn draw(&mut self, frame: &VideoFrame) {
        let (cw, ch) = self.client_size();
        if cw == 0 || ch == 0 {
            return;
        }
        if self.size != (cw, ch) {
            if let Err(err) = self
                .surface
                .resize(NonZeroU32::new(cw).unwrap(), NonZeroU32::new(ch).unwrap())
            {
                tracing::warn!("surface resize failed: {err}");
                return;
            }
            self.size = (cw, ch);
        }
        let mut buffer = match self.surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(err) => {
                tracing::warn!("surface buffer failed: {err}");
                return;
            }
        };
        draw_scaled_pixels(&mut buffer, frame, cw as usize, ch as usize);
        if let Err(err) = buffer.present() {
            tracing::warn!("surface present failed: {err}");
        }
    }

    fn clear(&mut self) {
        let (cw, ch) = self.client_size();
        if cw == 0 || ch == 0 {
            return;
        }
        if let Err(err) = present_frame(
            &mut self.surface,
            &VideoFrame {
                rgba: vec![0; (cw * ch * 4) as usize],
                width: cw,
                height: ch,
                pts: 0.0,
            },
            &mut self.size,
        ) {
            tracing::warn!("{err}");
        }
    }
}

/// Standalone sink bound to a winit window.
#[cfg(not(target_os = "android"))]
pub struct WinitSink {
    pub window: Arc<winit::window::Window>,
    surface: softbuffer::Surface<Arc<winit::window::Window>, Arc<winit::window::Window>>,
    size: (u32, u32),
}

#[cfg(not(target_os = "android"))]
impl WinitSink {
    pub fn new(window: Arc<winit::window::Window>) -> Result<Self, String> {
        let context = softbuffer::Context::new(window.clone())
            .map_err(|e| format!("softbuffer context: {e}"))?;
        let surface = softbuffer::Surface::new(&context, window.clone())
            .map_err(|e| format!("softbuffer surface: {e}"))?;
        Ok(Self {
            window,
            surface,
            size: (0, 0),
        })
    }
}

#[cfg(not(target_os = "android"))]
impl VideoSink for WinitSink {
    fn draw(&mut self, frame: &VideoFrame) {
        let size = self.window.inner_size();
        let (cw, ch) = (size.width.max(1), size.height.max(1));
        let frame = if (cw, ch) != (frame.width, frame.height) {
            scale_frame(frame, cw, ch)
        } else {
            frame.clone()
        };
        if let Err(err) = present_frame(&mut self.surface, &frame, &mut self.size) {
            tracing::warn!("{err}");
        }
    }

    fn clear(&mut self) {
        if let Err(err) = present_frame(&mut self.surface, &black_frame(), &mut self.size) {
            tracing::warn!("{err}");
        }
    }
}

pub mod standalone_support {
    use super::WinitSink;
    use crate::core::PlaybackState;
    use crate::core::Player;
    use crate::proto::Command;
    use crate::{Args, VideoSink};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    pub enum UserMsg {
        Command(Box<Command>),
        StdinClosed,
    }

    pub struct App {
        pub args: Args,
        pub stdin_open: Arc<AtomicBool>,
        pub player: Option<Player>,
        pub pending_commands: Vec<Box<Command>>,
    }

    impl winit::application::ApplicationHandler<UserMsg> for App {
        fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
            if self.player.is_none() {
                let window = match event_loop
                    .create_window(
                        winit::window::Window::default_attributes()
                            .with_title(self.args.title.as_deref().unwrap_or("Rust Player"))
                            .with_inner_size(winit::dpi::LogicalSize::new(960.0, 540.0)),
                    )
                    .map(Arc::new)
                {
                    Ok(w) => w,
                    Err(err) => {
                        tracing::error!("window creation failed: {err}");
                        event_loop.exit();
                        return;
                    }
                };
                let sink: Box<dyn VideoSink> = match WinitSink::new(window) {
                    Ok(s) => Box::new(s),
                    Err(err) => {
                        tracing::error!("{err}");
                        event_loop.exit();
                        return;
                    }
                };
                let options = crate::StreamOptions {
                    user_agent: self.args.user_agent.clone(),
                    referer: self.args.referrer.clone(),
                    network_timeout: std::time::Duration::from_secs(20),
                    policy: playback_policy::PlaybackPolicy::new(
                        self.args.allow_local,
                        self.args.allow_http,
                    ),
                };
                let mut player = Player::new(sink, options);
                if let Some(url) = self.args.url.clone() {
                    player.load(&url);
                    if self.args.muted {
                        player.set_muted(true);
                    }
                    if let Some(v) = self.args.volume {
                        player.set_volume(v);
                    }
                }
                let pending = std::mem::take(&mut self.pending_commands);
                for command in pending {
                    for event in player.apply(*command) {
                        crate::emit_line(&event.to_json());
                    }
                }
                self.player = Some(player);
            }
        }

        fn user_event(&mut self, _event_loop: &winit::event_loop::ActiveEventLoop, event: UserMsg) {
            match event {
                UserMsg::Command(cmd) => {
                    if let Some(player) = self.player.as_mut() {
                        for event in player.apply(*cmd) {
                            crate::emit_line(&event.to_json());
                        }
                    } else {
                        // Commands can arrive from stdin before the window and
                        // player are created; preserve them in order.
                        self.pending_commands.push(cmd);
                    }
                }
                UserMsg::StdinClosed => {
                    self.stdin_open.store(false, Ordering::SeqCst);
                }
            }
        }

        fn window_event(
            &mut self,
            event_loop: &winit::event_loop::ActiveEventLoop,
            _window_id: winit::window::WindowId,
            event: winit::event::WindowEvent,
        ) {
            if let winit::event::WindowEvent::CloseRequested = event {
                event_loop.exit();
            }
        }

        fn about_to_wait(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
            if let Some(player) = self.player.as_mut() {
                for event in player.poll() {
                    crate::emit_line(&event.to_json());
                }
            }
            if !self.stdin_open.load(Ordering::SeqCst)
                && self
                    .player
                    .as_ref()
                    .map(|p| matches!(p.state(), PlaybackState::Idle | PlaybackState::Ended))
                    .unwrap_or(true)
            {
                event_loop.exit();
            }
        }
    }
}
