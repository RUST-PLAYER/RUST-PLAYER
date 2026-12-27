use crate::models::{Category, EpgEntry, LiveFormat, LoginType, Playlist, Screen, StreamItem, Tab};
use crate::player::{self, EmbeddedPlayer, LoadRequest};
use crate::providers;
use crate::storage::{self, SavedState};
use eframe::egui::{self, Color32, RichText, Rounding, Stroke, Vec2};
use std::sync::mpsc::{self, Receiver};

const BG: Color32 = Color32::from_rgb(10, 10, 10);
const PANEL: Color32 = Color32::from_rgb(17, 17, 17);
const LINE: Color32 = Color32::from_rgb(41, 41, 41);
const TEXT: Color32 = Color32::from_rgb(237, 237, 237);
const DIM: Color32 = Color32::from_rgb(160, 160, 160);
const ACC: Color32 = Color32::from_rgb(77, 163, 255);
const ERR: Color32 = Color32::from_rgb(255, 120, 120);

type CatalogData = (Vec<Category>, Vec<StreamItem>);

enum BgResult {
    Connected {
        playlist: Playlist,
        live: CatalogData,
        vod: CatalogData,
        series: CatalogData,
        message: String,
    },
    ConnectError(String),
    Epg {
        stream_id: String,
        entries: Vec<EpgEntry>,
    },
}

pub struct RustPlayerApp {
    screen: Screen,
    saved: SavedState,
    active: Option<Playlist>,
    status: String,
    engine_status: Result<String, String>,
    connecting: bool,
    bg_rx: Option<Receiver<BgResult>>,
    epg_rx: Option<Receiver<BgResult>>,
    // Add playlist form
    form_type: LoginType,
    form_name: String,
    form_url: String,
    form_user: String,
    form_pass: String,
    form_mac: String,
    form_guide: String,
    // Cached catalogs
    live_data: CatalogData,
    vod_data: CatalogData,
    series_data: CatalogData,
    selected_cat: String,
    search: String,
    now_playing: Option<StreamItem>,
    now_playing_tab: Tab,
    epg_entries: Vec<EpgEntry>,
    // Embedded single-view player
    main_player: Option<EmbeddedPlayer>,
    // Embedded in-app Multi-view (2 or 4 simultaneous libmpv surfaces)
    multi_open: bool,
    multi_count: usize,
    multi_active: usize,
    multi_audio: usize,
    multi_items: [Option<StreamItem>; 4],
    multi_players: [Option<EmbeddedPlayer>; 4],
    fullscreen: bool,
    fullscreen_multi_slot: Option<usize>,
    // Parental lock
    pin_unlocked: bool,
    pin_input: String,
    pin_pending_cat: Option<String>,
}

impl RustPlayerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG;
        visuals.window_fill = PANEL;
        visuals.extreme_bg_color = PANEL;
        visuals.widgets.noninteractive.bg_fill = BG;
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        visuals.widgets.inactive.bg_fill = PANEL;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACC);
        visuals.widgets.active.bg_fill = ACC;
        visuals.selection.bg_fill = Color32::from_rgb(23, 40, 58);
        visuals.selection.stroke = Stroke::new(1.0_f32, ACC);
        cc.egui_ctx.set_visuals(visuals);

        let saved = storage::load();
        let engine_status = player::availability();
        let status = match &engine_status {
            Ok(info) => {
                if saved.playlists.is_empty() {
                    format!("Add a playlist to start watching ({info}, zero WebView).")
                } else {
                    format!("{} saved playlist(s) loaded · {info}", saved.playlists.len())
                }
            }
            Err(_) => "libmpv not found yet — bundle libmpv next to the app for embedded playback."
                .into(),
        };

        Self {
            screen: Screen::Playlists,
            saved,
            active: None,
            status,
            engine_status,
            connecting: false,
            bg_rx: None,
            epg_rx: None,
            form_type: LoginType::Xtream,
            form_name: String::new(),
            form_url: String::new(),
            form_user: String::new(),
            form_pass: String::new(),
            form_mac: String::new(),
            form_guide: String::new(),
            live_data: (Vec::new(), Vec::new()),
            vod_data: (Vec::new(), Vec::new()),
            series_data: (Vec::new(), Vec::new()),
            selected_cat: "all".into(),
            search: String::new(),
            now_playing: None,
            now_playing_tab: Tab::Live,
            epg_entries: Vec::new(),
            main_player: None,
            multi_open: false,
            multi_count: 2,
            multi_active: 0,
            multi_audio: 0,
            multi_items: [None, None, None, None],
            multi_players: [None, None, None, None],
            fullscreen: false,
            fullscreen_multi_slot: None,
            pin_unlocked: false,
            pin_input: String::new(),
            pin_pending_cat: None,
        }
    }

    fn persist(&self) {
        storage::save(&self.saved);
    }

    fn add_history(&mut self, tab: Tab, id: &str) {
        let hist = match tab {
            Tab::Live => &mut self.saved.history_live,
            Tab::Vod => &mut self.saved.history_vod,
            Tab::Series => &mut self.saved.history_series,
        };
        hist.retain(|x| x != id);
        hist.insert(0, id.to_string());
        hist.truncate(40);
        self.persist();
    }

    fn connect(&mut self, ctx: &egui::Context, p: Playlist) {
        self.connecting = true;
        self.status = format!("Connecting to {}…", p.name);
        let (tx, rx) = mpsc::channel();
        self.bg_rx = Some(rx);
        let ctx_clone = ctx.clone();

        std::thread::spawn(move || {
            let result = match p.login_type {
                LoginType::M3uUrl => providers::normalize_url(&p.url)
                    .and_then(|u| providers::http_client()?.get(u).send().map_err(|e| e.to_string()))
                    .and_then(|r| r.text().map_err(|e| e.to_string()))
                    .map(|text| {
                        let parsed = providers::parse_m3u(&text);
                        let msg = format!(
                            "Connected · {} live, {} movies, {} series",
                            parsed.live.1.len(),
                            parsed.vod.1.len(),
                            parsed.series.1.len()
                        );
                        BgResult::Connected {
                            playlist: p,
                            live: parsed.live,
                            vod: parsed.vod,
                            series: parsed.series,
                            message: msg,
                        }
                    })
                    .unwrap_or_else(|e| BgResult::ConnectError(format!("M3U error: {e}"))),
                LoginType::Stalker => providers::fetch_stalker_channels(&p)
                    .map(|live| {
                        let msg = format!("Connected (Stalker) · {} channels", live.1.len());
                        BgResult::Connected {
                            playlist: p,
                            live,
                            vod: (Vec::new(), Vec::new()),
                            series: (Vec::new(), Vec::new()),
                            message: msg,
                        }
                    })
                    .unwrap_or_else(|e| BgResult::ConnectError(format!("Stalker error: {e}"))),
                LoginType::Xtream => match providers::xtream_api(&p, "") {
                    Ok(info) => {
                        if info["user_info"]["auth"].as_i64() == Some(0) {
                            BgResult::ConnectError("Invalid username or password.".into())
                        } else {
                            let live = providers::fetch_xtream_tab(&p, Tab::Live).unwrap_or_default();
                            let vod = providers::fetch_xtream_tab(&p, Tab::Vod).unwrap_or_default();
                            let series =
                                providers::fetch_xtream_tab(&p, Tab::Series).unwrap_or_default();
                            let msg = format!(
                                "Connected · {} live, {} movies, {} series",
                                live.1.len(),
                                vod.1.len(),
                                series.1.len()
                            );
                            BgResult::Connected {
                                playlist: p,
                                live,
                                vod,
                                series,
                                message: msg,
                            }
                        }
                    }
                    Err(e) => BgResult::ConnectError(format!("Login failed: {e}")),
                },
            };
            let _ = tx.send(result);
            ctx_clone.request_repaint();
        });
    }

    fn poll_background(&mut self) {
        if let Some(rx) = &self.bg_rx {
            if let Ok(res) = rx.try_recv() {
                self.bg_rx = None;
                self.connecting = false;
                match res {
                    BgResult::Connected {
                        playlist,
                        live,
                        vod,
                        series,
                        message,
                    } => {
                        self.live_data = live;
                        self.vod_data = vod;
                        self.series_data = series;
                        self.active = Some(playlist);
                        self.selected_cat = "all".into();
                        self.pin_unlocked = false;
                        self.screen = Screen::Home;
                        self.status = message;
                    }
                    BgResult::ConnectError(msg) => {
                        self.status = msg;
                    }
                    BgResult::Epg { .. } => {}
                }
            }
        }

        if let Some(rx) = &self.epg_rx {
            if let Ok(BgResult::Epg { stream_id, entries }) = rx.try_recv() {
                self.epg_rx = None;
                if self.now_playing.as_ref().map(|x| x.id.as_str()) == Some(stream_id.as_str()) {
                    self.epg_entries = entries;
                }
            }
        }
    }

    fn fetch_epg_async(&mut self, ctx: &egui::Context, p: Playlist, stream_id: String) {
        let (tx, rx) = mpsc::channel();
        self.epg_rx = Some(rx);
        let ctx_clone = ctx.clone();
        std::thread::spawn(move || {
            let entries = providers::fetch_xtream_epg(&p, &stream_id);
            let _ = tx.send(BgResult::Epg { stream_id, entries });
            ctx_clone.request_repaint();
        });
    }

    fn current_tab_data(&self, tab: Tab) -> &CatalogData {
        match tab {
            Tab::Live => &self.live_data,
            Tab::Vod => &self.vod_data,
            Tab::Series => &self.series_data,
        }
    }

    fn current_history(&self, tab: Tab) -> &[String] {
        match tab {
            Tab::Live => &self.saved.history_live,
            Tab::Vod => &self.saved.history_vod,
            Tab::Series => &self.saved.history_series,
        }
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, on: bool) {
        self.fullscreen = on;
        if !on {
            self.fullscreen_multi_slot = None;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
    }

    fn stop_main_player(&mut self) {
        self.main_player = None;
    }

    fn close_multi(&mut self) {
        self.multi_open = false;
        self.fullscreen_multi_slot = None;
        for i in 0..4 {
            self.multi_players[i] = None;
            self.multi_items[i] = None;
        }
    }

    fn set_multi_audio(&mut self, slot: usize) {
        self.multi_audio = slot;
        for i in 0..4 {
            if let Some(p) = self.multi_players[i].as_mut() {
                p.set_mute(i != slot);
            }
        }
    }

    fn load_into_multi_slot(&mut self, ctx: &egui::Context, slot: usize, item: StreamItem) {
        let Some(playlist) = self.active.clone() else {
            return;
        };
        let url = match providers::build_stream_url(
            &playlist,
            Tab::Live,
            &item,
            self.saved.settings.live_format,
        ) {
            Ok(u) => u,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        if self.multi_players[slot].is_none() {
            match EmbeddedPlayer::new(ctx) {
                Ok(p) => self.multi_players[slot] = Some(p),
                Err(e) => {
                    self.status = e;
                    return;
                }
            }
        }
        if let Some(player) = self.multi_players[slot].as_mut() {
            player.load(LoadRequest {
                url,
                title: item.name.clone(),
                user_agent: self.saved.settings.user_agent.clone(),
                referer: self.saved.settings.referer.clone(),
                muted: slot != self.multi_audio,
                is_live: true,
            });
        }
        self.multi_items[slot] = Some(item.clone());
        self.multi_active = slot;
        self.status = format!("Multi-view slot {} · {}", slot + 1, item.name);
    }

    fn play_item(&mut self, ctx: &egui::Context, tab: Tab, item: &StreamItem) {
        if self.multi_open && tab == Tab::Live {
            let slot = self.multi_active;
            self.load_into_multi_slot(ctx, slot, item.clone());
            self.multi_active = (slot + 1) % self.multi_count;
            return;
        }

        self.now_playing = Some(item.clone());
        self.now_playing_tab = tab;
        self.add_history(tab, &item.id);
        self.epg_entries.clear();

        let Some(playlist) = self.active.clone() else {
            return;
        };
        if tab == Tab::Live && playlist.login_type == LoginType::Xtream {
            self.fetch_epg_async(ctx, playlist.clone(), item.id.clone());
        }

        let url = match providers::build_stream_url(
            &playlist,
            tab,
            item,
            self.saved.settings.live_format,
        ) {
            Ok(u) => u,
            Err(e) => {
                self.status = e;
                return;
            }
        };

        if self.main_player.is_none() {
            match EmbeddedPlayer::new(ctx) {
                Ok(p) => self.main_player = Some(p),
                Err(e) => {
                    self.status = e;
                    return;
                }
            }
        }
        if let Some(player) = self.main_player.as_mut() {
            player.load(LoadRequest {
                url,
                title: item.name.clone(),
                user_agent: self.saved.settings.user_agent.clone(),
                referer: self.saved.settings.referer.clone(),
                muted: false,
                is_live: tab == Tab::Live,
            });
            player.state.last_interaction = ctx.input(|i| i.time);
        }
        self.status = format!("Playing · {}", item.name);
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if esc {
            if self.fullscreen {
                self.set_fullscreen(ctx, false);
                return;
            }
            if self.multi_open {
                self.close_multi();
                return;
            }
            if matches!(self.screen, Screen::Browse(_) | Screen::Settings) {
                self.stop_main_player();
                self.screen = Screen::Home;
                return;
            }
        }

        let toggle_fs = ctx.input(|i| i.key_pressed(egui::Key::F));
        if toggle_fs && (self.main_player.is_some() || self.multi_open) {
            self.set_fullscreen(ctx, !self.fullscreen);
        }

        let target = if self.multi_open {
            let idx = self.fullscreen_multi_slot.unwrap_or(self.multi_audio);
            self.multi_players[idx].as_mut()
        } else {
            self.main_player.as_mut()
        };

        if let Some(p) = target {
            if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
                p.toggle_pause();
            } else if ctx.input(|i| i.key_pressed(egui::Key::M)) {
                p.toggle_mute();
            } else if !p.state.is_live && ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                p.seek_relative(10.0);
            } else if !p.state.is_live && ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                p.seek_relative(-10.0);
            }
        }
    }

    fn render_playlists(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(36.0);
            ui.label(RichText::new("Rust Player").size(38.0).strong().color(TEXT));
            ui.label(
                RichText::new("Pure Rust embedded player (egui + libmpv) · zero WebView")
                    .size(13.0)
                    .color(DIM),
            );
            ui.add_space(20.0);

            egui::Frame::none()
                .fill(PANEL)
                .stroke(Stroke::new(1.0_f32, LINE))
                .inner_margin(22.0)
                .rounding(Rounding::same(10.0))
                .show(ui, |ui| {
                    ui.set_max_width(460.0);
                    ui.heading("Add playlist");
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.form_type, LoginType::Xtream, "Xtream Codes");
                        ui.selectable_value(&mut self.form_type, LoginType::M3uUrl, "M3U / M3U8");
                        ui.selectable_value(&mut self.form_type, LoginType::Stalker, "Stalker (MAC)");
                    });
                    ui.add_space(10.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.form_name)
                            .desired_width(f32::INFINITY)
                            .hint_text("Playlist name"),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.form_url)
                            .desired_width(f32::INFINITY)
                            .hint_text(match self.form_type {
                                LoginType::M3uUrl => "https://example.com/playlist.m3u8",
                                LoginType::Stalker => "http://example.com/c/",
                                LoginType::Xtream => "http://example.com:8080",
                            }),
                    );
                    match self.form_type {
                        LoginType::Xtream => {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form_user)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("Username"),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form_pass)
                                    .password(true)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("Password"),
                            );
                        }
                        LoginType::M3uUrl => {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form_guide)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("XMLTV guide URL (optional)"),
                            );
                        }
                        LoginType::Stalker => {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form_mac)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("MAC address (00:1A:79:XX:XX:XX)"),
                            );
                        }
                    }
                    ui.add_space(12.0);
                    let btn_label = if self.connecting {
                        "Connecting…"
                    } else {
                        "Save and connect"
                    };
                    if ui
                        .add_enabled(
                            !self.connecting,
                            egui::Button::new(RichText::new(btn_label).color(Color32::BLACK))
                                .fill(ACC)
                                .min_size(Vec2::new(160.0, 32.0)),
                        )
                        .clicked()
                    {
                        let p = Playlist {
                            name: if self.form_name.trim().is_empty() {
                                self.form_url.trim().to_string()
                            } else {
                                self.form_name.trim().to_string()
                            },
                            login_type: self.form_type.clone(),
                            url: self.form_url.trim().to_string(),
                            user: self.form_user.trim().to_string(),
                            pass: self.form_pass.clone(),
                            mac: self.form_mac.trim().to_string(),
                            guide_url: self.form_guide.trim().to_string(),
                        };
                        self.saved.playlists.insert(0, p.clone());
                        self.persist();
                        self.connect(ctx, p);
                    }
                });

            ui.add_space(14.0);
            let status_color = if self.engine_status.is_err() { ERR } else { DIM };
            ui.label(RichText::new(&self.status).color(status_color));

            if !self.saved.playlists.is_empty() {
                ui.add_space(18.0);
                ui.label(RichText::new("Saved playlists").color(ACC).strong());
                ui.add_space(6.0);
                let saved = self.saved.playlists.clone();
                let mut remove_idx = None;
                let mut connect_p = None;
                for (i, p) in saved.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let tag = match p.login_type {
                            LoginType::Xtream => "Xtream",
                            LoginType::M3uUrl => "M3U",
                            LoginType::Stalker => "Stalker",
                        };
                        if ui
                            .add_enabled(
                                !self.connecting,
                                egui::Button::new(
                                    RichText::new(format!("{} ({tag})", p.name)).color(TEXT),
                                ),
                            )
                            .clicked()
                        {
                            connect_p = Some(p.clone());
                        }
                        if ui.small_button("Remove").clicked() {
                            remove_idx = Some(i);
                        }
                    });
                }
                if let Some(p) = connect_p {
                    self.connect(ctx, p);
                }
                if let Some(i) = remove_idx {
                    self.saved.playlists.remove(i);
                    self.persist();
                }
            }
        });
    }

    fn render_home(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(56.0);
            ui.label(RichText::new("Rust Player").size(42.0).strong().color(TEXT));
            if let Some(a) = &self.active {
                ui.label(RichText::new(&a.name).size(15.0).color(ACC));
            }
            ui.add_space(34.0);
            for (label, target) in [
                ("Live TV", Screen::Browse(Tab::Live)),
                ("Movies", Screen::Browse(Tab::Vod)),
                ("Series", Screen::Browse(Tab::Series)),
            ] {
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).size(30.0).color(TEXT))
                            .min_size(Vec2::new(260.0, 56.0)),
                    )
                    .clicked()
                {
                    self.selected_cat = "all".into();
                    self.search.clear();
                    self.screen = target;
                }
                ui.add_space(10.0);
            }
            ui.add_space(28.0);
            ui.horizontal(|ui| {
                if ui.button("Playlists").clicked() {
                    self.stop_main_player();
                    self.close_multi();
                    self.screen = Screen::Playlists;
                }
                if ui.button("Settings").clicked() {
                    self.screen = Screen::Settings;
                }
            });
            ui.add_space(18.0);
            ui.label(RichText::new(&self.status).size(12.0).color(DIM));
        });
    }

    fn render_multi_grid(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if let Some(slot) = self.fullscreen_multi_slot {
            let rect = ui.available_rect_before_wrap();
            let mut exit_fs = false;
            if let Some(player) = self.multi_players[slot].as_mut() {
                let action = player.show(ui, rect, false, true);
                exit_fs = action.toggle_fullscreen;
                if action.retry {
                    player.retry();
                }
            }
            if exit_fs {
                self.set_fullscreen(ctx, false);
            }
            return;
        }

        let count = self.multi_count;
        let cols = 2usize;
        let rows = if count <= 2 { 1usize } else { 2usize };
        let avail = ui.available_size();
        let gap = 8.0;
        let tile_w = ((avail.x - gap) / cols as f32).max(80.0);
        let tile_h = ((avail.y - gap * (rows.saturating_sub(1) as f32)) / rows as f32).max(120.0);
        let footer_h = 32.0;

        let mut select_slot = None;
        let mut audio_slot = None;
        let mut remove_slot = None;
        let mut fs_slot = None;
        let mut retry_slot = None;

        for r in 0..rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(gap);
                for c in 0..cols {
                    let i = r * cols + c;
                    if i >= count {
                        continue;
                    }
                    let is_active = self.multi_active == i;
                    let border = if is_active { ACC } else { LINE };
                    egui::Frame::none()
                        .fill(PANEL)
                        .stroke(Stroke::new(if is_active { 1.5_f32 } else { 1.0_f32 }, border))
                        .rounding(Rounding::same(4.0))
                        .show(ui, |ui| {
                            ui.set_width(tile_w);
                            ui.set_height(tile_h);
                            let video_h = (tile_h - footer_h).max(60.0);
                            let (v_rect, resp) = ui.allocate_exact_size(
                                Vec2::new(tile_w, video_h),
                                egui::Sense::click(),
                            );
                            if let Some(player) = self.multi_players[i].as_mut() {
                                let act = player.show(ui, v_rect, true, false);
                                if act.clicked_surface {
                                    select_slot = Some(i);
                                    audio_slot = Some(i);
                                }
                                if act.toggle_fullscreen {
                                    fs_slot = Some(i);
                                }
                                if act.retry {
                                    retry_slot = Some(i);
                                }
                            } else {
                                ui.painter().rect_filled(v_rect, Rounding::ZERO, Color32::BLACK);
                                ui.painter().text(
                                    v_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    format!("View {} · click a channel", i + 1),
                                    egui::FontId::proportional(13.0),
                                    DIM,
                                );
                                if resp.clicked() {
                                    select_slot = Some(i);
                                }
                            }

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);
                                let title = self.multi_items[i]
                                    .as_ref()
                                    .map(|x| x.name.as_str())
                                    .unwrap_or("Empty");
                                ui.label(
                                    RichText::new(title)
                                        .size(11.5)
                                        .color(if is_active { ACC } else { TEXT }),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("X").clicked() {
                                            remove_slot = Some(i);
                                        }
                                        if self.multi_players[i].is_some()
                                            && ui.small_button("Full").clicked()
                                        {
                                            fs_slot = Some(i);
                                        }
                                        let aud_lbl = if self.multi_audio == i {
                                            "Audio on"
                                        } else {
                                            "Listen"
                                        };
                                        if ui.small_button(aud_lbl).clicked() {
                                            audio_slot = Some(i);
                                        }
                                    },
                                );
                            });
                        });
                }
            });
            if r + 1 < rows {
                ui.add_space(gap);
            }
        }

        if let Some(i) = select_slot {
            self.multi_active = i;
        }
        if let Some(i) = audio_slot {
            self.set_multi_audio(i);
        }
        if let Some(i) = remove_slot {
            self.multi_players[i] = None;
            self.multi_items[i] = None;
            self.multi_active = i;
        }
        if let Some(i) = retry_slot {
            if let Some(p) = self.multi_players[i].as_mut() {
                p.retry();
            }
        }
        if let Some(i) = fs_slot {
            self.set_multi_audio(i);
            self.fullscreen_multi_slot = Some(i);
            self.set_fullscreen(ctx, true);
        }
    }

    fn render_browse(&mut self, ctx: &egui::Context, tab: Tab) {
        if self.fullscreen {
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(Color32::BLACK))
                .show(ctx, |ui| {
                    if self.multi_open {
                        self.render_multi_grid(ctx, ui);
                    } else if self.main_player.is_some() {
                        let rect = ui.available_rect_before_wrap();
                        let mut exit_fs = false;
                        if let Some(player) = self.main_player.as_mut() {
                            let act = player.show(ui, rect, false, true);
                            exit_fs = act.toggle_fullscreen;
                            if act.retry {
                                player.retry();
                            }
                        }
                        if exit_fs {
                            self.set_fullscreen(ctx, false);
                        }
                    }
                    player::schedule_cleanup_if_needed(ui);
                });
            return;
        }

        egui::TopBottomPanel::top("browse_header")
            .frame(egui::Frame::none().fill(PANEL).inner_margin(10.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Home").clicked() {
                        self.stop_main_player();
                        self.close_multi();
                        self.screen = Screen::Home;
                    }
                    ui.separator();
                    for (label, t) in [
                        ("Live TV", Tab::Live),
                        ("Movies", Tab::Vod),
                        ("Series", Tab::Series),
                    ] {
                        let txt = RichText::new(label).color(if tab == t { ACC } else { TEXT });
                        if ui.selectable_label(tab == t, txt).clicked() {
                            self.selected_cat = "all".into();
                            if t != Tab::Live && self.multi_open {
                                self.close_multi();
                            }
                            self.screen = Screen::Browse(t);
                        }
                    }
                    if tab == Tab::Live {
                        ui.separator();
                        let mv_lbl = if self.multi_open {
                            "Exit Multi-view"
                        } else {
                            "Multi-view"
                        };
                        if ui.button(mv_lbl).clicked() {
                            if self.multi_open {
                                self.close_multi();
                            } else {
                                self.stop_main_player();
                                self.multi_open = true;
                                self.multi_active = 0;
                                self.multi_audio = 0;
                                if let Some(cur) = self.now_playing.clone() {
                                    self.load_into_multi_slot(ctx, 0, cur);
                                    self.multi_active = 1;
                                }
                            }
                        }
                        if self.multi_open {
                            ui.selectable_value(&mut self.multi_count, 2, "2 views");
                            ui.selectable_value(&mut self.multi_count, 4, "4 views");
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .desired_width(180.0)
                                .hint_text("Search…"),
                        );
                    });
                });
            });

        let (cats, items) = self.current_tab_data(tab).clone();
        let has_pin = !self.saved.settings.parental_pin.is_empty();
        let history = self.current_history(tab).to_vec();

        egui::SidePanel::left("cats_panel")
            .default_width(200.0)
            .frame(egui::Frame::none().fill(BG).inner_margin(10.0))
            .show(ctx, |ui| {
                ui.heading("Categories");
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("cats_scroll")
                    .show(ui, |ui| {
                        if ui.selectable_label(self.selected_cat == "all", "All").clicked() {
                            self.selected_cat = "all".into();
                        }
                        if !history.is_empty()
                            && ui
                                .selectable_label(
                                    self.selected_cat == "recent",
                                    "Recently watched",
                                )
                                .clicked()
                        {
                            self.selected_cat = "recent".into();
                        }
                        for c in &cats {
                            let locked = has_pin
                                && !self.pin_unlocked
                                && providers::is_adult_category(&c.name);
                            let label = if locked {
                                format!("{} [PIN]", c.name)
                            } else {
                                c.name.clone()
                            };
                            if ui.selectable_label(self.selected_cat == c.id, label).clicked() {
                                if locked {
                                    self.pin_pending_cat = Some(c.id.clone());
                                    self.pin_input.clear();
                                } else {
                                    self.selected_cat = c.id.clone();
                                }
                            }
                        }
                    });
            });

        egui::SidePanel::right("channels_panel")
            .default_width(260.0)
            .frame(egui::Frame::none().fill(BG).inner_margin(10.0))
            .show(ctx, |ui| {
                ui.heading(match tab {
                    Tab::Live => "Channels",
                    Tab::Vod => "Movies",
                    Tab::Series => "Series",
                });
                ui.separator();
                let q = self.search.to_ascii_lowercase();
                let mut clicked_item: Option<StreamItem> = None;
                let mut add_mv: Option<StreamItem> = None;
                egui::ScrollArea::vertical()
                    .id_salt("list_scroll")
                    .show(ui, |ui| {
                        for item in items.iter().filter(|x| {
                            let cat_ok = if self.selected_cat == "recent" {
                                history.contains(&x.id)
                            } else {
                                self.selected_cat == "all" || x.category_id == self.selected_cat
                            };
                            cat_ok && (q.is_empty() || x.name.to_ascii_lowercase().contains(&q))
                        }) {
                            let is_sel = self.now_playing.as_ref().map(|n| &n.id) == Some(&item.id);
                            ui.horizontal(|ui| {
                                if ui.selectable_label(is_sel, &item.name).clicked() {
                                    clicked_item = Some(item.clone());
                                }
                                if tab == Tab::Live && ui.small_button("+MV").clicked() {
                                    add_mv = Some(item.clone());
                                }
                            });
                        }
                    });
                if let Some(item) = clicked_item {
                    self.play_item(ctx, tab, &item);
                }
                if let Some(item) = add_mv {
                    if !self.multi_open {
                        self.stop_main_player();
                        self.multi_open = true;
                        self.multi_active = 0;
                        self.multi_audio = 0;
                    }
                    let slot = self.multi_active;
                    self.load_into_multi_slot(ctx, slot, item);
                    self.multi_active = (slot + 1) % self.multi_count;
                }
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG).inner_margin(10.0))
            .show(ctx, |ui| {
                if self.multi_open {
                    self.render_multi_grid(ctx, ui);
                    return;
                }

                let avail = ui.available_size();
                let info_h = if self.epg_entries.is_empty() { 76.0 } else { 148.0 };
                let video_h = (avail.y - info_h).max(200.0);

                if self.main_player.is_some() {
                    let (v_rect, _) =
                        ui.allocate_exact_size(Vec2::new(avail.x, video_h), egui::Sense::hover());
                    let mut toggle_fs = false;
                    let mut do_retry = false;
                    if let Some(player) = self.main_player.as_mut() {
                        let act = player.show(ui, v_rect, false, false);
                        toggle_fs = act.toggle_fullscreen;
                        do_retry = act.retry;
                    }
                    if toggle_fs {
                        self.set_fullscreen(ctx, !self.fullscreen);
                    }
                    if do_retry {
                        if let Some(player) = self.main_player.as_mut() {
                            player.retry();
                        }
                    }
                } else {
                    let (v_rect, _) =
                        ui.allocate_exact_size(Vec2::new(avail.x, video_h), egui::Sense::hover());
                    ui.painter().rect_filled(v_rect, Rounding::same(6.0), Color32::BLACK);
                    let msg = match &self.engine_status {
                        Ok(_) => "Select a channel, movie, or series to play embedded in Rust.",
                        Err(e) => e.as_str(),
                    };
                    ui.painter().text(
                        v_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        msg,
                        egui::FontId::proportional(14.5),
                        DIM,
                    );
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if let Some(item) = self.now_playing.clone() {
                        let mut do_stop = false;
                        let mut do_external = false;
                        ui.label(RichText::new(&item.name).size(18.0).strong().color(TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if self.engine_status.is_err()
                                && ui.small_button("External mpv/VLC").clicked()
                            {
                                do_external = true;
                            }
                            if self.main_player.is_some() && ui.small_button("Stop").clicked() {
                                do_stop = true;
                            }
                            ui.label(
                                RichText::new(self.saved.settings.live_format.label())
                                    .size(11.5)
                                    .color(DIM),
                            );
                        });
                        if do_stop {
                            self.stop_main_player();
                            self.status = "Stopped".into();
                        } else if do_external {
                            if let Some(p) = &self.active {
                                if let Ok(u) = providers::build_stream_url(
                                    p,
                                    self.now_playing_tab,
                                    &item,
                                    self.saved.settings.live_format,
                                ) {
                                    match providers::launch_native_player(
                                        &u,
                                        &item.name,
                                        &self.saved.settings,
                                    ) {
                                        Ok(eng) => self.status = format!("Launched external {eng}"),
                                        Err(e) => self.status = e,
                                    }
                                }
                            }
                        }
                    } else {
                        ui.label(RichText::new(&self.status).size(12.5).color(DIM));
                    }
                });

                if !self.epg_entries.is_empty() {
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("epg_scroll")
                        .max_height(88.0)
                        .show(ui, |ui| {
                            for e in &self.epg_entries {
                                ui.label(
                                    RichText::new(format!("{}  ·  {}", e.start, e.title))
                                        .size(12.0)
                                        .color(DIM),
                                );
                            }
                        });
                }
            });

        if self.pin_pending_cat.is_some() {
            egui::Window::new("Enter Parental PIN")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.pin_input).password(true));
                    ui.horizontal(|ui| {
                        if ui.button("Unlock").clicked() {
                            if self.pin_input == self.saved.settings.parental_pin {
                                self.pin_unlocked = true;
                                if let Some(cid) = self.pin_pending_cat.take() {
                                    self.selected_cat = cid;
                                }
                            } else {
                                self.status = "Wrong PIN.".into();
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.pin_pending_cat = None;
                        }
                    });
                });
        }
    }

    fn render_settings(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(36.0);
            ui.heading("Settings");
            ui.add_space(14.0);
            let eng = match &self.engine_status {
                Ok(s) => format!("Video engine: {s} (embedded OpenGL, zero WebView)"),
                Err(e) => format!("Video engine unavailable: {e}"),
            };
            ui.label(RichText::new(eng).size(12.0).color(ACC));
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.label("Live stream format:");
                for fmt in [LiveFormat::Hls, LiveFormat::Ts, LiveFormat::Flv] {
                    if ui
                        .selectable_value(&mut self.saved.settings.live_format, fmt, fmt.label())
                        .clicked()
                    {
                        self.persist();
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("User-Agent:");
                if ui
                    .text_edit_singleline(&mut self.saved.settings.user_agent)
                    .changed()
                {
                    self.persist();
                }
            });
            ui.horizontal(|ui| {
                ui.label("Referer (optional):");
                if ui
                    .text_edit_singleline(&mut self.saved.settings.referer)
                    .changed()
                {
                    self.persist();
                }
            });
            ui.horizontal(|ui| {
                ui.label("Parental PIN (blank = off):");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.saved.settings.parental_pin)
                            .password(true),
                    )
                    .changed()
                {
                    self.pin_unlocked = false;
                    self.persist();
                }
            });
            if ui
                .checkbox(&mut self.saved.settings.use_12h, "12-hour time format")
                .changed()
            {
                self.persist();
            }
            ui.add_space(10.0);
            if ui.button("Clear all watch history").clicked() {
                self.saved.history_live.clear();
                self.saved.history_vod.clear();
                self.saved.history_series.clear();
                self.persist();
                self.status = "Watch history cleared.".into();
            }
            ui.add_space(20.0);
            if ui.button("Back to Home").clicked() {
                self.screen = Screen::Home;
            }
        });
    }
}

impl eframe::App for RustPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background();
        if let Some(p) = self.main_player.as_mut() {
            p.pump_events();
        }
        for slot in self.multi_players.iter_mut().flatten() {
            slot.pump_events();
        }
        self.handle_shortcuts(ctx);

        match self.screen {
            Screen::Playlists => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(BG))
                    .show(ctx, |ui| {
                        self.render_playlists(ctx, ui);
                        player::schedule_cleanup_if_needed(ui);
                    });
            }
            Screen::Home => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(BG))
                    .show(ctx, |ui| {
                        self.render_home(ui);
                        player::schedule_cleanup_if_needed(ui);
                    });
            }
            Screen::Browse(tab) => {
                self.render_browse(ctx, tab);
            }
            Screen::Settings => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(BG))
                    .show(ctx, |ui| {
                        self.render_settings(ui);
                        player::schedule_cleanup_if_needed(ui);
                    });
            }
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.main_player = None;
        for i in 0..4 {
            self.multi_players[i] = None;
        }
        if let Some(gl) = gl {
            player::flush_pending_cleanup(gl, true);
        }
    }
}
