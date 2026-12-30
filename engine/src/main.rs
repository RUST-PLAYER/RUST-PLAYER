#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

//! `rustplay` — the Rust Player playback process.
//!
//! Usage:
//!   rustplay [--wid <handle>] [--user-agent <ua>] [--referrer <ref>]
//!            [--title <t>] [--mute] [--volume <0..100>] <URL>
//!
//! Embedded options may also use `--name=value` form.
//!
//! Commands arrive as mpv-style JSON lines on stdin; events are JSON lines on
//! stdout. stdin EOF terminates the process once playback is idle.

#[cfg(not(target_os = "android"))]
use rustplay_engine as engine;
#[cfg(not(target_os = "android"))]
use rustplay_engine::proto::{parse_line, Command};
#[cfg(not(target_os = "android"))]
use rustplay_engine::Args;
#[cfg(not(target_os = "android"))]
use rustplay_engine::StreamOptions;
#[cfg(not(target_os = "android"))]
use std::io::BufRead;
#[cfg(not(target_os = "android"))]
use std::sync::mpsc;

#[cfg(target_os = "windows")]
#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(period: u32) -> u32;
}

#[cfg(not(target_os = "android"))]
fn options(args: &Args) -> StreamOptions {
    StreamOptions {
        user_agent: args.user_agent.clone(),
        referer: args.referrer.clone(),
        network_timeout: std::time::Duration::from_secs(20),
        policy: playback_policy::PlaybackPolicy::new(args.allow_local, args.allow_http),
    }
}

#[cfg(not(target_os = "android"))]
fn emit(line: &str) {
    println!("{line}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

/// Reads stdin, forwarding parsed commands until EOF.
#[cfg(not(target_os = "android"))]
fn spawn_stdin_thread(tx: mpsc::Sender<Option<Command>>) {
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(line) => {
                    if line.trim().is_empty() {
                        continue;
                    }
                    match parse_line(&line) {
                        Some(cmd) => {
                            if tx.send(Some(cmd)).is_err() {
                                return;
                            }
                        }
                        None => tracing::warn!("ignored unrecognised command"),
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(None);
    });
}

#[cfg(not(target_os = "android"))]
fn run_embedded(args: Args) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let wid = args.wid.ok_or("embedded mode requires --wid")?;
        let sink: Box<dyn engine::VideoSink> = Box::new(
            engine::video_desktop::RawSink::new(wid)
                .map_err(|e| format!("embedded surface: {e}"))?,
        );
        let mut player = engine::core::Player::new(sink, options(&args));
        if let Some(url) = &args.url {
            player.load(url);
            if args.muted {
                player.set_muted(true);
            }
            if let Some(v) = args.volume {
                player.set_volume(v);
            }
        }

        let (tx, rx) = mpsc::channel::<Option<Command>>();
        spawn_stdin_thread(tx);
        let mut stdin_open = true;

        loop {
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    Some(cmd) => {
                        for event in player.apply(cmd) {
                            emit(&event.to_json());
                        }
                    }
                    None => stdin_open = false,
                }
            }
            for event in player.poll() {
                emit(&event.to_json());
            }
            if !stdin_open
                && matches!(
                    player.state(),
                    engine::core::PlaybackState::Idle | engine::core::PlaybackState::Ended
                )
            {
                return Ok(());
            }
            let wait = player
                .next_wakeup_in()
                .map(|remaining| remaining.min(std::time::Duration::from_millis(4)))
                .unwrap_or(std::time::Duration::from_millis(4));
            if wait.is_zero() {
                std::thread::yield_now();
            } else {
                std::thread::sleep(wait);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = args;
        Err("embedded mode is only supported on Windows".into())
    }
}

#[cfg(not(target_os = "android"))]
fn run_standalone(args: Args) -> Result<(), String> {
    let event_loop = winit::event_loop::EventLoop::<
        engine::video_desktop::standalone_support::UserMsg,
    >::with_user_event()
    .build()
    .map_err(|e| format!("event loop: {e}"))?;

    // Bridge stdin into the event loop via the proxy.
    let proxy = event_loop.create_proxy();
    let (tx, rx) = mpsc::channel::<Option<Command>>();
    spawn_stdin_thread(tx);
    std::thread::spawn(move || {
        while let Ok(msg) = rx.recv() {
            let msg = match msg {
                Some(cmd) => {
                    engine::video_desktop::standalone_support::UserMsg::Command(Box::new(cmd))
                }
                None => engine::video_desktop::standalone_support::UserMsg::StdinClosed,
            };
            if proxy.send_event(msg).is_err() {
                return;
            }
        }
    });

    let stdin_open = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let mut app = engine::video_desktop::standalone_support::App {
        args: args.clone(),
        stdin_open: stdin_open.clone(),
        player: None,
        pending_commands: Vec::new(),
    };
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop failed: {e}"))
}

fn main() {
    playback_policy::clear_proxy_environment();
    // The playback loop sleeps until the next video frame is due; ask Windows
    // for 1 ms timer resolution so frames are not quantised to the default
    // 15.6 ms scheduler tick.
    #[cfg(target_os = "windows")]
    unsafe {
        timeBeginPeriod(1);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        // stdout is the JSON-lines IPC protocol; diagnostics belong on stderr.
        .with_writer(std::io::stderr)
        .init();

    let args = rustplay_engine::parse_args_from(std::env::args().skip(1));
    #[cfg(target_os = "android")]
    let result = {
        let _ = args;
        Err::<(), String>("standalone window mode is not available on Android".into())
    };
    #[cfg(not(target_os = "android"))]
    let result = if args.wid.is_some() {
        run_embedded(args)
    } else {
        run_standalone(args)
    };
    if let Err(err) = result {
        eprintln!("rustplay: {err}");
        std::process::exit(1);
    }
}
