//! `lc-ddragon`: Riot Data Dragon, Vietnamese (vi_VN) only for anything spoken or shown.
//!
//! - [`items`]: item ID -> Vietnamese name (Python `item_names.py`, 113 lines).
//! - [`champions`]: championFull cache en_US + vi_VN (Python `draft_coach.ChampDB.load`,
//!   `_load_ddragon_cache`, `_download_ddragon`, lines 577-707; `aram_mayhem.ensure_champions`
//!   line 531 and `champion_spell_text` line 546 read the same data).
//! - [`spans`]: highlight spans for the overlay (Python `tip_spans.py`, 118 lines).
//!
//! Caches live where Python put them (`lc_core::paths::items_dir`, `draft_dir`) so both
//! implementations share one download during the migration. Network only at start-up / first
//! use, never inside the 0.5 s poll loop.

pub mod champions;
pub mod items;
pub mod spans;

use std::path::Path;
use std::time::Duration;

/// Python `item_names.DDRAGON` (line 20) / `draft_coach._download_ddragon` base URL.
pub const DDRAGON: &str = "https://ddragon.leagueoflegends.com";

/// `https://ddragon.leagueoflegends.com/api/versions.json`, first entry. Python `item_names._load`
/// (line 57) and `draft_coach._download_ddragon` (line 688). Offline -> `None`.
pub fn latest_version(base_url: &str) -> Option<String> {
    latest_version_result(base_url).ok()
}

/// Same as [`latest_version`] but keeps the error text for the log line.
pub(crate) fn latest_version_result(base_url: &str) -> Result<String, String> {
    let body = http_get_text(&format!("{}/api/versions.json", base_url.trim_end_matches('/')), 8)?;
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    v.get(0)
        .and_then(|x| x.as_str())
        .map(str::to_string)
        .ok_or_else(|| "versions.json rỗng".to_string())
}

/// Sort key for cached files `..._<ver>_...json`: numeric tuple of the version.
/// Python `item_names._ver_key` (line 48) and `draft_coach._ver_key` (line 655): first
/// `_<a>.<b>.<c>` in the name, `[0, 0, 0]` when absent.
pub fn ver_key(file_name: &str) -> Vec<u32> {
    let b = file_name.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'_' {
            if let Some(v) = parse_triplet(&file_name[i + 1..]) {
                return v;
            }
        }
        i += 1;
    }
    vec![0, 0, 0]
}

/// `"16.23.1..."` -> `[16, 23, 1]` (prefix must be `\d+\.\d+\.\d+`).
fn parse_triplet(s: &str) -> Option<Vec<u32>> {
    let mut out = Vec::with_capacity(3);
    let mut rest = s;
    for n in 0..3 {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        out.push(rest[..digits].parse().ok()?);
        rest = &rest[digits..];
        if n < 2 {
            rest = rest.strip_prefix('.')?;
        }
    }
    Some(out)
}

/// Version string "16.23.1" -> comparable key.
pub(crate) fn version_key(ver: &str) -> Vec<u32> {
    ver_key(&format!("_{ver}"))
}

/// Blocking GET returning the body as text. Only called at start-up / champ select.
pub(crate) fn http_get_text(url: &str, timeout_secs: u64) -> Result<String, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .connect_timeout(Duration::from_secs(timeout_secs.min(5)))
        .user_agent("lol-coach/1")
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client.get(url).send().map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.text().map_err(|e| e.to_string())
}

/// Write via a temp file + rename so a concurrent reader (Python during the migration) never
/// sees half a file. Errors are returned, callers log them.
pub(crate) fn write_atomic(path: &Path, data: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ver_key_parses_cache_names() {
        assert_eq!(ver_key("ddragon_item_16.23.1_vi_VN.json"), vec![16, 23, 1]);
        assert_eq!(ver_key("ddragon_championFull_16.9.1.json"), vec![16, 9, 1]);
        assert_eq!(ver_key("ddragon_championFull_16.9.1_vi_VN.json"), vec![16, 9, 1]);
        assert_eq!(ver_key("champion_summary.json"), vec![0, 0, 0]);
        assert!(ver_key("x_16.23.1.json") > ver_key("x_16.9.1.json"));
        assert_eq!(version_key("16.23.1"), vec![16, 23, 1]);
    }

    #[test]
    fn latest_version_offline_is_none() {
        assert_eq!(latest_version("http://127.0.0.1:9"), None);
    }
}
