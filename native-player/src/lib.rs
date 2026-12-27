pub mod gl_loader;
pub mod models;
pub mod mpv_sys;
pub mod player;
pub mod providers;
pub mod storage;
pub mod ui;

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;

    let options = eframe::NativeOptions {
        event_loop_builder: Some(Box::new(move |builder| {
            builder.with_android_app(app);
        })),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Rust Player",
        options,
        Box::new(|cc| Ok(Box::new(ui::RustPlayerApp::new(cc)))),
    );
}
