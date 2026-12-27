use std::ffi::{c_char, c_void};

/// Resolves OpenGL / OpenGL ES function pointers for libmpv's OpenGL render API
/// across Windows, macOS, Linux (EGL/Wayland + GLX/X11), and Android / Fire TV.
///
/// # Safety
/// Must be called with a valid, current OpenGL / OpenGL ES context on the calling thread,
/// and `name` must be a valid NUL-terminated C string.
pub unsafe extern "C" fn mpv_get_proc_address(
    _ctx: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    if name.is_null() {
        return std::ptr::null_mut();
    }
    platform_get_proc_address(name)
}

#[cfg(target_os = "windows")]
unsafe fn platform_get_proc_address(name: *const c_char) -> *mut c_void {
    use std::sync::OnceLock;

    extern "system" {
        fn GetModuleHandleA(module_name: *const c_char) -> *mut c_void;
        fn LoadLibraryA(module_name: *const c_char) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> *mut c_void;
    }

    #[link(name = "opengl32")]
    extern "system" {
        fn wglGetProcAddress(proc_name: *const c_char) -> *mut c_void;
    }

    static OPENGL32: OnceLock<usize> = OnceLock::new();

    // wglGetProcAddress returns extension functions; sentinel values 0, 1, 2, 3, -1
    // indicate that the symbol is not available through WGL (e.g. GL 1.1 core functions).
    let p = wglGetProcAddress(name);
    let addr = p as usize;
    if addr != 0 && addr != 1 && addr != 2 && addr != 3 && addr != usize::MAX {
        return p;
    }

    let handle = *OPENGL32.get_or_init(|| {
        let dll = b"opengl32.dll\0".as_ptr().cast::<c_char>();
        let mut h = GetModuleHandleA(dll);
        if h.is_null() {
            h = LoadLibraryA(dll);
        }
        h as usize
    });

    if handle == 0 {
        return std::ptr::null_mut();
    }
    GetProcAddress(handle as *mut c_void, name)
}

#[cfg(target_os = "macos")]
unsafe fn platform_get_proc_address(name: *const c_char) -> *mut c_void {
    use std::ffi::CStr;
    use std::sync::OnceLock;

    static GL_LIB: OnceLock<Option<libloading::Library>> = OnceLock::new();
    let lib = GL_LIB.get_or_init(|| {
        libloading::Library::new("/System/Library/Frameworks/OpenGL.framework/OpenGL").ok()
    });
    let Some(lib) = lib.as_ref() else {
        return std::ptr::null_mut();
    };
    let Ok(sym) = lib.get::<*mut c_void>(CStr::from_ptr(name).to_bytes_with_nul()) else {
        return std::ptr::null_mut();
    };
    *sym.into_raw()
}

#[cfg(target_os = "android")]
unsafe fn platform_get_proc_address(name: *const c_char) -> *mut c_void {
    use std::ffi::CStr;
    use std::sync::OnceLock;

    type EglGetProc = unsafe extern "C" fn(*const c_char) -> *mut c_void;

    static EGL_GET_PROC: OnceLock<Option<EglGetProc>> = OnceLock::new();
    static GLES_LIBS: OnceLock<Vec<libloading::Library>> = OnceLock::new();

    if let Some(f) = *EGL_GET_PROC.get_or_init(|| {
        let lib = libloading::Library::new("libEGL.so").ok()?;
        let sym = lib.get::<EglGetProc>(b"eglGetProcAddress\0").ok()?;
        let func = *sym;
        // Keep libEGL loaded for the process lifetime so the fn pointer stays valid.
        std::mem::forget(lib);
        Some(func)
    }) {
        let p = f(name);
        if !p.is_null() {
            return p;
        }
    }

    let libs = GLES_LIBS.get_or_init(|| {
        let mut out = Vec::new();
        for candidate in ["libGLESv3.so", "libGLESv2.so"] {
            if let Ok(lib) = libloading::Library::new(candidate) {
                out.push(lib);
            }
        }
        out
    });
    let bytes = CStr::from_ptr(name).to_bytes_with_nul();
    for lib in libs {
        if let Ok(sym) = lib.get::<unsafe extern "C" fn()>(bytes) {
            return *sym as *mut c_void;
        }
    }
    std::ptr::null_mut()
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
unsafe fn platform_get_proc_address(name: *const c_char) -> *mut c_void {
    use std::sync::OnceLock;

    type GetProc = unsafe extern "C" fn(*const c_char) -> *mut c_void;

    static EGL_GET_PROC: OnceLock<Option<GetProc>> = OnceLock::new();
    static GLX_GET_PROC: OnceLock<Option<GetProc>> = OnceLock::new();

    // Prefer EGL (works on both Wayland and X11 EGL stacks, avoids libepoxy/glvnd pitfalls).
    if let Some(f) = *EGL_GET_PROC.get_or_init(|| {
        for candidate in ["libEGL.so.1", "libEGL.so"] {
            if let Ok(lib) = libloading::Library::new(candidate) {
                if let Ok(sym) = lib.get::<GetProc>(b"eglGetProcAddress\0") {
                    let func = *sym;
                    std::mem::forget(lib);
                    return Some(func);
                }
            }
        }
        None
    }) {
        let p = f(name);
        if !p.is_null() {
            return p;
        }
    }

    // Fallback to GLX for legacy X11 / NVIDIA drivers.
    if let Some(f) = *GLX_GET_PROC.get_or_init(|| {
        for candidate in ["libGL.so.1", "libGL.so"] {
            if let Ok(lib) = libloading::Library::new(candidate) {
                if let Ok(sym) = lib.get::<GetProc>(b"glXGetProcAddressARB\0") {
                    let func = *sym;
                    std::mem::forget(lib);
                    return Some(func);
                }
            }
        }
        None
    }) {
        return f(name);
    }

    std::ptr::null_mut()
}

#[cfg(not(any(target_os = "windows", unix)))]
unsafe fn platform_get_proc_address(_name: *const c_char) -> *mut c_void {
    std::ptr::null_mut()
}
