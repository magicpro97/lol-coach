//! lol-coach overlay (Rust). Spawns `python overlay_engine.py` (coaching stays in Python),
//! shows the latest tips in an always-on-top, always click-through layered window, OCR button
//! (OCR only on press), pause button. TTS: Rust edge-tts WSS + rodio by default (Vietnamese
//! only); set LOL_COACH_TTS=python to let the Python TTSEngine speak instead.
//!
//! Rendering uses no GPU: egui is laid out and tessellated as usual, rasterized on the CPU
//! (raster.rs) and pushed with UpdateLayeredWindow, only when something changed (0 fps idle,
//! at most 30 fps). Input: see win.rs (left button on the header only, via WH_MOUSE_LL).
//!
//! `lol-coach-overlay --bench-tts N` measures the Rust TTS path and exits.
#![cfg_attr(all(not(debug_assertions), not(feature = "console")), windows_subsystem = "windows")]

mod engine;
mod raster;
mod tts;
mod win;

use serde_json::Value;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, IsWindow, KillTimer, PeekMessageW, PostMessageW, SetTimer,
    TranslateMessage, MSG, PM_REMOVE, WM_QUIT, WM_TIMER,
};

use engine::Engine;

const MAX_TIPS: usize = 60;
/// window size in points (logical px)
const W: f32 = 560.0;
const H: f32 = 400.0;
const COLLAPSED: (f32, f32) = (300.0, 44.0);
/// never redraw faster than this (~30 fps), and only when something changed
const MIN_FRAME: Duration = Duration::from_millis(33);
const TIMER_REPAINT: usize = 1;

// ---- text style (edit freely; bg/fonts also from overlay_config.json) ----
/// base tip text size (pt)
const FONT_TIP: f32 = 18.0;
/// size of highlighted things a tip talks about (items, champions, objectives, spells)
const FONT_ENTITY: f32 = 21.0;
const FONT_TIME: f32 = 12.0;
const FONT_TITLE: f32 = 17.0;
const FONT_BUTTON: f32 = 15.0;
/// background opacity of the panel (was 0.88; ~10% lighter by default)
const BG_ALPHA: f32 = 0.78;
/// soft drop shadow under tip text so it stays readable over the game
const SHADOW: egui::Color32 = egui::Color32::from_rgba_premultiplied(0, 0, 0, 220);
/// highlight colours by kind (sent by overlay_engine.py as tip "parts")
fn kind_color(kind: &str) -> Option<egui::Color32> {
    Some(match kind {
        "item" => egui::Color32::from_rgb(255, 215, 0),       // #FFD700 gold
        "champion" => egui::Color32::from_rgb(88, 214, 255),  // #58D6FF cyan
        "objective" => egui::Color32::from_rgb(255, 92, 122), // #FF5C7A red-pink
        "spell" => egui::Color32::from_rgb(124, 255, 138),    // #7CFF8A green
        _ => return None,
    })
}

static LOG: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();

/// ISO 8601 local time with offset, same format as logutil.log.
pub fn log(msg: &str) {
    let line = format!("{} {msg}", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%:z"));
    eprintln!("{line}");
    let f = LOG.get_or_init(|| {
        Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(engine::log_dir().join("overlay_rs.log")).ok())
    });
    if let Some(f) = f.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

/// overlay_config.json next to overlay_engine.py (all keys optional):
/// {"bg_alpha": 0.78, "font_tip": 18, "font_entity": 21, "header_requires_ctrl": false}
#[derive(Clone)]
struct Config {
    bg_alpha: f32,
    font_tip: f32,
    font_entity: f32,
    header_requires_ctrl: bool,
}

impl Config {
    fn path() -> Option<std::path::PathBuf> {
        engine::find_engine_dir().map(|d| d.join("overlay_config.json"))
    }
    fn load() -> Config {
        let mut c = Config { bg_alpha: BG_ALPHA, font_tip: FONT_TIP, font_entity: FONT_ENTITY, header_requires_ctrl: false };
        if let Some(v) = Config::path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
            let f = |k: &str, d: f32| v[k].as_f64().map(|x| x as f32).unwrap_or(d);
            c.bg_alpha = f("bg_alpha", c.bg_alpha).clamp(0.0, 1.0);
            c.font_tip = f("font_tip", c.font_tip).clamp(8.0, 48.0);
            c.font_entity = f("font_entity", c.font_entity).clamp(8.0, 56.0);
            c.header_requires_ctrl = v["header_requires_ctrl"].as_bool().unwrap_or(false);
        }
        c
    }
    fn save(&self) {
        let Some(p) = Config::path() else { return };
        let mut v = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(serde_json::json!({}));
        v["bg_alpha"] = serde_json::json!((self.bg_alpha * 100.0).round() / 100.0);
        v["font_tip"] = serde_json::json!(self.font_tip);
        v["font_entity"] = serde_json::json!(self.font_entity);
        v["header_requires_ctrl"] = serde_json::json!(self.header_requires_ctrl);
        if let Err(e) = std::fs::write(&p, serde_json::to_string_pretty(&v).unwrap()) {
            log(&format!("[CONFIG] không ghi được {}: {e}", p.display()));
        }
    }
}

struct Tip {
    when: String,
    text: String,
    /// (segment, kind) display parts; empty = plain text
    parts: Vec<(String, Option<String>)>,
    category: String,
    high: bool,
    error: bool,
}

/// what the UI asked the window to do this frame
#[derive(Default)]
struct Actions {
    close: bool,
    resize: bool,
    drag_start: bool,
}

struct App {
    engine: Option<Engine>,
    rx: Receiver<Value>,
    tts: Option<tts::Tts>,
    tips: VecDeque<Tip>,
    paused: bool,
    in_game: bool,
    engine_dead: Option<String>,
    collapsed: bool,
    rust_tts: bool,
    hwnd: isize,
    cfg: Config,
    /// header bottom edge in points, measured each frame (everything below has no interaction)
    header_h: f32,
}

fn start_engine(hwnd: isize, rust_tts: bool) -> (Result<Engine, String>, Receiver<Value>) {
    let (tx, rx) = channel();
    let _ = hwnd;
    // posts to whatever the current overlay window is (survives a re-created window)
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| unsafe {
        PostMessageW(win::ui_hwnd(), win::WM_APP_WAKE, 0, 0);
    });
    let res = match engine::find_engine_dir() {
        Some(dir) => Engine::spawn(&dir, rust_tts, tx, wake),
        None => Err("không tìm thấy overlay_engine.py (đặt LOL_COACH_DIR)".into()),
    };
    (res, rx)
}

impl App {
    fn restart(&mut self) {
        self.tts = None;
        self.engine = None;
        let (res, rx) = start_engine(self.hwnd, self.rust_tts);
        self.rx = rx;
        match res {
            Ok(e) => {
                if self.rust_tts {
                    self.tts = Some(tts::Tts::start(e.creds_source()));
                }
                self.engine = Some(e);
                self.engine_dead = None;
            }
            Err(e) => {
                log(&format!("[ENGINE] {e}"));
                self.engine_dead = Some(e);
            }
        }
    }

    fn send(&self, cmd: Value) {
        if let Some(e) = &self.engine {
            e.send(cmd);
        }
    }

    fn push(&mut self, text: String, parts: Vec<(String, Option<String>)>, category: String, high: bool, error: bool) {
        self.tips.push_front(Tip { when: chrono::Local::now().format("%H:%M:%S").to_string(), text, parts, category, high, error });
        self.tips.truncate(MAX_TIPS);
    }

    /// returns true if anything visible changed
    fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(v) = self.rx.try_recv() {
            changed = true;
            match v["type"].as_str().unwrap_or("") {
                "tip" => {
                    let text = v["text"].as_str().unwrap_or("").to_string();
                    let prio = v["priority"].as_str().unwrap_or("low");
                    let cat = v["category"].as_str().unwrap_or("general").to_string();
                    if v["say"].as_bool().unwrap_or(false) && !self.paused {
                        if let Some(t) = &self.tts {
                            t.speak(&text, prio, v["tts_category"].as_str());
                        }
                    }
                    let parts = v["parts"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1).and_then(|k| k.as_str()).map(String::from))))
                                .collect()
                        })
                        .unwrap_or_default();
                    self.push(text, parts, cat, prio == "high", false);
                }
                "status" => {
                    self.paused = v["paused"].as_bool().unwrap_or(self.paused);
                    self.in_game = v["in_game"].as_bool().unwrap_or(self.in_game);
                    if self.paused {
                        if let Some(t) = &self.tts {
                            t.flush();
                        }
                    }
                }
                "error" => {
                    let t = format!("[LỖI] {}", v["text"].as_str().unwrap_or("?"));
                    self.push(t, vec![], "error".into(), false, true);
                }
                "exit" => {
                    if self.engine_dead.is_none() {
                        self.engine_dead = Some("engine Python đã dừng (xem lol_coach_logs/overlay_engine.log)".into());
                    }
                }
                _ => changed = false,
            }
        }
        if let Some(e) = self.engine.as_mut() {
            if !e.alive() && self.engine_dead.is_none() {
                self.engine_dead = Some("engine Python đã dừng".into());
                changed = true;
            }
        }
        changed
    }

    fn ui(&mut self, ctx: &egui::Context) -> Actions {
        let mut act = Actions::default();
        let a = (self.cfg.bg_alpha * 255.0).round() as u8;
        let bg = egui::Color32::from_rgba_unmultiplied(13, 17, 23, a);
        // header a bit lighter/bluer than the log so the clickable strip stays recognisable
        let hdr_bg = egui::Color32::from_rgba_unmultiplied(33, 41, 54, a.saturating_add(10));
        let panel = egui::Frame::default().fill(bg).corner_radius(10.0).inner_margin(8.0);
        egui::CentralPanel::default().frame(panel).show(ctx, |ui| {
            ui.style_mut().text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(FONT_BUTTON));
            ui.style_mut().interaction.selectable_labels = false;
            let hdr = egui::Frame::default().fill(hdr_bg).corner_radius(6.0).inner_margin(egui::Margin::symmetric(6, 4));
            hdr.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let title = ui.add(
                        egui::Label::new(egui::RichText::new("⚔ lol-coach").color(GOLD).strong().size(FONT_TITLE))
                            .sense(egui::Sense::click_and_drag()),
                    );
                    act.drag_start |= title.drag_started();
                    let st = if self.engine_dead.is_some() {
                        ("● dừng", egui::Color32::from_rgb(248, 81, 73))
                    } else if self.paused {
                        ("● tạm dừng", egui::Color32::GRAY)
                    } else if self.in_game {
                        ("● trong trận", egui::Color32::from_rgb(63, 185, 80))
                    } else {
                        ("● chờ trận", egui::Color32::from_rgb(139, 148, 158))
                    };
                    ui.label(egui::RichText::new(st.0).color(st.1).size(13.0));
                    // empty space in the header also drags the window
                    let rest = ui.allocate_response(egui::vec2((ui.available_width() - 64.0).max(0.0), 20.0), egui::Sense::click_and_drag());
                    act.drag_start |= rest.drag_started();
                    if ui.add(egui::Button::new("×").frame(false)).clicked() {
                        act.close = true;
                    }
                    if ui.add(egui::Button::new(if self.collapsed { "▢" } else { "—" }).frame(false)).clicked() {
                        self.collapsed = !self.collapsed;
                        act.resize = true;
                    }
                });
                if self.collapsed {
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("📷 OCR").clicked() {
                        self.send(serde_json::json!({"cmd": "ocr"}));
                    }
                    let pl = if self.paused { "▶ Tiếp tục" } else { "⏸ Tạm dừng" };
                    if ui.button(pl).clicked() {
                        self.send(serde_json::json!({"cmd": if self.paused { "resume" } else { "pause" }}));
                    }
                    for n in ["1", "2", "3"] {
                        if ui.button(n).clicked() {
                            self.send(serde_json::json!({"cmd": "choose", "which": n}));
                        }
                    }
                    if ui.button("Reset").clicked() {
                        self.send(serde_json::json!({"cmd": "reset"}));
                    }
                    // background opacity -/+ 5% (saved to overlay_config.json)
                    for (lbl, d) in [("◐−", -0.05f32), ("◐+", 0.05)] {
                        if ui.button(lbl).clicked() {
                            self.cfg.bg_alpha = (self.cfg.bg_alpha + d).clamp(0.0, 1.0);
                            self.cfg.save();
                        }
                    }
                    if self.engine_dead.is_some() && ui.button("⟳ Chạy lại engine").clicked() {
                        self.restart();
                    }
                });
            });
            if self.collapsed {
                self.header_h = f32::MAX; // collapsed: the whole (small) window is header
                return;
            }
            // header ends here: only this strip reacts (left button); the log below never does
            self.header_h = ui.cursor().top();
            if let Some(d) = &self.engine_dead {
                ui.colored_label(egui::Color32::from_rgb(248, 81, 73), d);
            }
            ui.add_space(4.0);
            // log: newest first, plain painted text (no selection, no scrolling, no focus)
            let width = ui.available_width();
            for t in &self.tips {
                if ui.available_height() <= 0.0 {
                    break;
                }
                let base = if t.error {
                    egui::Color32::from_rgb(248, 81, 73)
                } else if t.high {
                    egui::Color32::from_rgb(255, 166, 87)
                } else if t.category == "mayhem" {
                    egui::Color32::from_rgb(210, 168, 255)
                } else if t.category == "system" {
                    egui::Color32::from_rgb(160, 168, 178)
                } else {
                    TEXT
                };
                let fmt = |font_id: egui::FontId, color: egui::Color32| egui::TextFormat { font_id, color, valign: egui::Align::BOTTOM, ..Default::default() };
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = width;
                job.append(&t.when, 0.0, fmt(egui::FontId::monospace(FONT_TIME), egui::Color32::from_rgb(130, 138, 149)));
                job.append(" ", 0.0, fmt(egui::FontId::proportional(self.cfg.font_tip), base));
                if t.parts.is_empty() {
                    job.append(&t.text, 0.0, fmt(egui::FontId::proportional(self.cfg.font_tip), base));
                } else {
                    for (seg, kind) in &t.parts {
                        match kind.as_deref().and_then(kind_color) {
                            Some(c) => job.append(seg, 0.0, fmt(egui::FontId::proportional(self.cfg.font_entity), c)),
                            None => job.append(seg, 0.0, fmt(egui::FontId::proportional(self.cfg.font_tip), base)),
                        }
                    }
                }
                let galley = ui.fonts(|f| f.layout_job(job));
                let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
                let p = ui.painter();
                for off in [egui::vec2(1.0, 1.0), egui::vec2(-1.0, 0.0), egui::vec2(0.0, -1.0)] {
                    p.galley_with_override_text_color(rect.min + off, galley.clone(), SHADOW);
                }
                p.galley(rect.min, galley, TEXT);
                ui.add_space(3.0);
            }
        });
        act
    }
}

fn install_fonts(ctx: &egui::Context) {
    // Vietnamese diacritics: prefer Segoe UI from Windows, keep egui defaults as fallback.
    let mut fonts = egui::FontDefinitions::default();
    for (name, path) in [("segoe", r"C:\Windows\Fonts\segoeui.ttf"), ("segoe_sym", r"C:\Windows\Fonts\seguisym.ttf")] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            let fam = fonts.families.entry(egui::FontFamily::Proportional).or_default();
            let at = if name == "segoe" { 0 } else { fam.len() };
            fam.insert(at, name.into());
        }
    }
    ctx.set_fonts(fonts);
}

const GOLD: egui::Color32 = egui::Color32::from_rgb(240, 180, 41);
const TEXT: egui::Color32 = egui::Color32::from_rgb(235, 240, 245);

/// Window + egui + CPU rasterizer glue.
struct Overlay {
    app: App,
    ctx: egui::Context,
    raster: raster::Raster,
    dib: Option<win::Dib>,
    hwnd: HWND,
    pos: (i32, i32),
    ppp: f32,
    events: Vec<egui::Event>,
    dirty: bool,
    last_frame: Instant,
    start: Instant,
    /// cursor offset from the window origin while dragging
    drag: Option<(i32, i32)>,
    pointer_down: bool,
}

impl Overlay {
    fn size_pts(&self) -> (f32, f32) {
        if self.app.collapsed {
            COLLAPSED
        } else {
            (W, H)
        }
    }

    fn size_px(&self) -> (usize, usize) {
        let (w, h) = self.size_pts();
        ((w * self.ppp).round() as usize, (h * self.ppp).round() as usize)
    }

    fn update_header_rect(&self) {
        let (w, h) = self.size_px();
        let hh = if self.app.header_h == f32::MAX { h as i32 } else { (self.app.header_h * self.ppp).ceil() as i32 };
        win::set_header_rect(self.pos.0, self.pos.1, self.pos.0 + w as i32, self.pos.1 + hh.min(h as i32));
    }

    fn local(&self, x: i32, y: i32) -> egui::Pos2 {
        egui::pos2((x - self.pos.0) as f32 / self.ppp, (y - self.pos.1) as f32 / self.ppp)
    }

    fn on_mouse(&mut self, kind: usize, x: i32, y: i32) {
        match kind {
            win::MOUSE_MOVE => {
                win::MOVE_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
                // freshest position (moves are coalesced)
                let mut pt = POINT { x, y };
                unsafe { GetCursorPos(&mut pt) };
                if let Some((dx, dy)) = self.drag {
                    self.pos = (pt.x - dx, pt.y - dy);
                    if let Some(d) = &self.dib {
                        d.present(self.hwnd, self.pos.0, self.pos.1); // move only, no re-render
                    }
                    self.update_header_rect();
                    return;
                }
                let p = self.local(pt.x, pt.y);
                let hh = if self.app.header_h == f32::MAX { f32::MAX } else { self.app.header_h };
                if (p.y < hh && p.y >= 0.0 && p.x >= 0.0 && p.x < self.size_pts().0) || self.pointer_down {
                    self.events.push(egui::Event::PointerMoved(p));
                } else {
                    self.events.push(egui::Event::PointerGone);
                }
            }
            win::MOUSE_DOWN | win::MOUSE_UP => {
                let pressed = kind == win::MOUSE_DOWN;
                self.pointer_down = pressed;
                if !pressed && self.drag.take().is_some() {
                    log(&format!("[WIN] overlay kéo tới ({}, {})", self.pos.0, self.pos.1));
                }
                let p = self.local(x, y);
                self.events.push(egui::Event::PointerMoved(p));
                self.events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            }
            _ => return,
        }
        self.dirty = true;
    }

    fn render(&mut self) {
        let now = Instant::now();
        let since = now - self.last_frame;
        if since < MIN_FRAME {
            unsafe { SetTimer(self.hwnd, TIMER_REPAINT, (MIN_FRAME - since).as_millis() as u32 + 1, None) };
            return;
        }
        self.dirty = false;
        self.last_frame = now;
        let mut again = true;
        let mut passes = 0;
        let mut repaint_after: Option<Duration> = None;
        while again && passes < 3 {
            passes += 1;
            let (wp, hp) = self.size_pts();
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(wp, hp))),
                time: Some(self.start.elapsed().as_secs_f64()),
                focused: true,
                events: std::mem::take(&mut self.events),
                ..Default::default()
            };
            raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(self.ppp);
            let mut act = Actions::default();
            let out = self.ctx.run(raw, |ctx| act = self.app.ui(ctx));
            if act.close {
                win::QUITTING.store(true, std::sync::atomic::Ordering::Relaxed);
                unsafe { DestroyWindow(self.hwnd) };
                return;
            }
            if act.drag_start && self.pointer_down {
                let mut pt = POINT { x: 0, y: 0 };
                unsafe { GetCursorPos(&mut pt) };
                self.drag = Some((pt.x - self.pos.0, pt.y - self.pos.1));
            }
            self.raster.set_textures(&out.textures_delta);
            let (w, h) = self.size_px();
            if act.resize || self.dib.as_ref().map(|d| (d.w, d.h)) != Some((w, h)) {
                self.dib = win::Dib::new(w, h);
                again = true; // lay out again at the new size
            } else {
                again = false;
            }
            let prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
            if let Some(dib) = self.dib.as_mut() {
                let (dw, dh) = (dib.w, dib.h);
                let px = dib.pixels();
                px.fill(0);
                self.raster.draw(&prims, out.pixels_per_point, px, dw, dh);
                if !dib.present(self.hwnd, self.pos.0, self.pos.1) {
                    log(&format!("[WIN] LỖI UpdateLayeredWindow: {}", win::last_err()));
                }
            }
            self.raster.free_textures(&out.textures_delta);
            self.update_header_rect();
            let d = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(Duration::MAX);
            if d.is_zero() {
                again = true;
            } else if d < Duration::from_secs(10) {
                repaint_after = Some(d);
            }
        }
        if let Some(d) = repaint_after {
            unsafe { SetTimer(self.hwnd, TIMER_REPAINT, d.max(MIN_FRAME).as_millis() as u32, None) };
        }
    }

    /// window lost (destroyed by something else) or capture protection lost: recreate / re-apply
    fn guard(&mut self) {
        unsafe {
            if IsWindow(self.hwnd) == 0 {
                log("[WIN] cửa sổ overlay mất, tạo lại và áp lại chống capture");
                let (w, h) = self.size_px();
                self.hwnd = win::create_window(self.pos.0, self.pos.1, w as i32, h as i32);
                self.app.hwnd = self.hwnd as isize;
                self.dib = None;
                self.dirty = true;
            } else if !win::affinity_ok(self.hwnd) {
                log("[WIN] affinity chống capture bị mất, áp lại");
                win::apply_affinity(self.hwnd);
            }
        }
    }
}

fn bench_tts(n: usize) {
    use std::time::Duration;
    let (tx, _rx) = channel();
    let dir = engine::find_engine_dir().expect("overlay_engine.py");
    let eng = Engine::spawn(&dir, true, tx, Arc::new(|| {})).expect("engine");
    let mut edge = tts::EdgeClient::new(eng.creds_source());
    let mut res = serde_json::Map::new();
    let stats = |name: &str, xs: &mut Vec<f64>| -> Value {
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p = |q: f64| xs[((xs.len() - 1) as f64 * q) as usize];
        println!(
            "{name:34} n={:3}  min={:8.1}  p50={:8.1}  p90={:8.1}  max={:8.1} ms",
            xs.len(),
            xs[0],
            p(0.5),
            p(0.9),
            xs[xs.len() - 1]
        );
        serde_json::json!({"stage": name, "n": xs.len(), "min_ms": xs[0], "p50_ms": p(0.5), "p90_ms": p(0.9), "max_ms": xs[xs.len()-1]})
    };
    let mut connect = vec![];
    for _ in 0..3 {
        edge.connect().expect("connect");
        connect.push(edge.last_connect_ms);
    }
    let (mut kept, mut audio) = (vec![], vec![]);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() % 100000;
    for i in 0..n {
        let t = Instant::now();
        let (a, u) = edge.synth(&format!("Còn {} giây ra Rồng, gom về đường dưới, lượt {stamp}.", 30 + i)).expect("synth");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if u != tts::ConnUse::Cache {
            kept.push(ms);
        }
        if !matches!(std::env::var("LOL_COACH_TTS_REUSE").as_deref(), Ok("1")) {
            edge.connect().expect("spare"); // what the synth thread does while audio plays (not timed)
        }
        audio.push(a);
    }
    // first turn on a brand-new connection (connect not counted)
    let mut fresh_turn = vec![];
    for i in 0..n {
        edge.connect().expect("connect");
        let t = Instant::now();
        edge.turn(&format!("Rừng địch xuất hiện đường trên, lượt {stamp} số {i}.")).expect("turn");
        fresh_turn.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    // does the server keep an idle WSS open? (raw turn, no proactive refresh)
    let idles: Vec<u64> = std::env::var("BENCH_IDLES").ok().map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
    for idle in idles {
        if edge.idle_for().is_none() {
            edge.connect().expect("connect");
        }
        std::thread::sleep(Duration::from_secs(idle));
        let t = Instant::now();
        let r = edge.turn(&format!("Thử sau {idle} giây nghỉ, lượt {stamp}."));
        println!("idle {idle:3}s -> kept conn {} in {:.0} ms", if r.is_ok() { "OK" } else { "DROPPED" }, t.elapsed().as_secs_f64() * 1000.0);
        if r.is_err() {
            edge.disconnect();
        }
    }
    let cache = tts::Cache::new();
    let mut cache_ms = vec![];
    cache.put("vi-VN-HoaiMyNeural", "+25%", "bench cache", audio[0].clone());
    let fresh = tts::Cache::new();
    for _ in 0..20 {
        let t = Instant::now();
        let _ = fresh.get("vi-VN-HoaiMyNeural", "+25%", "bench cache").expect("cache");
        cache_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let (_s, h) = rodio::OutputStream::try_default().expect("audio out");
    let (mut open, mut over) = (vec![], vec![]);
    for a in &audio {
        let dur = tts::mp3_ms(a.len());
        let t = Instant::now();
        let sink = rodio::Sink::try_new(&h).unwrap();
        sink.append(rodio::Decoder::new_mp3(std::io::Cursor::new(a.clone())).unwrap());
        open.push(t.elapsed().as_secs_f64() * 1000.0);
        sink.sleep_until_end();
        over.push(t.elapsed().as_secs_f64() * 1000.0 - dur);
    }
    for (k, mut v) in [
        ("rust WSS connect (token+TLS+ws)", connect),
        ("rust synth (TTS path, full mp3)", kept),
        ("rust synth 1st turn new WSS", fresh_turn),
        ("rust cache hit (disk->mem)", cache_ms),
        ("rust rodio open+decode start", open),
        ("rust rodio wall-dur overhead", over),
    ] {
        res.insert(k.into(), stats(k, &mut v));
    }
    let path = dir.join("bench_latency_rs.json");
    let _ = std::fs::write(&path, serde_json::to_string_pretty(&Value::Object(res)).unwrap());
    println!("saved {}", path.display());
    drop(eng);
}

fn main() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--bench-tts") {
        let n = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(8);
        bench_tts(n);
        return;
    }
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS};
        use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
        // below-normal priority (the Python engine is started below-normal too): the game runs first
        if SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) == 0 {
            log(&format!("[WIN] SetPriorityClass(BELOW_NORMAL) lỗi: {}", win::last_err()));
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let cfg = Config::load();
    win::NEED_CTRL.store(cfg.header_requires_ctrl, std::sync::atomic::Ordering::Relaxed);
    let pos = (20, 20);
    let hwnd = win::create_window(pos.0, pos.1, W as i32, H as i32);
    if hwnd.is_null() {
        return;
    }
    let ppp = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd) } as f32 / 96.0;
    let ppp = if ppp > 0.0 { ppp } else { 1.0 };
    let ctx = egui::Context::default();
    install_fonts(&ctx);
    ctx.style_mut(|s| s.interaction.selectable_labels = false);
    let rust_tts = std::env::var("LOL_COACH_TTS").map(|v| v != "python").unwrap_or(true);
    let app = App {
        engine: None,
        rx: channel().1,
        tts: None,
        tips: VecDeque::new(),
        paused: false,
        in_game: false,
        engine_dead: None,
        collapsed: false,
        rust_tts,
        hwnd: hwnd as isize,
        cfg,
        header_h: 0.0,
    };
    let mut ov = Overlay {
        app,
        ctx,
        raster: raster::Raster::default(),
        dib: None,
        hwnd,
        pos,
        ppp,
        events: vec![],
        dirty: true,
        last_frame: Instant::now() - MIN_FRAME,
        start: Instant::now(),
        drag: None,
        pointer_down: false,
    };
    ov.app.restart();
    win::start_hook();
    let guard_timer = unsafe { SetTimer(std::ptr::null_mut(), 0, 2000, None) };
    ov.render();
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        loop {
            if GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) <= 0 {
                break;
            }
            let mut quit = false;
            loop {
                match msg.message {
                    WM_QUIT => quit = true,
                    win::WM_APP_WAKE => {}
                    win::WM_APP_MOUSE => {
                        let (x, y) = win::unpack(msg.lParam);
                        ov.on_mouse(msg.wParam, x, y);
                    }
                    WM_TIMER if msg.hwnd.is_null() && msg.wParam == guard_timer => ov.guard(),
                    WM_TIMER if msg.wParam == TIMER_REPAINT => {
                        KillTimer(msg.hwnd, TIMER_REPAINT);
                        ov.dirty = true;
                    }
                    _ => {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                if quit || PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
            }
            if quit {
                break;
            }
            // engine messages are drained here, after the whole queue: one render per batch
            if ov.app.drain() {
                ov.dirty = true;
            }
            if ov.dirty {
                ov.render();
            }
        }
    }
    log("[WIN] overlay đóng");
}
