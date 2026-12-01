//! `lc-coach`: Summoner's Rift in-game coach. Port of `lol_coach.py` (2778 lines) + `tip_selector.py`.
//!
//! Module map (Python line ranges refer to lol_coach.py as of 2026-11-30; another worker is
//! editing it (score-based TipSelector), so re-diff before porting each block):
//!
//! | Rust module | Python |
//! |---|---|
//! | [`consts`]   | constants lines 37-202, 369-395, 407, 439-440 (timers, thresholds, lane/camp names) |
//! | [`tables`]   | tip text tables: MACRO_LESSONS 45, JUNGLE_MACRO_LESSONS 56, JUNGLE_META 119, JG_STYLE_TIPS 162, JG_CLEAR_TIPS 169, DEATH_ADVICE 180, CHAMP_SELF_TIPS 256, CHAMP_ENEMY_TIPS 273, JUNGLE_SELF_TIPS 293, SUP_* 310-407 |
//! | [`jungle`]   | `predict_path` 514, `where_at` 545, `route_text` 552, `EnemyJungle` 558-676, `_map_side` 504, `_jg_meta` 509 |
//! | [`support`]  | `sup_vis_target` 410, `_sup_class` 414, `sup_build_text` 401, `_or_items` 397, `_item_counts` 418, `_spell_keys` 430 + the `if is_support:` block of `_step` (1322-1451) |
//! | [`selector`] | `tip_selector.py` (TipSelector, PHASES, PHASE_WEIGHTS, KINDS, RULES, classify) |
//! | [`coach`]    | `Coach` 755-2025 (`detect`, `_catch_up`, `_step`, `_gank_call`, `summarize`, ...) |
//! | [`history`]  | `load_bad_habits` 725, `save_report` 2027, `Coach.summarize` 1931 |
//! | [`pick`]     | `pick_advice` 679, `champ_select_tip` 703 (LCU, out of game) |
//!
//! Performance contract: `SrCoach::step` is pure CPU on one snapshot, O(players + events), no I/O:
//! the `enemy_jungler.txt` status line goes to one background writer thread (blocking channel).
//! Measured by `tests/python_selftests.rs::step_is_fast` (~0.03 ms/poll release, 30-min game).

pub mod coach;
pub mod consts;
pub mod history;
pub mod jungle;
pub mod pick;
pub mod selector;
pub mod support;
pub mod tables;

pub use coach::SrCoach;
pub use selector::TipSelector;

/// Python `mode_supported(data)` (line 498): `gameMode in SUPPORTED_MODES` ({"CLASSIC",
/// "PRACTICETOOL"}) and map 11 (or unknown map). ARAM/other modes -> coach stays silent.
/// Missing fields (mocks, old clients) count as Summoner's Rift, like Python `or "CLASSIC"` / `or SR_MAP`.
pub fn mode_supported(snap: &lc_core::GameSnapshot) -> bool {
    let gd = &snap.game_data;
    let mode = if gd.game_mode.is_empty() { "CLASSIC" } else { gd.game_mode.as_str() };
    let map = if gd.map_number == 0 { consts::SR_MAP } else { gd.map_number };
    consts::SUPPORTED_MODES.contains(&mode) && map == consts::SR_MAP
}

/// Python `_norm(name)` (line 462): normalise "Lee Sin" / "Kha'Zix" / "LeeSin" to one key.
pub fn norm(name: &str) -> String {
    tables::norm(name)
}

/// Python `_mmss(sec)` (line 489): "m:ss" with Python `int()` + floor-division semantics.
pub fn mmss(sec: f64) -> String {
    let s = sec as i64; // int() truncates toward zero
    format!("{}:{:02}", s.div_euclid(60), s.rem_euclid(60))
}
