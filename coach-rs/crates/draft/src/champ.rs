//! Draft view of a champion. Python `class Champ` (draft_coach.py line 446) +
//! `_champ_from_ddragon` (475), the mechanic regexes `_HARD_CC`, `_MOBILITY`, `_HEAL`, `_SHIELD`,
//! `_EXECUTE`, `_TAG_RE` (437-443, run on the en_US spell text) and `ChampDB` (577).
//! Champion data itself comes from `lc_ddragon::champions` (cache, download, mini table).

use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use lc_api::LcuClient;
use lc_ddragon::champions::{self as dd, norm, ChampionData, Champions};
use regex::Regex;

use crate::tables::{AD_OVERRIDE, AP_OVERRIDE, DEFAULT_ROLES, TANKS};

static HARD_CC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(stun|root|knock|airborne|charm|fear|flee|taunt|suppress|sleep|polymorph|pull|immobiliz|snare|silence|berserk|drowsy)",
    )
    .expect("_HARD_CC")
});
static MOBILITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(dash|blink|leap|lunge|teleport|jump|vault|charges? forward)").expect("_MOBILITY"));
static HEAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(heal|restores? .{0,20}health|omnivamp|life steal|lifesteal)").expect("_HEAL"));
static SHIELD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bshield").expect("_SHIELD"));
static EXECUTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(execute|missing health)").expect("_EXECUTE"));
static TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").expect("_TAG_RE"));

/// Python `Champ` (446). Field names follow Python (`hardcc` and `mobility` are counts).
#[derive(Debug, Clone)]
pub struct Champ {
    /// `norm`-ed key ("leesin").
    pub key: String,
    /// LCU championId (0 = unknown).
    pub cid: i64,
    /// Display name (vi_VN when available).
    pub name: String,
    pub tags: Vec<String>,
    /// Basic attack range.
    pub range: i64,
    /// info.magic > info.attack.
    pub ap: bool,
    /// Number of spells whose text matches `_HARD_CC`.
    pub hardcc: i64,
    /// Number of spells whose text matches `_MOBILITY`.
    pub mobility: i64,
    pub heal: bool,
    pub shield: bool,
    pub execute: bool,
    /// info.defense (default 5).
    pub defense: i64,
    /// Longest range of Q/W/E.
    pub max_range: i64,
    /// Mean cooldown of Q/W/E, 1 decimal.
    pub avg_cd: f64,
    /// Riot's tips (vi_VN in production; see [`Champ::from_ddragon`]).
    pub enemytips: Vec<String>,
    pub allytips: Vec<String>,
}

impl Champ {
    /// Python `Champ(key, cid, name, tags)` with every other field at its default.
    pub fn new(key: &str, cid: i64, name: &str, tags: Vec<String>) -> Champ {
        Champ {
            key: key.to_string(),
            cid,
            name: name.to_string(),
            tags,
            range: 0,
            ap: false,
            hardcc: 0,
            mobility: 0,
            heal: false,
            shield: false,
            execute: false,
            defense: 5,
            max_range: 0,
            avg_cd: 0.0,
            enemytips: Vec::new(),
            allytips: Vec::new(),
        }
    }

    /// Python `_champ_from_ddragon(v, vi)` (475) over lc-ddragon's parsed data. Rows of the
    /// embedded mini table carry hardcc/mobility/heal directly (Python `_mini_champs`, 568).
    ///
    /// Deviation: tips are vi_VN only (Python fell back to the en_US tips when vi_VN had none);
    /// they are spoken, and speech is Vietnamese only.
    pub fn from_ddragon(c: &ChampionData) -> Champ {
        let mut ch = Champ::new(&norm(&c.id), c.key, &c.name_vi, c.tags.clone());
        ch.range = c.attack_range as i64;
        ch.ap = c.info[2] > c.info[0];
        ch.defense = c.info[1];
        if let Some(m) = c.mini {
            ch.hardcc = m.hardcc;
            ch.mobility = m.mobility;
            ch.heal = m.heal;
            return ch;
        }
        let texts: Vec<String> =
            c.spells_en.iter().map(|s| TAG_RE.replace_all(&format!("{} {}", s.description, s.tooltip), " ").into_owned()).collect();
        let passive = TAG_RE.replace_all(&c.passive_en, " ").into_owned();
        ch.hardcc = texts.iter().filter(|t| HARD_CC.is_match(t)).count() as i64;
        ch.mobility = texts.iter().filter(|t| MOBILITY.is_match(t)).count() as i64;
        let alltext = format!("{} {}", texts.join(" "), passive);
        ch.heal = HEAL.is_match(&alltext);
        ch.shield = SHIELD.is_match(&alltext);
        ch.execute = EXECUTE.is_match(&alltext);
        let (mut ranges, mut cds) = (Vec::new(), Vec::new());
        for s in c.spells_en.iter().take(3) {
            let r: Vec<f64> = s.range.iter().copied().filter(|x| *x < 25000.0).collect();
            if !r.is_empty() {
                ranges.push(r.iter().copied().fold(f64::MIN, f64::max));
            }
            if !s.cooldown.is_empty() {
                cds.push(s.cooldown.iter().sum::<f64>() / s.cooldown.len() as f64);
            }
        }
        ch.max_range = if ranges.is_empty() { 0 } else { ranges.iter().copied().fold(f64::MIN, f64::max) as i64 };
        ch.avg_cd = if cds.is_empty() { 0.0 } else { py_round1(cds.iter().sum::<f64>() / cds.len() as f64) };
        ch.enemytips = c.enemytips_vi.clone();
        ch.allytips = c.allytips_vi.clone();
        ch
    }

    /// Python `_champ_from_ddragon(v, vi)` on raw championFull JSON, verbatim including the
    /// en_US tip fallback (used by fixtures/tests; production goes through [`ChampDb::load`]).
    pub fn from_ddragon_json(v: &serde_json::Value, vi: Option<&serde_json::Value>) -> Champ {
        let mut ch = Champ::from_ddragon(&dd::champion_from_ddragon(v, vi));
        let tips = |k: &str| -> Vec<String> {
            let list = |x: Option<&serde_json::Value>| -> Vec<String> {
                x.and_then(|x| x.get(k))
                    .and_then(|a| a.as_array())
                    .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_string)).collect())
                    .unwrap_or_default()
            };
            let first = list(Some(vi.unwrap_or(v)));
            if first.is_empty() {
                list(Some(v))
            } else {
                first
            }
        };
        ch.enemytips = tips("enemytips");
        ch.allytips = tips("allytips");
        ch
    }

    /// Python `Champ.ranged` (461).
    pub fn ranged(&self) -> bool {
        if self.range != 0 {
            self.range >= 300
        } else {
            self.tags.iter().any(|t| t == "Marksman" || t == "Mage")
        }
    }

    /// Python `Champ.frontline` (465).
    pub fn frontline(&self) -> bool {
        TANKS.contains(&self.key)
            || self.tags.first().is_some_and(|t| t == "Tank")
            || (self.tags.iter().any(|t| t == "Fighter") && self.defense >= 7)
    }

    /// Python `Champ.is_ap` (469), honours AD_OVERRIDE / AP_OVERRIDE.
    pub fn is_ap(&self) -> bool {
        if AD_OVERRIDE.contains(&self.key) {
            return false;
        }
        AP_OVERRIDE.contains(&self.key) || self.ap
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t == tag)
    }
}

/// Python `round(x, 1)` (round half to even on the decimal value; close enough for cooldowns).
fn py_round1(x: f64) -> f64 {
    (x * 10.0).round_ties_even() / 10.0
}

/// Python `ChampDB` (577).
#[derive(Debug, Default, Clone)]
pub struct ChampDb {
    /// norm key -> champion.
    pub champs: HashMap<String, Champ>,
    pub source: String,
    by_id: HashMap<i64, String>,
    by_name: HashMap<String, String>,
}

impl ChampDb {
    /// Python `ChampDB.__init__(champs, source)`.
    pub fn new(champs: HashMap<String, Champ>, source: &str) -> ChampDb {
        let by_id = champs.values().filter(|c| c.cid != 0).map(|c| (c.cid, c.key.clone())).collect();
        let by_name = champs.values().map(|c| (norm(&c.name), c.key.clone())).collect();
        ChampDb { champs, source: source.to_string(), by_id, by_name }
    }

    fn from_champions(c: &Champions) -> ChampDb {
        let champs = c.by_id.iter().map(|(k, v)| (k.clone(), Champ { key: k.clone(), ..Champ::from_ddragon(v) })).collect();
        ChampDb::new(champs, &c.source)
    }

    /// Python `ChampDB.get(str)` (584): by norm key, then by norm display name.
    pub fn get(&self, name: &str) -> Option<&Champ> {
        let k = norm(name);
        self.champs.get(&k).or_else(|| self.by_name.get(&k).and_then(|key| self.champs.get(key)))
    }

    /// Python `ChampDB.get(int)` (584): by LCU championId.
    pub fn get_id(&self, cid: i64) -> Option<&Champ> {
        self.by_id.get(&cid).and_then(|k| self.champs.get(k))
    }

    /// Python `ChampDB.name(key)` (590).
    pub fn name(&self, key: &str) -> String {
        self.champs.get(key).map(|c| c.name.clone()).unwrap_or_else(|| key.to_string())
    }

    /// Python `ChampDB.roles(key)` (594): `DEFAULT_ROLES`, else a guess from the first tag.
    pub fn roles(&self, key: &str) -> Vec<&'static str> {
        if let Some(r) = DEFAULT_ROLES.get(key) {
            return r.clone();
        }
        let first = self.champs.get(key).and_then(|c| c.tags.first().cloned());
        match first.as_deref() {
            Some("Marksman") => vec!["BOTTOM"],
            Some("Support") => vec!["UTILITY"],
            Some("Mage") => vec!["MIDDLE", "UTILITY"],
            Some("Assassin") => vec!["MIDDLE", "JUNGLE"],
            Some("Tank") => vec!["TOP", "UTILITY"],
            Some("Fighter") => vec!["TOP", "JUNGLE"],
            _ => vec!["MIDDLE"],
        }
    }

    /// Python `ChampDB.mini()` (604): embedded table, no cache/network.
    pub fn mini() -> ChampDb {
        ChampDb::from_champions(&Champions::mini())
    }

    /// Python `ChampDB.load(lcu, allow_download, folder)` (608): Data Dragon cache (download
    /// when allowed), then the LCU champion-summary (live, saved to disk; else the saved copy)
    /// for ids and champions newer than Data Dragon. Nothing at all -> [`ChampDb::mini`].
    pub fn load(lcu: Option<&LcuClient>, allow_download: bool, folder: Option<&Path>) -> ChampDb {
        let folder = folder.map(Path::to_path_buf).unwrap_or_else(crate::tables::draft_dir);
        let mut champs = Champions::load(&folder, allow_download).unwrap_or_default();
        let mut summary = None;
        if let Some(lcu) = lcu {
            summary = lcu.get("/lol-game-data/assets/v1/champion-summary.json");
            if let Some(s) = summary.as_ref().filter(|s| s.is_array()) {
                dd::save_champion_summary(&folder, s);
            }
        }
        if summary.is_none() {
            summary = dd::load_champion_summary(&folder);
        }
        if let Some(s) = summary.as_ref().filter(|s| s.is_array()) {
            champs.apply_champion_summary(s);
        }
        if champs.by_id.is_empty() {
            return ChampDb::mini();
        }
        ChampDb::from_champions(&champs)
    }
}
