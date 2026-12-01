//! On-disk locations, identical to Python so caches/logs are shared during the migration.

use std::path::PathBuf;

/// `~/lol_coach_logs` (Python `lol_coach.LOG_DIR`, line 38).
pub fn log_dir() -> PathBuf {
    home().join("lol_coach_logs")
}

/// `~/lol_coach_logs/items` (Python `item_names.CACHE_DIR`, line 21): `ddragon_item_<ver>_vi_VN.json`.
pub fn items_dir() -> PathBuf {
    log_dir().join("items")
}

/// `~/lol_coach_logs/draft` (Python `draft_coach.DRAFT_DIR`, line 69; also `tip_spans.CHAMP_DIR`).
pub fn draft_dir() -> PathBuf {
    log_dir().join("draft")
}

/// `~/lol_coach_logs/mayhem` (Python `aram_mayhem.MAYHEM_DIR`, line 52).
pub fn mayhem_dir() -> PathBuf {
    log_dir().join("mayhem")
}

/// `%LOCALAPPDATA%\lol-coach\tts-cache` (overlay-rs `tts::Cache::new`).
pub fn tts_cache_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("AppData").join("Local"))
        .join("lol-coach")
        .join("tts-cache")
}

/// `~/lol_coach_logs/enemy_jungler.txt` (Python `Coach._write_ejg`, line 1814).
pub fn enemy_jungler_file() -> PathBuf {
    log_dir().join("enemy_jungler.txt")
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}
