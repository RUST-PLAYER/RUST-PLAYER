//! Dynamic C ABI loader for libmpv (client API + OpenGL render API).
//!
//! Loading libmpv at runtime means zero build-time C library linking on Windows,
//! macOS, Linux, Android, and Fire TV, and the app still launches cleanly with a
//! clear error if libmpv has not been bundled yet.

#![allow(non_camel_case_types, dead_code)]

use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

#[repr(C)]
pub struct mpv_handle {
    _private: [u8; 0],
}

#[repr(C)]
pub struct mpv_render_context {
    _private: [u8; 0],
}

// mpv_format (client.h)
pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_OSD_STRING: c_int = 2;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;
pub const MPV_FORMAT_NODE: c_int = 6;
pub const MPV_FORMAT_NODE_ARRAY: c_int = 7;
pub const MPV_FORMAT_NODE_MAP: c_int = 8;

// mpv_event_id (client.h)
pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_LOG_MESSAGE: c_int = 2;
pub const MPV_EVENT_START_FILE: c_int = 6;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_AUDIO_RECONFIG: c_int = 18;
pub const MPV_EVENT_SEEK: c_int = 20;
pub const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

// mpv_end_file_reason (client.h)
pub const MPV_END_FILE_REASON_EOF: c_int = 0;
pub const MPV_END_FILE_REASON_STOP: c_int = 2;
pub const MPV_END_FILE_REASON_QUIT: c_int = 3;
pub const MPV_END_FILE_REASON_ERROR: c_int = 4;
pub const MPV_END_FILE_REASON_REDIRECT: c_int = 5;

// mpv_render_param_type (render.h)
pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
pub const MPV_RENDER_PARAM_ADVANCED_CONTROL: c_int = 10;
pub const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const MPV_RENDER_PARAM_RENDERER: c_int = 23;

// mpv_render_update_flag (render.h)
pub const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

pub const MPV_RENDER_API_TYPE_OPENGL: &[u8] = b"opengl\0";

#[repr(C)]
#[derive(Clone, Copy)]
pub union mpv_node_value {
    pub string: *mut c_char,
    pub flag: c_int,
    pub int64: i64,
    pub double_: f64,
    pub list: *mut mpv_node_list,
    pub ba: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct mpv_node {
    pub u: mpv_node_value,
    pub format: c_int,
}

#[repr(C)]
pub struct mpv_node_list {
    pub num: c_int,
    pub values: *mut mpv_node,
    pub keys: *mut *mut c_char,
}

#[repr(C)]
pub struct mpv_event_property {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_event_log_message {
    pub prefix: *const c_char,
    pub level: *const c_char,
    pub text: *const c_char,
    pub log_level: c_int,
}

#[repr(C)]
pub struct mpv_event_end_file {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

#[repr(C)]
pub struct mpv_event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_render_param {
    pub type_: c_int,
    pub data: *mut c_void,
}

pub type mpv_get_proc_address_fn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void>;

#[repr(C)]
pub struct mpv_opengl_init_params {
    pub get_proc_address: mpv_get_proc_address_fn,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct mpv_opengl_fbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

pub type mpv_render_update_fn = Option<unsafe extern "C" fn(cb_ctx: *mut c_void)>;
pub type mpv_wakeup_fn = Option<unsafe extern "C" fn(cb_ctx: *mut c_void)>;

pub struct MpvLib {
    _lib: Library,
    pub loaded_from: String,
    pub create: unsafe extern "C" fn() -> *mut mpv_handle,
    pub initialize: unsafe extern "C" fn(*mut mpv_handle) -> c_int,
    pub terminate_destroy: unsafe extern "C" fn(*mut mpv_handle),
    pub set_option_string:
        unsafe extern "C" fn(*mut mpv_handle, *const c_char, *const c_char) -> c_int,
    pub set_property_string:
        unsafe extern "C" fn(*mut mpv_handle, *const c_char, *const c_char) -> c_int,
    pub set_property:
        unsafe extern "C" fn(*mut mpv_handle, *const c_char, c_int, *mut c_void) -> c_int,
    pub get_property:
        unsafe extern "C" fn(*mut mpv_handle, *const c_char, c_int, *mut c_void) -> c_int,
    pub get_property_string: unsafe extern "C" fn(*mut mpv_handle, *const c_char) -> *mut c_char,
    pub observe_property: unsafe extern "C" fn(*mut mpv_handle, u64, *const c_char, c_int) -> c_int,
    pub request_log_messages: unsafe extern "C" fn(*mut mpv_handle, *const c_char) -> c_int,
    pub command: unsafe extern "C" fn(*mut mpv_handle, *mut *const c_char) -> c_int,
    pub command_async: unsafe extern "C" fn(*mut mpv_handle, u64, *mut *const c_char) -> c_int,
    pub wait_event: unsafe extern "C" fn(*mut mpv_handle, f64) -> *mut mpv_event,
    pub set_wakeup_callback: unsafe extern "C" fn(*mut mpv_handle, mpv_wakeup_fn, *mut c_void),
    pub free: unsafe extern "C" fn(*mut c_void),
    pub error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    pub client_api_version: unsafe extern "C" fn() -> u64,
    pub render_context_create: unsafe extern "C" fn(
        *mut *mut mpv_render_context,
        *mut mpv_handle,
        *mut mpv_render_param,
    ) -> c_int,
    pub render_context_set_update_callback:
        unsafe extern "C" fn(*mut mpv_render_context, mpv_render_update_fn, *mut c_void),
    pub render_context_update: unsafe extern "C" fn(*mut mpv_render_context) -> u64,
    pub render_context_render:
        unsafe extern "C" fn(*mut mpv_render_context, *mut mpv_render_param) -> c_int,
    pub render_context_report_swap: unsafe extern "C" fn(*mut mpv_render_context),
    pub render_context_free: unsafe extern "C" fn(*mut mpv_render_context),
}

// Library and raw C function pointers are safe to share across threads;
// per-handle threading rules are enforced by EmbeddedPlayer.
unsafe impl Send for MpvLib {}
unsafe impl Sync for MpvLib {}

impl MpvLib {
    /// Returns a human-readable error message from libmpv for `code`.
    pub fn err_msg(&self, code: c_int) -> String {
        unsafe {
            let p = (self.error_string)(code);
            if p.is_null() {
                format!("mpv error {code}")
            } else {
                format!("{} ({code})", CStr::from_ptr(p).to_string_lossy())
            }
        }
    }

    pub fn api_version(&self) -> (u64, u64) {
        let v = unsafe { (self.client_api_version)() };
        (v >> 16, v & 0xffff)
    }
}

/// Forces `LC_NUMERIC` to `"C"` before `mpv_create()` because desktop toolkits may
/// call `setlocale("")` and mpv requires C decimal formatting.
pub fn ensure_c_numeric_locale() {
    extern "C" {
        fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    }
    #[cfg(target_os = "linux")]
    const LC_NUMERIC: c_int = 1;
    #[cfg(not(target_os = "linux"))]
    const LC_NUMERIC: c_int = 4;
    unsafe {
        setlocale(LC_NUMERIC, b"C\0".as_ptr().cast::<c_char>());
    }
}

fn candidate_paths() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(env_path) = std::env::var("RUST_PLAYER_LIBMPV") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }

    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            dirs.push(dir.to_path_buf());
            dirs.push(dir.join("resources"));
            dirs.push(dir.join("lib"));
            #[cfg(target_os = "macos")]
            {
                // .app/Contents/MacOS/../Frameworks
                if let Some(contents) = dir.parent() {
                    dirs.push(contents.join("Frameworks"));
                    dirs.push(contents.join("Resources"));
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    let names = ["libmpv-2.dll", "mpv-2.dll", "libmpv-1.dll", "mpv-1.dll"];
    #[cfg(target_os = "macos")]
    let names = ["libmpv.2.dylib", "libmpv.dylib", "libmpv.1.dylib"];
    #[cfg(target_os = "android")]
    let names = ["libmpv.so", "libmpv.so.2", "libmpv.so.1"];
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    let names = ["libmpv.so.2", "libmpv.so.1", "libmpv.so"];

    for d in dirs {
        for n in names {
            out.push(d.join(n).to_string_lossy().into_owned());
        }
    }

    #[cfg(target_os = "windows")]
    {
        for p in [
            r"C:\Program Files\mpv\libmpv-2.dll",
            r"C:\Program Files\mpv.net\libmpv-2.dll",
        ] {
            out.push(p.to_string());
        }
    }
    #[cfg(target_os = "macos")]
    {
        for p in [
            "/opt/homebrew/lib/libmpv.2.dylib",
            "/opt/homebrew/lib/libmpv.dylib",
            "/usr/local/lib/libmpv.2.dylib",
            "/usr/local/lib/libmpv.dylib",
        ] {
            out.push(p.to_string());
        }
    }

    for n in names {
        out.push(n.to_string());
    }
    out
}

unsafe fn load_sym<T: Copy>(lib: &Library, name: &[u8]) -> Result<T, String> {
    let sym = lib
        .get::<T>(name)
        .map_err(|e| format!("missing symbol {}: {e}", String::from_utf8_lossy(name)))?;
    Ok(*sym)
}

unsafe fn load_from(path: &str) -> Result<Arc<MpvLib>, String> {
    let lib = Library::new(path).map_err(|e| format!("{path}: {e}"))?;
    let loaded = MpvLib {
        create: load_sym(&lib, b"mpv_create\0")?,
        initialize: load_sym(&lib, b"mpv_initialize\0")?,
        terminate_destroy: load_sym(&lib, b"mpv_terminate_destroy\0")?,
        set_option_string: load_sym(&lib, b"mpv_set_option_string\0")?,
        set_property_string: load_sym(&lib, b"mpv_set_property_string\0")?,
        set_property: load_sym(&lib, b"mpv_set_property\0")?,
        get_property: load_sym(&lib, b"mpv_get_property\0")?,
        get_property_string: load_sym(&lib, b"mpv_get_property_string\0")?,
        observe_property: load_sym(&lib, b"mpv_observe_property\0")?,
        request_log_messages: load_sym(&lib, b"mpv_request_log_messages\0")?,
        command: load_sym(&lib, b"mpv_command\0")?,
        command_async: load_sym(&lib, b"mpv_command_async\0")?,
        wait_event: load_sym(&lib, b"mpv_wait_event\0")?,
        set_wakeup_callback: load_sym(&lib, b"mpv_set_wakeup_callback\0")?,
        free: load_sym(&lib, b"mpv_free\0")?,
        error_string: load_sym(&lib, b"mpv_error_string\0")?,
        client_api_version: load_sym(&lib, b"mpv_client_api_version\0")?,
        render_context_create: load_sym(&lib, b"mpv_render_context_create\0")?,
        render_context_set_update_callback: load_sym(
            &lib,
            b"mpv_render_context_set_update_callback\0",
        )?,
        render_context_update: load_sym(&lib, b"mpv_render_context_update\0")?,
        render_context_render: load_sym(&lib, b"mpv_render_context_render\0")?,
        render_context_report_swap: load_sym(&lib, b"mpv_render_context_report_swap\0")?,
        render_context_free: load_sym(&lib, b"mpv_render_context_free\0")?,
        _lib: lib,
        loaded_from: path.to_string(),
    };
    Ok(Arc::new(loaded))
}

/// Loads libmpv once per process and caches the result.
pub fn libmpv() -> Result<Arc<MpvLib>, String> {
    static LIB: OnceLock<Result<Arc<MpvLib>, String>> = OnceLock::new();
    LIB.get_or_init(|| {
        let mut last_err = String::from("no candidates tried");
        for path in candidate_paths() {
            match unsafe { load_from(&path) } {
                Ok(lib) => return Ok(lib),
                Err(e) => last_err = e,
            }
        }
        Err(format!(
            "Could not load libmpv (place libmpv next to the executable or install mpv). Last error: {last_err}"
        ))
    })
    .clone()
}

pub fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structs_have_expected_alignment_and_sizes() {
        assert_eq!(
            std::mem::size_of::<mpv_render_param>(),
            std::mem::size_of::<usize>() * 2
        );
        assert_eq!(std::mem::size_of::<mpv_opengl_fbo>(), 16);
        assert!(std::mem::size_of::<mpv_event>() >= 24);
    }

    #[test]
    fn cstr_strips_interior_nuls() {
        let s = cstr("abc\0def");
        assert_eq!(s.to_str().unwrap(), "abcdef");
    }
}
