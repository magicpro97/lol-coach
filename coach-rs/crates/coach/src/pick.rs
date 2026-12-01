//! Simple out-of-game pick advice (used when the full draft coach is not running).
//! Python lol_coach.py `pick_advice` (679), `_draft_running` (697), `champ_select_tip` (703).
//! In the Rust binary `lc-draft` normally owns champ select; this is the fallback line.

use crate::consts::{is_healer, is_tank};
use lc_api::LcuClient;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Python `pick_advice(enemy_names)` (line 679): "Chọn tướng: ...; ...." or `None` if no names.
pub fn pick_advice(enemy_names: &[String]) -> Option<String> {
    let raw: Vec<&str> = enemy_names.iter().map(String::as_str).filter(|n| !n.is_empty()).collect();
    if raw.is_empty() {
        return None;
    }
    let tanks: Vec<&str> = raw.iter().copied().filter(|n| is_tank(n)).collect();
    let healers: Vec<&str> = raw.iter().copied().filter(|n| is_healer(n)).collect();
    let mut tips: Vec<String> = Vec::new();
    if tanks.len() >= 2 {
        tips.push("địch nhiều tank, ưu tiên sát thương theo phần trăm máu (Vayne, Fiora, Gwen)".into());
    }
    if !healers.is_empty() {
        let first: Vec<&str> = healers.iter().take(2).copied().collect();
        tips.push(format!("địch có hồi máu ({}), chọn tướng có Giảm hồi máu hoặc lên Giảm hồi máu sớm", first.join(", ")));
    }
    // Python counts `enemy_names` here (empty strings included), not the filtered list
    if enemy_names.len() >= 4 && tanks.is_empty() {
        tips.push("địch toàn tướng mỏng, chọn sát thủ hoặc tướng dồn sát thương nhanh".into());
    }
    if tips.is_empty() {
        tips.push("chưa lộ rõ đội hình, giữ tướng tủ thay vì pick lạ".into());
    }
    Some(format!("Chọn tướng: {}.", tips.join("; ")))
}

/// Python module global `_CHAMP_NAMES` (line 449): championId -> name, filled once.
static CHAMP_NAMES: OnceLock<Mutex<HashMap<i64, String>>> = OnceLock::new();

/// Python `champ_select_tip()` (line 703): read `/lol-champ-select/v1/session` theirTeam,
/// map championId via `/lol-game-data/assets/v1/champion-summary.json` (cached once, retried
/// while empty like Python). Lockfile discovery is the caller's job (`LcuClient::discover`).
pub fn champ_select_tip(lcu: &LcuClient) -> Option<String> {
    let session = lcu.get("/lol-champ-select/v1/session")?;
    let session = session.as_object()?;
    let cache = CHAMP_NAMES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut names_map = cache.lock().ok()?;
    if names_map.is_empty() {
        if let Some(serde_json::Value::Array(summary)) = lcu.get("/lol-game-data/assets/v1/champion-summary.json") {
            for c in &summary {
                // Python: isinstance(c.get("id"), int) and c.get("name") truthy
                let id = c.get("id").and_then(|v| v.as_i64());
                let name = c.get("name").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
                if let (Some(id), Some(name)) = (id, name) {
                    names_map.insert(id, name.to_string());
                }
            }
        }
    }
    let names: Vec<String> = session
        .get("theirTeam")
        .and_then(|v| v.as_array())
        .map(|team| {
            team.iter()
                .map(|c| c.get("championId").and_then(|v| v.as_i64()).unwrap_or(0))
                .filter_map(|id| names_map.get(&id).cloned())
                .filter(|n| !n.is_empty())
                .collect()
        })
        .unwrap_or_default();
    pick_advice(&names)
}
