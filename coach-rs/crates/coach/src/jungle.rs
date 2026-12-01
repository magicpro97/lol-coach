//! Enemy jungler tracking + meta path prediction. Python lol_coach.py lines 504-676.
//!
//! The Live Client API has no coordinates: positions are INFERRED from events and CS changes
//! (README "Vị trí rừng địch lần cuối"). Keep confidence semantics: 3 "cao", 2 "vừa", 1 "thấp"
//! (`CONF_VI`, line 179) and `CONF_SURE` = "chắc chắn" for real sightings.
//!
//! Tables and constants come from [`crate::consts`] / [`crate::tables`] (single copy, patch 16.21).

use lc_core::Player;

use crate::consts::{
    camp_pos as camp_pos_opt, lookup, route_order, CAMP_SPAWN, CAMP_VI, CLEAR_SEC, CONF_SURE, CONF_VI, FULL_CLEAR_CS, JG_STALL_EARLY,
    JG_STALL_LATE, SCUTTLE_SPAWN, SIDE_VI,
};
use crate::mmss;

/// `CLEAR_SEC[speed]` (line 96).
fn clear_sec(speed: &str) -> f64 {
    lookup(CLEAR_SEC, speed).unwrap_or(18.0)
}

/// `CONF_VI[level]` (line 179).
fn conf_vi(level: i32) -> &'static str {
    CONF_VI.iter().find(|(k, _)| *k == level as i64).map(|(_, v)| *v).unwrap_or("thấp")
}

/// `CAMP_VI[camp]` (line 98).
fn camp_vi(camp: &str) -> &'static str {
    lookup(CAMP_VI, camp).unwrap_or("")
}

/// `SIDE_VI.get(side)` (line 107).
fn side_vi(side: &str) -> Option<&'static str> {
    lookup(SIDE_VI, side)
}

/// `CAMP_POS.get(team, CAMP_POS["ORDER"])[camp]` (line 101).
fn camp_pos(team: &str, camp: &str) -> (i32, i32) {
    camp_pos_opt(team, camp).or_else(|| camp_pos_opt("ORDER", camp)).unwrap_or((0, 0))
}

/// One timeline slot of [`PathPrediction`]: Python tuple `(start, end, place, side)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    pub start: f64,
    pub end: f64,
    /// Spoken place ("bãi Đỏ", "đường tới bãi Xanh", "căn cứ (biến về)", ...).
    pub place: String,
    /// "top" | "bot" | "mid" | "" (base).
    pub side: String,
}

/// Python `predict_path(champ, team)` (line 514) return dict.
#[derive(Debug, Clone, PartialEq)]
pub struct PathPrediction {
    pub champ: String,
    pub team: String,
    /// Gank style: "assassin" | "tank" | "mage" | "fighter" (keys of `JG_STYLE_TIPS`).
    pub style: String,
    /// "full" | "3camp".
    pub plan: String,
    /// Start camp.
    pub start: String,
    /// Camp order for this side ("blue", "gromp", ... ; `ROUTE_ORDERS`, line 109).
    pub order: Vec<String>,
    /// Takes first scuttle.
    pub scuttle: bool,
    /// Clear speed: "fast" | "medium" | "slow" (keys of `CLEAR_SEC`).
    pub speed: String,
    /// `[walk to first camp, one slot per camp..., scuttle/gank window, base]`.
    pub timeline: Vec<Slot>,
    pub clear_end: f64,
    pub end_side: String,
    pub gank_win: (f64, f64),
    pub gank_lane: String,
    pub gank_side: String,
    pub per_camp: f64,
    /// Champion is in `JUNGLE_META` (else generic fallback).
    pub known: bool,
}

/// Python `predict_path(champ, team)` (line 514): meta route mirrored by team ORDER/CHAOS.
pub fn predict_path(champ: &str, team: &str) -> PathPrediction {
    let meta = crate::tables::jg_meta(champ);
    let known = meta.is_some();
    let (style, plan, start, scuttle, gank, speed) = match meta {
        Some(m) => (m.style, m.plan, m.start, m.scuttle, m.gank, m.speed),
        None => (if crate::consts::is_tank(champ) { "tank" } else { "fighter" }, "full", "red", true, "end", "medium"),
    };
    let order: Vec<String> = route_order(plan, start).unwrap_or(&[]).iter().map(|s| s.to_string()).collect();
    let side_of = |c: &str| map_side(camp_pos(team, c)).to_string();
    let per = clear_sec(speed);
    let first = order.first().map(String::as_str).unwrap_or("");
    let mut timeline = vec![Slot {
        start: 0.0,
        end: CAMP_SPAWN,
        place: format!("đường tới bãi {}", camp_vi(first)),
        side: side_of(first),
    }];
    let mut at = CAMP_SPAWN;
    for c in &order {
        timeline.push(Slot { start: at, end: at + per, place: format!("bãi {}", camp_vi(c)), side: side_of(c) });
        at += per;
    }
    let clear_end = at;
    let end_side = side_of(order.last().map(String::as_str).unwrap_or(""));
    let gank_side = if matches!(gank, "top" | "mid" | "bot") { gank.to_string() } else { end_side.clone() };
    let gank_lane = match gank_side.as_str() {
        "top" => "đường trên",
        "mid" => "đường giữa",
        _ => "đường dưới",
    }
    .to_string();
    let gank_win = (clear_end, clear_end + 45.0);
    let after = if scuttle { gank_win.1.max(SCUTTLE_SPAWN + 15.0) } else { gank_win.1 };
    let place = if scuttle { format!("khu Cua hoặc cửa gank {gank_lane}") } else { format!("cửa gank {gank_lane}") };
    timeline.push(Slot { start: clear_end, end: after, place, side: gank_side.clone() });
    timeline.push(Slot { start: after, end: after + 40.0, place: "căn cứ (biến về)".into(), side: String::new() });
    PathPrediction {
        champ: champ.to_string(),
        team: team.to_string(),
        style: style.into(),
        plan: plan.into(),
        start: start.into(),
        order,
        scuttle,
        speed: speed.into(),
        timeline,
        clear_end,
        end_side,
        gank_win,
        gank_lane,
        gank_side,
        per_camp: per,
        known,
    }
}

/// Python `where_at(pred, t)` (line 545) -> (camp/where text, side "top"|"bot"|"mid"|"").
pub fn where_at(pred: &PathPrediction, t: f64) -> (String, String) {
    pred.timeline
        .iter()
        .find(|s| s.start <= t && t < s.end)
        .map(|s| (s.place.clone(), s.side.clone()))
        .unwrap_or_default()
}

/// Python `route_text(pred)` (line 552).
pub fn route_text(pred: &PathPrediction) -> String {
    let camps: Vec<&str> = pred.order.iter().map(|c| camp_vi(c)).collect();
    let head = if pred.plan == "full" { "dọn đủ 6 bãi" } else { "3 bãi" };
    format!("{head}: {}{}", camps.join(", "), if pred.scuttle { ", rồi Cua" } else { "" })
}

/// Python `_map_side(xy)` (line 504): above the mid-lane diagonal is the top-lane half.
pub fn map_side(xy: (i32, i32)) -> &'static str {
    if xy.1 > xy.0 { "top" } else { "bot" }
}

/// One inferred sighting (Python `EnemyJungle.last` tuple `(t, where, side, confidence, source)`).
#[derive(Debug, Clone, PartialEq)]
pub struct Sighting {
    pub t: f64,
    pub where_: String,
    pub side: String,
    pub conf: String,
    pub source: String,
}

impl Sighting {
    pub fn new(t: f64, where_: &str, side: &str, conf: &str, source: &str) -> Self {
        Sighting { t, where_: where_.into(), side: side.into(), conf: conf.into(), source: source.into() }
    }
}

/// Python `class EnemyJungle` (line 558).
#[derive(Debug, Clone)]
pub struct EnemyJungle {
    /// Champion name of the bound player (Python property `champ`, line 575).
    pub champ: String,
    /// Team of the bound player.
    pub team: String,
    /// Python `self.player`: last bound row (Python keeps a reference; the coach re-binds the
    /// fresh row every poll, so a clone behaves the same). Compare players by `id()`.
    pub player: Option<Player>,
    pub pred: Option<PathPrediction>,
    /// 3 "cao" .. 1 "thấp".
    pub meta_conf: i32,
    pub last: Option<Sighting>,
    /// Last event-based sighting `(t, where, side)`.
    pub confirmed: Option<(f64, String, String)>,
    pub prev_cs: Option<i64>,
    pub cs_rise_t: f64,
    pub stall_said: bool,
    pub prev_dead: Option<bool>,
    pub last_contra_t: f64,
}

impl Default for EnemyJungle {
    fn default() -> Self {
        EnemyJungle {
            champ: String::new(),
            team: String::new(),
            player: None,
            pred: None,
            meta_conf: 3,
            last: None,
            confirmed: None,
            prev_cs: None,
            cs_rise_t: 0.0,
            stall_said: false,
            prev_dead: None,
            last_contra_t: -999.0,
        }
    }
}

impl EnemyJungle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Python `bind(p)` (line 578): attach to the enemy jungler player row.
    pub fn bind(&mut self, p: &Player) {
        self.champ = p.champion_name.clone();
        self.team = p.team.clone();
        self.player = Some(p.clone());
        if self.pred.is_none() {
            self.pred = Some(predict_path(&p.champion_name, &p.team));
        }
    }

    /// Python `contradict(ts)` (line 583): evidence against the prediction lowers confidence.
    pub fn contradict(&mut self, ts: f64) {
        if ts - self.last_contra_t >= 20.0 {
            self.last_contra_t = ts;
            self.meta_conf = (self.meta_conf - 1).max(1);
        }
    }

    /// Python `record(ts, where, side, conf, source)` (line 588) -> true if it changed the answer.
    pub fn record(&mut self, s: Sighting) -> bool {
        let ts = s.t;
        if s.conf == CONF_SURE {
            if let Some(c) = &self.confirmed {
                if ts < c.0 {
                    return false;
                }
            }
            let mut contra = false;
            if let Some(pred) = &self.pred {
                if ts < pred.gank_win.1 {
                    let (_, exp_side) = where_at(pred, ts);
                    let in_lane = s.where_.starts_with("đường") || s.where_.starts_with("trụ");
                    contra = (!exp_side.is_empty() && matches!(s.side.as_str(), "top" | "bot") && s.side != exp_side)
                        || (in_lane && ts < pred.clear_end - 10.0);
                }
            }
            if contra {
                self.contradict(ts);
            }
            self.confirmed = Some((ts, s.where_.clone(), s.side.clone()));
            let replace = match &self.last {
                None => true,
                Some(l) => l.conf != CONF_SURE || ts >= l.t,
            };
            if replace {
                self.last = Some(s);
            }
            return true;
        }
        // weak evidence never hides a fresh confirmed sighting
        if let Some(l) = &self.last {
            if ts < l.t || (l.conf == CONF_SURE && ts - l.t < 20.0) {
                return false;
            }
        }
        self.last = Some(s);
        true
    }

    /// Python `observe(t, p)` (line 607): CS jump / stall / respawn evidence -> [(kind, value)]:
    /// `("respawn", 0)` and `("stall", seconds)`.
    pub fn observe(&mut self, t: f64, p: &Player) -> Vec<(String, i32)> {
        let mut out = Vec::new();
        let dead = p.is_dead;
        let cs = p.scores.creep_score;
        if self.prev_dead == Some(true) && !dead {
            self.record(Sighting::new(t, "căn cứ/gần suối", "", "khá chắc", "respawn"));
            self.cs_rise_t = t;
            self.stall_said = false;
            out.push(("respawn".to_string(), 0));
        }
        match self.prev_cs {
            None => self.cs_rise_t = t,
            Some(_) if dead => self.cs_rise_t = t,
            Some(prev) if cs > prev => {
                self.cs_rise_t = t;
                self.stall_said = false;
                self.record(Sighting::new(t, "đang farm rừng, chưa rõ phía", "", "thấp", "cs"));
            }
            Some(_) if t >= CAMP_SPAWN + 60.0 => {
                let stall = t - self.cs_rise_t;
                let limit = if t < 600.0 { JG_STALL_EARLY } else { JG_STALL_LATE };
                if stall >= limit && !self.stall_said {
                    self.stall_said = true;
                    let secs = stall as i64;
                    self.record(Sighting::new(t, &format!("có thể đang ở một đường (CS đứng {secs} giây)"), "", "thấp", "stall"));
                    if self.pred.as_ref().is_some_and(|p| t < p.clear_end) {
                        self.contradict(t);
                    }
                    out.push(("stall".to_string(), secs as i32));
                }
            }
            Some(_) => {}
        }
        // CS far behind the predicted clear = not following the meta path (invade, leash, early gank)
        let behind = match &self.pred {
            Some(pred) if !dead && CAMP_SPAWN + 2.0 * pred.per_camp <= t && t <= pred.clear_end + 15.0 => {
                let n = pred.order.len();
                let done = pred.timeline.iter().skip(1).take(n).filter(|s| s.end <= t).count();
                done >= 2 && (cs as f64) < 0.5 * done as f64 * FULL_CLEAR_CS as f64 / 6.0
            }
            _ => false,
        };
        if behind {
            self.contradict(t);
        }
        self.prev_cs = Some(cs);
        self.prev_dead = Some(dead);
        out
    }

    /// Python `answer(t)` (line 636) -> (where, seconds ago, confidence text). Inference only.
    pub fn answer(&self, t: f64) -> (String, Option<i64>, String) {
        let Some(last) = &self.last else {
            let place = self.pred.as_ref().map(|p| where_at(p, t).0).unwrap_or_default();
            if !place.is_empty() {
                return (format!("chưa lộ; dự đoán theo meta: {place}"), None, conf_vi(self.meta_conf).to_string());
            }
            return ("chưa lộ lần nào".into(), None, "không có".into());
        };
        let ago = (t - last.t) as i64;
        let (mut where_, mut conf) = (last.where_.clone(), last.conf.clone());
        if last.source == "respawn" && ago > 25 {
            where_ = "đã rời căn cứ, chưa rõ phía".into();
            conf = "thấp".into();
        } else if conf == CONF_SURE && ago > 90 {
            conf = "thấp, tin cũ".into();
        }
        (where_, Some(ago), conf)
    }

    /// Python `meta_now(t)` (line 651).
    pub fn meta_now(&self, t: f64) -> String {
        if let Some((ts, where_, side)) = &self.confirmed {
            if t - ts <= 90.0 {
                let back = side_vi(side).map(|s| format!(", rồi khả năng quay về dọn rừng {s}")).unwrap_or_default();
                return format!("neo theo lần lộ ở {where_} lúc {}{back}", mmss(*ts));
            }
        }
        let Some(pred) = &self.pred else { return String::new() };
        let (place, side) = where_at(pred, t);
        if place.is_empty() {
            return String::new();
        }
        let where_ = match side_vi(&side) {
            Some(s) => format!("{place} {s}"),
            None => place,
        };
        // Python indexes SIDE_VI[end_side]; end_side is always "top" or "bot"
        format!("lúc này có thể đang ở {where_}, kết thúc vòng đầu {}", side_vi(&pred.end_side).unwrap_or(""))
    }

    /// Python `status_line(t)` (line 664): the line written to `enemy_jungler.txt`.
    pub fn status_line(&self, t: f64) -> String {
        let Some(p) = &self.player else { return "Chưa có dữ liệu rừng địch.".into() };
        let (where_, ago, conf) = self.answer(t);
        let s = &p.scores;
        let mut line = format!("Rừng địch {}: {where_}", self.champ);
        if let Some(ago) = ago {
            line += &format!(", {ago} giây trước");
        }
        // Python `player.get('level', 1)`: the typed row has 0 for a missing key
        let level = if p.level == 0 { 1 } else { p.level };
        line += &format!(" (độ tin {conf}), {}/{}/{}, cấp {level}.", s.kills, s.deaths, s.assists);
        let mn = if self.last.is_some() { self.meta_now(t) } else { String::new() };
        if !mn.is_empty() {
            line += &format!(" Dự đoán theo meta (độ tin {}): {mn}.", conf_vi(self.meta_conf));
        }
        line
    }
}
