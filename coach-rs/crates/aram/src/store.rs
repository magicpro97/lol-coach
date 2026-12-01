//! ARAM Mayhem data store: augments (names vi/en, rarity) + real Mayhem statistics, cached on disk.
//! Port of `mayhem_store.py` (620 lines).
//!
//! Sources (checked on 2026-11-30 by the Python author):
//! - CommunityDragon `plugins/rcp-be-lol-game-data/global/{default,vi_vn}/v1/cherry-augments.json`
//!   (id, augmentNameId, nameTRA, rarity) + `augment-lists.json` (modeName KIWI* = Mayhem pool).
//! - Data Dragon `api/versions.json` (patch check), `cdn/<ver>/data/en_US/item.json` (item stats/tags).
//! - ARAMKit (aramkit.com, credited as the source; personal non-commercial use with credit, no bulk
//!   scraping): `data/versions.json` (ETag, 304), `<dataPath>/stats/all/{champion,augment}-rankings.json`,
//!   `<resourcePath>/en-US/resources/{augments,champions}.json`, and one
//!   `<dataPath>/stats/all/champion-details/<id>.json` per champion played per data build.
//!
//! Request budget: a few files once per ARAMKit data build + one champion file per champion played,
//! never more often than [`REFRESH_MIN_SEC`]. Tiers are computed here ([`tier_from_stats`]), not copied.
//! Cache `~/lol_coach_logs/mayhem/store/`: meta.json, augments.json, champions.json, aug_global.json,
//! items_en.json, champ/<id>.json (same files as Python). Read at start-up before any network; a failed
//! refresh keeps the cache. All network work runs on low-priority background threads.

use crate::augments::Augment;
use crate::text::fold_key;
use lc_log::log;
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const ARAMKIT_DATA: &str = "https://data.aramkit.com";
pub const ARAMKIT_CREDIT: &str = "ARAMKit (aramkit.com)";
pub const CD_AUG_EN: &str = "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/v1/cherry-augments.json";
pub const CD_AUG_VI: &str = "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/vi_vn/v1/cherry-augments.json";
pub const CD_AUG_LISTS: &str = "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/v1/augment-lists.json";
pub const DD_VERSIONS: &str = "https://ddragon.leagueoflegends.com/api/versions.json";
pub const AK_VERSIONS: &str = "https://data.aramkit.com/data/versions.json";
/// "all" or "high" (ARAMKit dataset).
pub const AK_BRACKET: &str = "all";
pub const HTTP_TIMEOUT_SEC: u64 = 20;
pub const USER_AGENT: &str = "lol-coach-mayhem/2.0 (personal use)";
/// At most one remote check per this many seconds (start-up + new games).
pub const REFRESH_MIN_SEC: f64 = 6.0 * 3600.0;

/// Tier math (Python 57-64): shrunk win rate `wr* = (wins + PRIOR * base) / (games + PRIOR)`,
/// `lift = wr* - base`; tier = first of `TIER_CUTS` reached, else "B"; < `TIER_MIN_GAMES` -> no tier.
pub const TIER_MIN_GAMES: f64 = 200.0;
pub const TIER_PRIOR_GAMES: f64 = 1000.0;
pub const TIER_CUTS: &[(&str, f64)] = &[("S+", 0.030), ("S", 0.015), ("A", 0.0)];
pub const TIER_ORDER: &[&str] = &["S+", "S", "A", "B"];

/// Python `RARITY_CODE` (66).
pub fn rarity_code(s: &str) -> i64 {
    match s.to_lowercase().as_str() {
        "kgold" | "gold" => 1,
        "kprismatic" | "prismatic" => 2,
        _ => 0,
    }
}

/// Python `shrunk_wr(wr, games, base, prior)`.
pub fn shrunk_wr(wr: f64, games: f64, base: f64) -> f64 {
    (wr * games + TIER_PRIOR_GAMES * base) / (games + TIER_PRIOR_GAMES)
}

/// Python `tier_from_stats(wr, games, base)`: "" when the sample is too small or numbers are missing.
pub fn tier_from_stats(wr: Option<f64>, games: Option<f64>, base: f64) -> String {
    let (Some(wr), Some(games)) = (wr, games) else { return String::new() };
    if !(0.0..=1.0).contains(&wr) || games < TIER_MIN_GAMES {
        return String::new();
    }
    let lift = shrunk_wr(wr, games, base) - base;
    for (tier, cut) in TIER_CUTS {
        if lift >= *cut {
            return tier.to_string();
        }
    }
    "B".into()
}

fn num(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        _ => 0.0,
    }
}

/// Python `weighted_base(rows)`: sample-weighted mean win rate (0.5 when empty).
pub fn weighted_base(rows: &[Value]) -> f64 {
    let n: f64 = rows.iter().map(|r| num(r.get("sampleCount"))).sum();
    if n <= 0.0 {
        return 0.5;
    }
    rows.iter().map(|r| num(r.get("winRate")) * num(r.get("sampleCount"))).sum::<f64>() / n
}

/// One stats record (`{wr, pr, n, tier}`, champions also `riotId`, `name`).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Stat {
    pub wr: f64,
    pub pr: Option<f64>,
    pub n: i64,
    pub tier: String,
    #[serde(rename = "riotId", skip_serializing_if = "Option::is_none")]
    pub riot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Python `compact_stats(rows, base)`: ARAMKit rows -> {id: {wr, pr, n, tier}} with our own tier.
pub fn compact_stats(rows: &[Value], base: f64) -> BTreeMap<String, Stat> {
    let mut out = BTreeMap::new();
    for r in rows {
        let id = match r.get("id") {
            Some(Value::Number(n)) => n.as_f64().map(|f| f.trunc() as i64),
            Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
            _ => None,
        };
        let wr = match r.get("winRate") {
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        let (Some(id), Some(wr)) = (id, wr) else { continue };
        let n = num(r.get("sampleCount"));
        let pr = r.get("pickRate").and_then(|p| if p.is_number() { p.as_f64() } else { None });
        out.insert(
            id.to_string(),
            Stat {
                wr: crate::py_round(wr, 4),
                pr: pr.map(|p| crate::py_round(p, 4)),
                n: n as i64,
                tier: tier_from_stats(Some(wr), Some(n), base),
                riot_id: None,
                name: None,
            },
        );
    }
    out
}

/// Item record (Python `compact_items`): the fields the build advice needs.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ItemInfo {
    pub name: String,
    pub gold: f64,
    pub tags: Vec<String>,
    pub stats: BTreeMap<String, f64>,
    pub depth: i64,
    pub into: bool,
    pub aram: bool,
}

/// Data Dragon en_US items by id string.
pub type Items = BTreeMap<String, ItemInfo>;

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Python `compact_items(data)`: Data Dragon item.json `data` -> [`Items`].
pub fn compact_items(data: &Map<String, Value>) -> Items {
    let mut out = Items::new();
    for (k, v) in data {
        if k.is_empty() || !k.chars().all(|c| c.is_ascii_digit()) || !v.is_object() {
            continue;
        }
        let stats = v
            .get("stats")
            .and_then(Value::as_object)
            .map(|s| s.iter().filter(|(_, x)| truthy(Some(x))).filter_map(|(k, x)| x.as_f64().map(|f| (k.clone(), f))).collect())
            .unwrap_or_default();
        out.insert(
            k.clone(),
            ItemInfo {
                name: v.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                gold: v.get("gold").map(|g| num(g.get("total"))).unwrap_or(0.0),
                tags: v.get("tags").and_then(Value::as_array).map(|t| t.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
                stats,
                depth: v.get("depth").and_then(Value::as_i64).filter(|d| *d != 0).unwrap_or(1),
                into: truthy(v.get("into")),
                aram: truthy(v.get("maps").and_then(|m| m.get("12"))),
            },
        );
    }
    out
}

/// Python `tooltip_text(t)`: ARAMKit tooltip blocks -> plain text.
pub fn tooltip_text(t: Option<&Value>) -> String {
    let Some(t) = t.filter(|t| t.is_object()) else { return String::new() };
    let mut parts = Vec::new();
    for b in t.get("blocks").and_then(Value::as_array).into_iter().flatten() {
        for s in b.get("spans").and_then(Value::as_array).into_iter().flatten() {
            if s.get("type").and_then(Value::as_str) == Some("text") {
                parts.push(s.get("text").and_then(Value::as_str).unwrap_or(""));
            }
        }
    }
    parts.join(" ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Python `str.isupper()`.
fn is_upper(s: &str) -> bool {
    s.chars().any(|c| c.is_uppercase()) && !s.chars().any(|c| c.is_lowercase())
}

/// Python `str.title()`.
fn title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_cased = false;
    for c in s.chars() {
        if c.is_alphabetic() {
            if prev_cased {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            prev_cased = true;
        } else {
            out.push(c);
            prev_cased = false;
        }
    }
    out
}

fn as_i64(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Python `build_augments(en, vi, lists, tips, old_desc)`: merge CommunityDragon en + vi
/// cherry-augments with the KIWI pool and ARAMKit tooltips. Arena-only augments are dropped.
pub fn build_augments(en: &Value, vi: &Value, lists: &Value, tips: &Map<String, Value>, old_desc: &HashMap<String, String>) -> Vec<Augment> {
    use unicode_normalization::UnicodeNormalization;
    let mut pool: HashMap<String, Vec<String>> = HashMap::new();
    for lst in lists.as_array().into_iter().flatten() {
        let mode = match lst.get("modeName") {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        if mode.starts_with("KIWI") {
            for p in lst.get("augmentList").and_then(Value::as_array).into_iter().flatten() {
                let p = match p {
                    Value::String(s) => s.clone(),
                    o => o.to_string(),
                };
                let key = p.rsplit('/').next().unwrap_or("").to_lowercase();
                pool.entry(key).or_default().push(mode.clone());
            }
        }
    }
    let mut vi_by: HashMap<i64, &Value> = HashMap::new();
    for a in vi.as_array().into_iter().flatten() {
        if let Some(id) = as_i64(a.get("id")) {
            vi_by.insert(id, a);
        }
    }
    let mut out = Vec::new();
    for a in en.as_array().into_iter().flatten() {
        let Some(idn) = as_i64(a.get("id")) else { continue };
        let aid = idn.to_string();
        let key = match a.get("augmentNameId") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(o) => o.to_string(),
        };
        let modes = pool.get(&key.to_lowercase()).cloned().unwrap_or_default();
        if modes.is_empty() && !tips.contains_key(&aid) {
            continue;
        }
        let name_en = a.get("nameTRA").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if name_en.is_empty() {
            continue;
        }
        let mut name_vi = vi_by.get(&idn).and_then(|v| v.get("nameTRA")).and_then(Value::as_str).unwrap_or("").trim().to_string();
        if name_vi.is_empty() {
            name_vi = name_en.clone();
        }
        if is_upper(&name_vi) && name_vi.chars().count() > 3 {
            name_vi = title(&name_vi);
        }
        let mut desc = tooltip_text(tips.get(&aid).and_then(|t| t.get("tooltip")));
        if desc.is_empty() {
            desc = old_desc.get(&aid).cloned().unwrap_or_default();
        }
        out.push(Augment {
            id: aid,
            key,
            name_en,
            name_vi: name_vi.nfc().collect(),
            desc_en: desc,
            desc_vi: String::new(),
            rarity: rarity_code(&match a.get("rarity") {
                Some(Value::String(s)) => s.clone(),
                Some(o) => o.to_string(),
                None => String::new(),
            }),
            ability: false,
            riot_tags: 0,
            display_tags: a.get("augmentDisplayTags").and_then(Value::as_array).cloned().unwrap_or_default(),
            modes: if modes.is_empty() { vec!["KIWI".into()] } else { modes },
            ..Default::default()
        });
    }
    out
}

/// GET with optional If-None-Match -> (status, body, etag). 304 -> (304, [], etag). `Err` on network trouble.
pub type Fetcher = Arc<dyn Fn(&str, Option<&str>) -> Result<(u16, Vec<u8>, Option<String>), String> + Send + Sync>;
pub type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

/// Python `http_get(url, etag)` with reqwest (blocking; only ever called from background threads / CLI).
pub fn http_get(url: &str, etag: Option<&str>) -> Result<(u16, Vec<u8>, Option<String>), String> {
    static CLIENT: OnceLock<Option<reqwest::blocking::Client>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .user_agent(USER_AGENT)
                .timeout(std::time::Duration::from_secs(HTTP_TIMEOUT_SEC))
                .build()
                .ok()
        })
        .as_ref()
        .ok_or_else(|| "không tạo được HTTP client".to_string())?;
    let mut req = client.get(url);
    if let Some(e) = etag {
        req = req.header("If-None-Match", e);
    }
    let r = req.send().map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let new_tag = r.headers().get("ETag").and_then(|v| v.to_str().ok()).map(String::from);
    if status == 304 {
        return Ok((304, Vec::new(), etag.map(String::from)));
    }
    let body = r.bytes().map_err(|e| e.to_string())?.to_vec();
    Ok((status, body, new_tag.or_else(|| etag.map(String::from))))
}

fn wall_clock() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

#[derive(Debug, Clone, Default)]
struct Data {
    meta: Map<String, Value>,
    augments: Arc<Vec<Augment>>,
    champions: BTreeMap<String, Stat>,
    aug_global: BTreeMap<String, Stat>,
    items: Arc<Items>,
}

struct Inner {
    data: Data,
    champ_aug: HashMap<String, Arc<BTreeMap<String, Stat>>>,
    /// champion ids whose download failed for the current dataPath (no retry until a new build).
    failed: HashSet<String>,
}

/// Python `class MayhemStore`: disk cache first, background refresh second. Reads take a short lock
/// and return cheap snapshots (`Arc`), so the poll thread never waits for the network.
pub struct MayhemStore {
    pub folder: PathBuf,
    fetch: Fetcher,
    clock: Clock,
    inner: Mutex<Inner>,
    busy: Mutex<HashSet<String>>,
    generation: AtomicU64,
}

impl std::fmt::Debug for MayhemStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MayhemStore").field("folder", &self.folder).field("generation", &self.generation()).finish()
    }
}

fn s_of(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        o => Some(o.to_string()),
    }
}

impl MayhemStore {
    /// Python `MayhemStore(folder, fetch, clock)`: reads the cache at once, no network.
    pub fn new(folder: impl Into<PathBuf>, fetch: Option<Fetcher>, clock: Option<Clock>) -> MayhemStore {
        let st = MayhemStore {
            folder: folder.into(),
            fetch: fetch.unwrap_or_else(|| Arc::new(http_get)),
            clock: clock.unwrap_or_else(|| Arc::new(wall_clock)),
            inner: Mutex::new(Inner { data: Data::default(), champ_aug: HashMap::new(), failed: HashSet::new() }),
            busy: Mutex::new(HashSet::new()),
            generation: AtomicU64::new(0),
        };
        st.load_cache();
        st
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn p(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    /// Python `load_cache()`.
    pub fn load_cache(&self) -> bool {
        let rd = |n: &str| crate::read_json(&self.p(n));
        let meta = rd("meta.json").and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let augments: Vec<Augment> = rd("augments.json")
            .and_then(|v| v.get("augments").and_then(Value::as_array).cloned())
            .map(|a| a.into_iter().filter_map(|x| serde_json::from_value(x).ok()).collect())
            .unwrap_or_default();
        let champions = rd("champions.json").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        let aug_global = rd("aug_global.json").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        let items = rd("items_en.json").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        let ok = !augments.is_empty();
        let mut g = self.lock();
        g.data = Data { meta, augments: Arc::new(augments), champions, aug_global, items: Arc::new(items) };
        g.champ_aug.clear();
        drop(g);
        if ok {
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
        ok
    }

    /// Bumped when augments/stats change, so callers can rebuild their DB.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
    pub fn augments(&self) -> Arc<Vec<Augment>> {
        self.lock().data.augments.clone()
    }
    pub fn items(&self) -> Arc<Items> {
        self.lock().data.items.clone()
    }
    pub fn meta(&self) -> Map<String, Value> {
        self.lock().data.meta.clone()
    }
    pub fn champions(&self) -> BTreeMap<String, Stat> {
        self.lock().data.champions.clone()
    }
    pub fn aug_global(&self, id: &str) -> Option<Stat> {
        self.lock().data.aug_global.get(id).cloned()
    }
    pub fn aug_global_len(&self) -> usize {
        self.lock().data.aug_global.len()
    }
    /// Python `patch` property.
    pub fn patch(&self) -> String {
        let g = self.lock();
        s_of(g.data.meta.get("ak_version"))
            .filter(|s| !s.is_empty())
            .or_else(|| s_of(g.data.meta.get("dd_version")).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "?".into())
    }
    /// Python `has_stats` property.
    pub fn has_stats(&self) -> bool {
        !self.lock().data.aug_global.is_empty()
    }

    /// Python `due()`.
    pub fn due(&self) -> bool {
        let g = self.lock();
        (self.clock)() - num(g.data.meta.get("checked")) >= REFRESH_MIN_SEC || g.data.augments.is_empty()
    }

    /// Python `refresh_async(force)`: `refresh` on a low-priority thread unless one runs or the last
    /// check is recent. Returns true when a thread was started.
    pub fn refresh_async(self: &Arc<Self>, force: bool) -> bool {
        if !(force || self.due()) {
            return false;
        }
        if !self.busy.lock().unwrap_or_else(|e| e.into_inner()).insert("refresh".into()) {
            return false;
        }
        let me = Arc::clone(self);
        crate::spawn_low("mayhem-store", move || {
            me.refresh(force);
            me.busy.lock().unwrap_or_else(|e| e.into_inner()).remove("refresh");
        });
        true
    }

    /// GET JSON with If-None-Match from `etags`. `Ok(None)` = 304 (unchanged).
    fn get_json(&self, meta: &mut Map<String, Value>, url: &str, use_etag: bool) -> Result<Option<Value>, String> {
        let etags = meta.entry("etags").or_insert_with(|| Value::Object(Map::new()));
        if !etags.is_object() {
            *etags = Value::Object(Map::new());
        }
        let old = if use_etag { etags.get(url).and_then(Value::as_str).map(String::from) } else { None };
        let (status, body, etag) = (self.fetch)(url, old.as_deref())?;
        if status == 304 {
            return Ok(None);
        }
        if status != 200 {
            return Err(format!("HTTP {status} {url}"));
        }
        let obj: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
        if let Some(e) = etag {
            meta.entry("etags").or_insert_with(|| Value::Object(Map::new()))[url] = Value::String(e);
        }
        Ok(Some(obj))
    }

    /// Python `refresh(force)`: check versions, download only what changed. True when anything new
    /// was stored. Network/format errors are logged and the cache stays in use. Blocking: call it
    /// from a background thread ([`Self::refresh_async`]) or the CLI only.
    pub fn refresh(&self, force: bool) -> bool {
        let mut w = self.lock().data.clone();
        let mut changed = false;
        let cached_dd = s_of(w.meta.get("dd_version"));
        let dd_ver = match self.get_json(&mut w.meta, DD_VERSIONS, false) {
            Ok(Some(Value::Array(v))) if !v.is_empty() => Some(match &v[0] {
                Value::String(s) => s.clone(),
                o => o.to_string(),
            }),
            Ok(_) => cached_dd.clone(),
            Err(e) => {
                log(&format!("[MAYHEM] Không kiểm được bản Data Dragon ({e}); dùng cache {}", cached_dd.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "trống".into())));
                cached_dd.clone()
            }
        };
        match self.get_json(&mut w.meta, AK_VERSIONS, true) {
            Ok(Some(ak)) if ak.is_object() => {
                let latest = s_of(ak.get("latest")).unwrap_or_default();
                let row = ak.get("versions").and_then(Value::as_array).and_then(|vs| {
                    vs.iter().find(|v| s_of(v.get("version")).unwrap_or_else(|| "None".into()) == latest).cloned()
                });
                if let Some(row) = row {
                    let mut nx = Map::new();
                    nx.insert("version".into(), Value::String(latest));
                    for (k, src) in [("dataPath", "dataPath"), ("resourcePath", "resourcePath"), ("dataDate", "dataDate"), ("matches", "allMatches")] {
                        nx.insert(k.into(), row.get(src).cloned().unwrap_or(Value::Null));
                    }
                    w.meta.insert("ak_next".into(), Value::Object(nx));
                }
            }
            Ok(_) => {}
            Err(e) => log(&format!(
                "[MAYHEM] Không kiểm được ARAMKit ({e}); dùng số liệu cache {}",
                s_of(w.meta.get("ak_dataPath")).filter(|s| !s.is_empty()).unwrap_or_else(|| "trống".into())
            )),
        }
        let nxt = w.meta.get("ak_next").and_then(Value::as_object).cloned().unwrap_or_default();
        let mut stats_changed = false;
        let res: Result<(), String> = (|| {
            let dd_ok = dd_ver.as_deref().is_some_and(|d| !d.is_empty());
            if dd_ok
                && (force || dd_ver != s_of(w.meta.get("dd_version")) || w.augments.is_empty() || w.items.is_empty())
            {
                changed |= self.refresh_names(&mut w, dd_ver.as_deref().unwrap_or(""), s_of(nxt.get("resourcePath")).as_deref())?;
            }
            let dp = s_of(nxt.get("dataPath")).filter(|s| !s.is_empty());
            if let Some(dp) = dp {
                if force || Some(dp.clone()) != s_of(w.meta.get("ak_dataPath")) || w.aug_global.is_empty() {
                    changed |= self.refresh_stats(&mut w, &nxt)?;
                    stats_changed = true;
                    let rp = s_of(nxt.get("resourcePath")).filter(|s| !s.is_empty());
                    if !w.augments.iter().any(|a| !a.desc_en.is_empty()) {
                        if let Some(rp) = rp {
                            let d = dd_ver.clone().filter(|s| !s.is_empty()).or_else(|| s_of(w.meta.get("dd_version"))).unwrap_or_default();
                            changed |= self.refresh_names(&mut w, &d, Some(&rp))?;
                        }
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = res {
            log(&format!("[MAYHEM] Cập nhật dữ liệu lõi lỗi ({e}); giữ cache"));
        }
        let now = (self.clock)();
        w.meta.insert("checked".into(), serde_json::json!(now));
        w.meta.insert("checked_iso".into(), Value::String(chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%z").to_string()));
        if let Err(e) = crate::save_json_compact(&self.p("meta.json"), &w.meta) {
            log(&format!("[MAYHEM] Không ghi được meta cache: {e}"));
        }
        {
            let mut g = self.lock();
            g.data = w;
            if stats_changed {
                g.champ_aug.clear();
                g.failed.clear();
            }
        }
        if changed {
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
        changed
    }

    fn refresh_names(&self, w: &mut Data, dd_ver: &str, resource_path: Option<&str>) -> Result<bool, String> {
        let have = !w.augments.is_empty();
        let mut en = self.get_json(&mut w.meta, CD_AUG_EN, have)?;
        let mut vi = self.get_json(&mut w.meta, CD_AUG_VI, have)?;
        let mut lists = self.get_json(&mut w.meta, CD_AUG_LISTS, have)?;
        let mut tips = Map::new();
        if let Some(rp) = resource_path.filter(|s| !s.is_empty()) {
            match self.get_json(&mut w.meta, &format!("{ARAMKIT_DATA}/{rp}/en-US/resources/augments.json"), false) {
                Ok(Some(Value::Object(t))) => tips = t,
                Ok(_) => {}
                Err(e) => log(&format!("[MAYHEM] Không tải được mô tả lõi ARAMKit ({e}); tag lõi sẽ ít hơn")),
            }
        }
        let mut changed = false;
        if en.is_none() && vi.is_none() && lists.is_none() && tips.is_empty() && have {
            // all 304
        } else {
            if en.is_none() || vi.is_none() || lists.is_none() {
                // partial 304: re-download without ETag
                if en.is_none() {
                    en = self.get_json(&mut w.meta, CD_AUG_EN, false)?;
                }
                if vi.is_none() {
                    vi = self.get_json(&mut w.meta, CD_AUG_VI, false)?;
                }
                if lists.is_none() {
                    lists = self.get_json(&mut w.meta, CD_AUG_LISTS, false)?;
                }
            }
            let old_desc: HashMap<String, String> = w.augments.iter().map(|a| (a.id.clone(), a.desc_en.clone())).collect();
            let n = Value::Null;
            let augs = build_augments(en.as_ref().unwrap_or(&n), vi.as_ref().unwrap_or(&n), lists.as_ref().unwrap_or(&n), &tips, &old_desc);
            if augs.is_empty() {
                return Err("cherry-augments không có lõi Mayhem nào".into());
            }
            let doc = serde_json::json!({
                "source": format!("CommunityDragon cherry-augments (en_US + vi_VN) + augment-lists KIWI; mô tả: {ARAMKIT_CREDIT}"),
                "dd_version": dd_ver, "augments": augs,
            });
            crate::save_json_compact(&self.p("augments.json"), &doc).map_err(|e| e.to_string())?;
            log(&format!("[MAYHEM] Đã cập nhật {} lõi Mayhem (Data Dragon {dd_ver})", augs.len()));
            w.augments = Arc::new(augs);
            changed = true;
        }
        if !dd_ver.is_empty() && (Some(dd_ver.to_string()) != s_of(w.meta.get("dd_version")) || w.items.is_empty()) {
            let raw = self.get_json(&mut w.meta, &format!("{}/cdn/{dd_ver}/data/en_US/item.json", crate::DDRAGON), false)?;
            if let Some(data) = raw.as_ref().and_then(|r| r.get("data")).and_then(Value::as_object).filter(|d| !d.is_empty()) {
                let items = compact_items(data);
                crate::save_json_compact(&self.p("items_en.json"), &items).map_err(|e| e.to_string())?;
                w.items = Arc::new(items);
                changed = true;
            }
        }
        w.meta.insert("dd_version".into(), if dd_ver.is_empty() { Value::Null } else { Value::String(dd_ver.into()) });
        Ok(changed)
    }

    fn refresh_stats(&self, w: &mut Data, nxt: &Map<String, Value>) -> Result<bool, String> {
        let dp = s_of(nxt.get("dataPath")).unwrap_or_default();
        let rp = s_of(nxt.get("resourcePath")).filter(|s| !s.is_empty());
        let cr = self.get_json(&mut w.meta, &format!("{ARAMKIT_DATA}/{dp}/stats/{AK_BRACKET}/champion-rankings.json"), false)?;
        let ar = self.get_json(&mut w.meta, &format!("{ARAMKIT_DATA}/{dp}/stats/{AK_BRACKET}/augment-rankings.json"), false)?;
        let mut names = Map::new();
        if let Some(rp) = &rp {
            if let Some(Value::Object(m)) = self.get_json(&mut w.meta, &format!("{ARAMKIT_DATA}/{rp}/en-US/resources/champions.json"), false)? {
                names = m;
            }
        }
        let rows = cr.as_ref().and_then(|c| c.get("rows")).and_then(Value::as_array).cloned().unwrap_or_default();
        let arows = ar.as_ref().and_then(|c| c.get("all")).and_then(Value::as_array).cloned().unwrap_or_default();
        if rows.is_empty() || arows.is_empty() {
            return Err("ARAMKit trả về bảng trống".into());
        }
        let mut champs = compact_stats(&rows, 0.5);
        for (cid, c) in champs.iter_mut() {
            let n = names.get(cid);
            c.riot_id = Some(n.and_then(|n| n.get("riotId")).and_then(Value::as_str).unwrap_or("").to_string());
            c.name = Some(n.and_then(|n| n.get("name")).and_then(Value::as_str).unwrap_or("").to_string());
        }
        let aug_g = compact_stats(&arows, weighted_base(&arows));
        crate::save_json_compact(&self.p("champions.json"), &champs).map_err(|e| e.to_string())?;
        crate::save_json_compact(&self.p("aug_global.json"), &aug_g).map_err(|e| e.to_string())?;
        // per-champion files belong to the old build: drop them
        if let Ok(rd) = std::fs::read_dir(self.folder.join("champ")) {
            for e in rd.flatten() {
                if e.path().extension().is_some_and(|x| x == "json") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        log(&format!(
            "[MAYHEM] Số liệu ARAMKit {} ({}, {} trận): {} tướng, {} lõi",
            s_of(nxt.get("version")).unwrap_or_else(|| "None".into()),
            s_of(nxt.get("dataDate")).unwrap_or_else(|| "None".into()),
            s_of(nxt.get("matches")).unwrap_or_else(|| "None".into()),
            champs.len(),
            aug_g.len()
        ));
        w.champions = champs;
        w.aug_global = aug_g;
        for (k, src) in [("ak_version", "version"), ("ak_dataDate", "dataDate"), ("ak_matches", "matches")] {
            w.meta.insert(k.into(), nxt.get(src).cloned().unwrap_or(Value::Null));
        }
        w.meta.insert("ak_dataPath".into(), Value::String(dp));
        w.meta.insert("ak_resourcePath".into(), rp.map(Value::String).unwrap_or(Value::Null));
        Ok(true)
    }

    /// Python `champion_id(name)`: Live Client championName / rawChampionName / Data Dragon id ->
    /// ARAMKit numeric id.
    pub fn champion_id(&self, name: &str) -> Option<String> {
        static RAW: OnceLock<Regex> = OnceLock::new();
        let re = RAW.get_or_init(|| Regex::new(r"^game_character_(?:displayname_)?([A-Za-z0-9]+?)(?:_Name)?$").expect("regex"));
        let raw = re.captures(name).and_then(|c| c.get(1)).map(|m| m.as_str().to_string()).unwrap_or_else(|| name.to_string());
        let f = fold_key(&raw).replace(' ', "");
        if f.is_empty() {
            return None;
        }
        let g = self.lock();
        for (cid, c) in &g.data.champions {
            let a = fold_key(c.riot_id.as_deref().unwrap_or("")).replace(' ', "");
            let b = fold_key(c.name.as_deref().unwrap_or("")).replace(' ', "");
            if f == a || f == b {
                return Some(cid.clone());
            }
        }
        None
    }

    /// Python `champion(name)` -> (ARAMKit id, stats).
    pub fn champion(&self, name: &str) -> Option<(String, Stat)> {
        let cid = self.champion_id(name)?;
        let st = self.lock().data.champions.get(&cid).cloned()?;
        Some((cid, st))
    }

    /// Python `champion_augments(name, fetch_missing)`: {aug id: stats} for one champion, or None
    /// until loaded. Missing data starts ONE background download per champion per data build (a failed
    /// download is not retried until the next build), never blocks the caller.
    pub fn champion_augments(self: &Arc<Self>, name: &str, fetch_missing: bool) -> Option<Arc<BTreeMap<String, Stat>>> {
        let cid = self.champion_id(name)?;
        let dp = {
            let g = self.lock();
            if let Some(v) = g.champ_aug.get(&cid) {
                return Some(v.clone());
            }
            s_of(g.data.meta.get("ak_dataPath"))
        };
        let d = crate::read_json(&self.folder.join("champ").join(format!("{cid}.json")));
        if let Some(d) = d.filter(|d| s_of(d.get("dataPath")) == dp) {
            if let Some(augs) = d.get("augments").filter(|a| a.is_object()) {
                if let Ok(m) = serde_json::from_value::<BTreeMap<String, Stat>>(augs.clone()) {
                    let m = Arc::new(m);
                    self.lock().champ_aug.insert(cid, m.clone());
                    return Some(m);
                }
            }
        }
        if fetch_missing && dp.is_some_and(|d| !d.is_empty()) && !self.lock().failed.contains(&cid) {
            self.fetch_champion_async(&cid);
        }
        None
    }

    fn fetch_champion_async(self: &Arc<Self>, cid: &str) {
        let key = format!("champ:{cid}");
        if !self.busy.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone()) {
            return;
        }
        let me = Arc::clone(self);
        let cid = cid.to_string();
        crate::spawn_low(&format!("mayhem-champ-{cid}"), move || {
            if me.fetch_champion(&cid).is_none() {
                me.lock().failed.insert(cid.clone());
            }
            me.busy.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
        });
    }

    /// Python `fetch_champion(cid)` (blocking).
    pub fn fetch_champion(&self, cid: &str) -> Option<Arc<BTreeMap<String, Stat>>> {
        let mut meta = self.meta();
        let dp = s_of(meta.get("ak_dataPath")).filter(|s| !s.is_empty())?;
        let url = format!("{ARAMKIT_DATA}/{dp}/stats/{AK_BRACKET}/champion-details/{cid}.json");
        let d = match self.get_json(&mut meta, &url, false) {
            Ok(d) => d,
            Err(e) => {
                log(&format!("[MAYHEM] Không tải được số liệu lõi theo tướng {cid} ({e})"));
                return None;
            }
        };
        let d = d.filter(|d| d.is_object())?;
        let base = d.get("stats").and_then(|s| s.get("winRate")).filter(|b| b.is_number()).and_then(Value::as_f64);
        let rows = d.get("augments").and_then(|a| a.get("all")).and_then(Value::as_array).cloned().unwrap_or_default();
        let stats = compact_stats(&rows, base.unwrap_or_else(|| weighted_base(&rows)));
        let doc = serde_json::json!({"dataPath": dp, "base_wr": base, "augments": stats});
        if let Err(e) = crate::save_json_compact(&self.folder.join("champ").join(format!("{cid}.json")), &doc) {
            log(&format!("[MAYHEM] Không ghi được cache tướng {cid}: {e}"));
        }
        let stats = Arc::new(stats);
        self.lock().champ_aug.insert(cid.to_string(), stats.clone());
        self.generation.fetch_add(1, Ordering::SeqCst);
        Some(stats)
    }
}

/// Python `get_store(folder)`: process-wide store (cache read once) for the default folder.
pub fn get_store(folder: &Path) -> Arc<MayhemStore> {
    static STORE: OnceLock<Mutex<Option<Arc<MayhemStore>>>> = OnceLock::new();
    let m = STORE.get_or_init(|| Mutex::new(None));
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = g.as_ref().filter(|s| s.folder == folder) {
        return s.clone();
    }
    let s = Arc::new(MayhemStore::new(folder, None, None));
    *g = Some(s.clone());
    s
}

/// `~/lol_coach_logs/mayhem/store` (Python `STORE_DIR`).
pub fn store_dir() -> PathBuf {
    lc_core::paths::mayhem_dir().join("store")
}
