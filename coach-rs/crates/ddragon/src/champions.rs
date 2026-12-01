//! Champion data from Data Dragon championFull (en_US for mechanics text, vi_VN for names and
//! ability names). Python sources:
//! - `draft_coach.py`: `Champ` (line 446), `_champ_from_ddragon` (475), `_MINI_DB`/`_mini_champs`
//!   (506/568, offline fallback), `ChampDB` (577: `get`, `name`, `roles`, `mini`, `load`),
//!   `_load_ddragon_cache` (660), `_download_ddragon` (688), `norm` (81) + `_ALIASES` (86);
//! - `aram_mayhem.py`: `ensure_champions` (531), `champion_spell_text` (546), `_champ_key` (566);
//! - `tip_spans._load` (47): champion names en+vi and vi ability names for highlighting.
//!
//! Only the shared *data* lives here; draft heuristics (`Champ.ranged/frontline/is_ap`) stay in
//! `lc-draft`, ARAM profiling in `lc-aram`.
//!
//! Cache files (shared with Python, `lc_core::paths::draft_dir()`):
//! `ddragon_championFull_<ver>.json` (en_US) and `ddragon_championFull_<ver>_vi_VN.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One spell (or the passive) from en_US championFull: raw fields the draft heuristics need
/// (Python `_champ_from_ddragon` reads description/tooltip per spell, range and cooldown of
/// the first three spells).
#[derive(Debug, Clone, Default)]
pub struct SpellEn {
    pub name: String,
    /// Raw HTML-ish text (tags not stripped; `lc-draft` applies `_TAG_RE`).
    pub description: String,
    pub tooltip: String,
    /// Numeric entries of `range` (Data Dragon sometimes has "self"; non-numbers are dropped).
    pub range: Vec<f64>,
    pub cooldown: Vec<f64>,
}

/// Traits that only the embedded `_MINI_DB` table carries (Python `_mini_champs`, line 568:
/// `hardcc`, `mobility`, `heal` are given directly instead of derived from spell text).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MiniTraits {
    pub hardcc: i64,
    pub mobility: i64,
    pub heal: bool,
}

/// One champion as cached (subset of championFull needed by draft/aram/spans).
#[derive(Debug, Clone, Default)]
pub struct ChampionData {
    /// Data Dragon id ("MonkeyKing", "KSante").
    pub id: String,
    /// Numeric key (LCU championId).
    pub key: i64,
    pub name_en: String,
    /// vi_VN name; equals `name_en` only when no vi_VN data exists for this champion.
    pub name_vi: String,
    pub title_vi: String,
    /// "Fighter", "Tank", ...
    pub tags: Vec<String>,
    pub attack_range: f64,
    /// "Mana", "Energy", "None", ...
    pub partype: String,
    /// info.attack/defense/magic/difficulty (missing -> 0/5/0/0 like Python's `info.get`).
    pub info: [i64; 4],
    /// Passive + Q/W/E/R names in vi_VN (empty without vi_VN data).
    pub spells_vi: Vec<String>,
    /// Passive + spell descriptions in en_US (mechanics regexes run on English).
    /// Python `aram_mayhem.champion_spell_text` order, before `clean_desc`.
    pub spell_text_en: String,
    /// en_US spells Q/W/E/R with ranges and cooldowns (draft `_champ_from_ddragon`).
    pub spells_en: Vec<SpellEn>,
    /// en_US passive description (raw).
    pub passive_en: String,
    /// vi_VN tips only (Python fell back to English tips; spoken text must be Vietnamese).
    pub enemytips_vi: Vec<String>,
    pub allytips_vi: Vec<String>,
    /// Set only for rows of the embedded mini table.
    pub mini: Option<MiniTraits>,
}

#[derive(Debug, Default, Clone)]
pub struct Champions {
    pub version: Option<String>,
    /// Keyed by `norm(id)` (Python `ChampDB.champs`: "monkeyking", "leesin").
    pub by_id: HashMap<String, ChampionData>,
    pub source: String,
}

fn log(msg: &str) {
    lc_log::log(&format!("[ddragon] {msg}"));
}

/// `ddragon_championFull_<ver>.json` / `ddragon_championFull_<ver>_vi_VN.json` in `folder`.
pub fn champion_full_path(folder: &Path, version: &str, vi: bool) -> PathBuf {
    folder.join(if vi {
        format!("ddragon_championFull_{version}_vi_VN.json")
    } else {
        format!("ddragon_championFull_{version}.json")
    })
}

fn read_data(path: &Path) -> Option<serde_json::Map<String, serde_json::Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut v: serde_json::Value = serde_json::from_str(&text).ok()?;
    match v.get_mut("data")?.take() {
        serde_json::Value::Object(m) => Some(m),
        _ => None,
    }
}

type Data = serde_json::Map<String, serde_json::Value>;

/// Python `_load_ddragon_cache(folder)` (line 660): newest en_US file (by version), plus its
/// vi_VN sibling when readable.
fn load_cache(folder: &Path) -> Option<(Data, Option<Data>, String)> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            n.starts_with("ddragon_championFull_") && n.ends_with(".json") && !n.contains("_vi_VN")
        })
        .collect();
    files.sort_by_key(|p| std::cmp::Reverse(crate::ver_key(&p.file_name().unwrap_or_default().to_string_lossy())));
    for p in files {
        let Some(en) = read_data(&p) else { continue };
        let k = crate::ver_key(&p.file_name().unwrap_or_default().to_string_lossy());
        let ver = k.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
        let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
        let vi = read_data(&p.with_file_name(format!("{stem}_vi_VN.json")));
        return Some((en, vi, ver));
    }
    None
}

/// Download one locale's championFull and save it. Returns its `data` map.
fn download_locale(base: &str, folder: &Path, ver: &str, vi: bool) -> Result<Data, String> {
    let loc = if vi { "vi_VN" } else { "en_US" };
    let body = crate::http_get_text(&format!("{base}/cdn/{ver}/data/{loc}/championFull.json"), 15)?;
    let mut raw: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let data = match raw.get_mut("data").map(serde_json::Value::take) {
        Some(serde_json::Value::Object(m)) => m,
        _ => return Err("thiếu khóa data".into()),
    };
    let path = champion_full_path(folder, ver, vi);
    if let Err(e) = crate::write_atomic(&path, &body) {
        log(&format!("không ghi được cache {} ({e})", path.display()));
    }
    Ok(data)
}

/// Python `_download_ddragon(folder)` (line 688) for a known version: en_US required, vi_VN
/// best effort.
fn download(base: &str, folder: &Path, ver: &str) -> Option<(Data, Option<Data>)> {
    let en = match download_locale(base, folder, ver, false) {
        Ok(d) => d,
        Err(e) => {
            log(&format!("tải championFull en_US bản {ver} lỗi ({e})"));
            return None;
        }
    };
    let vi = match download_locale(base, folder, ver, true) {
        Ok(d) => Some(d),
        Err(e) => {
            log(&format!("tải championFull vi_VN bản {ver} lỗi ({e}), tên tướng dùng tiếng Anh"));
            None
        }
    };
    log(&format!("đã tải championFull bản {ver} ({} tướng{})", en.len(), if vi.is_some() { ", có vi_VN" } else { "" }));
    Some((en, vi))
}

fn s(v: &serde_json::Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn str_list(v: &serde_json::Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn num_list(v: &serde_json::Value, k: &str) -> Vec<f64> {
    v.get(k)
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
        .unwrap_or_default()
}

fn int_of(v: Option<&serde_json::Value>, default: i64) -> i64 {
    match v {
        Some(x) => x
            .as_i64()
            .or_else(|| x.as_f64().map(|f| f as i64))
            .or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))
            .unwrap_or(default),
        None => default,
    }
}

/// One champion from en_US `v` and optional vi_VN `vi` (Python `_champ_from_ddragon`, line 475,
/// data part only).
pub fn champion_from_ddragon(v: &serde_json::Value, vi: Option<&serde_json::Value>) -> ChampionData {
    let id = s(v, "id");
    let name_en = Some(s(v, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone());
    let name_vi = vi.map(|x| s(x, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| name_en.clone());
    let title_vi = vi.map(|x| s(x, "title")).filter(|n| !n.is_empty()).unwrap_or_else(|| s(v, "title"));
    let empty = serde_json::Value::Null;
    let info = v.get("info").unwrap_or(&empty);
    let spells_en: Vec<SpellEn> = v
        .get("spells")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .map(|sp| SpellEn {
                    name: s(sp, "name"),
                    description: s(sp, "description"),
                    tooltip: s(sp, "tooltip"),
                    range: num_list(sp, "range"),
                    cooldown: num_list(sp, "cooldown"),
                })
                .collect()
        })
        .unwrap_or_default();
    let passive_en = v.get("passive").map(|p| s(p, "description")).unwrap_or_default();
    let mut text = vec![passive_en.clone()];
    text.extend(spells_en.iter().map(|sp| sp.description.clone()));
    let spells_vi = match vi {
        Some(x) => {
            let mut out = vec![x.get("passive").map(|p| s(p, "name")).unwrap_or_default()];
            if let Some(a) = x.get("spells").and_then(|a| a.as_array()) {
                out.extend(a.iter().map(|sp| s(sp, "name")));
            }
            out.retain(|n| !n.is_empty());
            out
        }
        None => Vec::new(),
    };
    ChampionData {
        key: int_of(v.get("key"), 0),
        name_en,
        name_vi,
        title_vi,
        tags: str_list(v, "tags"),
        attack_range: v.get("stats").and_then(|st| st.get("attackrange")).and_then(|x| x.as_f64()).unwrap_or(0.0),
        partype: s(v, "partype"),
        info: [
            int_of(info.get("attack"), 0),
            int_of(info.get("defense"), 5),
            int_of(info.get("magic"), 0),
            int_of(info.get("difficulty"), 0),
        ],
        spells_vi,
        spell_text_en: text.join(" "),
        spells_en,
        passive_en,
        enemytips_vi: vi.map(|x| str_list(x, "enemytips")).unwrap_or_default(),
        allytips_vi: vi.map(|x| str_list(x, "allytips")).unwrap_or_default(),
        mini: None,
        id,
    }
}

/// Python `_MINI_DB` (line 506): `key|id|name|tags|range|ap|hardcc|mobility|heal|defense`.
/// Generated from Data Dragon 16.23.1; used only when no cache exists. Verbatim (Galio appears
/// twice in Python too; the later row wins, they are identical).
pub const MINI_DB: &str = "
Ahri|103|Ahri|Mage,Assassin|550|1|1|1|1|3
Alistar|12|Alistar|Tank,Support|125|1|3|1|1|9
Amumu|32|Amumu|Tank,Support|125|1|2|1|0|6
Annie|1|Annie|Mage|625|1|0|0|0|3
Ashe|22|Ashe|Marksman,Support|600|0|1|0|0|3
Braum|201|Braum|Support,Tank|125|0|1|1|0|9
Caitlyn|51|Caitlyn|Marksman|650|0|1|1|0|2
Darius|122|Darius|Fighter,Tank|175|0|1|0|1|5
Diana|131|Diana|Fighter,Mage|150|1|1|1|0|6
Draven|119|Draven|Marksman|550|0|1|0|0|3
Fiora|114|Fiora|Fighter,Assassin|150|0|1|1|1|4
Galio|3|Galio|Tank,Mage|150|1|3|1|0|7
Garen|86|Garen|Fighter,Tank|175|0|1|0|1|7
Gragas|79|Gragas|Fighter,Mage|125|1|2|1|1|7
Gwen|887|Gwen|Fighter,Assassin|150|1|0|1|1|4
Janna|40|Janna|Support,Mage|550|1|2|0|1|5
JarvanIV|59|Jarvan IV|Tank,Fighter|175|0|2|1|0|8
Jinx|222|Jinx|Marksman|525|0|1|0|0|2
Kassadin|38|Kassadin|Assassin,Mage|150|1|1|1|0|5
Kennen|85|Kennen|Mage|550|1|1|1|0|4
Leona|89|Leona|Tank,Support|125|0|3|1|0|8
LeeSin|64|Lee Sin|Fighter,Assassin|125|0|2|2|1|5
Lissandra|127|Lissandra|Mage|550|1|3|1|0|5
Lulu|117|Lulu|Support,Mage|550|1|2|0|0|5
Lux|99|Lux|Mage,Support|550|1|1|0|0|4
Malphite|54|Malphite|Tank,Mage|125|1|1|1|0|9
Malzahar|90|Malzahar|Mage|500|1|2|0|0|2
MissFortune|21|Miss Fortune|Marksman|550|0|0|0|0|2
Mordekaiser|82|Mordekaiser|Fighter,Mage|175|1|1|0|1|6
Morgana|25|Morgana|Mage,Support|450|1|1|0|1|6
Nautilus|111|Nautilus|Tank,Support|175|0|4|1|0|6
Orianna|61|Orianna|Mage|525|1|1|0|0|3
Ornn|516|Ornn|Tank,Fighter|175|1|3|1|0|9
Quinn|133|Quinn|Marksman,Assassin|525|0|1|1|0|4
Rammus|33|Rammus|Tank|125|1|2|1|0|10
Sejuani|113|Sejuani|Tank|150|1|2|1|0|7
Sion|14|Sion|Tank,Fighter|175|0|2|1|1|9
Soraka|16|Soraka|Support,Mage|550|1|1|0|1|5
Teemo|17|Teemo|Marksman,Assassin|500|1|1|0|0|3
Thresh|412|Thresh|Support,Tank|450|0|3|1|1|6
Vayne|67|Vayne|Marksman,Assassin|550|0|1|1|0|1
Vex|711|Vex|Mage|550|1|1|1|0|4
Warwick|19|Warwick|Fighter,Tank|125|0|2|1|1|5
Yasuo|157|Yasuo|Fighter,Assassin|175|0|1|1|0|4
Yone|777|Yone|Assassin,Fighter|175|0|1|2|0|4
Zed|238|Zed|Assassin|125|0|0|1|0|2
Galio|3|Galio|Tank,Mage|150|1|3|1|0|7
Kaisa|145|Kai'Sa|Marksman|525|0|0|1|0|5
Leblanc|7|LeBlanc|Assassin,Mage|525|1|1|1|0|4
Sett|875|Sett|Fighter,Tank|125|0|1|0|1|5
Nasus|75|Nasus|Fighter,Tank|125|0|0|0|1|5
TahmKench|223|Tahm Kench|Support,Tank|175|1|2|1|1|9
Lucian|236|Lucian|Marksman|500|0|0|1|0|5
Seraphine|147|Seraphine|Mage,Support|525|1|2|0|1|4
Rakan|497|Rakan|Support|300|1|2|2|1|4
Rell|526|Rell|Tank,Support|175|1|3|1|0|0
Samira|360|Samira|Marksman|500|0|1|1|0|5
Kalista|429|Kalista|Marksman|525|0|1|1|0|2
";

impl Champions {
    /// Python `draft_coach._load_ddragon_cache(folder)` (line 660) then `_download_ddragon` (688)
    /// when allowed; `None` if neither works (caller falls back to [`Champions::mini`]).
    ///
    /// With `allow_download`, the latest version is checked once (versions.json, 8 s timeout) and
    /// a newer patch is downloaded even when an older cache exists (Python only downloaded when
    /// there was no cache at all); offline or on error the newest cache is used and logged.
    pub fn load(folder: &Path, allow_download: bool) -> Option<Champions> {
        Self::load_from(folder, allow_download, crate::DDRAGON)
    }

    /// [`Champions::load`] with an explicit Data Dragon base URL (tests use an unreachable one).
    pub fn load_from(folder: &Path, allow_download: bool, base_url: &str) -> Option<Champions> {
        let base = base_url.trim_end_matches('/');
        let mut cache = load_cache(folder);
        if allow_download {
            match crate::latest_version_result(base) {
                Ok(latest) => {
                    let cached_ver = cache.as_ref().map(|c| crate::version_key(&c.2));
                    if cached_ver.as_ref().map_or(true, |k| crate::version_key(&latest) > *k) {
                        match download(base, folder, &latest) {
                            Some((en, vi)) => cache = Some((en, vi, latest)),
                            None if cache.is_some() => log("dùng championFull cache cũ"),
                            None => {}
                        }
                    } else if let Some(c) = cache.as_mut().filter(|c| c.1.is_none()) {
                        // Same version cached but vi_VN missing: names must be Vietnamese.
                        match download_locale(base, folder, &c.2, true) {
                            Ok(vi) => c.1 = Some(vi),
                            Err(e) => log(&format!("tải championFull vi_VN bản {} lỗi ({e})", c.2)),
                        }
                    }
                }
                Err(e) => log(&format!("không đọc được versions.json ({e}), dùng championFull cache nếu có")),
            }
        }
        let (en, vi, ver) = cache?;
        if vi.is_none() {
            log(&format!("championFull bản {ver} không có vi_VN, tên tướng dùng tiếng Anh"));
        }
        let mut by_id = HashMap::with_capacity(en.len());
        for (k, v) in &en {
            let c = champion_from_ddragon(v, vi.as_ref().and_then(|m| m.get(k)));
            by_id.insert(norm(&c.id), c);
        }
        if by_id.is_empty() {
            return None;
        }
        let source = format!("Data Dragon {ver}{}", if vi.is_some() { " (vi_VN mẹo chính thức)" } else { "" });
        Some(Champions { version: Some(ver), by_id, source })
    }

    /// Offline built-in table. Python `_MINI_DB` text table (line 506) + `_mini_champs` (568).
    /// Names are the en_US names of the table (no vi_VN data exists offline).
    pub fn mini() -> Champions {
        let mut by_id = HashMap::new();
        for line in MINI_DB.trim().lines() {
            let f: Vec<&str> = line.split('|').collect();
            if f.len() != 10 {
                continue;
            }
            let num = |i: usize| f[i].parse::<i64>().unwrap_or(0);
            let ap = f[5] == "1";
            let c = ChampionData {
                id: f[0].to_string(),
                key: num(1),
                name_en: f[2].to_string(),
                name_vi: f[2].to_string(),
                tags: f[3].split(',').map(str::to_string).collect(),
                attack_range: num(4) as f64,
                // ap = magic > attack in Python's ddragon path; encode it the same way here.
                info: [if ap { 0 } else { 1 }, num(9), if ap { 1 } else { 0 }, 0],
                mini: Some(MiniTraits { hardcc: num(6), mobility: num(7), heal: f[8] == "1" }),
                ..Default::default()
            };
            by_id.insert(norm(f[0]), c);
        }
        Champions { version: None, by_id, source: "embedded mini table (58 champions)".to_string() }
    }

    /// Lookup by id, numeric key, en or vi name, alias. Python `ChampDB.get` (584) via `norm`:
    /// `champs[norm(x)]` first, then by normalized display name (vi and en here).
    pub fn get(&self, name_or_id: &str) -> Option<&ChampionData> {
        let t = name_or_id.trim();
        if let Ok(n) = t.parse::<i64>() {
            return self.by_id.values().find(|c| c.key == n && n != 0);
        }
        let k = norm(t);
        if k.is_empty() {
            return None;
        }
        self.by_id
            .get(&k)
            .or_else(|| self.by_id.values().find(|c| norm(&c.name_vi) == k))
            .or_else(|| self.by_id.values().find(|c| norm(&c.name_en) == k))
    }

    /// Python `ChampDB.name(key)` (590): display name (vi_VN) for a norm key, else the key.
    pub fn name(&self, key: &str) -> String {
        self.by_id.get(key).map(|c| c.name_vi.clone()).unwrap_or_else(|| key.to_string())
    }

    /// Python `ChampDB.load` LCU part (lines 623-640): merge `/lol-game-data/assets/v1/
    /// champion-summary.json` rows: set numeric ids, add champions newer than Data Dragon
    /// (tags = capitalized roles, or "Fighter"). Ids >= 1000 (TFT/arena skins) are skipped.
    pub fn apply_champion_summary(&mut self, summary: &serde_json::Value) {
        let Some(rows) = summary.as_array() else { return };
        for row in rows {
            let cid = row.get("id").and_then(|x| x.as_i64());
            let alias = Some(s(row, "alias")).filter(|a| !a.is_empty()).or_else(|| Some(s(row, "name")).filter(|a| !a.is_empty()));
            let (Some(cid), Some(alias)) = (cid, alias) else { continue };
            if !(0 < cid && cid < 1000) {
                continue;
            }
            let k = norm(&alias);
            if let Some(c) = self.by_id.get_mut(&k) {
                c.key = cid;
            } else {
                let mut tags: Vec<String> = str_list(row, "roles").iter().map(|r| capitalize(r)).collect();
                if tags.is_empty() {
                    tags.push("Fighter".to_string());
                }
                let name = Some(s(row, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| alias.clone());
                self.by_id.insert(
                    k,
                    ChampionData { id: alias, key: cid, name_en: name.clone(), name_vi: name, tags, info: [0, 5, 0, 0], ..Default::default() },
                );
            }
        }
        self.source = format!("{} + LCU champion-summary", self.source).trim_matches(|c| c == ' ' || c == '+').to_string();
    }
}

/// `folder/champion_summary.json` (Python `ChampDB.load`, line 628/631).
pub fn champion_summary_path(folder: &Path) -> PathBuf {
    folder.join("champion_summary.json")
}

/// Python `_save_json(folder / "champion_summary.json", summary)`; errors ignored like Python.
pub fn save_champion_summary(folder: &Path, summary: &serde_json::Value) {
    if let Ok(text) = serde_json::to_string(summary) {
        let _ = crate::write_atomic(&champion_summary_path(folder), &text);
    }
}

/// Cached LCU champion-summary (used when the LCU is not available).
pub fn load_champion_summary(folder: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(champion_summary_path(folder)).ok()?;
    serde_json::from_str::<serde_json::Value>(&text).ok().filter(|v| v.is_array())
}

/// Python `str.capitalize()`: first char upper, rest lower.
fn capitalize(s: &str) -> String {
    let mut ch = s.chars();
    match ch.next() {
        Some(f) => f.to_uppercase().chain(ch.flat_map(char::to_lowercase)).collect(),
        None => String::new(),
    }
}

/// Python `draft_coach._ALIASES` (line 86).
pub const ALIASES: &[(&str, &str)] = &[("wukong", "monkeyking"), ("nunuwillump", "nunu"), ("renataglasc", "renata")];

/// Python `draft_coach.norm` (line 81): lowercase, strip non-alphanumerics, apply `_ALIASES`
/// ("wukong" -> "monkeyking", "nunuwillump" -> "nunu", "renataglasc" -> "renata").
/// Also matches `lol_coach._norm` (line 462) used for "Lee Sin" / "Kha'Zix".
pub fn norm(name: &str) -> String {
    let key: String = name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    ALIASES.iter().find(|(a, _)| *a == key).map(|(_, b)| b.to_string()).unwrap_or(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc_ddragon_champs_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn norm_matches_python() {
        assert_eq!(norm("Lee Sin"), "leesin");
        assert_eq!(norm("Kha'Zix"), "khazix");
        assert_eq!(norm("Wukong"), "monkeyking");
        assert_eq!(norm("Nunu & Willump"), "nunu");
        assert_eq!(norm("Renata Glasc"), "renata");
        assert_eq!(norm("Ngộ Không"), "ngộkhông");
        assert_eq!(norm(""), "");
    }

    #[test]
    fn mini_table() {
        let m = Champions::mini();
        assert_eq!(m.by_id.len(), 57); // 58 rows, Galio twice
        let lee = m.get("Lee Sin").unwrap();
        assert_eq!((lee.key, lee.id.as_str()), (64, "LeeSin"));
        assert_eq!(lee.mini, Some(MiniTraits { hardcc: 2, mobility: 2, heal: true }));
        assert_eq!(m.get("64").unwrap().id, "LeeSin");
        assert_eq!(m.get("Kai'Sa").unwrap().key, 145);
        assert!(m.get("Nobody").is_none());
        assert_eq!(m.name("leesin"), "Lee Sin");
        assert_eq!(m.name("xyz"), "xyz");
        let ahri = m.get("ahri").unwrap();
        assert!(ahri.info[2] > ahri.info[0]); // ap
        assert_eq!(ahri.info[1], 3);
    }

    #[test]
    fn cache_newest_version_with_vi_and_offline_fallback() {
        let d = tmp_dir("cache");
        let en = json!({"data": {"MonkeyKing": {
            "id": "MonkeyKing", "key": "62", "name": "Wukong", "title": "the Monkey King",
            "tags": ["Fighter", "Tank"], "partype": "Mana", "stats": {"attackrange": 175},
            "info": {"attack": 8, "defense": 5, "magic": 2, "difficulty": 3},
            "passive": {"name": "Stone Skin", "description": "Gains armor."},
            "spells": [{"name": "Crushing Blow", "description": "Next attack", "tooltip": "<b>x</b>",
                        "range": [300, "self"], "cooldown": [9, 8]}],
            "enemytips": ["Wukong en tip"]
        }}});
        let vi = json!({"data": {"MonkeyKing": {
            "id": "MonkeyKing", "name": "Ngộ Không", "title": "Tề Thiên Đại Thánh",
            "passive": {"name": "Da Đá"}, "spells": [{"name": "Kim Cô Bổng"}],
            "enemytips": ["Mẹo tiếng Việt"]
        }}});
        std::fs::write(d.join("ddragon_championFull_16.9.1.json"), json!({"data": {}}).to_string()).unwrap();
        std::fs::write(d.join("ddragon_championFull_16.23.1.json"), en.to_string()).unwrap();
        std::fs::write(d.join("ddragon_championFull_16.23.1_vi_VN.json"), vi.to_string()).unwrap();
        // Download allowed but offline: newest cache by version (16.23 > 16.9).
        let c = Champions::load_from(&d, true, "http://127.0.0.1:9").unwrap();
        assert_eq!(c.version.as_deref(), Some("16.23.1"));
        assert_eq!(c.source, "Data Dragon 16.23.1 (vi_VN mẹo chính thức)");
        let w = c.get("Wukong").unwrap();
        assert_eq!(w.key, 62);
        assert_eq!(w.name_vi, "Ngộ Không");
        assert_eq!(w.name_en, "Wukong");
        assert_eq!(w.title_vi, "Tề Thiên Đại Thánh");
        assert_eq!(w.spells_vi, vec!["Da Đá", "Kim Cô Bổng"]);
        assert_eq!(w.spell_text_en, "Gains armor. Next attack");
        assert_eq!(w.spells_en[0].range, vec![300.0]);
        assert_eq!(w.attack_range, 175.0);
        assert_eq!(w.info, [8, 5, 2, 3]);
        assert_eq!(w.enemytips_vi, vec!["Mẹo tiếng Việt"]);
        assert!(std::ptr::eq(c.get("Ngộ Không").unwrap(), w));
        assert!(std::ptr::eq(c.get("62").unwrap(), w));

        let mut c2 = c.clone();
        c2.apply_champion_summary(&json!([
            {"id": 62, "alias": "MonkeyKing", "name": "Ngộ Không"},
            {"id": 950, "alias": "NewChamp", "name": "Tướng Mới", "roles": ["fighter"]},
            {"id": 1001, "alias": "Jade_Annie"}
        ]));
        assert_eq!(c2.get("NewChamp").unwrap().tags, vec!["Fighter"]);
        assert!(c2.get("Jade_Annie").is_none());
        assert!(c2.source.ends_with(" + LCU champion-summary"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_cache_offline_is_none() {
        let d = tmp_dir("none");
        assert!(Champions::load_from(&d, true, "http://127.0.0.1:9").is_none());
        assert!(Champions::load_from(&d, false, "http://127.0.0.1:9").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
