//! Pick/ban analysis. Python draft_coach.py lines 936-1411: `Suggestion` 936, `BASIS_*` 941,
//! `_TIP_KEYWORDS` 943, `best_enemytip` 954, `Analysis` 979, `Analyzer` 995-1319, `_clean` 1326,
//! `counter_text` 1330, `synergy_text` 1348, `gaps_text` 1357, `render_full` 1363.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::champ::{Champ, ChampDb};
use crate::session::{Draft, Member};
use crate::tables::{
    self, load_matchups, load_meta_tiers, patch_note, role_vi, MetaTiers, Matchups, AOE, BURST, COMBOS, COUNTERS, DISENGAGE, DIVE,
    ENGAGE, HEALERS, HYPERCARRY, KNOCKUP, KNOCKUP_USERS, PEEL, POKE, TANKS, TANK_KILLERS,
};

pub const BASIS_TABLE: &str = "theo bảng tay";
pub const BASIS_RIOT: &str = "theo mẹo chính thức của Riot";
pub const BASIS_HEUR: &str = "theo heuristic";
pub const BASIS_LOCAL: &str = "theo dữ liệu cục bộ";

/// Python `_TIP_KEYWORDS` (943).
const TIP_KEYWORDS: &[(&str, &[&str])] = &[
    ("cc", &["khống chế", "choáng", "trói", "hất", "làm chậm", "ngắt", "câm lặng", "áp chế"]),
    ("ranged", &["tầm xa", "khoảng cách", "giữ khoảng", "từ xa", "tầm đánh"]),
    ("burst", &["dồn", "sát thương", "giết", "hạ gục"]),
    ("armor", &["giáp"]),
    ("mr", &["kháng phép"]),
    ("heal", &["hồi máu", "giảm hồi máu", "vết thương sâu"]),
    ("mobile", &["lướt", "di chuyển", "né", "tốc độ"]),
    ("shield", &["khiên"]),
];

/// Python `class Suggestion` (936).
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub key: String,
    pub score: f64,
    /// Why (`BASIS_*`), in the order the rules fired.
    pub basis: Vec<String>,
    pub reasons: Vec<String>,
    pub tier: Option<String>,
}

/// Python `class Analysis` (979).
#[derive(Debug, Clone, Default)]
pub struct Analysis {
    pub my_role: Option<String>,
    pub laner: Option<Member>,
    pub laner_inferred: bool,
    pub counters: Vec<Suggestion>,
    /// (suggestion, combo line or "").
    pub synergy: Vec<(Suggestion, String)>,
    /// (champion key, why).
    pub bans: Vec<(String, String)>,
    pub gaps: Vec<String>,
    pub threats: Vec<String>,
    pub identity: String,
    pub bench_line: Option<String>,
    pub lock_line: Option<String>,
    pub notes: Vec<String>,
}

/// Python `best_enemytip(enemy, cand)` (954): Riot's tip for the enemy that best matches what
/// the candidate brings (first of the best on ties, shorter preferred).
pub fn best_enemytip(enemy: Option<&Champ>, cand: Option<&Champ>) -> Option<String> {
    let enemy = enemy.filter(|e| !e.enemytips.is_empty())?;
    let mut want: HashSet<&str> = HashSet::from(["burst"]);
    if let Some(c) = cand {
        if c.hardcc >= 2 {
            want.insert("cc");
        }
        if c.ranged() {
            want.insert("ranged");
        }
        if c.mobility >= 1 {
            want.insert("mobile");
        }
        if !c.is_ap() {
            want.insert("armor");
        }
        if c.frontline() {
            want.insert("armor");
            want.insert("mr");
        }
    }
    if HEALERS.contains(&enemy.key) {
        want.insert("heal");
    }
    let score = |tip: &str| -> i64 {
        let t = tip.to_lowercase();
        TIP_KEYWORDS
            .iter()
            .filter(|(g, _)| want.contains(g))
            .map(|(g, kws)| kws.iter().filter(|kw| t.contains(*kw)).count() as i64 * if *g != "burst" { 2 } else { 1 })
            .sum()
    };
    let mut best: Option<(&String, (i64, i64))> = None;
    for t in &enemy.enemytips {
        let k = (score(t), -(t.chars().count() as i64));
        if best.as_ref().is_none_or(|(_, bk)| k > *bk) {
            best = Some((t, k));
        }
    }
    best.map(|(t, _)| t.clone())
}

/// Python `class Analyzer` (995).
pub struct Analyzer {
    pub db: ChampDb,
    pub tiers: MetaTiers,
    pub matchups: Matchups,
}

fn by_score_then_name(az: &Analyzer) -> impl Fn(&Suggestion, &Suggestion) -> Ordering + '_ {
    move |a: &Suggestion, b: &Suggestion| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal).then_with(|| az.n(Some(&a.key)).cmp(&az.n(Some(&b.key))))
}

impl Analyzer {
    /// Python `Analyzer(db)` (996): tiers and matchups from `~/lol_coach_logs/draft`.
    pub fn new(db: ChampDb) -> Analyzer {
        Analyzer { db, tiers: load_meta_tiers(None), matchups: load_matchups(None) }
    }

    /// Python `Analyzer(db, tiers, matchups)`.
    pub fn with_data(db: ChampDb, tiers: MetaTiers, matchups: Matchups) -> Analyzer {
        Analyzer { db, tiers, matchups }
    }

    /// Python `tier(key, role)` (1002).
    pub fn tier(&self, key: &str, role: Option<&str>) -> Option<String> {
        self.tiers.get(key, role?).map(str::to_string)
    }

    /// Python `tier_bonus(key, role)` (1005): unknown tier = 0 (no penalty).
    pub fn tier_bonus(&self, key: &str, role: Option<&str>) -> f64 {
        self.tier(key, role).and_then(|t| tables::tier_bonus(&t)).unwrap_or(0.0)
    }

    /// Python `n(key)` (1009): display name, "?" for none.
    pub fn n<S: AsRef<str>>(&self, key: Option<S>) -> String {
        key.map(|k| self.db.name(k.as_ref())).unwrap_or_else(|| "?".into())
    }

    fn champs<'a>(&'a self, members: impl IntoIterator<Item = &'a Member>) -> Vec<&'a Champ> {
        members.into_iter().filter_map(|m| m.key.as_ref()).filter_map(|k| self.db.champs.get(k)).collect()
    }

    /// Python `unavailable(d)` (1015): bans + every picked/hovered champion except mine.
    pub fn unavailable(&self, d: &Draft) -> HashSet<String> {
        let mut out: HashSet<String> = d.bans.iter().cloned().collect();
        for m in d.allies.iter().chain(&d.enemies) {
            if let Some(k) = &m.key {
                if !m.is_me {
                    out.insert(k.clone());
                }
            }
        }
        out
    }

    /// Python `pool(d, role)` (1022). Order is irrelevant (callers sort fully).
    pub fn pool(&self, d: &Draft, role: Option<&str>) -> Vec<String> {
        let blocked = self.unavailable(d);
        let base: Vec<&String> = match d.pickable.as_ref().filter(|p| !p.is_empty()) {
            Some(p) => p.iter().collect(),
            None => self.db.champs.keys().collect(),
        };
        let mut out: Vec<String> = base.into_iter().filter(|k| !blocked.contains(*k) && self.db.champs.contains_key(*k)).cloned().collect();
        if let Some(r) = role {
            out.retain(|k| self.db.roles(k).iter().any(|x| *x == r));
        }
        out.sort(); // deterministic iteration (Python iterates a set)
        out
    }

    /// Python `heuristic(cand, laner, enemies, role)` (1031): transparent rules, each adds a
    /// reason; score capped at 2.5.
    pub fn heuristic(&self, cand: &Champ, laner: Option<&Champ>, enemies: &[&Champ], role: Option<&str>) -> (f64, Vec<String>) {
        let mut score = 0.0;
        let mut why: Vec<String> = Vec::new();
        let lane_role = matches!(role, Some("TOP") | Some("MIDDLE") | Some("BOTTOM"));
        if let Some(l) = laner.filter(|_| lane_role) {
            if cand.ranged() && !l.ranged() {
                score += if l.mobility < 2 { 1.5 } else { 0.8 };
                why.push(format!("tầm xa cấu máu {} cận chiến", l.name));
            } else if !cand.ranged() && l.ranged() && cand.mobility == 0 && !TANKS.contains(&cand.key) {
                score -= 1.0;
                why.push(format!("cận chiến không lướt, dễ bị {} thả diều", l.name));
            }
            if HEALERS.contains(&l.key) && (BURST.contains(&cand.key) || cand.execute) {
                score += 1.0;
                why.push(format!("dồn sát thương trước khi {} hồi máu, nên lên Giảm hồi máu", l.name));
            }
            if l.mobility >= 2 && cand.hardcc >= 2 {
                score += 0.6;
                why.push(format!("nhiều khống chế bắt {} cơ động", l.name));
            }
            if BURST.contains(&l.key) && (cand.shield || cand.frontline() || cand.hardcc >= 3) {
                score += 0.5;
                why.push(format!("chịu được dồn sát thương của {}", l.name));
            }
        }
        if let Some(l) = laner {
            if role == Some("JUNGLE") && TANKS.contains(&cand.key) && BURST.contains(&l.key) {
                score += 0.5;
                why.push(format!("đỡ đòn tốt trước {}", l.name));
            }
        }
        let tanks = enemies.iter().filter(|e| e.frontline()).count();
        if tanks >= 2 && TANK_KILLERS.contains(&cand.key) {
            score += if tanks >= 3 { 2.0 } else { 1.5 };
            why.push(format!("địch {tanks} tướng đỡ đòn, cần sát thương theo phần trăm máu"));
        }
        let squishy = enemies.iter().filter(|e| !e.frontline()).count();
        if enemies.len() >= 4 && squishy >= 4 && (cand.has_tag("Assassin") || BURST.contains(&cand.key)) {
            score += 1.0;
            why.push("địch nhiều mục tiêu mỏng".into());
        }
        let healers = enemies.iter().filter(|e| HEALERS.contains(&e.key)).count();
        if healers >= 2 && (BURST.contains(&cand.key) || cand.execute) {
            score += 0.5;
            why.push("địch nhiều hồi máu, dồn sát thương nhanh và lên Giảm hồi máu".into());
        }
        let dive = enemies.iter().filter(|e| DIVE.contains(&e.key)).count();
        if dive >= 3 && (DISENGAGE.contains(&cand.key) || PEEL.contains(&cand.key)) {
            score += 1.2;
            why.push("địch nhiều lao vào, tướng này phản giao tranh tốt".into());
        }
        let poke = enemies.iter().filter(|e| POKE.contains(&e.key)).count();
        if poke >= 2 && (ENGAGE.contains(&cand.key) || cand.mobility >= 2) {
            score += 0.8;
            why.push("địch cấu rỉa, cần lao vào nhanh".into());
        }
        (f64::min(score, 2.5), why)
    }

    /// Python `synergy_score(cand, allies)` (1076) -> (score, reasons, combo line).
    pub fn synergy_score(&self, cand: &Champ, allies: &[&Champ]) -> (f64, Vec<String>, Option<String>) {
        let mut score = 0.0;
        let mut why: Vec<String> = Vec::new();
        let mut combo_line: Option<String> = None;
        let ally_keys: HashSet<&str> = allies.iter().map(|a| a.key.as_str()).collect();
        let mut hits = 0;
        for (a, b, mech, how) in COMBOS.iter() {
            if (cand.key == *a && ally_keys.contains(b.as_str())) || (cand.key == *b && ally_keys.contains(a.as_str())) {
                let other = if cand.key == *a { b } else { a };
                if hits < 2 {
                    score += 2.5;
                    why.push(format!("{mech} với {} (theo bảng tay)", self.n(Some(other))));
                    combo_line.get_or_insert_with(|| format!("{}: {how}", self.n(Some(other))));
                }
                hits += 1;
            }
        }
        if hits == 0 {
            if KNOCKUP_USERS.contains(&cand.key) {
                if let Some(up) = allies.iter().find(|a| KNOCKUP.contains(&a.key)) {
                    score += 1.5;
                    why.push(format!("nối hất tung của {} (theo heuristic)", up.name));
                    combo_line = Some(format!("{}: hất tung trước, {} R hoặc dồn sát thương ngay sau.", up.name, cand.name));
                }
            } else if KNOCKUP.contains(&cand.key) {
                if let Some(u) = allies.iter().find(|a| KNOCKUP_USERS.contains(&a.key)) {
                    score += 1.5;
                    why.push(format!("hất tung cho {} R (theo heuristic)", u.name));
                    combo_line = Some(format!("{}: {} hất tung trước, {} R nối ngay.", u.name, cand.name, u.name));
                }
            }
        }
        if allies.len() >= 2 {
            if !allies.iter().any(|a| a.frontline()) && cand.frontline() {
                score += 1.5;
                why.push("đội thiếu đỡ đòn".into());
            }
            let ap = allies.iter().filter(|a| a.is_ap()).count();
            if ap == 0 && cand.is_ap() {
                score += 1.2;
                why.push("đội thiếu sát thương phép".into());
            } else if ap == allies.len() && !cand.is_ap() {
                score += 1.2;
                why.push("đội thiếu sát thương vật lý".into());
            }
            if !allies.iter().any(|a| ENGAGE.contains(&a.key)) && ENGAGE.contains(&cand.key) {
                score += 1.2;
                why.push("đội thiếu người mở giao tranh".into());
            }
        }
        if let Some(eng) = allies.iter().find(|a| ENGAGE.contains(&a.key)) {
            if AOE.contains(&cand.key) && combo_line.is_none() {
                score += 0.8;
                why.push(format!("nối sát thương diện rộng sau khi {} mở giao tranh", eng.name));
                combo_line =
                    Some(format!("{}: chờ {} mở giao tranh rồi tung chiêu diện rộng vào nhóm bị khống chế.", eng.name, eng.name));
            }
        }
        if let Some(aoe) = allies.iter().find(|a| AOE.contains(&a.key)) {
            if ENGAGE.contains(&cand.key) && combo_line.is_none() {
                score += 0.8;
                why.push(format!("mở giao tranh cho {} dồn sát thương diện rộng", aoe.name));
                combo_line = Some(format!("{}: mở giao tranh vào chỗ đông người để {} tung chiêu diện rộng.", aoe.name, aoe.name));
            }
        }
        if let Some(c) = allies.iter().find(|a| HYPERCARRY.contains(&a.key)) {
            if PEEL.contains(&cand.key) {
                score += 1.0;
                why.push(format!("bảo vệ {}", c.name));
                combo_line.get_or_insert_with(|| format!("{}: đứng cạnh {}, giữ chiêu bảo vệ cho kẻ lao vào.", c.name, c.name));
            }
        }
        (score, why, combo_line)
    }

    /// Python `team_gaps(allies)` (1132).
    pub fn team_gaps(&self, allies: &[&Champ]) -> Vec<String> {
        if allies.len() < 2 {
            return Vec::new();
        }
        let mut gaps = Vec::new();
        if !allies.iter().any(|a| a.frontline()) {
            gaps.push("tướng đỡ đòn".to_string());
        }
        if !allies.iter().any(|a| a.is_ap()) {
            gaps.push("sát thương phép".into());
        }
        if allies.iter().all(|a| a.is_ap()) {
            gaps.push("sát thương vật lý".into());
        }
        if !allies.iter().any(|a| ENGAGE.contains(&a.key)) {
            gaps.push("tướng khống chế mở giao tranh".into());
        }
        if allies.iter().map(|a| a.hardcc).sum::<i64>() < allies.len() as i64 {
            gaps.push("khống chế".into());
        }
        gaps
    }

    /// Python `identity(allies)` (1148): team style, "" under 3 champions.
    pub fn identity(&self, allies: &[&Champ]) -> String {
        if allies.len() < 3 {
            return String::new();
        }
        let count = |f: &dyn Fn(&Champ) -> bool| allies.iter().filter(|a| f(a)).count();
        let counts = [
            ("cấu rỉa / công thành", count(&|a| POKE.contains(&a.key))),
            ("lao vào / giao tranh tổng", count(&|a| ENGAGE.contains(&a.key) || DIVE.contains(&a.key))),
            ("bắt lẻ", count(&|a| BURST.contains(&a.key))),
            ("bảo vệ xạ thủ", count(&|a| PEEL.contains(&a.key) || HYPERCARRY.contains(&a.key))),
        ];
        let mut best = counts[0];
        for c in &counts[1..] {
            if c.1 > best.1 {
                best = *c;
            }
        }
        if best.1 >= 2 { best.0 } else { "cân bằng" }.to_string()
    }

    /// Python `threats(enemies)` (1160).
    pub fn threats(&self, enemies: &[&Champ]) -> Vec<String> {
        if enemies.len() < 2 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let ap = enemies.iter().filter(|e| e.is_ap()).count();
        if ap >= 3 && enemies.len() - ap <= 1 {
            out.push("địch nặng sát thương phép, nên cân nhắc kháng phép sớm".to_string());
        }
        if enemies.len() - ap >= 4 {
            out.push("địch gần như toàn sát thương vật lý, giáp rất có giá trị".into());
        }
        let heal: Vec<&str> = enemies.iter().filter(|e| HEALERS.contains(&e.key)).map(|e| e.name.as_str()).collect();
        if heal.len() >= 2 || enemies.iter().any(|e| e.key == "soraka" || e.key == "yuumi") {
            out.push(format!("địch có hồi máu ({}), cần Giảm hồi máu", heal.iter().take(3).copied().collect::<Vec<_>>().join(", ")));
        }
        let assassins: Vec<&str> = enemies
            .iter()
            .filter(|e| e.tags.first().is_some_and(|t| t == "Assassin") || (BURST.contains(&e.key) && e.has_tag("Assassin")))
            .map(|e| e.name.as_str())
            .collect();
        if assassins.len() >= 2 {
            out.push(format!(
                "địch nhiều sát thủ ({}), tuyến sau cần giữ vị trí",
                assassins.iter().take(3).copied().collect::<Vec<_>>().join(", ")
            ));
        }
        if enemies.iter().filter(|e| ENGAGE.contains(&e.key)).count() >= 3 {
            out.push("địch nhiều mở giao tranh, đừng đứng dồn cụm".into());
        }
        out
    }

    /// Python `analyze(d)` (1180).
    pub fn analyze(&self, d: &Draft) -> Analysis {
        let mut an = Analysis::default();
        let me = d.me();
        let allies = self.champs(d.allies.iter().filter(|m| !m.is_me));
        let enemies = self.champs(d.enemies.iter());
        let mut my_role = me.and_then(|m| m.role.clone());
        if my_role.is_none() {
            if let Some(k) = me.and_then(|m| m.key.as_ref()) {
                my_role = self.db.roles(k).first().map(|r| r.to_string());
            }
        }
        an.my_role = my_role.clone();
        let role = my_role.as_deref();
        an.gaps = self.team_gaps(&allies);
        let mut with_me = allies.clone();
        with_me.extend(self.champs(me.filter(|m| m.key.is_some())));
        an.identity = self.identity(&with_me);
        an.threats = self.threats(&enemies);
        if let Some(p) = d.patch.as_deref().filter(|p| !p.is_empty()) {
            if let Some(note) = patch_note(Some(p), &self.tiers.patch) {
                an.notes.push(note);
            }
        }
        if d.is_aram {
            an.bench_line = self.aram(d, &allies);
            return an;
        }
        // enemy laner
        if let Some(r) = role {
            let mut laner = d.enemies.iter().find(|e| e.key.is_some() && e.role.as_deref() == Some(r) && e.role_known);
            if laner.is_none() {
                laner = d.enemies.iter().find(|e| e.key.is_some() && e.role.as_deref() == Some(r));
                an.laner_inferred = laner.is_some();
            }
            an.laner = laner.cloned();
        }
        let laner_c = an.laner.as_ref().and_then(|l| l.key.as_ref()).and_then(|k| self.db.champs.get(k));
        let pool = self.pool(d, role);
        let mut sugg: Vec<Suggestion> = Vec::new();
        for k in &pool {
            let c = &self.db.champs[k];
            let mut score = 0.0;
            let mut basis: Vec<String> = Vec::new();
            let mut reasons: Vec<String> = Vec::new();
            if let (Some(l), Some(r)) = (laner_c, role) {
                if let Some(entry) = COUNTERS.get(&(r.to_string(), l.key.clone())) {
                    for (i, (ck, why)) in entry.iter().enumerate() {
                        if ck == k {
                            score += 3.0 + if i == 0 { 0.4 } else if i == 1 { 0.2 } else { 0.0 };
                            basis.push(BASIS_TABLE.into());
                            reasons.push(why.clone());
                        }
                    }
                }
                if let Some(&(wr, games)) = self.matchups.table.get(&(r.to_string(), l.key.clone(), k.clone())) {
                    score += f64::max(-2.0, f64::min(2.0, (wr - 0.5) * 40.0));
                    basis.push(BASIS_LOCAL.into());
                    reasons.push(format!("tỉ lệ thắng {:.1}% trên {games} trận", wr * 100.0));
                }
            }
            let (h, hw) = self.heuristic(c, laner_c, &enemies, role);
            if h > 0.0 && !hw.is_empty() {
                score += h;
                basis.push(BASIS_HEUR.into());
                reasons.extend(hw);
            } else if h < 0.0 {
                score += h;
            }
            if score <= 0.0 {
                continue;
            }
            let tb = self.tier_bonus(k, role);
            sugg.push(Suggestion { key: k.clone(), score: score + tb, basis, reasons, tier: self.tier(k, role) });
        }
        sugg.sort_by(by_score_then_name(self));
        sugg.truncate(3);
        an.counters = sugg;
        // synergy picks (my role)
        let mut syn: Vec<(Suggestion, String)> = Vec::new();
        if !allies.is_empty() {
            for k in &pool {
                let c = &self.db.champs[k];
                let (s, why, line) = self.synergy_score(c, &allies);
                if s <= 0.0 {
                    continue;
                }
                let basis = if why.join(" ").contains("(theo bảng tay)") { BASIS_TABLE } else { BASIS_HEUR };
                let sg = Suggestion { key: k.clone(), score: s + self.tier_bonus(k, role), basis: vec![basis.into()], reasons: why, tier: self.tier(k, role) };
                syn.push((sg, line.unwrap_or_default()));
            }
            let cmp = by_score_then_name(self);
            syn.sort_by(|a, b| cmp(&a.0, &b.0));
        }
        syn.truncate(3);
        an.synergy = syn;
        an.bans = self.ban_hints(d, role);
        if let Some(m) = me.filter(|m| m.locked) {
            if let Some(k) = &m.key {
                an.lock_line = Some(self.lock_line(k, laner_c, &allies, &enemies, role));
            }
        }
        an
    }

    /// Python `ban_hints(d, role)` (1255): table counters of MY champion first, then S+/S tiers
    /// of my role; top 2 as (key, why).
    pub fn ban_hints(&self, d: &Draft, role: Option<&str>) -> Vec<(String, String)> {
        let Some(role) = role else { return Vec::new() };
        let mine = d.me().and_then(|m| m.key.clone());
        let mut out: Vec<(String, f64, String)> = Vec::new();
        let mut blocked = self.unavailable(d);
        if let Some(m) = &mine {
            blocked.insert(m.clone());
            for (ck, why) in COUNTERS.get(&(role.to_string(), m.clone())).into_iter().flatten() {
                if !blocked.contains(ck) {
                    out.push((
                        ck.clone(),
                        3.0 + self.tier_bonus(ck, Some(role)),
                        format!("{} khắc chế {}: {why}", self.n(Some(ck)), self.n(Some(m))),
                    ));
                }
            }
        }
        for ((k, r), t) in self.tiers.iter() {
            if r == role
                && (t == "S+" || t == "S")
                && !blocked.contains(k)
                && Some(k) != mine.as_ref()
                && out.iter().all(|o| &o.0 != k)
            {
                out.push((
                    k.clone(),
                    1.0 + tables::tier_bonus(t).unwrap_or(0.0),
                    format!("{} đang {t} ở {} bản {}", self.n(Some(k)), role_vi(role), self.tiers.patch),
                ));
            }
        }
        out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
        out.into_iter().take(2).map(|(k, _, w)| (k, w)).collect()
    }

    /// Python `lock_line(mine, laner, allies, enemies, role)` (1272): spoken after locking in.
    pub fn lock_line(&self, mine: &str, laner: Option<&Champ>, allies: &[&Champ], enemies: &[&Champ], role: Option<&str>) -> String {
        let me = self.db.champs.get(mine);
        let mut parts = vec![format!("Bạn đã chốt {}", self.n(Some(mine)))];
        if let Some(l) = laner {
            let why = role
                .and_then(|r| COUNTERS.get(&(r.to_string(), l.key.clone())))
                .and_then(|e| e.iter().find(|(ck, _)| ck == mine))
                .map(|(_, w)| w.clone());
            if let Some(why) = why {
                parts[0] += &format!(", đối đầu {}: hợp vì {why}", l.name);
            } else {
                let hw = me.map(|m| self.heuristic(m, Some(l), enemies, role).1).unwrap_or_default();
                if let Some(first) = hw.first() {
                    parts[0] += &format!(", đối đầu {}: {first}", l.name);
                } else {
                    let tip = best_enemytip(Some(l), me);
                    parts[0] += &format!(", đối đầu {}", l.name);
                    if let Some(tip) = tip {
                        parts[0] += &format!(". Mẹo Riot: {tip}");
                    }
                }
            }
        }
        if let Some(m) = me.filter(|_| !allies.is_empty()) {
            if let (_, _, Some(combo)) = self.synergy_score(m, allies) {
                parts.push(format!("Phối hợp với {combo}"));
            }
        }
        let healers = enemies.iter().filter(|e| HEALERS.contains(&e.key)).count();
        if laner.is_some_and(|l| matches!(role, Some("TOP") | Some("MIDDLE")) && HEALERS.contains(&l.key)) {
            parts.push("Phép bổ trợ: nên mang Thiêu đốt để giảm hồi máu".into());
        } else if healers >= 2 {
            parts.push("Trang bị: nên có Giảm hồi máu sớm".into());
        }
        parts.iter().map(|x| x.trim_end_matches(['.', ' '])).collect::<Vec<_>>().join(". ") + "."
    }

    /// Python `aram(d, allies)` (1296): suggest a bench champion that fits the team clearly
    /// better (>= +1.0) than mine.
    pub fn aram(&self, d: &Draft, allies: &[&Champ]) -> Option<String> {
        let me_key = d.me()?.key.clone()?;
        let fit = |k: &str| -> (f64, Vec<String>) {
            let Some(c) = self.db.champs.get(k) else { return (0.0, Vec::new()) };
            let (mut s, mut why, _) = self.synergy_score(c, allies);
            if POKE.contains(&c.key) {
                s += 0.5;
                why.push("cấu rỉa tốt trên cầu ARAM".into());
            }
            (s, why)
        };
        let (mine, _) = fit(&me_key);
        let unavailable = self.unavailable(d);
        let mut best: Option<(&String, f64, Vec<String>)> = None;
        for k in &d.bench {
            if unavailable.contains(k) {
                continue;
            }
            let (s, why) = fit(k);
            if s >= mine + 1.0 && best.as_ref().is_none_or(|b| s > b.1) {
                best = Some((k, s, why));
            }
        }
        let (k, _, why) = best?;
        Some(format!(
            "Ghế dự bị có {}, hợp đội hơn {} vì {}; nên cân nhắc đổi.",
            self.n(Some(k)),
            self.n(Some(&me_key)),
            why.iter().take(2).cloned().collect::<Vec<_>>().join(", ")
        ))
    }
}

static CLEAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\((theo bảng tay|theo heuristic)\)").expect("_clean"));

/// Python `_clean` (1326).
fn clean(s: &str) -> String {
    CLEAN.replace_all(s, "").into_owned()
}

/// Python `counter_text(an, az, short)` (1330).
pub fn counter_text(an: &Analysis, az: &Analyzer, short: bool) -> Option<String> {
    let top = an.counters.first()?;
    let lk = an.laner.as_ref()?.key.as_deref()?;
    let ln = az.n(Some(lk));
    if short {
        return Some(format!("{} khắc {ln}.", az.n(Some(&top.key))));
    }
    let reason = top.reasons.first().map(String::as_str).unwrap_or("");
    let where_ = role_vi(an.my_role.as_deref().unwrap_or(""));
    let guess = if an.laner_inferred { " (đoán theo tướng)" } else { "" };
    let basis = top.basis.first().map(String::as_str).unwrap_or("");
    let mut line = format!("Địch có {ln} {where_}{guess}. Nên cân nhắc {}, {basis}: {reason}", az.n(Some(&top.key)));
    if an.counters.len() > 1 {
        let rest: Vec<String> = an.counters[1..an.counters.len().min(3)].iter().map(|s| az.n(Some(&s.key))).collect();
        line += &format!("; hoặc {}", rest.join(", "));
    }
    if let Some(t) = &top.tier {
        line += &format!(". {} đang {t} ở bản {}", az.n(Some(&top.key)), az.tiers.patch);
    }
    Some(line + ".")
}

/// Python `synergy_text(an, az)` (1348).
pub fn synergy_text(an: &Analysis, az: &Analyzer) -> Option<String> {
    let (s, combo) = an.synergy.first()?;
    if !combo.is_empty() {
        return Some(format!("Hợp đội: {}, {}. {combo}", az.n(Some(&s.key)), clean(s.reasons.first().map(String::as_str).unwrap_or(""))));
    }
    let why: Vec<String> = s.reasons.iter().take(2).map(|r| clean(r)).collect();
    Some(format!("Hợp đội: {} hợp vì {}.", az.n(Some(&s.key)), why.join(", ")))
}

/// Python `gaps_text(an)` (1357).
pub fn gaps_text(an: &Analysis) -> Option<String> {
    if an.gaps.is_empty() {
        return None;
    }
    Some(format!("Đội đang thiếu {}.", an.gaps.iter().take(2).cloned().collect::<Vec<_>>().join(" và ")))
}

/// Python `render_full(d, an, az)` (1363): the full text written to `last_advice.txt`. First line
/// is the update time (ISO 8601 via `lc_log::ts`; Python used "%Y-%m-%d %H:%M:%S").
pub fn render_full(d: &Draft, an: &Analysis, az: &Analyzer) -> String {
    let mut l: Vec<String> = vec![format!("Cập nhật: {}", lc_log::ts()), format!("Dữ liệu tướng: {}", az.db.source)];
    if d.is_aram {
        l.push("Chế độ: ARAM (ngẫu nhiên / ghế dự bị); chỉ gợi ý đổi theo độ hợp đội, không tự đổi.".into());
    } else if d.blind {
        l.push("Chế độ: chọn ẩn (không thấy tướng địch); chỉ gợi ý theo đội mình.".into());
    }
    let me = d.me();
    let me_key = me.and_then(|m| m.key.as_deref());
    let state = match me {
        Some(m) if m.locked => " (đã chốt)",
        Some(m) if m.key.is_some() => " (đang chọn)",
        _ => "",
    };
    l.push(format!(
        "Bạn: vai trò {}, tướng {}{state}",
        an.my_role.as_deref().unwrap_or("?"),
        me_key.map(|k| az.n(Some(k))).unwrap_or_else(|| "-".into())
    ));
    let team = |ms: Vec<&Member>| -> String {
        let s = ms
            .into_iter()
            .map(|m| format!("{} [{}{}]", az.n(m.key.as_deref()), m.role.as_deref().unwrap_or("?"), if m.role_known { "" } else { " đoán" }))
            .collect::<Vec<_>>()
            .join(", ");
        if s.is_empty() {
            "-".into()
        } else {
            s
        }
    };
    l.push(format!("Đồng đội: {}", team(d.allies.iter().filter(|m| m.key.is_some() && !m.is_me).collect())));
    l.push(format!("Đối thủ: {}", team(d.enemies.iter().filter(|m| m.key.is_some()).collect())));
    let bans = d.bans.iter().map(|k| az.n(Some(k))).collect::<Vec<_>>().join(", ");
    l.push(format!("Đã cấm: {}", if bans.is_empty() { "-".into() } else { bans }));
    if let Some(laner) = &an.laner {
        l.push(format!("Đối thủ cùng đường: {}{}", az.n(laner.key.as_deref()), if an.laner_inferred { " (suy đoán)" } else { "" }));
        let lc = laner.key.as_ref().and_then(|k| az.db.champs.get(k));
        let cand = an.counters.first().and_then(|s| az.db.champs.get(&s.key));
        if let Some(tip) = best_enemytip(lc, cand) {
            l.push(format!("  Mẹo chính thức của Riot khi đánh {}: {tip}", az.n(laner.key.as_deref())));
        }
    }
    l.push(String::new());
    l.push("KHẮC CHẾ CÙNG ĐƯỜNG (tối đa 3):".into());
    for s in &an.counters {
        let t = s.tier.as_ref().map(|t| format!(" | tier {t} bản {}", az.tiers.patch)).unwrap_or_default();
        let mut basis: Vec<&str> = Vec::new();
        for b in &s.basis {
            if !basis.contains(&b.as_str()) {
                basis.push(b);
            }
        }
        l.push(format!("  - {} [{:.1}] ({}){t}: {}", az.n(Some(&s.key)), s.score, basis.join(", "), s.reasons.join("; ")));
    }
    if an.counters.is_empty() {
        l.push("  (chưa có: chưa thấy đối thủ cùng đường hoặc chưa rõ vai trò)".into());
    }
    l.push("HỢP ĐỘI:".into());
    for (s, combo) in &an.synergy {
        let t = s.tier.as_ref().map(|t| format!(" | tier {t}")).unwrap_or_default();
        let c = if combo.is_empty() { String::new() } else { format!(" -> {combo}") };
        l.push(format!(
            "  - {} [{:.1}] ({}){t}: {}{c}",
            az.n(Some(&s.key)),
            s.score,
            s.basis.first().map(String::as_str).unwrap_or(""),
            s.reasons.join("; ")
        ));
    }
    if an.synergy.is_empty() {
        l.push("  (chưa có đồng đội đã chọn)".into());
    }
    if !an.bans.is_empty() {
        l.push(format!("GỢI Ý CẤM (thông tin): {}", an.bans.iter().map(|(_, w)| w.as_str()).collect::<Vec<_>>().join(" | ")));
    }
    if !an.gaps.is_empty() {
        l.push(format!("Đội thiếu: {}", an.gaps.join(", ")));
    }
    if !an.identity.is_empty() {
        l.push(format!("Lối chơi đội: {}", an.identity));
    }
    if !an.threats.is_empty() {
        l.push(format!("Mối nguy từ địch: {}", an.threats.join("; ")));
    }
    if let Some(b) = &an.bench_line {
        l.push(format!("ARAM: {b}"));
    }
    if let Some(x) = &an.lock_line {
        l.push(format!("Sau khi chốt: {x}"));
    }
    l.push(String::new());
    l.push(format!(
        "Ghi chú: tier lấy từ danh sách chủ sở hữu dán (metasrc.com, bản {}, chỉ một phần, không theo từng cặp đấu). Bảng khắc chế và bảng combo là bảng tay, phụ thuộc phiên bản.",
        az.tiers.patch
    ));
    l.extend(an.notes.iter().cloned());
    l.join("\n") + "\n"
}
