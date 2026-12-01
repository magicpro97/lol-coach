//! The engine: port of `overlay_engine.py::main` (97-180, `tip` 52-64) and `lol_coach.main` (2798).
//!
//! One thread owns every coach. It waits on ONE input channel with the poll deadline as timeout
//! (button presses are handled at once, no busy-wait), then polls the Live Client API once:
//!
//! - waiting for a game: TCP probe of :2999 (0.3 s) every `Config::poll_idle_sec` (2 s);
//! - in game: one HTTP request every `Config::poll_sec` (0.5 s), keep-alive, no probe;
//! - mode not coached (CHERRY, SWIFTPLAY, ...): the coach is off and the poll slows to 2 s, only to
//!   notice the end of the game;
//! - ARAM / ARAM Mayhem -> `lc_aram::MayhemAdvisor` (decides its own OCR milestones, see below),
//!   everything else -> `lc_coach::SrCoach` (`step` = detect + TipSelector, at most ONE line per poll);
//! - [`END_MISSES`] failed polls in a row = game over: SR summary + `history::save_report`,
//!   "=== Kết thúc trận ===", fresh coach (Python ended on the first miss; one timeout mid-game
//!   then wiped the coach state);
//! - out of game: champ select runs on the lc-draft thread (`ensure_started`), its tips come back
//!   through the same input channel.
//!
//! OCR rule (owner): only (a) `Command::Ocr` (button) or (b) ARAM Mayhem at an augment milestone
//! level not read yet, as a burst (<= 6 runs, >= 1.5 s apart, stops at 3 cards / level up / pick /
//! 25 s). (b) lives in `MayhemAdvisor::step` (lc-aram owns `AUG_LEVELS` and the burst state); the
//! engine only adds `cancel_ocr` when the game leaves ARAM or ends. SR never reaches the advisor.
//!
//! Hot path (one poll): parse + `step` + channel sends. No file I/O except the `[COACH]` log line of
//! a spoken tip (at most one per poll, as Python); reports, coach creation and data loading happen
//! at game start/end or on background threads.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lc_aram::{AdvisorOptions, MayhemAdvisor};
use lc_coach::SrCoach;
use lc_core::{AugmentCard, Category, Coach, Command, Config, EngineEvent, GameSnapshot, Priority, Tip, TipOut};

/// Consecutive failed polls (after being in game) that mean the game is over.
pub const END_MISSES: u32 = 3;
/// Fixed line for the "Thử giọng" button (Vietnamese only).
pub const TTS_TEST_LINE: &str = "Xin chào, đây là giọng đọc thử của huấn luyện viên Liên Minh.";
/// Python `overlay_engine.main` first tip.
pub const READY_LINE: &str = "Engine sẵn sàng. Đang chờ trận...";
/// Python `lol_coach.main` greeting when the game is joined before `CATCHUP_MIN_T`.
pub const HELLO_LINE: &str = "Đã kết nối coach. Chúc bạn đánh tốt.";
pub const GAME_OVER_LINE: &str = "=== Kết thúc trận ===";
/// LCU rediscovery interval for the champ-select fallback (only when the draft thread is off).
const LCU_RETRY: Duration = Duration::from_secs(10);

// ------------------------------------------------------------------------------------------------
// speaking
// ------------------------------------------------------------------------------------------------

/// Where spoken tips go. Production: [`lc_tts::Tts`] (Piper vi-VN, Vietnamese only); tests: a recorder.
pub trait Speaker: Send {
    fn speak(&self, tip: &Tip);
    /// Drop the queue and cut the current line (pause).
    fn flush(&self) {}
    /// "Thử giọng" (Command::TtsTest).
    fn test(&self) {}
}

impl Speaker for lc_tts::Tts {
    fn speak(&self, tip: &Tip) {
        lc_tts::Tts::speak(self, &tip.text, tip.priority, Some(tip.category.as_str()));
    }
    fn flush(&self) {
        lc_tts::Tts::flush(self);
    }
    fn test(&self) {
        self.speak_test(TTS_TEST_LINE);
    }
}

// ------------------------------------------------------------------------------------------------
// options
// ------------------------------------------------------------------------------------------------

pub type SrFactory = Box<dyn FnMut() -> SrCoach + Send>;
pub type MayhemFactory = Box<dyn FnOnce() -> MayhemAdvisor + Send>;

/// Everything the engine needs; [`EngineOptions::production`] is the real app.
pub struct EngineOptions {
    pub cfg: Config,
    pub speaker: Option<Box<dyn Speaker>>,
    /// New SR coach (at start and after every game).
    pub sr: SrFactory,
    /// ARAM advisor, built once on the engine thread (Python kept one for the whole session).
    pub mayhem: Option<MayhemFactory>,
    /// Start the lc-draft champ-select thread.
    pub draft: bool,
    /// Python `champ_select_tip` fallback when the draft thread is off/failed (LCU GET only).
    pub lcu_fallback: bool,
    /// Directory for `match_<ts>.txt/json`; `None` = do not save.
    pub report_dir: Option<PathBuf>,
    /// Load the highlight lexicon (lc-ddragon, may fetch item names once) on a background thread.
    pub spans: bool,
    pub end_misses: u32,
}

impl EngineOptions {
    /// The real app: Piper TTS (vi-VN only), habits from `~/lol_coach_logs`, ARAM advisor with
    /// Windows OCR, draft thread, reports saved.
    pub fn production(cfg: Config) -> EngineOptions {
        let speaker: Option<Box<dyn Speaker>> = match lc_tts::Tts::start(&cfg) {
            Ok(t) => Some(Box::new(t)),
            Err(e) => {
                lc_log::log(&format!("[TTS] tắt: {e}"));
                None
            }
        };
        EngineOptions::production_with(cfg, speaker)
    }

    /// [`EngineOptions::production`] with a speaker the host built itself (overlay-tauri: lc-tts
    /// with a `report` callback that shows TTS errors / "Thử giọng" results as tips). Does not start
    /// a second TTS.
    pub fn production_with(cfg: Config, speaker: Option<Box<dyn Speaker>>) -> EngineOptions {
        EngineOptions {
            cfg,
            speaker,
            sr: Box::new(|| SrCoach::new(None)),
            mayhem: Some(Box::new(|| MayhemAdvisor::new(AdvisorOptions::default()))),
            draft: true,
            lcu_fallback: true,
            report_dir: Some(lc_core::paths::log_dir()),
            spans: true,
            end_misses: END_MISSES,
        }
    }

    /// No TTS, no network besides the Live Client URL in `cfg`, no draft, no lexicon, no reports.
    pub fn headless(cfg: Config) -> EngineOptions {
        EngineOptions {
            cfg,
            speaker: None,
            sr: Box::new(|| SrCoach::for_test(Default::default())),
            mayhem: None,
            draft: false,
            lcu_fallback: false,
            report_dir: None,
            spans: false,
            end_misses: END_MISSES,
        }
    }
}

// ------------------------------------------------------------------------------------------------
// public handle (what overlay-tauri links in-process)
// ------------------------------------------------------------------------------------------------

/// Messages into the engine thread: UI commands plus internal sources, one channel so the engine
/// blocks in exactly one place.
pub enum Input {
    Cmd(Command),
    /// A champ-select tip from the lc-draft thread.
    Draft(Tip),
    /// The highlight lexicon finished loading in the background.
    Lexicon(Box<lc_ddragon::spans::Lexicon>),
}

/// Clonable command sender handed to the UI.
#[derive(Clone)]
pub struct CommandSender(Sender<Input>);

impl CommandSender {
    /// false = the engine has stopped.
    pub fn send(&self, cmd: Command) -> bool {
        self.0.send(Input::Cmd(cmd)).is_ok()
    }

    /// JSON form (`{"cmd":"pick","index":2}`), for tools/tests and the old stdin protocol.
    pub fn send_json(&self, line: &str) -> Result<(), String> {
        let cmd: Command = serde_json::from_str(line).map_err(|e| format!("lệnh không hợp lệ: {e}"))?;
        if self.send(cmd) {
            Ok(())
        } else {
            Err("engine đã dừng".into())
        }
    }
}

/// The running engine. `cmd_tx` -> commands; `event_rx` <- events (block on it from a UI thread,
/// e.g. Tauri: `for ev in engine.event_rx.iter() { app.emit(...) }`). `EngineEvent::Exit` is the
/// last event.
pub struct Engine {
    pub cmd_tx: CommandSender,
    pub event_rx: Receiver<EngineEvent>,
    thread: Option<JoinHandle<()>>,
    polls: Arc<AtomicU64>,
}

impl Engine {
    /// Spawn the engine thread (name "engine").
    pub fn start(opts: EngineOptions) -> Engine {
        let (in_tx, in_rx) = mpsc::channel::<Input>();
        let (ev_tx, ev_rx) = mpsc::channel::<EngineEvent>();
        let tx2 = in_tx.clone();
        let polls = Arc::new(AtomicU64::new(0));
        let p2 = polls.clone();
        let thread = std::thread::Builder::new()
            .name("engine".into())
            .spawn(move || run(opts, tx2, in_rx, ev_tx, p2))
            .map_err(|e| lc_log::log(&format!("[ENGINE] không tạo được luồng: {e}")))
            .ok();
        Engine { cmd_tx: CommandSender(in_tx), event_rx: ev_rx, thread, polls }
    }

    pub fn send(&self, cmd: Command) -> bool {
        self.cmd_tx.send(cmd)
    }

    /// Live Client polls done so far (diagnostics/tests).
    pub fn polls(&self) -> u64 {
        self.polls.load(Ordering::Relaxed)
    }

    /// Send `Quit` and wait for the thread (at most one in-flight poll, <= 2 s).
    pub fn shutdown(mut self) {
        self.cmd_tx.send(Command::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.cmd_tx.send(Command::Quit);
    }
}

/// Event as one JSON line (the old overlay_engine.py stdout protocol), for tests/tools.
pub fn event_json(ev: &EngineEvent) -> String {
    serde_json::to_string(ev).unwrap_or_default()
}

// ------------------------------------------------------------------------------------------------
// the loop
// ------------------------------------------------------------------------------------------------

fn run(mut opts: EngineOptions, in_tx: Sender<Input>, in_rx: Receiver<Input>, ev: Sender<EngineEvent>, polls: Arc<AtomicU64>) {
    let mut live = match lc_api::LiveClient::new(opts.cfg.clone()) {
        Ok(l) => l,
        Err(e) => {
            let _ = ev.send(EngineEvent::Error { text: e.to_string() });
            let _ = ev.send(EngineEvent::Exit);
            return;
        }
    };
    if opts.spans {
        let tx = in_tx.clone();
        let _ = std::thread::Builder::new().name("tip-spans".into()).spawn(move || {
            let lx = lc_ddragon::spans::Lexicon::load();
            let _ = tx.send(Input::Lexicon(Box::new(lx)));
        });
    }
    let mut draft_on = false;
    if opts.draft {
        let (dtx, drx) = mpsc::channel::<Tip>();
        let fwd = in_tx.clone();
        let forward = std::thread::Builder::new().name("draft-fwd".into()).spawn(move || {
            for t in drx {
                if fwd.send(Input::Draft(t)).is_err() {
                    break;
                }
            }
        });
        draft_on = forward.is_ok() && lc_draft::coach::ensure_started(dtx);
    }
    drop(in_tx); // only the UI handle + helpers keep the channel open
    opts.lcu_fallback &= !draft_on;
    let mut core = EngineCore::new(opts, ev);
    core.hello();
    'outer: loop {
        let deadline = Instant::now() + core.poll_interval();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match in_rx.recv_timeout(left) {
                Ok(input) => {
                    if !core.on_input(input) {
                        break 'outer;
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => break 'outer,
            }
        }
        if core.paused {
            continue;
        }
        let snap = live.fetch();
        polls.fetch_add(1, Ordering::Relaxed);
        core.on_poll(snap);
    }
    if draft_on {
        lc_draft::coach::stop();
    }
    core.shutdown();
}

/// Loop timing (filled by [`EngineCore::on_poll`]): work per poll, network excluded.
#[derive(Debug, Default, Clone)]
pub struct LoopStats {
    pub polls: u64,
    pub work_total: Duration,
    pub work_max: Duration,
}

impl LoopStats {
    pub fn avg(&self) -> Duration {
        if self.polls == 0 {
            Duration::ZERO
        } else {
            self.work_total / self.polls as u32
        }
    }
}

/// The engine state machine without threads or network: feed it snapshots and inputs.
/// Public so tests and benchmarks drive it directly.
pub struct EngineCore {
    cfg: Config,
    out: Sender<EngineEvent>,
    speaker: Option<Box<dyn Speaker>>,
    spans: Option<lc_ddragon::spans::Lexicon>,
    game_snap: Option<GameSnapshot>,
    sr_factory: SrFactory,
    pub sr: SrCoach,
    pub mayhem: Option<MayhemAdvisor>,
    report_dir: Option<PathBuf>,
    end_misses: u32,
    lcu_fallback: bool,
    lcu: Option<lc_api::LcuClient>,
    lcu_next_try: Option<Instant>,
    last_pick: String,
    pub in_game: bool,
    pub in_aram: bool,
    /// Game mode is neither SR nor ARAM: coach off, slow poll.
    pub mode_off: bool,
    pub paused: bool,
    misses: u32,
    cards_key: Option<(Vec<String>, i64)>,
    pub stats: LoopStats,
}

impl EngineCore {
    pub fn new(mut opts: EngineOptions, out: Sender<EngineEvent>) -> EngineCore {
        let sr = (opts.sr)();
        let mayhem = opts.mayhem.take().map(|f| f());
        EngineCore {
            cfg: opts.cfg,
            out,
            speaker: opts.speaker,
            spans: None,
            game_snap: None,
            sr_factory: opts.sr,
            sr,
            mayhem,
            report_dir: opts.report_dir,
            end_misses: opts.end_misses.max(1),
            lcu_fallback: opts.lcu_fallback,
            lcu: None,
            lcu_next_try: None,
            last_pick: String::new(),
            in_game: false,
            in_aram: false,
            mode_off: false,
            paused: false,
            misses: 0,
            cards_key: None,
            stats: LoopStats::default(),
        }
    }

    /// First events (Python: status + "Engine sẵn sàng").
    pub fn hello(&mut self) {
        self.status();
        self.emit(Tip::silent(READY_LINE, Category::System));
    }

    /// 0.5 s in a coached game (and while confirming the game end), 2 s otherwise.
    pub fn poll_interval(&self) -> Duration {
        let fast = (self.in_game && !self.mode_off) || self.misses > 0;
        Duration::from_secs_f64(if fast { self.cfg.poll_sec } else { self.cfg.poll_idle_sec }.max(0.001))
    }

    fn status(&self) {
        let _ = self.out.send(EngineEvent::Status { paused: self.paused, in_game: self.in_game });
    }

    fn error(&self, text: impl Into<String>) {
        let text = text.into();
        lc_log::log(&format!("[ENGINE] lỗi: {text}"));
        let _ = self.out.send(EngineEvent::Error { text });
    }

    /// Python `overlay_engine.tip`: spans for display, speak if `say` (not while paused), send to UI.
    fn emit(&mut self, t: Tip) {
        if t.say {
            lc_log::log(&format!("[COACH] {}", t.text));
            if !self.paused {
                if let Some(s) = &self.speaker {
                    s.speak(&t);
                }
            }
        }
        let spans = match &self.spans {
            Some(lx) if !t.text.is_empty() => lx.spans(&t.text),
            _ => Vec::new(),
        };
        let _ = self.out.send(EngineEvent::Tip(TipOut::from_tip(&t, &spans)));
    }

    /// false = quit.
    pub fn on_input(&mut self, input: Input) -> bool {
        match input {
            Input::Cmd(c) => return self.on_command(c),
            Input::Draft(t) => {
                if !self.in_game {
                    self.emit(t);
                }
            }
            Input::Lexicon(mut lx) => {
                if let Some(s) = &self.game_snap {
                    lx.add_game(s);
                }
                self.spans = Some(*lx);
            }
        }
        true
    }

    /// One UI command (overlay_engine.py 110-150). false = quit.
    pub fn on_command(&mut self, cmd: Command) -> bool {
        match cmd {
            Command::Quit => return false,
            Command::Pause | Command::Resume | Command::TogglePause => {
                self.paused = match cmd {
                    Command::TogglePause => !self.paused,
                    c => c == Command::Pause,
                };
                if self.paused {
                    if let Some(s) = &self.speaker {
                        s.flush();
                    }
                }
                self.status();
            }
            Command::TtsTest => match &self.speaker {
                Some(s) => s.test(),
                None => self.error("TTS chưa khởi tạo (thiếu giọng Piper tiếng Việt)"),
            },
            Command::SetPosition { .. } | Command::JungleAnswer => {
                let snap = self.game_snap.take();
                let tips = self.sr.command(&cmd, snap.as_ref());
                self.game_snap = snap;
                for t in tips {
                    self.emit(t);
                }
            }
            Command::Ocr | Command::Choose { .. } | Command::Pick { .. } | Command::Reset => {
                let Some(adv) = self.mayhem.as_mut() else {
                    self.error("MayhemAdvisor không khả dụng");
                    return true;
                };
                let tips = match &cmd {
                    Command::Pick { index } => adv
                        .pick(&index.to_string())
                        .into_iter()
                        .map(|t| Tip::with(t, Category::Mayhem, Priority::Low))
                        .collect(),
                    // Ocr = button read (always reads now), Choose, Reset: lc-aram's Coach::command
                    other => adv.command(other, None),
                };
                for t in tips {
                    self.emit(t);
                }
                self.sync_cards();
            }
        }
        true
    }

    /// One poll result. `None` = API down / no game.
    pub fn on_poll(&mut self, snap: Option<GameSnapshot>) {
        let t0 = Instant::now();
        match snap {
            Some(s) => self.in_game_poll(s),
            None if self.in_game => {
                self.misses += 1;
                if self.misses >= self.end_misses {
                    self.end_game();
                }
            }
            None => self.champ_select_fallback(),
        }
        let dt = t0.elapsed();
        self.stats.polls += 1;
        self.stats.work_total += dt;
        self.stats.work_max = self.stats.work_max.max(dt);
    }

    fn in_game_poll(&mut self, s: GameSnapshot) {
        self.misses = 0;
        let aram = self.mayhem.is_some() && lc_aram::is_aram(&s);
        if !self.in_game {
            self.in_game = true;
            self.mode_off = !aram && !lc_coach::mode_supported(&s);
            lc_log::log(&format!(
                "[ENGINE] vào trận: mode={} map={} t={:.0}s",
                s.game_data.game_mode,
                s.game_data.map_number,
                s.game_time()
            ));
            self.status();
            if let Some(lx) = self.spans.as_mut() {
                lx.add_game(&s);
            }
            if self.mode_off {
                let m = if s.game_data.game_mode.is_empty() { "?" } else { s.game_data.game_mode.as_str() };
                self.emit(Tip::silent(format!("Chế độ {m} chưa được hỗ trợ: tắt coach trận này."), Category::System));
            } else if !aram && s.game_time() < lc_coach::consts::CATCHUP_MIN_T {
                self.emit(Tip::with(HELLO_LINE, Category::System, Priority::Low));
            }
        }
        if aram {
            self.in_aram = true;
            let tips = self.mayhem.as_mut().map(|a| a.step(&s)).unwrap_or_default();
            for t in tips {
                self.emit(t);
            }
            self.sync_cards();
        } else {
            if self.in_aram {
                self.leave_aram();
            }
            if !self.mode_off {
                // SrCoach::step = detect + TipSelector: at most one line per poll (kept as a guard)
                let mut tips = self.sr.step(&s);
                tips.truncate(1);
                for t in tips {
                    self.emit(t);
                }
            }
        }
        self.game_snap = Some(s);
    }

    fn leave_aram(&mut self) {
        self.in_aram = false;
        if let Some(a) = self.mayhem.as_mut() {
            a.cancel_ocr();
        }
        if self.cards_key.take().is_some() {
            let _ = self.out.send(EngineEvent::AugmentsHide);
        }
    }

    /// Python game-end branch: summary + report (SR), cancel OCR (ARAM), fresh coach.
    fn end_game(&mut self) {
        self.in_game = false;
        self.misses = 0;
        if self.in_aram {
            self.leave_aram();
            lc_log::log("=== KẾT THÚC TRẬN ARAM MAYHEM ===");
        } else {
            self.save_sr_report();
        }
        self.mode_off = false;
        self.game_snap = None;
        self.sr = (self.sr_factory)();
        self.status();
        self.emit(Tip::silent(GAME_OVER_LINE, Category::System));
    }

    fn save_sr_report(&mut self) {
        if self.sr.snapshots.is_empty() {
            return;
        }
        let summary = self.sr.summary_text();
        lc_log::log(&format!("=== TỔNG KẾT TRẬN ===\n{summary}"));
        if let Some(dir) = &self.report_dir {
            match lc_coach::history::save_report(dir, &self.sr.snapshots, &summary) {
                Some(p) => lc_log::log(&format!("Đã lưu: {}", p.display())),
                None => lc_log::log("[ENGINE] không lưu được báo cáo trận"),
            }
        }
    }

    /// Python `champ_select_tip` (only when the lc-draft thread is not running).
    fn champ_select_fallback(&mut self) {
        if !self.lcu_fallback {
            return;
        }
        if self.lcu.is_none() {
            let now = Instant::now();
            if self.lcu_next_try.is_some_and(|t| now < t) {
                return;
            }
            self.lcu_next_try = Some(now + LCU_RETRY);
            self.lcu = lc_api::LcuClient::discover(&[]);
        }
        let Some(lcu) = &self.lcu else { return };
        match lc_coach::pick::champ_select_tip(lcu) {
            Some(pick) if pick != self.last_pick => {
                self.last_pick = pick.clone();
                lc_log::log(&format!("[PICK] {pick}"));
                self.emit(Tip::with(pick, Category::Pick, Priority::Low));
            }
            _ => {}
        }
    }

    /// Show/hide the augment cards when the advisor's pending offer changes (cold path).
    fn sync_cards(&mut self) {
        let Some(adv) = &self.mayhem else { return };
        let key = adv.state.pending.as_ref().filter(|p| !p.ids.is_empty()).map(|p| (p.ids.clone(), p.level));
        if key == self.cards_key {
            return;
        }
        let ev = match &key {
            Some((_, level)) => EngineEvent::Augments { level: *level, cards: augment_cards(adv) },
            None => EngineEvent::AugmentsHide,
        };
        self.cards_key = key;
        let _ = self.out.send(ev);
    }

    /// Quit: SR report if a game was running (Python KeyboardInterrupt path), cancel OCR, Exit.
    pub fn shutdown(&mut self) {
        if self.in_game && !self.in_aram {
            self.save_sr_report();
        }
        if let Some(a) = self.mayhem.as_mut() {
            a.cancel_ocr();
        }
        let _ = self.out.send(EngineEvent::Exit);
    }
}

/// Cards of the pending offer, screen order. Tier/rates from real data (ARAMKit) when known, else
/// the heuristic rank (best "A", others "B"). `isBestPick` = highest `score_card`.
pub fn augment_cards(adv: &MayhemAdvisor) -> Vec<AugmentCard> {
    let Some(p) = adv.state.pending.as_ref() else { return Vec::new() };
    let prof = adv.prof.clone().unwrap_or_default();
    let picks = adv.picks();
    let offers: Vec<lc_aram::Augment> = p.ids.iter().filter_map(|id| adv.db.by_id(id).cloned()).take(3).collect();
    let scores: Vec<f64> = offers
        .iter()
        .map(|a| lc_aram::score::score_card(a, &prof, &picks, Some(&adv.db), p.level).score)
        .collect();
    let best = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _)| i);
    offers
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let (tier, rec, _) = adv.db.real_tier(a, &prof.id);
            let tier = tier.trim().to_uppercase();
            let tier = if ["S+", "S", "A", "B"].contains(&tier.as_str()) {
                tier
            } else if !tier.is_empty() {
                "B".to_string()
            } else if Some(i) == best {
                "A".to_string()
            } else {
                "B".to_string()
            };
            AugmentCard {
                id: a.id.clone(),
                name: lc_aram::score::aug_name(a, &p.lang).to_string(),
                tier,
                win_rate: rec.as_ref().map(|r| r.wr),
                pick_rate: rec.as_ref().and_then(|r| r.pr),
                tag: lc_aram::augments::short_tags_vi(a, 2),
                is_best_pick: Some(i) == best,
            }
        })
        .collect()
}
