//! `lc-draft`: champion-select coach. Port of `draft_coach.py` (1728 lines).
//!
//! | Rust module | Python (draft_coach.py) |
//! |---|---|
//! | [`tables`]   | `ROLES`/`ROLE_VI` 70-71, timing consts 72-74, `_ROLE_TABLE` 95 -> `DEFAULT_ROLES` 115, `_COUNTER_TABLE` 123 -> `COUNTERS` 227, `_COMBO_TABLE` 237 -> `COMBOS` 301, trait sets 313-345 (KNOCKUP, ENGAGE, AOE, PEEL, HYPERCARRY, TANK_KILLERS, HEALERS, BURST, DISENGAGE, DIVE, POKE, TANKS, AD/AP_OVERRIDE), `META_TIERS_DEFAULT` 349, `TIER_BONUS` 366, `load_meta_tiers` 369, `load_matchups` 390, `patch_note` 413 |
//! | [`champ`]    | `Champ` 446 (ranged/frontline/is_ap), mechanic regexes 437-443, `_champ_from_ddragon` 475, `ChampDB` 577 |
//! | [`session`]  | `Member` 814, `Draft` 823, `_pos` 840, `parse_session` 846, `infer_roles` 907, fixtures `fx_session`/`act` 1652-1669 |
//! | [`analyzer`] | `Suggestion` 936, `_TIP_KEYWORDS` 943, `best_enemytip` 954, `Analysis` 979, `Analyzer` 995-1319, `_clean` 1326, `counter_text` 1330, `synergy_text` 1348, `gaps_text` 1357, `render_full` 1363 |
//! | [`coach`]    | `DraftCoach` 1418-1544 (debounce/cooldown/feed), `_read_state` 1555, `run_loop` 1582, `ensure_started` 1610, `once` 1621, `demo` 1671 |
//!
//! Champion data comes from `lc_ddragon::champions` (vi_VN names), LCU from `lc_api::LcuClient`
//! (GET only: this crate has no other way to reach the client). LCU discovery (`_parse_cmdline`,
//! `discover_credentials`, `LOCKFILE_CANDIDATES`) lives in `lc_api::lcu`.
//! Optional knowledge-base boost from `lc_knowledge::counters_for` (INTEGRATION_draft_search.txt):
//! not applied in Python yet, so it stays off here too (golden outputs must match).
//! Runs only in champ select, on its own low-priority thread; never touches the in-game poll loop.

pub mod analyzer;
pub mod champ;
pub mod coach;
pub mod session;
pub mod tables;

pub use analyzer::{Analysis, Analyzer, Suggestion};
pub use champ::{Champ, ChampDb};
pub use coach::DraftCoach;
pub use session::{Draft, Member};
