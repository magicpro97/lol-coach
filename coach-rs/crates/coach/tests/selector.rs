//! TipSelector tests: port of test_tip_selector.py (all selector-only tests) + the golden replay
//! of tests/golden/tip_selector/*.json (recorded by tools/record_golden.py from tip_selector.py).
//! The two Coach integration tests of test_tip_selector.py
//! (`test_coach_step_speaks_one_line_and_selector_suite`, `test_attach_mid_game_still_says_only_connect_line`)
//! need `SrCoach` and belong to python_selftests.rs / golden.rs.

use lc_core::golden::{assert_lines, load_module};
use lc_coach::selector::{self as ts, classify, phase_of, TipSelector};
use std::collections::HashMap;

fn v(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|s| s.to_string()).collect()
}

fn none() -> HashMap<String, String> {
    HashMap::new()
}

fn sel(s: &mut TipSelector, lines: &[&str], t: f64) -> Vec<String> {
    s.select(&v(lines), t, &none())
}

#[test]
fn tip_selector_golden() {
    let files = load_module(env!("CARGO_MANIFEST_DIR"), "tip_selector");
    assert!(!files.is_empty(), "no golden files: run `python coach-rs/tools/record_golden.py tip_selector`");
    for (path, g) in files {
        let mut sel = TipSelector::new();
        for (i, tick) in g.ticks.iter().enumerate() {
            let t = tick.input["t"].as_f64().unwrap();
            let tips: Vec<String> = serde_json::from_value(tick.input["tips"].clone()).unwrap();
            let kinds: HashMap<String, String> = serde_json::from_value(tick.input["kinds"].clone()).unwrap_or_default();
            assert_lines(&format!("{} tick {i}", path.display()), &tick.step, &sel.select(&tips, t, &kinds));
        }
    }
}

#[test]
fn phase_boundaries() {
    assert_eq!(phase_of(0.0), "early_laning");
    assert_eq!(phase_of(479.0), "early_laning");
    assert_eq!(phase_of(480.0), "mid_laning");
    assert_eq!(phase_of(840.0), "mid_game");
    assert_eq!(phase_of(1500.0), "late_game");
}

#[test]
fn classify_known_lines() {
    assert_eq!(classify("Còn 45 giây ra Rồng. Đẩy lính và cắm mắt sông."), "objective_timer");
    assert_eq!(classify("Mở màn: cắm mắt bụi sông để dò hướng rừng địch."), "phase");
    assert_eq!(classify("Rừng địch Lee Sin vừa gank đường trên."), "jungle_track");
    assert_eq!(classify("Đang ôm 2100 vàng chưa tiêu."), "gold");
    assert_eq!(classify("Nhìn bản đồ nhỏ một lượt."), "map");
    assert_eq!(classify("xyz"), ts::DEFAULT_KIND);
}

#[test]
fn highest_score_wins_and_one_per_turn() {
    let mut s = TipSelector::new();
    let out = sel(&mut s, &["CS đang 4.0 mỗi phút. Tập trung last hit.", "Còn 45 giây ra Rồng."], 300.0);
    assert_eq!(out, v(&["Còn 45 giây ra Rồng."]));
    // second line waits for the turn gap
    assert!(sel(&mut s, &[], 301.0).is_empty());
    assert_eq!(sel(&mut s, &[], 300.0 + ts::TURN_GAP), v(&["CS đang 4.0 mỗi phút. Tập trung last hit."]));
}

#[test]
fn phase_weight_changes_ranking() {
    let s = TipSelector::new();
    // wave (cs) gains on vision early, vision gains on wave late
    let (early_cs, early_vis) = (s.score("cs", 100.0), s.score("vision", 100.0));
    let (late_cs, late_vis) = (s.score("cs", 1600.0), s.score("vision", 1600.0));
    assert!(early_cs / early_vis > late_cs / late_vis);
    assert!(s.score("objective_timer", 1000.0) > s.score("objective_timer", 100.0));
}

#[test]
fn urgent_line_cuts_turn_gap_but_not_too_close() {
    let mut s = TipSelector::new();
    assert!(!sel(&mut s, &["Đang có 1400 vàng. Tìm góc đẩy lính rồi biến về."], 600.0).is_empty());
    let line = "Thua giao tranh 1-3: lùi về.";
    let kinds: HashMap<String, String> = [(line.to_string(), "teamfight".to_string())].into();
    assert!(s.select(&v(&[line]), 600.5, &kinds).is_empty());
    assert_eq!(sel(&mut s, &[], 600.0 + ts::URGENT_GAP), v(&[line]));
}

#[test]
fn no_same_text_within_repeat_window() {
    let mut s = TipSelector::new();
    let line = "Nhìn bản đồ nhỏ một lượt.";
    assert_eq!(sel(&mut s, &[line], 100.0), v(&[line]));
    assert!(sel(&mut s, &[line], 200.0).is_empty());
    assert_eq!(sel(&mut s, &[line], 100.0 + ts::REPEAT_SEC + 1.0), v(&[line]));
}

#[test]
fn no_same_kind_within_kind_window() {
    let mut s = TipSelector::new();
    assert!(!sel(&mut s, &["Điểm tầm nhìn đang thấp (3). Nhớ cắm mắt."], 600.0).is_empty());
    // another vision reminder with different text: blocked for REPEAT_SEC (vision kind window)
    assert!(sel(&mut s, &["Điểm tầm nhìn đứng yên hơn 2 phút: dùng phụ kiện mắt."], 700.0).is_empty());
    assert!(!sel(&mut s, &["Điểm tầm nhìn đứng yên hơn 2 phút: dùng phụ kiện mắt."], 901.0).is_empty());
}

#[test]
fn event_kinds_not_blocked_by_kind_window() {
    let mut s = TipSelector::new();
    assert!(!sel(&mut s, &["Rừng địch Zac vừa gank đường trên."], 500.0).is_empty());
    assert_eq!(sel(&mut s, &["Rừng địch Zac vừa gank đường dưới."], 520.0), v(&["Rừng địch Zac vừa gank đường dưới."]));
}

#[test]
fn history_keeps_last_20() {
    let mut s = TipSelector::with_config(ts::HISTORY_MAX, ts::REPEAT_SEC, 0.0, HashMap::new());
    for i in 0..25 {
        assert!(!s.select(&[format!("Mẹo số {i}.")], i as f64, &none()).is_empty());
    }
    assert_eq!(s.history().len(), ts::HISTORY_MAX);
    assert_eq!(s.history()[0].0, "Mẹo số 5.");
}

#[test]
fn configurable_windows() {
    let mut s = TipSelector::with_config(ts::HISTORY_MAX, 10.0, 0.0, HashMap::new());
    let line = "Nhìn bản đồ nhỏ một lượt.";
    assert!(!sel(&mut s, &[line], 0.0).is_empty());
    assert!(sel(&mut s, &[line], 5.0).is_empty());
    assert_eq!(sel(&mut s, &[line], 11.0), v(&[line]));
}

#[test]
fn pending_lines_expire() {
    let mut s = TipSelector::new();
    assert!(!sel(&mut s, &["Mẹo A."], 100.0).is_empty());
    assert!(sel(&mut s, &["Còn 45 giây ra Rồng."], 101.0).is_empty()); // waits for the turn gap
    // the timer's ttl (6 s) passes before the next turn: never read late
    assert!(sel(&mut s, &[], 108.0).is_empty());
    assert_eq!(s.pending_len(), 0);
}

#[test]
fn same_category_loses_rank() {
    let mut s = TipSelector::new();
    s.last_category = Some("wave".into());
    assert!(s.score("cs", 600.0) < TipSelector::new().score("cs", 600.0));
}

#[test]
fn one_line_per_turn_and_urgent_gap() {
    // death (95 x mental 1.0) is urgent: allowed 1.5 s after the previous line, not 1.0 s
    let mut s = TipSelector::new();
    assert_eq!(sel(&mut s, &["Mẹo A.", "Mẹo B."], 50.0).len(), 1);
    let d = "Chết 2 mạng, chơi chậm lại";
    assert!(sel(&mut s, &[d], 51.0).is_empty());
    assert_eq!(sel(&mut s, &[], 51.5), v(&[d]));
}

#[test]
fn anti_repeat_and_expiry() {
    let mut s = TipSelector::new();
    // gold kind window 60 s: a different gold line inside it is dropped, not queued
    assert!(!sel(&mut s, &["Đang có 1400 vàng."], 300.0).is_empty());
    assert!(sel(&mut s, &["Đang có 1500 vàng."], 330.0).is_empty());
    assert_eq!(s.pending_len(), 0);
    assert_eq!(sel(&mut s, &["Đang có 1600 vàng."], 361.0), v(&["Đang có 1600 vàng."]));
    // unknown kind falls back to DEFAULT_KIND's row; explicit override via with_config
    let mut kinds = HashMap::new();
    kinds.insert("custom".to_string(), ts::KindMeta::new("macro", 99.0, 0.0, 1.0));
    let s2 = TipSelector::with_config(ts::HISTORY_MAX, ts::REPEAT_SEC, ts::TURN_GAP, kinds);
    assert_eq!(s2.meta("nope"), s2.meta(ts::DEFAULT_KIND));
    assert_eq!(s2.meta("custom").base, 99.0);
}
