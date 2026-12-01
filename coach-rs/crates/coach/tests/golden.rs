//! Golden comparison: replay `tests/golden/lol_coach/*.json` (recorded from Python by
//! `tools/record_golden.py`) through `SrCoach` and require identical `detect` and `step` lines.
//! Remove `#[ignore]` once `SrCoach` is ported; this is the acceptance test of lc-coach.

use lc_core::golden::{assert_lines, load_module};
use lc_core::GameSnapshot;
use std::collections::BTreeSet;

fn habits(setup: &serde_json::Value) -> BTreeSet<String> {
    setup.get("habits").and_then(|h| h.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// Python picks the macro lesson with unseeded `random.choice` (lol_coach.py line 981), so the
/// lesson text differs between runs; compare only that it is one of the listed lessons.
fn norm_lines(lines: &[String]) -> Vec<String> {
    const HEAD: &str = "Khái niệm macro: ";
    lines
        .iter()
        .map(|l| match l.strip_prefix(HEAD) {
            Some(rest)
                if lc_coach::tables::MACRO_LESSONS.contains(&rest) || lc_coach::tables::JUNGLE_MACRO_LESSONS.contains(&rest) =>
            {
                format!("{HEAD}<lesson>")
            }
            _ => l.clone(),
        })
        .collect()
}

#[test]
fn lol_coach_golden() {
    let files = load_module(env!("CARGO_MANIFEST_DIR"), "lol_coach");
    assert!(!files.is_empty(), "no golden files: run `python tools/record_golden.py` first");
    for (path, g) in files {
        let mut det = lc_coach::SrCoach::for_test(habits(&g.setup));
        let mut stp = lc_coach::SrCoach::for_test(habits(&g.setup));
        for (i, tick) in g.ticks.iter().enumerate() {
            if let Some(cmd) = &tick.command {
                let cmd: lc_core::Command = serde_json::from_value(cmd.clone()).unwrap();
                lc_core::Coach::command(&mut det, &cmd, None);
                lc_core::Coach::command(&mut stp, &cmd, None);
            }
            let snap = GameSnapshot::from_value(tick.input.clone()).unwrap();
            let ctx = format!("{} tick {i} t={}", path.display(), snap.game_time());
            assert_lines(&format!("{ctx} detect"), &norm_lines(&tick.detect), &norm_lines(&det.detect_text(&snap)));
            assert_lines(&format!("{ctx} step"), &norm_lines(&tick.step), &norm_lines(&stp.step_text(&snap)));
        }
        if let Some(s) = g.final_.get("summary").and_then(|s| s.as_str()) {
            assert_eq!(s, det.summary_text(), "{} summary", path.display());
        }
        if let Some(s) = g.final_.get("jungle_answer").and_then(|s| s.as_str()) {
            assert_eq!(s, det.jungle_answer(), "{} jungle_answer", path.display());
        }
    }
}
