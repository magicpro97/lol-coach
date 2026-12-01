//! `lc-knowledge`: local champion knowledge base. Port of `draft_search.py` (1516 lines).
//!
//! Storage: SQLite via `rusqlite` (bundled, FTS5 compiled in) at
//! `~/lol_coach_logs/draft_search/kb.sqlite` (Python `Config`, line 89; env `DRAFT_SEARCH_DIR`).
//! Keep the Python schema (`SCHEMA`, line 282; `SCHEMA_VERSION` = "3", line 71) so an index built
//! by Python stays readable by Rust during the migration and vice versa.
//!
//! Layers (same as Python):
//! 1. lexical: FTS5 bm25, fallback in-process inverted index + BM25 if FTS5 is missing
//!    (`_Store.lexical`, line 1025);
//! 2. vectors: built-in hashed char n-gram TF-IDF, brute-force cosine (`_hash_feats` line 250,
//!    `_build_vectors` 944, `_Store.vector` 1082). The optional sentence-transformers backend
//!    ("st") is NOT ported (it needs Python); `vectors = "hash" | "off"` only.
//!
//! Sources (Python `build_index`, line 790): Data Dragon championFull vi_VN + en_US (cached in
//! `<base>/cache`, downloaded once), the draft tables (Python read draft_coach.py with `ast`; Rust
//! receives them as [`StaticTables`] from `lc-draft`, which avoids a crate cycle),
//! `meta_tiers.json`, `matchups.json`, `notes.md`.
//!
//! Cache: [`Kb`] is Python's `_Store` (docs/champions/aliases in memory, BM25 and vector indexes
//! built lazily on first query). [`Kb::shared`] is Python's process-wide `_store()` singleton;
//! [`index::build_index`] resets it (Python `_reset_store`).
//!
//! Hot-path budget (from INTEGRATION_draft_search.txt): first load ~0.3 s off the hot path,
//! `counters_for` <= 25 ms, `search` <= 5 ms. Only used in champ select, never in game.

mod difflib;
mod fold_table;
pub mod index;
pub mod search;
pub mod text;

pub use search::{counters_for, explain, resolve_champion, search, stats, CounterHit, SearchHit};

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use rusqlite::{Connection, OptionalExtension};

/// Python `draft_search.Config` (line 89).
#[derive(Debug, Clone)]
pub struct KbConfig {
    /// `DRAFT_SEARCH_DIR` or `~/lol_coach_logs/draft_search`.
    pub base: PathBuf,
    /// `<base>/kb.sqlite`.
    pub db_path: PathBuf,
    /// `~/lol_coach_logs/draft` (meta_tiers.json, notes.md, matchups.json).
    pub draft_dir: PathBuf,
    /// `DRAFT_SEARCH_OFFLINE=1`: no network at all.
    pub offline: bool,
    /// `DRAFT_SEARCH_VECTORS`: "hash" (default) | "off".
    pub vectors: String,
    /// Test hook: pretend FTS5 is unavailable (Python `force_no_fts`, test class `TNoFTS`).
    pub force_no_fts: bool,
}

impl Default for KbConfig {
    fn default() -> Self {
        let base = std::env::var_os("DRAFT_SEARCH_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| lc_core::paths::log_dir().join("draft_search"));
        Self {
            db_path: base.join("kb.sqlite"),
            base,
            draft_dir: lc_core::paths::draft_dir(),
            offline: std::env::var("DRAFT_SEARCH_OFFLINE").as_deref() == Ok("1"),
            vectors: std::env::var("DRAFT_SEARCH_VECTORS").unwrap_or_else(|_| "hash".into()),
            force_no_fts: false,
        }
    }
}

impl KbConfig {
    /// Config rooted at `base` (Python `configure(base=...)`): `db_path` follows `base`.
    pub fn with_base(base: impl Into<PathBuf>) -> Self {
        let base = base.into();
        Self { db_path: base.join("kb.sqlite"), base, ..Self::default() }
    }
    /// Python `cache_dir` = `<base>/cache` (championFull json files).
    pub fn cache_dir(&self) -> PathBuf {
        self.base.join("cache")
    }
    /// Python `meta_tiers_path`.
    pub fn meta_tiers_path(&self) -> PathBuf {
        self.draft_dir.join("meta_tiers.json")
    }
    /// Python `notes_path`.
    pub fn notes_path(&self) -> PathBuf {
        self.draft_dir.join("notes.md")
    }
    /// Python `matchups_paths`: `<draft_dir>/matchups.json`, then one next to the program (Python:
    /// next to draft_search.py; Rust: next to the exe).
    pub fn matchups_paths(&self) -> Vec<PathBuf> {
        let mut v = vec![self.draft_dir.join("matchups.json")];
        if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
            v.push(dir.join("matchups.json"));
        }
        v
    }
}

/// Draft tables that Python read out of draft_coach.py with `ast.literal_eval`
/// (`_literal_constants` line 458, `_draft_coach_tables` 481, `_draft_coach_roles` 518).
/// `lc-draft` provides them (`lc_draft::tables::static_tables()`), `app` passes them in.
/// Champion names may be Data Dragon ids, display names or `norm()` keys: they are resolved
/// through the alias table like Python's `res.exact`.
#[derive(Debug, Clone, Default)]
pub struct StaticTables {
    /// `(role, enemy, counter pick, note)`: one row per `ROLE Enemy: Pick = note` entry of
    /// draft_coach `_COUNTER_TABLE` (role is a code such as "TOP"/"UTILITY").
    pub counters: Vec<(String, String, String, String)>,
    /// `(a, b, mechanic, how)`: draft_coach `COMBOS` (one row per `_COMBO_TABLE` line).
    pub combos: Vec<(String, String, String, String)>,
    /// champion -> roles: draft_coach `DEFAULT_ROLES` (from `_ROLE_TABLE`). Roles may be full
    /// codes ("TOP") or the table letters ("T", "J", "M", "B", "S", or "TJ").
    pub roles: Vec<(String, Vec<String>)>,
    /// (champion, role, tier): draft_coach `META_TIERS_DEFAULT`. NOT indexed: Python's
    /// `ast.literal_eval` cannot read that comprehension, so the Python KB never contained it.
    pub tiers: Vec<(String, String, String)>,
}

/// Python `KIND_WEIGHT` (line 81): ranking weight per doc kind.
pub const KIND_WEIGHT: &[(&str, f64)] = &[
    ("note", 1.6), ("counter_note", 1.5), ("matchup", 1.4), ("enemytip", 1.2), ("combo", 1.0),
    ("spell", 1.0), ("passive", 1.0), ("allytip", 0.9), ("meta_tier", 0.8), ("profile", 0.9),
];

/// `KIND_WEIGHT.get(kind, 1.0)`.
pub fn kind_weight(kind: &str) -> f64 {
    KIND_WEIGHT.iter().find(|(k, _)| *k == kind).map(|(_, w)| *w).unwrap_or(1.0)
}

pub(crate) trait DbErr<T> {
    fn db(self) -> lc_core::Result<T>;
}
impl<T> DbErr<T> for rusqlite::Result<T> {
    fn db(self) -> lc_core::Result<T> {
        self.map_err(|e| lc_core::Error::Db(e.to_string()))
    }
}

/// Prepare + run + collect all rows.
pub(crate) fn query_vec<T, P, F>(conn: &Connection, sql: &str, params: P, f: F) -> rusqlite::Result<Vec<T>>
where
    P: rusqlite::Params,
    F: FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
{
    let mut st = conn.prepare(sql)?;
    let rows = st.query_map(params, f)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Python `_meta_get` (line 322).
pub(crate) fn meta_get(conn: &Connection, k: &str) -> Option<String> {
    conn.query_row("SELECT value FROM meta WHERE key=?", [k], |r| r.get::<_, Option<String>>(0))
        .optional()
        .ok()
        .flatten()
        .flatten()
}

/// Python `_Resolver` (line 541): alias (compact / folded form) -> (champion id, prio).
#[derive(Debug, Default, Clone)]
pub struct Resolver {
    map: HashMap<String, (String, i64)>,
    keys: Vec<String>,
}

impl Resolver {
    pub(crate) fn new(map: HashMap<String, (String, i64)>) -> Self {
        let keys = map
            .iter()
            .filter(|(k, v)| v.1 <= 1 && !k.is_empty() && k.chars().all(char::is_alphanumeric))
            .map(|(k, _)| k.clone())
            .collect();
        Resolver { map, keys }
    }

    /// Python `_resolver_from_db` (line 907).
    pub(crate) fn from_db(conn: &Connection) -> lc_core::Result<Self> {
        let mut st = conn.prepare("SELECT alias, champion, prio FROM aliases").db()?;
        let rows = st
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?.unwrap_or(0)))
            })
            .db()?;
        let mut map = HashMap::new();
        for row in rows {
            let (a, c, p) = row.db()?;
            map.insert(a, (c, p));
        }
        Ok(Self::new(map))
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Python `_Resolver.exact` (line 546).
    pub fn exact(&self, s: &str) -> Option<String> {
        if s.trim().is_empty() {
            return None;
        }
        let f = text::fold(s);
        for k in [text::compact(s), f.trim().to_string()] {
            if let Some((c, _)) = self.map.get(&k) {
                return Some(c.clone());
            }
        }
        None
    }

    /// Python `_Resolver.fuzzy` (line 554).
    pub fn fuzzy(&self, s: &str, cutoff: f64) -> Option<String> {
        if let Some(r) = self.exact(s) {
            return Some(r);
        }
        let c = text::compact(s);
        if c.chars().count() < 3 {
            return None;
        }
        difflib::best_close_match(&c, self.keys.iter().map(|k| k.as_str()), cutoff)
            .and_then(|k| self.map.get(k).map(|v| v.0.clone()))
    }
}

/// A row of `champions` with its JSON columns decoded (Python `_Store.champs`).
#[derive(Debug, Clone)]
pub struct Champion {
    pub id: String,
    pub key: i64,
    pub name_vi: String,
    pub name_en: String,
    pub title_vi: String,
    pub title_en: String,
    pub aliases: Vec<String>,
    pub tags: Vec<String>,
    pub roles: Vec<String>,
    pub range_type: String,
    pub attack_range: f64,
    pub damage_type: String,
    pub mechanics: Vec<String>,
    pub info: serde_json::Value,
}

impl Champion {
    /// `info.get(key, default)` for the numeric Data Dragon info block.
    pub fn info_num(&self, key: &str, default: f64) -> f64 {
        self.info.get(key).and_then(|v| v.as_f64()).unwrap_or(default)
    }
}

/// A row of `docs` (Python `_Store.docs` values).
#[derive(Debug, Clone)]
pub struct Doc {
    pub id: i64,
    pub champion: String,
    pub kind: String,
    pub role: Option<String>,
    pub vs: Option<String>,
    pub text: String,
    pub source: String,
    pub sgroup: String,
    pub patch: Option<String>,
    pub weight: f64,
    pub extra: Option<String>,
}

/// Lazily built in-process BM25 index (Python `_Store.bm25_index`).
pub(crate) struct Bm25 {
    pub post: HashMap<String, Vec<(i64, f64)>>,
    pub lens: HashMap<i64, f64>,
    pub avg: f64,
}

/// Lazily built hash-vector postings (Python `_Store.vec_index`, "hash" backend).
pub(crate) struct VecIndex {
    pub post: HashMap<u32, Vec<(i64, f32)>>,
    pub idf: HashMap<u32, f64>,
}

/// Opened knowledge base (Python `_Store`, line 990: docs, champs, resolver, bm25/vector indexes).
pub struct Kb {
    pub cfg: KbConfig,
    conn: Mutex<Connection>,
    pub(crate) fts: bool,
    pub(crate) backend: String,
    pub(crate) res: Resolver,
    pub(crate) champs: BTreeMap<String, Champion>,
    pub(crate) docs: BTreeMap<i64, Doc>,
    pub(crate) by_champ: HashMap<String, Vec<i64>>,
    pub(crate) bm25: OnceLock<Bm25>,
    pub(crate) vec: OnceLock<Option<VecIndex>>,
}

fn json_list(s: Option<String>) -> Vec<String> {
    serde_json::from_str::<Vec<serde_json::Value>>(s.as_deref().unwrap_or("[]"))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

fn db_has_docs(path: &std::path::Path) -> bool {
    if !path.exists() {
        return false;
    }
    let Ok(c) = Connection::open(path) else { return false };
    let ok: i64 = c
        .query_row("SELECT count(*) FROM sqlite_master WHERE name='docs'", [], |r| r.get(0))
        .unwrap_or(0);
    ok > 0 && c.query_row("SELECT count(*) FROM docs", [], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
}

static SHARED: Mutex<Option<(PathBuf, Arc<Kb>)>> = Mutex::new(None);

impl Kb {
    /// Open the index, building it first when the DB is missing or empty. Python `_store()`
    /// (line 1147) -> `build_index` (line 790). Like Python, an existing index is NOT refreshed
    /// here: call [`index::build_index`] (off the hot path) to pick up changed sources.
    pub fn open(cfg: KbConfig, tables: &StaticTables) -> lc_core::Result<Kb> {
        if !db_has_docs(&cfg.db_path) {
            index::build_index(&cfg, tables, false)?;
        }
        Self::load(cfg)
    }

    /// Process-wide cached store (Python's `_store()` singleton), keyed by `db_path`.
    pub fn shared(cfg: KbConfig, tables: &StaticTables) -> lc_core::Result<Arc<Kb>> {
        {
            let g = SHARED.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((p, kb)) = g.as_ref() {
                if *p == cfg.db_path {
                    return Ok(kb.clone());
                }
            }
        }
        let path = cfg.db_path.clone();
        let kb = Arc::new(Self::open(cfg, tables)?);
        *SHARED.lock().unwrap_or_else(|e| e.into_inner()) = Some((path, kb.clone()));
        Ok(kb)
    }

    /// Python `_reset_store()` (line 1136): drop the cached shared store.
    pub fn reset_shared() {
        *SHARED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Python `_Store.__init__` (line 991): read an existing DB (Python- or Rust-built).
    pub fn load(cfg: KbConfig) -> lc_core::Result<Kb> {
        let conn = Connection::open(&cfg.db_path).db()?;
        let fts = meta_get(&conn, "fts").as_deref() == Some("1") && !cfg.force_no_fts;
        let backend = meta_get(&conn, "vec_backend").unwrap_or_else(|| "off".into());
        let res = Resolver::from_db(&conn)?;
        let mut champs = BTreeMap::new();
        {
            let mut st = conn
                .prepare(
                    "SELECT id, key, name_vi, name_en, title_vi, title_en, aliases, tags, roles, range_type, \
                     attack_range, damage_type, mechanics, info FROM champions",
                )
                .db()?;
            let rows = st
                .query_map([], |r| {
                    let s = |i: usize| -> rusqlite::Result<String> { Ok(r.get::<_, Option<String>>(i)?.unwrap_or_default()) };
                    Ok(Champion {
                        id: r.get(0)?,
                        key: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                        name_vi: s(2)?,
                        name_en: s(3)?,
                        title_vi: s(4)?,
                        title_en: s(5)?,
                        aliases: json_list(r.get(6)?),
                        tags: json_list(r.get(7)?),
                        roles: json_list(r.get(8)?),
                        range_type: s(9)?,
                        attack_range: r.get::<_, Option<f64>>(10)?.unwrap_or(0.0),
                        damage_type: s(11)?,
                        mechanics: json_list(r.get(12)?),
                        info: serde_json::from_str(&r.get::<_, Option<String>>(13)?.unwrap_or_else(|| "{}".into()))
                            .unwrap_or(serde_json::Value::Null),
                    })
                })
                .db()?;
            for c in rows {
                let c = c.db()?;
                champs.insert(c.id.clone(), c);
            }
        }
        let mut docs = BTreeMap::new();
        let mut by_champ: HashMap<String, Vec<i64>> = HashMap::new();
        {
            let mut st = conn
                .prepare("SELECT id, champion, kind, role, vs, text, source, sgroup, patch, weight, extra FROM docs")
                .db()?;
            let rows = st
                .query_map([], |r| {
                    Ok(Doc {
                        id: r.get(0)?,
                        champion: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        kind: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        role: r.get(3)?,
                        vs: r.get(4)?,
                        text: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                        source: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                        sgroup: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                        patch: r.get(8)?,
                        weight: r.get::<_, Option<f64>>(9)?.filter(|w| *w != 0.0).unwrap_or(1.0),
                        extra: r.get(10)?,
                    })
                })
                .db()?;
            for d in rows {
                let d = d.db()?;
                by_champ.entry(d.champion.clone()).or_default().push(d.id);
                docs.insert(d.id, d);
            }
        }
        for v in by_champ.values_mut() {
            v.sort_unstable();
        }
        Ok(Kb {
            cfg,
            conn: Mutex::new(conn),
            fts,
            backend,
            res,
            champs,
            docs,
            by_champ,
            bm25: OnceLock::new(),
            vec: OnceLock::new(),
        })
    }

    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether lexical search uses FTS5 (Python `_Store.fts`).
    pub fn fts(&self) -> bool {
        self.fts
    }
    /// Vector backend recorded in the DB ("hash", "off", or a Python-only backend name).
    pub fn backend(&self) -> &str {
        &self.backend
    }
    pub fn resolver(&self) -> &Resolver {
        &self.res
    }
    pub fn champion(&self, id: &str) -> Option<&Champion> {
        self.champs.get(id)
    }
    pub fn doc(&self, id: i64) -> Option<&Doc> {
        self.docs.get(&id)
    }
    /// All docs in id order.
    pub fn docs(&self) -> impl Iterator<Item = &Doc> {
        self.docs.values()
    }
    /// Docs of one champion in id order.
    pub(crate) fn docs_of<'a>(&'a self, champ: &str) -> impl Iterator<Item = &'a Doc> + 'a {
        self.by_champ.get(champ).into_iter().flatten().filter_map(move |id| self.docs.get(id))
    }
}
