//! Port of test_tts_engine.py (EngineTests) onto lc-tts's seams: stub engines + recording player,
//! no network, no audio device, no model files.
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use lc_tts::{Audio, Cache, Engines, Player, Report, Synth, Tts};

static LOG: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
fn log_sink(m: &str) {
    LOG.get_or_init(Mutex::default).lock().unwrap().push(m.to_string());
}
fn logged(needle: &str) -> usize {
    LOG.get_or_init(Mutex::default).lock().unwrap().iter().filter(|l| l.contains(needle)).count()
}

fn wait_until(f: impl Fn() -> bool, secs: f64) -> bool {
    let t = Instant::now();
    while t.elapsed().as_secs_f64() < secs {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    f()
}

/// Emits the text as bytes; "a|b" = two chunks (sentences); texts starting with "fail" error.
struct Stub {
    name: &'static str,
    delay: Duration,
    calls: Arc<Mutex<Vec<String>>>,
    fail_prepare: bool,
}
impl Synth for Stub {
    fn key(&self) -> String {
        self.name.into()
    }
    fn label(&self) -> String {
        self.name.into()
    }
    fn prepare(&mut self) -> Result<(), String> {
        if self.fail_prepare {
            Err("không có model".into())
        } else {
            Ok(())
        }
    }
    fn synth(&mut self, text: &str, emit: &mut dyn FnMut(Audio) -> bool) -> Result<(), String> {
        self.calls.lock().unwrap().push(text.to_string());
        if text.starts_with("fail") {
            std::thread::sleep(self.delay);
            return Err("hỏng".into());
        }
        for part in text.split('|') {
            std::thread::sleep(self.delay);
            if !emit(Audio::Mp3(Arc::new(part.as_bytes().to_vec()))) {
                break;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Rec {
    played: Arc<Mutex<Vec<String>>>,
    first_append: Arc<Mutex<Option<Instant>>>,
}
struct StubPlayer {
    rec: Rec,
    play: Duration,
    until: Option<Instant>,
    fresh: bool,
}
impl Player for StubPlayer {
    fn begin(&mut self) -> Result<(), String> {
        self.fresh = true;
        Ok(())
    }
    fn append(&mut self, a: &Audio) -> Result<(), String> {
        if let Audio::Mp3(b) = a {
            self.rec.first_append.lock().unwrap().get_or_insert(Instant::now());
            let s = String::from_utf8_lossy(b).to_string();
            let mut p = self.rec.played.lock().unwrap();
            if self.fresh {
                p.push(s);
            } else {
                let last = p.last_mut().unwrap();
                last.push('|');
                last.push_str(&s);
            }
            self.fresh = false;
        }
        self.until = Some(self.until.unwrap_or_else(Instant::now).max(Instant::now()) + self.play);
        Ok(())
    }
    fn busy(&self) -> bool {
        self.until.is_some_and(|t| Instant::now() < t)
    }
    fn stop(&mut self) {
        self.until = None;
    }
}

struct Rig {
    tts: Tts,
    rec: Rec,
    primary_calls: Arc<Mutex<Vec<String>>>,
    fallback_calls: Arc<Mutex<Vec<String>>>,
    reports: Arc<Mutex<Vec<(String, bool)>>>,
}

fn rig(synth_ms: u64, play_ms: u64, primary_ok: bool, fallback: bool, cache_dir: Option<std::path::PathBuf>) -> Rig {
    lc_tts::set_logger(log_sink);
    let rec = Rec::default();
    let primary_calls = Arc::new(Mutex::new(vec![]));
    let fallback_calls = Arc::new(Mutex::new(vec![]));
    let reports = Arc::new(Mutex::new(vec![]));
    let d = Duration::from_millis(synth_ms);
    let engines = Engines {
        primary: Box::new(Stub { name: "piper-stub", delay: d, calls: primary_calls.clone(), fail_prepare: !primary_ok }),
        fallback: fallback
            .then(|| Box::new(Stub { name: "edge-stub", delay: d, calls: fallback_calls.clone(), fail_prepare: false }) as Box<dyn Synth>),
    };
    let r2 = rec.clone();
    let player = Box::new(move || {
        Box::new(StubPlayer { rec: r2, play: Duration::from_millis(play_ms), until: None, fresh: true }) as Box<dyn Player>
    });
    let rp = reports.clone();
    let report: Report = Arc::new(move |m: &str, ok: bool| rp.lock().unwrap().push((m.to_string(), ok)));
    let tts = Tts::start_custom(engines, player, Cache::new(cache_dir), Some(report));
    Rig { tts, rec, primary_calls, fallback_calls, reports }
}

fn played(r: &Rig) -> Vec<String> {
    r.rec.played.lock().unwrap().clone()
}

#[test]
fn test_ttl_drop_before_playback() {
    // the play thread drops a ready line that expired while the previous one was playing.
    // TTLs are 6/12 s, so this checks the ordering path only: a queued low line still plays in order.
    let r = rig(10, 300, true, false, None);
    r.tts.speak_str("blocker ttl", "high", None);
    std::thread::sleep(Duration::from_millis(50));
    r.tts.speak_str("sau ttl", "low", None);
    assert!(wait_until(|| played(&r).len() == 2, 3.0), "{:?}", played(&r));
    assert_eq!(played(&r), vec!["blocker ttl", "sau ttl"]);
}

#[test]
fn test_priority_drop_when_deep() {
    let r = rig(150, 0, true, false, None);
    r.tts.speak_str("blocker prio", "high", None);
    std::thread::sleep(Duration::from_millis(30));
    r.tts.speak_str("low1 prio", "low", None);
    r.tts.speak_str("high1 prio", "high", None);
    r.tts.speak_str("high2 prio", "high", None);
    assert!(wait_until(|| logged("(bỏ qua, hàng đợi) low1 prio") == 1, 1.0));
    assert!(wait_until(|| played(&r).len() == 3, 3.0));
    assert_eq!(played(&r), vec!["blocker prio", "high1 prio", "high2 prio"]);
}

#[test]
fn test_category_dedup() {
    let r = rig(150, 0, true, false, None);
    r.tts.speak_str("blocker cat", "high", None);
    std::thread::sleep(Duration::from_millis(30));
    r.tts.speak_str("Còn 60 giây ra Rồng", "high", Some("dragon"));
    r.tts.speak_str("Còn 45 giây ra Rồng", "high", Some("dragon"));
    assert!(wait_until(|| played(&r).len() == 2, 3.0));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(played(&r), vec!["blocker cat", "Còn 45 giây ra Rồng"]);
}

#[test]
fn test_queue_cap() {
    let r = rig(150, 0, true, false, None);
    r.tts.speak_str("blocker cap", "high", None);
    std::thread::sleep(Duration::from_millis(30));
    for t in ["h1 cap", "h2 cap", "h3 cap", "h4 cap"] {
        r.tts.speak_str(t, "high", None);
    }
    assert!(wait_until(|| logged("(bỏ qua, hàng đợi) h1 cap") == 1, 1.0));
    assert!(wait_until(|| played(&r).len() == 4, 3.0));
    assert_eq!(played(&r), vec!["blocker cap", "h2 cap", "h3 cap", "h4 cap"]);
}

#[test]
fn test_high_jumps_ahead() {
    let r = rig(150, 0, true, false, None);
    r.tts.speak_str("blocker jump", "high", None);
    std::thread::sleep(Duration::from_millis(30));
    r.tts.speak_str("low1 jump", "low", None);
    r.tts.speak_str("urgent jump", "high", None);
    assert!(wait_until(|| played(&r).len() == 3, 3.0));
    assert_eq!(played(&r), vec!["blocker jump", "urgent jump", "low1 jump"]);
}

#[test]
fn test_synth_playback_overlap() {
    // synth 0.4 s, play 0.5 s per line: serial = 1.8 s, overlapped ~1.4 s
    let r = rig(400, 500, true, false, None);
    let t0 = Instant::now();
    r.tts.speak_str("one overlap", "high", None);
    r.tts.speak_str("two overlap", "high", None);
    assert!(wait_until(|| played(&r).len() == 2, 4.0));
    let total = t0.elapsed().as_secs_f64() + 0.5;
    assert!(total < 1.75, "no overlap: {total:.2}");
}

#[test]
fn test_first_sentence_plays_before_line_is_done() {
    // 3 sentences x 300 ms: playback starts after ~300 ms, not ~900 ms
    let r = rig(300, 100, true, false, None);
    let t0 = Instant::now();
    r.tts.speak_str("câu một|câu hai|câu ba", "high", None);
    assert!(wait_until(|| r.rec.first_append.lock().unwrap().is_some(), 2.0));
    let first = r.rec.first_append.lock().unwrap().unwrap() - t0;
    assert!(first < Duration::from_millis(600), "{first:?}");
    assert!(wait_until(|| played(&r) == vec!["câu một|câu hai|câu ba"], 3.0), "{:?}", played(&r));
}

#[test]
fn test_latency_log() {
    let r = rig(50, 0, true, false, None);
    r.tts.speak_str("do tre log", "high", None);
    assert!(wait_until(|| logged(") do tre log") == 1, 2.0));
    let l = LOG.get().unwrap().lock().unwrap().iter().find(|l| l.ends_with(") do tre log")).cloned().unwrap();
    assert!(l.starts_with("[COACH] (độ trễ ") && l.contains("tới âm đầu") && l.contains("[piper-stub"), "{l}");
}

#[test]
fn test_cache_and_prewarm() {
    let dir = std::env::temp_dir().join(format!("lc-tts-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let r = rig(20, 0, true, false, Some(dir.clone()));
    r.tts.prewarm(&["Rồng sắp ra".to_string()]);
    assert!(wait_until(|| std::fs::read_dir(&dir).map(|d| d.count() == 1).unwrap_or(false), 2.0));
    r.tts.speak_str("Rồng sắp ra", "high", None);
    assert!(wait_until(|| played(&r) == vec!["Rồng sắp ra"], 2.0));
    assert_eq!(*r.primary_calls.lock().unwrap(), vec!["Rồng sắp ra"]); // played from cache
    // a line with numbers is NOT written to disk
    r.tts.speak_str("Rồng ra lúc 5:00", "high", None);
    assert!(wait_until(|| played(&r).len() == 2, 2.0));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_synth_failure_logs_and_reports_once() {
    let r = rig(10, 0, true, false, None);
    r.tts.speak_str("fail một", "high", None);
    assert!(wait_until(|| logged("tạm bỏ qua) fail một") == 1, 2.0));
    r.tts.speak_str("fail hai", "high", None);
    assert!(wait_until(|| logged("tạm bỏ qua) fail hai") == 1, 2.0));
    assert!(played(&r).is_empty());
    assert_eq!(r.reports.lock().unwrap().len(), 1, "errors reported at most once per 60 s");
}

#[test]
fn test_no_fallback_by_default_when_local_voice_missing() {
    let r = rig(10, 0, false, false, None);
    r.tts.speak_str("không mạng", "high", None);
    assert!(wait_until(|| logged("tạm bỏ qua) không mạng") == 1, 2.0));
    assert!(r.fallback_calls.lock().unwrap().is_empty());
    assert!(played(&r).is_empty());
    assert!(logged("LOL_COACH_TTS_EDGE_FALLBACK=1 để bật") >= 1);
}

#[test]
fn test_fallback_used_when_enabled_and_primary_fails() {
    let r = rig(10, 0, true, true, None);
    r.tts.speak_str("fail rồi dùng edge", "high", None);
    assert!(wait_until(|| r.fallback_calls.lock().unwrap().len() == 1, 2.0));
    assert_eq!(*r.primary_calls.lock().unwrap(), vec!["fail rồi dùng edge"]);
}

#[test]
fn test_speak_test_reports_engine_and_skips_cache() {
    let r = rig(10, 0, true, false, None);
    r.tts.speak_test("thử giọng a");
    assert!(wait_until(|| r.reports.lock().unwrap().iter().any(|(m, ok)| *ok && m.contains("piper-stub") && m.contains("tới âm đầu")), 2.0));
    r.tts.speak_test("thử giọng a");
    assert!(wait_until(|| r.primary_calls.lock().unwrap().len() == 2, 2.0), "test line must bypass the cache");
}

#[test]
fn test_flush_cuts_current_line() {
    let r = rig(200, 0, true, false, None);
    r.tts.speak_str("a flush|b flush|c flush|d flush", "high", None);
    assert!(wait_until(|| !played(&r).is_empty(), 2.0));
    r.tts.flush();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(r.primary_calls.lock().unwrap().len(), 1);
    assert!(!played(&r)[0].contains("d flush"), "{:?}", played(&r));
}

#[test]
fn test_close_is_fast() {
    let r = rig(50, 1000, true, false, None);
    r.tts.speak_str("đang đọc dài", "high", None);
    std::thread::sleep(Duration::from_millis(100));
    let t0 = Instant::now();
    drop(r.tts);
    assert!(t0.elapsed() < Duration::from_millis(200));
}

/// Real local voice (needs the models in %LOCALAPPDATA%\lol-coach\tts-models): `cargo test -- --ignored`.
#[test]
#[ignore = "needs the Piper model files (~80 MB)"]
fn real_piper_vietnamese_first_audio_fast() {
    let mut s = lc_tts::PiperSynth::new(lc_tts::models::models_dir(), "+25%", 1, false);
    s.prepare().expect("models");
    let t0 = Instant::now();
    let mut first = None;
    let mut chunks = 0;
    s.synth("Còn 47 giây ra Baron. Đẩy lính rồi cắm mắt.", &mut |a| {
        first.get_or_insert(t0.elapsed());
        chunks += 1;
        assert!(matches!(a, Audio::Pcm { rate: 22050, .. }));
        assert!(a.duration_ms() > 500.0);
        true
    })
    .unwrap();
    assert_eq!(chunks, 2, "one chunk per sentence");
    assert!(first.unwrap() < Duration::from_millis(1500), "{first:?}");
}
