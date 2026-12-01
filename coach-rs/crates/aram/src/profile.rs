//! Champion profile for augment scoring. Python aram_mayhem.py: `_O` 538, `CHAMP_OVERRIDES` 546,
//! `CLASS_DEFAULTS` 604, `SPELL_TRAITS` 609, `ensure_champions` 621, `champion_spell_text` 636,
//! `_champ_key` 656, `CHAMP_TIERS` 666, `champ_tier` 843, `champion_profile` 847, `profile_vi` 892.
//!
//! Champion data = Data Dragon en_US `champion.json` `data` (tags, info, partype, stats.attackrange),
//! cached as `~/lol_coach_logs/mayhem/champion_<ver>_en_US.json` and `champs/<Id>.json` (same files as
//! Python). Unlike Python, downloads never block the caller: they run on a low-priority thread and the
//! advisor re-profiles once they land (see `MayhemAdvisor`).

use crate::text::{clean_desc, fold};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Data Dragon `champion.json` `data` map (id -> champion object).
pub type ChampMap = Map<String, Value>;

/// Python `champion_profile(...)` dict.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    pub name: String,
    /// Data Dragon id ("MissFortune") or the given name.
    pub id: String,
    pub notes: Vec<String>,
    /// Hand table tier (`CHAMP_TIERS`) or the real ARAMKit tier once known.
    pub tier: String,
    /// "AP" | "AD" | "hybrid" | "tank".
    pub dmg: String,
    pub ranged: bool,
    /// "mage" | "assassin" | "marksman" | "fighter" | "tank" | "support".
    pub role: String,
    /// subset of {auto, ability, onhit, healshield}.
    pub scaling: BTreeSet<String>,
    pub traits: BTreeSet<String>,
    /// "bảng tay" | "Data Dragon" | "mặc định".
    pub source: String,
    /// Live Client championName the profile was built for (Python `champ_name`).
    pub champ_name: String,
    pub wr: Option<f64>,
    pub pr: Option<f64>,
    pub tier_source: String,
}

/// Python `_O(dmg, rng, role, scale, traits)` rows of `CHAMP_OVERRIDES` (546).
pub const CHAMP_OVERRIDES: &[(&str, &str, &str, &str, &str, &str)] = &[
    ("Karthus", "AP", "ranged", "mage", "ability", "poke,channel"),
    ("Kayle", "hybrid", "ranged", "marksman", "auto,onhit", "ally_support"),
    ("Ornn", "tank", "melee", "tank", "ability", "cc,engage"),
    ("Yasuo", "AD", "melee", "fighter", "auto", "dash,cc"),
    ("Yone", "AD", "melee", "fighter", "auto", "dash,cc"),
    ("Blitzcrank", "tank", "melee", "tank", "ability,auto", "cc,engage,mana,ally_support"),
    ("MasterYi", "AD", "melee", "fighter", "auto,onhit", "dash,heal_self"),
    ("KogMaw", "hybrid", "ranged", "marksman", "auto,onhit", "poke"),
    ("Varus", "AD", "ranged", "marksman", "ability,onhit", "poke,cc,channel"),
    ("Ezreal", "AD", "ranged", "marksman", "ability", "poke,dash"),
    ("Jax", "hybrid", "melee", "fighter", "auto,onhit", "dash,cc"),
    ("Teemo", "AP", "ranged", "marksman", "onhit,ability", "poke,stealth"),
    ("Katarina", "hybrid", "melee", "assassin", "ability,onhit", "dash,spin,channel"),
    ("Gwen", "AP", "melee", "fighter", "onhit,ability", "heal_self"),
    ("Shyvana", "hybrid", "melee", "fighter", "auto,onhit", "engage"),
    ("Corki", "hybrid", "ranged", "marksman", "ability", "poke,dash"),
    ("Nidalee", "AP", "ranged", "assassin", "ability", "poke,dash,heal_self"),
    ("Ziggs", "AP", "ranged", "mage", "ability", "poke"),
    ("Xerath", "AP", "ranged", "mage", "ability", "poke,cc,channel"),
    ("Lux", "AP", "ranged", "mage", "ability", "poke,cc,ally_support"),
    ("Velkoz", "AP", "ranged", "mage", "ability", "poke,cc,channel"),
    ("Jhin", "AD", "ranged", "marksman", "auto,ability", "poke,cc"),
    ("Sona", "AP", "ranged", "support", "healshield,ability", "ally_support,poke"),
    ("Soraka", "AP", "ranged", "support", "healshield", "ally_support,cc"),
    ("Seraphine", "AP", "ranged", "support", "ability,healshield", "ally_support,cc,poke"),
    ("Malphite", "tank", "melee", "tank", "ability", "cc,engage,dash"),
    ("Amumu", "tank", "melee", "tank", "ability", "cc,engage,dash"),
    ("Sion", "tank", "melee", "tank", "ability", "cc,engage,stacking,channel"),
    ("Chogath", "tank", "melee", "tank", "ability", "cc,stacking"),
    ("Nasus", "AD", "melee", "fighter", "ability", "stacking,heal_self,cc"),
    ("Veigar", "AP", "ranged", "mage", "ability", "stacking,cc"),
    ("Senna", "AD", "ranged", "support", "auto,healshield", "ally_support,stacking,poke"),
    ("Garen", "AD", "melee", "fighter", "ability", "spin"),
    ("Mordekaiser", "AP", "melee", "fighter", "ability", "cc,heal_self"),
    ("Vladimir", "AP", "ranged", "mage", "ability", "heal_self"),
    ("Swain", "AP", "ranged", "mage", "ability", "heal_self,cc"),
    ("Sylas", "AP", "melee", "fighter", "ability", "dash,heal_self,cc"),
    ("Brand", "AP", "ranged", "mage", "ability", "poke,cc"),
    ("Zyra", "AP", "ranged", "mage", "ability", "pets,cc,poke"),
    ("Annie", "AP", "ranged", "mage", "ability", "pets,cc,ally_support"),
    ("Heimerdinger", "AP", "ranged", "mage", "ability", "pets,poke,cc"),
    ("Yorick", "AD", "melee", "fighter", "ability", "pets"),
    ("Twitch", "AD", "ranged", "marksman", "auto,onhit", "stealth"),
    ("Vayne", "AD", "ranged", "marksman", "auto,onhit", "dash,stealth"),
    ("Kaisa", "hybrid", "ranged", "marksman", "auto,onhit,ability", "dash"),
    ("MissFortune", "AD", "ranged", "marksman", "ability,auto", "poke,channel"),
    ("Ashe", "AD", "ranged", "marksman", "auto", "cc,poke"),
    ("Galio", "tank", "melee", "tank", "ability", "cc,engage,ally_support,channel"),
    ("Rell", "tank", "melee", "tank", "ability", "cc,engage,ally_support"),
    ("Taric", "tank", "melee", "support", "healshield", "cc,ally_support"),
    ("Janna", "AP", "ranged", "support", "healshield", "cc,ally_support"),
    ("Lulu", "AP", "ranged", "support", "healshield", "cc,ally_support,poke"),
    ("Nami", "AP", "ranged", "support", "healshield", "cc,ally_support"),
    ("Yuumi", "AP", "ranged", "support", "healshield", "ally_support"),
    ("Milio", "AP", "ranged", "support", "healshield", "ally_support"),
];

/// Python `CLASS_DEFAULTS` (604): first Data Dragon tag -> (dmg, role, scaling).
pub const CLASS_DEFAULTS: &[(&str, &str, &str, &[&str])] = &[
    ("Mage", "AP", "mage", &["ability"]),
    ("Assassin", "AD", "assassin", &["ability"]),
    ("Marksman", "AD", "marksman", &["auto"]),
    ("Fighter", "AD", "fighter", &["auto", "ability"]),
    ("Tank", "tank", "tank", &["ability"]),
    ("Support", "AP", "support", &["healshield"]),
];

/// Python `SPELL_TRAITS` (609): trait -> regexes on the en_US spell texts.
pub const SPELL_TRAITS: &[(&str, &[&str])] = &[
    ("dash", &[r"\bdash", r"\bleap", r"\bblink", r"\blunges?\b", r"\bjumps?\b", r"teleports?\b"]),
    ("cc", &[r"\bstun", r"\broot", r"knock", r"charm", r"\bfear", r"taunt", r"suppress", r"airborne", r"\bsleep", r"polymorph", r"\bpull"]),
    ("heal_self", &[r"heals? (?:himself|herself|itself|for)", r"life steal", r"omnivamp", r"restores? health"]),
    ("ally_support", &[r"(?:heal|shield)s? (?:an )?all", r"allied champion", r"to an ally"]),
    ("pets", &[r"\bsummons?\b", r"turret", r"\bclone\b"]),
    ("spin", &[r"\bspin"]),
    ("stealth", &[r"invisib", r"camouflag", r"stealth"]),
    ("channel", &[r"\bchannel"]),
];

/// Python `CHAMP_TIERS` (666, playaram.gg hand table) keyed by display name.
pub const CHAMP_TIERS: &[(&str, &str)] = &[
    ("Kayle", "S+"), ("Fiora", "S+"), ("Xin Zhao", "S+"), ("Bel'Veth", "S+"), ("Sona", "S+"), ("Gwen", "S+"),
    ("Shyvana", "S"), ("Yasuo", "S"), ("Twisted Fate", "S"), ("Rell", "S"), ("Master Yi", "S"), ("Zaahen", "S"),
    ("Tahm Kench", "S"), ("Ekko", "S"), ("Lillia", "S"), ("Janna", "S"), ("Poppy", "S"), ("Galio", "S"),
    ("Morgana", "S"), ("Taric", "S"), ("Sett", "S"), ("Ryze", "S"), ("Alistar", "S"), ("Hwei", "S"), ("Teemo", "S"),
    ("Ahri", "S"), ("Viego", "S"), ("Nilah", "S"), ("Ambessa", "S"), ("Ivern", "S"), ("Trundle", "S"),
    ("Aurelion Sol", "S"), ("Viktor", "S"), ("Dr. Mundo", "S"), ("Kassadin", "S"),
    ("Yuumi", "A"), ("Kled", "A"), ("Volibear", "A"), ("Milio", "A"), ("Tryndamere", "A"), ("Draven", "A"),
    ("Shen", "A"), ("Aurora", "A"), ("Leona", "A"), ("Singed", "A"), ("Nasus", "A"), ("Thresh", "A"),
    ("Yunara", "A"), ("Annie", "A"), ("Seraphine", "A"), ("Kayn", "A"), ("Graves", "A"), ("Smolder", "A"),
    ("Rengar", "A"), ("Zilean", "A"), ("Vayne", "A"), ("Corki", "A"), ("Gangplank", "A"), ("Heimerdinger", "A"),
    ("Lucian", "A"), ("Pantheon", "A"), ("Renata Glasc", "A"), ("Malzahar", "A"), ("Zyra", "A"), ("Vel'Koz", "A"),
    ("Nami", "A"), ("Syndra", "A"), ("Zed", "A"), ("Aphelios", "A"), ("Nautilus", "A"), ("Kalista", "A"),
    ("Jax", "A"), ("Sion", "A"), ("Sivir", "A"), ("Maokai", "A"), ("Wukong", "A"), ("Yone", "A"), ("Caitlyn", "A"),
    ("Rumble", "A"), ("Miss Fortune", "A"), ("Talon", "A"),
    ("Soraka", "B"), ("Ziggs", "B"), ("Fizz", "B"), ("Vex", "B"), ("Mel", "B"), ("Azir", "B"), ("Jhin", "B"),
    ("Rek'Sai", "B"), ("Amumu", "B"), ("Veigar", "B"), ("Xerath", "B"), ("Nocturne", "B"), ("Swain", "B"),
    ("Orianna", "B"), ("Kog'Maw", "B"), ("Xayah", "B"), ("Olaf", "B"), ("Briar", "B"), ("Sylas", "B"),
    ("Warwick", "B"), ("Gragas", "B"), ("Twitch", "B"), ("Brand", "B"), ("Taliyah", "B"), ("Darius", "B"),
    ("Vladimir", "B"), ("Jinx", "B"), ("Irelia", "B"), ("Lux", "B"), ("Senna", "B"), ("Bard", "B"),
    ("Lissandra", "B"), ("Evelynn", "B"), ("Sejuani", "B"), ("Karma", "B"), ("Samira", "B"), ("Zeri", "B"),
    ("Tristana", "B"), ("Vi", "B"), ("Skarner", "B"), ("Malphite", "B"), ("Illaoi", "B"), ("Varus", "B"),
    ("Katarina", "B"), ("Ornn", "B"), ("Elise", "B"), ("Kai'Sa", "B"), ("Zoe", "B"), ("Ezreal", "B"),
    ("Kha'Zix", "C"), ("Jayce", "C"), ("Lulu", "C"), ("Nidalee", "C"), ("Udyr", "C"), ("Hecarim", "C"),
    ("Rammus", "C"), ("Braum", "C"), ("Rakan", "C"), ("Riven", "C"), ("Camille", "C"), ("Pyke", "C"),
    ("Diana", "C"), ("Kindred", "C"), ("Mordekaiser", "C"), ("Quinn", "C"), ("Cho'Gath", "C"), ("Zac", "C"),
    ("Fiddlesticks", "C"), ("Aatrox", "C"), ("Karthus", "C"), ("Shaco", "C"), ("Urgot", "C"), ("Renekton", "C"),
    ("Cassiopeia", "C"), ("Gnar", "C"), ("Blitzcrank", "C"), ("Jarvan IV", "C"), ("Yorick", "C"), ("Qiyana", "C"),
    ("Locke", "C"),
    ("Neeko", "D"), ("Akshan", "D"), ("Naafiri", "D"), ("Garen", "D"), ("Nunu & Willump", "D"), ("Anivia", "D"),
    ("Lee Sin", "D"), ("Akali", "D"), ("Kennen", "D"), ("K'Sante", "D"), ("LeBlanc", "D"), ("Ashe", "D"),
];

/// Python `champ_tier(name)` (843).
pub fn champ_tier(name: &str) -> String {
    CHAMP_TIERS.iter().find(|(n, _)| *n == name).map(|(_, t)| t.to_string()).unwrap_or_default()
}

/// Python `_champ_key(name, champs)` (656).
pub fn champ_key(name: &str, champs: &ChampMap) -> Option<String> {
    if champs.contains_key(name) {
        return Some(name.to_string());
    }
    let f = fold(name).replace(' ', "");
    for (cid, c) in champs {
        let cn = c.get("name").and_then(Value::as_str).unwrap_or("");
        if fold(cid).replace(' ', "") == f || fold(cn).replace(' ', "") == f {
            return Some(cid.clone());
        }
    }
    None
}

fn override_key(name: &str) -> Option<&'static str> {
    if let Some((k, ..)) = CHAMP_OVERRIDES.iter().find(|(k, ..)| *k == name) {
        return Some(k);
    }
    let f = fold(name).replace(' ', "");
    CHAMP_OVERRIDES.iter().find(|(k, ..)| fold(k).replace(' ', "") == f).map(|(k, ..)| *k)
}

fn spell_regexes() -> &'static Vec<(&'static str, Vec<Regex>)> {
    static R: OnceLock<Vec<(&'static str, Vec<Regex>)>> = OnceLock::new();
    R.get_or_init(|| {
        SPELL_TRAITS
            .iter()
            .map(|(t, ps)| (*t, ps.iter().map(|p| Regex::new(&format!("(?i){p}")).expect("regex")).collect()))
            .collect()
    })
}

fn split_set(s: &str) -> BTreeSet<String> {
    s.split(',').filter(|t| !t.is_empty()).map(String::from).collect()
}

fn info_num(c: &Value, k: &str) -> f64 {
    c.get("info").and_then(|i| i.get(k)).and_then(Value::as_f64).unwrap_or(5.0)
}

/// Python `champion_profile(name, champs, spell_text)` (847).
pub fn champion_profile(name: &str, champs: &ChampMap, spell_text: Option<&str>) -> Profile {
    let cid = champ_key(name, champs).or_else(|| override_key(name).map(String::from)).unwrap_or_else(|| name.to_string());
    let empty = Value::Object(Map::new());
    let c = champs.get(&cid).unwrap_or(&empty);
    let mut tier = champ_tier(&cid);
    if tier.is_empty() {
        tier = champ_tier(name);
    }
    let mut p = Profile {
        name: c.get("name").and_then(Value::as_str).unwrap_or(name).to_string(),
        id: cid.clone(),
        tier,
        ..Default::default()
    };
    let tags: Vec<String> = c.get("tags").and_then(Value::as_array).map(|t| t.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    if let Some((_, dmg, rng, role, scale, traits)) = CHAMP_OVERRIDES.iter().find(|(k, ..)| *k == cid) {
        p.dmg = dmg.to_string();
        p.ranged = *rng == "ranged";
        p.role = role.to_string();
        p.scaling = scale.split(',').map(String::from).collect();
        p.traits = split_set(traits);
        p.source = "bảng tay".into();
    } else if !tags.is_empty() {
        let (mut dmg, role, scaling): (String, String, BTreeSet<String>) = CLASS_DEFAULTS
            .iter()
            .find(|(k, ..)| *k == tags[0])
            .map(|(_, d, r, s)| (d.to_string(), r.to_string(), s.iter().map(|x| x.to_string()).collect()))
            .unwrap_or_else(|| ("hybrid".into(), "fighter".into(), ["auto".to_string(), "ability".to_string()].into()));
        let (atk, mag, dfn) = (info_num(c, "attack"), info_num(c, "magic"), info_num(c, "defense"));
        if tags[0] == "Tank" || (tags.iter().any(|t| t == "Tank") && dfn >= 8.0) {
            dmg = "tank".into();
        } else if mag >= atk + 3.0 {
            dmg = "AP".into();
        } else if atk >= mag + 3.0 {
            dmg = "AD".into();
        } else if tags[0] != "Marksman" {
            dmg = if (mag - atk).abs() <= 1.0 { "hybrid".into() } else if mag > atk { "AP".into() } else { "AD".into() };
        }
        let range = c.get("stats").and_then(|s| s.get("attackrange")).and_then(Value::as_f64).unwrap_or(175.0);
        p.dmg = dmg;
        p.role = role;
        p.scaling = scaling;
        p.source = "Data Dragon".into();
        p.ranged = range >= 300.0;
        if tags.iter().any(|t| t == "Support") {
            p.traits.insert("ally_support".into());
        }
    } else {
        p.dmg = "hybrid".into();
        p.ranged = false;
        p.role = "fighter".into();
        p.scaling = ["auto".to_string(), "ability".to_string()].into();
        p.source = "mặc định".into();
        p.notes.push(format!("Không có dữ liệu tướng {name}, dùng hồ sơ mặc định."));
    }
    if let Some(text) = spell_text.filter(|t| !t.is_empty()) {
        for (t, rs) in spell_regexes() {
            if rs.iter().any(|r| r.is_match(text)) {
                p.traits.insert(t.to_string());
            }
        }
        static HS: OnceLock<Regex> = OnceLock::new();
        if p.role == "support" && HS.get_or_init(|| Regex::new(r"(?i)\b(?:heal|shield)").expect("regex")).is_match(text) {
            p.scaling.insert("healshield".into());
        }
    }
    let partype = c.get("partype").and_then(Value::as_str).unwrap_or("").to_lowercase();
    if partype == "mana" || (partype.is_empty() && p.dmg == "AP") {
        p.traits.insert("mana".into());
    }
    if (p.role == "tank" || p.dmg == "tank") && p.traits.contains("cc") {
        p.traits.insert("engage".into());
    }
    p
}

/// Python `profile_vi(p)` (892).
pub fn profile_vi(p: &Profile) -> String {
    let dmg = match p.dmg.as_str() {
        "AP" => "phép",
        "AD" => "vật lý",
        "hybrid" => "lai",
        _ => "đỡ đòn",
    };
    let role = match p.role.as_str() {
        "mage" => "pháp sư",
        "assassin" => "sát thủ",
        "marksman" => "xạ thủ",
        "fighter" => "đấu sĩ",
        "tank" => "đỡ đòn",
        "support" => "hỗ trợ",
        other => other,
    };
    format!("{}: {} {}, {}", p.name, role, dmg, if p.ranged { "đánh xa" } else { "cận chiến" })
}

fn newest_champion_file(base: &Path) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(base)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("champion_") && n.ends_with("_en_US.json"))
        })
        .collect();
    // Python sorted() by name: plain string order
    files.sort();
    files.pop()
}

/// Python `ensure_champions(base, online=False)` (621), cache only: the newest
/// `champion_<ver>_en_US.json` in `base`. `None` = no cache yet (see [`download_champions`]).
pub fn cached_champions(base: &Path) -> Option<ChampMap> {
    let v = crate::read_json(&newest_champion_file(base)?)?;
    Some(v.get("data").and_then(Value::as_object).cloned().unwrap_or_default())
}

fn get_bytes(url: &str, timeout_s: u64) -> Result<Vec<u8>, String> {
    let c = reqwest::blocking::Client::builder()
        .user_agent("lol-coach-mayhem/1.0")
        .timeout(std::time::Duration::from_secs(timeout_s))
        .build()
        .map_err(|e| e.to_string())?;
    let r = c.get(url).send().map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {} {url}", r.status()));
    }
    Ok(r.bytes().map_err(|e| e.to_string())?.to_vec())
}

fn latest_dd_version() -> Result<String, String> {
    let v: Value = serde_json::from_slice(&get_bytes(&format!("{}/api/versions.json", crate::DDRAGON), 60)?).map_err(|e| e.to_string())?;
    v.get(0).and_then(Value::as_str).map(String::from).ok_or_else(|| "versions.json rỗng".into())
}

/// Python `ensure_champions(base, online=True)` download half (blocking; background threads only).
pub fn download_champions(base: &Path) -> Result<ChampMap, String> {
    let ver = latest_dd_version()?;
    let raw = get_bytes(&format!("{}/cdn/{ver}/data/en_US/champion.json", crate::DDRAGON), 60)?;
    std::fs::create_dir_all(base).map_err(|e| e.to_string())?;
    std::fs::write(base.join(format!("champion_{ver}_en_US.json")), &raw).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    Ok(v.get("data").and_then(Value::as_object).cloned().unwrap_or_default())
}

fn spell_text_of(data: &Value) -> String {
    let Some(c) = data.get("data").and_then(Value::as_object).and_then(|m| m.values().next()) else { return String::new() };
    let mut parts = vec![c.get("passive").and_then(|p| p.get("description")).and_then(Value::as_str).unwrap_or("").to_string()];
    for s in c.get("spells").and_then(Value::as_array).into_iter().flatten() {
        parts.push(s.get("description").and_then(Value::as_str).unwrap_or("").to_string());
    }
    clean_desc(&parts.join(" "))
}

/// Python `champion_spell_text(champ_id, base, online=False)` (636), cache only:
/// `None` when `champs/<Id>.json` is not cached yet.
pub fn cached_spell_text(champ_id: &str, base: &Path) -> Option<String> {
    let v = crate::read_json(&base.join("champs").join(format!("{champ_id}.json")))?;
    Some(if v.is_object() { spell_text_of(&v) } else { String::new() })
}

/// Download half of `champion_spell_text` (blocking; background threads only).
pub fn download_spell_text(champ_id: &str, base: &Path) -> Result<String, String> {
    let ver = newest_champion_file(base)
        .and_then(|p| p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.split('_').nth(1)).map(String::from))
        .map(Ok)
        .unwrap_or_else(latest_dd_version)?;
    let raw = get_bytes(&format!("{}/cdn/{ver}/data/en_US/champion/{champ_id}.json", crate::DDRAGON), 10)?;
    let dir = base.join("champs");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("{champ_id}.json")), &raw).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    Ok(spell_text_of(&v))
}
