//! `SrCoach`: port of `class Coach` (lol_coach.py lines 755-2025).
//!
//! Python call graph preserved:
//! `step(data)` (834) = `detect(data)` (872) -> `selector.select(tips, t, kinds)`.
//! `detect`: mode guard (`mode_supported`, log once "Chế độ ... tắt coach") -> first poll at
//! t >= `CATCHUP_MIN_T` runs `_catch_up` (887: one silent `_step`, returns only
//! "Đã kết nối, trận đang ở phút N. ...") -> else `_step` (910).
//! `_step` (910-1806) is ported block by block in [`SrCoach::step_inner`] with the Python block
//! numbers as comments: matchup intro, low-talk queue, phase macro, jungle opening, habits,
//! 1 death streak, 2 recall gold, 2b low HP, 3 CS/min, 4 dragon, 5 baron, 5b objectives up,
//! 5c-5i jungle, 5s support, 5j enemy-jungle voice, 6 tactical events, 6a teamfight, 6b ward/level
//! gap, 6c farm denied, 6d/6e enemy items, 7 numbers, 7b team fighting, 8 self-check question,
//! 9 macro posture, 9 fed enemy, 9b level milestones, 9c KDA, 10 low-priority reminders.
//!
//! Python object identity (`p is me`, `_player_by_name(n) is ej`) is ported as "same index in
//! this poll's `allPlayers`": the live API sends a fresh document every poll, so a player bound
//! on an earlier poll is never identical to a row of the current one.
//!
//! Hot path: pure CPU on one snapshot. The only I/O, the `enemy_jungler.txt` status line
//! (`_write_ejg`, which Python writes every poll), is handed to one background writer thread that
//! blocks on a channel (no busy wait) and keeps only the newest line.

use crate::consts::*;
use crate::jungle::{predict_path, route_text, EnemyJungle, PathPrediction, Sighting};
use crate::selector::TipSelector;
use crate::support::{infer_pos, item_counts, spell_keys, sup_build_text, sup_class, sup_vis_target};
use crate::tables::{champ_tip, jg_meta, norm_key};
use crate::tables::{
    CHAMP_ENEMY_TIPS, CHAMP_SELF_TIPS, DEATH_ADVICE, JG_CLEAR_TIPS, JG_STYLE_TIPS, JUNGLE_MACRO_LESSONS, JUNGLE_SELF_TIPS,
    MACRO_LESSONS, SUP_FIGHT, SUP_FIGHT_DEFAULT, SUP_PLAN, SUP_PLAN_DEFAULT, SUP_ULT_TIPS, SUP_VS,
};
use crate::{mmss, history::MatchRow};
use lc_core::{Command, Event, GameSnapshot, Player, Tip};
use lc_ddragon::items::item_name;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{mpsc, Mutex, OnceLock};

/// Cooldown attribute named by a low-priority line (Python `setattr(self, cd, t)` in `_mark`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cd {
    StaleWarn,
    FarmRoute,
    SupRoam,
    LaneStall,
    OwnStall,
    Trinket,
    Minimap,
    TabCheck,
}

/// One low-priority candidate: (text, one-shot key, cooldown attribute).
type Low = (String, Option<String>, Option<Cd>);

/// One logged champion kill: Python `kill_log[EventID] = (t, won)` extended with fight ownership.
#[derive(Debug, Clone, Copy)]
pub struct KillRec {
    /// Event time, or the poll time when the event carries none.
    pub time: f64,
    /// The victim was an enemy.
    pub won: bool,
    /// The fight counts as mine: I took part, or a participant is in my lane (UTILITY = bot lane).
    pub mine: bool,
}

/// Coach state. Field names follow Python `Coach.__init__` (lines 756-832) one-to-one; `-999.0`
/// "never" sentinels are kept as `f64` so the cooldown arithmetic ports literally.
#[derive(Debug)]
pub struct SrCoach {
    pub habits: BTreeSet<String>,
    pub announced_matchup: bool,
    pub announced_phases: BTreeSet<String>,
    // cooldown timestamps (game seconds; -999.0 = never)
    pub last_gold_warn: f64,
    pub last_cs_check: i64,
    pub last_dragon_warn: f64,
    pub last_baron_warn: f64,
    pub last_num_adv_warn: f64,
    pub last_ward_warn: f64,
    pub last_lvl_warn: f64,
    pub last_deny_warn: f64,
    pub cs_gap: i64,
    pub cs_gap_time: f64,
    pub last_item_warn: f64,
    pub last_fight_ping: f64,
    pub warned_items: BTreeSet<String>,
    pub last_kp: i64,
    pub last_kp_time: f64,
    pub last_macro_tick: i64,
    pub last_macro_q: f64,
    pub last_adc_warn: f64,
    pub seen_events: BTreeSet<i64>,
    pub warned_fed: BTreeSet<String>,
    pub death_times: Vec<f64>,
    pub objective_lost_while_dead: i64,
    pub prev_deaths: i64,
    // attach (mid-game start)
    pub attached: bool,
    pub catching_up: bool,
    pub upcoming: Vec<(String, f64)>,
    pub objs_up: Vec<String>,
    pub snapshots: Vec<MatchRow>,
    // jungle
    /// "mine" / "theirs" -> objective key -> count.
    pub obj_taken: BTreeMap<String, BTreeMap<String, i64>>,
    pub enemy_jg_seen: Option<(f64, String)>,
    pub last_gank_call: f64,
    pub last_grub_call: f64,
    pub last_back_t: f64,
    pub prev_gold: Option<f64>,
    pub last_hp_warn: f64,
    pub gank_pending: Option<(f64, i64, String)>,
    pub last_farm_route: f64,
    pub ejg: EnemyJungle,
    pub my_pred: Option<PathPrediction>,
    pub last_stale_warn: f64,
    pub last_ejg_stall_warn: f64,
    pub last_lane_stall: f64,
    pub last_own_stall: f64,
    pub last_minimap: f64,
    pub last_trinket: f64,
    pub last_low_talk: f64,
    pub last_any_tip: f64,
    pub own_cs_rise: Option<(i64, f64)>,
    pub ward_rise: Option<(f64, f64)>,
    pub lane_cs: HashMap<String, (i64, f64, bool)>,
    /// Death cause -> count, in first-seen order (Python dict order decides `max` ties).
    pub death_causes: Vec<(String, i64)>,
    // support
    pub last_sup_roam: f64,
    pub last_sup_adc: f64,
    pub last_sup_cw: f64,
    pub last_sup_kp: f64,
    pub sup_cw_prev: Option<i64>,
    pub sup_cw_buys: i64,
    pub mode_off_printed: bool,
    pub last_t: f64,
    // selection
    pub selector: TipSelector,
    /// explicit kind per text (Python `self.kinds`, filled by `_tag`).
    pub kinds: HashMap<String, String>,
    /// kill EventID -> time, enemy died, fight ownership (see [`KillRec`]).
    pub kill_log: HashMap<i64, KillRec>,
    pub last_teamfight: f64,
    pub opp_items_seen: Option<BTreeSet<i64>>,
    pub last_tab_check: f64,
    /// Lane set by the player (keys 1-5), Python `pos_override`.
    pub pos_override: String,
    /// True when the UI can answer the lane question (Python `ask_keys`).
    pub ask_keys: bool,
    pub asked_pos: bool,
    /// Python module flag `_WRITE_STATUS` (495): false in tests so enemy_jungler.txt is untouched.
    pub write_status: bool,
    /// Python `LOG_DIR / "enemy_jungler.txt"`; tests point it at a temp dir.
    pub status_path: PathBuf,
    /// State of the macro-lesson pick (Python `random.choice`). Fixed in tests.
    pub rng: u64,
}

impl SrCoach {
    /// Python `Coach.__init__(habits)` (line 756). `habits = None` -> `history::load_bad_habits`.
    pub fn new(habits: Option<BTreeSet<String>>) -> Self {
        let habits = habits.unwrap_or_else(|| crate::history::load_bad_habits(&lc_core::paths::log_dir()));
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        let mut obj_taken = BTreeMap::new();
        obj_taken.insert("mine".to_string(), BTreeMap::new());
        obj_taken.insert("theirs".to_string(), BTreeMap::new());
        SrCoach {
            habits,
            announced_matchup: false,
            announced_phases: BTreeSet::new(),
            last_gold_warn: -999.0,
            last_cs_check: 0,
            last_dragon_warn: -999.0,
            last_baron_warn: -999.0,
            last_num_adv_warn: -999.0,
            last_ward_warn: -999.0,
            last_lvl_warn: -999.0,
            last_deny_warn: -999.0,
            cs_gap: 0,
            cs_gap_time: 0.0,
            last_item_warn: -999.0,
            last_fight_ping: -999.0,
            warned_items: BTreeSet::new(),
            last_kp: 0,
            last_kp_time: 0.0,
            last_macro_tick: 0,
            last_macro_q: -999.0,
            last_adc_warn: -999.0,
            seen_events: BTreeSet::new(),
            warned_fed: BTreeSet::new(),
            death_times: Vec::new(),
            objective_lost_while_dead: 0,
            prev_deaths: 0,
            attached: false,
            catching_up: false,
            upcoming: Vec::new(),
            objs_up: Vec::new(),
            snapshots: Vec::new(),
            obj_taken,
            enemy_jg_seen: None,
            last_gank_call: -999.0,
            last_grub_call: -999.0,
            last_back_t: 0.0,
            prev_gold: None,
            last_hp_warn: -999.0,
            gank_pending: None,
            last_farm_route: -999.0,
            ejg: EnemyJungle::new(),
            my_pred: None,
            last_stale_warn: -999.0,
            last_ejg_stall_warn: -999.0,
            last_lane_stall: -999.0,
            last_own_stall: -999.0,
            last_minimap: -999.0,
            last_trinket: -999.0,
            last_low_talk: -999.0,
            last_any_tip: -999.0,
            own_cs_rise: None,
            ward_rise: None,
            lane_cs: HashMap::new(),
            death_causes: Vec::new(),
            last_sup_roam: -999.0,
            last_sup_adc: -999.0,
            last_sup_cw: -999.0,
            last_sup_kp: -999.0,
            sup_cw_prev: None,
            sup_cw_buys: 0,
            mode_off_printed: false,
            last_t: 0.0,
            selector: TipSelector::new(),
            kinds: HashMap::new(),
            kill_log: HashMap::new(),
            last_teamfight: -999.0,
            opp_items_seen: None,
            last_tab_check: -999.0,
            pos_override: String::new(),
            ask_keys: false,
            asked_pos: false,
            write_status: true,
            status_path: lc_core::paths::enemy_jungler_file(),
            rng: seed | 1,
        }
    }

    /// Python `_live_coach(habits)` (line 2039): coach for tests (no status file writes), behaving
    /// as if attached from minute 0. Fixed macro-lesson seed.
    pub fn for_test(habits: BTreeSet<String>) -> Self {
        let mut c = Self::new(Some(habits));
        c.attached = true;
        c.write_status = false;
        c.rng = 0x2545_F491_4F6C_DD1D;
        c
    }

    /// Python `Coach.detect` (line 872) returning plain strings (golden-test form).
    pub fn detect_text(&mut self, snap: &GameSnapshot) -> Vec<String> {
        if !crate::mode_supported(snap) {
            if !self.mode_off_printed {
                self.mode_off_printed = true;
                let gd = &snap.game_data;
                let mode = if gd.game_mode.is_empty() { "?".to_string() } else { gd.game_mode.clone() };
                let map = if gd.map_number == 0 { "?".to_string() } else { gd.map_number.to_string() };
                lc_log::log(&format!("[COACH] Chế độ {mode} (bản đồ {map}): tắt coach, chỉ hỗ trợ Summoner's Rift."));
            }
            return Vec::new();
        }
        if !self.attached {
            self.attached = true;
            let t0 = snap.game_time();
            if t0 >= CATCHUP_MIN_T {
                return self.catch_up(snap, t0);
            }
        }
        self.step_inner(snap)
    }

    /// Python `Coach.step` (line 834) returning plain strings: at most one line per turn.
    pub fn step_text(&mut self, snap: &GameSnapshot) -> Vec<String> {
        let tips = self.detect_text(snap);
        let t = snap.game_time();
        self.selector.select(&tips, t, &self.kinds)
    }

    /// Python `set_position(key)` (line 844): "Đã ghi nhận: <lane>." for keys 1-5.
    pub fn set_position(&mut self, key: &str) -> Option<String> {
        let pos = lookup(POS_KEYS, key)?;
        self.pos_override = pos.to_string();
        self.asked_pos = false;
        Some(format!("Đã ghi nhận: {}.", lookup(POS_VI, pos).unwrap_or("")))
    }

    /// Python `jungle_answer()` (line 1826): spoken answer for "where is the enemy jungler".
    pub fn jungle_answer(&self) -> String {
        self.ejg.status_line(self.last_t)
    }

    /// Python `_tag` (840): explicit selector kind for a line, then append it.
    fn tag(&mut self, tips: &mut Vec<String>, text: String, kind: &str) {
        self.kinds.insert(text.clone(), kind.to_string());
        tips.push(text);
    }

    /// Python `_ask_line` (862).
    fn ask_line(&mut self, champ: &str, pos: &str) -> Option<String> {
        if !champ.is_empty() && !pos.is_empty() {
            return None;
        }
        if pos.is_empty() && self.ask_keys {
            self.asked_pos = true;
            return Some("Chưa rõ bạn đi đường nào: bấm 1 Trên, 2 Rừng, 3 Giữa, 4 Dưới, 5 Hỗ Trợ.".into());
        }
        let missing: Vec<&str> = [("tướng", champ), ("đường", pos)].iter().filter(|(_, ok)| ok.is_empty()).map(|(w, _)| *w).collect();
        Some(format!("Chưa rõ {} của bạn, coach dùng lời khuyên chung.", missing.join(" và ")))
    }

    /// Python `random.choice(seq)` for the macro lesson (xorshift64; text never matters for logic).
    fn choose<'a>(&mut self, seq: &[&'a str]) -> &'a str {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        seq[(x % seq.len() as u64) as usize]
    }

    /// Python `_mark` (1808).
    fn mark(&mut self, key: Option<&str>, cd: Option<Cd>, t: f64) {
        if let Some(k) = key {
            self.announced_phases.insert(k.to_string());
        }
        if let Some(cd) = cd {
            *match cd {
                Cd::StaleWarn => &mut self.last_stale_warn,
                Cd::FarmRoute => &mut self.last_farm_route,
                Cd::SupRoam => &mut self.last_sup_roam,
                Cd::LaneStall => &mut self.last_lane_stall,
                Cd::OwnStall => &mut self.last_own_stall,
                Cd::Trinket => &mut self.last_trinket,
                Cd::Minimap => &mut self.last_minimap,
                Cd::TabCheck => &mut self.last_tab_check,
            } = t;
        }
    }

    fn said(&self, key: &str) -> bool {
        self.announced_phases.contains(key)
    }

    /// Insert `key` into `announced_phases`; true if it was new (Python `not in` + `add`).
    fn once(&mut self, key: &str) -> bool {
        if self.announced_phases.contains(key) {
            return false;
        }
        self.announced_phases.insert(key.to_string());
        true
    }

    /// Python `_catch_up` (887): started mid-game -> run one normal step with speech discarded so
    /// every past event, passed phase, cooldown and objective count is marked; say only what is ahead.
    fn catch_up(&mut self, snap: &GameSnapshot, t: f64) -> Vec<String> {
        let me_id = snap.active_player.id();
        if let Some(me) = snap.all_players.iter().find(|p| p.id() == me_id) {
            // past deaths are not a death streak and have no known time
            self.prev_deaths = me.scores.deaths;
        }
        self.last_back_t = t; // unknown when they last recalled; never claim "out N minutes" from history
        self.catching_up = true;
        self.step_inner(snap);
        self.catching_up = false;
        let mut line = format!("Đã kết nối, trận đang ở phút {}.", (t / 60.0).floor() as i64);
        let mut ahead: Vec<(f64, &str)> = self.upcoming.iter().filter(|(_, at)| *at > t).map(|(n, at)| (*at, n.as_str())).collect();
        ahead.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        if let Some(o) = self.objs_up.first() {
            line += &format!(" {o} đang có trên bản đồ.");
        } else if let Some((at, name)) = ahead.first() {
            line += &format!(" {name} ra lúc {}.", mmss(*at));
        }
        vec![line]
    }

    /// Python `_step` (910-1806).
    fn step_inner(&mut self, snap: &GameSnapshot) -> Vec<String> {
        let mut tips: Vec<String> = Vec::new();
        let t = snap.game_time();
        if t < 5.0 {
            return tips;
        }
        let active = &snap.active_player;
        let me_id = active.id();
        let gold = active.current_gold;
        let players: &[Player] = &snap.all_players;
        let Some(mi) = players.iter().position(|p| p.id() == me_id) else { return tips };
        let me = &players[mi];
        let my_team = me.team.as_str();
        let team_or_order = if my_team.is_empty() { "ORDER" } else { my_team };
        let my_champ = me.champion_name.as_str();
        let my_pos: String = if !me.position.is_empty() {
            me.position.clone()
        } else if !self.pos_override.is_empty() {
            self.pos_override.clone()
        } else {
            infer_pos(me).to_string()
        };
        let my_pos = my_pos.as_str();
        let is_support = my_pos == "UTILITY";
        let is_jungle = my_pos == "JUNGLE";
        let me_dead = me.is_dead;
        if t >= 20.0 && self.once("ask_facts") {
            if let Some(ask) = self.ask_line(my_champ, my_pos) {
                self.tag(&mut tips, ask, "ask");
            }
        }
        let enemies: Vec<usize> = (0..players.len()).filter(|&i| players[i].team != my_team).collect();

        if !self.announced_matchup {
            self.announced_matchup = true;
            let lane_opp = enemies.iter().map(|&i| &players[i]).find(|e| !my_pos.is_empty() && e.position == my_pos);
            let self_tip = if is_jungle { champ_tip(JUNGLE_SELF_TIPS, my_champ) } else { None }.or_else(|| champ_tip(CHAMP_SELF_TIPS, my_champ));
            if let Some(s) = self_tip {
                tips.push(s.to_string());
            }
            if is_jungle {
                let style = predict_path(my_champ, team_or_order).style;
                tips.push(lookup(JG_STYLE_TIPS, style.as_str()).unwrap_or("").to_string());
            }
            if let Some(o) = lane_opp.and_then(|o| champ_tip(CHAMP_ENEMY_TIPS, &o.champion_name)) {
                tips.push(o.to_string());
            }
            let heal_cnt = enemies.iter().filter(|&&i| HEALERS.contains(&players[i].champion_name.as_str())).count();
            if heal_cnt >= 2 {
                tips.push("Địch có nhiều hồi máu, nhớ lên Giảm Hồi Máu sớm.".into());
            }
            let tank_cnt = enemies.iter().filter(|&&i| TANKS.contains(&players[i].champion_name.as_str())).count();
            if tank_cnt >= 2 {
                tips.push("Địch nhiều chống chịu, nhớ lên Xuyên Giáp từ món thứ ba.".into());
            }
            for x in &tips {
                // opening matchup lines: plain tips, whatever words they contain
                self.kinds.entry(x.clone()).or_insert_with(|| "tip".into());
            }
        }

        if t < 30.0 {
            return tips;
        }
        self.last_t = t;
        // low-priority lines (farm tips, reminders, tracker staleness): (text, one-shot key, cooldown).
        // At most one is spoken, only in a step where nothing more important was said.
        let mut low: Vec<Low> = Vec::new();
        let mut ej: Option<usize> = enemies.iter().copied().find(|&i| players[i].position == "JUNGLE");
        if ej.is_none() {
            // no positions reported: fall back to the champion table
            ej = enemies.iter().copied().find(|&i| players[i].position.is_empty() && jg_meta(&players[i].champion_name).is_some());
        }
        let mut ejg_events: Vec<(String, i32)> = Vec::new();
        if let Some(j) = ej {
            self.ejg.bind(&players[j]);
            ejg_events = self.ejg.observe(t, &players[j]);
        }
        if is_jungle && self.my_pred.is_none() {
            self.my_pred = Some(predict_path(my_champ, team_or_order));
        }

        // Phase macro coaching (Opening Vision / Level 3 Gank / Early / Mid / Late)
        if self.once("macro_lesson") {
            let lesson = self.choose(if is_jungle { JUNGLE_MACRO_LESSONS } else { MACRO_LESSONS });
            tips.push(format!("Khái niệm macro: {lesson}"));
        }
        if self.once("vision_0") {
            tips.push(if is_jungle {
                "Mở màn: chọn hướng dọn rừng kết thúc ở phía đường có lợi thế để gank cấp 3, nhờ đường gần hỗ trợ bãi đầu.".into()
            } else {
                "Mở màn: cắm mắt bụi sông hoặc bãi chim địch trước 1 phút 20 để dò hướng rừng địch.".into()
            });
        }
        if is_jungle {
            if t >= 60.0 && self.once("jg_smite") {
                tips.push(format!(
                    "Trừng Phạt: giữ một lượt khi gần Rồng, Sứ Giả hoặc Baron. Có {SMITE_CHARGES} lượt, mỗi lượt hồi {} giây.",
                    SMITE_RECHARGE as i64
                ));
            }
            if !self.said("jg_route") {
                if let Some(mp) = &self.my_pred {
                    let mut line = format!(
                        "Bạn là {}, {my_champ}, lộ trình gợi ý {}. Xong vòng đầu khoảng {} {}, gank đầu ở {}.",
                        lookup(TEAM_VI, my_team).unwrap_or("phe xanh"),
                        route_text(mp),
                        mmss(mp.clear_end),
                        lookup(SIDE_VI, mp.end_side.as_str()).unwrap_or(""),
                        mp.gank_lane
                    );
                    if !mp.known {
                        line += " Chưa có dữ liệu riêng cho tướng này, dùng lộ trình chung.";
                    }
                    tips.push(line);
                    self.announced_phases.insert("jg_route".into());
                }
            }
            if t >= 100.0 && !self.said("jg_invade") {
                if let Some(ep) = &self.ejg.pred {
                    let line = if t < 200.0 {
                        let (last, first) = (ep.order.last().map(String::as_str).unwrap_or(""), ep.order[0].as_str());
                        let last_t = ep.timeline[ep.order.len()].start;
                        let first_back =
                            CAMP_SPAWN + ep.per_camp + if matches!(first, "red" | "blue") { BUFF_RESPAWN } else { SMALL_CAMP_RESPAWN };
                        Some(format!(
                            "Cướp được bãi {} của địch dự kiến còn nguyên đến {}, bãi {} hồi lại khoảng {}. Chỉ vào khi đường gần có ưu thế.",
                            lookup(CAMP_VI, last).unwrap_or(""),
                            mmss(last_t),
                            lookup(CAMP_VI, first).unwrap_or(""),
                            mmss(first_back)
                        ))
                    } else {
                        None
                    };
                    self.announced_phases.insert("jg_invade".into());
                    tips.extend(line);
                }
            }
        }
        if let Some(j) = ej {
            if !self.said("ejg_meta") {
                if let Some(ep) = &self.ejg.pred {
                    let line = if t <= 150.0 {
                        let e = &players[j];
                        let mut line = format!(
                            "Dự đoán theo meta: rừng địch {} ({}) thường bắt đầu {} rồi {}, kết thúc {}, gank đầu khoảng {} ở {}.",
                            e.champion_name,
                            lookup(TEAM_VI, e.team.as_str()).unwrap_or("địch"),
                            lookup(CAMP_VI, ep.order[0].as_str()).unwrap_or(""),
                            lookup(CAMP_VI, ep.order[1].as_str()).unwrap_or(""),
                            lookup(SIDE_VI, ep.end_side.as_str()).unwrap_or(""),
                            mmss(ep.gank_win.0),
                            ep.gank_lane
                        );
                        if !ep.known {
                            line += " Chưa có dữ liệu riêng cho tướng này.";
                        }
                        Some(line)
                    } else {
                        None
                    };
                    self.announced_phases.insert("ejg_meta".into());
                    tips.extend(line);
                }
            }
        }
        if is_jungle {
            if t >= 165.0 && self.once("jg_lvl3") {
                tips.push("Cấp 3 rồi, cửa gank đầu: chọn đường có lính đẩy về phía đồng đội. Không có cơ hội thì ăn Cua.".into());
            }
            if t >= SCUTTLE_SPAWN - 30.0 && self.once("jg_scuttle") {
                tips.push(format!(
                    "Cua sông ra lúc {}. Chỉ tranh Cua khi đường giữa và đường gần có ưu thế, thua người thì nhường.",
                    mmss(SCUTTLE_SPAWN)
                ));
            }
        } else if t >= 180.0 && self.once("gank_3") {
            tips.push("Phút 3 rồi, rừng địch sắp dọn xong vòng rừng đầu, giữ lính an toàn và cắm mắt sông.".into());
        }
        if self.catching_up {
            // the chain below marks one phase per step: on attach mark every phase already passed
            for (ph, at) in [("early", 90.0), ("mid", 840.0), ("late", 1500.0)] {
                if t >= at {
                    self.announced_phases.insert(ph.into());
                }
            }
        }
        if t >= 90.0 && self.once("early") {
            tips.push(
                if is_jungle {
                    "Đầu trận: dọn bãi liên tục, đừng đứng chờ ở lane quá 15 giây, mỗi lần gank hỏng là mất một bãi."
                } else if my_pos == "BOTTOM" {
                    "Đầu trận: ưu tiên farm, giữ máu đổi chiêu cùng hỗ trợ, tận dụng cấp 2 sớm."
                } else if is_support {
                    "Đầu trận: giữ lane cho ADC farm, đứng trước mặt ADC, chỉ cắm mắt khi đã đẩy lính xong."
                } else {
                    "Đầu trận: tập trung last hit, không đẩy quá cao khi chưa thấy rừng địch."
                }
                .into(),
            );
        } else if t >= 840.0 && self.once("mid") {
            tips.push(if is_jungle {
                "Giữa trận: gom team quanh mục tiêu sắp ra, dọn bãi phía đó, không xâm lấn khi chưa thấy rừng địch.".into()
            } else if is_support {
                format!(
                    "Giữa trận: hết giáp trụ, hỗ trợ đi cùng rừng cắm mắt quanh mục tiêu, không cắm sâu một mình. Giao tranh tổng: {}.",
                    lookup(SUP_FIGHT, sup_class(my_champ)).unwrap_or(SUP_FIGHT_DEFAULT)
                )
            } else {
                "Giữa trận: hết giáp trụ rồi, đẩy lính nhanh rồi di chuyển cùng rừng ăn mục tiêu.".into()
            });
        } else if t >= 1500.0 && self.once("late") {
            tips.push("Cuối trận: tuyệt đối không đi lẻ, bám sát team giữ vị trí quanh Baron.".into());
        }

        // Targeted habit reminders from past match logs
        if t >= 720.0 && self.habits.contains("mid_death_cluster") && self.once("habit_mid_death") {
            tips.push("Cảnh báo thói quen cũ: bạn hay chết liên tiếp từ phút 12 đến 19. Cắm mắt sâu trước khi đẩy.".into());
        }
        if t >= 900.0 && self.habits.contains("mid_cs_drop") && self.once("habit_mid_cs") {
            tips.push("Cảnh báo thói quen cũ: từ phút 15 trở đi bạn hay tụt lính. Đẩy xong đợt lính giữa rồi mới di chuyển.".into());
        }
        if t >= 840.0 && self.habits.contains("low_kp") && self.once("habit_low_kp") {
            tips.push("Cảnh báo thói quen cũ: bạn ít tham gia giao tranh. Giữa trận nhớ đi cùng team ăn mục tiêu.".into());
        }

        let scores = &me.scores;
        let deaths = scores.deaths;
        let cs = scores.creep_score;
        let kp = scores.kills + scores.assists;
        if kp > self.last_kp {
            self.last_kp = kp;
            self.last_kp_time = t;
        } else if t >= 1080.0 && t - self.last_kp_time >= 360.0 {
            self.last_kp_time = t;
            tips.push("6 phút rồi chưa tham gia giao tranh. Đẩy xong lính thì di chuyển ra cùng team.".into());
        }
        let ward_score = scores.ward_score;
        let my_level = lvl(me);

        let team_kills: i64 = players.iter().filter(|p| p.team == my_team).map(|p| p.scores.kills).sum();
        self.snapshots.push(match_row(t, gold, cs, deaths, scores.kills, scores.assists, ward_score, my_pos, team_kills));

        let events: &[Event] = &snap.events.events;
        let ev_raw = snap.raw.pointer("/events/Events").and_then(Value::as_array);
        // Python `e.get("EventID") is None` -> skipped (typed Event defaults a missing id to 0)
        let has_id = |i: usize| ev_raw.and_then(|a| a.get(i)).map_or(true, |e| e.get("EventID").is_some_and(|v| !v.is_null()));
        let team_names: HashSet<&str> = players
            .iter()
            .filter(|p| p.team == my_team)
            .flat_map(|p| [p.riot_id.as_str(), p.summoner_name.as_str(), p.riot_id_game_name.as_str()])
            .filter(|s| !s.is_empty())
            .collect();
        let is_kill = |e: &Event| KILL_EVENTS.contains(&e.event_name.as_str());

        // 1. Death streak check
        if deaths > self.prev_deaths {
            self.death_times.push(t);
            self.prev_deaths = deaths;
            self.last_back_t = t; // respawn = back in base with a shop
            self.own_cs_rise = Some((cs, t));
            let traded = events.iter().any(|e| is_kill(e) && e.event_time >= t - 25.0 && team_names.contains(e.killer_name.as_str()));
            if traded {
                tips.push("Vừa ăn mạng xong lại chết ngay. Giao tranh thắng thì lùi ra reset, đừng đứng lại ăn lính hay đuổi.".into());
            }
            let recent = self.death_times.iter().filter(|&&dt| t - dt <= 180.0).count();
            if recent >= 2 {
                tips.push(if is_jungle {
                    "Chết 2 mạng trong 3 phút rồi. Dừng xâm lấn, farm bãi nhà, chỉ gank khi có đồng đội theo.".into()
                } else {
                    "Chết 2 mạng trong 3 phút rồi. Đánh chậm lại, ôm trụ farm.".into()
                });
                tips.push("Vừa hồi sinh đừng chạy lại chỗ cũ. Hái rừng hoặc đẩy lane khác, chờ đồng đội.".into());
            } else if !traded && !is_jungle {
                // single death: calm the tilt (Beacon detectDeath); jungle gets its death cause instead
                self.tag(&mut tips, "Bình tĩnh, một mạng chưa quyết định trận. Lúc chờ, xem bản đồ và giờ mục tiêu.".into(), "death");
            }
        }

        // 2. Recall gold threshold (stronger call at 2000+ unspent gold)
        // a big gold drop while alive = shopped in base = a back
        if let Some(pg) = self.prev_gold {
            if gold < pg - 400.0 && !me_dead {
                self.last_back_t = t;
                self.own_cs_rise = Some((cs, t));
            }
        }
        self.prev_gold = Some(gold);
        let gold_i = gold as i64;
        let warn_at = if is_support && t < SUP_GOLD_EARLY_UNTIL { SUP_GOLD_WARN as f64 } else { 1300.0 };
        if !me_dead && gold >= 2000.0 && t - self.last_gold_warn >= 60.0 {
            self.last_gold_warn = t;
            tips.push(format!("Đang ôm {gold_i} vàng chưa tiêu. Biến về mua đồ ngay kẻo đánh nhau bị thua đồ."));
        } else if !me_dead && gold >= warn_at && t - self.last_gold_warn >= 90.0 {
            self.last_gold_warn = t;
            let out = t - self.last_back_t;
            tips.push(if is_support && self.last_back_t == 0.0 {
                format!(
                    "Về cùng ADC khi đẩy xong lính: {gold_i} vàng, lần về đầu của hỗ trợ thường {} đến {} vàng. Mua mắt kiểm soát.",
                    SUP_FIRST_BACK.0, SUP_FIRST_BACK.1
                )
            } else if is_support {
                format!("Đang có {gold_i} vàng. Chờ ADC đẩy xong lính rồi về cùng, nhớ mua mắt kiểm soát.")
            } else if is_jungle && out >= JG_MAX_OUT {
                format!(
                    "Đã ở ngoài {} phút, đang có {gold_i} vàng. Dọn nốt bãi gần rồi biến về, ra lại đúng lúc bãi hồi.",
                    (out / 60.0).floor() as i64
                )
            } else if is_jungle {
                format!("Đang có {gold_i} vàng. Dọn nốt bãi gần rồi biến về, ra lại đúng lúc bãi hồi.")
            } else {
                format!("Đang có {gold_i} vàng. Tìm góc đẩy lính rồi biến về.")
            });
        }

        // 2b. Low HP for laners/support (jungle has its own no-gank line in 5f)
        let (hp, hp_max) = (active.champion_stats.current_health, active.champion_stats.max_health);
        if !is_jungle && hp_max > 0.0 && !me_dead && t >= 90.0 && hp / hp_max < LOW_HP_BACK && t - self.last_hp_warn >= 90.0 {
            self.last_hp_warn = t;
            let pct = (100.0 * hp / hp_max) as i64;
            self.tag(&mut tips, format!("Máu còn {pct}%: lùi lại hoặc biến về, đừng đổi chiêu tiếp."), "low_hp");
        }

        // 3. CS/min every 5 minutes (support: measure vision instead, CS is ADC's job)
        let bucket = (t / 300.0).floor() as i64;
        if bucket >= 1 && bucket > self.last_cs_check {
            self.last_cs_check = bucket;
            let cs_min = cs as f64 / (t / 60.0);
            if is_support {
                let (vis_min, vis_tgt) = (ward_score / (t / 60.0), sup_vis_target(t));
                if vis_min < vis_tgt {
                    tips.push(format!(
                        "Tầm nhìn {vis_min:.1} mỗi phút, hỗ trợ nên khoảng {vis_tgt:.1}. Mua mắt kiểm soát mỗi lần về, cắm sông và bụi sâu."
                    ));
                }
            } else if is_jungle {
                // jungle pace uses the JG_CS_TARGETS checkpoints below
            } else if cs_min < 6.0 {
                tips.push(format!("CS đang {cs_min:.1} mỗi phút. Tập trung last hit."));
            }
        }

        // 4. Dragon timer; after a team reaches soul (4 elemental) the next one is Elder
        let mut drag_mine = 0;
        let mut drag_theirs = 0;
        let mut last_dragon: Option<f64> = None;
        let mut last_baron: Option<f64> = None;
        let (mut grubs_done, mut herald_done) = (false, false);
        for e in events {
            match e.event_name.as_str() {
                "DragonKill" => {
                    last_dragon = Some(e.event_time);
                    if e.dragon_type != "Elder" {
                        match side_of(&e.killer_name, players, my_team) {
                            Some("mine") => drag_mine += 1,
                            Some(_) => drag_theirs += 1,
                            None => {}
                        }
                    }
                }
                "BaronKill" => last_baron = Some(e.event_time),
                "HordeKill" => grubs_done = true,
                "HeraldKill" => herald_done = true,
                _ => {}
            }
        }
        let soul = drag_mine.max(drag_theirs) >= 4;
        let dragon_name = if soul { "Rồng Ngàn Tuổi" } else { "Rồng" };
        let next_dragon = match last_dragon {
            Some(at) => at + if soul { ELDER_RESPAWN } else { DRAGON_RESPAWN },
            None => DRAGON_FIRST,
        };
        // 4b. Soul point: three dragons means the next one decides who gets the soul buff.
        if drag_mine == 3 || drag_theirs == 3 {
            let key = if drag_theirs == 3 { "soul_point:theirs" } else { "soul_point:mine" };
            if self.once(key) {
                tips.push(if drag_theirs == 3 {
                    "Địch đã 3 rồng: rồng tiếp theo là linh hồn của địch. Cả team có mặt trước 45 giây, giữ Trừng Phạt, không được để mất."
                        .to_string()
                } else {
                    "Team mình đã 3 rồng: rồng tiếp theo là linh hồn. Cả team có mặt trước 45 giây, giữ Trừng Phạt.".to_string()
                });
            }
        }
        let time_to_dragon = next_dragon - t;
        if (30.0..=50.0).contains(&time_to_dragon) && t - self.last_dragon_warn >= 60.0 {
            self.last_dragon_warn = t;
            tips.push(format!("Còn {} giây ra {dragon_name}. Đẩy lính và cắm mắt sông.", time_to_dragon as i64));
        }

        // 5. Baron timer
        let next_baron = last_baron.map_or(BARON_FIRST, |at| at + BARON_RESPAWN);
        let time_to_baron = next_baron - t;
        if (30.0..=50.0).contains(&time_to_baron) && t - self.last_baron_warn >= 60.0 {
            self.last_baron_warn = t;
            tips.push(format!("Còn {} giây ra Baron. Đẩy lính rồi cắm mắt quanh hang Baron.", time_to_baron as i64));
        }
        // 5a. Baron setup and trap for laners (jungle/support have their own pre-objective timers).
        let can_lane = !is_jungle && !is_support;
        if can_lane && (BARON_FIRST - 90.0..=BARON_FIRST - 45.0).contains(&t) && self.once("baron_setup") {
            tips.push(format!(
                "Baron ra lúc {}: đẩy lính đường trên và đường giữa trước, cắm mắt hang Baron; thiếu người thì không mở.",
                mmss(BARON_FIRST)
            ));
        }
        let en_kills: i64 = players.iter().filter(|p| p.team != my_team).map(|p| p.scores.kills).sum();
        if can_lane && (BARON_FIRST..=BARON_FIRST + 300.0).contains(&t) && team_kills - en_kills >= 5 && self.once("baron_bait")
        {
            tips.push(
                "Team đang hơn mạng: đẩy lính hai đường rồi giả vờ ăn Baron để địch ra, bắt người trước khi vào hang.".into(),
            );
        }

        // 5b. Objectives on the map right now (used by jungle calls below)
        let mut objs_up: Vec<String> = Vec::new();
        if t >= next_baron {
            objs_up.push("Baron".into());
        }
        if t >= next_dragon {
            objs_up.push(dragon_name.into());
        }
        // ponytail: grubs leave when Herald spawns, Herald leaves before Baron; approximate windows
        if (HERALD_SPAWN..BARON_FIRST).contains(&t) && !herald_done {
            objs_up.push("Sứ Giả".into());
        }
        if (GRUBS_SPAWN..HERALD_SPAWN).contains(&t) && !grubs_done {
            objs_up.push("Bọ Hư Không".into());
        }
        self.objs_up = objs_up.clone();
        self.upcoming = vec![(dragon_name.to_string(), next_dragon), ("Baron".to_string(), next_baron)];
        if !grubs_done && t < HERALD_SPAWN {
            self.upcoming.push(("Bọ Hư Không".into(), GRUBS_SPAWN));
        }
        if !herald_done && t < BARON_FIRST {
            self.upcoming.push(("Sứ Giả".into(), HERALD_SPAWN));
        }
        // objective schedule shared by the jungle (5c) and support pre-timers
        let mut schedule: Vec<(&str, f64)> = vec![(dragon_name, next_dragon)];
        if t >= BARON_FIRST - 120.0 {
            schedule.push(("Baron", next_baron));
        }
        if !grubs_done {
            schedule.push(("Bọ Hư Không", GRUBS_SPAWN));
        }
        if !herald_done {
            schedule.push(("Sứ Giả", HERALD_SPAWN));
        }

        if is_jungle {
            // 5c. Jungle pre-timers from this game's own kill times: 55-90 s early (clear + ward),
            // the 30-50 s call above is the second countdown
            for &(name, at) in &schedule {
                let key = format!("jg_obj:{name}:{}", at as i64);
                if (55.0..=90.0).contains(&(at - t)) && self.once(&key) {
                    let mut msg = format!("Còn {} giây ra {name}. Dọn bãi phía đó, cắm mắt, giữ Trừng Phạt.", (at - t) as i64);
                    if name == "Rồng Ngàn Tuổi" {
                        msg += " Rồng Ngàn Tuổi quyết định trận, cả team phải có mặt.";
                    } else if name == "Rồng" && drag_mine == 3 {
                        msg += " Đây là Rồng linh hồn cho team mình.";
                    } else if name == "Rồng" && drag_theirs == 3 {
                        msg += " Đây là Rồng linh hồn của địch, không được để mất.";
                    }
                    tips.push(msg);
                }
                // back early enough to shop and still be at the pit first
                let bkey = format!("jg_objback:{name}:{}", at as i64);
                if (100.0..=140.0).contains(&(at - t)) && gold >= 1100.0 && !me_dead && self.once(&bkey) {
                    tips.push(format!("Còn {} giây ra {name}: biến về ngay để kịp quay lại.", (at - t) as i64));
                }
            }

            // 5d. Level / item spikes = gank windows
            if my_level >= 6 && self.once("ult:6") && t < 1200.0 {
                tips.push("Cấp 6 rồi, nhớ nâng chiêu cuối. Đây là cửa gank mạnh: ưu tiên đường đồng đội có khống chế.".into());
            }
            let big_items = me.items.as_deref().unwrap_or(&[]).iter().filter(|it| it.price >= 2000).count();
            if big_items >= 1 && self.once("jg_item1") && t < 1200.0 {
                tips.push("Vừa có món lớn đầu tiên, mạnh hơn rõ rệt: 2 phút tới là lúc gank hoặc xâm lấn tốt.".into());
            }

            // 5e. Fast-clear pace: first clear, then CS checkpoints by minute
            if t >= FIRST_CLEAR_CHECK && self.once("jg_first_clear") {
                let target = if self.my_pred.as_ref().is_some_and(|p| p.plan == "3camp") { THREE_CAMP_CS } else { FULL_CLEAR_CS };
                if t < 330.0 && (cs as f64) < 0.75 * target as f64 {
                    tips.push(format!(
                        "Vòng rừng đầu chậm: {} mới {cs} lính, cần khoảng {target}. Kéo quái về một chỗ, đánh thường xen chiêu.",
                        mmss(t)
                    ));
                }
            }
            let mut due: Option<(i64, i64)> = None;
            for &(m, tgt) in JG_CS_TARGETS {
                if (m * 60) as f64 <= t && self.once(&format!("jg_cs:{m}")) {
                    due = Some((m, tgt));
                }
            }
            if let Some((m, tgt)) = due {
                if t < ((m + 2) * 60) as f64 && (cs as f64) < 0.8 * tgt as f64 {
                    tips.push(format!(
                        "CS rừng đang {:.1} mỗi phút: phút {m} chuẩn khoảng {tgt}, mới có {cs}. Dọn bãi trên đường đi gank.",
                        cs as f64 / (t / 60.0)
                    ));
                }
            }

            // 5f. Low HP = no gank, clear a small camp and back
            if hp_max > 0.0 && !me_dead && t >= 150.0 && hp / hp_max < JG_LOW_HP && t - self.last_hp_warn >= 90.0 {
                self.last_hp_warn = t;
                tips.push(format!(
                    "Máu còn {}%. Đừng gank với máu này: dọn một bãi nhỏ gần đó rồi biến về.",
                    (100.0 * hp / hp_max) as i64
                ));
            }

            // 5g. Failed / successful gank follow-up (a gank call 45-120 s ago)
            if self.gank_pending.as_ref().is_some_and(|g| t - g.0 >= 45.0) {
                let (t0, kp0, lane0) = self.gank_pending.take().unwrap_or_default();
                if t - t0 <= 120.0 && !me_dead {
                    tips.push(if kp > kp0 {
                        "Có mạng rồi. Đừng ăn lính của đồng đội, đi mục tiêu gần hoặc dọn bãi.".into()
                    } else {
                        format!("Nếu gank {lane0} vừa rồi không ra mạng, đừng đứng chờ: đi dọn bãi gần nhất.")
                    });
                }
            }

            // 5h. Gank choice by situation (objective-window lines above take priority by being said first)
            if !me_dead && (210.0..1200.0).contains(&t) {
                if let Some((urgent, lane, msg)) = self.gank_call(t, players, my_team, me, &objs_up) {
                    if t - self.last_gank_call >= if urgent { 60.0 } else { 150.0 } {
                        self.last_gank_call = t;
                        tips.push(msg);
                        if !self.catching_up {
                            self.gank_pending = Some((t, kp, lane.to_string()));
                        }
                    }
                }
            }

            // 5i. Low priority: tracker staleness, clear lessons, farm routine between objectives
            let conf = self.ejg.confirmed.clone();
            // once per sighting (the key carries its time), never-seen once per game
            if ej.is_some_and(|j| !players[j].is_dead) && t - self.last_stale_warn >= 120.0 {
                let mn = self.ejg.meta_now(t);
                if let Some((ct, cwhere, _)) = conf.as_ref().filter(|c| t - c.0 > JG_STALE_AFTER) {
                    let key = format!("ejg_stale:{}", *ct as i64);
                    if !self.said(&key) {
                        let mut line = format!("Mất dấu rừng địch {} giây, lần cuối ở {cwhere}; coi chừng phía còn lại.", (t - ct) as i64);
                        if !mn.is_empty() {
                            line += &format!(" Theo meta {mn}.");
                        }
                        low.push((line, Some(key), Some(Cd::StaleWarn)));
                    }
                } else if conf.is_none() && t >= 240.0 && !self.said("ejg_never") {
                    let tail = if mn.is_empty() { "coi chừng cả hai phía".to_string() } else { format!("theo meta {mn}") };
                    low.push((format!("Chưa thấy rừng địch lộ lần nào; {tail}."), Some("ejg_never".into()), Some(Cd::StaleWarn)));
                }
            }
            for &(at, line) in JG_CLEAR_TIPS {
                let key = format!("jg_clear:{}", at as i64);
                if t >= at && !self.said(&key) {
                    low.push((line.to_string(), Some(key), None));
                }
            }
            if t >= 840.0 && !me_dead && objs_up.is_empty() && t - self.last_farm_route >= 240.0 {
                let mut ahead: Vec<(f64, &str)> =
                    self.upcoming.iter().filter(|(_, at)| at - t > 90.0).map(|(n, at)| (*at, n.as_str())).collect();
                ahead.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
                if let Some((at, name)) = ahead.first() {
                    low.push((
                        format!(
                            "Giữa hai mục tiêu: {name} ra lúc {}. Dọn rừng phía đó, ăn bãi cạnh đường vừa đẩy, có mặt ở hang trước 60 giây.",
                            mmss(*at)
                        ),
                        None,
                        Some(Cd::FarmRoute),
                    ));
                }
            }
        }

        if is_support {
            self.support_block(&mut tips, &mut low, SupCtx {
                t,
                gold,
                players,
                mi,
                enemies: &enemies,
                schedule: &schedule,
                my_level,
                kp,
                team_kills,
            });
        }

        // 5j. Enemy jungler tracker voice: respawn (jungle only), CS stall = likely in a lane (everyone)
        for (kind, secs) in &ejg_events {
            if kind == "respawn" && is_jungle {
                tips.push(format!("Rừng địch {} vừa hồi sinh, đang ở căn cứ.", self.ejg.champ));
            } else if kind == "stall" && t - self.last_ejg_stall_warn >= 60.0 && t < 1500.0 {
                self.last_ejg_stall_warn = t;
                tips.push(if is_jungle {
                    format!("CS rừng địch đứng {secs} giây: khả năng đang ở một đường, gank phía ngược lại.")
                } else {
                    format!("CS rừng địch đứng {secs} giây: có thể đang đi gank, giữ lính an toàn.")
                });
            }
        }

        // 6. Tactical events: First turret / Baron kill
        let ally_named = |killer: &str| {
            !killer.is_empty()
                && players.iter().any(|p| (p.summoner_name == killer || p.riot_id_game_name == killer) && p.team == my_team)
        };
        for (i, e) in events.iter().enumerate() {
            if !has_id(i) || !self.seen_events.insert(e.event_id) {
                continue;
            }
            let ename = e.event_name.as_str();
            let ets = if e.event_time != 0.0 { e.event_time } else { t };
            // enemy jungler last-known location from this event (each event's own time, also in catch-up)
            if let Some((where_, side, kind)) = self.ejg_event(e, players, ej) {
                if self.ejg.record(Sighting::new(ets, &where_, side, CONF_SURE, kind)) {
                    if kind != "kill" && !side.is_empty() && self.enemy_jg_seen.as_ref().is_none_or(|s| ets >= s.0) {
                        self.enemy_jg_seen = Some((ets, if side == "mid" { String::new() } else { side.to_string() }));
                    }
                    if is_jungle && kind == "structure" && t - ets <= 20.0 {
                        tips.push(format!("Rừng địch {} vừa lộ ở {where_}, {} giây trước.", self.ejg.champ, (t - ets) as i64));
                    }
                }
            }
            // why did I die (counted for the summary; spoken for jungle)
            if is_kill(e) && player_by_name(&e.victim_name, players) == Some(mi) && !self.catching_up {
                let cause = self.death_cause(e, players, ej);
                match self.death_causes.iter_mut().find(|(c, _)| *c == cause) {
                    Some(entry) => entry.1 += 1,
                    None => self.death_causes.push((cause.to_string(), 1)),
                }
                if is_jungle {
                    tips.push(format!("Nguyên nhân chết: {cause}. {}", lookup(DEATH_ADVICE, cause).unwrap_or("")));
                }
            }
            if let Some(obj_vi) = lookup(OBJ_VI, ename) {
                let side = side_of(&e.killer_name, players, my_team);
                let okey = if ename == "DragonKill" && e.dragon_type == "Elder" { "Elder" } else { ename };
                if let Some(side) = side {
                    *self.obj_taken.entry(side.to_string()).or_default().entry(okey.to_string()).or_insert(0) += 1;
                }
                // ponytail: one HordeKill per grub; speak once per wave
                if is_jungle && side.is_some() && !(ename == "HordeKill" && t - self.last_grub_call < 60.0) {
                    if ename == "HordeKill" {
                        self.last_grub_call = t;
                    }
                    let name = if okey == "Elder" { "Rồng Ngàn Tuổi" } else { obj_vi };
                    let nxt = if ename == "DragonKill" { format!(" {dragon_name} tiếp theo lúc {}.", mmss(next_dragon)) } else { String::new() };
                    if side == Some("mine") && ename != "BaronKill" {
                        let herald = if ename == "HeraldKill" { " Thả Sứ Giả vào đường có trụ yếu nhất." } else { "" };
                        // gank after the objective trade: the near lanes, while the enemy is resetting
                        let near = match ename {
                            "DragonKill" => " Tiện đường gank đường dưới hoặc đường giữa trước khi về.",
                            "HordeKill" => " Tiện đường gank đường trên hoặc đường giữa trước khi về.",
                            _ => "",
                        };
                        tips.push(format!("Team mình lấy {name}.{nxt}{herald}{near}"));
                    } else if side == Some("theirs") {
                        let away = match ename {
                            "DragonKill" => " Rừng địch ở hố Rồng: gank đường trên lúc này an toàn hơn.",
                            "HordeKill" | "HeraldKill" => " Rừng địch đang ở phía trên: gank đường dưới lúc này an toàn hơn.",
                            _ => "",
                        };
                        tips.push(format!("Địch lấy {name}.{nxt} Đổi mục tiêu: ép trụ hoặc ăn bãi phía đối diện.{away}"));
                    }
                }
            }
            if ename == "TurretKilled" && e.turret_killed.contains("Turret_T") && t >= 480.0 && !self.said("bot_swap") {
                if e.turret_killed.contains("_R_") && my_pos == "BOTTOM" {
                    self.announced_phases.insert("bot_swap".into());
                    tips.push("Trụ bot đã vỡ, chuyển lên đường giữa đẩy lính để kiểm soát mục tiêu.".into());
                }
            } else if ename == "BaronKill" {
                if ally_named(&e.killer_name) {
                    tips.push("Team vừa ăn Baron, tập trung đi chung đẩy trụ, đừng farm lẻ.".into());
                } else if me_dead && !self.catching_up {
                    self.objective_lost_while_dead += 1;
                }
            } else if ename == "DragonKill" {
                if !ally_named(&e.killer_name) && me_dead && !self.catching_up {
                    self.objective_lost_while_dead += 1;
                }
            } else if is_kill(e) {
                let vp = player_by_name(&e.victim_name, players).map(|v| &players[v]);
                // enemy jungler down = free objective / invade window
                if let Some(v) = vp.filter(|v| is_jungle && v.team != my_team && v.position == "JUNGLE") {
                    let mut msg = format!("Rừng địch {} vừa chết", v.champion_name);
                    if v.respawn_timer > 0.0 {
                        msg += &format!(", hồi sinh sau {} giây", v.respawn_timer as i64);
                    }
                    match objs_up.first() {
                        Some(o) => msg += &format!(". Ăn {o} ngay."),
                        None => msg += ". Vào cướp bãi rừng địch hoặc ép đường có lợi thế.",
                    }
                    tips.push(msg);
                }
                // ponytail: API has no x/y; infer jungler position from kill events only
                let jg = std::iter::once(e.killer_name.as_str())
                    .chain(e.assisters.iter().map(String::as_str))
                    .filter_map(|n| player_by_name(n, players).map(|i| &players[i]))
                    .find(|p| p.team != my_team && p.position == "JUNGLE");
                if let Some(jg) = jg {
                    let lane = vp.map_or("", |v| v.position.as_str());
                    let lane_vi = lookup(LANE_VI, lane).unwrap_or(if lane == "JUNGLE" { "trong rừng" } else { "bản đồ" });
                    let lane_side = lookup(LANE_SIDE, lane).unwrap_or("");
                    self.enemy_jg_seen = Some((ets, lane_side.to_string()));
                    if is_jungle {
                        let follow = match lane_side {
                            "top" => " Sang phía dưới gần Rồng cướp bãi.",
                            "bot" => " Sang phía trên gần Sứ Giả cướp bãi.",
                            _ => " Dọn bãi phía bên kia.",
                        };
                        tips.push(format!(
                            "Rừng địch {} vừa gank {lane_vi}, {} giây trước.{follow}",
                            jg.champion_name,
                            ((t - ets) as i64).max(0)
                        ));
                    } else {
                        tips.push(format!("Rừng địch {} vừa gank {lane_vi}. Cẩn thận 30 giây tới.", jg.champion_name));
                    }
                }
            }
        }

        // 6f. Sidelane pressure: the enemy jungler just showed on one side, so push the other side.
        // Low priority (one low line per quiet step) and one-shot per sighting so it cannot spam.
        if can_lane && !me_dead {
            if let Some((seen_t, side)) = self.enemy_jg_seen.as_ref().map(|(st, side)| (*st, side.clone())) {
                if t - seen_t <= 15.0 && matches!(side.as_str(), "top" | "bot") {
                    let key = format!("side_push:{}", seen_t as i64);
                    if !self.said(&key) {
                        let (push, shown) =
                            if side == "top" { ("đường dưới", "phía trên") } else { ("đường trên", "phía dưới") };
                        low.push((
                            format!("Rừng địch vừa lộ {shown}: đẩy lính {push} rồi rút ngay, đừng đứng quá lâu."),
                            Some(key),
                            None,
                        ));
                    }
                }
            }
        }

        // 6a. Teamfight result: 3+ champion kills inside FIGHT_WINDOW (Beacon detectTeamfight).
        // Only my fight is spoken: me in any kill, or a participant in my lane. Another lane's burst
        // is still logged and counted (so it cannot be mistaken for mine later) but says nothing.
        for (i, e) in events.iter().enumerate() {
            if is_kill(e) && has_id(i) && !self.kill_log.contains_key(&e.event_id) {
                let won = player_by_name(&e.victim_name, players).is_some_and(|v| players[v].team != my_team);
                self.kill_log.insert(e.event_id, KillRec {
                    time: if e.event_time != 0.0 { e.event_time } else { t },
                    won,
                    mine: fight_is_mine(e, players, mi, my_pos),
                });
            }
        }
        let (mut ours, mut burst, mut mine) = (0usize, 0usize, false);
        for rec in self.kill_log.values() {
            if (0.0..=FIGHT_WINDOW).contains(&(t - rec.time)) {
                burst += 1;
                ours += rec.won as usize;
                mine |= rec.mine;
            }
        }
        if burst >= FIGHT_MIN_KILLS && mine && t - self.last_teamfight >= FIGHT_WINDOW + 10.0 {
            self.last_teamfight = t;
            let theirs = burst - ours;
            let line = if ours > theirs {
                format!("Thắng giao tranh {ours}-{theirs}: ăn mục tiêu gần hoặc đẩy trụ ngay.")
            } else if theirs > ours {
                format!("Thua giao tranh {ours}-{theirs}: lùi về, đừng cố cứu, giữ lính gần trụ.")
            } else {
                format!("Giao tranh hòa {ours}-{theirs}: còn máu thì dọn tiếp, hết máu thì về.")
            };
            self.tag(&mut tips, line, "teamfight");
        }

        // 6b. Ward score & lane level gap check
        // (support has its own per-minute vision target in block 3)
        if !is_support && t >= 600.0 && ward_score < (t / 60.0) * 0.4 && t - self.last_ward_warn >= 240.0 {
            self.last_ward_warn = t;
            tips.push(format!("Điểm tầm nhìn đang thấp ({}). Nhớ cắm mắt trước khi đẩy cao.", ward_score as i64));
        }
        let lane_opp: Option<&Player> = players.iter().find(|p| p.team != my_team && !my_pos.is_empty() && p.position == my_pos);
        if let Some(o) = lane_opp {
            if !is_support && lvl(o) - my_level >= 2 && t - self.last_lvl_warn >= 180.0 {
                self.last_lvl_warn = t;
                tips.push(if is_jungle {
                    format!(
                        "Đang thua 2 cấp so với rừng địch {}. Đừng xâm lấn, farm bãi nhà, theo đường mạnh.",
                        o.champion_name
                    )
                } else {
                    format!("Đang thua 2 cấp so với {}. Tránh đánh tay đôi, ôm lính farm.", or_default(&o.champion_name, "đối thủ"))
                });
            }
        }

        // 6c. Farm denied by lane opponent (not for support: low CS is expected)
        if let Some(o) = lane_opp.filter(|_| t >= 480.0 && !is_support) {
            let gap = o.scores.creep_score - cs;
            if self.cs_gap_time == 0.0 {
                self.cs_gap = gap;
                self.cs_gap_time = t;
            } else if t - self.cs_gap_time >= 120.0 {
                let gained = gap - self.cs_gap;
                self.cs_gap = gap;
                self.cs_gap_time = t;
                if gained >= 12 && gap >= 15 && t - self.last_deny_warn >= 120.0 {
                    self.last_deny_warn = t;
                    tips.push(if is_jungle {
                        format!("Rừng địch hơn {gap} lính, có thể đang bị cướp bãi. Cắm mắt lối vào rừng nhà, gọi đường giữa hỗ trợ.")
                    } else {
                        format!("Địch đang phá farm liên tục, hơn {gap} lính. Ôm trụ last hit an toàn, gọi rừng gank.")
                    });
                }
            }
        }

        // 6d. Enemy lane opponent item spike; support tracks her ADC instead
        if is_support {
            let my_adc = players.iter().find(|p| p.team == my_team && p.position == "BOTTOM");
            let opp_adc = players.iter().find(|p| p.team != my_team && p.position == "BOTTOM");
            if let (Some(a), Some(o)) = (my_adc, opp_adc) {
                if t >= 480.0 && t - self.last_adc_warn >= 180.0 {
                    let diff = o.scores.creep_score - a.scores.creep_score;
                    if diff >= 20 {
                        self.last_adc_warn = t;
                        tips.push(format!("ADC mình kém {diff} lính. Ở lại lane giữ farm, đừng roam lâu, giữ mắt sông cho ADC."));
                    }
                }
            }
        } else if let Some(o) = lane_opp {
            let opp_items = o.items.as_deref().unwrap_or(&[]).iter().filter(|it| it.price >= 2000).count();
            let key = format!("{}:{opp_items}", o.champion_name);
            if opp_items >= 2 && !self.warned_items.contains(&key) && t - self.last_item_warn >= 60.0 {
                self.warned_items.insert(key);
                self.last_item_warn = t;
                tips.push(format!(
                    "{} đã {opp_items} món hoàn chỉnh. Không đánh tay đôi khi thua đồ.",
                    or_default(&o.champion_name, "Địch")
                ));
            }
        }

        // 6e. Watched enemy (lane opponent; support: enemy ADC) finishes a big item, named in vi_VN
        let watch = if is_support { enemies.iter().map(|&i| &players[i]).find(|p| p.position == "BOTTOM") } else { lane_opp };
        if let Some((w, items)) = watch.and_then(|w| w.items.as_ref().map(|it| (w, it))) {
            let big: BTreeSet<i64> = items.iter().filter(|it| it.price >= 2000).map(|it| it.item_id).collect();
            match &mut self.opp_items_seen {
                Some(seen) if !self.catching_up => {
                    let new = big.difference(seen).next().copied();
                    seen.extend(big.iter().copied());
                    if let Some(id) = new {
                        let mut name = item_name(id);
                        if name.starts_with("món #") {
                            name = "một món lớn".into();
                        }
                        let line = format!("{} vừa xong {name}: tránh đổi chiêu lúc này.", or_default(&w.champion_name, "Địch"));
                        self.tag(&mut tips, line, "enemy_item");
                    }
                }
                seen => {
                    let mut all = seen.take().unwrap_or_default();
                    all.extend(big);
                    *seen = Some(all);
                }
            }
        }

        // 7. Numbers advantage / disadvantage (dead players)
        let dead_enemies = players.iter().filter(|p| p.team != my_team && p.is_dead).count();
        let dead_allies = players.iter().filter(|p| p.team == my_team && p.is_dead).count();
        if t >= 600.0 && t - self.last_num_adv_warn >= 75.0 {
            if dead_enemies >= 2 {
                self.last_num_adv_warn = t;
                tips.push(format!("Địch đang chết {dead_enemies} người, ép trụ hoặc ăn mục tiêu lớn ngay."));
            } else if !me_dead && dead_allies >= 2 {
                self.last_num_adv_warn = t;
                tips.push(format!("Đồng đội chết {dead_allies} người rồi, lùi về thủ trụ, không giao tranh."));
            }
        }

        // 7b. Team đang giao tranh: suy từ event Kill của đồng đội trong 12 giây gần nhất
        // ponytail: API không có toạ độ -> "gần" chỉ suy được từ event, không biết khoảng cách thật
        if !me_dead && t - self.last_fight_ping >= 90.0 {
            let fight = events.iter().any(|e| {
                is_kill(e)
                    && e.event_time >= t - 12.0
                    && (team_names.contains(e.killer_name.as_str()) || team_names.contains(e.victim_name.as_str()))
            });
            if fight {
                self.last_fight_ping = t;
                // support: engage when ahead with an engage/pick kit, otherwise peel for the carry
                let sup_cls = if is_support { sup_class(my_champ) } else { "" };
                let sup_add = if !is_support {
                    ""
                } else if dead_enemies > dead_allies && matches!(sup_cls, "engage" | "pick") {
                    " Hỗ trợ có thể mở giao tranh vào mục tiêu mỏng nhất."
                } else if dead_allies > dead_enemies {
                    " Hỗ trợ ưu tiên bảo vệ ADC rút lui."
                } else {
                    " Hỗ trợ đứng gần ADC, giữ khống chế."
                };
                let head = if dead_enemies > dead_allies {
                    "Team đang đánh nhau và đang hơn người. Chạy tới ngay, đừng ăn lính."
                } else if dead_allies > dead_enemies {
                    "Team đang đánh nhau và đang thua người. Đừng lao vào, ép trụ đường đối diện."
                } else {
                    "Team đang đánh nhau. Ở gần thì vào cùng ngay, xa thì đẩy lính đường khác."
                };
                tips.push(format!("{head}{sup_add}"));
            }
        }

        // 8. Situational self-check question (every 6 min, picks by game state)
        if t >= 600.0 && t - self.last_macro_q >= 360.0 {
            self.last_macro_q = t;
            let opp_cs = lane_opp.map_or(cs, |o| o.scores.creep_score);
            let any_enemy_dead = dead_enemies > 0;
            let q = if is_jungle {
                if let Some((st, _)) = self.enemy_jg_seen.as_ref().filter(|s| t - s.0 <= 120.0) {
                    format!(
                        "Rừng địch lộ {} giây trước. Phía bên kia bản đồ đang trống: ăn mục tiêu hoặc cướp bãi ở đó.",
                        (t - st) as i64
                    )
                } else if let Some(o) = objs_up.first() {
                    format!("{o} đang có trên bản đồ. Gọi đường gần đẩy lính, cắm mắt rồi mới đánh.")
                } else if gold >= 1300.0 {
                    format!("Đang có {gold_i} vàng. Dọn nốt bãi gần rồi biến về, ra lại đúng lúc bãi hồi.")
                } else {
                    "Dọn bãi phía mục tiêu sắp ra, kéo đường gần đẩy lính trước.".into()
                }
            } else if is_support {
                if ward_score < (t / 60.0) * sup_vis_target(t) {
                    "Mua 1 mắt kiểm soát mỗi lần về, cắm sông và bụi sâu trước mục tiêu 45 giây.".into()
                } else if any_enemy_dead {
                    "Địch đang chết. Đi cùng ADC ép trụ hoặc cắm mắt sâu vào rừng địch, đừng về lane farm.".into()
                } else {
                    "ADC đẩy cao thì đứng trước giữ tầm nhìn; lane an toàn thì roam cùng rừng cắm mắt.".into()
                }
            } else if cs < opp_cs - 15 {
                "Lính về phía mình thì giữ gần trụ, chỉ last hit; về phía địch thì đẩy nhanh rồi về.".into()
            } else if gold >= 1300.0 {
                format!("Đang có {gold_i} vàng. Đẩy lính vào trụ địch rồi biến về mua món, đừng ôm vàng đi giao tranh.")
            } else if let Some(o) = lane_opp.filter(|o| lvl(o) > my_level) {
                format!(
                    "Đang thua cấp so với {}. Farm gần trụ, không đánh tay đôi, chờ rừng.",
                    or_default(&o.champion_name, "đối thủ")
                )
            } else if ward_score < (t / 60.0) * 0.4 {
                "Điểm tầm nhìn thấp. Cắm mắt bụi sông trước khi đẩy cao, đừng cắm lúc địch đã tới.".into()
            } else if any_enemy_dead {
                "Địch đang chết. Dùng 20 đến 30 giây đó ép trụ hoặc ăn mục tiêu, đừng về farm.".into()
            } else {
                "Rồng sắp ra thì đẩy lính rồi cắm mắt sông trước 45 giây.".into()
            };
            tips.push(q);
        }

        // 9. Periodic macro posture (every 4 minutes after 12m)
        let macro_bucket = (t / 240.0).floor() as i64;
        if t >= 720.0 && macro_bucket > self.last_macro_tick {
            self.last_macro_tick = macro_bucket;
            let en_kills: i64 = players.iter().filter(|p| p.team != my_team).map(|p| p.scores.kills).sum();
            if team_kills - en_kills >= 5 {
                tips.push("Team đang dẫn mạng, đi cùng đồng đội ép trụ và kiểm soát rừng địch.".into());
            } else if en_kills - team_kills >= 5 {
                tips.push("Team đang thua mạng, tránh giao tranh tổng, đẩy lính an toàn chờ đủ đồ.".into());
            }
        }

        // 9. Fed enemy alert
        for p in players.iter().filter(|p| p.team != my_team) {
            let champ = or_default(&p.champion_name, "Địch");
            let k = p.scores.kills;
            if k >= 4 && !self.warned_fed.contains(champ) {
                self.warned_fed.insert(champ.to_string());
                let peel = if is_support && is_assassin_lower(&norm_key(champ)) { " Hỗ trợ nên đứng gần ADC." } else { "" };
                tips.push(format!("{champ} đã có {k} mạng. Giữ vị trí cẩn thận.{peel}"));
            }
        }

        // 9b. Level milestones 2/3/6/9/11/16 (Beacon detectLevelSpike). Jungle/support say 3 and 6 themselves.
        let laner = !is_jungle && !is_support;
        let opp_lvl = lane_opp.map_or(99, lvl);
        for l in [2i64, 3, 6, 9, 11, 16] {
            let key = if l == 6 { "ult:6".to_string() } else { format!("lvl:{l}") };
            if my_level < l || self.said(&key) {
                continue;
            }
            if l == 6 && !laner {
                continue; // jungle/support blocks above own "ult:6"
            }
            self.announced_phases.insert(key);
            let line = match l {
                2 if !is_jungle && opp_lvl < 2 && t < 240.0 => Some("Cấp 2 trước đối thủ: vào đổi chiêu ngay.".to_string()),
                3 if laner && t < 300.0 => Some("Cấp 3: rừng địch sắp gank, giữ lính gần trụ, nhìn bản đồ.".to_string()),
                6 => {
                    let foe = lane_opp.map_or("đối thủ", |o| or_default(&o.champion_name, "đối thủ"));
                    Some(format!("Cấp 6 rồi, nhớ nâng chiêu cuối, tìm cửa hạ {foe}."))
                }
                9 if t < 1500.0 => Some("Cấp 9: chiêu chính đã tối đa, giao tranh mạnh hơn hẳn.".to_string()),
                11 | 16 => Some(format!("Cấp {l} rồi, nhớ nâng chiêu cuối.")),
                _ => None,
            };
            if let Some(line) = line {
                self.tag(&mut tips, line, "level");
            }
        }

        // 9c. KDA-adaptive posture (Beacon detectKdaAdaptive): 0/3+ play safe, 3/0+ press the lead
        let my_k = scores.kills;
        for n in [3i64, 5] {
            if my_k == 0 && deaths >= n && self.once(&format!("kda_bad:{n}")) && (n == 5 || deaths < 5) {
                self.tag(&mut tips, format!("Đang 0/{deaths}: chơi an toàn, farm gần trụ, đi cùng đồng đội."), "kda");
            }
            if deaths == 0 && my_k >= n && self.once(&format!("kda_good:{n}")) && (n == 5 || my_k < 5) {
                self.tag(&mut tips, format!("Đang {my_k}/0: lấn lên ép đối thủ, cùng rừng lấy Rồng hoặc trụ."), "kda");
            }
        }

        // 10. Low-priority reminders (each its own cooldown), after jungle tracker/farm lines
        let alive = !me_dead;
        // enemy laner CS stall = roaming or backed
        for &i in &enemies {
            let p = &players[i];
            let pos = p.position.as_str();
            if !matches!(pos, "TOP" | "MIDDLE" | "BOTTOM") {
                continue;
            }
            let pid = [p.riot_id.as_str(), p.summoner_name.as_str(), p.champion_name.as_str()]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or("");
            let (pcs, pdead) = (p.scores.creep_score, p.is_dead);
            match self.lane_cs.get(pid).copied() {
                Some(prev) if !(pcs > prev.0 || pdead || prev.2) => {
                    if (150.0..=1200.0).contains(&t) && t - prev.1 >= LANE_STALL && t - self.last_lane_stall >= 120.0 {
                        low.push((
                            format!(
                                "{} {} địch không farm {} giây: có thể đang roam hoặc đã về, báo đồng đội.",
                                or_default(&p.champion_name, "Địch"),
                                lookup(LANE_VI, pos).unwrap_or(""),
                                (t - prev.1) as i64
                            ),
                            None,
                            Some(Cd::LaneStall),
                        ));
                    }
                }
                _ => {
                    self.lane_cs.insert(pid.to_string(), (pcs, t, pdead));
                }
            }
        }
        // own CS stall
        match self.own_cs_rise {
            Some(r) if !(cs > r.0 || !alive) => {
                if !is_support && (120.0..=1500.0).contains(&t) && t - r.1 >= OWN_STALL && t - self.last_own_stall >= 150.0 {
                    low.push((
                        format!(
                            "Đã {} giây không thêm lính hay quái: đang đứng không farm, quay lại dọn bãi hoặc đẩy lính.",
                            (t - r.1) as i64
                        ),
                        None,
                        Some(Cd::OwnStall),
                    ));
                }
            }
            _ => self.own_cs_rise = Some((cs, t)),
        }
        match self.ward_rise {
            Some(w) if ward_score <= w.0 => {
                if alive && t >= 120.0 && t - w.1 >= 150.0 && t - self.last_trinket >= 180.0 {
                    low.push(("Điểm tầm nhìn đứng yên hơn 2 phút: dùng phụ kiện mắt hoặc mua thêm mắt.".into(), None, Some(Cd::Trinket)));
                }
            }
            _ => self.ward_rise = Some((ward_score, t)),
        }
        if alive && t >= 120.0 && t - self.last_minimap >= 90.0 && t - self.last_any_tip >= 30.0 {
            low.push(("Nhìn bản đồ nhỏ một lượt.".into(), None, Some(Cd::Minimap)));
        }
        if alive && t >= 480.0 && t - self.last_tab_check >= TAB_CHECK_GAP {
            low.push(("Bấm Tab xem đồ và cấp của địch một lượt.".into(), None, Some(Cd::TabCheck)));
        }

        // one low line at most, only in a quiet step; catch-up marks them all as said
        if !low.is_empty() {
            if self.catching_up {
                for (_, key, cd) in &low {
                    self.mark(key.as_deref(), *cd, t);
                }
            } else if tips.is_empty() && t - self.last_low_talk >= LOW_TALK_GAP {
                let (text, key, cd) = low.swap_remove(0);
                tips.push(text);
                self.mark(key.as_deref(), cd, t);
                self.last_low_talk = t;
            }
        }
        if !tips.is_empty() {
            self.last_any_tip = t;
        }
        self.write_ejg(t);
        tips
    }

    /// Block 5s of `_step` (1322-1451): SUPPORT route, vision, roam, ADC protection, items, timers.
    /// Every line is keyed in announced_phases or behind a cooldown, so a mid-game attach
    /// (`_catch_up`) marks the past as said and nothing old is read out.
    fn support_block(&mut self, tips: &mut Vec<String>, low: &mut Vec<Low>, c: SupCtx<'_>) {
        let SupCtx { t, gold, players, mi, enemies, schedule, my_level, kp, team_kills } = c;
        let me = &players[mi];
        let my_team = me.team.as_str();
        let my_champ = me.champion_name.as_str();
        let cls = sup_class(my_champ);
        let alive_me = !me.is_dead;
        let my_adc = (0..players.len()).find(|&i| i != mi && players[i].team == my_team && players[i].position == "BOTTOM");
        let opp_adc = enemies.iter().copied().find(|&i| players[i].position == "BOTTOM");
        let opp_sup = enemies.iter().copied().find(|&i| players[i].position == "UTILITY");
        let counts = item_counts(me);

        // route / plan / matchup, once at 0:30
        if self.once("sup_route") {
            let n0 = tips.len();
            tips.push(format!("Hỗ trợ {my_champ}, {}.", lookup(SUP_PLAN, cls).unwrap_or(SUP_PLAN_DEFAULT)));
            tips.push(
                "Lộ trình hỗ trợ: có mặt ở lane trước lính, cắm mắt bụi sông lúc 1:20. Về cùng ADC khi có khoảng 1000 vàng, sau cấp 6 mới roam."
                    .into(),
            );
            if let Some(vs) = opp_sup.and_then(|i| lookup(SUP_VS, norm_key(&players[i].champion_name).as_str())) {
                tips.push(format!("Hỗ trợ địch: {vs}."));
            }
            let divers: Vec<&str> = enemies
                .iter()
                .map(|&i| players[i].champion_name.as_str())
                .filter(|n| is_assassin_lower(&norm_key(n)))
                .collect();
            if !divers.is_empty() {
                tips.push(format!("Địch có {}: giao tranh đứng gần ADC, giữ khống chế cho lúc họ lao vào.", divers.join(", ")));
            }
            let spells: Vec<(&str, i64)> = spell_keys(me).iter().filter_map(|k| lookup(SUP_SPELL_CD, k.as_str())).collect();
            if !spells.is_empty() {
                let list: Vec<String> = spells.iter().map(|(n, cd)| format!("{n} hồi khoảng {} phút", cd / 60)).collect();
                let exhaust = if spells.iter().any(|(n, _)| *n == "Kiệt Sức") { " Kiệt Sức nên giữ cho sát thủ hoặc ADC địch." } else { "" };
                tips.push(format!("Phép bổ trợ: {}. Đừng ép giao tranh khi phép chưa hồi.{exhaust}", list.join(", ")));
            }
            for x in &tips[n0..] {
                self.kinds.entry(x.clone()).or_insert_with(|| "tip".into());
            }
        }
        if (60.0..150.0).contains(&t) && self.once("sup_lvl2") {
            let mut line = "Cấp 2 ở đường dưới đến sau đợt lính đầu và 3 lính cận chiến: lên trước thì trade lợi.".to_string();
            line += if matches!(cls, "engage" | "pick") { " Có thể cùng ADC đẩy nhanh rồi vào." } else { " Địch lên trước thì lùi lại." };
            tips.push(line);
        }
        if t >= 150.0 && self.once("sup_build") {
            let mut line = format!("Đồ gợi ý cho {my_champ}: {}.", sup_build_text(cls));
            if enemies.iter().any(|&i| is_healer(&players[i].champion_name)) {
                line += &format!(" Địch có hồi máu: cân nhắc {}.", item_name(ANTIHEAL_SUP));
            }
            tips.push(line + " Luôn có 1 mắt kiểm soát.");
        }

        // vision around objectives, 60-90 s before (the 30-50 s generic call is the second countdown)
        for &(name, at) in schedule {
            let key = format!("sup_obj:{name}:{}", at as i64);
            if (SUP_OBJ_WARN.0 as f64..=SUP_OBJ_WARN.1 as f64).contains(&(at - t)) && self.once(&key) {
                tips.push(format!(
                    "Còn {} giây ra {name}. Đi cùng rừng cắm mắt quanh hang, dùng {} quét mắt địch.",
                    (at - t) as i64,
                    item_name(ORACLE_LENS)
                ));
            }
        }

        // items: support quest, control wards, trinket swap
        if let Some(counts) = &counts {
            let cw = counts.get(&CONTROL_WARD).copied().unwrap_or(0);
            if let Some(prev) = self.sup_cw_prev {
                if cw > prev && !self.catching_up {
                    self.sup_cw_buys += cw - prev;
                }
            }
            self.sup_cw_prev = Some(cw);
            if (90.0..=600.0).contains(&t) && !counts.keys().any(|k| SUP_QUEST_ITEMS.contains(k)) && self.once("sup_noitem") {
                tips.push(format!("Chưa thấy đồ hỗ trợ {} trong túi: lần về tới nên mua.", item_name(SUP_ITEM_START)));
            }
            if counts.contains_key(&SUP_QUEST_DONE) && self.once("sup_quest") {
                tips.push("Đồ hỗ trợ đã xong nhiệm vụ: lần về tới chọn bản nâng cấp ở cửa hàng.".into());
            }
            if self.last_back_t == t && t >= 150.0 && cw == 0 && t - self.last_sup_cw >= 120.0 {
                self.last_sup_cw = t;
                tips.push(format!(
                    "Trong túi chưa có {}: khi ở nhà mua 1 mắt, cắm ở sông hoặc bụi gần mục tiêu.",
                    item_name(CONTROL_WARD)
                ));
            }
        }
        if my_level >= SUP_LENS_LEVEL && self.once("sup_lens") && counts.as_ref().is_none_or(|c| !c.contains_key(&ORACLE_LENS)) {
            tips.push(format!("Cấp {SUP_LENS_LEVEL} rồi: đổi phụ kiện sang {} để quét mắt địch.", item_name(ORACLE_LENS)));
        }

        // ult usage by style (cooldown is long: keep it for the moment that matters)
        if my_level >= 6 && self.once("ult:6") {
            tips.push(format!(
                "Cấp 6 rồi, nhớ nâng chiêu cuối: {}.",
                lookup(SUP_ULT_TIPS, cls).unwrap_or("giữ cho lúc giao tranh quan trọng")
            ));
        }

        // protect ADC: my ADC down / enemy bot duo down, with respawn timers
        if alive_me && t - self.last_sup_adc >= SUP_ADC_DEAD_GAP {
            let adc = my_adc.map(|i| &players[i]);
            if let Some(a) = adc.filter(|a| a.is_dead && t >= SUP_ROAM_MIN_T) {
                self.last_sup_adc = t;
                let rs = a.respawn_timer as i64;
                let when = if rs > 0 { format!(", hồi sinh sau {rs} giây") } else { String::new() };
                tips.push(if gold >= SUP_FIRST_BACK.0 as f64 {
                    format!("ADC {} đang chết{when}: về nhà mua đồ rồi ra cùng ADC.", a.champion_name)
                } else {
                    format!(
                        "ADC {} đang chết{when}: đừng đứng lane một mình, roam đường giữa hoặc cắm mắt rừng địch.",
                        a.champion_name
                    )
                });
            } else if (90.0..1500.0).contains(&t) && adc.is_some_and(|a| !a.is_dead) {
                let down: Vec<usize> = [opp_adc, opp_sup].into_iter().flatten().filter(|&i| players[i].is_dead).collect();
                if down.len() == 2 {
                    self.last_sup_adc = t;
                    tips.push("Cả hai địch đường dưới đang chết: cùng ADC ép trụ ngay, xong có thể cắm mắt sâu hoặc roam.".into());
                } else if let Some(&i) = down.first() {
                    self.last_sup_adc = t;
                    let p = &players[i];
                    let rs = p.respawn_timer as i64;
                    let role = if Some(i) == opp_adc { "ADC địch" } else { "Hỗ trợ địch" };
                    let when = if rs > 0 { format!(", hồi sinh sau {rs} giây") } else { String::new() };
                    tips.push(format!("{role} {} đang chết{when}: đường dưới 2 đánh 1, cùng ADC ép lính hoặc trụ.", p.champion_name));
                }
            }
        }

        // kill participation after 15:00
        if t >= 900.0 && team_kills >= 5 && t - self.last_sup_kp >= SUP_KP_CHECK {
            self.last_sup_kp = t;
            let kp_pct = round_half_even(100.0 * kp as f64 / team_kills as f64);
            if kp_pct < SUP_KP_TARGET {
                tips.push(format!(
                    "Tham gia giao tranh {kp_pct}%, hỗ trợ nên trên {SUP_KP_TARGET}%. Bám rừng hoặc đường giữa, có mặt ở mọi mục tiêu."
                ));
            }
        }

        // low priority: roam window between 3:00 and 14:00 while the lane is stable
        if let Some(a) = my_adc.map(|i| &players[i]) {
            if alive_me && (SUP_ROAM_MIN_T..840.0).contains(&t) && my_level >= 6 && !a.is_dead && t - self.last_sup_roam >= SUP_ROAM_GAP {
                let behind = opp_adc.is_some_and(|o| players[o].scores.creep_score - a.scores.creep_score >= 20);
                if !behind {
                    low.push((
                        "Cửa roam: lính vừa vào trụ địch thì ghé đường giữa hoặc cắm mắt rừng địch, quay lại trong 40 giây.".into(),
                        None,
                        Some(Cd::SupRoam),
                    ));
                }
            }
        }
    }

    /// Python `_ejg_event` (1829): (where, side, kind) when this event shows the enemy jungler.
    /// `ej` = index of the jungler bound this poll (Python identity `is self.ejg.player`).
    fn ejg_event(&self, e: &Event, players: &[Player], ej: Option<usize>) -> Option<(String, &'static str, &'static str)> {
        let ej = ej?;
        let ename = e.event_name.as_str();
        let kill = KILL_EVENTS.contains(&ename);
        let involved = std::iter::once(e.killer_name.as_str())
            .chain(e.assisters.iter().map(String::as_str))
            .filter(|n| !n.is_empty())
            .any(|n| player_by_name(n, players) == Some(ej));
        let victim = if kill { player_by_name(&e.victim_name, players) } else { None };
        if !involved && victim != Some(ej) {
            return None;
        }
        if kill {
            let rf = if victim == Some(ej) { player_by_name(&e.killer_name, players) } else { victim };
            let lane = rf.map_or("", |i| players[i].position.as_str());
            if let Some(lane_vi) = lookup(LANE_VI, lane) {
                return Some((lane_vi.to_string(), lookup(LANE_SIDE, lane).unwrap_or("mid"), "kill"));
            }
            let where_ = if lane == "JUNGLE" { "trong rừng" } else { "giao tranh, không rõ chỗ" };
            return Some((where_.to_string(), "", "kill"));
        }
        match ename {
            "DragonKill" => Some(("hố Rồng".into(), "bot", "objective")),
            "BaronKill" | "HeraldKill" | "HordeKill" => Some(("hố Baron/Sứ Giả".into(), "top", "objective")),
            "TurretKilled" | "InhibKilled" => {
                let name = if !e.turret_killed.is_empty() { e.turret_killed.as_str() } else { e.inhib_killed.as_str() };
                let key: String = name.split('_').nth(2).and_then(|p| p.chars().next()).map(String::from).unwrap_or_default();
                let (lane_vi, side) = lookup(TURRET_LANE, key.as_str()).unwrap_or(("không rõ đường", ""));
                let what = if ename == "TurretKilled" { "trụ" } else { "nhà lính" };
                Some((format!("{what} {lane_vi}"), side, "structure"))
            }
            _ => None,
        }
    }

    /// Python `_death_cause` (1856).
    fn death_cause(&self, e: &Event, players: &[Player], ej: Option<usize>) -> &'static str {
        let killer = e.killer_name.as_str();
        if killer.starts_with("Turret") {
            return "lặn trụ hỏng";
        }
        let n = e.assisters.len();
        let kp = player_by_name(killer, players).map(|i| &players[i]);
        let jg_in = ej.is_some()
            && std::iter::once(killer)
                .chain(e.assisters.iter().map(String::as_str))
                .filter(|x| !x.is_empty())
                .any(|x| player_by_name(x, players) == ej);
        if n >= 2 {
            return "bị bắt khi thiếu người";
        }
        if kp.is_some_and(|p| p.position == "JUNGLE") && n == 0 {
            return "bị rừng địch bắt lẻ";
        }
        if jg_in {
            return "bị gank hoặc phản gank, thiếu tầm nhìn";
        }
        "thua đổi chiêu tay đôi"
    }

    /// Python `_gank_call` (1871): (urgent, lane name, line) for the best gank right now, from
    /// live state only. ponytail: no positions or wave state in the API; 'pushed/frozen' are
    /// approximated by lane lead.
    fn gank_call(&self, t: f64, players: &[Player], my_team: &str, me: &Player, objs_up: &[String]) -> Option<(bool, &'static str, String)> {
        // Python dict comprehension {position: player}: the last player with a position wins
        let ally = |pos: &str| players.iter().rev().find(|p| p.team == my_team && p.position == pos);
        let opp = |pos: &str| players.iter().rev().find(|p| p.team != my_team && p.position == pos);
        let ej_dead = self.ejg.player.as_ref().is_some_and(|p| p.is_dead);
        let conf = self.ejg.confirmed.as_ref();
        let seen_side: &str = match conf {
            Some(c) if t - c.0 <= 60.0 && matches!(c.2.as_str(), "top" | "bot") => c.2.as_str(),
            _ => match &self.enemy_jg_seen {
                Some(s) if t - s.0 <= 60.0 => s.1.as_str(),
                _ => "",
            },
        };
        let style = self.my_pred.as_ref().map_or("fighter", |p| p.style.as_str());
        let my_lvl = lvl(me);
        let kd = |p: Option<&Player>| p.map_or(0, |p| p.scores.kills - p.scores.deaths);

        let mut cands: Vec<(f64, &'static str, String)> = Vec::new();
        for pos in ["TOP", "MIDDLE", "BOTTOM"] {
            let (Some(a), Some(o)) = (ally(pos), opp(pos)) else { continue };
            if o.is_dead {
                continue;
            }
            let lane = lookup(LANE_VI, pos).unwrap_or("");
            let an = or_default(&a.champion_name, "đồng đội");
            let on = or_default(&o.champion_name, "đối thủ");
            if a.is_dead {
                let rt = a.respawn_timer;
                if rt > 0.0 && rt <= 15.0 {
                    // opponent is shoving into our tower alone = overextended when ally returns
                    cands.push((6.0, pos, format!("{on} đang đẩy vào trụ khi {an} chờ hồi sinh. Phục gần trụ {lane}, vào khi {an} quay lại.")));
                }
                continue;
            }
            let mut lead = (2 * (lvl(a) - lvl(o)) + kd(Some(a)) - kd(Some(o))) as f64
                + (a.scores.creep_score - o.scores.creep_score) as f64 / 15.0;
            if pos == "BOTTOM" {
                let (asup, osup) = (ally("UTILITY"), opp("UTILITY"));
                lead += (kd(asup) - kd(osup)) as f64;
                if let Some(os) = osup.filter(|os| os.is_dead && !asup.is_some_and(|a| a.is_dead)) {
                    cands.push((9.0, pos, format!("Hỗ trợ địch {} đang chết: gank {lane} ngay, dễ ăn {on}.", os.champion_name)));
                    continue;
                }
            }
            if let Some(ls) = lookup(LANE_SIDE, pos) {
                if !seen_side.is_empty() && ls != seen_side {
                    lead += 2.0;
                }
            }
            if (matches!(style, "assassin" | "mage") && matches!(pos, "MIDDLE" | "BOTTOM")) || (style == "fighter" && pos == "TOP") {
                lead += 0.5;
            }
            if ej_dead && objs_up.is_empty() {
                cands.push((7.0 + lead / 10.0, pos, format!("Rừng địch đang chết: gank {lane} ngay, không sợ bị phản.")));
            } else if lead >= 6.0 && lvl(a) >= 6 && my_lvl >= 6 {
                cands.push((5.0 + lead / 10.0, pos, format!("Có thể lặn trụ {lane}: chờ lính vào trụ, để {an} đỡ đòn trụ trước.")));
            } else if lead >= 2.0 {
                cands.push((3.0 + lead / 10.0, pos, format!("Ưu tiên gank {lane}: {an} đang hơn {on}. Vào khi lính về phía đồng đội.")));
            } else if lead <= -4.0 {
                cands.push((1.0, pos, format!("{an} ở {lane} đang thua. Phục bụi gần trụ nhà, cắm mắt cho {an}.")));
            }
        }
        // Python max(): first of the maximal elements
        let mut best: Option<(f64, &'static str, String)> = None;
        for c in cands {
            if best.as_ref().is_none_or(|b| c.0 > b.0) {
                best = Some(c);
            }
        }
        let (prio, pos, mut msg) = best?;
        if let Some(c) = conf {
            if t - c.0 <= 90.0 && matches!(c.2.as_str(), "top" | "bot") && lookup(LANE_SIDE, pos).is_some_and(|s| s != c.2) {
                msg += &format!(" Rừng địch lần cuối ở {}, phía này an toàn hơn.", c.1);
            }
        }
        Some((prio >= 6.0, lookup(LANE_VI, pos).unwrap_or(""), msg))
    }

    /// Python `_write_ejg` (1814): `[m:ss] <status line>` into `enemy_jungler.txt`. The write runs on
    /// a background thread (never blocks the poll); only the newest pending line is written.
    fn write_ejg(&self, t: f64) {
        if !self.write_status || self.ejg.player.is_none() {
            return;
        }
        let text = format!(
            "[{}] {}\n(Suy luận từ sự kiện và CS, API không có vị trí thật.)\n",
            mmss(t),
            self.ejg.status_line(t)
        );
        status_writer_send(self.status_path.clone(), text);
    }

    /// Python `summarize()` (line 1931): end-of-game text (includes the `Rừng:` line for junglers).
    pub fn summary_text(&self) -> String {
        let Some(last) = self.snapshots.last() else { return "Chưa có dữ liệu trận đấu.".into() };
        let num = |r: &MatchRow, k: &str| r.extra.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let pos = last.extra.get("pos").and_then(Value::as_str).unwrap_or("");
        let mins = (last.t / 60.0).max(1.0);
        let cs_min = last.cs as f64 / mins;
        let is_support = pos == "UTILITY";
        let is_jungle = pos == "JUNGLE";
        let ward = num(last, "wardScore");
        let vis_min = ward / mins;
        let tk = num(last, "team_kills") as i64;
        let kp_pct = if tk != 0 { round_half_even(100.0 * (last.kills + last.assists) as f64 / tk as f64) } else { 0 };
        let empty = BTreeMap::new();
        let mine = self.obj_taken.get("mine").unwrap_or(&empty);
        let theirs = self.obj_taken.get("theirs").unwrap_or(&empty);
        // ponytail: grubs fire one event each, leave them out of the won/lost balance
        let obj_won: i64 = mine.iter().filter(|(k, _)| *k != "HordeKill").map(|(_, v)| v).sum();
        let obj_lost: i64 = theirs.iter().filter(|(k, _)| *k != "HordeKill").map(|(_, v)| v).sum();
        let early_deaths = self.death_times.iter().filter(|&&d| d <= 900.0).count();
        let clustered =
            self.death_times.iter().any(|&d1| self.death_times.iter().filter(|&&d2| d1 <= d2 && d2 <= d1 + 180.0).count() >= 2);
        let vis_tgt = sup_vis_target(last.t);
        let focus = if self.objective_lost_while_dead >= 1 {
            format!(
                "Tránh chết trước mục tiêu (mất {} mục tiêu lúc bạn đang đếm số). Biến về sớm 45s.",
                self.objective_lost_while_dead
            )
        } else if clustered {
            "Chết dồn cụm. Sau mỗi lần chết chờ 30 giây xem map rồi mới farm lại, đừng lao về chỗ cũ.".into()
        } else if last.deaths >= 6 || early_deaths >= 3 {
            "Giảm số lần chết trước phút 15 (cắm mắt trước khi đẩy cao).".into()
        } else if is_jungle && obj_lost > obj_won + 1 {
            format!(
                "Mất mục tiêu nhiều hơn lấy ({obj_won}-{obj_lost}). Có mặt quanh hang trước 60 giây, dọn bãi phía đó và cắm mắt trước."
            )
        } else if is_jungle && cs_min < 5.0 {
            format!("Nhịp farm rừng chậm ({cs_min:.1} -> 5.5+ CS/phút). Dọn bãi trên đường đi gank, đừng đứng chờ ở lane.")
        } else if is_jungle && tk != 0 && kp_pct < 50 {
            format!("Tham gia giao tranh {kp_pct}%, thấp với vị trí rừng. Gank đường đang thắng và có mặt ở mọi mục tiêu.")
        } else if is_jungle {
            "Nền tảng ổn. Theo dõi rừng địch và đổi mục tiêu ngay khi địch lộ ở phía bên kia.".into()
        } else if is_support && vis_min < vis_tgt {
            format!(
                "Tầm nhìn {vis_min:.1}/phút còn thấp (chuẩn {vis_tgt:.1}). Mỗi lần về mua 1 mắt kiểm soát, cắm sông và rừng địch."
            )
        } else if is_support && tk >= 5 && kp_pct < SUP_KP_TARGET {
            format!(
                "Tham gia giao tranh {kp_pct}%, hỗ trợ nên trên {SUP_KP_TARGET}%. Sau khi lane ổn, đi cùng rừng cắm mắt và có mặt ở mọi mục tiêu."
            )
        } else if is_support {
            "Nền tảng ổn. Roam cùng rừng sau khi đẩy lính, giữ mắt trước mục tiêu 45 giây.".into()
        } else if cs_min < 6.0 {
            format!("Cải thiện chỉ số lính ({cs_min:.1} -> 6.5+ CS/phút).")
        } else {
            "Nền tảng ổn. Tập trung setup mục tiêu sớm 45 giây.".into()
        };

        let death_list = if self.death_times.is_empty() {
            "không chết".to_string()
        } else {
            self.death_times.iter().map(|d| format!("{:.1}", d / 60.0)).collect::<Vec<_>>().join(", ")
        };

        // per 5-minute bucket: (first t, cs), (last t, cs); Python dict keeps first-seen order
        let mut buckets: Vec<(i64, (f64, i64), (f64, i64))> = Vec::new();
        for s in &self.snapshots {
            let b = (s.t / 300.0).floor() as i64;
            match buckets.iter_mut().find(|x| x.0 == b) {
                Some(x) => x.2 = (s.t, s.cs),
                None => buckets.push((b, (s.t, s.cs), (s.t, s.cs))),
            }
        }
        let mut worst: Option<(f64, f64, f64)> = None;
        for (_, (t0, c0), (t1, c1)) in &buckets {
            if t1 - t0 >= 120.0 {
                let rate = (c1 - c0) as f64 / ((t1 - t0) / 60.0);
                if worst.is_none_or(|w| rate < w.0) {
                    worst = Some((rate, t0 / 60.0, t1 / 60.0));
                }
            }
        }

        let stat = if is_support { format!("Tầm nhìn/phút: {vis_min:.1}") } else { format!("CS/phút: {cs_min:.1}") };
        let mut lines = vec![
            format!(
                "Thời lượng: {mins:.1}p | KDA: {}/{}/{} | {stat} | Chết <=15p: {early_deaths} | Tầm nhìn: {}",
                last.kills,
                last.deaths,
                last.assists,
                py_float(ward)
            ),
            format!("Chết ở phút: {death_list}"),
        ];
        if let Some((rate, a, b)) = worst.filter(|_| !is_support) {
            lines.push(format!("CS tệ nhất: phút {a:.0}-{b:.0} ({rate:.1} lính/phút)"));
        }
        if is_support {
            lines.push(format!(
                "Hỗ trợ: tầm nhìn/phút {vis_min:.1} (chuẩn {vis_tgt:.1}) | Tham gia giao tranh: {kp_pct}% (chuẩn {SUP_KP_TARGET}%+) | Mắt kiểm soát đã mua: {}",
                self.sup_cw_buys
            ));
        }
        if is_jungle {
            let get = |m: &BTreeMap<String, i64>, k: &str| m.get(k).copied().unwrap_or(0);
            let objs: Vec<String> = [("DragonKill", "Rồng"), ("Elder", "Rồng Ngàn Tuổi"), ("HordeKill", "Bọ"), ("HeraldKill", "Sứ Giả"), ("BaronKill", "Baron")]
                .iter()
                .filter(|(k, _)| *k == "DragonKill" || get(mine, k) != 0 || get(theirs, k) != 0)
                .map(|(k, vi)| format!("{vi} {}-{}", get(mine, k), get(theirs, k)))
                .collect();
            lines.push(format!(
                "Rừng: mục tiêu (mình-địch) {} | Tham gia giao tranh: {kp_pct}% | CS/phút: {cs_min:.1} (chuẩn 5.5+)",
                objs.join(", ")
            ));
            // first-clear pace vs target (F1-style split: compare to the same target every game)
            if let Some(fc) = self.snapshots.iter().find(|s| s.t >= FIRST_CLEAR_CHECK).filter(|fc| fc.t <= FIRST_CLEAR_CHECK + 60.0) {
                let verdict = if fc.cs as f64 >= FULL_CLEAR_CS as f64 * 0.9 { "đạt" } else { "chậm" };
                lines.push(format!(
                    "Vòng rừng đầu: {} lính lúc {} (mục tiêu ~{FULL_CLEAR_CS} lúc {}, {verdict})",
                    fc.cs,
                    mmss(fc.t),
                    mmss(FIRST_CLEAR_CHECK)
                ));
            }
        }
        // Python max(): first maximal in insertion order
        let mut worst_cause: Option<&(String, i64)> = None;
        for c in &self.death_causes {
            if worst_cause.is_none_or(|w| c.1 > w.1) {
                worst_cause = Some(c);
            }
        }
        if let Some((cause, n)) = worst_cause {
            lines.push(format!("Thói quen đắt nhất: {cause} ({n} lần chết). {}", lookup(DEATH_ADVICE, cause.as_str()).unwrap_or("")));
        }
        lines.push(format!("Ván sau tập trung: {focus}"));
        lines.join("\n")
    }

    /// Wrap a line as a [`Tip`] with `lc_core::tip_meta` priority/category and the kind from
    /// `self.kinds` (Python: overlay_engine applies `_tip_meta` to each `coach.step` line).
    pub fn to_tip(&self, text: String) -> Tip {
        let (priority, category) = lc_core::tip_meta(&text);
        let kind = self.kinds.get(&text).cloned();
        Tip { kind, ..Tip::with(text, category, priority) }
    }
}

/// Inputs of the support block (computed once in `step_inner`).
struct SupCtx<'a> {
    t: f64,
    gold: f64,
    players: &'a [Player],
    mi: usize,
    enemies: &'a [usize],
    schedule: &'a [(&'a str, f64)],
    my_level: i64,
    kp: i64,
    team_kills: i64,
}

/// Python `int(p.get("level", 1))`: the typed row has 0 for a missing key.
fn lvl(p: &Player) -> i64 {
    if p.level == 0 {
        1
    } else {
        p.level
    }
}

/// Python `p.get(key, default)` for a display string (missing key = empty here).
fn or_default<'a>(s: &'a str, default: &'a str) -> &'a str {
    if s.is_empty() {
        default
    } else {
        s
    }
}

/// Python `_player_by_name(name, players)` (472) -> index of the first match.
fn player_by_name(name: &str, players: &[Player]) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    players.iter().position(|p| {
        let rid = p.riot_id.as_str();
        name == rid
            || name == p.summoner_name
            || name == p.riot_id_game_name
            || (!rid.is_empty() && rid.split('#').next() == Some(name))
    })
}

/// Lane group used for fight ownership: TOP and MIDDLE stay apart, BOTTOM and UTILITY share the
/// bot lane. `""` / `JUNGLE` have no lane (a jungler only owns fights they take part in).
fn lane_group(pos: &str) -> Option<u8> {
    match pos {
        "TOP" => Some(0),
        "MIDDLE" => Some(1),
        "BOTTOM" | "UTILITY" => Some(2),
        _ => None,
    }
}

/// Owner rule for block 6a: a fight is mine when I am a participant (killer, assister or victim),
/// or when any participant is in my lane (my lane opponent has my position, so equality covers it).
/// Names that do not resolve to a player (minions, turrets) are ignored.
fn fight_is_mine(e: &Event, players: &[Player], mi: usize, my_pos: &str) -> bool {
    let is_me = |n: &str| player_by_name(n, players) == Some(mi);
    if is_me(&e.killer_name) || is_me(&e.victim_name) || e.assisters.iter().any(|n| is_me(n)) {
        return true;
    }
    let Some(group) = lane_group(my_pos) else { return false };
    std::iter::once(e.killer_name.as_str())
        .chain(e.assisters.iter().map(String::as_str))
        .chain(std::iter::once(e.victim_name.as_str()))
        .filter_map(|n| player_by_name(n, players))
        .any(|i| lane_group(players[i].position.as_str()) == Some(group))
}

/// Python `_side_of(name, players, my_team)` (482): "mine" | "theirs".
fn side_of(name: &str, players: &[Player], my_team: &str) -> Option<&'static str> {
    let p = &players[player_by_name(name, players)?];
    Some(if p.team == my_team { "mine" } else { "theirs" })
}

/// Python `round(x)` on a float: ties to even.
fn round_half_even(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// Python `repr(float)` for the summary ("3.0", "12.4").
fn py_float(x: f64) -> String {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 1e16 {
        format!("{x:.1}")
    } else {
        format!("{x}")
    }
}

/// One per-poll row of `Coach.snapshots` (Python line 1091): `t`/`gold` rounded half-to-even,
/// `wardScore` to one decimal.
#[allow(clippy::too_many_arguments)]
fn match_row(t: f64, gold: f64, cs: i64, deaths: i64, kills: i64, assists: i64, ward: f64, pos: &str, team_kills: i64) -> MatchRow {
    let mut extra = serde_json::Map::new();
    extra.insert("gold".into(), Value::from(round_half_even(gold)));
    extra.insert("wardScore".into(), Value::from((ward * 10.0).round_ties_even() / 10.0));
    extra.insert("pos".into(), Value::from(pos));
    extra.insert("team_kills".into(), Value::from(team_kills));
    MatchRow { t: t.round_ties_even(), cs, deaths, kills, assists, extra }
}

/// Background writer for `enemy_jungler.txt`: one thread blocked on `recv` (no polling); a burst
/// of lines collapses to the newest one. Text mode on Windows writes CRLF like Python.
fn status_writer_send(path: PathBuf, text: String) {
    static TX: OnceLock<Option<Mutex<mpsc::Sender<(PathBuf, String)>>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(PathBuf, String)>();
        std::thread::Builder::new()
            .name("ejg-status".into())
            .spawn(move || {
                while let Ok(mut job) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        job = newer;
                    }
                    let (path, mut text) = job;
                    if cfg!(windows) {
                        text = text.replace('\n', "\r\n");
                    }
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = std::fs::write(&path, text); // Python: OSError -> pass
                }
            })
            .ok()
            .map(|_| Mutex::new(tx))
    });
    if let Some(tx) = tx {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send((path, text));
        }
    }
}

impl lc_core::Coach for SrCoach {
    fn name(&self) -> &'static str {
        "sr"
    }

    fn detect(&mut self, snap: &GameSnapshot) -> Vec<Tip> {
        let lines = self.detect_text(snap);
        lines.into_iter().map(|t| self.to_tip(t)).collect()
    }

    fn step(&mut self, snap: &GameSnapshot) -> Vec<Tip> {
        let lines = self.step_text(snap);
        lines.into_iter().map(|t| self.to_tip(t)).collect()
    }

    fn command(&mut self, cmd: &Command, _snap: Option<&GameSnapshot>) -> Vec<Tip> {
        match cmd {
            Command::SetPosition { key } => self.set_position(key).map(Tip::new).into_iter().collect(),
            Command::JungleAnswer => vec![Tip::new(self.jungle_answer())],
            _ => Vec::new(),
        }
    }

    fn summarize(&self) -> Option<String> {
        Some(self.summary_text())
    }
}
