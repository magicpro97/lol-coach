//! Ports of test_aram_mayhem.py and test_mayhem_data.py (behaviour of 2026-12-01), plus the
//! aram_mayhem golden files. Offline: `AugmentDb::sample()`, the 5-champion Data Dragon stub `CHAMPS`,
//! a fake OCR (no screen capture) and a fake HTTP fetcher (no network).

use lc_aram::advisor::{AdvisorOptions, MayhemAdvisor, OcrFn, Pending};
use lc_aram::augments::{sample_db, Augment, AugmentDb, RawDb};
use lc_aram::build as mb;
use lc_aram::ocr::{offers_from_ocr, OcrLine, OcrResult, OCR_MATCH_MIN};
use lc_aram::profile::{champion_profile, ChampMap, Profile};
use lc_aram::score::{advise, combo_hint, score_card};
use lc_aram::store::{self as ms, Fetcher, Items, MayhemStore};
use lc_aram::text::{NameIndex, MATCH_MIN_FOLD};
use lc_aram::{is_aram, is_mayhem, AUTO_OCR_GAP_SEC, AUTO_OCR_MAX_TRIES, AUTO_OCR_WINDOW_SEC};
use lc_core::GameSnapshot;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

// ------------------------------------------------------------------------------------------------
// fixtures (test_aram_mayhem.py 10-33)
// ------------------------------------------------------------------------------------------------

fn champs() -> ChampMap {
    json!({
        "Lux": {"name": "Lux", "tags": ["Mage", "Support"], "partype": "Mana", "info": {"attack": 2, "magic": 9, "defense": 4}, "stats": {"attackrange": 550}},
        "Jinx": {"name": "Jinx", "tags": ["Marksman"], "partype": "Mana", "info": {"attack": 9, "magic": 4, "defense": 2}, "stats": {"attackrange": 525}},
        "Leona": {"name": "Leona", "tags": ["Tank", "Support"], "partype": "Mana", "info": {"attack": 4, "magic": 3, "defense": 8}, "stats": {"attackrange": 125}},
        "Zed": {"name": "Zed", "tags": ["Assassin"], "partype": "Energy", "info": {"attack": 9, "magic": 1, "defense": 2}, "stats": {"attackrange": 125}},
        "Karthus": {"name": "Karthus", "tags": ["Mage"], "partype": "Mana", "info": {"attack": 2, "magic": 10, "defense": 2}, "stats": {"attackrange": 450}},
    })
    .as_object()
    .unwrap()
    .clone()
}

fn db() -> AugmentDb {
    AugmentDb::sample()
}

#[allow(non_snake_case)]
fn A(db: &AugmentDb, name: &str) -> Augment {
    let (a, s, _) = db.match_title(name);
    assert!(a.is_some() && s >= 0.9, "{name} {s}");
    a.unwrap().clone()
}

fn prof(name: &str, spells: &str) -> Profile {
    champion_profile(name, &champs(), Some(spells))
}

fn rank(champ: &str, cards: &[&str], picks: &[&str], spells: &str) -> Vec<String> {
    let d = db();
    let p = prof(champ, spells);
    let pk: Vec<Augment> = picks.iter().map(|x| A(&d, x)).collect();
    let mut sc: Vec<_> = cards.iter().map(|c| score_card(&A(&d, c), &p, &pk, Some(&d), 0)).collect();
    sc.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap());
    sc.into_iter().map(|s| s.aug.name_en).collect()
}

fn snap(v: Value) -> GameSnapshot {
    GameSnapshot::from_value(v).unwrap()
}

fn game(t: f64, level: i64, champ: &str, mode: &str) -> GameSnapshot {
    snap(json!({"gameData": {"gameTime": t, "gameMode": mode, "mapNumber": 12},
                "activePlayer": {"riotId": "Me#VN2", "level": level},
                "allPlayers": [{"riotId": "Me#VN2", "championName": champ, "level": level}]}))
}

fn sr(level: i64) -> GameSnapshot {
    snap(json!({"gameData": {"gameTime": 300.0, "gameMode": "CLASSIC", "mapNumber": 11},
                "activePlayer": {"riotId": "Me#VN2", "level": level},
                "allPlayers": [{"riotId": "Me#VN2", "championName": "Jinx", "level": level}]}))
}

fn ocr_res(names: &[String]) -> OcrResult {
    let xs = [0.3, 0.5, 0.7];
    let mut lines = vec![OcrLine { text: "Choose an Augment".into(), x: 0.4, x2: 0.6, y: 0.2, y2: 0.23 }];
    for (n, x) in names.iter().zip(xs) {
        lines.push(OcrLine { text: n.clone(), x: x - 0.05, x2: x + 0.05, y: 0.4, y2: 0.43 });
    }
    lines.push(OcrLine { text: "Gain Ability Power.".into(), x: 0.25, x2: 0.35, y: 0.5, y2: 0.52 });
    OcrResult { lang: "en-US".into(), lines, ..Default::default() }
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn tmpdir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("lc_aram_{tag}_{}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

// ------------------------------------------------------------------------------------------------
// test_aram_mayhem.py
// ------------------------------------------------------------------------------------------------

#[test]
fn test_profiles() {
    let (lux, jinx, leona, zed) = (prof("Lux", ""), prof("Jinx", ""), prof("Leona", "Leona stuns and roots."), prof("Zed", ""));
    assert_eq!((lux.dmg.as_str(), lux.role.as_str(), lux.ranged), ("AP", "mage", true), "{lux:?}");
    assert!((jinx.dmg.as_str(), jinx.role.as_str(), jinx.ranged) == ("AD", "marksman", true) && jinx.scaling.contains("auto"), "{jinx:?}");
    assert!((leona.dmg.as_str(), leona.role.as_str(), leona.ranged) == ("tank", "tank", false) && leona.traits.contains("cc"), "{leona:?}");
    assert!((zed.dmg.as_str(), zed.role.as_str(), zed.ranged) == ("AD", "assassin", false) && !zed.traits.contains("mana"), "{zed:?}");
    let k = prof("Karthus", "");
    assert!(k.source == "bảng tay" && k.traits.contains("poke"), "{k:?}");
    let u = champion_profile("NewChampXyz", &champs(), None);
    assert!(u.source == "mặc định" && !u.notes.is_empty(), "{u:?}");
}

#[test]
fn test_scoring_order() {
    let d = db();
    assert_eq!(rank("Lux", &["Blunt Force", "Witchful Thinking", "Deft"], &[], "")[0], "Witchful Thinking");
    assert_eq!(rank("Lux", &["Blunt Force", "Witchful Thinking"], &[], "").last().unwrap(), "Blunt Force");
    assert_eq!(rank("Jinx", &["Witchful Thinking", "Blunt Force"], &[], "")[0], "Blunt Force");
    assert_eq!(rank("Leona", &["It's Critical", "Celestial Body"], &[], "")[0], "Celestial Body");
    assert_eq!(rank("Leona", &["Outlaw's Grit", "Mind to Matter"], &[], "stuns")[0], "Mind to Matter");
    let no_pick = score_card(&A(&d, "Deft"), &prof("Jinx", ""), &[], Some(&d), 0).score;
    let with_pick = score_card(&A(&d, "Deft"), &prof("Jinx", ""), &[A(&d, "Typhoon")], Some(&d), 0).score;
    assert!(with_pick > no_pick, "{no_pick} {with_pick}");
    assert_eq!(rank("Jinx", &["Deft", "Leg Day"], &["Typhoon"], "")[0], "Deft");
    let a = score_card(&A(&d, "Leg Day"), &prof("Zed", ""), &[], Some(&d), 0).score;
    let b = score_card(&A(&d, "Leg Day"), &prof("Zed", ""), &[A(&d, "Leg Day")], Some(&d), 0).score;
    assert!(b < a, "{a} {b}");
}

#[test]
fn test_combo_hint_and_speech() {
    let d = db();
    assert!(combo_hint(&prof("Jinx", ""), &[A(&d, "Typhoon"), A(&d, "Deft")]).contains("on-hit"));
    assert!(combo_hint(&prof("Leona", "stuns"), &[]).contains("đỡ đòn"));
    let (speech, full) =
        advise(&[A(&d, "Blunt Force"), A(&d, "Witchful Thinking"), A(&d, "Deft")], &prof("Lux", ""), &[], Some(&d), 3, "vi", true);
    assert!(speech.starts_with("Lõi cấp 3: Thẻ giữa, Ngập Tràn Phép Thuật, hợp tướng nhất vì"), "{speech}");
    assert!(speech.contains("heuristic, không phải tỉ lệ thắng") && full.contains("không bấm hộ"), "{full}");
}

#[test]
fn test_tierlist_dropin() {
    let d = db();
    let tl = json!({"source": "test", "augments": {"Deft": {"tier": "S", "winrate": 0.56}}});
    let db2 = AugmentDb::new(sample_db(), Some(&tl), None);
    let base = score_card(&A(&d, "Deft"), &prof("Jinx", ""), &[], Some(&d), 0).score;
    let boosted = score_card(db2.by_id("Deft").unwrap(), &prof("Jinx", ""), &[], Some(&db2), 0);
    assert!(boosted.score > base && boosted.pros.iter().any(|r| r.contains("dữ liệu ngoài")), "{boosted:?}");
    assert!(!advise(&[db2.by_id("Deft").unwrap().clone()], &prof("Jinx", ""), &[], Some(&db2), 0, "vi", true).0.contains("heuristic"));
}

#[test]
fn test_fuzzy() {
    let d = db();
    assert_eq!(d.match_title("Ngay Tap Chan").0.unwrap().name_en, "Leg Day");
    assert_eq!(d.match_title("ngày tập chân").2, "vi");
    assert_eq!(d.match_title("Witchfu1 Thinkinq").0.unwrap().name_en, "Witchful Thinking");
    assert_eq!(d.match_title("BIG BRAlN").0.unwrap().name_en, "Big Brain");
    assert_eq!(d.match_title("Typhon").0.unwrap().name_en, "Typhoon");
    let (a, s, _) = d.match_title("Shop");
    assert!(a.is_none() || s < OCR_MATCH_MIN, "{s}");
}

#[test]
fn test_ocr_parse() {
    let d = db();
    let (offers, lang) = offers_from_ocr(Some(&ocr_res(&strs(&["Deft", "Ngày Tập Chân", "Typhoon"]))), &d);
    assert!(lang == "en" || lang == "vi", "{lang}");
    assert_eq!(offers.iter().map(|a| a.name_en.as_str()).collect::<Vec<_>>(), ["Deft", "Leg Day", "Typhoon"]);
    let (o, l) = offers_from_ocr(None, &d);
    assert!(o.is_empty() && l.is_empty());
}

fn opts(base: PathBuf, ocr: OcrFn, clock: Arc<Mutex<f64>>, write_files: bool, ocr_async: bool) -> AdvisorOptions {
    AdvisorOptions {
        base,
        db: Some(db()),
        champs: Some(champs()),
        ocr: Some(ocr),
        online: false,
        clock: Some(Box::new(move || *clock.lock().unwrap())),
        write_files,
        ocr_async,
        ..Default::default()
    }
}

#[test]
fn test_persistence_and_reset() {
    let base = tmpdir("persist");
    let clock = Arc::new(Mutex::new(1000.0));
    let names = strs(&["Deft", "Witchful Thinking", "Typhoon"]);
    let mk = || {
        let n = names.clone();
        MayhemAdvisor::new(opts(base.clone(), Arc::new(move || Some(ocr_res(&n))), clock.clone(), true, false))
    };
    let mut adv = mk();
    let out = adv.step_text(&game(10.0, 3, "Jinx", "KIWI"));
    assert!(out.iter().any(|l| l.contains("ARAM")) && out.iter().any(|l| l.starts_with("Lõi cấp 3")), "{out:?}");
    assert_eq!(std::fs::read_to_string(base.join(lc_aram::ADVICE_NAME)).unwrap().matches("Lời đọc").count(), 1);
    assert!(!adv.on_key("3").is_empty() && adv.state.picks == ["Typhoon"]);
    // restart mid-game: picks survive
    *clock.lock().unwrap() += 30.0;
    let mut adv2 = mk();
    adv2.step_text(&game(40.0, 4, "Jinx", "KIWI"));
    assert_eq!(adv2.picks().iter().map(|a| a.name_en.as_str()).collect::<Vec<_>>(), ["Typhoon"], "{:?}", adv2.state);
    // new game (different start time): picks reset
    *clock.lock().unwrap() += 3000.0;
    let mut adv3 = mk();
    adv3.step_text(&game(5.0, 3, "Jinx", "KIWI"));
    assert!(adv3.state.picks.is_empty(), "{:?}", adv3.state);
    // typed fallback
    let lines = adv3.offer_names(&strs(&["deft", "leg day", "zzzz"]), 0);
    assert!(lines[0].starts_with("Không nhận ra: zzzz") && lines.last().unwrap().starts_with("Lõi"), "{lines:?}");
}

/// Advisor with a fake clock and a counting OCR stub (inline OCR unless `async_`).
struct Rig {
    clock: Arc<Mutex<f64>>,
    names: Arc<Mutex<Vec<String>>>,
    calls: Arc<Mutex<Vec<f64>>>,
    adv: MayhemAdvisor,
}

impl Rig {
    fn new(names: &[&str], async_: bool, ocr: Option<OcrFn>) -> Rig {
        let clock = Arc::new(Mutex::new(1000.0));
        let names = Arc::new(Mutex::new(strs(names)));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let ocr = ocr.unwrap_or_else(|| {
            let (c, n, k) = (clock.clone(), names.clone(), calls.clone());
            Arc::new(move || {
                k.lock().unwrap().push(*c.lock().unwrap());
                let n = n.lock().unwrap().clone();
                Some(if n.is_empty() { OcrResult { lang: "en-US".into(), ..Default::default() } } else { ocr_res(&n) })
            })
        });
        let adv = MayhemAdvisor::new(opts(tmpdir("rig"), ocr, clock.clone(), false, async_));
        Rig { clock, names, calls, adv }
    }

    fn set_names(&self, n: &[&str]) {
        *self.names.lock().unwrap() = strs(n);
    }

    fn ncalls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    fn run_with(&mut self, secs: f64, dt: f64, mut g: impl FnMut(f64) -> GameSnapshot) -> Vec<String> {
        let mut out = Vec::new();
        for _ in 0..((secs / dt) as usize) {
            let now = {
                let mut c = self.clock.lock().unwrap();
                *c += dt;
                *c
            };
            out.extend(self.adv.step_text(&g(now)));
        }
        out
    }

    fn run(&mut self, secs: f64, level: i64) -> Vec<String> {
        self.run_mode(secs, level, "KIWI", 0.5)
    }

    fn run_mode(&mut self, secs: f64, level: i64, mode: &str, dt: f64) -> Vec<String> {
        let mode = mode.to_string();
        self.run_with(secs, dt, |now| game(100.0 + now - 1000.0, level, "Jinx", &mode))
    }
}

#[test]
fn test_ocr_never_in_sr() {
    let mut r = Rig::new(&["Deft", "Witchful Thinking", "Typhoon"], false, None);
    for lv in 1..19 {
        r.run_with(30.0, 0.5, |_| sr(lv));
    }
    assert!(r.ncalls() == 0 && r.adv.ocr_runs.is_empty(), "{:?}", r.adv.ocr_runs);
    assert!(!is_aram(&sr(3)) && !is_mayhem(&sr(3)));
}

#[test]
fn test_ocr_never_in_classic_aram() {
    let mut r = Rig::new(&["Deft", "Witchful Thinking", "Typhoon"], false, None);
    for lv in 1..19 {
        r.run_mode(30.0, lv, "ARAM", 0.5);
    }
    assert_eq!(r.ncalls(), 0);
    assert!(is_aram(&game(1.0, 3, "Jinx", "ARAM")) && !is_mayhem(&game(1.0, 3, "Jinx", "ARAM")));
}

#[test]
fn test_mayhem_ocr_only_at_milestones_bounded_burst() {
    let mut r = Rig::new(&[], false, None);
    r.run(30.0, 1);
    r.run(30.0, 2);
    assert_eq!(r.ncalls(), 0, "no OCR before the first milestone");
    r.run(40.0, 3); // unreadable screen: exactly MAX_TRIES runs, >= GAP apart, then sleep
    let calls = r.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), AUTO_OCR_MAX_TRIES as usize, "{calls:?}");
    assert!(calls.windows(2).all(|w| w[1] - w[0] >= AUTO_OCR_GAP_SEC), "{calls:?}");
    assert!(calls.last().unwrap() - calls[0] <= AUTO_OCR_WINDOW_SEC);
    assert!(r.adv.state.levels_done.contains(&3) && r.adv.burst.is_none());
    let n = r.ncalls();
    for lv in [4, 5, 6] {
        r.run(30.0, lv);
    }
    assert_eq!(r.ncalls(), n);
    // level 7: cards readable -> one run, advice, milestone done, no repeat while still level 7
    r.set_names(&["Deft", "Witchful Thinking", "Typhoon"]);
    let out = r.run(60.0, 7);
    assert_eq!(r.ncalls(), n + 1);
    assert!(out.iter().any(|l| l.starts_with("Lõi cấp 7")), "{out:?}");
    assert!(r.adv.state.levels_done == [3, 7] && r.adv.burst.is_none());
    assert!(r.adv.ocr_runs.iter().all(|(why, _)| why == "auto-level"));
    // level 11: unreadable, player levels up after 2 runs -> burst stops at once
    r.set_names(&[]);
    r.run(2.0, 11);
    let k = r.ncalls();
    assert!((1..=2).contains(&(k - (n + 1))), "{k} {n}");
    r.run(30.0, 12);
    assert!(r.ncalls() == k && r.adv.state.levels_done.contains(&11));
}

#[test]
fn test_mayhem_burst_window_and_choose() {
    let mut r = Rig::new(&[], false, None);
    r.run_mode(60.0, 3, "KIWI", 10.0); // slow poll: the 25 s window ends the burst before MAX_TRIES
    let calls = r.calls.lock().unwrap().clone();
    assert!(!calls.is_empty() && calls.len() < AUTO_OCR_MAX_TRIES as usize, "{calls:?}");
    assert!(calls.last().unwrap() - calls[0] <= AUTO_OCR_WINDOW_SEC && r.adv.state.levels_done.contains(&3));
    // choosing a card ends the burst
    let mut r2 = Rig::new(&[], false, None);
    r2.run(1.0, 3);
    r2.adv.state.pending = Some(Pending { ids: strs(&["Deft", "Typhoon"]), level: 3, lang: "en".into(), t: 0.0 });
    r2.adv.choose("1");
    let k = r2.ncalls();
    r2.run(30.0, 3);
    assert!(r2.ncalls() == k && r2.adv.burst.is_none() && r2.adv.state.levels_done.contains(&3));
}

#[test]
fn test_button_always_runs_and_resets_burst() {
    let mut r = Rig::new(&["Deft", "Witchful Thinking", "Typhoon"], false, None);
    r.adv.step_text(&sr(5));
    assert!(r.adv.read_screen(0, false).is_some_and(|l| !l.is_empty()) && r.ncalls() > 0, "button must read in SR");
    r.adv.step_text(&game(100.0, 5, "Jinx", "ARAM"));
    let n = r.ncalls();
    r.adv.read_screen(0, false);
    assert_eq!(r.ncalls(), n + 1, "button must read in classic ARAM");
    // Mayhem burst in progress, button read fails -> burst restarts with fresh tries
    r.set_names(&[]);
    r.run(3.0, 3);
    assert!(r.adv.burst.as_ref().is_some_and(|b| b.tries >= 1));
    r.adv.read_screen(0, false);
    assert!(r.adv.burst.as_ref().is_some_and(|b| b.tries == 0));
    assert_eq!(r.adv.ocr_runs.last().unwrap(), &("button".to_string(), 3));
    // button read succeeds during a burst -> milestone done, no more auto runs
    r.set_names(&["Deft", "Witchful Thinking", "Typhoon"]);
    r.adv.read_screen(0, false);
    let k = r.ncalls();
    r.run(30.0, 3);
    assert!(r.ncalls() == k && r.adv.state.levels_done.contains(&3));
}

/// A gate the fake OCR waits on (Python threading.Event).
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, std::sync::Condvar)>);
impl Gate {
    fn wait(&self, secs: f64) {
        let (m, c) = &*self.0;
        let g = m.lock().unwrap();
        let _ = c.wait_timeout_while(g, std::time::Duration::from_secs_f64(secs), |open| !*open).unwrap();
    }
    fn set(&self, v: bool) {
        let (m, c) = &*self.0;
        *m.lock().unwrap() = v;
        c.notify_all();
    }
}

#[test]
fn test_auto_ocr_async_does_not_block() {
    let gate = Gate::default();
    let calls = Arc::new(Mutex::new(0usize));
    let (g2, c2) = (gate.clone(), calls.clone());
    let slow: OcrFn = Arc::new(move || {
        *c2.lock().unwrap() += 1;
        g2.wait(5.0);
        Some(ocr_res(&strs(&["Deft", "Witchful Thinking", "Typhoon"])))
    });
    let mut r = Rig::new(&[], true, Some(slow));
    let t = std::time::Instant::now();
    r.run(3.0, 3); // OCR is blocked: steps return at once, no second run while one is in flight
    assert!(t.elapsed().as_secs_f64() < 1.0);
    for _ in 0..50 {
        if *calls.lock().unwrap() > 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    r.run(3.0, 3);
    assert_eq!(*calls.lock().unwrap(), 1);
    gate.set(true);
    let mut out = Vec::new();
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        out.extend(r.run(0.5, 3));
        if !out.is_empty() {
            break;
        }
    }
    assert!(out.iter().any(|l| l.starts_with("Lõi cấp 3")), "{out:?}");
    assert!(r.adv.state.levels_done.contains(&3) && *calls.lock().unwrap() == 1);
    // cancel drops an in-flight run's result
    let gate2 = Gate::default();
    let g3 = gate2.clone();
    let slow2: OcrFn = Arc::new(move || {
        g3.wait(5.0);
        Some(ocr_res(&strs(&["Deft", "Typhoon", "Leg Day"])))
    });
    let mut r2 = Rig::new(&[], true, Some(slow2));
    r2.run(0.5, 3);
    r2.adv.cancel_ocr();
    gate2.set(true);
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(r2.adv.burst.is_none());
}

#[test]
fn test_api_picks_if_exposed() {
    let d = db();
    let mut g = json!({"gameData": {"gameTime": 500.0, "gameMode": "KIWI", "mapNumber": 12},
                       "activePlayer": {"riotId": "Me#VN2", "level": 9},
                       "allPlayers": [{"riotId": "Me#VN2", "championName": "Jinx", "level": 9}]});
    let plain = snap(g.clone());
    g["activePlayer"]["augments"] = json!([{"displayName": "Typhoon"}]); // hypothetical field; real shape unverified
    let picks = lc_aram::advisor::api_picks(&snap(g), &d);
    assert_eq!(picks.iter().map(|a| a.name_en.as_str()).collect::<Vec<_>>(), ["Typhoon"]);
    assert!(lc_aram::advisor::api_picks(&plain, &d).is_empty());
}

#[test]
fn test_mode_hook() {
    // aram_mayhem side of the Python test (the lol_coach routing part belongs to app/lc-coach)
    assert!(is_aram(&game(10.0, 3, "Jinx", "ARAM")) && is_aram(&game(10.0, 3, "Jinx", "KIWI")));
    let srg = snap(json!({"gameData": {"gameMode": "CLASSIC", "mapNumber": 11}}));
    assert!(!is_aram(&srg));
    assert!(is_mayhem(&game(10.0, 3, "Jinx", "KIWI")) && !is_mayhem(&srg));
}

// ------------------------------------------------------------------------------------------------
// test_mayhem_data.py
// ------------------------------------------------------------------------------------------------

#[test]
fn test_tier_from_stats() {
    let base = 0.50;
    let t = |wr: f64, n: f64, b: f64| ms::tier_from_stats(Some(wr), Some(n), b);
    assert_eq!(t(0.60, 100_000.0, base), "S+");
    assert_eq!(t(0.52, 100_000.0, base), "S");
    assert_eq!(t(0.505, 100_000.0, base), "A");
    assert_eq!(t(0.48, 100_000.0, base), "B");
    assert_eq!(t(0.70, ms::TIER_MIN_GAMES - 1.0, base), "");
    assert!(["S", "A"].contains(&t(0.60, 300.0, base).as_str()) && ms::shrunk_wr(0.60, 300.0, base) < 0.53);
    assert_eq!(t(0.47, 100_000.0, 0.45), "S");
    assert_eq!(ms::tier_from_stats(None, Some(1000.0), 0.5), "");
    assert_eq!(t(1.5, 1000.0, 0.5), "");
    let rows = vec![
        json!({"id": 1, "winRate": 0.56, "sampleCount": 50_000, "pickRate": 0.1}),
        json!({"id": 2, "winRate": 0.44, "sampleCount": 50_000, "pickRate": 0.05}),
    ];
    assert!((ms::weighted_base(&rows) - 0.50).abs() < 1e-9);
    let c = ms::compact_stats(&rows, 0.5);
    assert!(c["1"].tier == "S+" && c["2"].tier == "B" && c["1"].pr == Some(0.1) && c["2"].n == 50_000);
}

fn idx() -> NameIndex<&'static str> {
    NameIndex::new(
        [
            ("Ngập Tràn Phép Thuật", "witch", "vi"), ("Witchful Thinking", "witch", "en"), ("Siêu Trí Tuệ", "brain", "vi"),
            ("Big Brain", "brain", "en"), ("Upgrade Zhonya's", "zh", "en"), ("Upgrade Sheen", "sheen", "en"),
            ("Khéo Léo", "deft", "vi"), ("Deft", "deft", "en"), ("Quyền Năng Khổng Lồ", "titan", "vi"),
        ]
        .into_iter()
        .map(|(n, p, l)| (n.to_string(), p, l.to_string())),
    )
}

fn hit(q: &str) -> Option<&'static str> {
    idx().lookup(q).0
}

#[test]
fn test_match_with_diacritics() {
    use unicode_normalization::UnicodeNormalization;
    assert_eq!(idx().lookup("Ngập Tràn Phép Thuật").1, 1.0);
    let nfd: String = "Quyền Năng Khổng Lồ".nfd().collect();
    assert_eq!(hit(&nfd), Some("titan"));
    assert_eq!(hit("QUYỀN NĂNG KHỔNG LỒ"), Some("titan"));
}

#[test]
fn test_match_lost_diacritics() {
    let (p, s, _, layer) = idx().lookup("Ngap Tran Phep Thuat");
    assert!(p == Some("witch") && layer == "fold" && s >= MATCH_MIN_FOLD);
    assert_eq!(hit("Sieu Tri Tue"), Some("brain"));
    assert_eq!(hit("Kheo Leo"), Some("deft"));
    assert_eq!(hit("Ngâp Tràn Phep Thuât"), Some("witch"));
}

#[test]
fn test_match_ocr_errors() {
    assert_eq!(hit("Ngap Tran Phcp Thuat"), Some("witch"));
    assert_eq!(hit("Ngap Trn Phep Thuat"), Some("witch"));
    assert_eq!(hit("Ngap Tran Phcp Thuet"), Some("witch"));
    assert_eq!(hit("Witchfu1 Thinkinq"), Some("witch"));
    assert_eq!(hit("BIG BRAlN"), Some("brain"));
    assert_eq!(hit("Upgrade Zh0nyas"), Some("zh"));
    assert_eq!(hit("Upgrade Shen"), Some("sheen"));
}

#[test]
fn test_match_rejects_and_logs() {
    for q in ["Shop", "Choose an Augment", "Gain Ability Power", "Upgrade", "zzzz", ""] {
        assert_eq!(hit(q), None, "{q}");
    }
    // unmatched title-like line: no offer (the log line itself goes through lc_log with an ISO stamp)
    let res = OcrResult { lines: vec![OcrLine { text: "Xyzzy Plugh".into(), x: 0.3, x2: 0.4, y: 0.4, y2: 0.42 }], ..Default::default() };
    assert!(offers_from_ocr(Some(&res), &db()).0.is_empty());
    let ts = lc_log::ts();
    assert!(ts[..4].chars().all(|c| c.is_ascii_digit()) && &ts[10..11] == "T");
}

// ---- store with a fake network ----

const DP: &str = "data/16.23-x";
const RP: &str = "resources/16.23-y";

#[derive(Default)]
struct NetState {
    dd: String,
    calls: Vec<(String, Option<String>)>,
    down: bool,
}

#[derive(Clone)]
struct FakeNet(Arc<Mutex<NetState>>);

impl FakeNet {
    fn new() -> FakeNet {
        FakeNet(Arc::new(Mutex::new(NetState { dd: "16.23.1".into(), ..Default::default() })))
    }

    fn files(dd: &str, url: &str) -> Option<Value> {
        let ak = ms::ARAMKIT_DATA;
        let m = [
            (ms::DD_VERSIONS.to_string(), json!([dd])),
            (ms::AK_VERSIONS.to_string(), json!({"latest": "16.23", "versions": [{"version": "16.23", "dataPath": DP, "resourcePath": RP, "dataDate": "2026-11-29", "allMatches": 100}]})),
            (ms::CD_AUG_EN.to_string(), json!([
                {"id": 1007, "augmentNameId": "ARAM_BluntForce", "nameTRA": "Blunt Force", "rarity": "kSilver"},
                {"id": 1318, "augmentNameId": "ARAM_UpgradeZhonyas", "nameTRA": "Upgrade Zhonya's", "rarity": "kGold"},
                {"id": 9001, "augmentNameId": "Cherry_Only", "nameTRA": "Arena Thing", "rarity": "kGold"}])),
            (ms::CD_AUG_VI.to_string(), json!([{"id": 1007, "nameTRA": "Vũ Lực"}, {"id": 1318, "nameTRA": "NÂNG CẤP ZHONYA"}, {"id": 9001, "nameTRA": "X"}])),
            (ms::CD_AUG_LISTS.to_string(), json!([
                {"modeName": "KIWI", "augmentList": ["Maps/ModeSpecificData/Augments/ARAM_BluntForce", "Maps/ModeSpecificData/Augments/ARAM_UpgradeZhonyas"]},
                {"modeName": "CHERRY", "augmentList": ["Maps/ModeSpecificData/Augments/Cherry_Only"]}])),
            (format!("{ak}/{RP}/en-US/resources/augments.json"),
             json!({"1007": {"name": "Blunt Force", "tooltip": {"blocks": [{"spans": [{"type": "text", "text": "Gain 10% Attack Damage."}]}]}}})),
            (format!("{ak}/{RP}/en-US/resources/champions.json"), json!({"222": {"riotId": "Jinx", "name": "Jinx"}})),
            (format!("{ak}/{DP}/stats/all/champion-rankings.json"), json!({"rows": [{"id": 222, "winRate": 0.56, "sampleCount": 90_000, "pickRate": 0.1}]})),
            (format!("{ak}/{DP}/stats/all/augment-rankings.json"), json!({"all": [
                {"id": 1007, "winRate": 0.53, "sampleCount": 80_000, "pickRate": 0.02},
                {"id": 1318, "winRate": 0.47, "sampleCount": 80_000, "pickRate": 0.02}]})),
            (format!("{ak}/{DP}/stats/all/champion-details/222.json"),
             json!({"stats": {"winRate": 0.50}, "augments": {"all": [{"id": 1007, "winRate": 0.55, "sampleCount": 9000}]}})),
            (format!("{}/cdn/{dd}/data/en_US/item.json", lc_aram::DDRAGON),
             json!({"data": {"3157": {"name": "Zhonya's Hourglass", "gold": {"total": 3250}, "tags": ["Armor"], "stats": {"FlatArmorMod": 50}, "depth": 3, "maps": {"12": true}}}})),
        ];
        m.into_iter().find(|(u, _)| u == url).map(|(_, v)| v)
    }

    fn fetcher(&self) -> Fetcher {
        let st = self.0.clone();
        Arc::new(move |url: &str, etag: Option<&str>| {
            let mut s = st.lock().unwrap();
            s.calls.push((url.to_string(), etag.map(String::from)));
            if s.down {
                return Err("mạng lỗi (giả lập)".into());
            }
            let Some(v) = FakeNet::files(&s.dd, url) else { return Ok((404, Vec::new(), None)) };
            let body = serde_json::to_vec(&v).unwrap();
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            body.hash(&mut h);
            let tag = format!("\"{}\"", h.finish());
            if etag == Some(tag.as_str()) {
                return Ok((304, Vec::new(), Some(tag)));
            }
            Ok((200, body, Some(tag)))
        })
    }

    fn calls(&self) -> Vec<(String, Option<String>)> {
        self.0.lock().unwrap().calls.clone()
    }
}

fn store(d: &std::path::Path, net: &FakeNet) -> Arc<MayhemStore> {
    Arc::new(MayhemStore::new(d, Some(net.fetcher()), Some(Arc::new(|| 1000.0))))
}

#[test]
fn test_store_download_and_tiers() {
    let d = tmpdir("store1");
    let net = FakeNet::new();
    let st = store(&d, &net);
    assert!(st.augments().is_empty() && st.refresh(false));
    let augs = st.augments();
    let by: std::collections::HashMap<&str, &Augment> = augs.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut ids: Vec<&str> = by.keys().copied().collect();
    ids.sort();
    assert_eq!(ids, ["1007", "1318"]); // Arena-only augment dropped
    assert!(by["1007"].name_vi == "Vũ Lực" && by["1007"].rarity == 0 && by["1007"].desc_en.contains("Attack Damage"));
    assert!(by["1318"].name_vi == "Nâng Cấp Zhonya" && by["1318"].rarity == 1, "{:?}", by["1318"]);
    assert_eq!(st.champions()["222"].tier, "S+");
    assert!(["S+", "S"].contains(&st.aug_global("1007").unwrap().tier.as_str()) && st.aug_global("1318").unwrap().tier == "B");
    assert_eq!(st.champion_id("game_character_displayname_Jinx").as_deref(), Some("222"));
    assert!(st.items().contains_key("3157"));
    assert_eq!(st.fetch_champion("222").unwrap()["1007"].tier, "S+");
    // same versions again: only the two version checks (DD has no ETag use; ARAMKit answers 304)
    let n = net.calls().len();
    assert!(!st.refresh(false));
    let calls = net.calls();
    assert_eq!(calls[n..].iter().map(|(u, _)| u.as_str()).collect::<Vec<_>>(), [ms::DD_VERSIONS, ms::AK_VERSIONS]);
    assert!(calls.last().unwrap().1.is_some()); // If-None-Match sent
}

#[test]
fn test_store_patch_change_reloads() {
    let d = tmpdir("store2");
    let net = FakeNet::new();
    let st = store(&d, &net);
    st.refresh(false);
    net.0.lock().unwrap().dd = "16.24.1".into();
    let n = net.calls().len();
    assert!(st.refresh(false));
    let urls: Vec<String> = net.calls()[n..].iter().map(|(u, _)| u.clone()).collect();
    assert!(urls.contains(&ms::CD_AUG_EN.to_string()));
    assert!(urls.contains(&format!("{}/cdn/16.24.1/data/en_US/item.json", lc_aram::DDRAGON)));
    assert_eq!(st.meta()["dd_version"], "16.24.1");
}

#[test]
fn test_store_offline_uses_cache() {
    let d = tmpdir("store3");
    let net = FakeNet::new();
    store(&d, &net).refresh(false);
    net.0.lock().unwrap().down = true;
    let st = store(&d, &net); // start-up: cache read before any network
    assert!(st.augments().len() == 2 && st.has_stats() && st.champions()["222"].tier == "S+");
    assert!(!st.refresh(false)); // network error: logged, cache kept
    assert!(st.augments().len() == 2 && st.has_stats());
    let db = AugmentDb::load(&d.parent().unwrap().join("lc_aram_x_none"), st.clone());
    assert!(db.has_data() && db.data_source().contains("ARAMKit"));
    let (tier, rec, per) = db.real_tier(db.by_id("1007").unwrap(), "Jinx");
    assert!(["S+", "S"].contains(&tier.as_str()) && rec.unwrap().wr == 0.53 && !per);
    // empty cache + no network: nothing crashes, sample/legacy DB still works
    let st2 = store(&tmpdir("store4"), &net);
    assert!(!st2.refresh(false) && st2.augments().is_empty());
    assert!(!AugmentDb::load(&tmpdir("store5"), st2).augs.is_empty());
}

// ---- augment confirmation + build advice ----

fn items() -> Items {
    let it = |name: &str, gold: f64, tags: &[&str], stats: &[(&str, f64)], depth: i64| ms::ItemInfo {
        name: name.into(),
        gold,
        tags: tags.iter().map(|s| s.to_string()).collect(),
        stats: stats.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        depth,
        into: false,
        aram: true,
    };
    [
        ("3157", it("Zhonya's Hourglass", 3250.0, &["Armor", "SpellDamage"], &[("FlatArmorMod", 50.0), ("FlatMagicDamageMod", 105.0)], 3)),
        ("3135", it("Void Staff", 3000.0, &["MagicPenetration"], &[("FlatMagicDamageMod", 95.0)], 3)),
        ("3137", it("Cryptbloom", 3000.0, &["MagicPenetration"], &[("FlatMagicDamageMod", 75.0)], 3)),
        ("3165", it("Morellonomicon", 2850.0, &["SpellDamage"], &[("FlatMagicDamageMod", 75.0)], 3)),
        ("3036", it("Lord Dominik's Regards", 3300.0, &["ArmorPenetration"], &[("FlatPhysicalDamageMod", 35.0), ("FlatCritChanceMod", 0.25)], 3)),
        ("3033", it("Mortal Reminder", 3000.0, &["ArmorPenetration"], &[("FlatPhysicalDamageMod", 35.0), ("FlatCritChanceMod", 0.25)], 3)),
        ("3075", it("Thornmail", 2450.0, &["Health", "Armor"], &[("FlatHPPoolMod", 150.0), ("FlatArmorMod", 75.0)], 3)),
        ("3143", it("Randuin's Omen", 2700.0, &["Health", "Armor"], &[("FlatHPPoolMod", 350.0), ("FlatArmorMod", 75.0)], 3)),
        ("3065", it("Spirit Visage", 2700.0, &["Health", "SpellBlock"], &[("FlatHPPoolMod", 450.0), ("FlatSpellBlockMod", 60.0)], 3)),
        ("3153", it("Blade of The Ruined King", 3200.0, &["LifeSteal"], &[("FlatPhysicalDamageMod", 40.0)], 3)),
        ("3031", it("Infinity Edge", 3450.0, &["CriticalStrike"], &[("FlatPhysicalDamageMod", 65.0), ("FlatCritChanceMod", 0.25)], 3)),
        ("3020", it("Sorcerer's Shoes", 1100.0, &["Boots"], &[], 2)),
        ("3047", it("Plated Steelcaps", 1200.0, &["Armor", "Boots"], &[("FlatArmorMod", 25.0)], 2)),
        ("3089", it("Rabadon's Deathcap", 3600.0, &["SpellDamage"], &[("FlatMagicDamageMod", 130.0)], 3)),
        ("4645", it("Shadowflame", 3200.0, &["SpellDamage"], &[("FlatMagicDamageMod", 110.0)], 3)),
        ("3102", it("Banshee's Veil", 3000.0, &["SpellBlock"], &[("FlatMagicDamageMod", 105.0), ("FlatSpellBlockMod", 40.0)], 3)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn name(i: i64) -> String {
    items().get(&i.to_string()).map(|x| x.name.clone()).unwrap_or_else(|| format!("#{i}"))
}

fn zh_db() -> AugmentDb {
    let a = |id: &str, en: &str, vi: &str, d: &str, r: i64| Augment {
        id: id.into(),
        name_en: en.into(),
        name_vi: vi.into(),
        desc_en: d.into(),
        rarity: r,
        ..Default::default()
    };
    AugmentDb::new(
        RawDb {
            source: "?".into(),
            patch: "?".into(),
            augments: vec![
                a("1318", "Upgrade Zhonya's", "Nâng Cấp Zhonya", "Zhonya's Hourglass cooldown.", 1),
                a("1007", "Blunt Force", "Vũ Lực", "Gain Attack Damage.", 0),
                a("1009", "Witchful Thinking", "Ngập Tràn Phép Thuật", "Gain Ability Power.", 0),
            ],
        },
        None,
        None,
    )
}

fn adv_build() -> MayhemAdvisor {
    MayhemAdvisor::new(AdvisorOptions {
        base: tmpdir("build"),
        db: Some(zh_db()),
        champs: Some(ChampMap::new()),
        ocr: Some(Arc::new(|| None)),
        online: false,
        write_files: true,
        auto_ocr: false,
        items: Some(items()),
        item_name: Some(Box::new(name)),
        ..Default::default()
    })
}

#[test]
fn test_pick_confirmation_saved_and_used() {
    let mut adv = adv_build();
    adv.state.champion = "Lux".into();
    adv.set_champion("Lux");
    assert!(adv.pick("1")[0].starts_with("Chưa có thẻ lõi"));
    let z = zh_db();
    let offers: Vec<Augment> = ["1007", "1318", "1009"].iter().map(|i| z.by_id(i).unwrap().clone()).collect();
    adv.offer(&offers, 3, "vi");
    assert_eq!(adv.pick("4")[0], "Chỉ chọn thẻ từ 1 đến 3.");
    assert_eq!(adv.pick("x")[0], "Số thẻ không hợp lệ.");
    let out = adv.pick("2");
    assert!(out[0].starts_with("Đã ghi nhận Nâng Cấp Zhonya"), "{out:?}");
    assert!(out.iter().any(|l| l.contains("cần Zhonya's Hourglass")), "{out:?}");
    assert!(adv.state.picks == ["1318"] && adv.state.pending.is_none());
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(adv.base.join(lc_aram::STATE_NAME)).unwrap()).unwrap();
    assert_eq!(saved["picks"], json!(["1318"])); // survives a restart
}

fn bgame(me_items: &[i64], enemy_items: &[&[i64]], me_champ: &str, level: i64, t: f64, enemies: &[&str]) -> GameSnapshot {
    let me = json!({"riotId": "Me#VN", "championName": me_champ, "team": "ORDER", "level": level,
                    "items": me_items.iter().map(|i| json!({"itemID": i})).collect::<Vec<_>>()});
    let mut players = vec![me];
    for i in 0..4 {
        players.push(json!({"riotId": format!("A{i}"), "championName": "Ezreal", "team": "ORDER", "items": []}));
    }
    for (i, c) in enemies.iter().enumerate() {
        let its: Vec<Value> =
            if enemy_items.is_empty() { Vec::new() } else { enemy_items[i % enemy_items.len()].iter().map(|x| json!({"itemID": x})).collect() };
        players.push(json!({"riotId": format!("E{i}"), "championName": c, "rawChampionName": format!("game_character_displayname_{c}"),
                            "team": "CHAOS", "items": its}));
    }
    snap(json!({"gameData": {"gameTime": t, "gameMode": "KIWI", "mapNumber": 12},
                "activePlayer": {"riotId": "Me#VN", "level": level}, "allPlayers": players}))
}

const FOES: &[&str] = &["Garen", "Darius", "Ashe", "Zed", "Annie"];

fn bp(dmg: &str, role: &str, ranged: bool, scaling: &str) -> Profile {
    Profile { dmg: dmg.into(), role: role.into(), ranged, scaling: [scaling.to_string()].into(), ..Default::default() }
}

#[test]
fn test_build_counters_enemy_items() {
    let (ap, adc, tank) = (bp("AP", "mage", true, "ability"), bp("AD", "marksman", true, "auto"), bp("tank", "tank", false, "ability"));
    let it = items();
    let bl = |g: &GameSnapshot, p: &Profile| mb::buy_list(g, &g.all_players[0], p, &[], &it);
    let g = bgame(&[], &[&[3075, 3143]], "Lux", 8, 600.0, FOES);
    assert_eq!(bl(&g, &adc)[0], (3036, "địch nhiều giáp".to_string()));
    let g = bgame(&[], &[&[3065], &[3065], &[], &[], &[]], "Lux", 8, 600.0, FOES);
    assert!(bl(&g, &ap).contains(&(3135, "địch nhiều kháng phép".to_string())));
    let healers = ["Soraka", "Aatrox", "Ashe", "Zed", "Annie"];
    let g = bgame(&[], &[&[3153]], "Lux", 8, 600.0, &healers);
    assert!(bl(&g, &ap).contains(&(3165, "địch hồi máu".to_string())));
    let g2 = bgame(&[3165], &[&[3153]], "Lux", 8, 600.0, &healers);
    assert!(bl(&g2, &ap).iter().all(|(i, _)| *i != 3165));
    let g = bgame(&[], &[&[3031], &[3031], &[3031], &[], &[]], "Lux", 8, 600.0, FOES);
    assert!(bl(&g, &ap).contains(&(3157, "địch nhiều sát thương vật lý".to_string())));
    assert!(bl(&g, &tank).contains(&(3143, "địch nhiều sát thương vật lý".to_string())));
    let g = bgame(&[], &[], "Lux", 8, 600.0, FOES);
    assert!(bl(&g, &ap).is_empty() && mb::buy_line(&[], &name).is_empty());
}

#[test]
fn test_build_augment_item_goes_first() {
    let it = items();
    let z = zh_db();
    let zh = z.by_id("1318").unwrap();
    let adc = bp("AD", "marksman", true, "auto");
    let g = bgame(&[], &[&[3031], &[3031], &[3031], &[], &[]], "Lux", 8, 600.0, FOES);
    let lst = mb::buy_list(&g, &g.all_players[0], &adc, &[zh], &it);
    assert_eq!(lst[0], (3157, "lõi Nâng Cấp Zhonya cần".to_string()), "{lst:?}");
    assert!(mb::buy_line(&lst, &name).starts_with("Nên mua: Zhonya's Hourglass vì lõi Nâng Cấp Zhonya cần"));
    let owned = bgame(&[3157], &[], "Lux", 8, 600.0, FOES);
    assert!(mb::buy_list(&owned, &owned.all_players[0], &bp("AP", "mage", true, "ability"), &[zh], &it).is_empty());
}

#[test]
fn test_build_boots_and_elixir() {
    let it = items();
    let (ap, adc, tank) = (bp("AP", "mage", true, "ability"), bp("AD", "marksman", true, "auto"), bp("tank", "tank", false, "ability"));
    let full = [3089, 4645, 3135, 3165, 3102];
    let mut v = full.to_vec();
    v.push(3020);
    let g = bgame(&v, &[], "Lux", 8, 600.0, FOES);
    assert!(mb::boots_tip(&g, &g.all_players[0], &it).starts_with("Đủ 5 món rồi: bán giày"));
    let g = bgame(&[3089, 4645, 3135, 3165, 3020], &[], "Lux", 8, 600.0, FOES);
    assert_eq!(mb::boots_tip(&g, &g.all_players[0], &it), "");
    let mut v = full.to_vec();
    v.push(3047);
    let g = bgame(&v, &[&[3031], &[3031], &[3031], &[], &[]], "Lux", 8, 600.0, FOES);
    assert_eq!(mb::boots_tip(&g, &g.all_players[0], &it), "");
    let empty = ChampMap::new();
    let g = bgame(&[], &[], "Lux", 8, 600.0, FOES);
    assert_eq!(mb::elixir_tip(&g, &g.all_players[0], &ap, &it, &empty, &name), "");
    let g = bgame(&[], &[], "Lux", 9, 600.0, FOES);
    assert!(mb::elixir_tip(&g, &g.all_players[0], &ap, &it, &empty, &name).contains("#2139"));
    assert!(mb::elixir_tip(&g, &g.all_players[0], &adc, &it, &empty, &name).contains("#2140"));
    assert!(mb::elixir_tip(&g, &g.all_players[0], &tank, &it, &empty, &name).contains("#2138"));
}

#[test]
fn test_advisor_build_tips_through_selector() {
    let mut adv = adv_build();
    let mut out = Vec::new();
    let t = 300.0;
    for k in 0..40 {
        let g = bgame(&[], &[&[3031], &[3031], &[3031], &[], &[]], "Lux", 9, t + k as f64 * 0.5, FOES);
        out.extend(adv.step_text(&g));
    }
    let builds: Vec<&String> = out.iter().filter(|l| l.starts_with("Nên mua") || l.starts_with("Cấp 9")).collect();
    assert!(builds.iter().any(|l| l.starts_with("Nên mua: Zhonya's Hourglass")), "{out:?}");
    assert!(builds.iter().any(|l| l.starts_with("Cấp 9: có 500 vàng")), "{out:?}");
    let uniq: std::collections::HashSet<&&String> = builds.iter().collect();
    assert!(builds.len() == 2 && uniq.len() == 2, "{builds:?}");
    use lc_aram::selector::KINDS;
    let base = |k: &str| KINDS.iter().find(|(n, _)| *n == k).unwrap().1 .1;
    assert!(base("mayhem_item") > base("mayhem_counter") && base("mayhem_counter") > base("mayhem_boots"));
}

#[test]
fn test_mayhem_modes_configurable() {
    let _ = lc_aram::mayhem_modes(); // freeze the process-wide set before touching the env
    let d = tmpdir("modes");
    let old = std::env::var(lc_aram::MODES_ENV).ok();
    std::env::remove_var(lc_aram::MODES_ENV);
    let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(lc_aram::load_mayhem_modes(&d), set(&["KIWI"]));
    std::fs::write(d.join(lc_aram::CONFIG_NAME), r#"{"mayhem_modes": ["KIWI", "aram_mayhem", "ARAM"]}"#).unwrap();
    assert_eq!(lc_aram::load_mayhem_modes(&d), set(&["KIWI", "ARAM_MAYHEM"]));
    std::env::set_var(lc_aram::MODES_ENV, "kiwi2");
    assert_eq!(lc_aram::load_mayhem_modes(&d), set(&["KIWI2"]));
    match old {
        Some(v) => std::env::set_var(lc_aram::MODES_ENV, v),
        None => std::env::remove_var(lc_aram::MODES_ENV),
    }
}

// ------------------------------------------------------------------------------------------------
// golden files (recorded from Python, inline OCR, clock = 1000 + gameTime)
// ------------------------------------------------------------------------------------------------

#[test]
fn aram_mayhem_golden() {
    let files = lc_core::golden::load_module(env!("CARGO_MANIFEST_DIR"), "aram_mayhem");
    assert!(!files.is_empty(), "no golden files in tests/golden/aram_mayhem");
    for (path, gf) in files {
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        if gf.setup.get("ocr_async") != Some(&Value::Bool(false)) {
            // tools/record_golden.py's recorder runs auto OCR on a thread (racy): only inline recordings are compared
            continue;
        }
        let clock = Arc::new(Mutex::new(1000.0));
        let names: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let n2 = names.clone();
        let mut adv = MayhemAdvisor::new(AdvisorOptions {
            builds: false,
            ..opts(tmpdir("golden"), Arc::new(move || Some(ocr_res(&n2.lock().unwrap()))), clock.clone(), false, false)
        });
        for (i, tick) in gf.ticks.iter().enumerate() {
            let rt = &raw["ticks"][i];
            *names.lock().unwrap() = rt["ocr_names"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
            let g = snap(tick.input.clone());
            *clock.lock().unwrap() = 1000.0 + g.game_time();
            let mut out = Vec::new();
            match tick.command.as_ref().and_then(|c| c.get("cmd")).and_then(Value::as_str) {
                Some("ocr") => {
                    let lv = adv.want_level();
                    out.extend(adv.read_screen(lv, false).unwrap_or_default());
                }
                Some("choose") => out.extend(adv.choose(tick.command.as_ref().unwrap()["which"].as_str().unwrap())),
                _ => {}
            }
            out.extend(adv.step_text(&g));
            lc_core::golden::assert_lines(&format!("{} tick {i}", gf.scenario), &tick.step, &out);
        }
        assert_eq!(json!(adv.state.picks), gf.final_["picks"], "{}", gf.scenario);
        assert_eq!(json!(adv.state.levels_done), gf.final_["levels_done"], "{}", gf.scenario);
    }
}
