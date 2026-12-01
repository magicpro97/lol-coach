//! Champ-select session model. Python draft_coach.py `Member` (814), `Draft` (823), `_pos` (840),
//! `parse_session(session, db, pickable_ids, queue)` (846), `infer_roles(d, db)` (907).
//! Input = LCU `/lol-champ-select/v1/session` JSON (fixture builder: [`Fx`], Python `fx_session`
//! line 1652, and [`act`], Python `act` line 1667).

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{json, Value};

use crate::champ::ChampDb;
use crate::tables::{py_int, ROLES};

/// Python `class Member` (814).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Member {
    /// `cellId` (None when the row has none).
    pub cell: Option<i64>,
    /// norm champion key (picked, locked or hovered).
    pub key: Option<String>,
    pub locked: bool,
    pub hover: bool,
    /// Assigned position, or the one inferred by [`infer_roles`].
    pub role: Option<String>,
    /// True when `role` came from `assignedPosition` (not inferred).
    pub role_known: bool,
    pub is_me: bool,
    /// (spell1Id, spell2Id); 11 = Smite.
    pub spells: [Option<i64>; 2],
}

/// Python `Draft.my_action` (832): `{"id", "type", "inProgress"}`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MyAction {
    pub id: Option<i64>,
    pub typ: Option<String>,
}

/// Python `class Draft` (823).
#[derive(Debug, Clone, Default)]
pub struct Draft {
    /// (gameId, chat room id): a new value means a new champ select.
    pub key: (Value, Value),
    pub allies: Vec<Member>,
    pub enemies: Vec<Member>,
    /// Banned champion keys (sorted, like Python's `sorted(d.bans)` in render_full).
    pub bans: BTreeSet<String>,
    pub timer_phase: String,
    /// Seconds left in the current timer phase (Python `round(ms / 1000)`), `None` if unknown.
    pub time_left: Option<i64>,
    pub my_action: Option<MyAction>,
    pub is_aram: bool,
    pub bench: Vec<String>,
    /// Ranked blind pick: no bans and no enemy champion visible.
    pub blind: bool,
    pub pickable: Option<HashSet<String>>,
    /// Client game version ("16.23.x"), set by the caller (Python `d.patch`).
    pub patch: Option<String>,
}

impl Draft {
    /// Python `d.me`: the ally row of the local player.
    pub fn me(&self) -> Option<&Member> {
        self.allies.iter().find(|m| m.is_me)
    }
}

/// Python truthiness of a JSON value.
pub(crate) fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// `int(x or 0)`.
fn int0(v: Option<&Value>) -> i64 {
    if truthy(v) {
        v.and_then(py_int).unwrap_or(0)
    } else {
        0
    }
}

/// Python `_pos` (840): LCU `assignedPosition` -> role code, `None` when blank/unknown.
pub fn pos(p: Option<&str>) -> Option<String> {
    let p = p.unwrap_or("").to_uppercase();
    match p.as_str() {
        "SUPPORT" => Some("UTILITY".into()),
        "MID" => Some("MIDDLE".into()),
        "ADC" | "BOT" => Some("BOTTOM".into()),
        "TOP" | "JUNGLE" | "MIDDLE" | "BOTTOM" | "UTILITY" => Some(p),
        _ => None,
    }
}

/// Python `parse_session` (846).
pub fn parse_session(session: &Value, db: &ChampDb, pickable_ids: Option<&[i64]>, queue: Option<&Value>) -> Draft {
    let mut d = Draft::default();
    let chat = session.get("chatDetails");
    let room = chat.and_then(|c| c.get("multiUserChatId")).filter(|v| truthy(Some(*v))).or_else(|| chat.and_then(|c| c.get("chatRoomName")));
    d.key = (session.get("gameId").cloned().unwrap_or(Value::Null), room.cloned().unwrap_or(Value::Null));
    let me_cell = session.get("localPlayerCellId").and_then(py_int);
    let actions: Vec<&Value> = session
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|g| g.as_array().into_iter().flatten())
        .collect();
    let cell_of = |a: &Value| a.get("actorCellId").and_then(py_int);
    let typ = |a: &Value| a.get("type").and_then(Value::as_str).map(str::to_string);
    let mut locked_cells: HashMap<Option<i64>, i64> = HashMap::new();
    let mut progress_cells: HashMap<Option<i64>, i64> = HashMap::new();
    for a in &actions {
        let t = typ(a);
        if t.as_deref() == Some("pick") && truthy(a.get("championId")) {
            let cid = int0(a.get("championId"));
            if truthy(a.get("completed")) {
                locked_cells.insert(cell_of(a), cid);
            } else {
                progress_cells.insert(cell_of(a), cid);
            }
        }
        if t.as_deref() == Some("ban") && truthy(a.get("completed")) && truthy(a.get("championId")) {
            if let Some(c) = db.get_id(int0(a.get("championId"))) {
                d.bans.insert(c.key.clone());
            }
        }
    }
    let bans = session.get("bans");
    let ban_list = |k: &str| -> Vec<Value> {
        bans.and_then(|b| b.get(k)).and_then(Value::as_array).cloned().unwrap_or_default()
    };
    for cid in ban_list("myTeamBans").iter().chain(ban_list("theirTeamBans").iter()) {
        if truthy(Some(cid)) {
            if let Some(c) = db.get_id(py_int(cid).unwrap_or(0)) {
                d.bans.insert(c.key.clone());
            }
        }
    }
    // my current action: the first not-completed action of mine that is in progress
    for a in &actions {
        if cell_of(a) == me_cell && !truthy(a.get("completed")) && truthy(a.get("isInProgress")) {
            d.my_action = Some(MyAction { id: a.get("id").and_then(py_int), typ: typ(a) });
            break;
        }
    }
    let timer = session.get("timer");
    d.timer_phase = timer.and_then(|t| t.get("phase")).and_then(Value::as_str).unwrap_or("").to_string();
    d.time_left = timer
        .and_then(|t| t.get("adjustedTimeLeftInPhase"))
        .and_then(Value::as_f64)
        .filter(|tl| *tl > 0.0)
        .map(|tl| (tl / 1000.0).round_ties_even() as i64);
    let mode = queue.and_then(|q| q.get("gameMode")).and_then(Value::as_str);
    d.is_aram = truthy(session.get("benchEnabled")) || matches!(mode, Some("ARAM") | Some("KIWI"));
    d.bench = session
        .get("benchChampions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| db.get_id(int0(b.get("championId"))).map(|c| c.key.clone()))
        .collect();

    let is_aram = d.is_aram;
    let no_actions = actions.is_empty();
    let finalization = d.timer_phase == "FINALIZATION";
    let member = |row: &Value, mine: bool| -> Member {
        let cell = row.get("cellId").and_then(py_int);
        let mut cid = int0(row.get("championId"));
        let intent = int0(row.get("championPickIntent"));
        let mut locked = locked_cells.contains_key(&cell) || (cid != 0 && is_aram);
        let mut hover = false;
        if cid == 0 {
            cid = progress_cells.get(&cell).copied().filter(|c| *c != 0).unwrap_or(intent);
            hover = cid != 0;
        } else if !locked_cells.contains_key(&cell) && !is_aram {
            // championId present but no completed pick action: blind pick lock or a hover
            locked = no_actions || finalization;
            hover = !locked;
        }
        let c = if cid != 0 { db.get_id(cid) } else { None };
        let spell = |k: &str| row.get(k).and_then(py_int);
        Member {
            cell,
            key: c.map(|c| c.key.clone()),
            locked: locked && c.is_some(),
            hover: hover && c.is_some(),
            role: pos(row.get("assignedPosition").and_then(Value::as_str)),
            role_known: false,
            is_me: mine && cell == me_cell,
            spells: [spell("spell1Id"), spell("spell2Id")],
        }
    };
    let team = |k: &str, mine: bool| -> Vec<Member> {
        session
            .get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|r| {
                let mut m = member(r, mine);
                m.role_known = m.role.is_some();
                m
            })
            .collect()
    };
    d.allies = team("myTeam", true);
    d.enemies = team("theirTeam", false);
    let any_ban_action = actions.iter().any(|a| typ(a).as_deref() == Some("ban"));
    d.blind = !(truthy(bans.and_then(|b| b.get("numBans"))) || any_ban_action)
        && !d.is_aram
        && !d.enemies.iter().any(|e| e.key.is_some());
    if let Some(ids) = pickable_ids.filter(|ids| !ids.is_empty()) {
        d.pickable = Some(ids.iter().filter_map(|i| db.get_id(*i).map(|c| c.key.clone())).collect());
    }
    infer_roles(&mut d, db);
    d
}

/// `itertools.permutations(items, k)` in the same (lexicographic index) order.
fn permutations<T: Clone>(items: &[T], k: usize, f: &mut impl FnMut(&[T])) {
    fn rec<T: Clone>(items: &[T], k: usize, used: &mut Vec<bool>, cur: &mut Vec<T>, f: &mut impl FnMut(&[T])) {
        if cur.len() == k {
            f(cur);
            return;
        }
        for i in 0..items.len() {
            if !used[i] {
                used[i] = true;
                cur.push(items[i].clone());
                rec(items, k, used, cur, f);
                cur.pop();
                used[i] = false;
            }
        }
    }
    rec(items, k, &mut vec![false; items.len()], &mut Vec::with_capacity(k), f);
}

/// Python `infer_roles` (907): members whose assignedPosition is blank get the best assignment
/// of their champions' default roles (Smite = jungle) to the roles still unclaimed on that team.
pub fn infer_roles(d: &mut Draft, db: &ChampDb) {
    for team in [&mut d.allies, &mut d.enemies] {
        let known: HashSet<String> = team.iter().filter(|m| m.role_known).filter_map(|m| m.role.clone()).collect();
        let open_roles: Vec<&str> = ROLES.iter().copied().filter(|r| !known.contains(*r)).collect();
        let todo: Vec<usize> = (0..team.len()).filter(|&i| !team[i].role_known && team[i].key.is_some()).collect();
        if todo.is_empty() || open_roles.is_empty() {
            continue;
        }
        let pref = |m: &Member, r: &str| -> f64 {
            if m.spells.contains(&Some(11)) {
                return if r == "JUNGLE" { 4.0 } else { -2.0 };
            }
            let rl = db.roles(m.key.as_deref().unwrap_or(""));
            match rl.iter().position(|x| *x == r) {
                Some(i) => 3.0 - i as f64 * 0.8,
                None => 0.0,
            }
        };
        let k = todo.len().min(open_roles.len());
        let mut best: Option<Vec<&str>> = None;
        let mut best_score = -1e9;
        permutations(&open_roles, k, &mut |perm| {
            let score = todo.iter().zip(perm).fold(0.0, |s, (&i, r)| s + pref(&team[i], *r));
            if score > best_score {
                best = Some(perm.to_vec());
                best_score = score;
            }
        });
        for (&i, r) in todo.iter().zip(best.unwrap_or_default()) {
            if pref(&team[i], r) > 0.0 {
                team[i].role = Some(r.to_string());
            }
        }
    }
}

// -- fixtures (Python `fx_session` / `act`, lines 1652-1669; used by tests, golden and demo) --

/// One team row of [`Fx`]: Python `row(cell, cid=0, pos="", intent=0, spells=(0, 0))`.
#[derive(Debug, Clone, Default)]
pub struct FxRow {
    pub cell: i64,
    pub cid: i64,
    pub pos: String,
    pub intent: i64,
    pub spells: (i64, i64),
}

/// `row(cell, cid, pos)`; chain [`FxRow::intent`] / [`FxRow::spells`] for the rest.
pub fn row(cell: i64, cid: i64, pos: &str) -> FxRow {
    FxRow { cell, cid, pos: pos.to_string(), ..Default::default() }
}

impl FxRow {
    pub fn intent(mut self, cid: i64) -> FxRow {
        self.intent = cid;
        self
    }
    pub fn spells(mut self, a: i64, b: i64) -> FxRow {
        self.spells = (a, b);
        self
    }
}

/// Python `fx_session(my_team, their_team, actions=None, me=0, phase="BAN_PICK",
/// time_left_ms=25000, bans=None, bench=None, game_id=1)` as a builder.
#[derive(Debug, Clone)]
pub struct Fx {
    pub my: Vec<FxRow>,
    pub their: Vec<FxRow>,
    pub actions: Value,
    pub me: i64,
    pub phase: String,
    pub time_left_ms: i64,
    pub bans: Option<Value>,
    pub bench: Option<Vec<i64>>,
    pub game_id: i64,
}

impl Fx {
    pub fn new(my: &[FxRow], their: &[FxRow]) -> Fx {
        Fx {
            my: my.to_vec(),
            their: their.to_vec(),
            actions: json!([]),
            me: 0,
            phase: "BAN_PICK".into(),
            time_left_ms: 25000,
            bans: None,
            bench: None,
            game_id: 1,
        }
    }
    /// Action groups: `json!([[act(..)], [act(..), act(..)]])`.
    pub fn actions(mut self, a: Value) -> Fx {
        self.actions = a;
        self
    }
    pub fn phase(mut self, p: &str) -> Fx {
        self.phase = p.into();
        self
    }
    pub fn time_left_ms(mut self, ms: i64) -> Fx {
        self.time_left_ms = ms;
        self
    }
    pub fn bans(mut self, b: Value) -> Fx {
        self.bans = Some(b);
        self
    }
    pub fn bench(mut self, ids: &[i64]) -> Fx {
        self.bench = Some(ids.to_vec());
        self
    }
    pub fn game_id(mut self, id: i64) -> Fx {
        self.game_id = id;
        self
    }
    pub fn build(&self) -> Value {
        let row = |r: &FxRow| {
            json!({"cellId": r.cell, "championId": r.cid, "championPickIntent": r.intent, "assignedPosition": r.pos,
                   "summonerId": 1000 + r.cell, "spell1Id": r.spells.0, "spell2Id": r.spells.1})
        };
        let actions = if truthy(Some(&self.actions)) { self.actions.clone() } else { json!([]) };
        let bans = self.bans.clone().filter(|b| truthy(Some(b))).unwrap_or_else(|| json!({"myTeamBans": [], "theirTeamBans": [], "numBans": 0}));
        let bench: Vec<Value> = self.bench.iter().flatten().map(|c| json!({"championId": c})).collect();
        json!({
            "gameId": self.game_id, "localPlayerCellId": self.me,
            "myTeam": self.my.iter().map(row).collect::<Vec<_>>(), "theirTeam": self.their.iter().map(row).collect::<Vec<_>>(),
            "actions": actions, "bans": bans,
            "timer": {"phase": self.phase, "adjustedTimeLeftInPhase": self.time_left_ms},
            "benchEnabled": self.bench.is_some(), "benchChampions": bench,
            "chatDetails": {"multiUserChatId": format!("room{}", self.game_id)},
        })
    }
}

/// Python `act(aid, cell, typ, cid=0, done=False, now=False)` (1667).
pub fn act(aid: i64, cell: i64, typ: &str, cid: i64, done: bool, now: bool) -> Value {
    json!({"id": aid, "actorCellId": cell, "type": typ, "championId": cid, "completed": done, "isInProgress": now})
}
