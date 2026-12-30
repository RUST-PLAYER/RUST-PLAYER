use crate::player::{EmbeddedPlayer, LoadRequest, PlayerState};
use eframe::egui;
use std::time::{Duration, Instant};

pub type StatusReporter = Box<dyn Fn(&str, &str) + Send>;
pub type FullscreenSetter = Box<dyn Fn(bool) + Send>;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

pub struct MobileMpvWindow {
    request: Option<LoadRequest>,
    player: Option<EmbeddedPlayer>,
    error: Option<String>,
    reporter: StatusReporter,
    set_fullscreen: FullscreenSetter,
    fullscreen: bool,
    last_status: String,
    last_detail: String,
    loading_since: Option<Instant>,
    loading_attempt: u64,
}

impl MobileMpvWindow {
    pub fn new(
        request: LoadRequest,
        reporter: StatusReporter,
        set_fullscreen: FullscreenSetter,
        fullscreen: bool,
    ) -> Self {
        Self {
            request: Some(request),
            player: None,
            error: None,
            reporter,
            set_fullscreen,
            fullscreen,
            last_status: String::new(),
            last_detail: String::new(),
            loading_since: None,
            loading_attempt: 0,
        }
    }

    fn report(&mut self, status: &str, detail: &str) {
        let detail = safe_detail(detail);
        if self.last_status == status && self.last_detail == detail {
            return;
        }
        self.last_status = status.to_string();
        self.last_detail = detail.clone();
        (self.reporter)(status, &detail);
    }
}

fn derive_status(state: &PlayerState) -> (&'static str, String) {
    if let Some(error) = state.error.as_deref() {
        return ("error", error.to_string());
    }
    if state.loaded {
        return ("playing", String::new());
    }
    if state.loading || state.buffering {
        return (
            "loading",
            state
                .status_detail
                .clone()
                .unwrap_or_else(|| "Connecting to stream".to_string()),
        );
    }
    if state.eof {
        return ("error", "Stream ended".to_string());
    }
    ("starting", String::new())
}

/// Keeps potentially sensitive stream URLs and tokens out of status payloads.
pub fn safe_detail(raw: &str) -> String {
    let mut out = String::new();
    for (index, token) in raw.split_whitespace().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        if token.contains("://")
            || token.to_ascii_lowercase().contains("token=")
            || token.to_ascii_lowercase().contains("password=")
        {
            out.push_str("[redacted]");
        } else {
            out.extend(token.chars().filter(|ch| !ch.is_control()));
        }
        if out.chars().count() >= 240 {
            break;
        }
    }
    out.chars()
        .filter(|ch| !ch.is_control())
        .take(240)
        .collect()
}

impl eframe::App for MobileMpvWindow {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.player.is_none() && self.error.is_none() {
            match EmbeddedPlayer::new(ctx) {
                Ok(mut player) => {
                    if let Some(request) = self.request.take() {
                        player.load(request);
                    }
                    self.player = Some(player);
                    self.loading_since = Some(Instant::now());
                    self.report("loading", "Connecting to stream");
                }
                Err(error) => {
                    self.error = Some(error.clone());
                    self.report("error", &error);
                }
            }
        }

        let mut status_update: Option<(&'static str, String)> = None;
        let mut repaint = false;
        if let Some(player) = self.player.as_mut() {
            player.pump_events();
            if player.attempt_generation() != self.loading_attempt {
                self.loading_attempt = player.attempt_generation();
                self.loading_since = Some(Instant::now());
            }

            if player.state.error.is_some() || player.state.loaded {
                self.loading_since = None;
            } else if player.state.eof {
                player.state.error = Some("Stream ended. Tap Retry to reconnect.".to_string());
                self.loading_since = None;
            } else {
                if self.loading_since.is_none() {
                    self.loading_since = Some(Instant::now());
                }
                if self
                    .loading_since
                    .is_some_and(|started| started.elapsed() >= STARTUP_TIMEOUT)
                {
                    player.stop_playback();
                    player.state.error = Some(
                        "Stream did not start within 30 seconds. Check the channel or tap Retry."
                            .to_string(),
                    );
                    player.state.loading = false;
                    player.state.buffering = false;
                    player.state.loaded = false;
                    self.loading_since = None;
                    repaint = true;
                }
            }

            status_update = Some(derive_status(&player.state));
        } else if let Some(error) = self.error.as_deref() {
            status_update = Some(("error", error.to_string()));
        }

        if repaint {
            ctx.request_repaint();
        }
        if let Some((status, detail)) = status_update {
            self.report(status, &detail);
        }

        let mut action = crate::player::PlayerWidgetAction::default();
        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(egui::Color32::BLACK))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                if let Some(player) = self.player.as_mut() {
                    action = player.show(ui, rect, false, self.fullscreen);
                } else if let Some(error) = self.error.as_deref() {
                    ui.centered_and_justified(|ui| {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                    });
                }
            });

        if action.retry {
            if let Some(player) = self.player.as_mut() {
                player.retry();
                self.loading_since = Some(Instant::now());
                self.report("loading", "Connecting to stream");
                ctx.request_repaint();
            }
        }
        if action.toggle_fullscreen {
            self.fullscreen = !self.fullscreen;
            (self.set_fullscreen)(self.fullscreen);
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_loading_then_playing_then_errors_truthfully() {
        let mut state = PlayerState::default();
        state.loading = true;
        assert_eq!(derive_status(&state).0, "loading");

        state.loading = false;
        state.loaded = true;
        assert_eq!(derive_status(&state).0, "playing");

        state.loaded = false;
        state.error = Some("Playback error: failed".to_string());
        let (status, detail) = derive_status(&state);
        assert_eq!(status, "error");
        assert_eq!(detail, "Playback error: failed");
    }

    #[test]
    fn status_detail_redacts_stream_credentials() {
        let detail = safe_detail("failed https://user:pass@example.test/live.ts?token=secret");
        assert_eq!(detail, "failed [redacted]");
        assert!(!detail.contains("secret"));
        assert!(!detail.contains("pass"));
    }
}
