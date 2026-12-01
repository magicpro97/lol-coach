//! Engine loop tests (wave 3): the real `Engine` thread against a mock Live Client API (pattern of
//! lc-api `live.rs` tests) fed with the lol_coach golden snapshots, plus `EngineCore` driven
//! directly for the ARAM OCR rule and the per-poll cost.
//!
//!   cargo test -p lol-coach --test engine_loop -- --test-threads=1
//!
//! Checks: one line per poll, same lines as the golden `step` (no repeats, no old events replayed
//! when joining mid-game), game end detected (summary saved, coach reset), OCR only at milestone
//! levels / button, step+loop under a time budget.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lc_aram::ocr::{OcrLine, OcrResult};
use lc_aram::{AdvisorOptions, AugmentDb, MayhemAdvisor};
use lc_core::golden::load_module;
use lc_core::{Category, Command, Config, EngineEvent, GameSnapshot, Tip, TipOut};
use lol_coach::{Engine, EngineCore, EngineOptions, Speaker};
use serde_json::{json, Value};

const SLACK: u32 = if cfg!(debug_assertions) { 30 } else { 1 };

fn tmpdir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("lc_engine_{tag}_{}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Mock `/liveclientdata/allgamedata`: answers request i with `bodies[i]`, then closes the port
/// (the game is over: the API disappears). Empty connections (the 0.3 s port probe) are skipped.
fn serve_sequence(bodies: Vec<String>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut i = 0;
        for s in l.incoming() {
            if i >= bodies.len() {
                break;
            }
            let Ok(mut s) = s else { continue };
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let mut req = Vec::new();
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            if req.is_empty() {
                continue;
            }
            let body = &bodies[i];
            i += 1;
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            if i >= bodies.len() {
                break; // drop the listener: port closed = game over
            }
        }
    });
    port
}

fn test_cfg(port: u16) -> Config {
    Config {
        api_url: format!("http://127.0.0.1:{port}/liveclientdata/allgamedata"),
        poll_sec: 0.005,
        poll_idle_sec: 0.02,
        api_connect_timeout: Duration::from_millis(100),
        ..Config::default()
    }
}

/// Speaker that records what would be spoken.
#[derive(Clone, Default)]
struct Rec(Arc<Mutex<Vec<String>>>);
impl Speaker for Rec {
    fn speak(&self, tip: &Tip) {
        self.0.lock().unwrap().push(tip.text.clone());
    }
    fn flush(&self) {
        self.0.lock().unwrap().push("<flush>".into());
    }
    fn test(&self) {
        self.0.lock().unwrap().push("<test>".into());
    }
}

/// Python picks the macro lesson at random: compare only that it is a listed lesson.
fn norm(lines: &[String]) -> Vec<String> {
    const HEAD: &str = "Khái niệm macro: ";
    lines
        .iter()
        .map(|l| match l.strip_prefix(HEAD) {
            Some(r) if lc_coach::tables::MACRO_LESSONS.contains(&r) || lc_coach::tables::JUNGLE_MACRO_LESSONS.contains(&r) => {
                format!("{HEAD}<lesson>")
            }
            _ => l.clone(),
        })
        .collect()
}

fn habits(setup: &Value) -> std::collections::BTreeSet<String> {
    setup.get("habits").and_then(|h| h.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// Collect events until `Exit` or until `stop(ev)` returns true (then Quit), with a deadline.
fn drain(engine: Engine, mut stop: impl FnMut(&EngineEvent) -> bool, secs: u64) -> Vec<EngineEvent> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut out = Vec::new();
    let mut quitting = false;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "engine timed out; events so far: {out:?}");
        match engine.event_rx.recv_timeout(left) {
            Ok(EngineEvent::Exit) => break,
            Ok(ev) => {
                if !quitting && stop(&ev) {
                    quitting = true;
                    engine.send(Command::Quit);
                }
                out.push(ev);
            }
            Err(_) => panic!("engine timed out; events: {out:?}"),
        }
    }
    engine.shutdown();
    out
}

fn tips(evs: &[EngineEvent]) -> Vec<&TipOut> {
    evs.iter().filter_map(|e| if let EngineEvent::Tip(t) = e { Some(t) } else { None }).collect()
}

/// Full game through the real engine thread + HTTP: golden step lines, one per poll, game end.
#[test]
fn engine_replays_golden_games_and_ends_game() {
    let files = load_module(env!("CARGO_MANIFEST_DIR"), "lol_coach");
    assert!(!files.is_empty(), "no golden files");
    for (path, g) in files {
        if g.ticks.iter().any(|t| t.command.is_some()) {
            continue; // commands are covered by EngineCore tests
        }
        let bodies: Vec<String> = g.ticks.iter().map(|t| t.input.to_string()).collect();
        let port = serve_sequence(bodies);
        let rec = Rec::default();
        let reports = tmpdir("reports");
        let h = habits(&g.setup);
        let opts = EngineOptions {
            speaker: Some(Box::new(rec.clone())),
            sr: Box::new(move || lc_coach::SrCoach::for_test(h.clone())),
            report_dir: Some(reports.clone()),
            ..EngineOptions::headless(test_cfg(port))
        };
        let engine = Engine::start(opts);
        let evs = drain(engine, |e| matches!(e, EngineEvent::Tip(t) if t.text == lol_coach::engine::GAME_OVER_LINE), 60);
        let ctx = path.display().to_string();

        let coach: Vec<String> = tips(&evs).iter().filter(|t| t.category != Category::System).map(|t| t.text.clone()).collect();
        let want: Vec<String> = g.ticks.iter().flat_map(|t| t.step.clone()).collect();
        lc_core::golden::assert_lines(&ctx, &norm(&want), &norm(&coach));
        // every coach line was spoken once, in order (one per poll: the golden has <= 1 per tick)
        let spoken: Vec<String> = rec.0.lock().unwrap().iter().filter(|s| s.as_str() != lol_coach::engine::HELLO_LINE).cloned().collect();
        assert_eq!(norm(&spoken), norm(&coach), "{ctx}: spoken");
        assert!(g.ticks.iter().all(|t| t.step.len() <= 1));

        // status: in game, then out of game; the game-over line comes last
        let st: Vec<bool> = evs.iter().filter_map(|e| if let EngineEvent::Status { in_game, .. } = e { Some(*in_game) } else { None }).collect();
        assert_eq!(st, vec![false, true, false], "{ctx}: status sequence");
        assert_eq!(tips(&evs).last().unwrap().text, lol_coach::engine::GAME_OVER_LINE, "{ctx}");
        assert!(!tips(&evs).last().unwrap().say);

        // SR games with snapshots leave a report (match_<ts>.txt + .json); ARAM/off modes none
        let saved: Vec<_> = std::fs::read_dir(&reports).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).collect();
        let sr = g.ticks.first().is_some_and(|t| lc_coach::mode_supported(&GameSnapshot::from_value(t.input.clone()).unwrap()));
        if sr && g.ticks.len() > 100 {
            assert!(saved.iter().any(|f| f.starts_with("match_") && f.ends_with(".txt")), "{ctx}: report not saved: {saved:?}");
            assert!(saved.iter().any(|f| f.starts_with("match_") && f.ends_with(".json")), "{ctx}");
        }
        if !sr {
            assert!(saved.is_empty(), "{ctx}: no report outside SR");
            assert!(coach.is_empty(), "{ctx}: coach must stay silent in an unsupported mode");
        }
    }
}

/// Joining mid-game: the first line is the catch-up summary, no old kill/objective replayed.
#[test]
fn mid_game_attach_does_not_replay_old_events() {
    let g = load_module(env!("CARGO_MANIFEST_DIR"), "lol_coach").into_iter().find(|(p, _)| p.ends_with("attach_mid_game.json")).expect("attach_mid_game golden").1;
    let (tx, rx) = mpsc::channel();
    let rec = Rec::default();
    let mut core = EngineCore::new(EngineOptions { speaker: Some(Box::new(rec.clone())), ..EngineOptions::headless(Config::default()) }, tx);
    // a real coach (not for_test): attached = false, so the first poll is the catch-up path
    core.sr = lc_coach::SrCoach::new(Some(Default::default()));
    core.sr.write_status = false;
    let first = GameSnapshot::from_value(g.ticks[0].input.clone()).unwrap();
    assert!(first.game_time() >= lc_coach::consts::CATCHUP_MIN_T);
    let n_events = first.events.events.len();
    for t in &g.ticks {
        core.on_poll(Some(GameSnapshot::from_value(t.input.clone()).unwrap()));
    }
    let evs: Vec<EngineEvent> = rx.try_iter().collect();
    let lines: Vec<String> = tips(&evs).iter().map(|t| t.text.clone()).collect();
    assert!(!lines.iter().any(|l| l == lol_coach::engine::HELLO_LINE), "no 'connected' greeting after minute 1");
    // at most one line per poll and never the same line twice in a row
    assert!(lines.len() <= g.ticks.len(), "{lines:?}");
    assert!(lines.windows(2).all(|w| w[0] != w[1]), "{lines:?}");
    // none of the old events (already in the first snapshot) is announced as news
    for l in &lines {
        assert!(!l.contains("vừa hạ") && !l.contains("Đổ máu đầu"), "old event replayed ({n_events} old events): {l}");
    }
}

/// Pause skips TTS (flushes it), resume speaks again; TTS test reaches the speaker.
#[test]
fn pause_resume_and_tts_test() {
    let (tx, rx) = mpsc::channel();
    let rec = Rec::default();
    let mut core = EngineCore::new(EngineOptions { speaker: Some(Box::new(rec.clone())), ..EngineOptions::headless(Config::default()) }, tx);
    assert!(core.on_command(Command::Pause));
    assert!(core.paused);
    assert!(core.on_command(Command::JungleAnswer)); // shown, not spoken
    assert!(core.on_command(Command::TogglePause));
    assert!(!core.paused);
    assert!(core.on_command(Command::TtsTest));
    assert!(!core.on_command(Command::Quit));
    let spoken = rec.0.lock().unwrap().clone();
    assert_eq!(spoken, vec!["<flush>".to_string(), "<test>".to_string()]);
    let evs: Vec<EngineEvent> = rx.try_iter().collect();
    assert_eq!(tips(&evs).len(), 1, "jungle answer displayed while paused");
    assert!(evs.contains(&EngineEvent::Status { paused: true, in_game: false }));
    // no advisor: ARAM commands report an error instead of panicking
    let (tx, rx) = mpsc::channel();
    let mut core = EngineCore::new(EngineOptions::headless(Config::default()), tx);
    core.on_command(Command::Ocr);
    assert!(matches!(rx.try_recv(), Ok(EngineEvent::Error { .. })));
}

// ------------------------------------------------------------------------------------------------
// ARAM Mayhem: OCR only at milestone levels or on the button
// ------------------------------------------------------------------------------------------------

fn champs() -> lc_aram::profile::ChampMap {
    json!({"Lux": {"name": "Lux", "tags": ["Mage", "Support"], "partype": "Mana", "info": {"attack": 2, "magic": 9, "defense": 4}, "stats": {"attackrange": 550}}})
        .as_object()
        .unwrap()
        .clone()
}

fn ocr_res(names: &[&str]) -> OcrResult {
    let xs = [0.3, 0.5, 0.7];
    let mut lines = vec![OcrLine { text: "Choose an Augment".into(), x: 0.4, x2: 0.6, y: 0.2, y2: 0.23 }];
    for (n, x) in names.iter().zip(xs) {
        lines.push(OcrLine { text: n.to_string(), x: x - 0.05, x2: x + 0.05, y: 0.4, y2: 0.43 });
    }
    OcrResult { lang: "en-US".into(), lines, ..Default::default() }
}

fn aram(t: f64, level: i64, mode: &str) -> GameSnapshot {
    GameSnapshot::from_value(json!({"gameData": {"gameTime": t, "gameMode": mode, "mapNumber": 12},
        "activePlayer": {"riotId": "Me#VN2", "level": level},
        "allPlayers": [{"riotId": "Me#VN2", "championName": "Lux", "level": level}]}))
    .unwrap()
}

fn mayhem_core(clock: Arc<Mutex<f64>>) -> (EngineCore, Receiver<EngineEvent>) {
    let (tx, rx) = mpsc::channel();
    let c2 = clock.clone();
    let opts = EngineOptions {
        mayhem: Some(Box::new(move || {
            MayhemAdvisor::new(AdvisorOptions {
                base: tmpdir("mayhem"),
                db: Some(AugmentDb::sample()),
                champs: Some(champs()),
                ocr: Some(Arc::new(|| Some(ocr_res(&["Deft", "Witchful Thinking", "Typhoon"])))),
                online: false,
                clock: Some(Box::new(move || *c2.lock().unwrap())),
                write_files: false,
                ocr_async: false,
                builds: false,
                ..Default::default()
            })
        })),
        ..EngineOptions::headless(Config::default())
    };
    (EngineCore::new(opts, tx), rx)
}

#[test]
fn ocr_only_at_milestones_or_button() {
    let clock = Arc::new(Mutex::new(1000.0));
    let (mut core, rx) = mayhem_core(clock.clone());
    let runs = |c: &EngineCore| c.mayhem.as_ref().unwrap().ocr_runs.clone();
    let mut t = 10.0;
    let mut poll = |core: &mut EngineCore, level: i64, mode: &str| {
        t += 0.5;
        *clock.lock().unwrap() = 1000.0 + t;
        core.on_poll(Some(aram(t, level, mode)));
    };
    // levels 1-2: zero OCR
    for _ in 0..10 {
        poll(&mut core, 1, "KIWI");
        poll(&mut core, 2, "KIWI");
    }
    assert!(runs(&core).is_empty(), "OCR before a milestone: {:?}", runs(&core));
    // level 3 milestone: one burst, 3 cards read at once -> milestone done
    for _ in 0..20 {
        poll(&mut core, 3, "KIWI");
    }
    assert_eq!(runs(&core), vec![("auto-level".to_string(), 3)]);
    let evs: Vec<EngineEvent> = rx.try_iter().collect();
    let cards = evs.iter().find_map(|e| if let EngineEvent::Augments { level, cards } = e { Some((*level, cards.clone())) } else { None });
    let (level, cards) = cards.expect("augment cards sent to the UI");
    assert_eq!(level, 3);
    assert_eq!(cards.len(), 3);
    assert_eq!(cards.iter().filter(|c| c.is_best_pick).count(), 1);
    assert!(cards.iter().all(|c| ["S+", "S", "A", "B"].contains(&c.tier.as_str())));
    assert!(tips(&evs).iter().any(|t| t.category == Category::Mayhem && t.text.starts_with("Lõi cấp 3")), "{evs:?}");
    // levels 4-6: nothing
    for lv in 4..=6 {
        for _ in 0..10 {
            poll(&mut core, lv, "KIWI");
        }
    }
    assert_eq!(runs(&core).len(), 1);
    // button: always reads now
    core.on_command(Command::Ocr);
    assert_eq!(runs(&core).len(), 2);
    assert_eq!(runs(&core)[1].0, "button");
    // pick the card -> cards hidden
    core.on_command(Command::Pick { index: 1 });
    let evs: Vec<EngineEvent> = rx.try_iter().collect();
    assert!(evs.contains(&EngineEvent::AugmentsHide), "{evs:?}");
    // classic ARAM at a milestone level: no auto OCR
    let clock2 = Arc::new(Mutex::new(5000.0));
    let (mut core2, _rx2) = mayhem_core(clock2.clone());
    for i in 0..20 {
        *clock2.lock().unwrap() = 5000.0 + i as f64;
        core2.on_poll(Some(aram(100.0 + i as f64, 3, "ARAM")));
    }
    assert!(runs(&core2).is_empty(), "classic ARAM must not OCR");
}

#[test]
fn sr_game_never_runs_ocr_and_leaving_aram_cancels() {
    let clock = Arc::new(Mutex::new(1000.0));
    let (mut core, rx) = mayhem_core(clock.clone());
    let g = load_module(env!("CARGO_MANIFEST_DIR"), "lol_coach").into_iter().find(|(p, _)| p.ends_with("jungle_graves_full.json")).unwrap().1;
    core.sr = lc_coach::SrCoach::for_test(habits(&g.setup));
    for t in &g.ticks {
        core.on_poll(Some(GameSnapshot::from_value(t.input.clone()).unwrap()));
    }
    assert!(core.mayhem.as_ref().unwrap().ocr_runs.is_empty());
    assert!(!core.in_aram);
    // one line per poll at most
    let evs: Vec<EngineEvent> = rx.try_iter().collect();
    assert!(tips(&evs).iter().filter(|t| t.category != Category::System).count() <= g.ticks.len());
    // game end after END_MISSES misses
    for _ in 0..lol_coach::engine::END_MISSES {
        core.on_poll(None);
    }
    assert!(!core.in_game);
    // ARAM burst in flight, then the game leaves ARAM: burst cancelled, cards hidden
    *clock.lock().unwrap() = 2000.0;
    core.on_poll(Some(aram(200.0, 3, "KIWI")));
    assert!(core.in_aram);
    for _ in 0..lol_coach::engine::END_MISSES {
        core.on_poll(None);
    }
    assert!(!core.in_aram && !core.in_game);
    assert!(core.mayhem.as_ref().unwrap().burst.is_none());
}

/// Per-poll engine work (step + selection + event building), network excluded.
#[test]
fn bench_engine_poll() {
    let g = load_module(env!("CARGO_MANIFEST_DIR"), "lol_coach").into_iter().find(|(p, _)| p.ends_with("jungle_graves_full.json")).unwrap().1;
    let snaps: Vec<GameSnapshot> = g.ticks.iter().map(|t| GameSnapshot::from_value(t.input.clone()).unwrap()).collect();
    let (tx, rx) = mpsc::channel();
    let mut core = EngineCore::new(EngineOptions::headless(Config::default()), tx);
    for _round in 0..5 {
        core.sr = lc_coach::SrCoach::for_test(Default::default());
        for s in &snaps {
            core.on_poll(Some(s.clone()));
        }
        while rx.try_recv().is_ok() {}
    }
    let st = core.stats.clone();
    let budget = Duration::from_micros(1000) * SLACK;
    println!("[bench] EngineCore::on_poll avg {:?} max {:?} ({} polls, budget avg {budget:?})", st.avg(), st.work_max, st.polls);
    assert!(st.avg() <= budget, "avg {:?} > {budget:?}", st.avg());
    assert!(st.work_max <= budget * 20, "max {:?}", st.work_max);
}

/// The idle loop does not spin: with no game, polls happen every `poll_idle_sec`, not faster.
#[test]
fn idle_loop_does_not_busy_wait() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(); // closed port
    let cfg = Config { poll_idle_sec: 0.2, ..test_cfg(port) };
    let engine = Engine::start(EngineOptions::headless(cfg));
    std::thread::sleep(Duration::from_millis(1100));
    let n = engine.polls();
    assert!((1..=8).contains(&n), "{n} polls in 1.1 s with poll_idle_sec = 0.2");
    let t0 = Instant::now();
    engine.shutdown(); // Quit is handled while waiting: no full poll delay
    assert!(t0.elapsed() < Duration::from_millis(900), "quit took {:?}", t0.elapsed());
}
