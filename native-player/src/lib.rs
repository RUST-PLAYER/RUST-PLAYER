pub mod gl_loader;
pub mod mobile_window;
pub mod mpv_sys;
pub mod player;

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    playback_policy::clear_proxy_environment();
    use jni::{
        objects::{GlobalRef, JObject, JString, JValue},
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

    fn report_status(vm: &JavaVM, activity: &GlobalRef, session: &str, status: &str, detail: &str) {
        let Ok(mut env) = vm.attach_current_thread() else {
            return;
        };
        let result = env.with_local_frame(8, |env| -> jni::errors::Result<()> {
            let session = env.new_string(session)?;
            let status = env.new_string(status)?;
            let detail = env.new_string(detail)?;
            env.call_method(
                activity.as_obj(),
                "reportStatus",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
                &[
                    JValue::Object(&session),
                    JValue::Object(&status),
                    JValue::Object(&detail),
                ],
            )?;
            Ok(())
        });
        if result.is_err() && env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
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

    let Ok(vm) = (unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }) else {
        return;
    };

    let (request, session, activity_global) = {
        let Ok(mut env) = vm.attach_current_thread() else {
            return;
        };
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let Ok(activity_global) = env.new_global_ref(&activity) else {
            return;
        };

        let intent = env
            .call_method(&activity, "getIntent", "()Landroid/content/Intent;", &[])
            .ok()
            .and_then(|value| value.l().ok());
        let (request, session) = match intent {
            Some(intent) => {
                let session =
                    string_extra(&mut env, &intent, "rust_player.session").unwrap_or_default();
                let request = string_extra(&mut env, &intent, "rust_player.url").map(|url| {
                    player::LoadRequest {
                        url,
                        title: string_extra(&mut env, &intent, "rust_player.title")
                            .unwrap_or_default(),
                        user_agent: string_extra(&mut env, &intent, "rust_player.user_agent")
                            .unwrap_or_default(),
                        referer: string_extra(&mut env, &intent, "rust_player.referer")
                            .unwrap_or_default(),
                        muted: bool_extra(&mut env, &intent, "rust_player.muted"),
                        is_live: bool_extra(&mut env, &intent, "rust_player.is_live"),
                        allow_local: bool_extra(&mut env, &intent, "rust_player.allow_local"),
                        allow_http: bool_extra(&mut env, &intent, "rust_player.allow_http"),
                    }
                });
                drop(intent);
                (request, session)
            }
            None => (None, String::new()),
        };
        let _ = env.delete_local_ref(activity);
        (request, session, activity_global)
    };

    if request.is_none() {
        report_status(
            &vm,
            &activity_global,
            &session,
            "error",
            "No stream URL provided",
        );
        if let Ok(mut env) = vm.attach_current_thread() {
            let _ = env.call_method(activity_global.as_obj(), "finish", "()V", &[]);
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
        }
        return;
    }

    let session_for_report = session.clone();
    let reporter: mobile_window::StatusReporter = Box::new(move |status, detail| {
        report_status(&vm, &activity_global, &session_for_report, status, detail);
    });

    let options = eframe::NativeOptions {
        event_loop_builder: Some(Box::new(move |builder| {
            builder.with_android_app(app);
        })),
        ..Default::default()
    };
    let request = request.expect("request checked above");
    let _ = eframe::run_native(
        "Rust Player",
        options,
        Box::new(move |_| {
            Ok(Box::new(mobile_window::MobileMpvWindow::new(
                request, reporter,
            )))
        }),
    );
}
