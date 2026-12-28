use crate::player::{EmbeddedPlayer, LoadRequest};
use eframe::egui;

pub struct MobileMpvWindow {
    request: Option<LoadRequest>,
    player: Option<EmbeddedPlayer>,
    error: Option<String>,
}

impl MobileMpvWindow {
    pub fn new(request: LoadRequest) -> Self {
        Self {
            request: Some(request),
            player: None,
            error: None,
        }
    }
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
                }
                Err(error) => self.error = Some(error),
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(egui::Color32::BLACK))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                if let Some(player) = self.player.as_mut() {
                    player.show(ui, rect, false, true);
                } else if let Some(error) = self.error.as_deref() {
                    ui.centered_and_justified(|ui| {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                    });
                }
            });
    }
}
