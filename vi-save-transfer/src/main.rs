//! VI Save Transfer: moves game saves between decrypted PS5 saves and the
//! LARP (CNF) launcher.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod asav;
mod saves;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use eframe::egui::{self, Align, Color32, CornerRadius, FontId, Layout, Margin, RichText, Stroke, Vec2};
use saves::{LarpSlot, Ps5Save};
use serde::{Deserialize, Serialize};

const VERSION: &str = env!("CARGO_PKG_VERSION");

// Colours.
const BG: Color32 = Color32::from_rgb(0x0e, 0x12, 0x17);
const SIDE: Color32 = Color32::from_rgb(0x12, 0x17, 0x1e);
const CARD: Color32 = Color32::from_rgb(0x16, 0x1c, 0x24);
const FIELD: Color32 = Color32::from_rgb(0x0c, 0x10, 0x15);
const LINE: Color32 = Color32::from_rgb(0x2a, 0x32, 0x3d);
const TEXT: Color32 = Color32::from_rgb(0xe6, 0xea, 0xef);
const MUTED: Color32 = Color32::from_rgb(0x8d, 0x96, 0xa3);
const RED: Color32 = Color32::from_rgb(0xec, 0x45, 0x7a);
const RED_DARK: Color32 = Color32::from_rgb(0x3e, 0x14, 0x28);
const RED_TEXT: Color32 = Color32::from_rgb(0xff, 0x8f, 0xb4);
const GREEN: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x7a);

// ---------------------------------------------------------------- settings

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Settings {
    /// The CNF launcher's save folder (or the CNF folder; the slots are found).
    cnf_saves: String,
    /// The folder with the extracted, decrypted PS5 saves.
    ps5_saves: String,
    /// Where PS5 -> LARP writes, unless `out_is_cnf`.
    ps5_to_larp_out: String,
    out_is_cnf: bool,
    /// Where LARP -> PS5 writes.
    larp_to_ps5_out: String,
    /// Save times as 24-hour (military) time; 12-hour with AM/PM otherwise.
    clock_24h: bool,
    /// Lists sorted oldest save first; newest first otherwise.
    oldest_first: bool,
}

fn settings_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| {
        std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf))
    });
    base.unwrap_or_default().join("VI Save Transfer").join("settings.json")
}

impl Settings {
    fn load() -> Settings {
        std::fs::read_to_string(settings_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Settings { out_is_cnf: true, ..Default::default() })
    }
    fn save(&self) {
        let p = settings_path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }
    /// The folder holding the LARP slots, found from what was set.
    fn cnf_dir(&self) -> Option<PathBuf> {
        let p = PathBuf::from(self.cnf_saves.trim());
        if self.cnf_saves.trim().is_empty() || !p.is_dir() {
            return None;
        }
        saves::resolve_larp_saves(&p).or(Some(p))
    }
    fn ps5_dir(&self) -> Option<PathBuf> {
        let p = PathBuf::from(self.ps5_saves.trim());
        (!self.ps5_saves.trim().is_empty() && p.is_dir()).then_some(p)
    }
    fn larp_out(&self) -> Option<PathBuf> {
        if self.out_is_cnf {
            return self.cnf_dir();
        }
        let p = self.ps5_to_larp_out.trim();
        (!p.is_empty()).then(|| PathBuf::from(p))
    }
    fn ps5_out(&self) -> Option<PathBuf> {
        let p = self.larp_to_ps5_out.trim();
        (!p.is_empty()).then(|| PathBuf::from(p))
    }
}

// ---------------------------------------------------------------- jobs

#[derive(Default)]
struct Progress {
    done: usize,
    total: usize,
    current: String,
    finished: bool,
    lines: Vec<(bool, String)>,
}

enum Work {
    ToLarp(Vec<Ps5Save>),
    ToPs5(Vec<LarpSlot>),
}

fn run(work: Work, settings: Settings, progress: Arc<Mutex<Progress>>, ctx: egui::Context) {
    let log = |ok: bool, s: String| {
        progress.lock().unwrap().lines.push((ok, s));
        ctx.request_repaint();
    };
    let step = |name: &str| {
        let mut p = progress.lock().unwrap();
        p.current = name.to_string();
        drop(p);
        ctx.request_repaint();
    };
    let tick = || {
        progress.lock().unwrap().done += 1;
        ctx.request_repaint();
    };
    match work {
        Work::ToLarp(list) => {
            let Some(out) = settings.larp_out() else {
                log(false, "PS5 to LARP: no output folder set (Options).".into());
                return;
            };
            let cnf = settings.cnf_dir();
            let mut used = saves::larp_ids(&out);
            if let Some(c) = &cnf {
                used.extend(saves::larp_ids(c));
            }
            let mut templates: Vec<&Path> = Vec::new();
            if let Some(c) = &cnf {
                templates.push(c);
            }
            templates.push(&out);
            for s in &list {
                step(&s.display);
                let r = saves::allocate(s.id, &mut used).and_then(|id| saves::ps5_to_larp(s, &out, &templates, id).map(|p| (id, p)));
                match r {
                    Ok((id, _)) => log(true, format!("PS5 to LARP: \"{}\" ({}) -> SARC{id:04}", s.display, id_text(s.id))),
                    Err(e) => log(false, format!("PS5 to LARP: \"{}\" failed: {e}", s.display)),
                }
                tick();
            }
        }
        Work::ToPs5(list) => {
            let Some(out) = settings.ps5_out() else {
                log(false, "LARP to PS5: no output folder set (Options).".into());
                return;
            };
            let Some(ps5) = settings.ps5_dir() else {
                log(false, "LARP to PS5: set the decrypted PS5 saves folder first (Options); one of its saves is the template.".into());
                return;
            };
            let Some(template) = ps5_template(&ps5) else {
                log(false, "LARP to PS5: no decrypted PS5 save with chives.dat, chives.json and sce_sys was found to use as a template.".into());
                return;
            };
            if let Err(e) = std::fs::create_dir_all(&out) {
                log(false, format!("LARP to PS5: cannot create {}: {e}", out.display()));
                return;
            }
            let mut used: HashSet<u32> = saves::ps5_ids(&ps5);
            used.extend(saves::ps5_ids(&out));
            for s in &list {
                step(&s.display);
                let r = saves::allocate(Some(s.id), &mut used).and_then(|id| saves::larp_to_ps5(s, &out, &template, id).map(|p| (id, p)));
                match r {
                    Ok((id, _)) => log(true, format!("LARP to PS5: \"{}\" (SARC{:04}) -> sdimg_SAVEDATASARC{id:04}", s.display, s.id)),
                    Err(e) => log(false, format!("LARP to PS5: \"{}\" failed: {e}", s.display)),
                }
                tick();
            }
        }
    }
}

fn ps5_template(dir: &Path) -> Option<Ps5Save> {
    saves::scan_ps5(dir).into_iter().find(|s| {
        let f = &s.folder;
        f.join("chives.dat").is_file() && f.join("chives.json").is_file() && f.join("sce_sys").join("param.sfo").is_file() && f.join("sce_sys").join("keystone").is_file()
    })
}

fn id_text(id: Option<u32>) -> String {
    id.map(|i| format!("SARC{i:04}")).unwrap_or_else(|| "no number".into())
}

// ---------------------------------------------------------------- formatting

fn size_text(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1} MB", b as f64 / (1u64 << 20) as f64)
    } else {
        format!("{} KB", b.div_ceil(1024))
    }
}

/// A save time in this PC's time zone: `Dec 9, 2026  10:55 PM`, or
/// `Dec 9, 2026  22:55` in 24-hour time.
fn date_text(t: Option<SystemTime>, clock_24h: bool) -> String {
    let Some(t) = t else { return "—".into() };
    let local: chrono::DateTime<chrono::Local> = t.into();
    local.format(if clock_24h { "%b %-d, %Y  %H:%M" } else { "%b %-d, %Y  %-I:%M %p" }).to_string()
}

/// This PC's offset from UTC now, as `UTC−05:00`.
fn zone_text() -> String {
    let secs = chrono::Local::now().offset().local_minus_utc();
    let (sign, a) = if secs < 0 { ('−', -secs) } else { ('+', secs) };
    format!("UTC{sign}{:02}:{:02}", a / 3600, a % 3600 / 60)
}

fn open_folder(p: &Path) {
    let _ = std::fs::create_dir_all(p);
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(p).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(p).spawn();
}

// ---------------------------------------------------------------- app

#[derive(PartialEq, Clone, Copy)]
enum Page {
    ToLarp,
    ToPs5,
    Options,
}

struct App {
    page: Page,
    settings: Settings,
    ps5: Vec<(Ps5Save, bool)>,
    larp: Vec<(LarpSlot, bool)>,
    /// LARP slots already in the CNF/output folders, PS5 numbers already used.
    larp_used: HashSet<u32>,
    ps5_used: HashSet<u32>,
    job: Option<(Page, Arc<Mutex<Progress>>)>,
    last: Option<(Page, Arc<Mutex<Progress>>)>,
    log: Vec<(bool, String)>,
    log_open: bool,
    logo: Option<egui::TextureHandle>,
}

impl App {
    fn new(cc: &eframe::CreationContext) -> App {
        style(&cc.egui_ctx);
        let mut app = App {
            page: Page::ToLarp,
            settings: Settings::load(),
            ps5: Vec::new(),
            larp: Vec::new(),
            larp_used: HashSet::new(),
            ps5_used: HashSet::new(),
            job: None,
            last: None,
            log: Vec::new(),
            log_open: false,
            logo: None,
        };
        if app.settings.cnf_saves.is_empty() && app.settings.ps5_saves.is_empty() {
            app.page = Page::Options;
        }
        app.rescan();
        app
    }

    fn rescan(&mut self) {
        let keep_ps5: HashSet<PathBuf> = self.ps5.iter().filter(|x| x.1).map(|x| x.0.body.clone()).collect();
        let keep_larp: HashSet<PathBuf> = self.larp.iter().filter(|x| x.1).map(|x| x.0.file0.clone()).collect();
        self.ps5 = self.settings.ps5_dir().map(|d| saves::scan_ps5(&d)).unwrap_or_default().into_iter().map(|s| {
            let sel = keep_ps5.contains(&s.body);
            (s, sel)
        }).collect();
        self.larp = self.settings.cnf_dir().map(|d| saves::scan_larp(&d)).unwrap_or_default().into_iter().map(|s| {
            let sel = keep_larp.contains(&s.file0);
            (s, sel)
        }).collect();
        self.larp_used.clear();
        if let Some(d) = self.settings.cnf_dir() {
            self.larp_used.extend(saves::larp_ids(&d));
        }
        if let Some(d) = self.settings.larp_out() {
            self.larp_used.extend(saves::larp_ids(&d));
        }
        self.ps5_used.clear();
        if let Some(d) = self.settings.ps5_dir() {
            self.ps5_used.extend(saves::ps5_ids(&d));
        }
        if let Some(d) = self.settings.ps5_out() {
            self.ps5_used.extend(saves::ps5_ids(&d));
        }
    }

    fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn start(&mut self, page: Page, work: Work, ctx: &egui::Context) {
        let total = match &work {
            Work::ToLarp(l) => l.len(),
            Work::ToPs5(l) => l.len(),
        };
        let progress = Arc::new(Mutex::new(Progress { total, ..Default::default() }));
        let (p, s, c) = (progress.clone(), self.settings.clone(), ctx.clone());
        std::thread::spawn(move || {
            run(work, s, p.clone(), c.clone());
            p.lock().unwrap().finished = true;
            c.request_repaint();
        });
        self.job = Some((page, progress));
    }

    fn poll(&mut self) {
        let Some((page, p)) = &self.job else { return };
        let finished = p.lock().unwrap().finished;
        if finished {
            let (page, p) = (*page, p.clone());
            let lines = p.lock().unwrap().lines.clone();
            self.log.extend(lines);
            self.job = None;
            self.last = Some((page, p));
            self.ps5.iter_mut().for_each(|x| x.1 = false);
            self.larp.iter_mut().for_each(|x| x.1 = false);
            self.rescan();
        }
    }
}

/// Segoe UI on Windows (the system's own look), egui's fonts behind it.
fn fonts(ctx: &egui::Context) {
    let Some(dir) = std::env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts")) else { return };
    let mut f = egui::FontDefinitions::default();
    let mut add = |name: &str, file: &str| {
        let Ok(bytes) = std::fs::read(dir.join(file)) else { return false };
        f.font_data.insert(name.to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
        true
    };
    if add("segoe", "segoeui.ttf") {
        f.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "segoe".to_owned());
    }
    if add("segoe-symbol", "seguisym.ttf") {
        f.families.entry(egui::FontFamily::Proportional).or_default().push("segoe-symbol".to_owned());
    }
    ctx.set_fonts(f);
}

fn style(ctx: &egui::Context) {
    fonts(ctx);
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = FIELD;
    v.faint_bg_color = Color32::from_rgb(0x1a, 0x21, 0x2a);
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = RED;
    v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.hyperlink_color = RED_TEXT;
    let r = CornerRadius::same(4);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.inactive.bg_fill = Color32::from_rgb(0x1d, 0x24, 0x2e);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x1d, 0x24, 0x2e);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x26, 0x2e, 0x3a);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x26, 0x2e, 0x3a);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, RED);
    v.widgets.active.bg_fill = RED_DARK;
    v.widgets.active.weak_bg_fill = RED_DARK;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, RED);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.animation_time = 0.0;
        s.spacing.item_spacing = Vec2::new(8.0, 8.0);
        s.spacing.button_padding = Vec2::new(14.0, 7.0);
        s.spacing.interact_size.y = 30.0;
        // A solid bar beside the content, not a floating one over it.
        s.spacing.scroll = egui::style::ScrollStyle { bar_width: 10.0, ..egui::style::ScrollStyle::solid() };
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(15.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(15.0));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.5));
        s.text_styles.insert(egui::TextStyle::Heading, FontId::proportional(28.0));
    });
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, LINE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
}

fn caps(ui: &mut egui::Ui, s: &str) {
    ui.label(RichText::new(s).size(13.5_f32).strong().color(MUTED));
}

/// The time column's heading with its sort arrow (down: newest first);
/// a click on either flips the order.
fn time_heading(ui: &mut egui::Ui, oldest_first: &mut bool) -> bool {
    ui.horizontal(|ui| {
        let t = ui.add(egui::Button::new(RichText::new("SAVED IN GAME").size(13.5_f32).strong().color(MUTED)).frame(false));
        let (r, p) = ui.allocate_painter(Vec2::splat(14.0), egui::Sense::click());
        let c = r.rect.center();
        let tri = if *oldest_first {
            vec![c + Vec2::new(-5.0, 3.0), c + Vec2::new(5.0, 3.0), c + Vec2::new(0.0, -4.0)]
        } else {
            vec![c + Vec2::new(-5.0, -3.0), c + Vec2::new(5.0, -3.0), c + Vec2::new(0.0, 4.0)]
        };
        let colour = if r.hovered() || t.hovered() { TEXT } else { MUTED };
        p.add(egui::Shape::convex_polygon(tri, colour, Stroke::NONE));
        let clicked = r.clicked() || t.clicked();
        if clicked {
            *oldest_first = !*oldest_first;
        }
        (r | t).on_hover_text(if *oldest_first { "Oldest first: click for newest first" } else { "Newest first: click for oldest first" });
        clicked
    })
    .inner
}

/// Display order of `times`: by save time, newest first unless
/// `oldest_first`; saves without a time last.
fn time_order(times: impl Iterator<Item = Option<SystemTime>>, oldest_first: bool) -> Vec<usize> {
    let times: Vec<_> = times.collect();
    let mut order: Vec<usize> = (0..times.len()).collect();
    order.sort_by(|&a, &b| match (times[a], times[b]) {
        (Some(x), Some(y)) if oldest_first => x.cmp(&y),
        (Some(x), Some(y)) => y.cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    order
}

fn red_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let b = egui::Button::new(RichText::new(text).color(Color32::WHITE).strong())
        .fill(if enabled { RED } else { Color32::from_rgb(0x4a, 0x26, 0x36) })
        .stroke(Stroke::NONE)
        .min_size(Vec2::new(150.0, 36.0));
    ui.add_enabled(enabled, b)
}

fn nav(ui: &mut egui::Ui, text: &str, selected: bool) -> bool {
    let (fill, stroke) = if selected { (RED_DARK, Stroke::new(1.5_f32, RED)) } else { (Color32::from_rgb(0x18, 0x1e, 0x27), Stroke::new(1.0_f32, LINE)) };
    let b = egui::Button::new(RichText::new(text).size(16.0_f32).color(TEXT))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(ui.available_width(), 44.0));
    ui.add(b).clicked()
}

/// A folder field: label, help line, text box, Browse.
fn folder_row(ui: &mut egui::Ui, label: &str, help: &str, value: &mut String, enabled: bool) -> bool {
    let mut changed = false;
    ui.label(RichText::new(label).size(16.0_f32).strong());
    ui.label(RichText::new(help).color(MUTED).size(13.0_f32));
    ui.horizontal(|ui| {
        let w = ui.available_width() - 136.0;
        let r = ui.add_enabled(enabled, egui::TextEdit::singleline(value).desired_width(w).margin(Margin::symmetric(10, 7)).hint_text("Choose a folder"));
        changed |= r.lost_focus() || r.changed();
        if ui.add_enabled(enabled, egui::Button::new("Browse").min_size(Vec2::new(100.0, 34.0))).clicked() {
            let mut dlg = rfd::FileDialog::new();
            if Path::new(value.trim()).is_dir() {
                dlg = dlg.set_directory(value.trim());
            }
            if let Some(p) = dlg.pick_folder() {
                *value = p.display().to_string();
                changed = true;
            }
        }
    });
    changed
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();

        // ---- sidebar
        egui::SidePanel::left("side")
            .exact_width(240.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(SIDE).inner_margin(Margin::same(18)).stroke(Stroke::new(1.0_f32, LINE)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let logo = self.logo.get_or_insert_with(|| {
                        let img = egui::ColorImage::from_rgba_unmultiplied([128, 128], ICON);
                        ctx.load_texture("logo", img, egui::TextureOptions::LINEAR)
                    });
                    ui.add(egui::Image::new((logo.id(), Vec2::splat(56.0))));
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.label(RichText::new("VI Save Transfer").size(19.0_f32).strong());
                        ui.label(RichText::new("PS5 and LARP saves").color(MUTED));
                    });
                });
                ui.add_space(22.0);
                for (p, t) in [(Page::ToLarp, "PS5 to LARP"), (Page::ToPs5, "LARP to PS5"), (Page::Options, "Options")] {
                    if nav(ui, t, self.page == p) {
                        self.page = p;
                        if p != Page::Options {
                            self.rescan();
                        }
                    }
                }
                // The status card and version, pinned to the bottom of the sidebar.
                egui::TopBottomPanel::bottom("status").frame(egui::Frame::new()).show_separator_line(false).show_inside(ui, |ui| {
                    let (dot, text, sub) = if self.busy() {
                        (RED, "Converting…".to_string(), "Please wait".to_string())
                    } else if self.settings.cnf_dir().is_none() || self.settings.ps5_dir().is_none() {
                        (MUTED, "Not set up".to_string(), "Set the folders in Options".to_string())
                    } else {
                        (GREEN, "Ready".to_string(), format!("{} PS5 · {} LARP saves", self.ps5.len(), self.larp.len()))
                    };
                    egui::Frame::new().fill(Color32::from_rgb(0x18, 0x1e, 0x27)).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (r, p) = ui.allocate_painter(Vec2::splat(12.0), egui::Sense::hover());
                            p.circle_filled(r.rect.center(), 5.0, dot);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(text).strong());
                                ui.label(RichText::new(sub).color(MUTED).size(12.5_f32));
                            });
                        });
                    });
                    ui.label(RichText::new(format!("v{VERSION}")).color(MUTED).size(12.5_f32));
                });
            });

        // ---- activity log
        egui::TopBottomPanel::bottom("log")
            .frame(egui::Frame::new().fill(SIDE).inner_margin(Margin::symmetric(18, 8)).stroke(Stroke::new(1.0_f32, LINE)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (r, p) = ui.allocate_painter(Vec2::splat(14.0), egui::Sense::click());
                    let c = r.rect.center();
                    let tri = if self.log_open {
                        vec![c + Vec2::new(-5.0, -3.0), c + Vec2::new(5.0, -3.0), c + Vec2::new(0.0, 4.0)]
                    } else {
                        vec![c + Vec2::new(-3.0, -5.0), c + Vec2::new(4.0, 0.0), c + Vec2::new(-3.0, 5.0)]
                    };
                    p.add(egui::Shape::convex_polygon(tri, MUTED, Stroke::NONE));
                    let t = ui.add(egui::Button::new(RichText::new("ACTIVITY LOG").strong().color(MUTED)).frame(false));
                    if r.clicked() || t.clicked() {
                        self.log_open = !self.log_open;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Copy").clicked() {
                            ctx.copy_text(self.log.iter().map(|l| l.1.clone()).collect::<Vec<_>>().join("\n"));
                        }
                        if ui.button("Clear").clicked() {
                            self.log.clear();
                        }
                    });
                });
                if self.log_open {
                    egui::ScrollArea::vertical().max_height(150.0).stick_to_bottom(true).show(ui, |ui| {
                        if self.log.is_empty() {
                            ui.label(RichText::new("Nothing yet.").color(MUTED));
                        }
                        for (ok, l) in &self.log {
                            ui.label(RichText::new(l).color(if *ok { TEXT } else { RED_TEXT }).size(13.5_f32));
                        }
                    });
                }
            });

        // ---- page
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG))
            .show(ctx, |ui| {
                // The page's margin is inside the scroll area, so the scroll bar runs
                // along the window's right edge, as on a web page.
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(Margin::symmetric(32, 24)).show(ui, |ui| match self.page {
                        Page::ToLarp => self.page_to_larp(ui, ctx),
                        Page::ToPs5 => self.page_to_ps5(ui, ctx),
                        Page::Options => self.page_options(ui),
                    });
                });
            });
    }
}

impl App {
    fn title(ui: &mut egui::Ui, title: &str, sub: &str) {
        ui.heading(RichText::new(title).strong());
        ui.label(RichText::new(sub).color(MUTED).size(15.5_f32));
        ui.add_space(14.0);
    }

    /// The convert row: button, progress, open folder.
    fn action_row(&mut self, ui: &mut egui::Ui, page: Page, count: usize, out: Option<PathBuf>) -> bool {
        let mut go = false;
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let label = if count == 1 { "Convert 1 save".to_string() } else { format!("Convert {count} saves") };
            if red_button(ui, &label, count > 0 && !self.busy() && out.is_some()).clicked() {
                go = true;
            }
            let shown = self.job.as_ref().filter(|j| j.0 == page).or(self.last.as_ref().filter(|j| j.0 == page));
            if let Some((_, p)) = shown {
                let p = p.lock().unwrap();
                let frac = if p.total == 0 { 1.0 } else { p.done as f32 / p.total as f32 };
                let failed = p.lines.iter().filter(|l| !l.0).count();
                let text = if !p.finished {
                    format!("{}/{} · {}", p.done, p.total, p.current)
                } else if failed > 0 {
                    format!("Done · {} converted, {failed} failed (see the log)", p.total.saturating_sub(failed))
                } else {
                    format!("Done · {} converted", p.done)
                };
                ui.add(egui::ProgressBar::new(frac).desired_width(ui.available_width() - 190.0).fill(RED).text(RichText::new(text).color(Color32::WHITE)));
            } else {
                ui.label(RichText::new("Select saves, then press Convert.").color(MUTED));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(out.is_some(), egui::Button::new("Open output folder").min_size(Vec2::new(170.0, 36.0))).clicked() {
                    if let Some(o) = &out {
                        open_folder(o);
                    }
                }
            });
        });
        if let Some(o) = &out {
            ui.label(RichText::new(format!("Output: {}", o.display())).color(MUTED).size(12.5_f32));
        } else {
            ui.label(RichText::new("Output: not set (Options)").color(RED_TEXT).size(12.5_f32));
        }
        go
    }

    fn page_to_larp(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let clock_24h = self.settings.clock_24h;
        Self::title(ui, "PS5 to LARP", "Turn decrypted PS5 saves into LARP save slots. Each gets a free SARC number; existing slots are never overwritten.");
        if self.settings.ps5_dir().is_none() {
            card(ui, |ui| {
                ui.label(RichText::new("Set the folder with your decrypted PS5 saves in Options.").color(RED_TEXT));
            });
            return;
        }
        // The numbers the selected saves will get, in list order.
        let mut used = self.larp_used.clone();
        let preview: Vec<Option<u32>> = self.ps5.iter().map(|(s, sel)| if *sel { saves::allocate(s.id, &mut used).ok() } else { None }).collect();
        let busy = self.busy();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                caps(ui, "DECRYPTED PS5 SAVES");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(!busy, egui::Button::new("Rescan")).clicked() {
                        self.rescan();
                    }
                    if ui.add_enabled(!busy, egui::Button::new("Select none")).clicked() {
                        self.ps5.iter_mut().for_each(|x| x.1 = false);
                    }
                    if ui.add_enabled(!busy, egui::Button::new("Select all")).clicked() {
                        self.ps5.iter_mut().for_each(|x| x.1 = true);
                    }
                });
            });
            ui.add_space(6.0);
            if self.ps5.is_empty() {
                ui.label(RichText::new("No decrypted PS5 saves found in that folder (a save folder holds a SARCnnnn file).").color(MUTED));
                return;
            }
            egui::Grid::new("ps5").num_columns(6).spacing(Vec2::new(22.0, 10.0)).striped(true).show(ui, |ui| {
                for h in ["", "SAVE NAME", "PS5 SAVE", "NEW LARP SLOT", "SIZE"] {
                    caps(ui, h);
                }
                if time_heading(ui, &mut self.settings.oldest_first) {
                    self.settings.save();
                }
                ui.end_row();
                for i in time_order(self.ps5.iter().map(|x| x.0.saved), self.settings.oldest_first) {
                    let ((s, sel), new) = (&mut self.ps5[i], &preview[i]);
                    ui.add_enabled(!busy, egui::Checkbox::without_text(sel));
                    ui.label(RichText::new(&s.display).strong());
                    ui.label(id_text(s.id));
                    ui.label(match new {
                        Some(n) if Some(*n) != s.id => RichText::new(format!("SARC{n:04}  (renumbered)")).color(RED_TEXT),
                        Some(n) => RichText::new(format!("SARC{n:04}")),
                        None => RichText::new("—").color(MUTED),
                    });
                    ui.label(size_text(s.size));
                    ui.label(RichText::new(date_text(s.saved, clock_24h)).color(MUTED));
                    ui.end_row();
                }
            });
            ui.add_space(4.0);
            let taken: Vec<String> = {
                let mut v: Vec<u32> = self.larp_used.iter().copied().collect();
                v.sort();
                v.iter().map(|n| format!("{n:04}")).collect()
            };
            ui.label(RichText::new(if taken.is_empty() { "No LARP slots taken yet.".to_string() } else { format!("LARP slots already taken: SARC {}", taken.join(", ")) }).color(MUTED).size(12.5_f32));
            let count = self.ps5.iter().filter(|x| x.1).count();
            let out = self.settings.larp_out();
            if self.action_row(ui, Page::ToLarp, count, out) {
                let list = self.ps5.iter().filter(|x| x.1).map(|x| x.0.clone()).collect();
                self.start(Page::ToLarp, Work::ToLarp(list), ctx);
            }
        });
    }

    fn page_to_ps5(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let clock_24h = self.settings.clock_24h;
        Self::title(ui, "LARP to PS5", "Turn LARP save slots into decrypted PS5 save folders, ready for GarlicTransfer to encrypt and upload.");
        if self.settings.cnf_dir().is_none() {
            card(ui, |ui| {
                ui.label(RichText::new("Set the CNF launcher save folder in Options.").color(RED_TEXT));
            });
            return;
        }
        let mut used = self.ps5_used.clone();
        let preview: Vec<Option<u32>> = self.larp.iter().map(|(s, sel)| if *sel { saves::allocate(Some(s.id), &mut used).ok() } else { None }).collect();
        let busy = self.busy();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                caps(ui, "LARP SAVE SLOTS");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(!busy, egui::Button::new("Rescan")).clicked() {
                        self.rescan();
                    }
                    if ui.add_enabled(!busy, egui::Button::new("Select none")).clicked() {
                        self.larp.iter_mut().for_each(|x| x.1 = false);
                    }
                    if ui.add_enabled(!busy, egui::Button::new("Select all")).clicked() {
                        self.larp.iter_mut().for_each(|x| x.1 = true);
                    }
                });
            });
            ui.add_space(6.0);
            if self.larp.is_empty() {
                ui.label(RichText::new("No LARP save slots found in the CNF save folder.").color(MUTED));
                return;
            }
            egui::Grid::new("larp").num_columns(6).spacing(Vec2::new(22.0, 10.0)).striped(true).show(ui, |ui| {
                for h in ["", "SAVE NAME", "LARP SLOT", "NEW PS5 SAVE", "SIZE"] {
                    caps(ui, h);
                }
                if time_heading(ui, &mut self.settings.oldest_first) {
                    self.settings.save();
                }
                ui.end_row();
                for i in time_order(self.larp.iter().map(|x| x.0.saved), self.settings.oldest_first) {
                    let ((s, sel), new) = (&mut self.larp[i], &preview[i]);
                    ui.add_enabled(!busy, egui::Checkbox::without_text(sel));
                    ui.label(RichText::new(&s.display).strong().color(TEXT));
                    ui.label(format!("SARC{:04}", s.id));
                    ui.label(match new {
                        Some(n) if *n != s.id => RichText::new(format!("SARC{n:04}  (renumbered)")).color(RED_TEXT),
                        Some(n) => RichText::new(format!("SARC{n:04}")),
                        None => RichText::new("—").color(MUTED),
                    });
                    ui.label(size_text(s.size));
                    ui.label(RichText::new(date_text(s.saved, clock_24h)).color(MUTED));
                    ui.end_row();
                }
            });
            let count = self.larp.iter().filter(|x| x.1).count();
            let out = self.settings.ps5_out();
            if self.action_row(ui, Page::ToPs5, count, out) {
                let list = self.larp.iter().filter(|x| x.1).map(|x| x.0.clone()).collect();
                self.start(Page::ToPs5, Work::ToPs5(list), ctx);
            }
        });
    }

    fn page_options(&mut self, ui: &mut egui::Ui) {
        Self::title(ui, "Options", "Where your saves are, and where converted saves go. Saved automatically.");
        let busy = self.busy();
        let mut changed = false;
        card(ui, |ui| {
            caps(ui, "SOURCES");
            ui.add_space(4.0);
            changed |= folder_row(ui, "CNF launcher save folder", "The folder with the SARCnnnn~… slots. Choosing the CNF folder works too: the slots are found inside it.", &mut self.settings.cnf_saves, !busy);
            if let Some(d) = self.settings.cnf_dir() {
                if d != Path::new(self.settings.cnf_saves.trim()) {
                    ui.label(RichText::new(format!("Slots found in: {}", d.display())).color(GREEN).size(12.5_f32));
                }
            } else if !self.settings.cnf_saves.trim().is_empty() {
                ui.label(RichText::new("That folder doesn't exist.").color(RED_TEXT).size(12.5_f32));
            }
            ui.add_space(12.0);
            changed |= folder_row(ui, "Decrypted PS5 saves folder", "The folder holding your extracted, decrypted PS5 save folders (for example sdimg_SAVEDATASARC0002).", &mut self.settings.ps5_saves, !busy);
        });
        ui.add_space(14.0);
        card(ui, |ui| {
            caps(ui, "OUTPUTS");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                changed |= ui.add_enabled(!busy, egui::Checkbox::new(&mut self.settings.out_is_cnf, "PS5 to LARP writes straight into the CNF launcher save folder")).changed();
            });
            ui.add_space(4.0);
            changed |= folder_row(ui, "PS5 to LARP output folder", "Where converted LARP slots go when not written into the CNF save folder.", &mut self.settings.ps5_to_larp_out, !busy && !self.settings.out_is_cnf);
            ui.add_space(12.0);
            changed |= folder_row(ui, "LARP to PS5 output folder", "Where converted PS5 save folders go. Encrypt and upload them with GarlicTransfer.", &mut self.settings.larp_to_ps5_out, !busy);
        });
        ui.add_space(14.0);
        card(ui, |ui| {
            caps(ui, "SAVE TIMES");
            ui.add_space(4.0);
            ui.label(RichText::new(format!("Shown in this PC's time zone ({}), as the game recorded them when saving.", zone_text())).color(MUTED));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                changed |= ui.radio_value(&mut self.settings.clock_24h, false, "12-hour (10:55 PM)").changed();
                ui.add_space(16.0);
                changed |= ui.radio_value(&mut self.settings.clock_24h, true, "24-hour (22:55)").changed();
            });
        });
        if changed {
            self.settings.save();
            self.rescan();
        }
    }
}

/// The app icon, 128x128 RGBA (assets/icon.png).
const ICON: &[u8] = include_bytes!("../assets/icon128.rgba");

fn icon() -> egui::IconData {
    egui::IconData { rgba: ICON.to_vec(), width: 128, height: 128 }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("VI Save Transfer")
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([860.0, 560.0])
            .with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native("VI Save Transfer", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
