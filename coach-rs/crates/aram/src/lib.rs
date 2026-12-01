//! `lc-aram`: ARAM / ARAM Mayhem (gameMode "KIWI") augment advisor. Port of `aram_mayhem.py`,
//! `mayhem_store.py` and `mayhem_build.py` (behaviour of 2026-12-01).
//!
//! | Rust module | Python |
//! |---|---|
//! | [`text`]     | `aram_mayhem.fold`, `clean_desc`; `mayhem_store.nfc_key`, `fold_key`, `jaro_winkler`, `edit_distance`, `NameIndex` |
//! | [`augments`] | `RIOT_TAG_BITS`, `KEYWORDS`, `REQUIREMENTS`, `TAG_VI`, `REQ_VI`, `RARITY_VI`, `TAG_SHORT_VI`, `tag_augment`, `SAMPLE_AUGMENTS`, `sample_db`, `AugmentDB` |
//! | [`store`]    | `mayhem_store.MayhemStore` (CommunityDragon vi/en + ARAMKit, ETag, disk cache), tier math |
//! | [`profile`]  | `CHAMP_OVERRIDES`, `CLASS_DEFAULTS`, `SPELL_TRAITS`, `CHAMP_TIERS`, `champion_profile`, `profile_vi`, `ensure_champions`, `champion_spell_text` |
//! | [`score`]    | `COMBOS`, `DIMINISHING`, `ARCHETYPES`, `champ_weights`, `score_card`, `combo_hint`, `advise` |
//! | [`build`]    | `mayhem_build.py` (enemy real items -> buy list, boots, elixir) |
//! | [`selector`] | the part of `tip_selector.TipSelector` the advisor uses (mayhem_* kinds) |
//! | [`ocr`]      | `windows_ocr` (Windows.Media.Ocr through the `windows` crate, GDI capture of the card band only), `offers_from_ocr` |
//! | [`advisor`]  | `is_aram`, `is_mayhem`, `_me`, `find_augment_fields`, `api_picks`, `MayhemAdvisor` |
//!
//! OCR trigger rule (owner, aram_mayhem.py 102-113): OCR runs ONLY (a) on the overlay button
//! (`Command::Ocr` -> `MayhemAdvisor::read_screen`), or (b) in ARAM Mayhem (gameMode in
//! [`mayhem_modes`], default {"KIWI"}) when the player's level equals an [`AUG_LEVELS`] milestone not
//! read yet: a burst of at most [`AUTO_OCR_MAX_TRIES`] runs, >= [`AUTO_OCR_GAP_SEC`] apart, on a
//! low-priority worker thread, stopped when 3 cards are read, the player levels up / picks, or after
//! [`AUTO_OCR_WINDOW_SEC`]. Everything else (SR, classic ARAM, between milestones): zero OCR.

pub mod advisor;
pub mod augments;
pub mod build;
pub mod ocr;
pub mod profile;
pub mod score;
pub mod selector;
pub mod store;
pub mod text;

pub use advisor::{AdvisorOptions, MayhemAdvisor};
pub use augments::{Augment, AugmentDb};
pub use store::MayhemStore;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::OnceLock;

/// Python `ARAM_MAP` (71).
pub const ARAM_MAP: i64 = 12;
/// Python `ARAM_MODES` (98) before `|= MAYHEM_MODES`.
pub const ARAM_MODES: &[&str] = &["ARAM", "KIWI"];
/// Python `AUG_LEVELS` (101): levels at which an augment is offered.
pub const AUG_LEVELS: [i64; 4] = [3, 7, 11, 15];
/// Python `MODES_ENV` (78) / `CONFIG_NAME` (79).
pub const MODES_ENV: &str = "LOL_COACH_MAYHEM_MODES";
pub const CONFIG_NAME: &str = "config.json";
/// Python `AUTO_OCR_*` (109-112), `OCR_TIMEOUT_SEC` (113).
pub const AUTO_OCR_MAX_TRIES: u32 = 6;
pub const AUTO_OCR_GAP_SEC: f64 = 1.5;
pub const AUTO_OCR_WINDOW_SEC: f64 = 25.0;
pub const AUTO_OCR_MIN_CARDS: usize = 3;
pub const OCR_TIMEOUT_SEC: f64 = 10.0;
/// Python `TYPED_MATCH_MIN` (120), `BUILD_EVAL_SEC` (122), `PICK_MAX` (123), `SPEAK_LANG` (126).
pub const TYPED_MATCH_MIN: f64 = 0.80;
pub const BUILD_EVAL_SEC: f64 = 5.0;
pub const PICK_MAX: usize = 3;
pub const SPEAK_LANG: &str = "vi";
/// Python file names (65-66).
pub const AUG_DB_NAME: &str = "augments.json";
pub const TIER_NAME: &str = "tierlist.json";
pub const STATE_NAME: &str = "current_game.json";
pub const ADVICE_NAME: &str = "last_advice.txt";
pub const CDRAGON: &str = "https://raw.communitydragon.org/latest";
pub const DDRAGON: &str = "https://ddragon.leagueoflegends.com";

/// Python `_load_mayhem_modes(base)` (82): env `LOL_COACH_MAYHEM_MODES`, else `config.json`
/// `{"mayhem_modes": [...]}`, else {"KIWI"}; "ARAM" and "CLASSIC" are always removed.
pub fn load_mayhem_modes(base: &Path) -> BTreeSet<String> {
    let mut modes: BTreeSet<String> = ["KIWI".to_string()].into();
    let env = std::env::var(MODES_ENV).unwrap_or_default();
    if !env.trim().is_empty() {
        modes = env.split(',').map(|m| m.trim().to_uppercase()).filter(|m| !m.is_empty()).collect();
    } else if let Some(cfg) = read_json(&base.join(CONFIG_NAME)) {
        if let Some(extra) = cfg.get("mayhem_modes").and_then(|v| v.as_array()) {
            if !extra.is_empty() {
                modes = extra
                    .iter()
                    .map(|m| match m {
                        serde_json::Value::String(s) => s.trim().to_uppercase(),
                        other => other.to_string().trim().to_uppercase(),
                    })
                    .filter(|m| !m.is_empty())
                    .collect();
            }
        }
    }
    modes.remove("ARAM");
    modes.remove("CLASSIC");
    modes
}

/// Python module global `MAYHEM_MODES` (107), read once from `~/lol_coach_logs/mayhem`.
pub fn mayhem_modes() -> &'static BTreeSet<String> {
    static M: OnceLock<BTreeSet<String>> = OnceLock::new();
    M.get_or_init(|| load_mayhem_modes(&lc_core::paths::mayhem_dir()))
}

/// Python `is_aram(data)` (1276): map 12, or gameMode in ARAM_MODES | MAYHEM_MODES.
pub fn is_aram(snap: &lc_core::GameSnapshot) -> bool {
    let mode = snap.game_data.game_mode.to_uppercase();
    snap.game_data.map_number == ARAM_MAP || ARAM_MODES.contains(&mode.as_str()) || mayhem_modes().contains(&mode)
}

/// Python `is_mayhem(data)` (1285): ARAM Mayhem only (classic ARAM is false).
pub fn is_mayhem(snap: &lc_core::GameSnapshot) -> bool {
    is_aram(snap) && mayhem_modes().contains(&snap.game_data.game_mode.to_uppercase())
}

// ---------------------------------------------------------------------------------------------
// small shared helpers
// ---------------------------------------------------------------------------------------------

/// Python `_load_json` / `mayhem_store._read`: None on any error.
pub(crate) fn read_json(path: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Python `_save_json` (196): indent=1, UTF-8, atomic replace through `<name>.tmp`.
pub(crate) fn save_json_pretty<T: serde::Serialize>(path: &Path, obj: &T) -> std::io::Result<()> {
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    obj.serialize(&mut ser).map_err(std::io::Error::other)?;
    write_atomic(path, &out)
}

/// Python `mayhem_store._write` (265): compact separators, atomic replace.
pub(crate) fn save_json_compact<T: serde::Serialize>(path: &Path, obj: &T) -> std::io::Result<()> {
    let out = serde_json::to_vec(obj).map_err(std::io::Error::other)?;
    write_atomic(path, &out)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Python `round(x, n)` (correctly rounded, ties to even on the exact binary value).
pub(crate) fn py_round(x: f64, n: usize) -> f64 {
    format!("{x:.n$}").parse().unwrap_or(x)
}

/// Python `str(float)` / f"{x}": integral values keep ".0" (Rust Display drops it).
pub(crate) fn py_float(x: f64) -> String {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 1e16 {
        format!("{x:.1}")
    } else {
        format!("{x}")
    }
}

/// Python `str.capitalize()`.
pub(crate) fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c.flat_map(|x| x.to_lowercase())).collect(),
        None => String::new(),
    }
}

/// Python `_low_thread_priority()` (1291): THREAD_PRIORITY_LOWEST for the calling thread.
pub(crate) fn low_thread_priority() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
}

/// Spawn a named background thread at the lowest priority (Python daemon threads + `_low_priority_thread`).
pub(crate) fn spawn_low(name: &str, f: impl FnOnce() + Send + 'static) {
    let r = std::thread::Builder::new().name(name.to_string()).spawn(move || {
        low_thread_priority();
        f();
    });
    if let Err(e) = r {
        lc_log::log(&format!("[MAYHEM] không tạo được luồng {name}: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn py_helpers() {
        assert_eq!(py_round(0.25, 1), 0.2);
        assert_eq!(py_round(2.345, 1), 2.3);
        assert_eq!(py_float(3.0), "3.0");
        assert_eq!(py_float(-0.0), "-0.0");
        assert_eq!(py_float(2.5), "2.5");
        assert_eq!(capitalize("thẻ giữa"), "Thẻ giữa");
    }
}
