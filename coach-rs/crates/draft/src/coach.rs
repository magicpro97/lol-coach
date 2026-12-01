//! Draft speaking policy + LCU polling loop. Python draft_coach.py `DraftCoach` (1418-1544),
//! `_read_state` (1555), `run_loop` (1582), `ensure_started` (1610), `once` (1621), `demo` (1671).
//!
//! `say` rules (1443): never repeat a text; non-urgent lines need `COOLDOWN_SEC` since the last;
//! urgent = priority high; TTS category "draft" -> [`Category::Pick`]. `feed` (1468) is silent
//! outside "ChampSelect" and resets on phase exit; enemy/bench changes are debounced
//! `DEBOUNCE_SEC`. The LCU is only ever read (GET), never written.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lc_api::LcuClient;
use lc_core::{Category, Priority, Tip};
use serde_json::{json, Value};

use crate::analyzer::{counter_text, gaps_text, render_full, synergy_text, Analyzer};
use crate::champ::ChampDb;
use crate::session::{act, parse_session, row, Draft, Fx};
use crate::tables::{COOLDOWN_SEC, DEBOUNCE_SEC};

/// Seconds since the first call (Python `time.monotonic`).
pub fn monotonic() -> f64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_secs_f64()
}

/// Python `class DraftCoach`. `clock` is injectable (tests drive time explicitly).
pub struct DraftCoach {
    pub az: Analyzer,
    pub clock: Box<dyn Fn() -> f64 + Send>,
    /// Where `last_advice.txt` goes (Python `out_dir`, default `DRAFT_DIR`); `None` = don't write.
    pub out_dir: Option<PathBuf>,
    /// Log every spoken line as `[PICK] ...` (Python `printer=print`).
    pub log_lines: bool,
    pub active: bool,
    session_key: Option<(Value, Value)>,
    spoken: HashSet<String>,
    last_spoken_at: f64,
    enemy_sig: Option<Vec<(String, bool)>>,
    enemy_changed_at: Option<f64>,
    enemy_spoken_sig: Option<Vec<(String, bool)>>,
    turn_spoken: HashSet<Option<i64>>,
    ban_spoken: bool,
    lock_spoken: bool,
    bench_sig: Option<Vec<Option<String>>>,
    bench_changed_at: Option<f64>,
    last_full: String,
}

impl DraftCoach {
    /// Python `DraftCoach(analyzer, speak, clock, out_dir=DRAFT_DIR)`.
    pub fn new(az: Analyzer, clock: Box<dyn Fn() -> f64 + Send>) -> DraftCoach {
        let mut c = DraftCoach {
            az,
            clock,
            out_dir: Some(crate::tables::draft_dir()),
            log_lines: true,
            active: false,
            session_key: None,
            spoken: HashSet::new(),
            last_spoken_at: -1e9,
            enemy_sig: None,
            enemy_changed_at: None,
            enemy_spoken_sig: None,
            turn_spoken: HashSet::new(),
            ban_spoken: false,
            lock_spoken: false,
            bench_sig: None,
            bench_changed_at: None,
            last_full: String::new(),
        };
        c.reset();
        c
    }

    /// Python `reset()` (1428).
    pub fn reset(&mut self) {
        self.session_key = None;
        self.spoken.clear();
        self.last_spoken_at = -1e9;
        self.enemy_sig = None;
        self.enemy_changed_at = None;
        self.enemy_spoken_sig = None;
        self.turn_spoken.clear();
        self.ban_spoken = false;
        self.lock_spoken = false;
        self.bench_sig = None;
        self.bench_changed_at = None;
        self.last_full.clear();
        self.active = false;
    }

    /// Python `say(text, urgent)` (1443): the Tip to speak now, or `None` (empty, repeated, or
    /// inside the cooldown for non-urgent lines). Urgent = priority high.
    pub fn say(&mut self, text: &str, urgent: bool) -> Option<Tip> {
        if text.is_empty() || self.spoken.contains(text) {
            return None;
        }
        let now = (self.clock)();
        if !urgent && now - self.last_spoken_at < COOLDOWN_SEC {
            return None;
        }
        self.spoken.insert(text.to_string());
        self.last_spoken_at = now;
        if self.log_lines {
            lc_log::log(&format!("[PICK] {text}"));
        }
        Some(Tip::with(text, Category::Pick, if urgent { Priority::High } else { Priority::Low }))
    }

    /// Python `_write(full)` (1458): `last_advice.txt` only when the text changed.
    fn write(&mut self, full: &str) {
        let Some(dir) = self.out_dir.clone() else { return };
        if full == self.last_full {
            return;
        }
        self.last_full = full.to_string();
        let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join("last_advice.txt"), full));
    }

    /// Python `feed(phase, d)` (1468): one poll -> lines spoken (Tips, category Pick).
    /// Silent outside ChampSelect.
    pub fn feed(&mut self, phase: Option<&str>, d: Option<&Draft>) -> Vec<Tip> {
        let d = match (phase, d) {
            (Some("ChampSelect"), Some(d)) => d,
            _ => {
                if self.active {
                    self.reset();
                }
                return Vec::new();
            }
        };
        if self.session_key.as_ref() != Some(&d.key) {
            self.reset();
            self.session_key = Some(d.key.clone());
        }
        self.active = true;
        let an = self.az.analyze(d);
        let full = render_full(d, &an, &self.az);
        // skip the timestamp line in the change check (Python writes the rest only)
        self.write(full.split_once('\n').map(|x| x.1).unwrap_or(""));
        let mut out: Vec<Tip> = Vec::new();

        let now = (self.clock)();
        let me = d.me();
        let me_locked = me.is_some_and(|m| m.locked);
        let act_type = d.my_action.as_ref().and_then(|a| a.typ.clone());
        let act_id = d.my_action.as_ref().and_then(|a| a.id);
        // ARAM: bench advice, debounced on bench changes
        if d.is_aram {
            let mut sig: Vec<Option<String>> = {
                let mut b = d.bench.clone();
                b.sort();
                b.into_iter().map(Some).collect()
            };
            if let Some(m) = me {
                sig.push(m.key.clone());
            }
            if self.bench_sig.as_ref() != Some(&sig) {
                self.bench_sig = Some(sig);
                self.bench_changed_at = Some(now);
            }
            if let (Some(line), Some(at)) = (&an.bench_line, self.bench_changed_at) {
                if now - at >= DEBOUNCE_SEC {
                    out.extend(self.say(line, false));
                }
            }
            return out;
        }
        // ban turn (or ban phase before my pick)
        if !self.ban_spoken && !an.bans.is_empty() && (act_type.as_deref() == Some("ban") || d.timer_phase == "PLANNING") {
            let names = an.bans.iter().map(|(k, _)| self.az.n(Some(k))).collect::<Vec<_>>().join(" hoặc ");
            let line = format!("Gợi ý cấm: {names}. {}.", an.bans[0].1);
            if act_type.as_deref() == Some("ban") || !me.is_some_and(|m| m.key.is_some()) {
                if let Some(t) = self.say(&line, true) {
                    out.push(t);
                    self.ban_spoken = true;
                }
            }
        }
        // my pick turn
        if act_type.as_deref() == Some("pick") && !self.turn_spoken.contains(&act_id) && !me_locked {
            self.turn_spoken.insert(act_id);
            let tl = d.time_left;
            let line = match tl {
                Some(tl) if tl < 10 => {
                    let c = counter_text(&an, &self.az, true).unwrap_or_else(|| match an.synergy.first() {
                        Some((s, _)) => format!("{} hợp đội.", self.az.n(Some(&s.key))),
                        None => "Giữ tướng tủ.".into(),
                    });
                    format!("Còn {tl} giây. {c}")
                }
                _ => {
                    let left = match tl {
                        Some(tl) if tl < 20 => format!(", còn {tl} giây"),
                        _ => String::new(),
                    };
                    let mut bits = vec![format!("Đến lượt bạn chọn{left}.")];
                    let c = counter_text(&an, &self.az, false);
                    let s = synergy_text(&an, &self.az);
                    let none = c.is_none() && s.is_none();
                    bits.extend(c);
                    bits.extend(s);
                    if none {
                        bits.push(gaps_text(&an).unwrap_or_else(|| "Chưa lộ đội hình, tướng tủ là an toàn nhất.".into()));
                    }
                    bits.join(" ")
                }
            };
            out.extend(self.say(&line, true));
        }
        // after I lock
        if me_locked && !self.lock_spoken {
            if let Some(line) = &an.lock_line {
                self.lock_spoken = true;
                out.extend(self.say(line, true));
            }
        }
        // enemy picks / hovers changed -> debounce, re-evaluate once
        let mut sig: Vec<(String, bool)> = d.enemies.iter().filter_map(|e| e.key.clone().map(|k| (k, e.locked))).collect();
        sig.sort();
        if self.enemy_sig.as_ref() != Some(&sig) {
            self.enemy_sig = Some(sig.clone());
            self.enemy_changed_at = Some(now);
        }
        if !sig.is_empty()
            && self.enemy_spoken_sig.as_ref() != Some(&sig)
            && self.enemy_changed_at.is_some_and(|at| now - at >= DEBOUNCE_SEC)
            && !me_locked
        {
            let mut c = counter_text(&an, &self.az, false);
            if c.is_none() {
                c = an.threats.first().map(|t| format!("Đội địch: {t}."));
            }
            match c {
                Some(c) => {
                    if let Some(t) = self.say(&c, false) {
                        out.push(t);
                        self.enemy_spoken_sig = Some(sig);
                    } else if self.spoken.contains(&c) {
                        self.enemy_spoken_sig = Some(sig);
                    }
                }
                None => self.enemy_spoken_sig = Some(sig),
            }
        }
        out
    }
}

/// Python `_read_state` cache dict.
#[derive(Debug, Default)]
pub struct ReadCache {
    /// `None` = not fetched yet; `Some(None)` = fetched, nothing usable.
    pickable: Option<Option<Vec<i64>>>,
    pickable_at: f64,
    queue: Option<Option<Value>>,
    patch: Option<String>,
}

impl ReadCache {
    fn clear(&mut self) {
        *self = ReadCache::default();
    }
}

/// JSON phase -> string (Python compares the decoded JSON with "ChampSelect").
fn phase_str(v: &Value) -> String {
    v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())
}

/// Python `_read_state(lcu, db, cache)` (1555): GET gameflow phase, and in champ select the
/// session, pickable ids (15 s cache; owned champions as fallback), queue and game version.
/// Returns (phase, draft); phase `None` = client unreachable.
pub fn read_state(lcu: &LcuClient, db: &ChampDb, cache: &mut ReadCache) -> (Option<String>, Option<Draft>) {
    let Some(phase) = lcu.get("/lol-gameflow/v1/gameflow-phase").map(|v| phase_str(&v)) else {
        return (None, None);
    };
    if phase != "ChampSelect" {
        cache.clear();
        return (Some(phase), None);
    }
    let Some(session) = lcu.get("/lol-champ-select/v1/session").filter(Value::is_object) else {
        return (Some(phase), None);
    };
    let now = monotonic();
    if cache.pickable.is_none() || now - cache.pickable_at > 15.0 {
        let ids_of = |v: &Value, field: bool| -> Vec<i64> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| if field { x.get("id").filter(|i| crate::session::truthy(Some(*i))) } else { Some(x) })
                .filter_map(crate::tables::py_int)
                .collect()
        };
        let ids = lcu.get("/lol-champ-select/v1/pickable-champion-ids").filter(|v| v.as_array().is_some_and(|a| !a.is_empty()));
        let list = match ids {
            Some(v) => Some(ids_of(&v, false)),
            None => lcu.get("/lol-champions/v1/owned-champions-minimal").filter(Value::is_array).map(|v| ids_of(&v, true)),
        };
        cache.pickable = Some(list);
        cache.pickable_at = now;
    }
    if cache.queue.is_none() {
        let gs = lcu.get("/lol-gameflow/v1/session");
        cache.queue = Some(gs.and_then(|g| g.get("gameData").and_then(|x| x.get("queue")).cloned()).filter(|q| !q.is_null()));
        cache.patch = lcu.get("/lol-patch/v1/game-version").and_then(|v| v.as_str().map(str::to_string));
    }
    let pickable = cache.pickable.clone().flatten();
    let queue = cache.queue.clone().flatten();
    let mut d = parse_session(&session, db, pickable.as_deref(), queue.as_ref());
    d.patch = cache.patch.clone();
    (Some(phase), Some(d))
}

/// `stop.wait(secs)`: sleep in short slices so a stop request is seen within 0.2 s (no spinning).
fn wait(stop: &AtomicBool, secs: f64) {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while !stop.load(Ordering::Relaxed) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(200)));
    }
}

/// Lower this thread's CPU and I/O priority (Windows background mode, else below normal): the
/// draft coach must never compete with the game.
#[cfg(windows)]
fn lower_thread_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: plain Win32 calls on the current thread's pseudo-handle.
    unsafe {
        if SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) == 0 {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }
}

#[cfg(not(windows))]
fn lower_thread_priority() {}

/// Python `run_loop(speak, stop)` (1582): find the client (every 5 s), poll the gameflow phase +
/// session (1 s in champ select, 3 s otherwise), feed the coach, send Tips through `out`.
/// Own thread; exits when `stop` is set or the receiver is gone. A panic inside one poll is
/// logged and the loop continues (Python caught every exception: never kill the voice coach).
pub fn run_loop(out: Sender<Tip>, stop: Arc<AtomicBool>) {
    lower_thread_priority();
    let mut lcu: Option<LcuClient> = None;
    let mut coach: Option<DraftCoach> = None;
    let mut cache = ReadCache::default();
    while !stop.load(Ordering::Relaxed) {
        let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<f64, ()> {
            if lcu.is_none() {
                lcu = LcuClient::discover(&[]);
                if lcu.is_none() {
                    if let Some(c) = coach.as_mut() {
                        c.feed(None, None);
                    }
                    return Ok(5.0);
                }
                if coach.is_none() {
                    let db = ChampDb::load(lcu.as_ref(), true, None);
                    lc_log::log(&format!("[PICK] dữ liệu tướng: {}, {} tướng", db.source, db.champs.len()));
                    coach = Some(DraftCoach::new(Analyzer::new(db), Box::new(monotonic)));
                }
            }
            let (Some(client), Some(c)) = (lcu.as_ref(), coach.as_mut()) else { return Ok(5.0) };
            let (phase, d) = read_state(client, &c.az.db, &mut cache);
            let Some(phase) = phase else {
                lcu = None;
                c.feed(None, None);
                return Ok(0.0);
            };
            for tip in c.feed(Some(&phase), d.as_ref()) {
                out.send(tip).map_err(|_| ())?;
            }
            Ok(if phase == "ChampSelect" { 1.0 } else { 3.0 })
        }));
        match step {
            Ok(Ok(secs)) => wait(&stop, secs),
            Ok(Err(())) => return, // receiver dropped: the app is shutting down
            Err(e) => {
                let msg = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                lc_log::log(&format!("[PICK] lỗi draft coach: {msg}"));
                wait(&stop, 3.0);
            }
        }
    }
}

static STOP: LazyLock<Arc<AtomicBool>> = LazyLock::new(|| Arc::new(AtomicBool::new(false)));
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

/// Python `ensure_started(speak)` (1610): start the background draft coach once. True while it
/// is running.
pub fn ensure_started(out: Sender<Tip>) -> bool {
    let Ok(mut th) = THREAD.lock() else { return false };
    if th.as_ref().is_some_and(|h| !h.is_finished()) {
        return true;
    }
    STOP.store(false, Ordering::Relaxed);
    let stop = STOP.clone();
    match std::thread::Builder::new().name("draft_coach".into()).spawn(move || run_loop(out, stop)) {
        Ok(h) => {
            *th = Some(h);
            true
        }
        Err(e) => {
            lc_log::log(&format!("[PICK] không khởi động được draft coach: {e}"));
            false
        }
    }
}

/// Ask the background thread started by [`ensure_started`] to stop (Python `_STOP.set()`).
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// Python `once()` (1621): read the real client once and log the advice (no speech).
/// Returns the process exit code.
pub fn once() -> i32 {
    let creds = lc_api::discover_credentials(&[]);
    let mut kinds: Vec<&str> = creds.iter().map(|c| c.source.split(' ').next().unwrap_or("")).collect();
    kinds.sort();
    kinds.dedup();
    let kinds = if kinds.is_empty() { "không có".to_string() } else { kinds.join(", ") };
    lc_log::log(&format!("Tìm client: {} nguồn ({kinds})", creds.len()));
    let Some(lcu) = LcuClient::discover(&[]) else {
        lc_log::log("Không kết nối được League client (client chưa mở?). Chỉ đọc, không gửi gì.");
        return 1;
    };
    lc_log::log(&format!("Đã kết nối LCU qua {}, cổng {}.", lcu.creds.source, lcu.creds.port));
    let db = ChampDb::load(Some(&lcu), true, None);
    lc_log::log(&format!("Dữ liệu tướng: {}, {} tướng.", db.source, db.champs.len()));
    let (phase, d) = read_state(&lcu, &db, &mut ReadCache::default());
    lc_log::log(&format!("Gameflow phase: {}", phase.as_deref().unwrap_or("None")));
    let Some(d) = d else {
        lc_log::log("Không ở màn chọn tướng; không có lời khuyên.");
        return 0;
    };
    let az = Analyzer::new(db);
    let an = az.analyze(&d);
    let text = render_full(&d, &an, &az);
    lc_log::log(&text);
    let dir = crate::tables::draft_dir();
    let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join("last_advice.txt"), &text));
    for line in [counter_text(&an, &az, false), synergy_text(&an, &az), gaps_text(&an), an.lock_line.clone()].into_iter().flatten() {
        lc_log::log(&format!("[PICK] {line}"));
    }
    0
}

/// The champ-select sequence of Python `record_golden.record_draft` (and, close to it, `demo`):
/// (clock, phase, session or `None`). Ids come from `db`.
pub fn demo_steps(db: &ChampDb) -> Vec<(f64, &'static str, Option<Value>)> {
    let id = |k: &str| db.get(k).map(|c| c.cid).unwrap_or(0);
    let my = [row(0, 0, "middle"), row(1, 0, "top"), row(2, 0, "jungle"), row(3, 0, "bottom"), row(4, 0, "utility")];
    let th = [row(5, 0, ""), row(6, 0, ""), row(7, 0, ""), row(8, 0, ""), row(9, 0, "")];
    let mut my2 = my.to_vec();
    my2[1] = row(1, id("malphite"), "top");
    let mut th2 = th.to_vec();
    th2[0] = row(5, id("zed"), "");
    th2[4] = row(9, id("soraka"), "");
    let a2 = vec![
        json!([act(1, 0, "ban", id("lux"), true, false)]),
        json!([act(2, 1, "pick", id("malphite"), true, false)]),
        json!([act(3, 5, "pick", id("zed"), true, false), act(4, 9, "pick", id("soraka"), true, false)]),
    ];
    let mut a3 = a2.clone();
    a3.push(json!([act(5, 0, "pick", 0, false, true)]));
    let mut my4 = my2.clone();
    my4[0] = row(0, id("yasuo"), "middle");
    let mut a4 = a2.clone();
    a4.push(json!([act(5, 0, "pick", id("yasuo"), true, false)]));
    vec![
        (0.0, "ChampSelect", Some(Fx::new(&my, &th).actions(json!([[act(1, 0, "ban", 0, false, true)]])).time_left_ms(27000).build())),
        (3.0, "ChampSelect", Some(Fx::new(&my2, &th2).actions(json!(a2)).build())),
        (6.0, "ChampSelect", Some(Fx::new(&my2, &th2).actions(json!(a2)).build())),
        (14.0, "ChampSelect", Some(Fx::new(&my2, &th2).actions(json!(a3)).time_left_ms(15000).build())),
        (20.0, "ChampSelect", Some(Fx::new(&my4, &th2).actions(json!(a4)).build())),
        (40.0, "ChampSelect", Some(Fx::new(&my4, &th2).actions(json!(a4)).phase("FINALIZATION").build())),
        (60.0, "InProgress", None),
    ]
}

/// Python `demo()` (1671): replay a fake champ select offline (no client, no network) and log
/// what would be spoken.
pub fn demo() {
    let db = ChampDb::load(None, false, None);
    let steps = demo_steps(&db);
    let t = Arc::new(Mutex::new(0.0f64));
    let tc = t.clone();
    let mut coach = DraftCoach::new(Analyzer::new(db), Box::new(move || tc.lock().map(|g| *g).unwrap_or(0.0)));
    coach.out_dir = None;
    coach.log_lines = false;
    lc_log::log("== DEMO: chọn tướng giả lập (offline, không gửi gì tới client) ==");
    lc_log::log(&format!("Dữ liệu tướng: {}", coach.az.db.source));
    for (when, phase, sess) in steps {
        if let Ok(mut g) = t.lock() {
            *g = when;
        }
        let d = sess.map(|s| parse_session(&s, &coach.az.db, None, None));
        for tip in coach.feed(Some(phase), d.as_ref()) {
            lc_log::log(&format!("  t={when:5.1}s [PICK] {}", tip.text));
        }
    }
    lc_log::log(&format!("  (vào trận: im lặng, trạng thái đã xoá: active={})", coach.active));
    lc_log::log("== HẾT DEMO ==");
}
