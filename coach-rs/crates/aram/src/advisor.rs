//! `MayhemAdvisor` (aram_mayhem.py 1349-1783) + live API helpers (`_me` 1303, `find_augment_fields`
//! 1309, `api_picks` 1324). Per-game state persisted in `~/lol_coach_logs/mayhem/current_game.json`
//! (survives restarts mid-game, reset on a new game), advice text in `last_advice.txt`.
//!
//! OCR rule (owner): `step` runs OCR only in ARAM Mayhem at an unread augment milestone, as a bounded
//! burst on a low-priority worker thread (`ocr_async`); `read_screen` (button) always reads now.
//! `step` itself never blocks: no network (store/champion downloads run on background threads) and no
//! OCR inline unless `ocr_async = false` (tests).

use crate::augments::{AugmentDb, Augment};
use crate::build;
use crate::ocr::{offers_from_ocr, windows_ocr, OcrResult, OCR_REGION};
use crate::profile::{self, champion_profile, ChampMap, Profile};
use crate::score::{advise, aug_name, combo_hint};
use crate::selector::TipSelector;
use crate::store::{get_store, Items, MayhemStore, ARAMKIT_CREDIT};
use crate::text::fold;
use crate::{
    is_aram, is_mayhem, AUG_LEVELS, AUTO_OCR_GAP_SEC, AUTO_OCR_MAX_TRIES, AUTO_OCR_MIN_CARDS, AUTO_OCR_WINDOW_SEC, BUILD_EVAL_SEC,
    OCR_TIMEOUT_SEC, PICK_MAX, SPEAK_LANG, STATE_NAME,
};
use lc_core::{Command, GameSnapshot, Player, Tip};
use lc_log::log;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// OCR provider (Python `ocr` ctor arg): real [`windows_ocr`] or a test fake. Shared with the worker thread.
pub type OcrFn = Arc<dyn Fn() -> Option<OcrResult> + Send + Sync>;
/// Python `clock` (wall clock seconds; tests inject).
pub type ClockFn = Box<dyn Fn() -> f64 + Send>;
/// Item id -> Vietnamese name (Python `item_name`; default `lc_ddragon::items::item_name`).
pub type NameFn = Box<dyn Fn(i64) -> String + Send>;

// ---------------------------------------------------------------------------------------------
// live API helpers
// ---------------------------------------------------------------------------------------------

/// Python `_me(data)` on the raw JSON (for fields the typed snapshot does not carry).
pub fn me_raw(snap: &GameSnapshot) -> Option<&Value> {
    let id = snap.active_player.id();
    let id_of = |p: &Value| -> String {
        let r = p.get("riotId").and_then(Value::as_str).unwrap_or("");
        if r.is_empty() { p.get("summonerName").and_then(Value::as_str).unwrap_or("").to_string() } else { r.to_string() }
    };
    snap.raw.get("allPlayers")?.as_array()?.iter().find(|p| id_of(p) == id)
}

/// Python `find_augment_fields(obj, path)`: every key containing "augment" anywhere in the payload.
pub fn find_augment_fields(obj: &Value, path: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    match obj {
        Value::Object(m) => {
            for (k, v) in m {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                if k.to_lowercase().contains("augment") {
                    out.push((p.clone(), v.clone()));
                }
                out.extend(find_augment_fields(v, &p));
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().take(50).enumerate() {
                out.extend(find_augment_fields(v, &format!("{path}[{i}]")));
            }
        }
        _ => {}
    }
    out
}

fn truthy_str(v: &Value) -> Option<String> {
    match v {
        Value::Null | Value::Bool(false) => None,
        Value::String(s) if s.is_empty() => None,
        Value::Number(n) if n.as_f64() == Some(0.0) => None,
        Value::Array(a) if a.is_empty() => None,
        Value::Object(o) if o.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(true) => Some("True".into()),
        o => Some(o.to_string()),
    }
}

/// Python `api_picks(data, db)`: chosen augments if the Live Client API exposes them for the active
/// player (unverified; none known on 16.23).
pub fn api_picks(snap: &GameSnapshot, db: &AugmentDb) -> Vec<Augment> {
    let mut found: Vec<Augment> = Vec::new();
    let empty = Value::Object(Default::default());
    let act = snap.raw.get("activePlayer").filter(|v| !v.is_null()).unwrap_or(&empty);
    let me = me_raw(snap).unwrap_or(&empty);
    let mut fields = find_augment_fields(act, "");
    fields.extend(find_augment_fields(me, ""));
    for (_, v) in fields {
        let vals: Vec<Value> = match v {
            Value::Array(a) => a,
            other => vec![other],
        };
        for item in vals {
            let names: Vec<String> = match &item {
                Value::String(s) => vec![s.clone()],
                Value::Object(m) => ["displayName", "name", "rawDisplayName", "id", "apiName"]
                    .iter()
                    .filter_map(|k| m.get(*k).and_then(truthy_str))
                    .collect(),
                _ => Vec::new(),
            };
            for n in names {
                let last = n.rsplit('/').next().unwrap_or("");
                let (a, s, _) = db.match_title(last);
                if let Some(a) = a {
                    if s >= 0.85 && !found.iter().any(|f| f.id == a.id) {
                        found.push(a.clone());
                    }
                }
            }
        }
    }
    found
}

// ---------------------------------------------------------------------------------------------
// persisted state
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Pending {
    pub ids: Vec<String>,
    pub level: i64,
    pub lang: String,
    pub t: f64,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OfferRec {
    pub ids: Vec<String>,
    pub chosen: Option<String>,
    pub level: i64,
}

/// Python `self.state` (`_empty` 1396 + `buy_line`/`said` added by the build advice).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GameState {
    pub game_key: String,
    pub champion: String,
    pub start_epoch: f64,
    pub picks: Vec<String>,
    pub offers: Vec<OfferRec>,
    pub pending: Option<Pending>,
    pub levels_done: Vec<i64>,
    pub advised: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buy_line: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said: Option<Vec<String>>,
}

impl GameState {
    fn empty(key: &str, champ: &str, start: f64) -> GameState {
        GameState { game_key: key.into(), champion: champ.into(), start_epoch: start, ..Default::default() }
    }
}

/// Active milestone burst (Python `self.burst` dict).
#[derive(Debug, Clone)]
pub struct Burst {
    pub level: i64,
    pub start: f64,
    pub tries: u32,
    pub last: f64,
    pub best: Option<(Vec<Augment>, String)>,
}

#[derive(Default)]
struct JobShared {
    res: Option<OcrResult>,
    done: bool,
    cancelled: bool,
}

struct Job {
    level: i64,
    t: f64,
    shared: Arc<Mutex<JobShared>>,
}

fn run_ocr(ocr: &OcrFn) -> Option<OcrResult> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ocr())) {
        Ok(r) => r,
        Err(_) => {
            log("[MAYHEM] OCR lỗi: panic trong hàm OCR");
            None
        }
    }
}

/// Constructor options (Python `MayhemAdvisor.__init__` keyword args).
pub struct AdvisorOptions {
    pub base: PathBuf,
    /// Injected augment DB (tests); default `AugmentDb::load(base, store)`.
    pub db: Option<AugmentDb>,
    /// Data Dragon champion map (tests); default: cache in `base`, downloaded in the background.
    pub champs: Option<ChampMap>,
    /// Default: `windows_ocr(OCR_REGION)`.
    pub ocr: Option<OcrFn>,
    pub online: bool,
    pub clock: Option<ClockFn>,
    pub write_files: bool,
    /// (b) auto read at Mayhem milestones; false = button only.
    pub auto_ocr: bool,
    /// auto OCR on a low-priority worker thread (false: inline, for tests).
    pub ocr_async: bool,
    pub store: Option<Arc<MayhemStore>>,
    /// Item table override (tests); default: the store's Data Dragon en_US items.
    pub items: Option<Items>,
    pub item_name: Option<NameFn>,
    /// Build advice from enemy items.
    pub builds: bool,
}

impl Default for AdvisorOptions {
    fn default() -> Self {
        AdvisorOptions {
            base: lc_core::paths::mayhem_dir(),
            db: None,
            champs: None,
            ocr: None,
            online: true,
            clock: None,
            write_files: true,
            auto_ocr: true,
            ocr_async: true,
            store: None,
            items: None,
            item_name: None,
            builds: true,
        }
    }
}

fn wall_clock() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Python `class MayhemAdvisor`.
pub struct MayhemAdvisor {
    pub base: PathBuf,
    pub store: Arc<MayhemStore>,
    db_injected: bool,
    pub db: AugmentDb,
    pub online: bool,
    items: Option<Arc<Items>>,
    item_name: Option<NameFn>,
    pub builds: bool,
    selector: TipSelector,
    build_t: f64,
    champs: Option<ChampMap>,
    pub ocr: OcrFn,
    pub auto_ocr: bool,
    pub ocr_async: bool,
    pub clock: ClockFn,
    pub write_files: bool,
    pub state: GameState,
    pub prof: Option<Profile>,
    pub intro_done: bool,
    pub last_level: i64,
    pub flash: bool,
    pub burst: Option<Burst>,
    job: Option<Job>,
    last_skip: String,
    /// (reason, level) of every OCR run, for tests/diagnostics ("auto-level" | "button").
    pub ocr_runs: Vec<(String, i64)>,
    /// Set by a background champion/spell download; the next `step` re-profiles.
    data_landed: Arc<AtomicBool>,
    champs_fetching: bool,
    spell_tried: HashSet<String>,
}

impl MayhemAdvisor {
    /// Python `__init__` (1350).
    pub fn new(o: AdvisorOptions) -> MayhemAdvisor {
        let base = o.base;
        let store = o.store.or_else(|| o.db.as_ref().and_then(|d| d.store.clone())).unwrap_or_else(|| {
            if base == lc_core::paths::mayhem_dir() {
                get_store(&base.join("store"))
            } else {
                Arc::new(MayhemStore::new(base.join("store"), None, None))
            }
        });
        let db_injected = o.db.is_some();
        let db = o.db.unwrap_or_else(|| AugmentDb::load(&base, store.clone()));
        if o.online {
            store.refresh_async(false); // cache already loaded; this only checks for a new patch in the background
        }
        let mut adv = MayhemAdvisor {
            base,
            store,
            db_injected,
            db,
            online: o.online,
            items: o.items.map(Arc::new),
            item_name: o.item_name,
            builds: o.builds,
            selector: TipSelector::new(),
            build_t: -1e9,
            champs: o.champs,
            ocr: o.ocr.unwrap_or_else(|| Arc::new(|| windows_ocr(OCR_REGION))),
            auto_ocr: o.auto_ocr,
            ocr_async: o.ocr_async,
            clock: o.clock.unwrap_or_else(|| Box::new(wall_clock)),
            write_files: o.write_files,
            state: GameState::default(),
            prof: None,
            intro_done: false,
            last_level: 0,
            flash: false,
            burst: None,
            job: None,
            last_skip: String::new(),
            ocr_runs: Vec::new(),
            data_landed: Arc::new(AtomicBool::new(false)),
            champs_fetching: false,
            spell_tried: HashSet::new(),
        };
        adv.state = adv.load_state();
        adv
    }

    // ---- state ----
    fn state_path(&self) -> PathBuf {
        self.base.join(STATE_NAME)
    }

    fn load_state(&self) -> GameState {
        if !self.write_files {
            return GameState::empty("", "", 0.0);
        }
        crate::read_json(&self.state_path())
            .filter(Value::is_object)
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_else(|| GameState::empty("", "", 0.0))
    }

    /// Python `save()`.
    pub fn save(&self) {
        if self.write_files {
            if let Err(e) = crate::save_json_pretty(&self.state_path(), &self.state) {
                log(&format!("[MAYHEM] Không ghi được {}: {e}", STATE_NAME));
            }
        }
    }

    /// Python `reset(key, champ, start)`.
    pub fn reset(&mut self, key: &str, champ: &str, start: f64) {
        self.cancel_ocr();
        self.state = GameState::empty(key, champ, start);
        self.save();
    }

    /// Python `picks()`: confirmed augments of this game.
    pub fn picks(&self) -> Vec<Augment> {
        self.state.picks.iter().filter_map(|i| self.db.by_id(i).cloned()).collect()
    }

    /// Python `champs()`: cache first; a missing cache starts ONE background download (online) and
    /// returns an empty map until it lands (Python downloaded inline, blocking the poll).
    pub fn champs(&mut self) -> &ChampMap {
        if self.champs.is_none() {
            match profile::cached_champions(&self.base) {
                Some(m) => self.champs = Some(m),
                None if self.online && !self.champs_fetching => {
                    self.champs_fetching = true;
                    let (base, flag) = (self.base.clone(), self.data_landed.clone());
                    crate::spawn_low("mayhem-ddragon", move || match profile::download_champions(&base) {
                        Ok(_) => flag.store(true, Ordering::SeqCst),
                        Err(e) => log(&format!("[MAYHEM] Không tải được Data Dragon: {e}")),
                    });
                }
                None if !self.online => self.champs = Some(ChampMap::new()),
                None => {}
            }
        }
        static EMPTY: std::sync::OnceLock<ChampMap> = std::sync::OnceLock::new();
        self.champs.as_ref().unwrap_or_else(|| EMPTY.get_or_init(ChampMap::new))
    }

    fn spell_text(&mut self, cid: &str) -> String {
        if let Some(t) = profile::cached_spell_text(cid, &self.base) {
            return t;
        }
        if self.online && self.spell_tried.insert(cid.to_string()) {
            let (base, flag, cid) = (self.base.clone(), self.data_landed.clone(), cid.to_string());
            crate::spawn_low("mayhem-spells", move || match profile::download_spell_text(&cid, &base) {
                Ok(_) => flag.store(true, Ordering::SeqCst),
                Err(e) => log(&format!("[MAYHEM] Không tải được kỹ năng tướng {cid}: {e}")),
            });
        }
        String::new()
    }

    /// Python `set_champion(name)` (1420).
    pub fn set_champion(&mut self, name: &str) -> Profile {
        let champs = self.champs().clone();
        let cid = profile::champ_key(name, &champs).unwrap_or_else(|| name.to_string());
        let text = if champs.is_empty() { String::new() } else { self.spell_text(&cid) };
        let mut prof = champion_profile(name, &champs, Some(&text));
        if self.flash {
            prof.traits.insert("flash".into());
        }
        let real = self.store.champion(&cid).or_else(|| self.store.champion(name));
        if let Some((_, st)) = real.filter(|(_, s)| !s.tier.is_empty()) {
            // real Mayhem tier beats the hand table
            prof.tier = st.tier.clone();
            prof.wr = Some(st.wr);
            prof.pr = st.pr;
            prof.tier_source = ARAMKIT_CREDIT.to_string();
        }
        self.store.champion_augments(&cid, self.online); // per-champion augment tiers, background
        self.prof = Some(prof.clone());
        prof
    }

    fn items_db(&self) -> Arc<Items> {
        self.items.clone().unwrap_or_else(|| self.store.items())
    }

    /// Python `item_name(iid)`: Vietnamese item name (Data Dragon vi_VN through lc-ddragon).
    pub fn item_name(&self, iid: i64) -> String {
        match &self.item_name {
            Some(f) => f(iid),
            None => lc_ddragon::items::item_name(iid),
        }
    }

    fn maybe_reload_db(&mut self) {
        if !self.db_injected && self.store.generation() != self.db.generation && self.state.pending.is_none() {
            self.db = AugmentDb::load(&self.base, self.store.clone());
            log(&format!("[MAYHEM] Dữ liệu lõi mới: {}, bản {}, {} lõi", self.db.source, self.db.patch, self.db.augs.len()));
        }
    }

    // ---- game tracking ----
    fn sync_game(&mut self, snap: &GameSnapshot) -> Vec<String> {
        let me = snap.me();
        let champ = me.map(|m| m.champion_name.clone()).unwrap_or_default();
        let who = me.map(|m| m.id().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "?".into());
        let key = format!("{who}|{champ}");
        let start = (self.clock)() - snap.game_time();
        if self.state.game_key != key || (self.state.start_epoch - start).abs() > 120.0 {
            self.reset(&key, &champ, start);
            self.intro_done = false;
            self.last_level = 0;
            self.selector = TipSelector::new();
            self.build_t = -1e9;
            if self.online {
                self.store.refresh_async(false);
            }
            self.maybe_reload_db();
        }
        if self.data_landed.swap(false, Ordering::SeqCst) {
            // a background champion/spell download finished: rebuild the profile from it
            self.champs = None;
            self.prof = None;
        }
        if !champ.is_empty() && self.prof.as_ref().is_none_or(|p| p.champ_name != champ) {
            self.flash = me.is_some_and(|m| {
                m.summoner_spells.values().filter(|s| s.is_object()).any(|s| {
                    let dn = s.get("displayName").map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
                    let rn = s.get("rawDisplayName").map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
                    fold(&format!("{dn} {rn}")).contains("flash") || fold(&dn).contains("toc bien")
                })
            });
            self.set_champion(&champ);
            if let Some(p) = self.prof.as_mut() {
                p.champ_name = champ.clone();
            }
        }
        Vec::new()
    }

    /// Python `step(data)` (1475): sync game, intro, API picks, milestone OCR burst, build advice.
    pub fn step_text(&mut self, snap: &GameSnapshot) -> Vec<String> {
        let mut out = self.sync_game(snap);
        let Some(prof) = self.prof.as_ref() else { return out };
        if !self.intro_done {
            self.intro_done = true;
            let tier = if prof.tier.is_empty() { String::new() } else { format!(" (bậc {})", prof.tier) };
            let lv: Vec<String> = AUG_LEVELS.iter().map(|l| l.to_string()).collect();
            out.push(format!(
                "ARAM Hỗn Loạn với {}{tier}. Tôi sẽ đọc thẻ lõi ở các cấp {}; bấm OCR hoặc gõ tên thẻ.",
                prof.name,
                lv.join(", ")
            ));
        }
        // chosen augments from the API, if it ever exposes them
        let from_api = api_picks(snap, &self.db);
        if !from_api.is_empty() {
            let ids: Vec<String> = from_api.iter().map(|a| a.id.clone()).collect();
            if ids != self.state.picks {
                self.state.picks = ids;
                self.state.pending = None;
                self.save();
                if self.burst.is_some() {
                    out.extend(self.end_burst("người chơi đã chọn lõi", false));
                }
            }
        }
        let me = snap.me();
        let level = me.map(|m| m.level).filter(|l| *l != 0).unwrap_or(snap.active_player.level);
        self.last_level = self.last_level.max(level);
        out.extend(self.auto_ocr(snap, level));
        out.extend(self.build_tips(snap, me));
        out
    }

    // ---- build advice (mayhem_build) ----
    fn build_tips(&mut self, snap: &GameSnapshot, me: Option<&Player>) -> Vec<String> {
        let items = self.items_db();
        let (Some(me), true, true) = (me, self.builds, !items.is_empty()) else { return Vec::new() };
        if self.prof.is_none() {
            return Vec::new();
        }
        let t = snap.game_time();
        if t - self.build_t < BUILD_EVAL_SEC {
            return self.selector.select(&[], t, &HashMap::new());
        }
        self.build_t = t;
        let mut cands: Vec<String> = Vec::new();
        let mut kinds: HashMap<String, String> = HashMap::new();
        let picks = self.picks();
        let pick_refs: Vec<&Augment> = picks.iter().collect();
        let prof = self.prof.clone().unwrap_or_default();
        let lst = build::buy_list(snap, me, &prof, &pick_refs, &items);
        let line = build::buy_line(&lst, &|i| self.item_name(i));
        if !line.is_empty() && Some(&line) != self.state.buy_line.as_ref() {
            self.state.buy_line = Some(line.clone());
            let kind = if lst.iter().any(|(_, why)| why.starts_with("lõi")) { "mayhem_item" } else { "mayhem_counter" };
            kinds.insert(line.clone(), kind.into());
            cands.push(line);
        }
        let said = self.state.said.get_or_insert_with(Vec::new).clone();
        if !said.iter().any(|s| s == "boots") {
            let b = build::boots_tip(snap, me, &items);
            if !b.is_empty() {
                self.state.said.get_or_insert_with(Vec::new).push("boots".into());
                kinds.insert(b.clone(), "mayhem_boots".into());
                cands.push(b);
            }
        }
        if !said.iter().any(|s| s == "elixir") {
            let champs = self.champs().clone();
            let e = build::elixir_tip(snap, me, &prof, &items, &champs, &|i| self.item_name(i));
            if !e.is_empty() {
                self.state.said.get_or_insert_with(Vec::new).push("elixir".into());
                kinds.insert(e.clone(), "mayhem_elixir".into());
                cands.push(e);
            }
        }
        if !cands.is_empty() {
            self.save();
        }
        self.selector.select(&cands, t, &kinds)
    }

    // ---- OCR trigger (owner rule) ----
    /// Milestone level being read right now (0 = none).
    pub fn want_level(&self) -> i64 {
        self.burst.as_ref().map(|b| b.level).unwrap_or(0)
    }

    fn skip(&mut self, why: String) {
        if why != self.last_skip {
            log(&format!("[MAYHEM] OCR bỏ qua: {why}"));
            self.last_skip = why;
        }
    }

    /// Python `_auto_gate(data, level)`: "" if an auto burst may start now, else the reason it may not.
    fn auto_gate(&self, snap: &GameSnapshot, level: i64) -> String {
        if !self.auto_ocr {
            return "auto OCR tắt (chỉ nút bấm)".into();
        }
        if !is_aram(snap) {
            return "không phải ARAM (SR/chế độ khác)".into();
        }
        if !is_mayhem(snap) {
            return "ARAM thường, không phải Mayhem".into();
        }
        if !AUG_LEVELS.contains(&level) {
            let lv: Vec<String> = AUG_LEVELS.iter().map(|l| l.to_string()).collect();
            return format!("cấp {level} không phải mốc chọn lõi ({})", lv.join(", "));
        }
        if self.state.levels_done.contains(&level) {
            return format!("mốc cấp {level} đã đọc xong");
        }
        String::new()
    }

    /// Python `cancel_ocr()`: drop the in-flight auto run (its result is ignored) and the active burst
    /// (milestone not marked). Call it when the game leaves ARAM.
    pub fn cancel_ocr(&mut self) {
        if let Some(job) = self.job.take() {
            job.shared.lock().unwrap_or_else(|e| e.into_inner()).cancelled = true;
        }
        self.burst = None;
    }

    fn start_job(&mut self, level: i64) {
        let shared = Arc::new(Mutex::new(JobShared::default()));
        self.job = Some(Job { level, t: (self.clock)(), shared: shared.clone() });
        self.ocr_runs.push(("auto-level".into(), level));
        let ocr = self.ocr.clone();
        let work = move || {
            let res = run_ocr(&ocr);
            let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
            g.res = res;
            g.done = true;
        };
        if self.ocr_async {
            crate::spawn_low("mayhem-ocr", work);
        } else {
            work();
        }
    }

    fn collect(&mut self, now: f64) -> Vec<String> {
        let Some(job) = self.job.as_ref() else { return Vec::new() };
        let (done, cancelled, res) = {
            let mut g = job.shared.lock().unwrap_or_else(|e| e.into_inner());
            (g.done, g.cancelled, if g.done { g.res.take() } else { None })
        };
        if !done {
            if now - job.t > OCR_TIMEOUT_SEC + 2.0 {
                // stuck run: abandon it, the burst may go on
                job.shared.lock().unwrap_or_else(|e| e.into_inner()).cancelled = true;
                self.job = None;
                log(&format!("[MAYHEM] OCR quá {OCR_TIMEOUT_SEC:.0}s, bỏ lần đọc này"));
            }
            return Vec::new();
        }
        let job_level = job.level;
        self.job = None;
        let Some(b_level) = self.burst.as_ref().map(|b| b.level) else { return Vec::new() };
        if cancelled || job_level != b_level {
            return Vec::new();
        }
        let (offers, lang) = offers_from_ocr(res.as_ref(), &self.db);
        if offers.len() >= AUTO_OCR_MIN_CARDS {
            let lang = if lang.is_empty() { SPEAK_LANG.to_string() } else { lang };
            let mut out = self.offer(&offers, b_level, &lang);
            out.extend(self.end_burst(&format!("đọc được {} thẻ", offers.len()), false));
            return out;
        }
        if let Some(b) = self.burst.as_mut() {
            if offers.len() >= 2 && b.best.as_ref().is_none_or(|(o, _)| offers.len() > o.len()) {
                b.best = Some((offers, lang));
            }
        }
        Vec::new()
    }

    fn end_burst(&mut self, why: &str, advise_partial: bool) -> Vec<String> {
        let Some(b) = self.burst.clone() else { return Vec::new() };
        self.cancel_ocr();
        if !self.state.levels_done.contains(&b.level) {
            self.state.levels_done.push(b.level);
        }
        self.save();
        log(&format!("[MAYHEM] OCR auto dừng ở mốc cấp {}: {why} ({} lần), ngủ tới mốc kế", b.level, b.tries));
        if advise_partial {
            if let Some((offers, lang)) = b.best {
                let lang = if lang.is_empty() { SPEAK_LANG.to_string() } else { lang };
                return self.offer(&offers, b.level, &lang);
            }
        }
        Vec::new()
    }

    fn auto_ocr(&mut self, snap: &GameSnapshot, level: i64) -> Vec<String> {
        let now = (self.clock)();
        let mut out = self.collect(now);
        if let Some(b) = self.burst.clone() {
            if !is_mayhem(snap) {
                self.cancel_ocr();
            } else if level > b.level {
                out.extend(self.end_burst("người chơi đã lên cấp tiếp", false));
            } else if now - b.start > AUTO_OCR_WINDOW_SEC {
                out.extend(self.end_burst(&format!("quá hạn {AUTO_OCR_WINDOW_SEC:.0}s"), true));
            } else if b.tries >= AUTO_OCR_MAX_TRIES && self.job.is_none() {
                out.extend(self.end_burst("hết lượt đọc", true));
            }
        }
        if self.burst.is_none() {
            let why = self.auto_gate(snap, level);
            if !why.is_empty() {
                self.skip(why);
                return out;
            }
            self.last_skip.clear();
            self.burst = Some(Burst { level, start: now, tries: 0, last: -999.0, best: None });
        }
        let job_idle = self.job.is_none();
        let Some(b) = self.burst.as_mut() else { return out };
        if job_idle && b.tries < AUTO_OCR_MAX_TRIES && now - b.last >= AUTO_OCR_GAP_SEC {
            b.tries += 1;
            b.last = now;
            let (lv, tries) = (b.level, b.tries);
            log(&format!("[MAYHEM] OCR chạy (auto-level): mốc cấp {lv}, lần {tries}/{AUTO_OCR_MAX_TRIES}"));
            self.start_job(lv);
            out.extend(self.collect(now)); // inline mode finishes at once
        }
        out
    }

    // ---- offers / picks ----
    /// Python `read_screen(level, quiet)` (1656): button / manual read. Always runs now, cancels any
    /// in-flight auto run and resets the burst. `None` only when `quiet` and nothing was read.
    pub fn read_screen(&mut self, level: i64, quiet: bool) -> Option<Vec<String>> {
        if let Some(job) = self.job.take() {
            job.shared.lock().unwrap_or_else(|e| e.into_inner()).cancelled = true;
        }
        let had_burst = self.burst.is_some();
        let level = if level != 0 { level } else { self.want_level() };
        log(&format!("[MAYHEM] OCR chạy (button){}", if level != 0 { format!(": mốc cấp {level}") } else { String::new() }));
        self.ocr_runs.push(("button".into(), level));
        let res = run_ocr(&self.ocr);
        let (offers, lang) = offers_from_ocr(res.as_ref(), &self.db);
        if had_burst && self.burst.is_some() {
            if offers.len() >= AUTO_OCR_MIN_CARDS {
                self.end_burst("đã đọc bằng nút", false);
            } else {
                // reset the burst: fresh tries and window from now
                let now = (self.clock)();
                if let Some(b) = self.burst.as_mut() {
                    b.start = now;
                    b.tries = 0;
                    b.last = now;
                }
            }
        }
        if offers.len() < 2 {
            if quiet {
                return None;
            }
            return Some(vec!["Không đọc được thẻ lõi trên màn hình. Mở màn hình chọn lõi rồi bấm OCR, hoặc gõ tên.".into()]);
        }
        let lang = if lang.is_empty() { SPEAK_LANG.to_string() } else { lang };
        Some(self.offer(&offers, level, &lang))
    }

    /// Python `offer(offers, level, lang)` (1678).
    pub fn offer(&mut self, offers: &[Augment], level: i64, lang: &str) -> Vec<String> {
        if self.prof.is_none() {
            let c = self.state.champion.clone();
            self.set_champion(&c);
        }
        let mut out = Vec::new();
        let pend = self.state.pending.clone();
        let ids: Vec<String> = offers.iter().map(|a| a.id.clone()).collect();
        if pend.as_ref().is_some_and(|p| p.ids == ids) {
            return Vec::new(); // same screen already advised
        }
        // a reroll keeps the others
        let same_screen = pend.as_ref().is_some_and(|p| p.ids.iter().any(|i| ids.contains(i)));
        let mut level = level;
        if let Some(p) = &pend {
            if !same_screen {
                out.push("Chưa biết bạn chọn thẻ nào ở lần trước; gõ tên lõi đó khi tiện để tôi tính combo đúng.".into());
                self.state.offers.push(OfferRec { ids: p.ids.clone(), chosen: None, level: p.level });
            }
            if same_screen && level == 0 {
                level = p.level;
            }
        }
        let prof = self.prof.clone().unwrap_or_default();
        let (speech, full) = advise(offers, &prof, &self.picks(), Some(&self.db), level, lang, self.state.advised == 0);
        self.state.pending = Some(Pending { ids, level, lang: lang.into(), t: (self.clock)() });
        self.state.advised += 1;
        self.save();
        self.write_advice(&full);
        log(&format!("[MAYHEM]\n{full}"));
        out.push(speech);
        out
    }

    /// Python `offer_names(names, level)` (1700): typed fallback.
    pub fn offer_names(&mut self, names: &[String], level: i64) -> Vec<String> {
        let (mut offers, mut bad, mut langs) = (Vec::new(), Vec::new(), Vec::new());
        for n in names {
            let (a, s, lang) = self.db.match_title(n);
            match a {
                Some(a) if s >= 0.6 => {
                    offers.push(a.clone());
                    langs.push(lang);
                }
                _ => bad.push(n.clone()),
            }
        }
        let mut msg = if bad.is_empty() { Vec::new() } else { vec![format!("Không nhận ra: {}.", bad.join(", "))] };
        if offers.is_empty() {
            return msg;
        }
        let lang = crate::ocr::most_common(langs.iter().map(String::as_str));
        msg.extend(self.offer(&offers, level, &lang));
        msg
    }

    /// Python `choose(which)` (1715): "1".."n" = card on the pending screen, else a typed name.
    pub fn choose(&mut self, which: &str) -> Vec<String> {
        let pend = self.state.pending.clone();
        let w = which.trim();
        let mut aug: Option<Augment> = None;
        if !w.is_empty() && w.chars().all(|c| c.is_ascii_digit()) && pend.is_some() {
            let p = pend.as_ref().unwrap();
            if let Ok(i) = w.parse::<usize>() {
                if i >= 1 && i - 1 < p.ids.len() {
                    aug = self.db.by_id(&p.ids[i - 1]).cloned();
                }
            }
        } else if !w.is_empty() {
            let (a, s, _) = self.db.match_title(which);
            aug = a.filter(|_| s >= 0.6).cloned();
        }
        let Some(aug) = aug else { return vec!["Không xác định được thẻ đã chọn.".into()] };
        if !self.state.picks.contains(&aug.id) {
            self.state.picks.push(aug.id.clone());
        }
        if self.burst.is_some() {
            self.end_burst("người chơi đã chọn lõi", false);
        }
        if let Some(p) = &pend {
            self.state.offers.push(OfferRec { ids: p.ids.clone(), chosen: Some(aug.id.clone()), level: p.level });
            self.state.pending = None;
        }
        self.save();
        let lang = pend.map(|p| p.lang).unwrap_or_else(|| SPEAK_LANG.into());
        let hint = self.prof.as_ref().map(|p| combo_hint(p, &self.picks())).unwrap_or_default();
        vec![format!("Đã ghi nhận {}. {hint}", aug_name(&aug, &lang)).trim().to_string()]
    }

    /// Python `pick(idx)` (1739): player confirms the card taken (overlay cmd "pick", 1..PICK_MAX).
    pub fn pick(&mut self, idx: &str) -> Vec<String> {
        let Ok(i) = idx.trim().parse::<i64>() else { return vec!["Số thẻ không hợp lệ.".into()] };
        let Some(pend) = self.state.pending.clone().filter(|p| !p.ids.is_empty()) else {
            return vec!["Chưa có thẻ lõi nào đang chờ chọn. Bấm OCR khi màn chọn lõi hiện ra.".into()];
        };
        let n = PICK_MAX.min(pend.ids.len()) as i64;
        if !(1..=n).contains(&i) {
            return vec![format!("Chỉ chọn thẻ từ 1 đến {n}.")];
        }
        let aug = self.db.by_id(&pend.ids[(i - 1) as usize]).cloned();
        let mut out = self.choose(&i.to_string());
        log(&format!(
            "[MAYHEM] Xác nhận lõi thẻ {i}: {}; đang có: {}",
            aug.as_ref().map(|a| a.name_en.as_str()).unwrap_or("?"),
            self.picks().iter().map(|a| a.name_en.clone()).collect::<Vec<_>>().join(", ")
        ));
        let items = self.items_db();
        let need = match &aug {
            Some(a) if !items.is_empty() => build::augment_items(&[a], &items),
            _ => Vec::new(),
        };
        if let Some((iid, _)) = need.first() {
            out.push(format!("Lõi này cần {}: mua món đó trước.", self.item_name(*iid)));
            self.build_t = -1e9; // re-evaluate the buy list on the next poll
        }
        out
    }

    /// Python `on_key(ch)` (1763) without the console 't' prompt: "g" = read, "1".."4" = choose.
    pub fn on_key(&mut self, ch: &str) -> Vec<String> {
        let ch = ch.to_lowercase();
        if ch == "g" {
            let lv = self.want_level();
            return self.read_screen(lv, false).unwrap_or_default();
        }
        if !ch.is_empty() && "1234".contains(ch.as_str()) && self.state.pending.is_some() {
            return self.choose(&ch);
        }
        Vec::new()
    }

    fn write_advice(&self, text: &str) {
        if self.write_files {
            let _ = std::fs::create_dir_all(&self.base);
            let _ = std::fs::write(self.base.join(crate::ADVICE_NAME), format!("{text}\n"));
        }
    }

    /// Base dir (for CLI/status).
    pub fn base(&self) -> &Path {
        &self.base
    }
}

fn mayhem_tips(v: Vec<String>) -> Vec<Tip> {
    v.into_iter().map(|t| Tip::with(t, lc_core::Category::Mayhem, lc_core::Priority::Low)).collect()
}

impl lc_core::Coach for MayhemAdvisor {
    fn name(&self) -> &'static str {
        "aram"
    }

    fn detect(&mut self, snap: &GameSnapshot) -> Vec<Tip> {
        mayhem_tips(self.step_text(snap))
    }

    /// overlay_engine.py 134-153: ocr / choose / reset. (Python "pick" has no `Command` variant yet:
    /// call [`MayhemAdvisor::pick`] directly; see the crate report.)
    fn command(&mut self, cmd: &Command, _snap: Option<&GameSnapshot>) -> Vec<Tip> {
        match cmd {
            Command::Ocr => {
                let lv = self.want_level();
                match self.read_screen(lv, false) {
                    Some(lines) if !lines.is_empty() => mayhem_tips(lines),
                    _ => vec![Tip::with("OCR: không đọc được lựa chọn nào.", lc_core::Category::System, lc_core::Priority::Low)],
                }
            }
            Command::Choose { which } => mayhem_tips(self.choose(which)),
            Command::Reset => {
                let champ = self.state.champion.clone();
                self.reset("", &champ, 0.0);
                vec![Tip::silent("Đã reset trạng thái trận.", lc_core::Category::System)]
            }
            _ => Vec::new(),
        }
    }
}
