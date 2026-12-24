//! autodetect-gui: the window version of AutoDetect. Pick a game, press
//! Start, and follow what it reads; or check a screenshot region by region.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod inspect;
mod worker;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, SystemTime},
};

use autodetect::{
    events::{self, Event},
    layout::Layout,
    models, ocr,
    pipeline::ViewFrame,
    profile::{PixelRect, Profile},
};
use eframe::egui::{
    self, Color32, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
};
use serde::{Deserialize, Serialize};

use crate::{
    inspect::Inspection,
    worker::{Job, Msg, Source, Worker},
};

const GREEN: Color32 = Color32::from_rgb(70, 210, 100);
const RED: Color32 = Color32::from_rgb(235, 80, 70);
const GREY: Color32 = Color32::from_rgb(140, 140, 140);
const BLUE: Color32 = Color32::from_rgb(70, 140, 255);
const YELLOW: Color32 = Color32::from_rgb(255, 210, 50);
/// Events kept in the list (the events file keeps everything).
const MAX_EVENTS: usize = 5000;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("AutoDetect")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([900.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native("AutoDetect", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

/// What the window remembers between launches.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    /// A built-in game, or "" to use `profile_file`.
    game: String,
    profile_file: String,
    from_frames: bool,
    monitor: usize,
    frames_dir: String,
    /// Players' views on the screen: 1, 2 or 4.
    split: u32,
    fps: f64,
    save_events: bool,
    events_file: String,
    shots_dir: String,
    /// Empty: the usual places.
    models_dir: String,
    shot_delay: u64,
    show_preview: bool,
    show_values: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            game: "fortnite".into(),
            profile_file: String::new(),
            from_frames: false,
            monitor: 0,
            frames_dir: String::new(),
            split: 1,
            fps: 4.0,
            save_events: false,
            events_file: "events.jsonl".into(),
            shots_dir: "screenshots".into(),
            models_dir: String::new(),
            shot_delay: 5,
            show_preview: true,
            show_values: false,
        }
    }
}

impl Settings {
    fn profile(&self) -> anyhow::Result<Profile> {
        if self.game.is_empty() {
            anyhow::ensure!(!self.profile_file.is_empty(), "choose a profile file in Setup");
            Profile::load(Path::new(&self.profile_file))
        } else {
            Profile::builtin(&self.game)
        }
    }

    fn layout(&self) -> Layout {
        Layout::new(self.split, &[]).unwrap_or(Layout::Single)
    }

    fn models(&self) -> Option<PathBuf> {
        (!self.models_dir.trim().is_empty()).then(|| PathBuf::from(self.models_dir.trim()))
    }

    fn game_name(&self) -> String {
        if self.game.is_empty() {
            let name = Path::new(&self.profile_file).file_name().map(|n| n.to_string_lossy().into_owned());
            name.unwrap_or_else(|| "a profile file".into())
        } else {
            game_label(&self.game).to_string()
        }
    }
}

fn game_label(id: &str) -> &str {
    match id {
        "fortnite" => "Fortnite",
        "sf6" => "Street Fighter 6",
        "tekken8" => "Tekken 8",
        "fc" => "EA Sports FC",
        "fc-ucl" => "EA Sports FC: Champions League",
        "tft" => "Teamfight Tactics",
        other => other,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Live,
    Check,
}

struct EventRow {
    t: f64,
    pov: Option<usize>,
    text: String,
    json: String,
    is_value: bool,
}

/// What a player's view is at, from its events.
#[derive(Clone, Default)]
struct PovStatus {
    in_match: bool,
    characters: Option<[Option<String>; 2]>,
    round: Option<u32>,
    score: [i64; 2],
    eliminations: Option<i64>,
    /// Football: the score and the goals so far ("RMA 23'").
    football: Option<[i64; 2]>,
    goals: Vec<String>,
    /// TFT: the last round ended, as a sentence.
    tft_round: Option<String>,
    last: Option<String>,
}

impl PovStatus {
    fn apply(&mut self, event: &Event) {
        match event {
            Event::MatchStarted { characters, teams, .. } => {
                let last = self.last.take();
                let football = teams.is_some().then_some([0, 0]);
                let names = characters.clone().or_else(|| teams.clone());
                *self = PovStatus { in_match: true, characters: names, football, last, ..Default::default() };
            }
            Event::Goal { team, name, minute, score } => {
                self.football = Some(*score);
                let who = name.clone().unwrap_or_else(|| team.label().to_string());
                self.goals.push(minute.map_or(who.clone(), |m| format!("{who} {m}'")));
            }
            Event::GoalCancelled { score, .. } => {
                self.football = Some(*score);
                self.goals.pop();
            }
            Event::TftRound(_) => self.tft_round = Some(event.describe()),
            Event::RoundStarted { round } => self.round = Some(*round),
            Event::RoundEnded(r) => self.score = r.score,
            Event::Elimination { total, .. } => self.eliminations = Some(*total),
            Event::MatchEnded(_) | Event::FightEnded(_) | Event::FootballEnded(_) | Event::TftEnded(_) => {
                self.in_match = false;
                self.last = Some(event.describe());
            }
            Event::Value { .. } => {}
        }
    }

    fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.in_match {
            out.push(match &self.characters {
                Some([a, b]) => format!("{} vs {}", a.as_deref().unwrap_or("?"), b.as_deref().unwrap_or("?")),
                None => "In a match".into(),
            });
            if let Some(round) = self.round {
                out.push(format!("Round {round}, score {}-{}", self.score[0], self.score[1]));
            }
            if let Some([home, away]) = self.football {
                out.push(format!("Score {home}-{away}"));
                if !self.goals.is_empty() {
                    out.push(format!("Goals: {}", self.goals.join(", ")));
                }
            }
            if let Some(round) = &self.tft_round {
                out.push(round.clone());
            }
            if let Some(n) = self.eliminations {
                out.push(format!("{n} elimination{}", if n == 1 { "" } else { "s" }));
            }
        } else {
            out.push("Waiting for a match".into());
        }
        if let Some(last) = &self.last {
            out.push(format!("Last: {last}"));
        }
        out
    }
}

#[derive(Default)]
struct Download {
    file: String,
    got: u64,
    size: Option<u64>,
    done: Option<Result<(), String>>,
}

/// The "Check a screenshot" tab.
#[derive(Default)]
struct Check {
    path: Option<PathBuf>,
    pending: Option<mpsc::Receiver<Result<Inspection, String>>>,
    /// What the shown (or pending) reading was made from: read again when it changes.
    made_from: Option<String>,
    shown: Option<Shown>,
    error: Option<String>,
    selected: Option<usize>,
    shot: Option<mpsc::Receiver<Result<PathBuf, String>>>,
}

struct Shown {
    inspection: Inspection,
    texture: TextureHandle,
    /// Each field's region and what the OCR saw.
    images: Vec<(Option<TextureHandle>, Option<TextureHandle>)>,
}

struct LiveFrame {
    views: Vec<ViewFrame>,
    frame_size: [u32; 2],
    ms: u128,
}

struct App {
    settings: Settings,
    tab: Tab,
    monitors: Vec<String>,
    worker: Option<Worker>,
    stopping: bool,
    status: String,
    error: Option<String>,
    note: Option<String>,
    live: Option<LiveFrame>,
    preview: Option<TextureHandle>,
    events: Vec<EventRow>,
    povs: Vec<PovStatus>,
    check: Check,
    download: Option<Arc<Mutex<Download>>>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let monitors = worker::monitors();
        let mut settings = cc
            .storage
            .and_then(|s| eframe::get_value::<Settings>(s, eframe::APP_KEY))
            .unwrap_or_else(|| Settings { monitor: worker::primary_monitor(), ..Default::default() });
        if settings.monitor >= monitors.len() {
            settings.monitor = 0;
        }
        let mut app = Self {
            settings,
            tab: Tab::Live,
            monitors,
            worker: None,
            stopping: false,
            status: "Pick a game and press Start.".into(),
            error: None,
            note: None,
            live: None,
            preview: None,
            events: Vec::new(),
            povs: Vec::new(),
            check: Check::default(),
            download: None,
        };
        for arg in std::env::args_os().skip(1) {
            app.open(PathBuf::from(arg));
        }
        app
    }

    fn start(&mut self, ctx: &egui::Context) {
        self.error = None;
        self.note = None;
        let profile = match self.settings.profile() {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                return;
            }
        };
        let s = &self.settings;
        let source = if s.from_frames {
            if s.frames_dir.trim().is_empty() {
                self.error = Some("Choose the folder of recorded frames in Setup.".into());
                return;
            }
            Source::Frames { dir: PathBuf::from(s.frames_dir.trim()) }
        } else {
            Source::Screen { monitor: s.monitor }
        };
        let layout = s.layout();
        self.povs = vec![PovStatus::default(); layout.count()];
        self.events.clear();
        self.live = None;
        let job = Job {
            profile,
            models: s.models(),
            layout,
            source,
            fps: s.fps,
            log: (s.save_events && !s.events_file.trim().is_empty()).then(|| PathBuf::from(s.events_file.trim())),
            shots_dir: PathBuf::from(&s.shots_dir),
        };
        self.worker = Some(Worker::start(job, ctx.clone()));
        self.stopping = false;
        self.status = "Starting...".into();
    }

    fn stop(&mut self) {
        if let Some(worker) = &self.worker {
            worker.stop();
            self.stopping = true;
            self.status = "Stopping...".into();
        }
    }

    /// Takes in what the reading thread sent.
    fn receive(&mut self) {
        let Some(worker) = &self.worker else { return };
        let mut done = false;
        while let Ok(msg) = worker.rx.try_recv() {
            match msg {
                Msg::Status(s) => self.status = s,
                Msg::Events(events) => {
                    for (t, pov, event) in events {
                        if let Some(status) = self.povs.get_mut(pov.map_or(0, |n| n - 1)) {
                            status.apply(&event);
                        }
                        self.events.push(EventRow {
                            t,
                            pov,
                            text: event.describe(),
                            json: events::json_line(t, pov, &event).unwrap_or_default(),
                            is_value: event.is_value(),
                        });
                    }
                    if self.events.len() > MAX_EVENTS {
                        self.events.drain(..self.events.len() - MAX_EVENTS);
                    }
                }
                Msg::Saved(path) => {
                    self.note = Some(format!("Saved {} (it is in the Check tab)", path.display()));
                    self.check.path = Some(path);
                }
                Msg::Done(error) => {
                    done = true;
                    if let Some(e) = error {
                        self.error = Some(e);
                    }
                }
            }
        }
        if done {
            self.worker = None;
            self.stopping = false;
            self.status =
                if self.error.is_some() { "Stopped.".into() } else { "Stopped. Press Start to read again.".into() };
        }
    }

    fn take_latest(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.worker else { return };
        let Some(latest) = worker.latest.lock().unwrap().take() else { return };
        match &mut self.preview {
            Some(texture) => texture.set(latest.preview, TextureOptions::LINEAR),
            None => self.preview = Some(ctx.load_texture("preview", latest.preview, TextureOptions::LINEAR)),
        }
        self.live = Some(LiveFrame { views: latest.views, frame_size: latest.frame_size, ms: latest.ms });
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for file in dropped {
            self.open(file.path().to_path_buf());
        }
    }

    /// Opens a file dropped on the window (or on the app, or given on the
    /// command line): a screenshot to check, a profile, or a folder of frames.
    fn open(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.settings.from_frames = true;
            self.settings.frames_dir = path.display().to_string();
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml")) {
            self.settings.game.clear();
            self.settings.profile_file = path.display().to_string();
        } else if worker::is_image(&path) {
            self.check.path = Some(path);
            self.tab = Tab::Check;
        }
    }

    // --- Top bar -----------------------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("AutoDetect");
            ui.separator();
            let running = self.worker.is_some();
            if running {
                let label = if self.stopping { "Stopping..." } else { "Stop" };
                if ui.add_enabled(!self.stopping, egui::Button::new(RichText::new(label).strong())).clicked() {
                    self.stop();
                }
                if ui
                    .button("Save screenshot")
                    .on_hover_text("Saves the next frame in the screenshots folder")
                    .clicked()
                    && let Some(worker) = &self.worker
                {
                    worker.save_screenshot();
                }
            } else {
                let start = egui::Button::new(RichText::new("Start").strong().color(Color32::BLACK)).fill(GREEN);
                if ui.add(start).on_hover_text("Read the HUD with the settings on the left").clicked() {
                    self.start(ui.ctx());
                }
            }
            ui.label(&self.status);
            if let Some(live) = &self.live
                && running
            {
                let budget = 1000.0 / self.settings.fps;
                let color = if live.ms as f64 > budget { RED } else { GREY };
                ui.label(RichText::new(format!("{} ms per frame", live.ms)).color(color)).on_hover_text(format!(
                    "Time to read a frame. Above {budget:.0} ms, the reading falls behind: lower the frames per second."
                ));
            }
        });
        if let Some(error) = &self.error {
            ui.label(RichText::new(error).color(RED));
        }
        if let Some(note) = &self.note {
            ui.label(RichText::new(note).color(GREEN));
        }
    }

    // --- Setup -------------------------------------------------------------

    fn setup_panel(&mut self, ui: &mut egui::Ui) {
        let running = self.worker.is_some();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_enabled_ui(!running, |ui| {
                let s = &mut self.settings;
                ui.heading("Game");
                let selected =
                    if s.game.is_empty() { "Profile file".to_string() } else { game_label(&s.game).to_string() };
                egui::ComboBox::from_id_salt("game").width(230.0).selected_text(selected).show_ui(ui, |ui| {
                    for id in Profile::builtin_games() {
                        ui.selectable_value(&mut s.game, id.to_string(), game_label(id));
                    }
                    ui.selectable_value(&mut s.game, String::new(), "Profile file");
                });
                if s.game.is_empty() {
                    path_field(ui, &mut s.profile_file, "profile.toml", PickKind::Profile);
                }

                ui.add_space(8.0);
                ui.heading("Screen");
                ui.radio_value(&mut s.from_frames, false, "Monitor");
                if !s.from_frames {
                    ui.horizontal(|ui| {
                        let current = self.monitors.get(s.monitor).cloned().unwrap_or_else(|| "none found".into());
                        egui::ComboBox::from_id_salt("monitor").width(190.0).selected_text(current).show_ui(ui, |ui| {
                            for (i, name) in self.monitors.iter().enumerate() {
                                ui.selectable_value(&mut s.monitor, i, name);
                            }
                        });
                        if ui.small_button("Refresh").clicked() {
                            self.monitors = worker::monitors();
                        }
                    });
                }
                ui.radio_value(&mut s.from_frames, true, "Recorded frames")
                    .on_hover_text("A folder of PNG or JPG frames, played at the reading rate");
                if s.from_frames {
                    path_field(ui, &mut s.frames_dir, "folder", PickKind::Folder);
                }

                ui.add_space(8.0);
                ui.heading("Players on screen");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut s.split, 1, "One");
                    ui.selectable_value(&mut s.split, 2, "2 side by side");
                    ui.selectable_value(&mut s.split, 4, "4 (2x2)");
                })
                .response
                .on_hover_text("For an observer PC showing several players' views: each view is read on its own");

                ui.add_space(8.0);
                ui.heading("Reading");
                ui.add(egui::Slider::new(&mut s.fps, 1.0..=30.0).step_by(1.0).fixed_decimals(0).suffix(" per second"));
                ui.checkbox(&mut s.save_events, "Save events to a file");
                if s.save_events {
                    path_field(ui, &mut s.events_file, "events.jsonl", PickKind::SaveEvents);
                }
                ui.label("Screenshots folder");
                path_field(ui, &mut s.shots_dir, "screenshots", PickKind::Folder);
            });

            ui.add_space(8.0);
            self.models_section(ui);
        });
    }

    fn models_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("OCR models");
        let explicit = self.settings.models();
        match ocr::models_dir(explicit.as_deref()) {
            Ok(dir) => {
                ui.label(RichText::new("Ready").color(GREEN)).on_hover_text(dir.display().to_string());
            }
            Err(_) => {
                ui.label(RichText::new("Missing: needed to read numbers and names").color(RED));
                let busy = self.download.as_ref().is_some_and(|d| d.lock().unwrap().done.is_none());
                if !busy && ui.button("Download (12 MB)").clicked() {
                    let dir = explicit.unwrap_or_else(models::default_dir);
                    self.download = Some(start_download(dir, ui.ctx().clone()));
                }
            }
        }
        if let Some(download) = &self.download {
            let d = download.lock().unwrap();
            match &d.done {
                None => {
                    let fraction = d.size.map_or(0.0, |size| d.got as f32 / size.max(1) as f32);
                    ui.add(egui::ProgressBar::new(fraction).text(format!("{} {} KB", d.file, d.got / 1024)));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(format!("Download failed: {e}")).color(RED));
                }
                Some(Ok(())) => {}
            }
        }
        ui.collapsing("Models folder", |ui| {
            ui.add_enabled_ui(self.worker.is_none(), |ui| {
                ui.label("Leave empty to use the models folder next to the app.");
                path_field(ui, &mut self.settings.models_dir, "models", PickKind::Folder);
            });
        });
    }

    // --- Live tab ----------------------------------------------------------

    fn events_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Events");
            ui.checkbox(&mut self.settings.show_values, "Value changes");
            if ui.small_button("Clear").clicked() {
                self.events.clear();
            }
            if ui.small_button("Copy as JSON").on_hover_text("One JSON line per event").clicked() {
                let lines: Vec<&str> = self.events.iter().map(|e| e.json.as_str()).collect();
                ui.ctx().copy_text(lines.join("\n"));
            }
            if self.settings.save_events {
                ui.label(RichText::new(format!("also saved to {}", self.settings.events_file)).weak());
            }
        });
        let shown: Vec<&EventRow> = self.events.iter().filter(|e| self.settings.show_values || !e.is_value).collect();
        let row_height = ui.text_style_height(&egui::TextStyle::Body);
        egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show_rows(
            ui,
            row_height,
            shown.len(),
            |ui, range| {
                for row in &shown[range] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(clock(row.t)).monospace().weak());
                        if let Some(n) = row.pov {
                            ui.label(RichText::new(format!("POV {n}")).color(BLUE));
                        }
                        let text = RichText::new(&row.text);
                        ui.label(if row.is_value { text.weak() } else { text.strong() }).on_hover_text(&row.json);
                    });
                }
            },
        );
    }

    fn live_tab(&mut self, ui: &mut egui::Ui) {
        let Some(live) = &self.live else {
            ui.add_space(20.0);
            if self.worker.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Waiting for the first frame...");
                });
            } else {
                ui.label("Pick a game on the left and press Start. AutoDetect then reads the game's HUD a few times a second:");
                ui.label("you'll see what it reads here, with the regions it looks at, and the match events below.");
                ui.add_space(8.0);
                ui.label("Not reading what you expect? Check a screenshot in the Check tab, region by region.");
            }
            return;
        };
        let view_height = ui.available_height();
        let mut show_preview = self.settings.show_preview;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let top = ui.cursor().top();
            // As many cards side by side as fit, at least 230 points wide.
            let gap = ui.spacing().item_spacing.x;
            let margin = 2.0 * (ui.style().spacing.window_margin.leftf() + 1.0);
            let per_row = ((ui.available_width() + gap) / (230.0 + margin + gap)).floor().max(1.0) as usize;
            let per_row = per_row.min(live.views.len()).max(1);
            let width = ((ui.available_width() + gap) / per_row as f32 - gap - margin).min(360.0);
            for row in live.views.chunks(per_row) {
                ui.horizontal_top(|ui| {
                    for view in row {
                        self.card(ui, view, width);
                    }
                });
            }
            ui.add_space(6.0);
            ui.checkbox(&mut show_preview, "Show the screen with the regions");
            if show_preview && let Some(texture) = &self.preview {
                let several = live.views.len() > 1;
                let views: Vec<PixelRect> =
                    if several { live.views.iter().map(|v| v.view).collect() } else { Vec::new() };
                let regions: Vec<Region> = live
                    .views
                    .iter()
                    .flat_map(|v| {
                        v.readings.iter().filter_map(move |r| {
                            let rect = r.rect?;
                            let value = r.value.as_ref().map(|v| v.to_string());
                            let pov = v.pov.map_or(String::new(), |n| format!("POV {n}: "));
                            Some(Region::new(rect, &format!("{pov}{}", r.id), value, r.looked, false))
                        })
                    })
                    .collect();
                // Fit what's left of the panel, but no smaller than 260 points.
                let used = ui.cursor().top() - top;
                let max = Vec2::new(ui.available_width(), (view_height - used - 8.0).max(260.0));
                screen_view(ui, texture, live.frame_size, max, &views, &regions);
            }
        });
        self.settings.show_preview = show_preview;
    }

    /// A player's view: where its match is at, and what each field reads now.
    fn card(&self, ui: &mut egui::Ui, view: &ViewFrame, width: f32) {
        let status = self.povs.get(view.pov.map_or(0, |n| n - 1)).cloned().unwrap_or_default();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(width);
            ui.vertical(|ui| {
                let title = match view.pov {
                    Some(n) => format!("POV {n}"),
                    None => self.settings.game_name(),
                };
                ui.strong(title);
                for line in status.lines() {
                    ui.label(line);
                }
                ui.separator();
                egui::Grid::new(("values", view.pov)).num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
                    for r in &view.readings {
                        let text = match (&r.value, r.looked) {
                            (Some(v), _) => RichText::new(v.to_string()).color(GREEN),
                            (None, true) => RichText::new("-").color(RED),
                            (None, false) => RichText::new("not shown").color(GREY),
                        };
                        ui.label(RichText::new(&r.id).weak());
                        ui.label(text);
                        ui.end_row();
                    }
                });
            });
        });
    }

    // --- Check tab ---------------------------------------------------------

    fn check_tab(&mut self, ui: &mut egui::Ui) {
        self.update_check(ui.ctx());
        ui.horizontal(|ui| {
            if ui.button("Open a screenshot...").clicked()
                && let Some(path) = rfd::FileDialog::new().add_filter("Images", &["png", "jpg", "jpeg"]).pick_file()
            {
                self.check.path = Some(path);
            }
            ui.separator();
            if let Some(shot) = &self.check.shot {
                ui.spinner();
                ui.label(format!("Taking a screenshot in {} s: switch to the game", self.settings.shot_delay));
                if let Ok(result) = shot.try_recv() {
                    match result {
                        Ok(path) => self.check.path = Some(path),
                        Err(e) => self.check.error = Some(e),
                    }
                    self.check.shot = None;
                }
            } else {
                let monitor = self.settings.monitor;
                if ui.button("Take a screenshot").on_hover_text("Of the monitor chosen in Setup").clicked() {
                    let (tx, rx) = mpsc::channel();
                    let delay = Duration::from_secs(self.settings.shot_delay);
                    let dir = PathBuf::from(&self.settings.shots_dir);
                    let ctx = ui.ctx().clone();
                    thread::spawn(move || {
                        let result = worker::take_screenshot(monitor, delay, &dir).map_err(|e| format!("{e:#}"));
                        let _ = tx.send(result);
                        ctx.request_repaint();
                    });
                    self.check.shot = Some(rx);
                    self.check.error = None;
                }
                ui.label("in");
                egui::ComboBox::from_id_salt("delay")
                    .width(60.0)
                    .selected_text(format!("{} s", self.settings.shot_delay))
                    .show_ui(ui, |ui| {
                        for s in [0, 3, 5, 10] {
                            ui.selectable_value(&mut self.settings.shot_delay, s, format!("{s} s"));
                        }
                    });
            }
            ui.separator();
            if ui.button("Read again").clicked() {
                self.check.made_from = None;
            }
        });
        ui.label(
            RichText::new(
                "Uses the game and players set on the left. Drop a screenshot or a profile (.toml) on the window. \
                 Editing the profile file reads the screenshot again.",
            )
            .weak(),
        );
        if self.check.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading...");
            });
        }
        if let Some(error) = &self.check.error {
            ui.label(RichText::new(error).color(RED));
        }
        let Some(shown) = &self.check.shown else {
            if self.check.path.is_none() {
                ui.add_space(20.0);
                ui.label("Open or take a screenshot of the game to see what AutoDetect reads on it.");
            }
            return;
        };
        let insp = &shown.inspection;
        let file = insp.path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        ui.label(format!("{file}: {}x{}, profile {}", insp.size[0], insp.size[1], insp.game));
        let regions: Vec<Region> = insp
            .fields
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let pov = f.pov.map_or(String::new(), |n| format!("POV {n}: "));
                let selected = self.check.selected == Some(i);
                let region = Region::new(f.rect?, &format!("{pov}{}", f.id), f.value.clone(), f.looked, selected);
                Some(Region { index: i, ..region })
            })
            .collect();
        let max = Vec2::new(ui.available_width(), (ui.available_height() * 0.55).max(240.0));
        if let Some(i) = screen_view(ui, &shown.texture, insp.size, max, &insp.views, &regions) {
            self.check.selected = Some(regions[i].index);
        }
        ui.add_space(4.0);
        ui.columns(2, |cols| {
            egui::ScrollArea::vertical().id_salt("fields").auto_shrink([false, false]).show(&mut cols[0], |ui| {
                egui::Grid::new("fields").striped(true).num_columns(3).spacing([12.0, 3.0]).show(ui, |ui| {
                    for (i, f) in insp.fields.iter().enumerate() {
                        let name = match f.pov {
                            Some(n) => format!("{n}: {}", f.id),
                            None => f.id.clone(),
                        };
                        if ui.selectable_label(self.check.selected == Some(i), name).clicked() {
                            self.check.selected = Some(i);
                        }
                        let value = match (&f.value, f.looked) {
                            (Some(v), _) => RichText::new(v).color(GREEN),
                            (None, true) => RichText::new("-").color(RED),
                            (None, false) => RichText::new("skipped").color(GREY),
                        };
                        ui.label(value);
                        ui.label(RichText::new(&f.detail).weak());
                        ui.end_row();
                    }
                });
            });
            let selected = self.check.selected.and_then(|i| Some((insp.fields.get(i)?, shown.images.get(i)?)));
            egui::ScrollArea::vertical().id_salt("field").auto_shrink([false, false]).show(&mut cols[1], |ui| {
                match selected {
                    Some((f, (crop, bin))) => {
                        ui.strong(&f.id);
                        ui.label(format!("Value: {}", f.value.as_deref().unwrap_or("none")));
                        ui.label(&f.detail);
                        if let Some(r) = f.rect {
                            ui.label(RichText::new(format!("Region {r}")).weak());
                        }
                        let max = Vec2::new(ui.available_width(), 160.0);
                        if let Some(t) = crop {
                            ui.label("Region:");
                            zoomed(ui, t, max);
                        }
                        if let Some(t) = bin {
                            ui.label("What the OCR saw:");
                            zoomed(ui, t, max);
                        }
                    }
                    None => {
                        ui.label("Click a region or a field to see it up close.");
                    }
                }
            });
        });
    }

    /// Starts a reading of the screenshot when it or the settings changed,
    /// and takes in a finished one.
    fn update_check(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.check.pending
            && let Ok(result) = rx.try_recv()
        {
            self.check.pending = None;
            match result {
                Ok(mut insp) => {
                    let texture =
                        ctx.load_texture("screenshot", std::mem::take(&mut insp.image), TextureOptions::LINEAR);
                    let images = insp
                        .fields
                        .iter_mut()
                        .enumerate()
                        .map(|(i, f)| {
                            let load = |name: String, img: egui::ColorImage| {
                                ctx.load_texture(name, img, TextureOptions::NEAREST)
                            };
                            (
                                f.crop.take().map(|img| load(format!("crop{i}"), img)),
                                f.binarized.take().map(|img| load(format!("bin{i}"), img)),
                            )
                        })
                        .collect();
                    if self.check.selected.is_some_and(|i| i >= insp.fields.len()) {
                        self.check.selected = None;
                    }
                    self.check.shown = Some(Shown { inspection: insp, texture, images });
                    self.check.error = None;
                }
                Err(e) => self.check.error = Some(e),
            }
        }
        let Some(path) = self.check.path.clone() else { return };
        // Notice edits to the profile or the screenshot.
        ctx.request_repaint_after(Duration::from_secs(1));
        let s = &self.settings;
        let profile_time = if s.game.is_empty() { modified(Path::new(&s.profile_file)) } else { None };
        let key = format!(
            "{}|{:?}|{}|{}|{:?}|{}|{:?}",
            path.display(),
            modified(&path),
            s.game,
            s.profile_file,
            profile_time,
            s.split,
            s.models(),
        );
        if self.check.pending.is_some() || self.check.made_from.as_deref() == Some(key.as_str()) {
            return;
        }
        self.check.made_from = Some(key);
        let profile = match s.profile() {
            Ok(p) => p,
            Err(e) => {
                self.check.error = Some(format!("{e:#}"));
                return;
            }
        };
        let (models, layout) = (s.models(), s.layout());
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = inspect::run(&path, profile, models.as_deref(), layout).map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.check.pending = Some(rx);
    }
}

impl eframe::App for App {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.take_latest(&ctx);
        self.handle_dropped_files(&ctx);
        if self.download.as_ref().is_some_and(|d| matches!(d.lock().unwrap().done, Some(Ok(())))) {
            self.download = None;
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(2.0);
        });
        egui::Panel::left("setup").resizable(false).default_size(270.0).show(ui, |ui| {
            ui.add_space(6.0);
            self.setup_panel(ui);
        });
        if self.tab == Tab::Live {
            egui::Panel::bottom("events").resizable(true).default_size(190.0).show(ui, |ui| {
                ui.add_space(4.0);
                self.events_panel(ui);
            });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Live, RichText::new("Live").heading());
                ui.selectable_value(&mut self.tab, Tab::Check, RichText::new("Check a screenshot").heading());
            });
            ui.separator();
            match self.tab {
                Tab::Live => self.live_tab(ui),
                Tab::Check => self.check_tab(ui),
            }
        });
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Closes open matches and writes them to the events file.
        self.worker = None;
    }
}

// --- Widgets -------------------------------------------------------------------

#[derive(Clone, Copy)]
enum PickKind {
    Profile,
    Folder,
    SaveEvents,
}

/// A path box with a Browse button.
fn path_field(ui: &mut egui::Ui, value: &mut String, hint: &str, kind: PickKind) {
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(170.0));
        if ui.small_button("Browse...").clicked() {
            let dialog = rfd::FileDialog::new();
            let picked = match kind {
                PickKind::Profile => dialog.add_filter("Profile", &["toml"]).pick_file(),
                PickKind::Folder => dialog.pick_folder(),
                PickKind::SaveEvents => {
                    dialog.add_filter("JSON lines", &["jsonl"]).set_file_name("events.jsonl").save_file()
                }
            };
            if let Some(path) = picked {
                *value = path.display().to_string();
            }
        }
    });
}

/// A region drawn over a screenshot.
struct Region {
    rect: PixelRect,
    color: Color32,
    label: String,
    selected: bool,
    /// Which field it is, for the caller.
    index: usize,
}

impl Region {
    fn new(rect: PixelRect, name: &str, value: Option<String>, looked: bool, selected: bool) -> Self {
        let (color, label) = match (value, looked) {
            (Some(v), _) => (GREEN, format!("{name} = {v}")),
            (None, true) => (RED, format!("{name}: not read")),
            (None, false) => (GREY, format!("{name}: skipped (not showing)")),
        };
        Self { rect, color, label, selected, index: 0 }
    }
}

/// Draws a screenshot (`size` in pixels) with each view in blue and each
/// region in its colour. Returns the region clicked, if any.
fn screen_view(
    ui: &mut egui::Ui,
    texture: &TextureHandle,
    size: [u32; 2],
    max: Vec2,
    views: &[PixelRect],
    regions: &[Region],
) -> Option<usize> {
    let (w, h) = (size[0] as f32, size[1] as f32);
    let scale = (max.x / w).min(max.y / h).min(1.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(w * scale, h * scale), Sense::click());
    let painter = ui.painter_at(rect);
    painter.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    let on_screen = |r: PixelRect| {
        Rect::from_min_size(
            rect.min + Vec2::new(r.x as f32 * scale, r.y as f32 * scale),
            Vec2::new(r.w as f32 * scale, r.h as f32 * scale),
        )
    };
    for view in views {
        painter.rect_stroke(on_screen(*view), 0.0, Stroke::new(2.0, BLUE), StrokeKind::Inside);
    }
    for r in regions.iter().filter(|r| !r.selected) {
        painter.rect_stroke(on_screen(r.rect), 0.0, Stroke::new(1.5, r.color), StrokeKind::Outside);
    }
    for r in regions.iter().filter(|r| r.selected) {
        painter.rect_stroke(on_screen(r.rect), 0.0, Stroke::new(3.0, YELLOW), StrokeKind::Outside);
    }
    // The smallest region under the pointer (regions can nest).
    let pick = |pos: Pos2| {
        regions
            .iter()
            .enumerate()
            .filter(|(_, r)| on_screen(r.rect).expand(3.0).contains(pos))
            .min_by_key(|(_, r)| r.rect.w * r.rect.h)
            .map(|(i, _)| i)
    };
    let clicked = if response.clicked() { response.interact_pointer_pos().and_then(pick) } else { None };
    if let Some(i) = response.hover_pos().and_then(pick) {
        response.on_hover_text_at_pointer(&regions[i].label);
    }
    clicked
}

/// A small image scaled up to fit `max`, by whole steps so pixels stay sharp
/// (scaled down instead if it is bigger).
fn zoomed(ui: &mut egui::Ui, texture: &TextureHandle, max: Vec2) {
    let size = texture.resolution_vec2();
    let fit = (max.x / size.x).min(max.y / size.y);
    let zoom = if fit >= 1.0 { fit.floor().min(8.0) } else { fit };
    ui.image((texture.id(), size * zoom));
}

fn start_download(dir: PathBuf, ctx: egui::Context) -> Arc<Mutex<Download>> {
    let state = Arc::new(Mutex::new(Download::default()));
    let shared = state.clone();
    thread::spawn(move || {
        let result = models::download(&dir, |file, got, size| {
            let mut d = shared.lock().unwrap();
            d.file = file.to_string();
            d.got = got;
            d.size = size;
            ctx.request_repaint();
        });
        shared.lock().unwrap().done = Some(result.map_err(|e| format!("{e:#}")));
        ctx.request_repaint();
    });
    state
}

fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

/// "1:05" for 65 seconds.
fn clock(t: f64) -> String {
    let s = t.max(0.0) as u64;
    format!("{:>3}:{:02}", s / 60, s % 60)
}
