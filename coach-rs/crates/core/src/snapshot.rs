//! Typed Live Client snapshot (`/liveclientdata/allgamedata`).
//!
//! Every field is `#[serde(default)]` because Python reads them all with `.get(key, default)`;
//! a missing key must behave like the Python default (0, "", False, []), never fail to parse.
//! Unknown keys are kept in `extra` maps so ARAM's `find_augment_fields` (aram_mayhem.py
//! line 1191, walks the raw JSON for anything "augment") still sees them; [`GameSnapshot::raw`]
//! keeps the whole document for the same reason and for golden recording.
//!
//! Field coverage = every key the Python code reads (grep of `.get("...")` in lol_coach.py,
//! aram_mayhem.py, tip_spans.py). Add fields here, not ad-hoc `raw` lookups, when porting.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GameSnapshot {
    pub game_data: GameData,
    pub active_player: ActivePlayer,
    pub all_players: Vec<Player>,
    pub events: Events,
    /// The untouched JSON document (not serialized back; set by [`GameSnapshot::from_value`]).
    #[serde(skip)]
    pub raw: Value,
}

impl GameSnapshot {
    /// Parse and keep the raw document. Python equivalent: `json.loads(resp.read())`.
    pub fn from_value(v: Value) -> crate::Result<Self> {
        let mut s: GameSnapshot = serde_json::from_value(v.clone())?;
        s.raw = v;
        Ok(s)
    }

    pub fn from_json(text: &str) -> crate::Result<Self> {
        Self::from_value(serde_json::from_str(text)?)
    }

    /// `data["gameData"]["gameTime"]` as f64 (Python: `float(data.get("gameData", {}).get("gameTime", 0.0))`).
    pub fn game_time(&self) -> f64 {
        self.game_data.game_time
    }

    /// The local player's row in `allPlayers`, matched by riotId or summonerName exactly like
    /// Python `Coach._step` (lol_coach.py lines 916-924): `riotId or summonerName` on both sides.
    pub fn me(&self) -> Option<&Player> {
        let id = self.active_player.id();
        if id.is_empty() {
            return None;
        }
        self.all_players.iter().find(|p| p.id() == id)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GameData {
    pub game_time: f64,
    /// "CLASSIC", "ARAM", "KIWI" (ARAM Mayhem), "PRACTICETOOL", ...
    pub game_mode: String,
    /// 11 = Summoner's Rift, 12 = Howling Abyss.
    pub map_number: i64,
    pub map_terrain: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ActivePlayer {
    pub riot_id: String,
    pub riot_id_game_name: String,
    pub summoner_name: String,
    pub current_gold: f64,
    pub level: i64,
    pub champion_stats: ChampionStats,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ActivePlayer {
    /// Python `active.get("riotId") or active.get("summonerName")`.
    pub fn id(&self) -> &str {
        if self.riot_id.is_empty() { &self.summoner_name } else { &self.riot_id }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChampionStats {
    pub current_health: f64,
    pub max_health: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Player {
    pub riot_id: String,
    pub riot_id_game_name: String,
    pub summoner_name: String,
    /// "ORDER" | "CHAOS".
    pub team: String,
    /// Display name as the API sends it ("Lee Sin", "Kha'Zix"); normalise with lc_coach helpers.
    pub champion_name: String,
    /// "TOP" | "JUNGLE" | "MIDDLE" | "BOTTOM" | "UTILITY" | "" (blank in some modes).
    pub position: String,
    pub level: i64,
    pub is_dead: bool,
    pub respawn_timer: f64,
    pub scores: Scores,
    /// `None` = key absent (Python `_item_counts` returns None then, line 418).
    pub items: Option<Vec<Item>>,
    pub summoner_spells: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Player {
    /// Python `p.get("riotId") or p.get("summonerName")`.
    pub fn id(&self) -> &str {
        if self.riot_id.is_empty() { &self.summoner_name } else { &self.riot_id }
    }

    /// `rawDisplayName` of both summoner spells (Python `_spell_keys` line 430, `_infer_pos` line 852).
    pub fn spell_raw_names(&self) -> Vec<&str> {
        self.summoner_spells
            .values()
            .filter_map(|s| s.get("rawDisplayName").and_then(Value::as_str))
            .collect()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Scores {
    pub kills: i64,
    pub deaths: i64,
    pub assists: i64,
    pub creep_score: i64,
    pub ward_score: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    #[serde(rename = "itemID")]
    pub item_id: i64,
    pub count: i64,
    pub price: i64,
    pub display_name: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SummonerSpell {
    pub display_name: String,
    pub raw_display_name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Events {
    #[serde(rename = "Events")]
    pub events: Vec<Event>,
}

/// One Live Client event. Names are PascalCase in the API.
/// `EventName` values used by Python: GameStart, MinionsSpawning, FirstBrick, TurretKilled,
/// InhibKilled, DragonKill, HeraldKill, BaronKill, HordeKill, ChampionKill (and legacy "Kill",
/// see `KILL_EVENTS` line 190), Multikill, Ace, FirstBlood.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Event {
    #[serde(rename = "EventID")]
    pub event_id: i64,
    pub event_name: String,
    pub event_time: f64,
    pub killer_name: String,
    pub victim_name: String,
    pub assisters: Vec<String>,
    pub dragon_type: String,
    pub turret_killed: String,
    pub inhib_killed: String,
    pub stolen: String,
    pub acing_team: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_python_test_payload() {
        // shape of run_self_test's `base` payload (lol_coach.py line 2050)
        let s = GameSnapshot::from_json(
            r#"{"gameData":{"gameTime":255.0},"activePlayer":{"riotId":"Me#VN2","currentGold":1350.0},
            "allPlayers":[{"riotId":"Me#VN2","team":"ORDER","championName":"Ahri","position":"MIDDLE",
            "isDead":false,"scores":{"kills":1,"deaths":0,"assists":0,"creepScore":22}}],
            "events":{"Events":[{"EventID":3,"EventName":"ChampionKill","EventTime":12.5,"Assisters":["A"]}]}}"#,
        )
        .unwrap();
        assert_eq!(s.game_time(), 255.0);
        assert_eq!(s.me().unwrap().champion_name, "Ahri");
        assert!(s.me().unwrap().items.is_none());
        assert_eq!(s.events.events[0].assisters, vec!["A".to_string()]);
        assert!(s.raw.get("gameData").is_some());
    }
}
