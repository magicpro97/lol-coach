//! lol-coach overlay — Tauri v2 + React, engine Rust chạy cùng tiến trình (không Python).
//!
//! * Engine chạy IN-PROCESS (crate `lol_coach` = coach-rs/app): `Engine::start(EngineOptions::production_with)`
//!   trên luồng "engine"; không Python, không tiến trình con. Lệnh giao diện -> `Command` qua `CommandSender`,
//!   `EngineEvent` -> sự kiện Tauri (tip/cards/status) qua luồng "engine-pump" (bridge.rs, chặn trên recv).
//!   TTS: engine tự đọc tip `say=true` bằng lc-tts (Piper vi-VN chạy trên máy); overlay KHÔNG đọc lại, chỉ nối
//!   `report` của lc-tts (lỗi TTS / kết quả "Thử giọng") thành tip hệ thống.
//! * Hai cửa sổ Tauri trong suốt, không viền, luôn nổi, WS_EX_TOOLWINDOW|NOACTIVATE, không lên taskbar,
//!   chống capture (WDA_EXCLUDEFROMCAPTURE, fallback WDA_MONITOR) áp trước khi hiện, kiểm lại mỗi 2 s:
//!     - "header": nhỏ, KHÔNG xuyên chuột (nút bấm + kéo). Không hook chuột nào cả.
//!       Chế độ `header_requires_ctrl`: header cũng xuyên chuột, chỉ nhận chuột khi giữ Ctrl trên nó.
//!     - "log": tip, LUÔN xuyên chuột (set_ignore_cursor_events(true)), co vừa nội dung, tự ẩn khi không có tip.
//!     - "cards": thẻ lõi ARAM Mayhem (bậc/tỉ lệ thắng/tỉ lệ chọn/tag), chỉ hiện khi engine phát
//!       EngineEvent::Augments (màn chọn lõi); ẩn khi AugmentsHide/hết trận. Xuyên chuột khi ẩn, nhận chuột khi
//!       dải thẻ đang hiện: bấm thẻ i = `pick_card` -> Command::Pick + gửi đúng phím 1..3 cho game (game giữ
//!       focus). Nút "Chọn lõi 1..n" trong menu hình tròn vẫn là đường dự phòng. Thẻ đã chọn có huy hiệu
//!       "Đã chọn" ~1.2 s rồi ẩn; poll 50 ms bắt phím 1..3 (hàng số + numpad) khi thẻ hiện để không sót pick.
//! * OCR chỉ khi bấm nút (Command::Ocr) hoặc ARAM Mayhem ở mốc cấp lõi (lc-aram tự quyết).
//! * Một bản duy nhất (lol_coach::sys::single_instance, chung mutex với lol-coach.exe), tiến trình BELOW_NORMAL,
//!   log ISO 8601 (lc-log) vào ~/lol_coach_logs/overlay_tauri.log — cùng file với log của engine.
#![cfg_attr(all(not(debug_assertions), not(feature = "console")), windows_subsystem = "windows")]

mod bridge;
mod config;
mod layout;
mod pick;
mod recover;
#[allow(dead_code)] // single_instance/below_normal_priority cũ: nay dùng lol_coach::sys
mod win;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bridge::{Action, CardsOut, StatusOut, TipOut};
use lol_coach::{AugmentCard, Command, EngineEvent, Part};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

/// trần số tip giữ lại phía Rust: chỉ cần đủ để `snapshot` vẽ lại cửa sổ log sau khi nạp lại (tự phục hồi
/// WebView2) — cửa sổ log hiện `max_tips` tip mới nhất. Thực tế giữ `2 * max_tips` (có chỗ cho tip trùng nội dung).
const MAX_TIPS: usize = 24;
/// khoảng cách hình tròn/menu -> log (px logic), cùng thang 4/8 px với CSS
const GAP: f64 = 8.0;
/// cạnh cửa sổ header lúc menu đóng (px logic) = đường kính hình tròn trạng thái (src/index.css .orb)
const ORB: f64 = 28.0;
/// "OCR": hình tròn màu lam tối đa bấy lâu (xoá sớm khi có thẻ lõi hoặc tip lỗi)
const OCR_BUSY: Duration = Duration::from_millis(6000);
/// tham số mặc định Tauri đặt cho WebView2 (phải giữ khi tự đặt additional_browser_args)
const BASE_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

/// "Thử giọng": hình tròn màu lam chừng này (câu thử của lc-tts dài ~3 s, cộng thời gian tổng hợp lại)
const TTS_TEST_MS: u64 = 4000;

/// thẻ đã chọn giữ huy hiệu "Đã chọn" bấy lâu rồi mới ẩn (engine báo AugmentsHide ngay khi Pick)
const PICK_HOLD: Duration = Duration::from_millis(1200);

/// Log ISO 8601 (lc-log: `~/lol_coach_logs/overlay_tauri.log`, cùng file với engine/TTS). lc_log::init cũng cài
/// panic hook ghi lý do + backtrace TRƯỚC khi abort (release panic = "abort").
pub fn log(msg: &str) {
    lc_log::log(msg);
}

struct Ui {
    paused: bool,
    in_game: bool,
    engine_dead: Option<String>,
    collapsed: bool,
    interactive: bool,
    /// Arc: snapshot/emit không sao chép nội dung tip; dung lượng giới hạn (tip_cap)
    tips: VecDeque<Arc<TipOut>>,
    next_id: u64,
    cfg: config::Config,
    /// kích thước nội dung (px CSS) do từng cửa sổ báo; vị trí do layout::solve tính
    header_css: (f64, f64),
    log_css: (f64, f64),
    log_want: bool,
    cards_css: (f64, f64),
    cards_want: bool,
    /// bố cục đã áp lần trước (chỉ gọi Win32/Tauri + ghi log khi đổi)
    last_layout: Option<layout::Out>,
    /// Arc: mỗi lần phát "cards"/snapshot chỉ tăng bộ đếm, không sao chép bộ thẻ
    cards: Arc<[AugmentCard]>,
    cards_level: u32,
    /// thẻ vừa xác nhận (1-based) -> huy hiệu; Some = đang giữ thẻ PICK_HOLD trước khi ẩn
    picked: Option<u32>,
    /// tăng mỗi bộ thẻ mới: hẹn giờ ẩn sau Pick chỉ ẩn đúng bộ đã chọn
    cards_gen: u64,
    /// ước lượng lúc TTS đọc xong câu cuối trong hàng đợi (ms epoch, 0 = im)
    speak_until: u64,
    /// đang OCR tới mốc này (ms epoch, 0 = không)
    ocr_until: u64,
    /// lc-tts khởi động được
    tts_on: bool,
}

fn now_ms() -> u64 {
    chrono::Local::now().timestamp_millis().max(0) as u64
}

impl Ui {
    fn tip_cap(&self) -> usize {
        (self.cfg.max_tips * 2).clamp(4, MAX_TIPS)
    }
}

struct Shared {
    /// lệnh tới engine in-process; None = chưa chạy / đã dừng
    engine: Mutex<Option<lol_coach::CommandSender>>,
    /// nhận () khi luồng engine-pump thấy EngineEvent::Exit (engine đã lưu báo cáo trận): shutdown chờ <= 2.5 s
    engine_done: Mutex<Option<Receiver<()>>>,
    ui: Mutex<Ui>,
    /// thế hệ engine: sự kiện của engine cũ (sau khi chạy lại) bị bỏ qua
    gen: AtomicU64,
    hwnd_header: AtomicIsize,
    hwnd_log: AtomicIsize,
    hwnd_cards: AtomicIsize,
    quitting: AtomicBool,
    /// ms epoch lần SendInput phím 1..3 gần nhất: poll bỏ qua phím trong SUPPRESS_MS (0 = chưa gửi)
    pick_sent: AtomicU64,
    /// đang tạo lại cửa sổ sau khi browser WebView2 chết: chặn "thoát vì hết cửa sổ"
    recovering: AtomicBool,
    /// ngân sách tự phục hồi: [header, log, cards] (renderer) + browser (tạo lại cả bộ)
    budgets: Mutex<RecoverBudgets>,
    /// LOL_COACH_PERF=1: trang báo số nút DOM / JS heap định kỳ (tools/perf_measure.ps1 đọc log)
    perf: bool,
}

struct RecoverBudgets {
    renderer: [recover::Budget; 3],
    browser: recover::Budget,
}

const LABELS: [&str; 3] = ["header", "log", "cards"];

type S = Arc<Shared>;

impl Shared {
    fn status(&self) -> StatusOut {
        let u = self.ui.lock().unwrap();
        StatusOut {
            paused: u.paused,
            in_game: u.in_game,
            engine_dead: u.engine_dead.clone(),
            collapsed: u.collapsed,
            interactive: u.interactive,
            requires_ctrl: u.cfg.header_requires_ctrl,
            bg_alpha: u.cfg.bg_alpha,
            font_tip: u.cfg.font_tip,
            font_entity: u.cfg.font_entity,
            hide_after_s: u.cfg.hide_after_s,
            max_tips: u.cfg.max_tips,
            log_width: u.cfg.log_width,
            cards_shown: !u.cards.is_empty(),
            cards_n: u.cards.len(),
            aug_card_w: u.cfg.aug_card_w,
            aug_gap: u.cfg.aug_gap,
            show_history: u.cfg.show_history,
            busy_until: u.speak_until.max(u.ocr_until),
            tts: u.tts_on,
        }
    }

    /// false = engine chưa chạy / đã dừng.
    fn send(&self, cmd: Command) -> bool {
        self.engine.lock().unwrap().as_ref().is_some_and(|e| e.send(cmd))
    }

    fn push_tip(&self, text: String, parts: Vec<Part>, category: String, high: bool, error: bool) -> Arc<TipOut> {
        self.push_tip_say(text, parts, category, high, error, false)
    }

    /// `say`: engine đã đưa tip cho TTS -> ước lượng lúc đọc xong (câu xếp hàng sau câu đang đọc). Chỉ hiển thị.
    fn push_tip_say(&self, text: String, parts: Vec<Part>, category: String, high: bool, error: bool, say: bool) -> Arc<TipOut> {
        let mut u = self.ui.lock().unwrap();
        u.next_id += 1;
        let now = chrono::Local::now();
        let ms = now.timestamp_millis().max(0) as u64;
        let spoken = say && u.tts_on && !u.paused;
        let speak_end = if spoken { u.speak_until.max(ms) + bridge::speak_ms(&text) } else { 0 };
        if spoken {
            u.speak_until = speak_end;
        }
        if error {
            u.ocr_until = 0; // OCR lỗi -> thôi màu lam
        }
        let t = Arc::new(TipOut {
            id: u.next_id,
            when: now.format("%H:%M:%S").to_string(),
            ts: now.timestamp_millis().max(0) as u64,
            text,
            parts,
            category,
            high,
            error,
            spoken,
            speak_end,
        });
        u.tips.push_front(Arc::clone(&t));
        let cap = u.tip_cap();
        u.tips.truncate(cap);
        t
    }
}

fn emit_status(app: &AppHandle, sh: &Shared) {
    let _ = app.emit("status", sh.status());
}

/// Tip chỉ cửa sổ log nghe; gửi thẳng tới nó (không phát cho header/cards).
fn emit_tip(app: &AppHandle, tip: &TipOut) {
    let _ = app.emit_to("log", "tip", tip);
}

fn cards_payload(sh: &Shared) -> CardsOut {
    let u = sh.ui.lock().unwrap();
    CardsOut { cards: Arc::clone(&u.cards), level: u.cards_level, picked: u.picked }
}

/// Đặt/xoá bộ thẻ lõi rồi báo cửa sổ thẻ + header. Danh sách rỗng = ẩn.
fn set_cards(app: &AppHandle, sh: &Shared, cards: Vec<AugmentCard>, level: u32) {
    let empty = cards.is_empty();
    {
        let mut u = sh.ui.lock().unwrap();
        if u.cards.is_empty() && empty {
            return;
        }
        if !empty {
            u.ocr_until = 0; // OCR xong: có thẻ
        }
        u.cards = cards.into();
        u.cards_level = level;
        u.picked = None;
        u.cards_gen += 1;
    }
    if empty {
        sh.ui.lock().unwrap().cards_want = false;
        win::hide(sh.hwnd_cards.load(Relaxed));
        schedule_relayout(app);
    }
    let _ = app.emit_to("cards", "cards", cards_payload(sh));
    emit_status(app, sh);
}

/// Người chơi xác nhận thẻ `index` (Command::Pick đã gửi): huy hiệu "Đã chọn" trên thẻ đó, ẩn sau PICK_HOLD.
fn mark_picked(app: &AppHandle, sh: &S, index: u32) {
    let gen = {
        let mut u = sh.ui.lock().unwrap();
        if u.cards.is_empty() || index == 0 || index as usize > u.cards.len() {
            return;
        }
        u.picked = Some(index);
        u.cards_gen
    };
    let _ = app.emit_to("cards", "cards", cards_payload(sh));
    let (app2, sh2) = (app.clone(), sh.clone());
    let _ = std::thread::Builder::new().name("pick-hold".into()).spawn(move || {
        std::thread::sleep(PICK_HOLD);
        let same = {
            let u = sh2.ui.lock().unwrap();
            u.cards_gen == gen && u.picked.is_some()
        };
        if same && !sh2.quitting.load(Relaxed) {
            set_cards(&app2, &sh2, vec![], 0);
        }
    });
}

/// Khởi động engine in-process (lần đầu và khi bấm "⟳ Chạy lại engine"). Engine cũ nhận Quit; sự kiện còn
/// sót của nó bị bỏ qua nhờ `gen`.
fn start_engine(app: &AppHandle, sh: &S) {
    if let Some(old) = sh.engine.lock().unwrap().take() {
        old.send(Command::Quit);
    }
    let gen = sh.gen.fetch_add(1, Relaxed) + 1;
    let cfg = lc_core::Config::from_env();
    // TTS do ENGINE gọi (Speaker); overlay chỉ đổi report (lỗi TTS / "Thử giọng") thành tip hệ thống.
    // Weak: tránh vòng tham chiếu Shared -> engine -> Tts -> report -> Shared.
    let (app_r, weak) = (app.clone(), Arc::downgrade(sh));
    let report: lc_tts::Report = Arc::new(move |msg: &str, ok: bool| {
        let Some(sh) = weak.upgrade() else { return };
        let tip = sh.push_tip(msg.to_string(), vec![], "system".into(), false, !ok);
        emit_tip(&app_r, &tip);
    });
    let mut topts = lc_tts::Options::from_env(&cfg);
    topts.report = Some(report);
    let speaker: Option<Box<dyn lol_coach::Speaker>> = match lc_tts::Tts::start_with(topts) {
        Ok(t) => {
            sh.ui.lock().unwrap().tts_on = true;
            Some(Box::new(t))
        }
        Err(e) => {
            sh.ui.lock().unwrap().tts_on = false;
            log(&format!("[TTS] tắt: {e}"));
            let tip = sh.push_tip(format!("TTS tắt: {e}"), vec![], "system".into(), false, true);
            emit_tip(app, &tip);
            None
        }
    };
    let engine = lol_coach::Engine::start(lol_coach::EngineOptions::production_with(cfg, speaker));
    let (done_tx, done_rx) = channel();
    *sh.engine.lock().unwrap() = Some(engine.cmd_tx.clone());
    *sh.engine_done.lock().unwrap() = Some(done_rx);
    sh.ui.lock().unwrap().engine_dead = None;
    log("[ENGINE] engine in-process đã khởi động (lol_coach::Engine)");
    let (app2, sh2) = (app.clone(), sh.clone());
    if let Err(e) = std::thread::Builder::new().name("engine-pump".into()).spawn(move || pump(app2, sh2, engine, gen, done_tx)) {
        // engine bị drop cùng closure -> nhận Quit
        log(&format!("[ENGINE] không tạo được luồng engine-pump: {e}"));
        *sh.engine.lock().unwrap() = None;
        sh.ui.lock().unwrap().engine_dead = Some(format!("không tạo được luồng engine: {e}"));
    }
    emit_status(app, sh);
}

/// Đọc sự kiện của engine (luồng riêng, chặn trên recv: 0 CPU khi rảnh). Chỉ phát sự kiện Tauri khi có tin.
/// Khi đang thoát chỉ chờ Exit (engine đã lưu báo cáo trận) rồi báo `done`.
fn pump(app: AppHandle, sh: S, engine: lol_coach::Engine, gen: u64, done: Sender<()>) {
    for ev in engine.event_rx.iter() {
        if sh.gen.load(Relaxed) != gen {
            break; // engine cũ sau khi chạy lại
        }
        let exit = ev == EngineEvent::Exit;
        if !sh.quitting.load(Relaxed) {
            apply(&app, &sh, bridge::action(ev));
        }
        if exit {
            break;
        }
    }
    let _ = done.send(());
    drop(engine); // Drop gửi Quit (vô hại nếu engine đã dừng)
}

/// Áp một sự kiện engine lên cửa sổ (định dạng payload: bridge.rs, khớp src/api.ts).
fn apply(app: &AppHandle, sh: &S, a: Action) {
    match a {
        // tip say=true đã được engine đọc (lc-tts); ở đây CHỈ hiển thị
        Action::Tip { text, parts, category, high, error, say } => {
            let busy = sh.status().busy_until;
            let tip = sh.push_tip_say(text, parts, category, high, error, say);
            emit_tip(app, &tip);
            if sh.status().busy_until != busy {
                emit_status(app, sh); // hình tròn: màu lam tới lúc đọc xong / thôi OCR
            }
        }
        Action::Status { paused, in_game } => {
            {
                let mut u = sh.ui.lock().unwrap();
                u.paused = paused;
                u.in_game = in_game;
                if paused {
                    u.speak_until = 0; // Pause xả hàng đợi TTS
                }
            }
            if !in_game {
                set_cards(app, sh, vec![], 0); // ngoài trận: không có màn chọn lõi
            }
            emit_status(app, sh);
        }
        Action::Cards { level, cards } => {
            log(&format!("[CARDS] {} thẻ lõi (cấp {level})", cards.len()));
            set_cards(app, sh, cards, level);
        }
        Action::HideCards => {
            // vừa bấm "Chọn lõi": giữ huy hiệu "Đã chọn" tới hết PICK_HOLD (mark_picked tự ẩn)
            if sh.ui.lock().unwrap().picked.is_none() {
                set_cards(app, sh, vec![], 0);
            }
        }
        Action::Exit => {
            {
                let mut u = sh.ui.lock().unwrap();
                if u.engine_dead.is_none() {
                    u.engine_dead = Some("engine đã dừng (xem lol_coach_logs/overlay_tauri.log)".into());
                }
            }
            *sh.engine.lock().unwrap() = None;
            log("[ENGINE] engine đã dừng");
            set_cards(app, sh, vec![], 0);
            emit_status(app, sh);
        }
    }
}

/// Tính lại vị trí header/log/thẻ lõi bằng layout::solve (không giao nhau, theo DPI màn hình chứa header)
/// rồi áp: đổi cỡ/vị trí/hiện/ẩn. Chạy trên luồng chính. Chỉ gọi Win32 khi bố cục đổi.
fn relayout(app: &AppHandle, sh: &Shared) {
    let (Some(hdr), Some(lg), Some(cd)) = (app.get_webview_window("header"), app.get_webview_window("log"), app.get_webview_window("cards")) else {
        return;
    };
    let Some(m) = hdr.current_monitor().ok().flatten().or_else(|| hdr.primary_monitor().ok().flatten()) else { return };
    let Ok(hp) = hdr.outer_position() else { return };
    let sc = m.scale_factor();
    let px = |v: f64| (v * sc).round() as i32;
    let mon = layout::R::new(m.position().x, m.position().y, m.size().width as i32, m.size().height as i32);
    let (input, collapsed) = {
        let u = sh.ui.lock().unwrap();
        let header = layout::R::new(hp.x, hp.y, px(u.header_css.0).max(1), px(u.header_css.1).max(1));
        let log_on = u.log_want && !u.collapsed && u.log_css.1 >= 2.0;
        let cards_on = u.cards_want && !u.cards.is_empty() && u.cards_css.1 >= 2.0;
        (
            layout::Input {
                mon,
                header,
                log: log_on.then(|| (px(u.log_css.0), px(u.log_css.1))),
                cards: cards_on.then(|| (px(u.cards_css.0), px(u.cards_css.1))),
                cards_top: mon.y + (mon.h as f64 * u.cfg.aug_top as f64).round() as i32,
                gap: px(GAP),
                min_log_h: px(60.0),
            },
            u.collapsed,
        )
    };
    let out = layout::solve(&input);
    let prev = {
        let mut u = sh.ui.lock().unwrap();
        let prev = u.last_layout;
        u.last_layout = Some(out);
        prev
    };
    if prev == Some(out) {
        return;
    }
    if prev.map(|p| (p.cards_overlap, p.log_clipped, p.log.is_some())) != Some((out.cards_overlap, out.log_clipped, out.log.is_some())) {
        log(&format!(
            "[LAYOUT] màn {}x{}@{:.2}: header {:?} log {:?}{} thẻ {:?}{}{}",
            mon.w,
            mon.h,
            sc,
            input.header,
            out.log,
            if out.log_clipped { " (cắt bớt)" } else { "" },
            out.cards,
            if out.cards_overlap { " (ĐÈ header: kéo header ra khỏi vùng thẻ)" } else { "" },
            if input.log.is_some() && out.log.is_none() { " — log tạm ẩn vì hết chỗ" } else { "" },
        ));
    }
    // log LUÔN xuyên chuột; cards nhận chuột khi dải thẻ hiện (bấm thẻ = pick_card), ẩn thì xuyên chuột.
    let apply = |w: &WebviewWindow, hwnd: isize, r: Option<layout::R>, old: Option<layout::R>, click_through: bool| match r {
        Some(r) => {
            if old.map(|o| (o.w, o.h)) != Some((r.w, r.h)) {
                let _ = w.set_size(PhysicalSize::new(r.w.max(1) as u32, r.h.max(1) as u32));
            }
            if old.map(|o| (o.x, o.y)) != Some((r.x, r.y)) {
                let _ = w.set_position(PhysicalPosition::new(r.x, r.y));
            }
            if win::is_click_through(hwnd) != click_through {
                let _ = w.set_ignore_cursor_events(click_through);
            }
            win::show_noactivate(hwnd);
        }
        None => {
            if !win::is_click_through(hwnd) {
                let _ = w.set_ignore_cursor_events(true);
            }
            win::hide(hwnd);
        }
    };
    let _ = collapsed;
    let cards_click_through = out.cards.is_none();
    apply(&lg, sh.hwnd_log.load(Relaxed), out.log, prev.and_then(|p| p.log), true);
    apply(&cd, sh.hwnd_cards.load(Relaxed), out.cards, prev.and_then(|p| p.cards), cards_click_through);
}

/// relayout từ luồng bất kỳ
fn schedule_relayout(app: &AppHandle) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let sh = a.state::<S>();
        relayout(&a, &sh);
    });
}

// ---------------------------------------------------------------- lệnh gọi từ React

#[derive(Serialize)]
struct Snapshot {
    status: StatusOut,
    /// Arc: chỉ tăng bộ đếm, nội dung tip không bị sao chép
    tips: Vec<Arc<TipOut>>,
    cards: CardsOut,
    perf: bool,
}

#[tauri::command]
fn snapshot(sh: State<'_, S>) -> Snapshot {
    let tips: Vec<Arc<TipOut>> = sh.ui.lock().unwrap().tips.iter().cloned().collect();
    Snapshot { status: sh.status(), tips, cards: cards_payload(&sh), perf: sh.perf }
}

/// LOL_COACH_PERF=1: mỗi trang báo số nút DOM + JS heap (Chromium performance.memory) -> một dòng log ISO.
#[tauri::command]
fn perf_report(page: String, nodes: u32, heap: f64, listeners: Option<u32>, sh: State<'_, S>) {
    if sh.perf {
        log(&format!(
            "[PERF] page={} nodes={nodes} heap_mb={:.2} listeners={}",
            page.chars().take(16).collect::<String>(),
            heap / 1_048_576.0,
            listeners.map(|n| n.to_string()).unwrap_or_else(|| "-".into())
        ));
    }
}

/// Chỉ các lệnh engine cho phép (OCR chỉ chạy khi người dùng bấm nút).
#[tauri::command]
fn engine_cmd(cmd: String, which: Option<String>, app: AppHandle, sh: State<'_, S>) -> Result<(), String> {
    let c = bridge::command(&cmd, which.as_deref())?;
    log(&format!("[UI] lệnh {cmd}{}", which.as_ref().map(|w| format!(" {w}")).unwrap_or_default()));
    if !sh.send(c.clone()) {
        return Err(engine_down(&app, &sh));
    }
    match c {
        Command::Pick { index } => mark_picked(&app, &sh, index), // huy hiệu "Đã chọn" rồi ẩn
        Command::Choose { .. } => set_cards(&app, &sh, vec![], 0),
        Command::Ocr => mark_ocr(&app, &sh),
        Command::Reset => {
            sh.ui.lock().unwrap().ocr_until = 0;
            emit_status(&app, &sh);
        }
        _ => {}
    }
    Ok(())
}

/// Lệnh gửi khi engine không chạy: báo thành tip đỏ (không im lặng).
fn engine_down(app: &AppHandle, sh: &Shared) -> String {
    let msg = "Engine không chạy: bấm ⟳ Chạy lại engine.".to_string();
    log(&format!("[UI] {msg}"));
    let tip = sh.push_tip(msg.clone(), vec![], "system".into(), false, true);
    emit_tip(app, &tip);
    msg
}

/// Hình tròn chuyển màu lam trong lúc OCR (tối đa OCR_BUSY; xoá sớm khi có thẻ / tip lỗi).
fn mark_ocr(app: &AppHandle, sh: &Shared) {
    sh.ui.lock().unwrap().ocr_until = now_ms() + OCR_BUSY.as_millis() as u64;
    emit_status(app, sh);
}

/// Bấm thẻ lõi trong cửa sổ "cards": ghi nhận Chọn qua engine rồi gửi ĐÚNG phím 1..3 cho game
/// (game đang giữ focus; màn chọn lõi của game chọn cùng thẻ). Không có đề xuất lõi đang chờ (hoặc đã chọn
/// rồi) -> không gửi gì, không báo lỗi.
#[tauri::command]
fn pick_card(index: u32, app: AppHandle, sh: State<'_, S>) -> Result<(), String> {
    let (pending, n) = {
        let u = sh.ui.lock().unwrap();
        (!u.cards.is_empty() && u.picked.is_none(), u.cards.len())
    };
    if sh.quitting.load(Relaxed) || !pending || !pick::valid_index(index, n) {
        log(&format!("[UI] bỏ qua bấm thẻ {index}: không có đề xuất lõi đang chờ"));
        return Ok(());
    }
    let c = bridge::command("pick", Some(&index.to_string()))?;
    log(&format!("[UI] bấm thẻ {index} -> Command::Pick"));
    if !sh.send(c) {
        return Err(engine_down(&app, &sh));
    }
    mark_picked(&app, &sh, index);
    // Chỉ gửi phím khi game đang giữ focus và không đang thoát (không gõ vào cửa sổ khác).
    if sh.quitting.load(Relaxed) || !win::foreground_is_game() {
        log(&format!("[UI] không gửi phím {index}: cửa sổ tiền cảnh không phải game"));
        return Ok(());
    }
    let Some(vk) = pick::vk(index) else { return Ok(()) };
    sh.pick_sent.store(now_ms(), Relaxed); // poll bỏ qua phím này SUPPRESS_MS -> không ghi nhận hai lần
    if !win::tap_key(vk) {
        log(&format!("[UI] SendInput VK {vk:#x} bị Windows từ chối một phần"));
    }
    Ok(())
}

/// "Đổi lõi": chờ ~350 ms (hiệu ứng đổi thẻ của game) rồi mới OCR lại. Không bấm gì trong game.
#[tauri::command]
fn reroll_ocr(app: AppHandle, sh: State<'_, S>) {
    mark_ocr(&app, &sh);
    let sh = sh.inner().clone();
    log("[UI] đổi lõi: OCR lại sau 350 ms");
    let _ = std::thread::Builder::new().name("reroll-ocr".into()).spawn(move || {
        std::thread::sleep(Duration::from_millis(350));
        sh.send(Command::Ocr);
    });
}

/// ◐− / ◐+ : độ mờ nền ±5 %, lưu overlay_config.json
#[tauri::command]
fn adjust_alpha(delta: f32, app: AppHandle, sh: State<'_, S>) {
    let cfg = {
        let mut u = sh.ui.lock().unwrap();
        u.cfg.bg_alpha = ((u.cfg.bg_alpha + delta.clamp(-0.5, 0.5)) * 100.0).round() / 100.0;
        u.cfg.bg_alpha = u.cfg.bg_alpha.clamp(0.10, 1.0);
        u.cfg.clone()
    };
    cfg.save();
    emit_status(&app, &sh);
}

/// Nút "Lịch sử" (TOGGLE): bật = log hiện các tip gần đây; tắt = chỉ tip đang đọc. Lưu overlay_config.json.
#[tauri::command]
fn set_history(on: bool, app: AppHandle, sh: State<'_, S>) {
    let cfg = {
        let mut u = sh.ui.lock().unwrap();
        u.cfg.show_history = on;
        u.cfg.clone()
    };
    log(&format!("[UI] lịch sử tip: {}", if on { "bật" } else { "tắt" }));
    cfg.save();
    emit_status(&app, &sh);
}

#[tauri::command]
fn toggle_collapse(app: AppHandle, sh: State<'_, S>) {
    let collapsed = {
        let mut u = sh.ui.lock().unwrap();
        u.collapsed = !u.collapsed;
        u.collapsed
    };
    if collapsed {
        win::hide(sh.hwnd_log.load(Relaxed));
    }
    relayout(&app, &sh);
    emit_status(&app, &sh);
}

/// Nút "Thử giọng": Command::TtsTest -> engine gọi Speaker::test (lc-tts tổng hợp lại một câu tiếng Việt, bỏ qua
/// cache); lc-tts báo giọng + thời gian tới âm đầu qua `report` -> tip hệ thống.
#[tauri::command]
fn tts_test(app: AppHandle, sh: State<'_, S>) -> Result<(), String> {
    log("[UI] thử giọng");
    if sh.send(Command::TtsTest) {
        {
            let mut u = sh.ui.lock().unwrap();
            if u.tts_on {
                u.speak_until = u.speak_until.max(now_ms()) + TTS_TEST_MS;
            }
        }
        emit_status(&app, &sh);
        Ok(())
    } else {
        Err(engine_down(&app, &sh))
    }
}

#[tauri::command]
fn restart_engine(app: AppHandle, sh: State<'_, S>) {
    log("[UI] chạy lại engine");
    start_engine(&app, &sh);
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    log("[UI] đóng overlay");
    app.exit(0);
}

/// Header báo kích thước nội dung (px CSS) -> cửa sổ vừa khít (vùng chặn chuột = đúng vùng nhìn thấy).
#[tauri::command]
fn fit_header(window: WebviewWindow, w: f64, h: f64, app: AppHandle, sh: State<'_, S>) {
    let (w, h) = (w.clamp(16.0, 2000.0), h.clamp(16.0, 400.0));
    let sc = window.current_monitor().ok().flatten().map(|m| m.scale_factor()).unwrap_or_else(|| window.scale_factor().unwrap_or(1.0));
    let _ = window.set_size(PhysicalSize::new((w * sc).round() as u32, (h * sc).round() as u32));
    sh.ui.lock().unwrap().header_css = (w, h);
    relayout(&app, &sh);
}

/// Log báo kích thước nội dung + có nên hiện không (false: hết tip còn hạn). Vị trí do relayout quyết.
#[tauri::command]
fn fit_log(w: f64, h: f64, visible: bool, app: AppHandle, sh: State<'_, S>) {
    {
        let mut u = sh.ui.lock().unwrap();
        u.log_css = (w.clamp(0.0, 2000.0), h.clamp(0.0, 2000.0));
        u.log_want = visible && h >= 2.0;
    }
    relayout(&app, &sh);
}

/// Thẻ lõi báo kích thước dải thẻ (px CSS). Vị trí: canh giữa ngang, đỉnh aug_top × chiều cao màn hình,
/// né header/log (layout::solve). Cửa sổ NHỎ, không toàn màn hình.
#[tauri::command]
fn fit_cards(w: f64, h: f64, visible: bool, app: AppHandle, sh: State<'_, S>) {
    {
        let mut u = sh.ui.lock().unwrap();
        u.cards_css = (w.clamp(0.0, 4000.0), h.clamp(0.0, 2000.0));
        u.cards_want = visible && h >= 2.0;
    }
    relayout(&app, &sh);
}

// ---------------------------------------------------------------- cửa sổ

fn browser_args(cfg: &config::Config) -> String {
    let mut a = BASE_ARGS.to_string();
    if cfg.webview_disable_gpu {
        // CHƯA kiểm: có thể làm hỏng nền trong suốt -> mặc định tắt, bật bằng overlay_config.json
        a.push_str(" --disable-gpu --disable-gpu-compositing");
    }
    if let Ok(extra) = std::env::var("LOL_COACH_WEBVIEW_ARGS") {
        a.push(' ');
        a.push_str(&extra);
    }
    a
}

fn make_window(app: &AppHandle, label: &str, page: &str, w: f64, h: f64, args: &str) -> tauri::Result<WebviewWindow> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App(page.into()))
        .title(format!("lol-coach {label}"))
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .focused(false)
        .visible(false) // hiện sau khi đã áp affinity + style
        .inner_size(w, h)
        .additional_browser_args(args)
        .build()
}

fn hwnd_of(w: &WebviewWindow) -> isize {
    w.hwnd().map(|h| h.0 as isize).unwrap_or(0)
}

/// Tạo 3 cửa sổ (lần đầu và khi tự phục hồi sau khi browser WebView2 chết): chống capture + style TRƯỚC khi hiện,
/// xuyên chuột, đặt vị trí header, gắn handler ProcessFailed, rồi hiện header trên luồng chính.
fn create_windows(app: &AppHandle, sh: &S) -> Result<(), String> {
    let cfg = sh.ui.lock().unwrap().cfg.clone();
    let args = browser_args(&cfg);
    log(&format!("[WIN] WebView2 args: {args}"));

    // cùng args cho mọi webview (WebView2 bắt buộc khi dùng chung một môi trường)
    let e = |x: tauri::Error| x.to_string();
    let header = make_window(app, "header", "header.html", ORB, ORB, &args).map_err(e)?;
    let logw = make_window(app, "log", "log.html", cfg.log_width as f64, 40.0, &args).map_err(e)?;
    let cards = make_window(app, "cards", "cards.html", 900.0, 120.0, &args).map_err(e)?;
    let (hh, hl, hc) = (hwnd_of(&header), hwnd_of(&logw), hwnd_of(&cards));
    sh.hwnd_header.store(hh, Relaxed);
    sh.hwnd_log.store(hl, Relaxed);
    sh.hwnd_cards.store(hc, Relaxed);
    if hh == 0 || hl == 0 || hc == 0 {
        log("[WIN] LỖI: không lấy được HWND — KHÔNG hiện overlay (không thể chống capture)");
        return Err("không lấy được HWND".into());
    }

    // (2) chống capture TRƯỚC khi hiện; (1) TOOLWINDOW|NOACTIVATE
    for (h, n) in [(hh, "header"), (hl, "log"), (hc, "cards")] {
        win::apply_affinity(h, n);
        win::ensure_styles(h);
        win::subclass_noactivate(h, n);
    }
    // (3) log luôn xuyên chuột; thẻ lõi bắt đầu xuyên chuột (đang ẩn) và nhận chuột khi dải thẻ hiện;
    //     header xuyên chuột chỉ ở chế độ giữ-Ctrl
    logw.set_ignore_cursor_events(true).map_err(e)?;
    cards.set_ignore_cursor_events(true).map_err(e)?;
    header.set_ignore_cursor_events(cfg.header_requires_ctrl).map_err(e)?;
    sh.ui.lock().unwrap().interactive = !cfg.header_requires_ctrl;
    header.set_position(PhysicalPosition::new(cfg.pos.0, cfg.pos.1)).map_err(e)?;

    for w in [&header, &logw, &cards] {
        attach_recovery(app, w);
    }

    // hiện header sau khi tao đã xử lý các lệnh trên (chạy trên luồng chính, sau hàng đợi)
    let h2 = app.clone();
    let sh2 = sh.clone();
    app.run_on_main_thread(move || {
        let hh = sh2.hwnd_header.load(Relaxed);
        if !win::affinity_ok(hh) {
            win::apply_affinity(hh, "header");
        }
        win::show_noactivate(hh);
        relayout(&h2, &sh2);
    })
    .map_err(e)?;
    Ok(())
}

// ---------------------------------------------------------------- tự phục hồi WebView2 (recover.rs)

/// Gắn handler ProcessFailed vào ICoreWebView2 của cửa sổ (API công khai with_webview -> controller()).
fn attach_recovery(app: &AppHandle, w: &WebviewWindow) {
    let (app2, label) = (app.clone(), w.label().to_string());
    let res = w.with_webview(move |pw| {
        let core = match unsafe { pw.controller().CoreWebView2() } {
            Ok(c) => c,
            Err(e) => return log(&format!("[RECOVER] {label}: không lấy được ICoreWebView2: {e}")),
        };
        let (app3, label3) = (app2.clone(), label.clone());
        match recover::com::attach(&core, move |sender, f| on_process_failed(&app3, &label3, sender, f)) {
            Ok(_) => log(&format!("[RECOVER] {label}: đã gắn handler ProcessFailed")),
            Err(e) => log(&format!("[RECOVER] {label}: add_ProcessFailed lỗi: {e}")),
        }
    });
    if let Err(e) = res {
        log(&format!("[RECOVER] {}: with_webview lỗi: {e}", w.label()));
    }
}

/// Chạy trên luồng UI khi WebView2 báo một tiến trình con chết/treo.
fn on_process_failed(app: &AppHandle, label: &str, sender: Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2>, f: recover::Failure) {
    let sh = app.state::<S>().inner().clone();
    if sh.quitting.load(Relaxed) {
        return;
    }
    let action = f.kind.action();
    log(&format!("[RECOVER] {label}: webview2 process failed {} -> {action:?}", f.describe()));
    let now = Instant::now();
    match action {
        recover::Action::LogOnly => {}
        recover::Action::Reload => {
            let idx = LABELS.iter().position(|l| *l == label).unwrap_or(0);
            let (verdict, used, max) = {
                let mut b = sh.budgets.lock().unwrap();
                let v = b.renderer[idx].check(now);
                (v, b.renderer[idx].used(), b.renderer[idx].max())
            };
            match verdict {
                recover::Verdict::Go => {
                    let r = match sender {
                        Some(core) => unsafe { core.Reload() }.map_err(|e| e.to_string()),
                        None => app
                            .get_webview_window(label)
                            .ok_or_else(|| "mất cửa sổ".to_string())
                            .and_then(|w| w.reload().map_err(|e| e.to_string())),
                    };
                    match r {
                        Ok(()) => log(&format!("[RECOVER] {label}: đã nạp lại trang ({used}/{max} lần trong 30 phút)")),
                        Err(e) => log(&format!("[RECOVER] {label}: Reload lỗi: {e}")),
                    }
                }
                recover::Verdict::Cooldown => log(&format!("[RECOVER] {label}: bỏ qua (đang cooldown sau lần nạp lại trước)")),
                recover::Verdict::Exhausted => {
                    log(&format!("[RECOVER] {label}: HẾT ngân sách ({max} lần/30 phút) -> ngừng tự nạp lại"));
                    let tip = sh.push_tip(
                        format!("Cửa sổ {label} của overlay hỏng nhiều lần; khởi động lại overlay sau trận."),
                        vec![],
                        "system".into(),
                        false,
                        true,
                    );
                    emit_tip(app, &tip);
                }
            }
        }
        recover::Action::RecreateAll => {
            let verdict = sh.budgets.lock().unwrap().browser.check(now);
            match verdict {
                // cả 3 cửa sổ dùng chung browser -> handler của cả 3 cùng bắn; cooldown cho đúng lần đầu đi qua
                recover::Verdict::Go => recreate_windows(app, &sh),
                recover::Verdict::Cooldown => {}
                recover::Verdict::Exhausted => log("[RECOVER] browser WebView2 chết quá nhiều lần (3/giờ) -> ngừng tạo lại cửa sổ"),
            }
        }
    }
}

/// Browser WebView2 chết: đóng 3 cửa sổ hỏng rồi tạo lại (cùng nhãn) sau khi tao gỡ xong nhãn cũ.
fn recreate_windows(app: &AppHandle, sh: &S) {
    sh.recovering.store(true, Relaxed);
    log("[RECOVER] browser WebView2 chết: đóng và tạo lại 3 cửa sổ");
    for (label, slot) in LABELS.iter().zip([&sh.hwnd_header, &sh.hwnd_log, &sh.hwnd_cards]) {
        slot.store(0, Relaxed);
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.destroy();
        }
    }
    {
        let mut u = sh.ui.lock().unwrap();
        u.last_layout = None;
        u.log_want = false;
        u.cards_want = false;
    }
    let (app2, sh2) = (app.clone(), sh.clone());
    let _ = std::thread::Builder::new().name("recover".into()).spawn(move || {
        for attempt in 1..=10 {
            std::thread::sleep(Duration::from_millis(500));
            if sh2.quitting.load(Relaxed) {
                break;
            }
            let (tx, rx) = channel();
            let (app3, sh3) = (app2.clone(), sh2.clone());
            let _ = app2.run_on_main_thread(move || {
                if LABELS.iter().any(|l| app3.get_webview_window(l).is_some()) {
                    let _ = tx.send(None); // nhãn cũ chưa được gỡ, thử lại
                    return;
                }
                let _ = tx.send(Some(create_windows(&app3, &sh3)));
            });
            match rx.recv_timeout(Duration::from_secs(10)) {
                Ok(Some(Ok(()))) => {
                    log(&format!("[RECOVER] đã tạo lại 3 cửa sổ (lần thử {attempt})"));
                    break;
                }
                Ok(Some(Err(e))) => {
                    log(&format!("[RECOVER] tạo lại cửa sổ lỗi: {e}"));
                    break;
                }
                _ => {}
            }
        }
        sh2.recovering.store(false, Relaxed);
        let app4 = app2.clone();
        let _ = app2.run_on_main_thread(move || emit_status(&app4, &app4.state::<S>()));
    });
}

fn setup(app: &mut tauri::App, sh: S) -> Result<(), Box<dyn std::error::Error>> {
    let cfg = sh.ui.lock().unwrap().cfg.clone();
    create_windows(app.handle(), &sh)?;

    start_engine(app.handle(), &sh);

    // LOL_COACH_DEMO=1: tip + thẻ lõi mẫu để xem giao diện khi không có game
    // LOL_COACH_DEMO=burst: thêm 300 tip (20 tip/s) để kiểm DOM/heap không phình theo số tip (perf_measure.ps1)
    match std::env::var("LOL_COACH_DEMO").as_deref() {
        Ok("1") => {
            let (hd, shd) = (app.handle().clone(), sh.clone());
            std::thread::Builder::new().name("demo".into()).spawn(move || demo(hd, shd))?;
        }
        Ok("burst") => {
            let (hd, shd) = (app.handle().clone(), sh.clone());
            std::thread::Builder::new().name("demo".into()).spawn(move || {
                demo(hd.clone(), shd.clone());
                for i in 0..300 {
                    std::thread::sleep(Duration::from_millis(50));
                    let tip = serde_json::json!({"type": "tip", "text": format!("Tip thử số {i}: mua Giáp Gai, Rồng sắp lên"), "category": "general",
                        "priority": if i % 7 == 0 { "high" } else { "low" }, "say": false,
                        "parts": [{"text": format!("Tip thử số {i}: mua "), "kind": null}, {"text": "Giáp Gai", "kind": "item"}, {"text": ", ", "kind": null},
                                  {"text": "Rồng", "kind": "objective"}, {"text": " sắp lên", "kind": null}]});
                    demo_event(&hd, &shd, tip);
                }
                log("[DEMO] burst xong: 300 tip");
            })?;
        }
        _ => {}
    }

    // kiểm lại affinity + style mỗi 2 s (luồng ngủ, việc chạy trên luồng chính, ~µs)
    let (h3, sh3) = (app.handle().clone(), sh.clone());
    std::thread::Builder::new().name("capture-guard".into()).spawn(move || loop {
        std::thread::sleep(Duration::from_secs(2));
        if sh3.quitting.load(Relaxed) {
            break;
        }
        let (h4, sh4) = (h3.clone(), sh3.clone());
        let _ = h3.run_on_main_thread(move || guard(&h4, &sh4));
    })?;

    if cfg.header_requires_ctrl {
        let (h5, sh5) = (app.handle().clone(), sh.clone());
        std::thread::Builder::new().name("ctrl-poll".into()).spawn(move || ctrl_poll(h5, sh5))?;
        log("[WIN] header_requires_ctrl: header xuyên chuột, giữ Ctrl trên header để bấm");
    }

    // poll phím 1/2/3 khi dải thẻ hiện (chỉ hoạt động lúc đó): không hook, 0 CPU khi thẻ ẩn
    let (h6, sh6) = (app.handle().clone(), sh.clone());
    std::thread::Builder::new().name("card-key-poll".into()).spawn(move || card_key_poll(h6, sh6))?;
    Ok(())
}

fn demo(app: AppHandle, sh: S) {
    std::thread::sleep(Duration::from_millis(1500));
    log("[DEMO] LOL_COACH_DEMO=1: phát tip + thẻ lõi mẫu");
    let part = |t: &str, k: Option<&str>| serde_json::json!({"text": t, "kind": k});
    // say=true: hiện ở chế độ "chỉ tip đang đọc" (demo không qua engine nên không phát tiếng)
    let tip = serde_json::json!({"type": "tip", "text": "Mua Giáp Gai trước khi Rồng xuất hiện, Jinx đang dùng Tốc Biến",
        "category": "general", "priority": "high", "say": true,
        "parts": [part("Mua ", None), part("Giáp Gai", Some("item")), part(" trước khi ", None), part("Rồng", Some("objective")),
                  part(" xuất hiện, ", None), part("Jinx", Some("champion")), part(" đang dùng ", None), part("Tốc Biến", Some("spell"))]});
    demo_event(&app, &sh, tip);
    std::thread::sleep(Duration::from_millis(800));
    let cards = serde_json::json!({"type": "augments", "level": 7, "cards": [
        {"id": "a1", "name": "Pháo Đài", "tier": "A", "winRate": 0.524, "pickRate": 0.081, "tag": "Chống chịu · hợp đỡ đòn", "isBestPick": false},
        {"id": "a2", "name": "Thần Tốc", "tier": "S+", "winRate": 0.571, "pickRate": 0.143, "tag": "Tốc đánh · combo với Jinx", "isBestPick": true},
        {"id": "a3", "name": "Hồi Phục", "tier": "B", "winRate": 0.488, "pickRate": 0.035, "tag": "Hồi máu · trùng lõi đã có", "isBestPick": false}]});
    demo_event(&app, &sh, cards);
}

/// Sự kiện mẫu dạng JSON (đúng định dạng EngineEvent) -> cùng đường áp như sự kiện engine thật.
fn demo_event(app: &AppHandle, sh: &S, v: serde_json::Value) {
    match serde_json::from_value::<EngineEvent>(v) {
        Ok(ev) => apply(app, sh, bridge::action(ev)),
        Err(e) => log(&format!("[DEMO] sự kiện mẫu sai định dạng: {e}")),
    }
}

fn guard(app: &AppHandle, sh: &Shared) {
    for (label, slot) in [("header", &sh.hwnd_header), ("log", &sh.hwnd_log), ("cards", &sh.hwnd_cards)] {
        let h = slot.load(Relaxed);
        if !win::alive(h) {
            continue;
        }
        if !win::affinity_ok(h) {
            log(&format!("[WIN] {label}: affinity chống capture bị mất, áp lại"));
            win::apply_affinity(h, label);
        }
        if win::ensure_styles(h) {
            log(&format!("[WIN] {label}: ex-style bị ghi đè, thêm lại TOOLWINDOW|NOACTIVATE"));
        }
    }
    // log LUÔN xuyên chuột; cards nhận chuột khi dải thẻ hiện (bấm thẻ), còn lại xuyên chuột
    let cards_off = sh.ui.lock().unwrap().cards.is_empty();
    for (label, slot, click_through) in [("log", &sh.hwnd_log, true), ("cards", &sh.hwnd_cards, cards_off)] {
        let h = slot.load(Relaxed);
        if win::alive(h) && win::is_click_through(h) != click_through {
            log(&format!("[WIN] {label}: đặt lại xuyên chuột = {click_through}"));
            if let Some(w) = app.get_webview_window(label) {
                let _ = w.set_ignore_cursor_events(click_through);
            }
        }
    }
}

/// Chế độ header_requires_ctrl: thăm dò 20 lần/s (GetAsyncKeyState + GetCursorPos, không hook, không vẽ).
fn ctrl_poll(app: AppHandle, sh: S) {
    let mut interactive = false;
    while !sh.quitting.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
        let hh = sh.hwnd_header.load(Relaxed);
        let want = win::ctrl_over(hh) || (interactive && win::lbutton_down());
        if want == interactive {
            continue;
        }
        interactive = want;
        if let Some(w) = app.get_webview_window("header") {
            let _ = w.set_ignore_cursor_events(!want);
        }
        sh.ui.lock().unwrap().interactive = want;
        let sh2 = sh.clone();
        let _ = app.run_on_main_thread(move || {
            win::ensure_styles(sh2.hwnd_header.load(Relaxed));
        });
        emit_status(&app, &sh);
    }
}

/// Bắt phím 1/2/3 (hàng số + numpad) khi dải thẻ đang hiện: thăm dò 20 lần/s, KHÔNG hook.
/// So cạnh lên để mỗi lần nhấn chỉ ghi nhận một lần; bỏ qua SUPPRESS_MS sau SendInput của `pick_card`.
fn card_key_poll(app: AppHandle, sh: S) {
    let mut prev = [false; 3];
    while !sh.quitting.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
        let pending = {
            let u = sh.ui.lock().unwrap();
            !u.cards.is_empty() && u.picked.is_none()
        };
        if !pending {
            prev = [false; 3];
            continue;
        }
        let down = [0, 1, 2].map(|i| win::key_down(pick::VK_MAIN[i]) || win::key_down(pick::VK_NUMPAD[i]));
        let pressed = pick::edge(prev, down);
        prev = down; // cập nhật cả khi bị chặn: thả phím không sinh cạnh giả
        let Some(index) = pressed else { continue };
        if pick::suppressed(now_ms(), sh.pick_sent.load(Relaxed), pick::SUPPRESS_MS) {
            continue;
        }
        let still = {
            let u = sh.ui.lock().unwrap();
            !u.cards.is_empty() && u.picked.is_none() && pick::valid_index(index, u.cards.len())
        };
        if !still {
            continue;
        }
        log(&format!("[UI] phím {index} -> Command::Pick"));
        if sh.send(Command::Pick { index }) {
            mark_picked(&app, &sh, index);
        }
    }
}

fn shutdown(sh: &Shared) {
    if sh.quitting.swap(true, Relaxed) {
        return;
    }
    let cfg = sh.ui.lock().unwrap().cfg.clone();
    cfg.save();
    // Quit -> engine lưu báo cáo trận SR (nếu đang trận), huỷ OCR, phát Exit; pump báo done. Chờ tối đa 2.5 s.
    if let Some(tx) = sh.engine.lock().unwrap().take() {
        tx.send(Command::Quit);
    }
    if let Some(rx) = sh.engine_done.lock().unwrap().take() {
        if rx.recv_timeout(Duration::from_millis(2500)).is_err() {
            log("[ENGINE] engine chưa dừng sau 2.5 s: thoát luôn");
        }
    }
    log("[WIN] overlay đóng");
}

fn main() {
    // log ISO 8601 (overlay + engine + TTS cùng một file) + panic hook ghi backtrace trước khi abort
    lc_log::init("overlay_tauri");
    // MỘT bản duy nhất (lỗi 2026-11-30: hai bản = hai bộ cửa sổ đè nhau + hai engine cùng đọc TTS). Mutex dùng chung
    // lol_coach::sys::single_instance: "lol-coach-rs-engine" = cùng mutex với lol-coach.exe (engine headless) ->
    // không bao giờ có hai engine; "lol-coach-overlay-tauri" = cùng mutex với overlay Tauri bản cũ.
    // LOL_COACH_PERF=1 (tools/perf_measure.ps1): mutex riêng -> đo được song song với overlay người dùng đang mở
    // (không phải đóng nó); script đặt USERPROFILE tạm nên file log của bản đo cũng tách riêng.
    let perf = std::env::var("LOL_COACH_PERF").as_deref() == Ok("1");
    let names: &[&str] = if perf { &["lol-coach-overlay-tauri-perf"] } else { &["lol-coach-overlay-tauri", "lol-coach-rs-engine"] };
    let mut _instance = Vec::with_capacity(names.len());
    for n in names {
        match lol_coach::sys::single_instance(n) {
            Some(g) => _instance.push(g), // giữ tới hết main
            None => {
                log(&format!("[WIN] đã có overlay/engine lol-coach khác đang chạy (mutex {n}) -> thoát (không mở bản thứ hai)"));
                return;
            }
        }
    }
    if !perf && win::overlay_rs_running() {
        log("[WIN] overlay egui cũ (lol-coach-overlay.exe) đang chạy -> thoát để không chồng hai overlay; đóng nó rồi mở lại");
        return;
    }
    // job object TRƯỚC khi WebView2 khởi chạy: msedgewebview2 tự vào job, đóng theo overlay kể cả khi abort
    win::kill_children_on_exit();
    let _ = rustls::crypto::ring::default_provider().install_default();
    // BELOW_NORMAL cho cả tiến trình (engine, TTS, WebView2 kế thừa): game luôn được CPU trước
    lol_coach::sys::lower_process_priority();
    log("[WIN] tiến trình overlay chạy ưu tiên BELOW_NORMAL");
    let cfg = config::Config::load();
    log(&format!("[WIN] overlay Tauri khởi động (engine in-process, TTS Piper vi-VN); cấu hình: {cfg:?}"));
    let sh: S = Arc::new(Shared {
        engine: Mutex::new(None),
        engine_done: Mutex::new(None),
        ui: Mutex::new(Ui {
            paused: false,
            in_game: false,
            engine_dead: None,
            collapsed: false,
            interactive: true,
            tips: VecDeque::with_capacity(MAX_TIPS),
            next_id: 0,
            cfg,
            header_css: (ORB, ORB),
            log_css: (0.0, 0.0),
            log_want: false,
            cards_css: (0.0, 0.0),
            cards_want: false,
            last_layout: None,
            cards: Arc::from(Vec::new()),
            cards_level: 0,
            picked: None,
            cards_gen: 0,
            speak_until: 0,
            ocr_until: 0,
            tts_on: false,
        }),
        gen: AtomicU64::new(0),
        hwnd_header: AtomicIsize::new(0),
        hwnd_log: AtomicIsize::new(0),
        hwnd_cards: AtomicIsize::new(0),
        quitting: AtomicBool::new(false),
        pick_sent: AtomicU64::new(0),
        recovering: AtomicBool::new(false),
        budgets: Mutex::new(RecoverBudgets {
            renderer: [recover::Budget::renderer(), recover::Budget::renderer(), recover::Budget::renderer()],
            browser: recover::Budget::browser(),
        }),
        perf,
    });
    let sh_setup = sh.clone();
    let sh_exit = sh.clone();
    let app = tauri::Builder::default()
        .manage(sh)
        .invoke_handler(tauri::generate_handler![
            snapshot,
            engine_cmd,
            pick_card,
            tts_test,
            reroll_ocr,
            adjust_alpha,
            toggle_collapse,
            set_history,
            restart_engine,
            quit_app,
            fit_header,
            fit_log,
            fit_cards,
            perf_report
        ])
        .on_window_event(|window, event| {
            if window.label() != "header" {
                return;
            }
            if let WindowEvent::Moved(p) = event {
                let sh = window.state::<S>();
                sh.ui.lock().unwrap().cfg.pos = (p.x, p.y);
                relayout(window.app_handle(), &sh);
            }
        })
        .setup(move |app| setup(app, sh_setup))
        .build(tauri::generate_context!())
        .expect("không khởi tạo được Tauri");
    app.run(move |_h, ev| match ev {
        // đóng hết cửa sổ khi đang tự phục hồi (code None = không phải app.exit) -> KHÔNG thoát
        RunEvent::ExitRequested { code: None, api, .. } if sh_exit.recovering.load(Relaxed) => {
            log("[RECOVER] chặn thoát trong lúc tạo lại cửa sổ");
            api.prevent_exit();
        }
        RunEvent::Exit => shutdown(&sh_exit),
        _ => {}
    });
}
