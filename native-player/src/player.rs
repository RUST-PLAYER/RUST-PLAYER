//! Cross-platform embedded Rust video player powered by dynamically loaded libmpv
//! rendering into an offscreen OpenGL/GLES FBO and composited directly inside egui.
//!
//! Uses the exact same pipeline on Windows, macOS, Linux (X11 & Wayland), Android,
//! and Fire TV — zero WebView anywhere.

use crate::gl_loader;
use crate::mpv_sys::{
    self, cstr, mpv_event_end_file, mpv_event_log_message, mpv_event_property, mpv_handle,
    mpv_node, mpv_node_list, mpv_node_value, mpv_opengl_fbo, mpv_opengl_init_params,
    mpv_render_context, mpv_render_param, MpvLib, MPV_END_FILE_REASON_EOF,
    MPV_END_FILE_REASON_ERROR, MPV_END_FILE_REASON_STOP, MPV_EVENT_END_FILE, MPV_EVENT_FILE_LOADED,
    MPV_EVENT_LOG_MESSAGE, MPV_EVENT_NONE, MPV_EVENT_PLAYBACK_RESTART, MPV_EVENT_PROPERTY_CHANGE,
    MPV_EVENT_SEEK, MPV_EVENT_START_FILE, MPV_EVENT_VIDEO_RECONFIG, MPV_FORMAT_DOUBLE,
    MPV_FORMAT_FLAG, MPV_FORMAT_INT64, MPV_FORMAT_NODE, MPV_FORMAT_NODE_MAP, MPV_FORMAT_NONE,
    MPV_FORMAT_STRING, MPV_RENDER_API_TYPE_OPENGL, MPV_RENDER_PARAM_ADVANCED_CONTROL,
    MPV_RENDER_PARAM_API_TYPE, MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, MPV_RENDER_PARAM_FLIP_Y,
    MPV_RENDER_PARAM_INVALID, MPV_RENDER_PARAM_OPENGL_FBO, MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
    MPV_RENDER_PARAM_RENDERER, MPV_RENDER_UPDATE_FRAME,
};

fn c_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() }
}
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Rounding, Sense, Stroke, Vec2,
};
use glow::HasContext;
use playback_policy::{FilteringProxy, PlaybackPolicy};
use serde_json::Value;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Providers commonly reject the default libmpv User-Agent. Keep the same
/// player-identifying default used by other IPTV clients unless the user
/// configured an explicit override.
const DEFAULT_USER_AGENT: &str = "VLC/3.0.20 LibVLC/3.0.20";
const LIVE_FORMATS: [&str; 3] = ["m3u8", "ts", "flv"];
const RECONNECT_ATTEMPTS: u32 = 5;
const MAX_RECONNECT_BACKOFF: Duration = Duration::from_secs(8);
const STABLE_PLAYBACK: Duration = Duration::from_secs(30);

/// Builds the live-format rotation order, preserving query/fragment. Matches
/// the desktop engine's bounded reconnect/rotation behavior.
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

fn reconnect_backoff(attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(4);
    Duration::from_millis(1000u64 << shift).min(MAX_RECONNECT_BACKOFF)
}

struct FailureAction {
    attempt: u32,
    delay: Duration,
    switched: bool,
}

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
        let delay = reconnect_backoff(attempt);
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

#[derive(Clone, Debug)]
pub struct TrackInfo {
    pub id: i64,
    pub label: String,
    pub selected: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct LoadRequest {
    pub url: String,
    pub title: String,
    pub user_agent: String,
    pub referer: String,
    pub muted: bool,
    pub is_live: bool,
    #[serde(default)]
    pub allow_local: bool,
    #[serde(default)]
    pub allow_http: bool,
}

#[derive(Clone, Debug)]
pub struct PlayerState {
    pub title: String,
    pub url: String,
    pub is_live: bool,
    pub position: f64,
    pub duration: f64,
    pub cache_duration: f64,
    pub paused: bool,
    pub buffering: bool,
    pub loading: bool,
    pub loaded: bool,
    pub eof: bool,
    pub mute: bool,
    pub volume: f64,
    pub speed: f64,
    pub video_w: i32,
    pub video_h: i32,
    pub aid: i64,
    pub sid: i64,
    pub audio_tracks: Vec<TrackInfo>,
    pub sub_tracks: Vec<TrackInfo>,
    pub hwdec_current: String,
    pub error: Option<String>,
    pub status_detail: Option<String>,
    pub last_interaction: f64,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            title: String::new(),
            url: String::new(),
            is_live: true,
            position: 0.0,
            duration: 0.0,
            cache_duration: 0.0,
            paused: false,
            buffering: false,
            loading: false,
            loaded: false,
            eof: false,
            mute: false,
            volume: 100.0,
            speed: 1.0,
            video_w: 0,
            video_h: 0,
            aid: 0,
            sid: 0,
            audio_tracks: Vec::new(),
            sub_tracks: Vec::new(),
            hwdec_current: String::new(),
            error: None,
            status_detail: None,
            last_interaction: -10.0,
        }
    }
}

/// Callback actions emitted by the video controls widget.
#[derive(Clone, Debug, Default)]
pub struct PlayerWidgetAction {
    pub toggle_fullscreen: bool,
    pub retry: bool,
    pub clicked_surface: bool,
}

struct GlBlitTarget {
    fbo: glow::NativeFramebuffer,
    color_tex: glow::NativeTexture,
    program: glow::NativeProgram,
    vao: glow::NativeVertexArray,
    vbo: glow::NativeBuffer,
    u_tex: Option<glow::NativeUniformLocation>,
    width: i32,
    height: i32,
}

impl GlBlitTarget {
    unsafe fn create(gl: &glow::Context, width: i32, height: i32) -> Result<Self, String> {
        let ver = gl.version();
        let (vert_src, frag_src) = if ver.is_embedded && ver.major >= 3 {
            (VERT_GLES300, FRAG_GLES300)
        } else if ver.is_embedded {
            (VERT_GLES100, FRAG_GLES100)
        } else if (ver.major, ver.minor) >= (3, 2) {
            (VERT_GL150, FRAG_GL150)
        } else {
            (VERT_GL120, FRAG_GL120)
        };

        let program = gl
            .create_program()
            .map_err(|e| format!("glCreateProgram: {e}"))?;
        let vs = compile_shader(gl, glow::VERTEX_SHADER, vert_src)?;
        let fs = match compile_shader(gl, glow::FRAGMENT_SHADER, frag_src) {
            Ok(s) => s,
            Err(e) => {
                gl.delete_shader(vs);
                gl.delete_program(program);
                return Err(e);
            }
        };
        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.bind_attrib_location(program, 0, "a_pos");
        gl.bind_attrib_location(program, 1, "a_uv");
        gl.link_program(program);
        gl.detach_shader(program, vs);
        gl.detach_shader(program, fs);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("GL shader link failed: {log}"));
        }

        let u_tex = gl.get_uniform_location(program, "u_tex");

        // Fullscreen quad: (x, y, u, v). Android's GL surface is vertically
        // inverted relative to the offscreen mpv FBO, so flip the texture V
        // coordinate there to keep the video upright.
        #[cfg(target_os = "android")]
        #[rustfmt::skip]
        let verts: [f32; 16] = [
            -1.0, -1.0, 0.0, 1.0,
             1.0, -1.0, 1.0, 1.0,
            -1.0,  1.0, 0.0, 0.0,
             1.0,  1.0, 1.0, 0.0,
        ];
        #[cfg(not(target_os = "android"))]
        #[rustfmt::skip]
        let verts: [f32; 16] = [
            -1.0, -1.0, 0.0, 0.0,
             1.0, -1.0, 1.0, 0.0,
            -1.0,  1.0, 0.0, 1.0,
             1.0,  1.0, 1.0, 1.0,
        ];
        let bytes: &[u8] =
            std::slice::from_raw_parts(verts.as_ptr().cast::<u8>(), std::mem::size_of_val(&verts));

        let vao = gl
            .create_vertex_array()
            .map_err(|e| format!("glGenVertexArrays: {e}"))?;
        let vbo = gl
            .create_buffer()
            .map_err(|e| format!("glGenBuffers: {e}"))?;
        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
        let stride = (4 * std::mem::size_of::<f32>()) as i32;
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(
            1,
            2,
            glow::FLOAT,
            false,
            stride,
            (2 * std::mem::size_of::<f32>()) as i32,
        );
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        gl.bind_vertex_array(None);

        let color_tex = gl
            .create_texture()
            .map_err(|e| format!("glGenTextures: {e}"))?;
        let fbo = gl
            .create_framebuffer()
            .map_err(|e| format!("glGenFramebuffers: {e}"))?;

        let mut target = Self {
            fbo,
            color_tex,
            program,
            vao,
            vbo,
            u_tex,
            width: 0,
            height: 0,
        };
        target.resize(gl, width.max(1), height.max(1))?;
        Ok(target)
    }

    unsafe fn resize(&mut self, gl: &glow::Context, width: i32, height: i32) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        if self.width == w && self.height == h {
            return Ok(());
        }
        gl.bind_texture(glow::TEXTURE_2D, Some(self.color_tex));
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            w,
            h,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            None,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_S,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_T,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(self.color_tex),
            0,
        );
        let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        if status != glow::FRAMEBUFFER_COMPLETE {
            return Err(format!("GL FBO incomplete: 0x{status:x}"));
        }
        self.width = w;
        self.height = h;
        Ok(())
    }

    unsafe fn destroy(self, gl: &glow::Context) {
        gl.delete_framebuffer(self.fbo);
        gl.delete_texture(self.color_tex);
        gl.delete_buffer(self.vbo);
        gl.delete_vertex_array(self.vao);
        gl.delete_program(self.program);
    }
}

unsafe fn compile_shader(
    gl: &glow::Context,
    kind: u32,
    src: &str,
) -> Result<glow::NativeShader, String> {
    let shader = gl
        .create_shader(kind)
        .map_err(|e| format!("glCreateShader: {e}"))?;
    gl.shader_source(shader, src);
    gl.compile_shader(shader);
    if !gl.get_shader_compile_status(shader) {
        let log = gl.get_shader_info_log(shader);
        gl.delete_shader(shader);
        return Err(format!("GL shader compile failed: {log}"));
    }
    Ok(shader)
}

const VERT_GLES300: &str = r#"#version 300 es
in vec2 a_pos;
in vec2 a_uv;
out vec2 v_uv;
void main() {
    v_uv = a_uv;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FRAG_GLES300: &str = r#"#version 300 es
precision mediump float;
in vec2 v_uv;
uniform sampler2D u_tex;
out vec4 out_color;
void main() {
    out_color = texture(u_tex, v_uv);
}
"#;

const VERT_GLES100: &str = r#"#version 100
attribute vec2 a_pos;
attribute vec2 a_uv;
varying vec2 v_uv;
void main() {
    v_uv = a_uv;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FRAG_GLES100: &str = r#"#version 100
precision mediump float;
varying vec2 v_uv;
uniform sampler2D u_tex;
void main() {
    gl_FragColor = texture2D(u_tex, v_uv);
}
"#;

const VERT_GL150: &str = r#"#version 150
in vec2 a_pos;
in vec2 a_uv;
out vec2 v_uv;
void main() {
    v_uv = a_uv;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FRAG_GL150: &str = r#"#version 150
in vec2 v_uv;
uniform sampler2D u_tex;
out vec4 out_color;
void main() {
    out_color = texture(u_tex, v_uv);
}
"#;

const VERT_GL120: &str = r#"#version 120
attribute vec2 a_pos;
attribute vec2 a_uv;
varying vec2 v_uv;
void main() {
    v_uv = a_uv;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FRAG_GL120: &str = r#"#version 120
varying vec2 v_uv;
uniform sampler2D u_tex;
void main() {
    gl_FragColor = texture2D(u_tex, v_uv);
}
"#;

struct GlStateSnapshot {
    viewport: [i32; 4],
    scissor_box: [i32; 4],
    scissor_test: bool,
    blend: bool,
    depth_test: bool,
    cull_face: bool,
    draw_fbo: i32,
    program: i32,
    vao: i32,
    active_tex: i32,
    tex_2d: i32,
    array_buf: i32,
}

impl GlStateSnapshot {
    unsafe fn capture(gl: &glow::Context) -> Self {
        let mut viewport = [0i32; 4];
        let mut scissor_box = [0i32; 4];
        gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
        gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut scissor_box);
        Self {
            viewport,
            scissor_box,
            scissor_test: gl.is_enabled(glow::SCISSOR_TEST),
            blend: gl.is_enabled(glow::BLEND),
            depth_test: gl.is_enabled(glow::DEPTH_TEST),
            cull_face: gl.is_enabled(glow::CULL_FACE),
            draw_fbo: gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING),
            program: gl.get_parameter_i32(glow::CURRENT_PROGRAM),
            vao: gl.get_parameter_i32(glow::VERTEX_ARRAY_BINDING),
            active_tex: gl.get_parameter_i32(glow::ACTIVE_TEXTURE),
            tex_2d: gl.get_parameter_i32(glow::TEXTURE_BINDING_2D),
            array_buf: gl.get_parameter_i32(glow::ARRAY_BUFFER_BINDING),
        }
    }

    unsafe fn restore(self, gl: &glow::Context) {
        use std::num::NonZeroU32;
        gl.bind_framebuffer(
            glow::FRAMEBUFFER,
            NonZeroU32::new(self.draw_fbo as u32).map(glow::NativeFramebuffer),
        );
        gl.use_program(NonZeroU32::new(self.program as u32).map(glow::NativeProgram));
        gl.bind_vertex_array(NonZeroU32::new(self.vao as u32).map(glow::NativeVertexArray));
        gl.active_texture(self.active_tex as u32);
        gl.bind_texture(
            glow::TEXTURE_2D,
            NonZeroU32::new(self.tex_2d as u32).map(glow::NativeTexture),
        );
        gl.bind_buffer(
            glow::ARRAY_BUFFER,
            NonZeroU32::new(self.array_buf as u32).map(glow::NativeBuffer),
        );
        gl.viewport(
            self.viewport[0],
            self.viewport[1],
            self.viewport[2],
            self.viewport[3],
        );
        gl.scissor(
            self.scissor_box[0],
            self.scissor_box[1],
            self.scissor_box[2],
            self.scissor_box[3],
        );
        if self.scissor_test {
            gl.enable(glow::SCISSOR_TEST);
        } else {
            gl.disable(glow::SCISSOR_TEST);
        }
        if self.blend {
            gl.enable(glow::BLEND);
        } else {
            gl.disable(glow::BLEND);
        }
        if self.depth_test {
            gl.enable(glow::DEPTH_TEST);
        } else {
            gl.disable(glow::DEPTH_TEST);
        }
        if self.cull_face {
            gl.enable(glow::CULL_FACE);
        } else {
            gl.disable(glow::CULL_FACE);
        }
    }
}

struct RenderSlot {
    render_ctx: Option<usize>,
    blit: Option<GlBlitTarget>,
    failed: bool,
    init_error: Option<String>,
}

// Raw mpv_render_context pointer is only accessed inside the GL paint callback
// or flush_pending_cleanup() where the owning GL context is guaranteed current.
unsafe impl Send for RenderSlot {}

struct CallbackPayload {
    needs_render: Arc<AtomicBool>,
    egui_ctx: egui::Context,
}

unsafe extern "C" fn on_mpv_render_update(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    let payload = &*(cb_ctx.cast::<CallbackPayload>());
    payload.needs_render.store(true, Ordering::Release);
    payload.egui_ctx.request_repaint();
}

unsafe extern "C" fn on_mpv_wakeup(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    let payload = &*(cb_ctx.cast::<CallbackPayload>());
    payload.egui_ctx.request_repaint();
}

struct RetiredPlayer {
    lib: Arc<MpvLib>,
    render_ctx: Option<usize>,
    blit: Option<GlBlitTarget>,
    mpv_handle: usize,
    cb_payload: Option<Box<CallbackPayload>>,
}

unsafe impl Send for RetiredPlayer {}

fn cleanup_queue() -> &'static Mutex<Vec<RetiredPlayer>> {
    static Q: OnceLock<Mutex<Vec<RetiredPlayer>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(Vec::new()))
}

/// Frees any retired player's GL render context and FBO while the GL context is
/// current, then terminates the mpv core on a background thread so switching or
/// closing streams never stalls the UI.
pub fn flush_pending_cleanup(gl: &glow::Context, synchronous_terminate: bool) {
    let items: Vec<RetiredPlayer> = {
        let Ok(mut q) = cleanup_queue().lock() else {
            return;
        };
        std::mem::take(&mut *q)
    };
    for mut item in items {
        // Detach callbacks first? mpv_render_context_free guarantees no more
        // update callbacks after it returns.
        if let Some(rc) = item.render_ctx.take() {
            unsafe {
                (item.lib.render_context_free)(rc as *mut mpv_render_context);
            }
        }
        if let Some(blit) = item.blit.take() {
            unsafe {
                blit.destroy(gl);
            }
        }
        let lib = item.lib;
        let handle = item.mpv_handle;
        let payload = item.cb_payload;
        let terminate = move || {
            unsafe {
                if handle != 0 {
                    (lib.terminate_destroy)(handle as *mut mpv_handle);
                }
            }
            // Drop callback payload strictly after mpv core is completely destroyed.
            drop(payload);
        };
        if synchronous_terminate {
            terminate();
        } else {
            std::thread::spawn(terminate);
        }
    }
}

struct SharedRender {
    lib: Arc<MpvLib>,
    mpv_handle: usize,
    slot: Mutex<RenderSlot>,
    needs_render: Arc<AtomicBool>,
    render_ready: Arc<AtomicBool>,
    render_error: Mutex<Option<String>>,
    cb_payload_ptr: usize,
}

impl SharedRender {
    /// Called strictly inside the `egui_glow::CallbackFn` paint callback with
    /// the owning OpenGL / OpenGL ES context current.
    unsafe fn paint(&self, info: egui::PaintCallbackInfo, gl: &glow::Context) {
        // Reclaim any previously closed players on this guaranteed-current GL context.
        flush_pending_cleanup(gl, false);

        let vp = info.viewport_in_pixels();
        let clip = info.clip_rect_in_pixels();
        let w = vp.width_px.max(1);
        let h = vp.height_px.max(1);
        if vp.width_px <= 1 || vp.height_px <= 1 {
            return;
        }

        let snapshot = GlStateSnapshot::capture(gl);

        let Ok(mut slot) = self.slot.lock() else {
            snapshot.restore(gl);
            return;
        };
        if slot.failed {
            snapshot.restore(gl);
            return;
        }

        // Lazy GL render context init — guaranteed current context on all platforms.
        if slot.render_ctx.is_none() {
            match init_gl_render_context(&self.lib, self.mpv_handle, self.cb_payload_ptr) {
                Ok(rc) => {
                    slot.render_ctx = Some(rc);
                    self.render_ready.store(true, Ordering::Release);
                    self.needs_render.store(true, Ordering::Release);
                }
                Err(err) => {
                    slot.failed = true;
                    slot.init_error = Some(err.clone());
                    if let Ok(mut e) = self.render_error.lock() {
                        *e = Some(err);
                    }
                    snapshot.restore(gl);
                    return;
                }
            }
        }

        // Create or resize offscreen FBO + blit shader.
        let mut resized = false;
        match slot.blit.as_mut() {
            Some(blit) => {
                if blit.width != w || blit.height != h {
                    if let Err(err) = blit.resize(gl, w, h) {
                        slot.failed = true;
                        if let Ok(mut e) = self.render_error.lock() {
                            *e = Some(err);
                        }
                        snapshot.restore(gl);
                        return;
                    }
                    resized = true;
                }
            }
            None => match GlBlitTarget::create(gl, w, h) {
                Ok(blit) => {
                    slot.blit = Some(blit);
                    resized = true;
                }
                Err(err) => {
                    slot.failed = true;
                    if let Ok(mut e) = self.render_error.lock() {
                        *e = Some(err);
                    }
                    snapshot.restore(gl);
                    return;
                }
            },
        }

        let Some(rc) = slot.render_ctx else {
            snapshot.restore(gl);
            return;
        };
        let Some(blit) = slot.blit.as_ref() else {
            snapshot.restore(gl);
            return;
        };

        // Render into offscreen FBO only when mpv signals a new frame or the rect resized.
        let mut should_draw = self.needs_render.swap(false, Ordering::AcqRel) || resized;
        let flags = (self.lib.render_context_update)(rc as *mut mpv_render_context);
        if (flags & MPV_RENDER_UPDATE_FRAME) != 0 {
            should_draw = true;
        }

        if should_draw {
            let mut fbo = mpv_opengl_fbo {
                fbo: blit.fbo.0.get() as c_int,
                w,
                h,
                internal_format: glow::RGBA8 as c_int,
            };
            let mut flip_y: c_int = 0;
            let mut block_for_target: c_int = 0;
            let mut params = [
                mpv_render_param {
                    type_: MPV_RENDER_PARAM_OPENGL_FBO,
                    data: (&mut fbo as *mut mpv_opengl_fbo).cast::<c_void>(),
                },
                mpv_render_param {
                    type_: MPV_RENDER_PARAM_FLIP_Y,
                    data: (&mut flip_y as *mut c_int).cast::<c_void>(),
                },
                mpv_render_param {
                    type_: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                    data: (&mut block_for_target as *mut c_int).cast::<c_void>(),
                },
                mpv_render_param {
                    type_: MPV_RENDER_PARAM_INVALID,
                    data: std::ptr::null_mut(),
                },
            ];
            let _ = (self.lib.render_context_render)(
                rc as *mut mpv_render_context,
                params.as_mut_ptr(),
            );
        }

        // Restore egui's target FBO before blitting the video quad into the widget rect.
        use std::num::NonZeroU32;
        gl.bind_framebuffer(
            glow::FRAMEBUFFER,
            NonZeroU32::new(snapshot.draw_fbo as u32).map(glow::NativeFramebuffer),
        );
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::CULL_FACE);
        gl.disable(glow::BLEND);
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(
            clip.left_px,
            clip.from_bottom_px,
            clip.width_px,
            clip.height_px,
        );
        gl.viewport(vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px);

        gl.use_program(Some(blit.program));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(blit.color_tex));
        if let Some(u_tex) = &blit.u_tex {
            gl.uniform_1_i32(Some(u_tex), 0);
        }
        gl.bind_vertex_array(Some(blit.vao));
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);

        drop(slot);
        snapshot.restore(gl);
    }
}

unsafe fn init_gl_render_context(
    lib: &MpvLib,
    mpv_handle: usize,
    cb_payload_ptr: usize,
) -> Result<usize, String> {
    let mut init_params = mpv_opengl_init_params {
        get_proc_address: Some(gl_loader::mpv_get_proc_address),
        get_proc_address_ctx: std::ptr::null_mut(),
    };
    let mut advanced: c_int = 0;
    // The Android libmpv build ships libplacebo without LittleCMS 2, which makes
    // the default gpu-next renderer log ICC errors for every video. Use the
    // classic gpu renderer, which is also mpv-android's default.
    let renderer = c"gpu";
    let mut params = [
        mpv_render_param {
            type_: MPV_RENDER_PARAM_API_TYPE,
            data: MPV_RENDER_API_TYPE_OPENGL.as_ptr() as *mut c_void,
        },
        mpv_render_param {
            type_: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
            data: (&mut init_params as *mut mpv_opengl_init_params).cast::<c_void>(),
        },
        mpv_render_param {
            type_: MPV_RENDER_PARAM_RENDERER,
            data: renderer.as_ptr().cast_mut().cast::<c_void>(),
        },
        mpv_render_param {
            type_: MPV_RENDER_PARAM_ADVANCED_CONTROL,
            data: (&mut advanced as *mut c_int).cast::<c_void>(),
        },
        mpv_render_param {
            type_: MPV_RENDER_PARAM_INVALID,
            data: std::ptr::null_mut(),
        },
    ];
    let mut ctx: *mut mpv_render_context = std::ptr::null_mut();
    let rc =
        (lib.render_context_create)(&mut ctx, mpv_handle as *mut mpv_handle, params.as_mut_ptr());
    if rc < 0 || ctx.is_null() {
        return Err(format!(
            "mpv_render_context_create failed: {}",
            lib.err_msg(rc)
        ));
    }
    (lib.render_context_set_update_callback)(
        ctx,
        Some(on_mpv_render_update),
        cb_payload_ptr as *mut c_void,
    );
    Ok(ctx as usize)
}

const OBS_TIME_POS: u64 = 1;
const OBS_DURATION: u64 = 2;
const OBS_PAUSE: u64 = 3;
const OBS_PAUSED_FOR_CACHE: u64 = 4;
const OBS_MUTE: u64 = 5;
const OBS_VOLUME: u64 = 6;
const OBS_SPEED: u64 = 7;
const OBS_WIDTH: u64 = 8;
const OBS_HEIGHT: u64 = 9;
const OBS_AID: u64 = 10;
const OBS_SID: u64 = 11;
const OBS_CACHE_DURATION: u64 = 12;
const OBS_EST_FPS: u64 = 13;
const OBS_CONTAINER_FPS: u64 = 14;
const OBS_DECODER_DROPS: u64 = 15;
const OBS_VO_DROPS: u64 = 16;
const CONTROLS_IDLE_SECONDS: f64 = 5.0;
const CONTROLS_FADE_SECONDS: f64 = 0.4;

/// A self-contained embedded video player backed by libmpv + OpenGL/GLES.
pub struct EmbeddedPlayer {
    lib: Arc<MpvLib>,
    mpv_handle: usize,
    shared: Arc<SharedRender>,
    cb_payload: Option<Box<CallbackPayload>>,
    pending_load: Option<LoadRequest>,
    pub state: PlayerState,
    tracks_dirty: bool,
    pub last_load: Option<LoadRequest>,
    pub show_track_menu: bool,
    last_error_log: Option<String>,
    recent_error_logs: Vec<String>,
    _proxy: Option<FilteringProxy>,
    rotation: Option<RotationPlan>,
    reconnect_at: Option<Instant>,
    stable_since: Option<Instant>,
    attempt_generation: u64,
    perf_est_fps: f64,
    perf_container_fps: f64,
    perf_decoder_drops: i64,
    perf_vo_drops: i64,
    perf_last_log: Option<Instant>,
    perf_frames_seen: u64,
}

impl EmbeddedPlayer {
    pub fn new(egui_ctx: &egui::Context) -> Result<Self, String> {
        let lib = mpv_sys::libmpv()?;
        mpv_sys::ensure_c_numeric_locale();

        let handle = unsafe { (lib.create)() };
        if handle.is_null() {
            return Err("mpv_create() returned null".into());
        }

        let set_opt = |k: &str, v: &str| {
            let ck = cstr(k);
            let cv = cstr(v);
            unsafe {
                (lib.set_option_string)(handle, ck.as_ptr(), cv.as_ptr());
            }
        };

        // Core embedded rendering & smooth low-stutter IPTV tuning.
        set_opt("vo", "libmpv");
        #[cfg(target_os = "android")]
        {
            set_opt("hwdec", "mediacodec-copy,auto-copy");
            // The JVM MediaCodec path rejects software-only decoders (including
            // the emulator's c2.goldfish/OMX.google codecs), while the NDK path
            // can open them and also selects hardware decoders on real devices.
        }
        #[cfg(not(target_os = "android"))]
        set_opt("hwdec", "auto-copy");
        set_opt("hwdec-codecs", "all");
        set_opt("vd-lavc-threads", "0");
        set_opt("audio-display", "no");
        set_opt("osd-level", "0");
        set_opt("osc", "no");
        set_opt("input-default-bindings", "no");
        set_opt("input-vo-keyboard", "no");
        set_opt("keep-open", "no");
        set_opt("idle", "yes");
        set_opt("ytdl", "no");
        set_opt("cache", "yes");
        set_opt("demuxer-max-bytes", "64MiB");
        set_opt("demuxer-max-back-bytes", "16MiB");
        set_opt("demuxer-readahead-secs", "20");
        set_opt("network-timeout", "20");
        set_opt("hls-bitrate", "max");
        set_opt("video-sync", "audio");
        set_opt("video-timing-offset", "0");
        #[cfg(target_os = "android")]
        {
            // Weak TV boxes/emulators struggle with high-quality 4K downscaling.
            set_opt("scale", "bilinear");
            set_opt("cscale", "bilinear");
            set_opt("correct-downscaling", "no");
            set_opt("framedrop", "vo");
        }
        set_opt("deinterlace", "auto");
        set_opt("background-color", "#000000");

        let log_level = if cfg!(debug_assertions) || cfg!(target_os = "android") {
            "v"
        } else {
            "info"
        };
        let _ = unsafe { (lib.request_log_messages)(handle, cstr(log_level).as_ptr()) };
        let rc = unsafe { (lib.initialize)(handle) };
        if rc < 0 {
            unsafe { (lib.terminate_destroy)(handle) };
            return Err(format!("mpv_initialize failed: {}", lib.err_msg(rc)));
        }

        let needs_render = Arc::new(AtomicBool::new(false));
        let render_ready = Arc::new(AtomicBool::new(false));
        let mut cb_payload = Box::new(CallbackPayload {
            needs_render: Arc::clone(&needs_render),
            egui_ctx: egui_ctx.clone(),
        });
        let cb_ptr: *mut CallbackPayload = &mut *cb_payload;

        unsafe {
            (lib.set_wakeup_callback)(handle, Some(on_mpv_wakeup), cb_ptr.cast::<c_void>());
        }

        let observe = |id: u64, prop: &str, fmt: c_int| {
            let cp = cstr(prop);
            unsafe {
                (lib.observe_property)(handle, id, cp.as_ptr(), fmt);
            }
        };
        observe(OBS_TIME_POS, "time-pos", MPV_FORMAT_DOUBLE);
        observe(OBS_DURATION, "duration", MPV_FORMAT_DOUBLE);
        observe(OBS_PAUSE, "pause", MPV_FORMAT_FLAG);
        observe(OBS_PAUSED_FOR_CACHE, "paused-for-cache", MPV_FORMAT_FLAG);
        observe(OBS_MUTE, "mute", MPV_FORMAT_FLAG);
        observe(OBS_VOLUME, "volume", MPV_FORMAT_DOUBLE);
        observe(OBS_SPEED, "speed", MPV_FORMAT_DOUBLE);
        observe(OBS_WIDTH, "width", MPV_FORMAT_INT64);
        observe(OBS_HEIGHT, "height", MPV_FORMAT_INT64);
        observe(OBS_AID, "aid", MPV_FORMAT_INT64);
        observe(OBS_SID, "sid", MPV_FORMAT_INT64);
        observe(
            OBS_CACHE_DURATION,
            "demuxer-cache-duration",
            MPV_FORMAT_DOUBLE,
        );
        observe(OBS_EST_FPS, "estimated-vf-fps", MPV_FORMAT_DOUBLE);
        observe(OBS_CONTAINER_FPS, "container-fps", MPV_FORMAT_DOUBLE);
        observe(OBS_DECODER_DROPS, "decoder-frame-drop-count", MPV_FORMAT_INT64);
        observe(OBS_VO_DROPS, "frame-drop-count", MPV_FORMAT_INT64);

        let shared = Arc::new(SharedRender {
            lib: Arc::clone(&lib),
            mpv_handle: handle as usize,
            slot: Mutex::new(RenderSlot {
                render_ctx: None,
                blit: None,
                failed: false,
                init_error: None,
            }),
            needs_render,
            render_ready,
            render_error: Mutex::new(None),
            cb_payload_ptr: cb_ptr as usize,
        });

        Ok(Self {
            lib,
            mpv_handle: handle as usize,
            shared,
            cb_payload: Some(cb_payload),
            pending_load: None,
            state: PlayerState::default(),
            tracks_dirty: false,
            last_load: None,
            show_track_menu: false,
            last_error_log: None,
            recent_error_logs: Vec::new(),
            _proxy: None,
            rotation: None,
            reconnect_at: None,
            stable_since: None,
            attempt_generation: 0,
            perf_est_fps: 0.0,
            perf_container_fps: 0.0,
            perf_decoder_drops: 0,
            perf_vo_drops: 0,
            perf_last_log: None,
            perf_frames_seen: 0,
        })
    }

    pub fn load(&mut self, req: LoadRequest) {
        self.last_load = Some(req.clone());
        self.rotation = req.is_live.then(|| RotationPlan::new(&req.url));
        self.reconnect_at = None;
        self.stable_since = None;
        let mut candidate = req;
        if let Some(plan) = self.rotation.as_ref() {
            candidate.url = plan.current().to_string();
        }
        self.begin_attempt(candidate);
    }

    fn begin_attempt(&mut self, req: LoadRequest) {
        self.state.title = req.title.clone();
        self.state.url = req.url.clone();
        self.state.is_live = req.is_live;
        self.state.mute = req.muted;
        self.state.position = 0.0;
        self.state.duration = 0.0;
        self.state.cache_duration = 0.0;
        self.state.eof = false;
        self.state.loaded = false;
        self.state.loading = true;
        self.state.buffering = true;
        self.state.error = None;
        self.state.status_detail = None;
        self.state.audio_tracks.clear();
        self.state.sub_tracks.clear();
        self.last_error_log = None;
        self.recent_error_logs.clear();

        if self.shared.render_ready.load(Ordering::Acquire) {
            self.issue_load(&req);
        } else {
            // Defer loadfile until the GL render context is created in the first paint callback
            // so mpv never fails VO initialization or falls back to an external window.
            self.pending_load = Some(req);
        }
    }

    pub fn attempt_generation(&self) -> u64 {
        self.attempt_generation
    }

    fn schedule_live_reconnect(&mut self, now: Instant) -> bool {
        let Some(plan) = self.rotation.as_mut() else {
            return false;
        };
        if let Some(since) = self.stable_since.take() {
            if since.elapsed() >= STABLE_PLAYBACK {
                plan.reset_failures();
            }
        }
        let action = plan.record_failure();
        let delay = action.delay;
        let label = format_label(plan.current()).to_ascii_uppercase();
        self.reconnect_at = Some(now + delay);
        self.state.error = None;
        self.state.eof = false;
        self.state.loaded = false;
        self.state.loading = true;
        self.state.buffering = true;
        self.state.status_detail = Some(if action.switched {
            format!("Switching live format to {label} after 5 failed retries…")
        } else {
            format!(
                "Reconnecting {}/{} ({label}) in {}s…",
                action.attempt,
                RECONNECT_ATTEMPTS,
                delay.as_secs().max(1)
            )
        });
        true
    }

    fn issue_load(&mut self, req: &LoadRequest) {
        self.attempt_generation = self.attempt_generation.wrapping_add(1);
        self.reconnect_at = None;
        self._proxy = None;
        self.last_error_log = None;
        self.recent_error_logs.clear();
        let policy = PlaybackPolicy::new(req.allow_local, req.allow_http);
        if let Err(error) = playback_policy::validate_media_url(&req.url, policy) {
            self.fail_load(error);
            return;
        }
        let proxy = match FilteringProxy::start_for(policy) {
            Ok(proxy) => proxy,
            Err(error) => {
                self.fail_load(error);
                return;
            }
        };
        let whitelist = playback_policy::protocol_whitelist_for_url(&req.url, policy);
        let mut lavf_options = vec![("protocol_whitelist", whitelist.to_string())];
        if let Some(proxy) = proxy.as_ref() {
            lavf_options.push(("http_proxy", proxy.url()));
        }
        let proxy_url = proxy.as_ref().map(FilteringProxy::url).unwrap_or_default();
        if let Err(error) = self
            .try_set_prop_string("http-proxy", &proxy_url)
            .and_then(|()| {
                let entries: Vec<(&str, &str)> = lavf_options
                    .iter()
                    .map(|(key, value)| (*key, value.as_str()))
                    .collect();
                self.try_set_prop_string_map("stream-lavf-o", &entries)
            })
        {
            self.fail_load(format!("Could not apply playback network policy: {error}"));
            return;
        }
        self._proxy = proxy;
        let user_agent = req.user_agent.trim();
        self.set_prop_string(
            "user-agent",
            if user_agent.is_empty() {
                DEFAULT_USER_AGENT
            } else {
                user_agent
            },
        );
        self.set_prop_string("referrer", req.referer.trim());
        self.set_mute(req.muted);
        self.set_paused(false);
        self.command_async(&["loadfile", &req.url, "replace"]);
    }

    fn fail_load(&mut self, error: String) {
        self.state.error = Some(error);
        self.state.loading = false;
        self.state.buffering = false;
        self.state.loaded = false;
    }

    fn try_set_prop_string(&self, name: &str, value: &str) -> Result<(), String> {
        let cn = cstr(name);
        let cv = cstr(value);
        let rc = unsafe {
            (self.lib.set_property_string)(
                self.mpv_handle as *mut mpv_handle,
                cn.as_ptr(),
                cv.as_ptr(),
            )
        };
        if rc < 0 {
            Err(format!("{name}: {}", self.lib.err_msg(rc)))
        } else {
            Ok(())
        }
    }

    /// Sets a key/value-list option property. mpv rejects `MPV_FORMAT_STRING`
    /// for these properties with MPV_ERROR_PROPERTY_FORMAT, so pass a
    /// MPV_FORMAT_NODE_MAP instead.
    fn try_set_prop_string_map(&self, name: &str, entries: &[(&str, &str)]) -> Result<(), String> {
        let cn = cstr(name);
        let keys: Vec<_> = entries.iter().map(|(key, _)| cstr(key)).collect();
        let values: Vec<_> = entries.iter().map(|(_, value)| cstr(value)).collect();
        let mut key_ptrs: Vec<*mut c_char> =
            keys.iter().map(|key| key.as_ptr().cast_mut()).collect();
        let mut value_nodes: Vec<mpv_node> = values
            .iter()
            .map(|value| mpv_node {
                u: mpv_node_value {
                    string: value.as_ptr().cast_mut(),
                },
                format: MPV_FORMAT_STRING,
            })
            .collect();
        let mut list = mpv_node_list {
            num: entries.len() as c_int,
            values: value_nodes.as_mut_ptr(),
            keys: key_ptrs.as_mut_ptr(),
        };
        let mut node = mpv_node {
            u: mpv_node_value {
                list: &mut list as *mut mpv_node_list,
            },
            format: MPV_FORMAT_NODE_MAP,
        };
        let rc = unsafe {
            (self.lib.set_property)(
                self.mpv_handle as *mut mpv_handle,
                cn.as_ptr(),
                MPV_FORMAT_NODE,
                &mut node as *mut mpv_node as *mut c_void,
            )
        };
        if rc < 0 {
            Err(format!("{name}: {}", self.lib.err_msg(rc)))
        } else {
            Ok(())
        }
    }

    pub fn retry(&mut self) {
        if let Some(req) = self.last_load.clone() {
            self.load(req);
        }
    }

    pub fn stop_playback(&mut self) {
        self.pending_load = None;
        self.rotation = None;
        self.reconnect_at = None;
        self.stable_since = None;
        self.state.status_detail = None;
        self.state.loading = false;
        self.state.buffering = false;
        self.state.loaded = false;
        self.command_async(&["stop"]);
    }

    pub fn toggle_pause(&mut self) {
        self.set_paused(!self.state.paused);
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.state.paused = paused;
        self.set_prop_flag("pause", paused);
    }

    pub fn toggle_mute(&mut self) {
        self.set_mute(!self.state.mute);
    }

    pub fn set_mute(&mut self, mute: bool) {
        self.state.mute = mute;
        self.set_prop_flag("mute", mute);
    }

    pub fn set_volume(&mut self, vol: f64) {
        let v = vol.clamp(0.0, 100.0);
        self.state.volume = v;
        self.set_prop_double("volume", v);
        if v > 0.0 && self.state.mute {
            self.set_mute(false);
        }
    }

    pub fn set_speed(&mut self, speed: f64) {
        let s = speed.clamp(0.25, 4.0);
        self.state.speed = s;
        self.set_prop_double("speed", s);
    }

    pub fn seek_relative(&mut self, delta_secs: f64) {
        let delta = format!("{delta_secs:.2}");
        self.command_async(&["seek", &delta, "relative"]);
    }

    pub fn seek_absolute(&mut self, pos_secs: f64) {
        let target = format!("{:.2}", pos_secs.max(0.0));
        self.command_async(&["seek", &target, "absolute"]);
    }

    pub fn set_audio_track(&mut self, id: i64) {
        self.state.aid = id;
        self.set_prop_string("aid", &id.to_string());
        self.tracks_dirty = true;
    }

    pub fn set_sub_track(&mut self, id: i64) {
        self.state.sid = id;
        if id <= 0 {
            self.set_prop_string("sid", "no");
        } else {
            self.set_prop_string("sid", &id.to_string());
        }
        self.tracks_dirty = true;
    }

    fn set_prop_string(&self, name: &str, value: &str) {
        let cn = cstr(name);
        let cv = cstr(value);
        unsafe {
            (self.lib.set_property_string)(
                self.mpv_handle as *mut mpv_handle,
                cn.as_ptr(),
                cv.as_ptr(),
            );
        }
    }

    fn set_prop_flag(&self, name: &str, value: bool) {
        let cn = cstr(name);
        let mut flag: c_int = if value { 1 } else { 0 };
        unsafe {
            (self.lib.set_property)(
                self.mpv_handle as *mut mpv_handle,
                cn.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut flag as *mut c_int).cast::<c_void>(),
            );
        }
    }

    fn set_prop_double(&self, name: &str, value: f64) {
        let cn = cstr(name);
        let mut val = value;
        unsafe {
            (self.lib.set_property)(
                self.mpv_handle as *mut mpv_handle,
                cn.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut val as *mut f64).cast::<c_void>(),
            );
        }
    }

    fn get_prop_string(&self, name: &str) -> Option<String> {
        let cn = cstr(name);
        unsafe {
            let p = (self.lib.get_property_string)(self.mpv_handle as *mut mpv_handle, cn.as_ptr());
            if p.is_null() {
                return None;
            }
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.lib.free)(p.cast::<c_void>());
            Some(s)
        }
    }

    fn command_async(&self, args: &[&str]) {
        let cstrings: Vec<CString> = args.iter().map(|s| cstr(s)).collect();
        let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        unsafe {
            (self.lib.command_async)(self.mpv_handle as *mut mpv_handle, 0, ptrs.as_mut_ptr());
        }
    }

    /// Drains queued libmpv events without blocking and dispatches any deferred load.
    pub fn pump_events(&mut self) {
        let now = Instant::now();
        if let Some(at) = self.reconnect_at {
            if now >= at {
                let next = self.rotation.as_ref().and_then(|plan| {
                    let mut req = self.last_load.as_ref()?.clone();
                    let label = format_label(plan.current()).to_ascii_uppercase();
                    req.url = plan.current().to_string();
                    Some((req, label))
                });
                if let Some((req, label)) = next {
                    self.begin_attempt(req);
                    self.state.status_detail = Some(format!("Reconnecting live stream ({label})…"));
                } else {
                    self.reconnect_at = None;
                }
            }
        }
        if self.state.loaded {
            if let Some(since) = self.stable_since {
                if since.elapsed() >= STABLE_PLAYBACK {
                    if let Some(plan) = self.rotation.as_mut() {
                        plan.reset_failures();
                    }
                    self.stable_since = None;
                }
            }
        }
        if let Ok(mut err) = self.shared.render_error.lock() {
            if let Some(msg) = err.take() {
                self.state.error = Some(msg);
                self.state.loading = false;
                self.state.buffering = false;
            }
        }

        if self.pending_load.is_some() && self.shared.render_ready.load(Ordering::Acquire) {
            if let Some(req) = self.pending_load.take() {
                self.issue_load(&req);
            }
        }

        let handle = self.mpv_handle as *mut mpv_handle;
        loop {
            let ev_ptr = unsafe { (self.lib.wait_event)(handle, 0.0) };
            if ev_ptr.is_null() {
                break;
            }
            let ev = unsafe { &*ev_ptr };
            match ev.event_id {
                MPV_EVENT_NONE => break,
                MPV_EVENT_LOG_MESSAGE => {
                    if !ev.data.is_null() {
                        let msg = unsafe { &*(ev.data.cast::<mpv_event_log_message>()) };
                        let level = c_string(msg.level);
                        let text = c_string(msg.text);
                        if !text.is_empty() {
                            let important = matches!(
                                level.as_str(),
                                "info" | "warn" | "error" | "fatal"
                            ) || [
                                "hwdec", "mediacodec", "MediaCodec", "decoder", "Decoder",
                                "JNI", "jni", "surface", "Surface", "native_window", "AVHW",
                                "Failed", "failed", "error", "Error",
                            ]
                            .iter()
                            .any(|needle| text.contains(needle));
                            if important {
                                eprintln!(
                                    "RP_MPV [{level}] {}",
                                    crate::mobile_window::safe_detail(&text)
                                );
                            }
                            if matches!(level.as_str(), "error" | "fatal" | "warn") {
                                let entry = format!("{text} ({level})");
                                if self.recent_error_logs.last() != Some(&entry) {
                                    self.recent_error_logs.push(entry.clone());
                                    if self.recent_error_logs.len() > 6 {
                                        self.recent_error_logs.remove(0);
                                    }
                                }
                                self.last_error_log = Some(entry);
                            }
                        }
                    }
                }
                MPV_EVENT_START_FILE => {
                    self.state.loading = true;
                    self.state.buffering = true;
                    self.state.eof = false;
                    self.state.error = None;
                }
                MPV_EVENT_FILE_LOADED => {
                    self.state.loaded = true;
                    self.state.loading = false;
                    self.state.buffering = false;
                    self.state.error = None;
                    self.state.status_detail = None;
                    self.stable_since = Some(Instant::now());
                    self.tracks_dirty = true;
                    if let Some(hw) = self.get_prop_string("hwdec-current") {
                        self.state.hwdec_current = hw;
                    }
                }
                MPV_EVENT_VIDEO_RECONFIG | MPV_EVENT_PLAYBACK_RESTART => {
                    self.state.loading = false;
                    self.state.buffering = false;
                    self.tracks_dirty = true;
                }
                MPV_EVENT_SEEK => {
                    self.state.buffering = true;
                }
                MPV_EVENT_END_FILE => {
                    self.state.loading = false;
                    self.state.buffering = false;
                    if !ev.data.is_null() {
                        let ef = unsafe { &*(ev.data.cast::<mpv_event_end_file>()) };
                        match ef.reason {
                            MPV_END_FILE_REASON_EOF => {
                                if self.state.is_live
                                    && self.rotation.is_some()
                                    && self.reconnect_at.is_none()
                                {
                                    self.schedule_live_reconnect(Instant::now());
                                } else {
                                    self.state.eof = true;
                                    self.state.loaded = false;
                                }
                            }
                            MPV_END_FILE_REASON_ERROR => {
                                let mut message =
                                    format!("Playback error: {}", self.lib.err_msg(ef.error));
                                let detail = if !self.recent_error_logs.is_empty() {
                                    self.recent_error_logs
                                        .iter()
                                        .map(|entry| crate::mobile_window::safe_detail(entry))
                                        .filter(|entry| !entry.is_empty())
                                        .collect::<Vec<_>>()
                                        .join(" | ")
                                } else {
                                    self.last_error_log
                                        .as_deref()
                                        .map(crate::mobile_window::safe_detail)
                                        .unwrap_or_default()
                                };
                                if !detail.is_empty() {
                                    message.push_str(" — ");
                                    message.push_str(&detail);
                                }
                                if self.state.is_live
                                    && self.rotation.is_some()
                                    && self.reconnect_at.is_none()
                                {
                                    self.schedule_live_reconnect(Instant::now());
                                } else {
                                    self.state.error = Some(message);
                                    self.state.loaded = false;
                                }
                            }
                            MPV_END_FILE_REASON_STOP => {}
                            _ => {}
                        }
                    }
                }
                MPV_EVENT_PROPERTY_CHANGE => {
                    if !ev.data.is_null() {
                        let prop = unsafe { &*(ev.data.cast::<mpv_event_property>()) };
                        self.apply_property_event(ev.reply_userdata, prop);
                    }
                }
                _ => {}
            }
        }

        if self.tracks_dirty {
            self.tracks_dirty = false;
            self.refresh_tracks();
        }
        if self
            .perf_last_log
            .map_or(true, |last| last.elapsed() >= Duration::from_secs(2))
        {
            self.perf_last_log = Some(Instant::now());
            if self.state.loaded || self.state.loading || self.state.buffering {
                let hwdec_current = self
                    .get_prop_string("hwdec-current")
                    .unwrap_or_else(|| self.state.hwdec_current.clone());
                let video_codec = self.get_prop_string("video-codec").unwrap_or_default();
                eprintln!(
                    "RP_PERF est_fps={:.2} container_fps={:.2} hwdec={} codec={} size={}x{} dec_drops={} vo_drops={} loaded={} loading={} buffering={}",
                    self.perf_est_fps,
                    self.perf_container_fps,
                    hwdec_current,
                    video_codec,
                    self.state.video_w,
                    self.state.video_h,
                    self.perf_decoder_drops,
                    self.perf_vo_drops,
                    self.state.loaded,
                    self.state.loading,
                    self.state.buffering,
                );
            }
        }
    }

    fn apply_property_event(&mut self, id: u64, prop: &mpv_event_property) {
        if prop.format == MPV_FORMAT_NONE || prop.data.is_null() {
            return;
        }
        unsafe {
            match id {
                OBS_TIME_POS if prop.format == MPV_FORMAT_DOUBLE => {
                    self.state.position = *(prop.data.cast::<f64>());
                }
                OBS_DURATION if prop.format == MPV_FORMAT_DOUBLE => {
                    self.state.duration = *(prop.data.cast::<f64>());
                    if self.state.duration > 1.0 && self.state.is_live {
                        // Some providers expose VOD durations even without explicit flag.
                    }
                }
                OBS_PAUSE if prop.format == MPV_FORMAT_FLAG => {
                    self.state.paused = *(prop.data.cast::<c_int>()) != 0;
                }
                OBS_PAUSED_FOR_CACHE if prop.format == MPV_FORMAT_FLAG => {
                    self.state.buffering = *(prop.data.cast::<c_int>()) != 0;
                }
                OBS_MUTE if prop.format == MPV_FORMAT_FLAG => {
                    self.state.mute = *(prop.data.cast::<c_int>()) != 0;
                }
                OBS_VOLUME if prop.format == MPV_FORMAT_DOUBLE => {
                    self.state.volume = *(prop.data.cast::<f64>());
                }
                OBS_SPEED if prop.format == MPV_FORMAT_DOUBLE => {
                    self.state.speed = *(prop.data.cast::<f64>());
                }
                OBS_WIDTH if prop.format == MPV_FORMAT_INT64 => {
                    self.state.video_w = *(prop.data.cast::<i64>()) as i32;
                }
                OBS_HEIGHT if prop.format == MPV_FORMAT_INT64 => {
                    self.state.video_h = *(prop.data.cast::<i64>()) as i32;
                }
                OBS_AID if prop.format == MPV_FORMAT_INT64 => {
                    self.state.aid = *(prop.data.cast::<i64>());
                }
                OBS_SID if prop.format == MPV_FORMAT_INT64 => {
                    self.state.sid = *(prop.data.cast::<i64>());
                }
                OBS_CACHE_DURATION if prop.format == MPV_FORMAT_DOUBLE => {
                    self.state.cache_duration = *(prop.data.cast::<f64>());
                }
                OBS_EST_FPS if prop.format == MPV_FORMAT_DOUBLE => {
                    self.perf_est_fps = *(prop.data.cast::<f64>());
                }
                OBS_CONTAINER_FPS if prop.format == MPV_FORMAT_DOUBLE => {
                    self.perf_container_fps = *(prop.data.cast::<f64>());
                }
                OBS_DECODER_DROPS if prop.format == MPV_FORMAT_INT64 => {
                    self.perf_decoder_drops = *(prop.data.cast::<i64>());
                }
                OBS_VO_DROPS if prop.format == MPV_FORMAT_INT64 => {
                    self.perf_vo_drops = *(prop.data.cast::<i64>());
                }
                _ => {}
            }
        }
    }

    fn refresh_tracks(&mut self) {
        let Some(raw) = self.get_prop_string("track-list") else {
            return;
        };
        let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw) else {
            return;
        };
        let mut audio = Vec::new();
        let mut subs = Vec::new();
        for t in arr {
            let kind = t["type"].as_str().unwrap_or("");
            let Some(id) = t["id"].as_i64() else {
                continue;
            };
            let title = t["title"].as_str().unwrap_or("");
            let lang = t["lang"].as_str().unwrap_or("");
            let codec = t["codec"].as_str().unwrap_or("");
            let selected = t["selected"].as_bool().unwrap_or(false);
            let mut parts = Vec::new();
            if !title.is_empty() {
                parts.push(title.to_string());
            }
            if !lang.is_empty() {
                parts.push(lang.to_ascii_uppercase());
            }
            if !codec.is_empty() {
                parts.push(codec.to_ascii_uppercase());
            }
            let label = if parts.is_empty() {
                format!("Track #{id}")
            } else {
                parts.join(" · ")
            };
            let info = TrackInfo {
                id,
                label,
                selected,
            };
            match kind {
                "audio" => audio.push(info),
                "sub" => subs.push(info),
                _ => {}
            }
        }
        self.state.audio_tracks = audio;
        self.state.sub_tracks = subs;
    }

    /// Renders the embedded GL video surface and minimal custom Rust OSD/controls
    /// inside `rect`.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        compact: bool,
        is_fullscreen: bool,
    ) -> PlayerWidgetAction {
        let mut action = PlayerWidgetAction::default();
        if rect.width() < 2.0 || rect.height() < 2.0 {
            return action;
        }

        // Paint black backdrop first.
        ui.painter()
            .rect_filled(rect, Rounding::ZERO, Color32::BLACK);

        // Register OpenGL paint callback for mpv video surface.
        let shared = Arc::clone(&self.shared);
        let cb = egui_glow::CallbackFn::new(move |info, painter| unsafe {
            shared.paint(info, painter.gl());
        });
        ui.painter().add(egui::PaintCallback {
            rect,
            callback: Arc::new(cb),
        });

        let now = ui.input(|i| i.time);
        let id = ui.make_persistent_id(("rust_player_surface", self.mpv_handle));
        let resp = ui.interact(rect, id, Sense::click());

        if self.state.last_interaction < 0.0 {
            self.state.last_interaction = now;
        }
        let pointer_activity = ui.input(|i| {
            i.pointer.delta().length_sq() > 0.5
                || i.pointer.any_pressed()
                || i.pointer.any_released()
        });
        let key_activity = ui.input(|i| {
            i.events
                .iter()
                .any(|event| matches!(event, egui::Event::Key { pressed: true, .. }))
        });
        if pointer_activity || key_activity || resp.clicked() || resp.double_clicked() {
            self.state.last_interaction = now;
        }

        if resp.double_clicked() {
            action.toggle_fullscreen = true;
        } else if resp.clicked() {
            action.clicked_surface = true;
            // On touch devices a tap should wake the controls overlay rather than
            // pausing playback; Pause remains an explicit button in the menu.
            if !compact && !cfg!(target_os = "android") {
                self.toggle_pause();
            }
        }

        // Buffering spinner overlay.
        if self.state.loading || (self.state.buffering && self.state.error.is_none()) {
            let center = rect.center();
            draw_spinner(ui.painter(), center, if compact { 14.0 } else { 20.0 }, now);
            ui.ctx().request_repaint();
            if self.state.loading && !compact {
                ui.painter().text(
                    center + Vec2::new(0.0, 34.0),
                    Align2::CENTER_CENTER,
                    self.state.status_detail.as_deref().unwrap_or("Connecting…"),
                    FontId::proportional(13.0),
                    Color32::from_rgb(220, 220, 220),
                );
            }
        }

        // Error overlay with retry.
        if let Some(err) = self.state.error.clone() {
            ui.painter()
                .rect_filled(rect, Rounding::ZERO, Color32::from_black_alpha(190));
            let box_rect = Rect::from_center_size(
                rect.center(),
                Vec2::new((rect.width() - 32.0).min(420.0), 110.0),
            );
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(box_rect), |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(err)
                            .color(Color32::from_rgb(255, 130, 130))
                            .size(if compact { 11.5 } else { 13.5 }),
                    );
                    ui.add_space(10.0);
                    if ui.button("Retry stream").clicked() {
                        action.retry = true;
                    }
                });
            });
            return action;
        }

        // Compact multi-view badge overlay.
        if compact {
            let top_bar = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 24.0));
            ui.painter()
                .rect_filled(top_bar, Rounding::ZERO, Color32::from_black_alpha(140));
            let label = if self.state.mute { "MUTED" } else { "AUDIO" };
            let color = if self.state.mute {
                Color32::from_rgb(180, 180, 180)
            } else {
                Color32::from_rgb(77, 163, 255)
            };
            ui.painter().text(
                top_bar.right_center() - Vec2::new(8.0, 0.0),
                Align2::RIGHT_CENTER,
                label,
                FontId::monospace(10.0),
                color,
            );
            if self.state.video_w > 0 && self.state.video_h > 0 {
                ui.painter().text(
                    top_bar.left_center() + Vec2::new(8.0, 0.0),
                    Align2::LEFT_CENTER,
                    format!("{}p", self.state.video_h),
                    FontId::monospace(10.0),
                    Color32::from_rgb(210, 210, 210),
                );
            }
            return action;
        }

        // Full custom OSD & controls bar with smooth 5-second fade-out.
        let since = now - self.state.last_interaction;
        let fade_start = CONTROLS_IDLE_SECONDS - CONTROLS_FADE_SECONDS;
        let force_show = self.show_track_menu;
        let alpha_f = if force_show || since < fade_start {
            1.0
        } else if since < CONTROLS_IDLE_SECONDS {
            ui.ctx().request_repaint();
            (1.0 - (since - fade_start) / CONTROLS_FADE_SECONDS) as f32
        } else {
            0.0
        };
        if !force_show && since < CONTROLS_IDLE_SECONDS {
            // Wake up even when paused / no video frames are arriving so the
            // controls reliably hide after the idle timeout.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    (fade_start - since).max(0.0),
                ));
        }

        if alpha_f > 0.02 {
            let alpha = (alpha_f * 255.0).round() as u8;
            // Top title gradient bar
            let top_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 44.0));
            ui.painter().rect_filled(
                top_rect,
                Rounding::ZERO,
                Color32::from_rgba_unmultiplied(0, 0, 0, (alpha_f * 165.0) as u8),
            );
            ui.painter().text(
                top_rect.left_center() + Vec2::new(14.0, 0.0),
                Align2::LEFT_CENTER,
                &self.state.title,
                FontId::proportional(15.0),
                Color32::from_rgba_unmultiplied(240, 240, 240, alpha),
            );
            if self.state.video_w > 0 && self.state.video_h > 0 {
                let meta =
                    if self.state.hwdec_current.is_empty() || self.state.hwdec_current == "no" {
                        format!("{}×{}", self.state.video_w, self.state.video_h)
                    } else {
                        format!(
                            "{}×{} · {}",
                            self.state.video_w,
                            self.state.video_h,
                            self.state.hwdec_current.to_ascii_uppercase()
                        )
                    };
                ui.painter().text(
                    top_rect.right_center() - Vec2::new(14.0, 0.0),
                    Align2::RIGHT_CENTER,
                    meta,
                    FontId::monospace(11.0),
                    Color32::from_rgba_unmultiplied(190, 190, 190, alpha),
                );
            }

            // Bottom transport bar
            let bar_h = 66.0;
            let bar_rect =
                Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - bar_h), rect.max);
            ui.painter().rect_filled(
                bar_rect,
                Rounding::ZERO,
                Color32::from_rgba_unmultiplied(10, 10, 12, (alpha_f * 205.0) as u8),
            );

            // Scrubber bar for VOD / seekable streams
            let inner = bar_rect.shrink2(Vec2::new(14.0, 8.0));
            let has_seek = self.state.duration > 1.0 && !self.state.is_live;
            if has_seek {
                let scrub_rect = Rect::from_min_size(inner.min, Vec2::new(inner.width(), 12.0));
                let s_resp = ui.interact(
                    scrub_rect,
                    ui.make_persistent_id(("scrub", self.mpv_handle)),
                    Sense::click_and_drag(),
                );
                let track_y = scrub_rect.center().y;
                let track_left = scrub_rect.left();
                let track_w = scrub_rect.width().max(1.0);
                ui.painter().line_segment(
                    [
                        Pos2::new(track_left, track_y),
                        Pos2::new(scrub_rect.right(), track_y),
                    ],
                    Stroke::new(4.0_f32, Color32::from_white_alpha((alpha_f * 55.0) as u8)),
                );
                let cache_frac = ((self.state.position + self.state.cache_duration)
                    / self.state.duration)
                    .clamp(0.0, 1.0) as f32;
                ui.painter().line_segment(
                    [
                        Pos2::new(track_left, track_y),
                        Pos2::new(track_left + track_w * cache_frac, track_y),
                    ],
                    Stroke::new(4.0_f32, Color32::from_white_alpha((alpha_f * 100.0) as u8)),
                );
                let frac = (self.state.position / self.state.duration).clamp(0.0, 1.0) as f32;
                let thumb_x = track_left + track_w * frac;
                ui.painter().line_segment(
                    [Pos2::new(track_left, track_y), Pos2::new(thumb_x, track_y)],
                    Stroke::new(4.0_f32, Color32::from_rgb(77, 163, 255)),
                );
                ui.painter().circle_filled(
                    Pos2::new(thumb_x, track_y),
                    if s_resp.hovered() || s_resp.dragged() {
                        6.5
                    } else {
                        5.0
                    },
                    Color32::from_rgb(77, 163, 255),
                );
                if (s_resp.clicked() || s_resp.dragged()) && s_resp.interact_pointer_pos().is_some()
                {
                    let px = s_resp.interact_pointer_pos().unwrap().x;
                    let target =
                        ((px - track_left) / track_w).clamp(0.0, 1.0) as f64 * self.state.duration;
                    self.seek_absolute(target);
                    self.state.last_interaction = now;
                }
            }

            let controls_rect = Rect::from_min_max(
                Pos2::new(
                    inner.left(),
                    inner.top() + if has_seek { 18.0 } else { 12.0 },
                ),
                inner.max,
            );
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(controls_rect), |ui| {
                ui.horizontal_centered(|ui| {
                    let play_lbl = if self.state.paused { "Play" } else { "Pause" };
                    if ui.button(play_lbl).clicked() {
                        self.toggle_pause();
                        self.state.last_interaction = now;
                    }
                    if has_seek {
                        if ui.small_button("-10s").clicked() {
                            self.seek_relative(-10.0);
                            self.state.last_interaction = now;
                        }
                        if ui.small_button("+10s").clicked() {
                            self.seek_relative(10.0);
                            self.state.last_interaction = now;
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} / {}",
                                fmt_time(self.state.position),
                                fmt_time(self.state.duration)
                            ))
                            .monospace()
                            .size(12.0)
                            .color(Color32::from_rgb(220, 220, 220)),
                        );
                    } else {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                        ui.painter().circle_filled(
                            dot_rect.center(),
                            4.0,
                            Color32::from_rgb(239, 68, 68),
                        );
                        ui.label(
                            RichText::new("LIVE")
                                .monospace()
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(240, 240, 240)),
                        );
                    }

                    ui.separator();
                    let mute_lbl = if self.state.mute || self.state.volume <= 0.1 {
                        "Unmute"
                    } else {
                        "Mute"
                    };
                    if ui.button(mute_lbl).clicked() {
                        self.toggle_mute();
                        self.state.last_interaction = now;
                    }
                    let mut vol = self.state.volume as f32;
                    let vol_slider = egui::Slider::new(&mut vol, 0.0..=100.0)
                        .show_value(false)
                        .step_by(1.0);
                    if ui.add_sized([84.0, 18.0], vol_slider).changed() {
                        self.set_volume(vol as f64);
                        self.state.last_interaction = now;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mode_label = if is_fullscreen {
                            "Exit fullscreen"
                        } else {
                            "Fullscreen"
                        };
                        if ui.button(mode_label).clicked() {
                            action.toggle_fullscreen = true;
                            self.state.last_interaction = now;
                        }

                        if has_seek {
                            let speed_lbl =
                                format!("{:.2}x", self.state.speed).replace(".00x", "x");
                            egui::ComboBox::from_id_salt(("speed", self.mpv_handle))
                                .selected_text(speed_lbl)
                                .width(56.0)
                                .show_ui(ui, |ui| {
                                    self.state.last_interaction = now;
                                    for sp in [0.75, 1.0, 1.25, 1.5, 2.0] {
                                        let txt = format!("{sp}x");
                                        if ui
                                            .selectable_label(
                                                (self.state.speed - sp).abs() < 0.01,
                                                txt,
                                            )
                                            .clicked()
                                        {
                                            self.set_speed(sp);
                                        }
                                    }
                                });
                        }

                        if self.state.audio_tracks.len() > 1 {
                            egui::ComboBox::from_id_salt(("audio", self.mpv_handle))
                                .selected_text("Audio")
                                .width(64.0)
                                .show_ui(ui, |ui| {
                                    self.state.last_interaction = now;
                                    let tracks = self.state.audio_tracks.clone();
                                    for t in tracks {
                                        if ui
                                            .selectable_label(
                                                t.selected || t.id == self.state.aid,
                                                t.label,
                                            )
                                            .clicked()
                                        {
                                            self.set_audio_track(t.id);
                                        }
                                    }
                                });
                        }

                        if !self.state.sub_tracks.is_empty() {
                            egui::ComboBox::from_id_salt(("subs", self.mpv_handle))
                                .selected_text("Subs")
                                .width(58.0)
                                .show_ui(ui, |ui| {
                                    self.state.last_interaction = now;
                                    if ui.selectable_label(self.state.sid <= 0, "Off").clicked() {
                                        self.set_sub_track(0);
                                    }
                                    let tracks = self.state.sub_tracks.clone();
                                    for t in tracks {
                                        if ui
                                            .selectable_label(
                                                t.selected || t.id == self.state.sid,
                                                t.label,
                                            )
                                            .clicked()
                                        {
                                            self.set_sub_track(t.id);
                                        }
                                    }
                                });
                        }
                    });
                });
            });
        }

        action
    }
}

impl Drop for EmbeddedPlayer {
    fn drop(&mut self) {
        let (render_ctx, blit) = match self.shared.slot.lock() {
            Ok(mut slot) => {
                slot.failed = true;
                (slot.render_ctx.take(), slot.blit.take())
            }
            Err(_) => (None, None),
        };
        let retired = RetiredPlayer {
            lib: Arc::clone(&self.lib),
            render_ctx,
            blit,
            mpv_handle: self.mpv_handle,
            cb_payload: self.cb_payload.take(),
        };
        if let Ok(mut q) = cleanup_queue().lock() {
            q.push(retired);
        }
    }
}

fn draw_spinner(painter: &egui::Painter, center: Pos2, radius: f32, time: f64) {
    let segs = 12;
    let phase = (time * 3.0) as f32;
    for i in 0..segs {
        let angle = (i as f32 / segs as f32) * std::f32::consts::TAU + phase;
        let p0 = center + Vec2::new(angle.cos(), angle.sin()) * (radius * 0.55);
        let p1 = center + Vec2::new(angle.cos(), angle.sin()) * radius;
        let alpha = ((i as f32 / segs as f32) * 230.0) as u8;
        painter.line_segment(
            [p0, p1],
            Stroke::new(
                2.5_f32,
                Color32::from_rgba_unmultiplied(77, 163, 255, alpha),
            ),
        );
    }
}

pub fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "00:00".into();
    }
    let total = secs.round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn has_pending_cleanup() -> bool {
    cleanup_queue()
        .lock()
        .map(|q| !q.is_empty())
        .unwrap_or(false)
}

/// Schedules a lightweight GL paint callback whenever retired players are waiting
/// to be freed, guaranteeing immediate cleanup even when no video is visible.
pub fn schedule_cleanup_if_needed(ui: &mut egui::Ui) {
    if !has_pending_cleanup() {
        return;
    }
    let rect = Rect::from_min_size(ui.clip_rect().min, Vec2::new(1.0, 1.0));
    let cb = egui_glow::CallbackFn::new(move |_info, painter| {
        flush_pending_cleanup(painter.gl(), false);
    });
    ui.painter().add(egui::PaintCallback {
        rect,
        callback: Arc::new(cb),
    });
    ui.ctx().request_repaint();
}

/// Checks whether libmpv can be dynamically loaded on this machine right now.
pub fn availability() -> Result<String, String> {
    mpv_sys::libmpv().map(|lib| {
        let (maj, min) = lib.api_version();
        format!("libmpv {maj}.{min} ({})", lib.loaded_from)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_timestamps_cleanly() {
        assert_eq!(fmt_time(0.0), "00:00");
        assert_eq!(fmt_time(-5.0), "00:00");
        assert_eq!(fmt_time(65.0), "01:05");
        assert_eq!(fmt_time(3661.0), "1:01:01");
    }

    #[test]
    fn track_list_defaults_empty() {
        let st = PlayerState::default();
        assert!(st.audio_tracks.is_empty());
        assert!(st.sub_tracks.is_empty());
        assert_eq!(st.volume, 100.0);
    }

    #[test]
    fn live_formats_rotate_after_five_failures() {
        assert_eq!(
            format_candidates("http://provider/live/u/p/123.m3u8?token=x"),
            vec![
                "http://provider/live/u/p/123.m3u8?token=x",
                "http://provider/live/u/p/123.ts?token=x",
                "http://provider/live/u/p/123.flv?token=x",
            ]
        );
        let mut plan = RotationPlan::new("http://provider/live/u/p/123.m3u8?token=x");
        for attempt in 1..RECONNECT_ATTEMPTS {
            let action = plan.record_failure();
            assert_eq!(action.attempt, attempt);
            assert!(!action.switched);
            assert_eq!(plan.current(), "http://provider/live/u/p/123.m3u8?token=x");
        }
        let action = plan.record_failure();
        assert_eq!(action.attempt, RECONNECT_ATTEMPTS);
        assert!(action.switched);
        assert_eq!(plan.current(), "http://provider/live/u/p/123.ts?token=x");
    }

    #[test]
    fn reconnect_backoff_is_bounded() {
        assert_eq!(
            (1..=5).map(reconnect_backoff).collect::<Vec<_>>(),
            vec![
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::from_secs(4),
                Duration::from_secs(8),
                Duration::from_secs(8),
            ]
        );
    }
}
