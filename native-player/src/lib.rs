pub mod models;
pub mod providers;
pub mod storage;
pub mod ui;

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: android_activity::AndroidApp) {
    let options = eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Rust Player",
        options,
        Box::new(|cc| Ok(Box::new(ui::RustPlayerApp::new(cc)))),
    );
}
