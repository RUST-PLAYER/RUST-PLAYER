use crate::models::{AppSettings, Category, LiveFormat, LoginType, Playlist, Screen, StreamItem, Tab};
use crate::providers;
use eframe::egui::{self, Color32, RichText, Stroke};

const BG: Color32 = Color32::from_rgb(10, 10, 10);
const PANEL: Color32 = Color32::from_rgb(17, 17, 17);
const LINE: Color32 = Color32::from_rgb(41, 41, 41);
const TEXT: Color32 = Color32::from_rgb(237, 237, 237);
const DIM: Color32 = Color32::from_rgb(160, 160, 160);
const ACC: Color32 = Color32::from_rgb(77, 163, 255);

pub struct RustPlayerApp {
    screen: Screen,
    settings: AppSettings,
    playlists: Vec<Playlist>,
    active: Option<Playlist>,
    status: String,
    // Add playlist form
    form_type: LoginType,
    form_name: String,
    form_url: String,
    form_user: String,
    form_pass: String,
    form_guide: String,
    // Cached catalogs
    live_data: (Vec<Category>, Vec<StreamItem>),
    vod_data: (Vec<Category>, Vec<StreamItem>),
    series_data: (Vec<Category>, Vec<StreamItem>),
    selected_cat: String,
    search: String,
    now_playing: Option<StreamItem>,
}

impl RustPlayerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG;
        visuals.window_fill = PANEL;
        visuals.extreme_bg_color = PANEL;
        visuals.widgets.noninteractive.bg_fill = BG;
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.inactive.bg_fill = PANEL;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACC);
        visuals.widgets.active.bg_fill = ACC;
        visuals.selection.bg_fill = Color32::from_rgb(23, 40, 58);
        visuals.selection.stroke = Stroke::new(1.0, ACC);
        cc.egui_ctx.set_visuals(visuals);

        Self {
            screen: Screen::Playlists,
            settings: AppSettings::default(),
            playlists: Vec::new(),
            active: None,
            status: "Add a playlist to start watching (no WebView, native mpv/VLC playback).".into(),
            form_type: LoginType::Xtream,
            form_name: String::new(),
            form_url: String::new(),
            form_user: String::new(),
            form_pass: String::new(),
            form_guide: String::new(),
            live_data: (Vec::new(), Vec::new()),
            vod_data: (Vec::new(), Vec::new()),
            series_data: (Vec::new(), Vec::new()),
            selected_cat: "all".into(),
            search: String::new(),
            now_playing: None,
        }
    }

    fn connect(&mut self, p: Playlist) {
        self.status = format!("Connecting to {}…", p.name);
        match p.login_type {
            LoginType::M3uUrl => match providers::normalize_url(&p.url)
                .and_then(|u| providers::http_client()?.get(u).send().map_err(|e| e.to_string()))
                .and_then(|r| r.text().map_err(|e| e.to_string()))
            {
                Ok(text) => {
                    let parsed = providers::parse_m3u(&text);
                    self.live_data = parsed.live;
                    self.vod_data = parsed.vod;
                    self.series_data = parsed.series;
                    self.active = Some(p);
                    self.selected_cat = "all".into();
                    self.screen = Screen::Home;
                    self.status = format!(
                        "Connected · {} live, {} movies, {} series",
                        self.live_data.1.len(),
                        self.vod_data.1.len(),
                        self.series_data.1.len()
                    );
                }
                Err(e) => self.status = format!("M3U error: {e}"),
            },
            LoginType::Xtream => match providers::xtream_api(&p, "") {
                Ok(info) => {
                    if info["user_info"]["auth"].as_i64() == Some(0) {
                        self.status = "Invalid username or password.".into();
                        return;
                    }
                    self.live_data = providers::fetch_xtream_tab(&p, Tab::Live).unwrap_or_default();
                    self.vod_data = providers::fetch_xtream_tab(&p, Tab::Vod).unwrap_or_default();
                    self.series_data = providers::fetch_xtream_tab(&p, Tab::Series).unwrap_or_default();
                    self.active = Some(p);
                    self.selected_cat = "all".into();
                    self.screen = Screen::Home;
                    self.status = format!(
                        "Connected · {} live, {} movies, {} series",
                        self.live_data.1.len(),
                        self.vod_data.1.len(),
                        self.series_data.1.len()
                    );
                }
                Err(e) => self.status = format!("Login failed: {e}"),
            },
        }
    }

    fn current_tab_data(&self, tab: Tab) -> &(Vec<Category>, Vec<StreamItem>) {
        match tab {
            Tab::Live => &self.live_data,
            Tab::Vod => &self.vod_data,
            Tab::Series => &self.series_data,
        }
    }

    fn render_playlists(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.label(RichText::new("Rust Player").size(36.0).strong().color(TEXT));
            ui.label(
                RichText::new("Pure native Rust (egui + mpv/VLC) — zero WebView")
                    .size(13.0)
                    .color(DIM),
            );
            ui.add_space(24.0);

            egui::Frame::none()
                .fill(PANEL)
                .stroke(Stroke::new(1.0, LINE))
                .inner_margin(20.0)
                .rounding(8.0)
                .show(ui, |ui| {
                    ui.set_max_width(420.0);
                    ui.heading("Add playlist");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.form_type, LoginType::Xtream, "Xtream Codes");
                        ui.selectable_value(&mut self.form_type, LoginType::M3uUrl, "M3U / M3U8 URL");
                    });
                    ui.add_space(8.0);
                    ui.add(egui::TextEdit::singleline(&mut self.form_name).hint_text("Playlist name"));
                    ui.add(egui::TextEdit::singleline(&mut self.form_url).hint_text(
                        if self.form_type == LoginType::M3uUrl {
                            "https://example.com/playlist.m3u8"
                        } else {
                            "http://example.com:8080"
                        },
                    ));
                    if self.form_type == LoginType::Xtream {
                        ui.add(egui::TextEdit::singleline(&mut self.form_user).hint_text("Username"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.form_pass)
                                .password(true)
                                .hint_text("Password"),
                        );
                    } else {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.form_guide)
                                .hint_text("XMLTV guide URL (optional)"),
                        );
                    }
                    ui.add_space(10.0);
                    if ui.add(egui::Button::new(RichText::new("Save and connect").color(Color32::BLACK)).fill(ACC)).clicked() {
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
                            guide_url: self.form_guide.trim().to_string(),
                        };
                        self.playlists.insert(0, p.clone());
                        self.connect(p);
                    }
                });

            ui.add_space(16.0);
            ui.label(RichText::new(&self.status).color(DIM));

            if !self.playlists.is_empty() {
                ui.add_space(16.0);
                let saved = self.playlists.clone();
                for (i, p) in saved.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new(&p.name).color(TEXT)).clicked() {
                            self.connect(p.clone());
                        }
                        if ui.small_button("Remove").clicked() {
                            self.playlists.remove(i);
                        }
                    });
                }
            }
        });
    }

    fn render_home(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(60.0);
            ui.label(RichText::new("Rust Player").size(40.0).strong().color(TEXT));
            if let Some(a) = &self.active {
                ui.label(RichText::new(&a.name).size(15.0).color(ACC));
            }
            ui.add_space(32.0);
            for (label, target) in [
                ("Live TV", Screen::Browse(Tab::Live)),
                ("Movies", Screen::Browse(Tab::Vod)),
                ("Series", Screen::Browse(Tab::Series)),
            ] {
                if ui
                    .button(RichText::new(label).size(34.0).color(TEXT))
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
                    self.screen = Screen::Playlists;
                }
                if ui.button("Settings").clicked() {
                    self.screen = Screen::Settings;
                }
            });
            ui.add_space(16.0);
            ui.label(RichText::new(&self.status).size(12.0).color(DIM));
        });
    }

    fn render_browse(&mut self, ctx: &egui::Context, tab: Tab) {
        egui::TopBottomPanel::top("browse_header")
            .frame(egui::Frame::none().fill(PANEL).inner_margin(10.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Home").clicked() {
                        self.screen = Screen::Home;
                    }
                    ui.separator();
                    for (label, t) in [("Live TV", Tab::Live), ("Movies", Tab::Vod), ("Series", Tab::Series)] {
                        let txt = RichText::new(label).color(if tab == t { ACC } else { TEXT });
                        if ui.selectable_label(tab == t, txt).clicked() {
                            self.selected_cat = "all".into();
                            self.screen = Screen::Browse(t);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.search).desired_width(180.0).hint_text("Search…"));
                    });
                });
            });

        let (cats, items) = self.current_tab_data(tab).clone();
        egui::SidePanel::left("cats_panel")
            .default_width(220.0)
            .frame(egui::Frame::none().fill(BG).inner_margin(10.0))
            .show(ctx, |ui| {
                ui.heading("Categories");
                ui.separator();
                egui::ScrollArea::vertical().id_salt("cats_scroll").show(ui, |ui| {
                    if ui
                        .selectable_label(self.selected_cat == "all", "All")
                        .clicked()
                    {
                        self.selected_cat = "all".into();
                    }
                    for c in &cats {
                        if ui
                            .selectable_label(self.selected_cat == c.id, &c.name)
                            .clicked()
                        {
                            self.selected_cat = c.id.clone();
                        }
                    }
                });
            });

        egui::SidePanel::right("channels_panel")
            .default_width(260.0)
            .frame(egui::Frame::none().fill(BG).inner_margin(10.0))
            .show(ctx, |ui| {
                ui.heading("Channels");
                ui.separator();
                let q = self.search.to_ascii_lowercase();
                egui::ScrollArea::vertical().id_salt("list_scroll").show(ui, |ui| {
                    for item in items.iter().filter(|x| {
                        (self.selected_cat == "all" || x.category_id == self.selected_cat)
                            && (q.is_empty() || x.name.to_ascii_lowercase().contains(&q))
                    }) {
                        let is_sel = self.now_playing.as_ref().map(|n| &n.id) == Some(&item.id);
                        if ui.selectable_label(is_sel, &item.name).clicked() {
                            self.now_playing = Some(item.clone());
                            if let Some(p) = &self.active {
                                match providers::build_stream_url(p, tab, item, self.settings.live_format)
                                    .and_then(|u| providers::launch_native_player(&u, &item.name, &self.settings))
                                {
                                    Ok(engine) => self.status = format!("Playing {} in {engine}", item.name),
                                    Err(e) => self.status = e,
                                }
                            }
                        }
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG).inner_margin(20.0))
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    if let Some(item) = &self.now_playing {
                        ui.label(RichText::new(&item.name).size(24.0).strong().color(TEXT));
                        ui.add_space(8.0);
                        ui.label(RichText::new(format!("Format: {}", self.settings.live_format.label())).color(DIM));
                        ui.add_space(16.0);
                        if ui.button("Play / Relaunch in mpv / VLC").clicked() {
                            if let Some(p) = &self.active {
                                match providers::build_stream_url(p, tab, item, self.settings.live_format)
                                    .and_then(|u| providers::launch_native_player(&u, &item.name, &self.settings))
                                {
                                    Ok(engine) => self.status = format!("Playing {} in {engine}", item.name),
                                    Err(e) => self.status = e,
                                }
                            }
                        }
                    } else {
                        ui.label(RichText::new("Pick a channel, movie, or series to watch.").size(18.0).color(DIM));
                    }
                    ui.add_space(16.0);
                    ui.label(RichText::new(&self.status).color(ACC));
                });
            });
    }

    fn render_settings(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.heading("Settings");
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.label("Live stream format:");
                for fmt in [LiveFormat::Hls, LiveFormat::Ts, LiveFormat::Flv] {
                    ui.selectable_value(&mut self.settings.live_format, fmt, fmt.label());
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("User-Agent:");
                ui.text_edit_singleline(&mut self.settings.user_agent);
            });
            ui.horizontal(|ui| {
                ui.label("Referer (optional):");
                ui.text_edit_singleline(&mut self.settings.referer);
            });
            ui.checkbox(&mut self.settings.use_12h, "12-hour time format");
            ui.add_space(20.0);
            if ui.button("Back to Home").clicked() {
                self.screen = Screen::Home;
            }
        });
    }
}

impl eframe::App for RustPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        match self.screen {
            Screen::Playlists => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(BG))
                    .show(ctx, |ui| self.render_playlists(ui));
            }
            Screen::Home => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(BG))
                    .show(ctx, |ui| self.render_home(ui));
            }
            Screen::Browse(tab) => self.render_browse(ctx, tab),
            Screen::Settings => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(BG))
                    .show(ctx, |ui| self.render_settings(ui));
            }
        }
    }
}
