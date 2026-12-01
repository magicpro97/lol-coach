//! Index building. Python `draft_search.py` lines 250-987:
//! `SCHEMA` (282), `_fts5_available` (302), `_connect` (313), `_meta_get/_meta_set` (322/327),
//! `_ddragon_version` (348, re-check every `VERSION_CHECK_EVERY` = 12 h), `_load_ddragon` (361),
//! `_champion_rows` (389), `_draft_coach_tables` (481), `_draft_coach_roles` (518),
//! `_docs_from_constants` (565), `_tier_docs` (658), `_notes_docs` (697), `_matchup_rows` (730),
//! `_sig` (775, source signature for incremental rebuild), `build_index` (790),
//! `_replace_group` (915), `_rebuild_fts` (939), `_build_vectors` (944),
//! `_hash_feats` (250) / `_h` (260).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

use crate::text::{as_role, clean, compact, fold, mechanics_of, role_table, tokens, EXTRA_ALIASES};
use crate::{kind_weight, meta_get, query_vec, DbErr, Kb, KbConfig, Resolver, StaticTables};

/// Python `SCHEMA` (line 282), verbatim.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS champions(
  id TEXT PRIMARY KEY, key INTEGER, name_vi TEXT, name_en TEXT, title_vi TEXT, title_en TEXT,
  aliases TEXT, tags TEXT, roles TEXT, range_type TEXT, attack_range REAL, damage_type TEXT,
  mechanics TEXT, info TEXT);
CREATE TABLE IF NOT EXISTS aliases(alias TEXT PRIMARY KEY, champion TEXT, prio INTEGER);
CREATE TABLE IF NOT EXISTS docs(
  id INTEGER PRIMARY KEY, champion TEXT, kind TEXT, role TEXT, vs TEXT, text TEXT, text_en TEXT,
  fold TEXT, source TEXT, sgroup TEXT, patch TEXT, weight REAL, extra TEXT);
CREATE INDEX IF NOT EXISTS docs_ch ON docs(champion);
CREATE INDEX IF NOT EXISTS docs_vs ON docs(vs);
CREATE INDEX IF NOT EXISTS docs_sg ON docs(sgroup);
CREATE TABLE IF NOT EXISTS matchups(champion TEXT, vs TEXT, role TEXT, winrate REAL, games INTEGER,
  patch TEXT, source TEXT);
CREATE TABLE IF NOT EXISTS vectors(doc_id INTEGER PRIMARY KEY, data BLOB);
CREATE TABLE IF NOT EXISTS vec_idf(h INTEGER PRIMARY KEY, idf REAL);
";
/// Python `SCHEMA_VERSION` (line 71).
pub const SCHEMA_VERSION: &str = "3";
/// Python `DDRAGON` (line 72).
pub const DDRAGON: &str = "https://ddragon.leagueoflegends.com";
/// Python `VERSION_CHECK_EVERY` (line 73), seconds.
pub const VERSION_CHECK_EVERY: f64 = 12.0 * 3600.0;

/// Result of a build (Python `build_index` returns a stats dict and logs when verbose).
#[derive(Debug, Default, Clone)]
pub struct BuildReport {
    pub champions: usize,
    pub docs: usize,
    /// Python `changed`: source groups re-ingested, in build order.
    pub rebuilt_groups: Vec<String>,
    pub fts5: bool,
    /// A vector backend other than "off" is active.
    pub vectors: bool,
    pub build_seconds: f64,
}

// ------------------------------------------------------------------ hashing helpers

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}
static CRC: [u32; 256] = crc_table();

/// `zlib.crc32` (IEEE).
pub fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for b in data {
        c = CRC[((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

/// Python `_h(feat)` (line 260): 20-bit feature hash, identical to Python so a Python-built
/// `vec_idf` / `vectors` table is usable from Rust.
pub fn h(feat: &str) -> u32 {
    crc32(feat.as_bytes()) & 0xFFFFF
}

/// Python `_hash_feats(text_f)` (line 250): word + char-trigram feature counts, in first-seen
/// order (Python `Counter` insertion order).
pub fn hash_feats(text_folded: &str) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = Vec::new();
    let mut pos: HashMap<String, usize> = HashMap::new();
    let mut add = |f: String| {
        if let Some(&i) = pos.get(&f) {
            out[i].1 += 1;
        } else {
            pos.insert(f.clone(), out.len());
            out.push((f, 1));
        }
    };
    for w in tokens(text_folded) {
        add(format!("w:{w}"));
        let p: Vec<char> = format!("#{w}#").chars().collect();
        for i in 0..p.len().saturating_sub(2) {
            add(p[i..i + 3].iter().collect());
        }
    }
    out
}

/// FNV-1a 64 (stable signature hash; Python used sha1 over different inputs, so Python and Rust
/// signatures never match and each side re-ingests once after the other built).
fn fnv(parts: &[&[u8]]) -> String {
    let mut x: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in *p {
            x ^= *b as u64;
            x = x.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{x:016x}")
}

/// Python `_sig(paths)` (line 775): path|size|int(mtime) per file.
fn sig(paths: &[PathBuf]) -> String {
    let mut s = String::new();
    for p in paths {
        match std::fs::metadata(p) {
            Ok(m) => {
                let mt = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                s.push_str(&format!("{}|{}|{};", p.display(), m.len(), mt));
            }
            Err(_) => s.push_str(&format!("{}|-;", p.display())),
        }
    }
    fnv(&[s.as_bytes()])
}

/// Signature of the draft tables (replaces Python's `_sig([draft_coach.py])`).
fn tables_sig(t: &StaticTables) -> String {
    let s = serde_json::to_string(&json!({
        "counters": t.counters, "combos": t.combos, "roles": t.roles,
    }))
    .unwrap_or_default();
    format!("tables:{}", fnv(&[s.as_bytes()]))
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

// ------------------------------------------------------------------ storage

/// Python `_fts5_available` (line 302).
fn fts5_available(conn: &Connection, cfg: &KbConfig) -> bool {
    if cfg.force_no_fts {
        return false;
    }
    conn.execute_batch("CREATE VIRTUAL TABLE IF NOT EXISTS temp._fts5probe USING fts5(x); DROP TABLE temp._fts5probe;")
        .is_ok()
}

/// Python `_connect` (line 313).
fn connect(cfg: &KbConfig) -> lc_core::Result<Connection> {
    if let Some(d) = cfg.db_path.parent() {
        if !d.as_os_str().is_empty() {
            std::fs::create_dir_all(d)?;
        }
    }
    let conn = Connection::open(&cfg.db_path).db()?;
    // journal_mode returns a row; query it instead of execute
    let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0)).db()?;
    conn.execute_batch(SCHEMA).db()?;
    Ok(conn)
}

/// Python `_meta_set` (line 327).
fn meta_set(conn: &Connection, k: &str, v: &str) -> lc_core::Result<()> {
    conn.execute("INSERT OR REPLACE INTO meta(key,value) VALUES(?,?)", params![k, v]).db()?;
    Ok(())
}

// ------------------------------------------------------------------ Data Dragon

/// Python `_http_json` (line 332).
fn http_json(url: &str, timeout_s: u64) -> lc_core::Result<(Value, Vec<u8>)> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_s))
        .user_agent("lol-coach-draft-search/1")
        .build()
        .map_err(|e| lc_core::Error::Http(e.to_string()))?;
    let r = client.get(url).send().and_then(|r| r.error_for_status()).map_err(|e| lc_core::Error::Http(e.to_string()))?;
    let bytes = r.bytes().map_err(|e| lc_core::Error::Http(e.to_string()))?.to_vec();
    Ok((serde_json::from_slice(&bytes)?, bytes))
}

fn ver_key(v: &str) -> Vec<u64> {
    v.split('.').map(|x| if !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()) { x.parse().unwrap_or(0) } else { 0 }).collect()
}

/// Python `_cached_versions` (line 338): newest first.
fn cached_versions(cfg: &KbConfig) -> Vec<String> {
    let mut vs: Vec<String> = std::fs::read_dir(cfg.cache_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.strip_prefix("vi_VN_championFull_")
                        .and_then(|r| r.strip_suffix(".json"))
                        .filter(|v| !v.is_empty())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    vs.sort_by(|a, b| ver_key(b).cmp(&ver_key(a)));
    vs
}

/// Python `_ddragon_version` (line 348).
fn ddragon_version(conn: &Connection, cfg: &KbConfig, force: bool) -> lc_core::Result<Option<String>> {
    let cached = cached_versions(cfg);
    let last: f64 = meta_get(conn, "last_version_check").and_then(|s| s.parse().ok()).unwrap_or(0.0);
    if cfg.offline || (!force && !cached.is_empty() && now() - last < VERSION_CHECK_EVERY) {
        return Ok(cached.first().cloned());
    }
    match http_json(&format!("{DDRAGON}/api/versions.json"), 10) {
        Ok((v, _)) => match v.get(0).and_then(Value::as_str) {
            Some(ver) => {
                meta_set(conn, "last_version_check", &format!("{}", now()))?;
                Ok(Some(ver.to_string()))
            }
            None => Ok(cached.first().cloned()),
        },
        Err(_) => Ok(cached.first().cloned()),
    }
}

#[derive(Default)]
struct DdData {
    vi: Option<serde_json::Map<String, Value>>,
    en: Option<serde_json::Map<String, Value>>,
}

/// Python `_load_ddragon` (line 361): championFull vi_VN + en_US, downloaded once into the cache.
fn load_ddragon(cfg: &KbConfig, version: &str) -> DdData {
    let mut out = DdData::default();
    let cache = cfg.cache_dir();
    let _ = std::fs::create_dir_all(&cache);
    for loc in ["vi_VN", "en_US"] {
        let mut p = cache.join(format!("{loc}_championFull_{version}.json"));
        if !p.exists() && loc == "en_US" {
            let alt = cfg.draft_dir.join(format!("ddragon_championFull_{version}.json"));
            if alt.exists() {
                p = alt;
            }
        }
        if !p.exists() {
            if cfg.offline {
                continue;
            }
            let url = format!("{DDRAGON}/cdn/{version}/data/{loc}/championFull.json");
            match http_json(&url, 60) {
                Ok((_, bytes)) => {
                    let tmp = p.with_extension("json.tmp");
                    if let Err(e) = std::fs::write(&tmp, &bytes).and_then(|_| std::fs::rename(&tmp, &p)) {
                        lc_log::log(&format!("[draft_search] Data Dragon {loc} cache write failed: {e}"));
                        continue;
                    }
                }
                Err(e) => {
                    lc_log::log(&format!("[draft_search] Data Dragon {loc} download failed: {e}"));
                    continue;
                }
            }
        }
        let data = std::fs::read(&p)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("data").and_then(Value::as_object).cloned())
            .unwrap_or_default();
        if loc == "vi_VN" {
            out.vi = Some(data);
        } else {
            out.en = Some(data);
        }
    }
    out
}

// ------------------------------------------------------------------ doc builders

/// One row for `docs` before insertion (Python's doc dicts).
#[derive(Debug, Clone, Default)]
pub(crate) struct NewDoc {
    pub champion: String,
    pub kind: String,
    pub role: Option<String>,
    pub vs: Option<String>,
    pub text: String,
    pub text_en: String,
    pub source: String,
    pub sgroup: String,
    pub patch: Option<String>,
    pub extra: Option<String>,
}

struct ChampRow {
    id: String,
    key: i64,
    name_vi: String,
    name_en: String,
    title_vi: String,
    title_en: String,
    /// insertion-ordered (alias, prio), first prio wins (Python `setdefault`)
    aliases: Vec<(String, i64)>,
    tags: Vec<String>,
    roles: Vec<String>,
    range_type: &'static str,
    attack_range: f64,
    damage_type: &'static str,
    mechanics: Vec<&'static str>,
    info: Value,
}

fn truthy_obj(v: Option<&Value>) -> Option<&Value> {
    v.filter(|x| x.as_object().map(|o| !o.is_empty()).unwrap_or(false))
}

fn s_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Python `str(x)` for JSON scalars.
pub(crate) fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                format!("{:?}", n.as_f64().unwrap_or(0.0))
            }
        }
        other => other.to_string(),
    }
}

fn num(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        Some(Value::Bool(b)) => *b as i32 as f64,
        _ => 0.0,
    }
}

fn str_list(v: Option<&Value>) -> Vec<&str> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default()
}

/// Python `_champion_rows(dd, version, role_override)` (line 389).
fn champion_rows(dd: &DdData, version: &str, role_override: &HashMap<String, Vec<String>>) -> (Vec<ChampRow>, Vec<NewDoc>) {
    static WORD_SPLIT: OnceLock<Regex> = OnceLock::new();
    let word_split = WORD_SPLIT.get_or_init(|| Regex::new("[^A-Za-z0-9À-ỹđĐ]+").expect("regex"));
    let empty = serde_json::Map::new();
    let vi = dd.vi.as_ref().unwrap_or(&empty);
    let en = dd.en.as_ref().unwrap_or(&empty);
    let mut ids: Vec<&String> = vi.keys().chain(en.keys()).collect();
    ids.sort();
    ids.dedup();
    let empty_v = json!({});
    let mut champs = Vec::new();
    let mut docs = Vec::new();
    for cid in ids {
        let cv = truthy_obj(vi.get(cid)).or_else(|| en.get(cid)).unwrap_or(&empty_v);
        let ce = truthy_obj(en.get(cid)).or_else(|| vi.get(cid)).unwrap_or(&empty_v);
        let info = ce.get("info").cloned().unwrap_or_else(|| json!({}));
        let rng = num(ce.get("stats").and_then(|s| s.get("attackrange")));
        let atk = num(info.get("attack"));
        let mag = num(info.get("magic"));
        let dmg = if mag >= atk + 3.0 { "AP" } else if atk >= mag + 3.0 { "AD" } else { "hybrid" };
        let tags: Vec<String> = str_list(ce.get("tags")).into_iter().map(str::to_string).collect();
        let mut roles: Vec<String> = role_override
            .get(&cid.to_lowercase())
            .filter(|r| !r.is_empty())
            .cloned()
            .or_else(|| role_table().get(cid.as_str()).cloned())
            .unwrap_or_default();
        if roles.is_empty() {
            let heur = |t: &str| match t {
                "Marksman" => Some("BOTTOM"),
                "Support" => Some("UTILITY"),
                "Mage" | "Assassin" => Some("MIDDLE"),
                "Fighter" | "Tank" => Some("TOP"),
                _ => None,
            };
            roles = tags.first().and_then(|t| heur(t)).map(|r| vec![r.to_string()]).unwrap_or_else(|| vec!["TOP".into()]);
        }
        let mut all_en: Vec<String> = Vec::new();
        let mut all_vi: Vec<String> = Vec::new();
        let name_vi = cv.get("name").and_then(Value::as_str).unwrap_or(cid).to_string();
        let name_en = ce.get("name").and_then(Value::as_str).unwrap_or(cid).to_string();
        let prefix = name_vi.clone();
        let doc = |kind: &str, text: String, text_en: String, extra: Option<String>| NewDoc {
            champion: cid.clone(),
            kind: kind.into(),
            text,
            text_en,
            source: "ddragon".into(),
            sgroup: "ddragon".into(),
            patch: Some(version.to_string()),
            extra,
            ..Default::default()
        };
        // passive
        let pas_e = ce.get("passive").unwrap_or(&empty_v);
        let pas_v = cv.get("passive").unwrap_or(&empty_v);
        let (pe, pv) = (clean(s_of(pas_e, "description")), clean(s_of(pas_v, "description")));
        if !pe.is_empty() || !pv.is_empty() {
            docs.push(doc(
                "passive",
                format!("{prefix} - Nội tại {}: {pv}", s_of(pas_v, "name")),
                format!("{name_en} - Passive {}: {pe}", s_of(pas_e, "name")),
                None,
            ));
            all_en.push(pe);
            all_vi.push(pv);
        }
        let sp_e = ce.get("spells").and_then(Value::as_array).cloned().unwrap_or_default();
        let sp_v = cv.get("spells").and_then(Value::as_array).cloned().unwrap_or_default();
        for i in 0..sp_e.len().max(sp_v.len()) {
            let se = sp_e.get(i).unwrap_or(&empty_v);
            let sv = sp_v.get(i).unwrap_or(se);
            let (de, dv) = (clean(s_of(se, "description")), clean(s_of(sv, "description")));
            let cd = se.get("cooldownBurn").map(py_str).unwrap_or_default();
            let rg = se.get("rangeBurn").map(py_str).unwrap_or_default();
            let k = if i < 4 { "QWER"[i..i + 1].to_string() } else { i.to_string() };
            let meta = if cd.is_empty() { String::new() } else { format!(" (hồi chiêu {cd}s, tầm {rg})") };
            docs.push(doc(
                "spell",
                format!("{prefix} - {k} {}{meta}: {dv}", s_of(sv, "name")),
                format!("{name_en} - {k} {}: {de}", s_of(se, "name")),
                Some(json!({"key": k, "cooldown": cd, "range": rg}).to_string()),
            ));
            all_en.push(de);
            all_vi.push(dv);
        }
        for kind in ["enemytips", "allytips"] {
            let tv = str_list(cv.get(kind));
            let te = str_list(ce.get(kind));
            for i in 0..tv.len().max(te.len()) {
                let a = tv.get(i).map(|s| clean(s)).unwrap_or_default();
                let b = te.get(i).map(|s| clean(s)).unwrap_or_default();
                let shown = if a.is_empty() { b.clone() } else { a };
                docs.push(doc(&kind[..kind.len() - 1], format!("{prefix}: {shown}"), format!("{name_en}: {b}"), None));
            }
        }
        let mech = mechanics_of(&all_en.join(" "), &fold(&all_vi.join(" ")));
        // alias set
        let mut al: Vec<(String, i64)> = Vec::new();
        let mut setdefault = |a: String, pr: i64| {
            if !al.iter().any(|(x, _)| *x == a) {
                al.push((a, pr));
            }
        };
        for s in [cid.as_str(), name_en.as_str(), name_vi.as_str()] {
            setdefault(compact(s), 0);
            setdefault(fold(s).trim().to_string(), 0);
        }
        for s in [name_en.as_str(), name_vi.as_str()] {
            for w in word_split.split(s) {
                let c = compact(w);
                if c.chars().count() >= 3 {
                    setdefault(c, 2);
                }
            }
        }
        champs.push(ChampRow {
            id: cid.clone(),
            key: ce.get("key").map(|k| num(Some(k)) as i64).unwrap_or(0),
            name_vi: name_vi.clone(),
            name_en: name_en.clone(),
            title_vi: s_of(cv, "title").to_string(),
            title_en: s_of(ce, "title").to_string(),
            aliases: al,
            tags,
            roles,
            range_type: if rng >= 300.0 { "ranged" } else { "melee" },
            attack_range: rng,
            damage_type: dmg,
            mechanics: mech,
            info,
        });
    }
    (champs, docs)
}

/// Python `_draft_coach_roles` (line 518): `{lowercase alnum name: [roles]}`.
fn draft_coach_roles(t: &StaticTables) -> HashMap<String, Vec<String>> {
    let code = |c: char| match c {
        'T' => Some("TOP"),
        'J' => Some("JUNGLE"),
        'M' => Some("MIDDLE"),
        'B' => Some("BOTTOM"),
        'S' => Some("UTILITY"),
        _ => None,
    };
    let mut out = HashMap::new();
    for (name, roles) in &t.roles {
        let mut rs: Vec<String> = Vec::new();
        for r in roles {
            if let Some(x) = as_role(r) {
                rs.push(x.to_string());
            } else if !r.is_empty() && r.chars().all(|c| code(c).is_some()) {
                rs.extend(r.chars().filter_map(code).map(str::to_string));
            }
        }
        if !rs.is_empty() {
            let key: String = name.to_lowercase().chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).collect();
            out.insert(key, rs);
        }
    }
    out
}

/// Python `_draft_coach_tables` (line 481) as reached through `_docs_from_constants` (565) for the
/// real draft_coach.py (its other COUNTER/COMBO/TIER literals are empty or not literal).
fn draft_tables_docs(t: &StaticTables, res: &Resolver) -> Vec<NewDoc> {
    let source = "draft_coach.py";
    let mut docs = Vec::new();
    let mut add = |kind: &str, champ: String, text: String, role: Option<String>, vs: Option<String>| {
        docs.push(NewDoc {
            champion: champ,
            kind: kind.into(),
            role,
            vs,
            text,
            source: source.into(),
            sgroup: source.into(),
            ..Default::default()
        })
    };
    for (role, enemy, pick, why) in &t.counters {
        let e = res.exact(enemy);
        let role = as_role(role).map(str::to_string);
        if let (Some(e), Some(c)) = (e, res.exact(pick.trim())) {
            let rtxt = role.as_ref().map(|r| format!(" ({r})")).unwrap_or_default();
            add("counter_note", c.clone(), format!("{c} khắc chế {e}{rtxt}: {}", why.trim()), role.clone(), Some(e));
        }
    }
    for (a, b, mech, how) in &t.combos {
        if let (Some(a), Some(b)) = (res.exact(a.trim()), res.exact(b.trim())) {
            let txt = format!("Combo {a} + {b} ({}): {}", mech.trim(), how.trim());
            add("combo", a.clone(), txt.clone(), None, Some(b.clone()));
            add("combo", b, txt, None, Some(a));
        }
    }
    docs
}

/// Python `_tier_docs(val, res, source)` (line 658).
pub(crate) fn tier_docs(val: &Value, res: &Resolver, source: &str) -> Vec<NewDoc> {
    static TIER_KEY: OnceLock<Regex> = OnceLock::new();
    let tier_key = TIER_KEY.get_or_init(|| Regex::new(r"(?i)^(?:[SABCD][+\-]?|tier ?\d)$").expect("regex"));
    let mut out = Vec::new();
    fn add(out: &mut Vec<NewDoc>, source: &str, champ: String, tier: String, role: Option<String>) {
        let rtxt = role.as_ref().map(|r| format!(" ở {r}")).unwrap_or_default();
        out.push(NewDoc {
            text: format!("{champ} xếp hạng meta {tier}{rtxt}"),
            champion: champ,
            kind: "meta_tier".into(),
            role,
            source: source.into(),
            sgroup: source.into(),
            extra: Some(json!({ "tier": tier }).to_string()),
            ..Default::default()
        });
    }
    fn walk(v: &Value, role: Option<String>, tier: Option<String>, res: &Resolver, re: &Regex, source: &str, out: &mut Vec<NewDoc>) {
        let ex = |x: Option<&Value>| x.and_then(Value::as_str).and_then(|s| res.exact(s));
        match v {
            Value::Object(m) => {
                if m.contains_key("champion") || m.contains_key("name") {
                    let name = m.get("champion").filter(|x| py_truthy(x)).or_else(|| m.get("name"));
                    if let Some(c) = ex(name) {
                        let t = match m.get("tier") {
                            Some(x) if py_truthy(x) => py_str(x),
                            Some(_) => "?".into(),
                            None => tier.clone().unwrap_or_else(|| "?".into()),
                        };
                        let r = m.get("role").and_then(Value::as_str).and_then(as_role).map(str::to_string).or(role);
                        add(out, source, c, t, r);
                    }
                    return;
                }
                for (k, x) in m {
                    let r = as_role(k);
                    let c = res.exact(k);
                    if let Some(r) = r {
                        walk(x, Some(r.to_string()), tier.clone(), res, re, source, out);
                    } else if c.is_some() && matches!(x, Value::String(_) | Value::Number(_) | Value::Bool(_)) {
                        add(out, source, c.unwrap_or_default(), py_str(x), role.clone());
                    } else if c.is_some() && x.is_object() {
                        let mut y = x.as_object().cloned().unwrap_or_default();
                        y.insert("champion".into(), Value::String(k.clone()));
                        walk(&Value::Object(y), role.clone(), tier.clone(), res, re, source, out);
                    } else if re.is_match(k.trim()) {
                        walk(x, role.clone(), Some(k.trim().to_uppercase()), res, re, source, out);
                    } else if x.is_object() || x.is_array() {
                        walk(x, role.clone(), tier.clone(), res, re, source, out);
                    }
                }
            }
            Value::Array(a) => {
                for x in a {
                    match x.as_str().and_then(|s| res.exact(s)) {
                        Some(c) => add(out, source, c, tier.clone().unwrap_or_else(|| "?".into()), role.clone()),
                        None => walk(x, role.clone(), tier.clone(), res, re, source, out),
                    }
                }
            }
            _ => {}
        }
    }
    walk(val, None, None, res, tier_key, source, &mut out);
    out
}

/// Python truthiness of a JSON value.
fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python `_notes_docs(path, res)` (line 697).
fn notes_docs(path: &Path, res: &Resolver) -> Vec<NewDoc> {
    static ROLE_RE: OnceLock<Regex> = OnceLock::new();
    let role_re = ROLE_RE.get_or_init(|| Regex::new(r"\[([^\]]+)\]").expect("regex"));
    let mut docs = Vec::new();
    let Ok(raw) = std::fs::read_to_string(path) else { return docs };
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    for ln in raw.lines() {
        let s = ln.trim().trim_start_matches(['-', '*']).trim();
        if s.is_empty() || s.starts_with('#') || !s.contains(':') {
            continue;
        }
        let (head, text) = s.split_once(':').unwrap_or((s, ""));
        let text = text.trim();
        let mut head = head.to_string();
        let mut role = None;
        if let Some(m) = role_re.captures(&head.clone()) {
            role = as_role(&m[1]).map(str::to_string);
            let all = m.get(0).expect("group 0");
            head = format!("{}{}", &head[..all.start()], &head[all.end()..]);
        }
        if let Some((a, b)) = head.split_once('>') {
            if let (Some(ca), Some(cb)) = (res.fuzzy(a.trim(), 0.72), res.fuzzy(b.trim(), 0.72)) {
                docs.push(NewDoc {
                    text: format!("{ca} khắc chế {cb}: {text}"),
                    champion: ca,
                    kind: "counter_note".into(),
                    role,
                    vs: Some(cb),
                    source: "notes.md".into(),
                    sgroup: "notes".into(),
                    ..Default::default()
                });
            }
            continue;
        }
        if let Some(c) = res.fuzzy(head.trim(), 0.72) {
            if !text.is_empty() {
                docs.push(NewDoc {
                    text: format!("{c}: {text}"),
                    champion: c,
                    kind: "note".into(),
                    role,
                    source: "notes.md".into(),
                    sgroup: "notes".into(),
                    ..Default::default()
                });
            }
        }
    }
    docs
}

type MatchupRow = (String, String, Option<String>, f64, i64, String, String);

fn py_int(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        Some(Value::Bool(b)) => *b as i64,
        _ => 0,
    }
}

/// Python `_matchup_rows(paths, res)` (line 730).
fn matchup_rows(paths: &[PathBuf], res: &Resolver) -> (Vec<MatchupRow>, Vec<NewDoc>) {
    let mut rows = Vec::new();
    let mut docs = Vec::new();
    for p in paths {
        let Some(data) = std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { continue };
        let base = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (mut items, min_games) = match &data {
            Value::Object(m) => (m.get("matchups").cloned().unwrap_or(Value::Array(vec![])), py_int(m.get("min_games"))),
            other => (other.clone(), 0),
        };
        if let Value::Object(by_role) = &items {
            // draft_coach.py format: {ROLE: {enemy: {my_pick: {winrate, games}}}}
            let mut flat = Vec::new();
            for (role, enemies) in by_role {
                let Some(enemies) = enemies.as_object() else { continue };
                for (enemy, mine) in enemies {
                    let Some(mine) = mine.as_object() else { continue };
                    for (cand, row) in mine {
                        if let Some(row) = row.as_object() {
                            let mut r = row.clone();
                            let patch = row.get("patch").filter(|x| py_truthy(x)).cloned().or_else(|| data.get("patch").cloned());
                            r.insert("champion".into(), Value::String(cand.clone()));
                            r.insert("vs".into(), Value::String(enemy.clone()));
                            r.insert("role".into(), Value::String(role.clone()));
                            r.insert("patch".into(), patch.unwrap_or(Value::Null));
                            flat.push(Value::Object(r));
                        }
                    }
                }
            }
            items = Value::Array(flat);
        }
        let Some(items) = items.as_array() else { continue };
        for m in items {
            let Some(m) = m.as_object() else { continue };
            let a = res.fuzzy(&m.get("champion").map(py_str).unwrap_or_default(), 0.72);
            let b = res.fuzzy(&m.get("vs").map(py_str).unwrap_or_default(), 0.72);
            let wr = match m.get("winrate") {
                Some(Value::Number(n)) => n.as_f64(),
                Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
                Some(Value::Bool(b)) => Some(*b as i32 as f64),
                _ => None,
            };
            let Some(mut wr) = wr else { continue };
            if wr > 1.0 {
                wr /= 100.0;
            }
            let (Some(a), Some(b)) = (a, b) else { continue };
            let role = m.get("role").and_then(Value::as_str).and_then(as_role).map(str::to_string);
            let games = py_int(m.get("games"));
            if games < min_games {
                continue;
            }
            let patch = m.get("patch").filter(|x| py_truthy(x)).map(py_str).unwrap_or_default();
            let rtxt = role.as_ref().map(|r| format!(" ({r})")).unwrap_or_default();
            let ptxt = if patch.is_empty() { String::new() } else { format!(" (patch {patch})") };
            docs.push(NewDoc {
                champion: a.clone(),
                kind: "matchup".into(),
                role: role.clone(),
                vs: Some(b.clone()),
                text: format!("{a} đối đầu {b}{rtxt}: tỉ lệ thắng {:.1}% qua {games} trận{ptxt}", wr * 100.0),
                text_en: format!("{a} vs {b} winrate"),
                source: base.clone(),
                sgroup: "matchups".into(),
                patch: Some(patch.clone()),
                extra: Some(json!({"winrate": wr, "games": games}).to_string()),
            });
            rows.push((a, b, role, wr, games, patch, base.clone()));
        }
    }
    (rows, docs)
}

// ------------------------------------------------------------------ build

static BUILD_LOCK: Mutex<()> = Mutex::new(());

/// Python `build_index(force, vectors, verbose)` (line 790). Incremental: only source groups whose
/// signature changed are replaced (test `TIncremental`). Data Dragon is re-ingested only when its
/// version (checked online at most every 12 h, never when `cfg.offline`) or the draft tables
/// change. Blocking (network + SQLite): call it off the hot path. Vector backend = `cfg.vectors`.
pub fn build_index(cfg: &KbConfig, tables: &StaticTables, force: bool) -> lc_core::Result<BuildReport> {
    let t0 = std::time::Instant::now();
    let changed = {
        let _g = BUILD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut conn = connect(cfg)?;
        let changed = build_locked(&mut conn, cfg, tables, force)?;
        if !changed.is_empty() {
            conn.execute_batch("VACUUM").db()?;
        }
        changed
    };
    Kb::reset_shared();
    let st = crate::search::stats_at(&cfg.db_path);
    let n = |k: &str| st.get(k).and_then(Value::as_u64).unwrap_or(0) as usize;
    let rep = BuildReport {
        champions: n("champions"),
        docs: n("docs"),
        fts5: st.get("fts5").and_then(Value::as_bool).unwrap_or(false),
        vectors: st.get("vector_backend").and_then(Value::as_str).map(|b| b != "off").unwrap_or(false),
        rebuilt_groups: changed,
        build_seconds: (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
    };
    if !rep.rebuilt_groups.is_empty() {
        lc_log::log(&format!(
            "[draft_search] index built: {} champions, {} docs, changed {:?}, {:.2}s",
            rep.champions, rep.docs, rep.rebuilt_groups, rep.build_seconds
        ));
    }
    Ok(rep)
}

fn build_locked(conn: &mut Connection, cfg: &KbConfig, tables: &StaticTables, mut force: bool) -> lc_core::Result<Vec<String>> {
    if meta_get(conn, "schema").as_deref() != Some(SCHEMA_VERSION) {
        force = true;
    }
    let fts = fts5_available(conn, cfg);
    let tx = conn.transaction().db()?;
    if fts {
        tx.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(fold, raw, tokenize='unicode61 remove_diacritics 0')",
        )
        .db()?;
    }
    if force {
        for t in ["docs", "champions", "aliases", "matchups", "vectors", "vec_idf"] {
            tx.execute_batch(&format!("DELETE FROM {t}")).db()?;
        }
        if fts {
            tx.execute_batch("DELETE FROM docs_fts").db()?;
        }
        tx.execute_batch("DELETE FROM meta WHERE key LIKE 'sig_%'").db()?;
    }
    let mut changed: Vec<String> = Vec::new();
    let version = ddragon_version(&tx, cfg, force)?;
    if let Some(version) = version.as_deref() {
        let dd_sig = format!("{version}|{}", tables_sig(tables));
        if meta_get(&tx, "sig_ddragon").as_deref() != Some(dd_sig.as_str()) {
            let dd = load_ddragon(cfg, version);
            let has = |m: &Option<serde_json::Map<String, Value>>| m.as_ref().map(|x| !x.is_empty()).unwrap_or(false);
            if has(&dd.vi) || has(&dd.en) {
                let (champs, ddocs) = champion_rows(&dd, version, &draft_coach_roles(tables));
                tx.execute_batch("DELETE FROM champions; DELETE FROM aliases;").db()?;
                {
                    let mut ins = tx.prepare("INSERT INTO champions VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)").db()?;
                    for c in &champs {
                        let mut al: Vec<&str> = c.aliases.iter().map(|(a, _)| a.as_str()).collect();
                        al.sort_unstable();
                        ins.execute(params![
                            c.id,
                            c.key,
                            c.name_vi,
                            c.name_en,
                            c.title_vi,
                            c.title_en,
                            serde_json::to_string(&al)?,
                            serde_json::to_string(&c.tags)?,
                            serde_json::to_string(&c.roles)?,
                            c.range_type,
                            c.attack_range,
                            c.damage_type,
                            serde_json::to_string(&c.mechanics)?,
                            c.info.to_string(),
                        ])
                        .db()?;
                    }
                }
                // alias -> (champion, prio): lowest prio wins, first champion on ties
                let mut amap: Vec<(String, String, i64)> = Vec::new();
                let mut apos: HashMap<String, usize> = HashMap::new();
                for c in &champs {
                    for (a, pr) in &c.aliases {
                        if a.is_empty() {
                            continue;
                        }
                        match apos.get(a) {
                            None => {
                                apos.insert(a.clone(), amap.len());
                                amap.push((a.clone(), c.id.clone(), *pr));
                            }
                            Some(&i) if amap[i].2 > *pr => amap[i] = (a.clone(), c.id.clone(), *pr),
                            _ => {}
                        }
                    }
                }
                // ambiguous low-priority word aliases are dropped
                let mut wordc: HashMap<&str, usize> = HashMap::new();
                for c in &champs {
                    for (a, pr) in &c.aliases {
                        if *pr == 2 {
                            *wordc.entry(a.as_str()).or_default() += 1;
                        }
                    }
                }
                let ids: HashSet<&str> = champs.iter().map(|c| c.id.as_str()).collect();
                {
                    let mut ins = tx.prepare("INSERT OR REPLACE INTO aliases VALUES(?,?,?)").db()?;
                    for (a, cid, pr) in &amap {
                        if *pr == 2 && wordc.get(a.as_str()).copied().unwrap_or(0) > 1 {
                            continue;
                        }
                        ins.execute(params![a, cid, pr]).db()?;
                    }
                    let mut ign = tx.prepare("INSERT OR IGNORE INTO aliases VALUES(?,?,1)").db()?;
                    for (a, cid) in EXTRA_ALIASES {
                        if ids.contains(cid) {
                            ign.execute(params![a, cid]).db()?;
                        }
                    }
                }
                replace_group(&tx, "ddragon", &ddocs, fts)?;
                meta_set(&tx, "sig_ddragon", &dd_sig)?;
                meta_set(&tx, "ddragon_version", version)?;
                changed.push("ddragon".into());
            }
        }
    }
    let res = Resolver::from_db(&tx)?;
    if !res.is_empty() {
        let ddv = || meta_get(&tx, "ddragon_version").unwrap_or_default();
        for group in ["draft_coach", "meta_tiers", "notes"] {
            let src_sig = match group {
                "draft_coach" => tables_sig(tables),
                "meta_tiers" => sig(&[cfg.meta_tiers_path()]),
                _ => sig(&[cfg.notes_path()]),
            };
            let s = format!("{src_sig}|{}", ddv());
            if meta_get(&tx, &format!("sig_{group}")).as_deref() != Some(s.as_str()) {
                let mut docs = match group {
                    "draft_coach" => draft_tables_docs(tables, &res),
                    "meta_tiers" => {
                        let v = std::fs::read(cfg.meta_tiers_path())
                            .ok()
                            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                            .unwrap_or(Value::Null);
                        tier_docs(&v, &res, "meta_tiers.json")
                    }
                    _ => notes_docs(&cfg.notes_path(), &res),
                };
                for d in &mut docs {
                    d.sgroup = group.to_string();
                }
                replace_group(&tx, group, &docs, fts)?;
                meta_set(&tx, &format!("sig_{group}"), &s)?;
                changed.push(group.to_string());
            }
        }
        let mpaths = cfg.matchups_paths();
        let s = format!("{}|{}", sig(&mpaths), ddv());
        if meta_get(&tx, "sig_matchups").as_deref() != Some(s.as_str()) {
            let (rows, docs) = matchup_rows(&mpaths, &res);
            tx.execute_batch("DELETE FROM matchups").db()?;
            {
                let mut ins = tx.prepare("INSERT INTO matchups VALUES(?,?,?,?,?,?,?)").db()?;
                for r in &rows {
                    ins.execute(params![r.0, r.1, r.2, r.3, r.4, r.5, r.6]).db()?;
                }
            }
            replace_group(&tx, "matchups", &docs, fts)?;
            meta_set(&tx, "sig_matchups", &s)?;
            changed.push("matchups".into());
        }
    }
    // vectors
    let wanted = cfg.vectors.as_str();
    let backend_prev = meta_get(&tx, "vec_backend");
    let fts_meta_ok = meta_get(&tx, "fts").as_deref() == Some("1");
    if !changed.is_empty() || backend_prev.as_deref() != Some(wanted) || (fts && !fts_meta_ok) {
        let used = build_vectors(&tx, wanted)?;
        meta_set(&tx, "vec_backend", &used)?;
    }
    if fts && !fts_meta_ok {
        tx.execute_batch("DELETE FROM docs_fts; INSERT INTO docs_fts(rowid, fold, raw) SELECT id, fold, lower(text) FROM docs;")
            .db()?;
    }
    meta_set(&tx, "fts", if fts { "1" } else { "0" })?;
    meta_set(&tx, "schema", SCHEMA_VERSION)?;
    if !changed.is_empty() {
        // Python time.strftime("%Y-%m-%d %H:%M:%S") (local time) and "%f" % time.time()
        let ts = lc_log::ts();
        let built_at = ts.get(..19).unwrap_or(&ts).replacen('T', " ", 1);
        meta_set(&tx, "built_at", &built_at)?;
        meta_set(&tx, "build_id", &format!("{:.6}", now()))?;
    }
    tx.commit().db()?;
    Ok(changed)
}

/// Python `_replace_group` (line 915).
fn replace_group(conn: &Connection, group: &str, docs: &[NewDoc], fts: bool) -> lc_core::Result<()> {
    let ids: Vec<i64> = query_vec(conn, "SELECT id FROM docs WHERE sgroup=?", [group], |r| r.get(0)).db()?;
    if !ids.is_empty() {
        let mut dv = conn.prepare("DELETE FROM vectors WHERE doc_id=?").db()?;
        for i in &ids {
            dv.execute([i]).db()?;
        }
        if fts {
            let mut df = conn.prepare("DELETE FROM docs_fts WHERE rowid=?").db()?;
            for i in &ids {
                df.execute([i]).db()?;
            }
        }
        conn.execute("DELETE FROM docs WHERE sgroup=?", [group]).db()?;
    }
    let names: HashMap<String, (String, String)> = query_vec(conn, "SELECT id, name_vi, name_en FROM champions", [], |r| {
        Ok((
            r.get::<_, String>(0)?,
            (r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get::<_, Option<String>>(2)?.unwrap_or_default()),
        ))
    })
    .db()?
    .into_iter()
    .collect();
    let mut ins = conn
        .prepare(
            "INSERT INTO docs(champion,kind,role,vs,text,text_en,fold,source,sgroup,patch,weight,extra) \
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
        )
        .db()?;
    let mut ins_fts = if fts { Some(conn.prepare("INSERT INTO docs_fts(rowid, fold, raw) VALUES(?,?,?)").db()?) } else { None };
    for d in docs {
        let (nv, ne) = names.get(&d.champion).cloned().unwrap_or_else(|| (d.champion.clone(), d.champion.clone()));
        let extra_names = match &d.vs {
            Some(vs) if !vs.is_empty() => {
                let (vv, ve) = names.get(vs).cloned().unwrap_or_else(|| (vs.clone(), vs.clone()));
                format!(" {vv} {ve}")
            }
            _ => String::new(),
        };
        let f = fold(&format!("{} {} {} {} {}{}", d.champion, nv, ne, d.text, d.text_en, extra_names));
        let sgroup = if d.sgroup.is_empty() { group } else { d.sgroup.as_str() };
        ins.execute(params![
            d.champion,
            d.kind,
            d.role,
            d.vs,
            d.text,
            d.text_en,
            f,
            d.source,
            sgroup,
            d.patch,
            kind_weight(&d.kind),
            d.extra
        ])
        .db()?;
        if let Some(st) = ins_fts.as_mut() {
            st.execute(params![conn.last_insert_rowid(), f, d.text.to_lowercase()]).db()?;
        }
    }
    Ok(())
}

/// Python `_build_vectors(conn, backend)` (line 944). Only "hash" and "off" exist in Rust; any
/// other name (Python "st" / registered embedders) falls back to "hash" like Python does when
/// the backend is unavailable.
fn build_vectors(conn: &Connection, backend: &str) -> lc_core::Result<String> {
    conn.execute_batch("DELETE FROM vectors; DELETE FROM vec_idf;").db()?;
    if backend == "off" {
        return Ok("off".into());
    }
    if backend != "hash" {
        lc_log::log(&format!("[draft_search] vector backend {backend:?} unavailable (not ported); using built-in hash vectors"));
    }
    let rows: Vec<(i64, String)> =
        query_vec(conn, "SELECT id, fold FROM docs", [], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default())))
            .db()?;
    let feats: Vec<(i64, Vec<(u32, u32)>)> =
        rows.iter().map(|(id, f)| (*id, hash_feats(f).into_iter().map(|(k, c)| (h(&k), c)).collect())).collect();
    let mut df: HashMap<u32, u64> = HashMap::new();
    for (_, fc) in &feats {
        let uniq: HashSet<u32> = fc.iter().map(|x| x.0).collect();
        for hh in uniq {
            *df.entry(hh).or_default() += 1;
        }
    }
    let n = feats.len().max(1) as f64;
    let idf: HashMap<u32, f64> = df.iter().map(|(hh, c)| (*hh, ((n + 1.0) / (*c as f64 + 1.0)).ln() + 1.0)).collect();
    {
        let mut ins = conn.prepare("INSERT INTO vec_idf VALUES(?,?)").db()?;
        for (hh, v) in &idf {
            ins.execute(params![*hh as i64, v]).db()?;
        }
    }
    let mut ins = conn.prepare("INSERT INTO vectors VALUES(?,?)").db()?;
    for (did, fc) in &feats {
        let mut acc: HashMap<u32, f64> = HashMap::new();
        for (hh, tf) in fc {
            *acc.entry(*hh).or_default() += (1.0 + (*tf as f64).ln()) * idf[hh];
        }
        let norm = acc.values().map(|v| v * v).sum::<f64>().sqrt();
        let norm = if norm == 0.0 { 1.0 } else { norm };
        let mut idx: Vec<u32> = acc.keys().copied().collect();
        idx.sort_unstable();
        let mut blob = Vec::with_capacity(idx.len() * 8);
        for i in &idx {
            blob.extend_from_slice(&i.to_le_bytes());
        }
        for i in &idx {
            blob.extend_from_slice(&((acc[i] / norm) as f32).to_le_bytes());
        }
        ins.execute(params![did, blob]).db()?;
    }
    Ok("hash".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_and_feats_match_python() {
        // zlib.crc32(b"w:malphite") & 0xFFFFF etc. computed with Python
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let f = hash_feats("ab ab");
        assert_eq!(f, vec![("w:ab".to_string(), 2), ("#ab".to_string(), 2), ("ab#".to_string(), 2)]);
    }
}
