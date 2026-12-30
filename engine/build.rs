fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    // The 32-bit Windows engine statically links FFmpeg. `ffmpeg-sys-next` adds
    // the FFmpeg archives from FFMPEG_DIR, but its prebuilt-library path does
    // not add the Windows system libraries those archives depend on.
    if std::env::var("CARGO_FEATURE_FFMPEG_STATIC").is_ok()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
    {
        for lib in [
            "secur32", "crypt32", "ncrypt", "ws2_32", "bcrypt", "user32", "ole32", "advapi32",
            "shell32",
        ] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
}
