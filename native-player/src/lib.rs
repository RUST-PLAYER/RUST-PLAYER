pub mod gl_loader;
pub mod mobile_window;
pub mod mpv_sys;
pub mod player;

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use jni::{
        objects::{JObject, JString, JValue},
        JavaVM,
    };
    use winit::platform::android::EventLoopBuilderExtAndroid;

    fn string_extra(env: &mut jni::JNIEnv<'_>, intent: &JObject<'_>, key: &str) -> Option<String> {
        let key = env.new_string(key).ok()?;
        let value = env
            .call_method(
                intent,
                "getStringExtra",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&key)],
            )
            .ok()?
            .l()
            .ok()?;
        if value.is_null() {
            return None;
        }
        env.get_string(&JString::from(value)).ok().map(Into::into)
    }

    fn bool_extra(env: &mut jni::JNIEnv<'_>, intent: &JObject<'_>, key: &str) -> bool {
        let Ok(key) = env.new_string(key) else {
            return false;
        };
        env.call_method(
            intent,
            "getBooleanExtra",
            "(Ljava/lang/String;Z)Z",
            &[JValue::Object(&key), JValue::Bool(0)],
        )
        .ok()
        .and_then(|value| value.z().ok())
        .unwrap_or(false)
    }

    // Must happen before mpv starts. The library handle is intentionally kept.
    unsafe {
        type SetJavaVm = unsafe extern "C" fn(*mut std::ffi::c_void, *mut std::ffi::c_void) -> i32;
        if let Ok(avcodec) = libloading::Library::new("libavcodec.so") {
            if let Ok(set_vm) = avcodec.get::<SetJavaVm>(b"av_jni_set_java_vm\0") {
                set_vm(app.vm_as_ptr().cast(), std::ptr::null_mut());
            }
            std::mem::forget(avcodec);
        }
    }

    let request = (|| {
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.ok()?;
        let mut env = vm.attach_current_thread().ok()?;
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let intent = env
            .call_method(&activity, "getIntent", "()Landroid/content/Intent;", &[])
            .ok()?
            .l()
            .ok()?;
        let url = string_extra(&mut env, &intent, "rust_player.url")?;
        Some(player::LoadRequest {
            url,
            title: string_extra(&mut env, &intent, "rust_player.title").unwrap_or_default(),
            user_agent: string_extra(&mut env, &intent, "rust_player.user_agent")
                .unwrap_or_default(),
            referer: string_extra(&mut env, &intent, "rust_player.referer").unwrap_or_default(),
            muted: bool_extra(&mut env, &intent, "rust_player.muted"),
            is_live: bool_extra(&mut env, &intent, "rust_player.is_live"),
        })
    })();

    let options = eframe::NativeOptions {
        event_loop_builder: Some(Box::new(move |builder| {
            builder.with_android_app(app);
        })),
        ..Default::default()
    };
    let _ = if let Some(request) = request {
        eframe::run_native(
            "Rust Player",
            options,
            Box::new(move |_| Ok(Box::new(mobile_window::MobileMpvWindow::new(request)))),
        )
    } else {
        eframe::run_native(
            "Rust Player",
            options,
            Box::new(|_| {
                Err(Box::<dyn std::error::Error + Send + Sync>::from(
                    "No stream URL provided",
                ))
            }),
        )
    };
}
