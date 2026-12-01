//! Augment scoring + advice lines. Python aram_mayhem.py: `TIER_BONUS` 121, `COMBOS` 904,
//! `DIMINISHING` 915, `ARCHETYPES` 917, `champ_weights` 930, `score_card` 999, `combo_hint` 1060,
//! `position_names` 1073, `aug_name` 1078, `advise` 1082.

use crate::augments::{rarity_vi, req_trait, req_vi, short_tags_vi, tag_vi, Augment, AugmentDb, TAG_VI};
use crate::profile::{profile_vi, Profile};
use crate::{capitalize, py_float, py_round};
use std::cmp::Ordering;
use std::collections::HashMap;

/// Python `TIER_BONUS` (121): score bonus from the real per-champion tier.
pub fn tier_bonus_value(tier: &str) -> f64 {
    match tier {
        "S+" => 3.0,
        "S" => 2.0,
        "A" => 0.5,
        "B" => -1.0,
        _ => 0.0,
    }
}

/// Python `COMBOS` (904): synergy between a card tag and a tag of an earlier pick.
pub const COMBOS: &[((&str, &str), f64)] = &[
    (("as", "onhit"), 2.0), (("as", "crit"), 1.5), (("crit", "ad"), 1.5), (("onhit", "onhit"), 1.5), (("crit", "crit"), 1.0),
    (("ap", "ah"), 1.5), (("ah", "mana"), 1.0), (("ap", "mana"), 0.5), (("ah", "ult"), 1.0), (("ult", "ult"), 1.0),
    (("ah", "ability"), 1.0), (("ability", "ability"), 0.5), (("burn", "ability"), 0.5), (("burn", "burn"), 1.0),
    (("tank", "healshield"), 1.0), (("tank", "heal_self"), 1.0), (("tank", "cc"), 1.0), (("tank", "tank"), 1.0),
    (("healshield", "ally"), 2.0), (("healshield", "healshield"), 1.0), (("ally", "ally"), 1.0),
    (("as", "auto"), 1.0), (("auto", "onhit"), 1.0), (("range", "as"), 0.5), (("pen", "ap"), 0.5), (("pen", "ad"), 0.5),
    (("snowball", "snowball"), 0.5), (("stacking", "stacking"), 0.5), (("mobility", "req_dash"), 0.5),
    (("adaptive", "ap"), 0.5), (("adaptive", "ad"), 0.5),
];

/// Python `DIMINISHING` (915): a second augment of these kinds adds less.
pub const DIMINISHING: &[(&str, f64)] = &[("mobility", 1.0), ("summoner", 1.5), ("economy", 1.0), ("random", 0.5), ("range", 0.5)];

/// Python `ARCHETYPES` (917): key, (label, tags, priority text).
pub const ARCHETYPES: &[(&str, &str, &[&str], &str)] = &[
    ("onhit", "on-hit", &["as", "onhit", "auto"], "ưu tiên tốc đánh, hiệu ứng đòn đánh, chí mạng"),
    ("crit", "chí mạng", &["crit", "as", "ad"], "ưu tiên chí mạng, tốc đánh, sức mạnh công kích"),
    ("apburst", "phép dồn", &["ap", "pen", "ability"], "ưu tiên sức mạnh phép, xuyên kháng"),
    ("apspam", "spam kỹ năng", &["ah", "mana", "ability", "ult"], "ưu tiên giảm hồi chiêu, năng lượng, chiêu cuối"),
    ("tank", "đỡ đòn", &["tank", "cc", "heal_self"], "ưu tiên máu, giáp, khống chế, hồi máu"),
    ("bruiser", "đấu sĩ", &["heal_self", "ad", "tank", "adaptive"], "ưu tiên hút máu, sát thương, chống chịu"),
    ("enchanter", "hỗ trợ buff", &["ally", "healshield", "ah"], "ưu tiên sức mạnh hồi máu, lá chắn, buff đồng minh"),
    ("assassin", "sát thủ dồn", &["pen", "snowball", "ad"], "ưu tiên xuyên giáp, sát thương, mạnh lên khi hạ gục"),
    ("poke", "cấu rỉa", &["poke", "ah", "range", "ap"], "ưu tiên tầm xa, giảm hồi chiêu"),
];

/// Tag weights for one champion.
#[derive(Debug, Clone, Default)]
pub struct Weights(HashMap<String, f64>);

impl Weights {
    pub fn get(&self, t: &str) -> f64 {
        self.0.get(t).copied().unwrap_or(0.0)
    }
    fn set(&mut self, t: &str, v: f64) {
        self.0.insert(t.to_string(), v);
    }
    fn add(&mut self, t: &str, v: f64) {
        let x = self.get(t) + v;
        self.set(t, x);
    }
}

/// Python `champ_weights(p)` (930).
pub fn champ_weights(p: &Profile) -> Weights {
    let mut w = Weights::default();
    for (t, _) in TAG_VI {
        w.set(t, 0.0);
    }
    let sc = &p.scaling;
    let (onhit, auto) = (sc.contains("onhit"), sc.contains("auto"));
    let dmg = p.dmg.as_str();
    let upd = |w: &mut Weights, kv: &[(&str, f64)]| kv.iter().for_each(|(k, v)| w.set(k, *v));
    match dmg {
        "AP" => upd(&mut w, &[("ap", 3.0), ("ad", -3.0), ("adaptive", 1.5), ("ah", 2.0), ("ability", 1.5), ("pen", 1.0), ("burn", 1.0),
            ("crit", -2.5), ("auto", -0.5), ("onhit", -1.0), ("ult", 0.5)]),
        "AD" => upd(&mut w, &[("ad", 3.0), ("ap", -3.0), ("adaptive", 1.5), ("pen", 1.5), ("ah", 1.0), ("ability", 0.5), ("crit", 0.5), ("ult", 0.3)]),
        "hybrid" => upd(&mut w, &[("ap", 1.5), ("ad", 1.5), ("adaptive", 2.5), ("ah", 1.0), ("ability", 0.5), ("pen", 1.0)]),
        _ => upd(&mut w, &[("tank", 3.0), ("cc", 1.5), ("healshield", 1.0), ("heal_self", 1.0), ("ap", -0.5), ("ad", -1.0), ("crit", -2.5),
            ("adaptive", 0.5), ("ah", 1.5), ("ult", 1.0), ("burn", 0.5), ("ability", 0.5)]),
    }
    if auto {
        w.add("as", 2.0);
        w.add("auto", 1.5);
        w.add("range", if p.ranged { 1.5 } else { 0.5 });
        if dmg == "AD" || dmg == "hybrid" {
            w.add("crit", 1.5);
        }
    } else {
        w.add("as", -(if dmg == "AP" { 1.5 } else { 0.5 }));
        w.add("range", -0.5);
    }
    if onhit {
        w.set("onhit", w.get("onhit").max(0.0) + 2.5);
        w.set("as", w.get("as").max(1.0) + 1.0);
    }
    if sc.contains("ability") {
        w.add("ah", 0.5);
        w.add("ability", 0.5);
    }
    if sc.contains("healshield") || p.role == "support" {
        w.add("healshield", 2.5);
        w.add("ally", 2.5);
    } else if p.traits.contains("ally_support") {
        w.add("healshield", 0.5);
        w.add("ally", 0.3);
    } else {
        w.add("ally", -0.5);
    }
    let role_add: &[(&str, f64)] = match p.role.as_str() {
        "marksman" => &[("range", 1.0), ("as", 0.5), ("pen", 0.3)],
        "assassin" => &[("snowball", 1.5), ("mobility", 1.0), ("pen", 1.5), ("true", 1.0)],
        "mage" => &[("ah", 0.5), ("poke", 1.0), ("burn", 0.5)],
        "fighter" => &[("heal_self", 1.5), ("tank", 1.0), ("mobility", 0.5)],
        "tank" => &[("mobility", 0.5)],
        "support" => &[("ah", 0.5), ("cc", 0.5), ("mobility", 0.5)],
        _ => &[],
    };
    for (t, v) in role_add {
        w.add(t, *v);
    }
    if !p.ranged {
        w.add("tank", 0.5);
        w.add("heal_self", 0.5);
    }
    if p.traits.contains("poke") {
        w.add("poke", 1.5);
    }
    if p.traits.contains("stacking") {
        w.add("stacking", 0.5);
    }
    if p.traits.contains("mana") {
        w.add("mana", 0.5);
    } else {
        w.add("mana", -1.0);
    }
    if p.traits.contains("pets") {
        w.add("pets", 2.0);
    }
    for t in ["snowball", "economy", "cc", "mobility", "true"] {
        w.add(t, 0.3);
    }
    w.set("lessdmg", if dmg == "tank" { -0.5 } else { -2.5 });
    w
}

/// Python `score_card(...)` result dict.
#[derive(Debug, Clone)]
pub struct CardScore {
    pub aug: Augment,
    pub score: f64,
    pub fit: f64,
    pub syn: f64,
    pub red: f64,
    pub tier: f64,
    pub pros: Vec<String>,
    pub cons: Vec<String>,
    /// Screen position label ("thẻ trái", ...), set by [`advise`].
    pub pos: String,
}

fn desc_tuple(a: &(f64, String), b: &(f64, String)) -> Ordering {
    b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal).then_with(|| b.1.cmp(&a.1))
}

/// Python `score_card(aug, prof, picks, db, level)` (999).
pub fn score_card(aug: &Augment, prof: &Profile, picks: &[Augment], db: Option<&AugmentDb>, level: i64) -> CardScore {
    let w = champ_weights(prof);
    let tags = &aug.tags;
    let mut contrib: Vec<(f64, String)> = tags.iter().map(|t| (w.get(t), t.clone())).collect();
    contrib.sort_by(desc_tuple);
    let pos: Vec<&(f64, String)> = contrib.iter().filter(|c| c.0 > 0.0).collect();
    let neg: Vec<&(f64, String)> = contrib.iter().filter(|c| c.0 < 0.0).collect();
    let mut fit = pos.iter().take(3).fold(0.0, |s, c| s + c.0)
        + 0.3 * pos.iter().skip(3).fold(0.0, |s, c| s + c.0)
        + neg.iter().fold(0.0, |s, c| s + c.0);
    let mut reasons_pos: Vec<(f64, String)> = pos.iter().take(2).map(|(v, t)| (*v, tag_vi(t))).collect();
    let mut reasons_neg: Vec<(f64, String)> = neg.iter().take(1).map(|(v, t)| (*v, format!("{} không hợp tướng", tag_vi(t)))).collect();
    // requirements
    for r in &aug.reqs {
        let tr = req_trait(r);
        if !prof.traits.contains(tr) && !(tr == "ally_support" && prof.role == "support") {
            fit -= 4.0;
            reasons_neg.push((-4.0, format!("cần {} mà tướng không có", req_vi(tr))));
        } else {
            fit += 1.0;
            reasons_pos.push((1.0, format!("tướng có {}", req_vi(tr))));
        }
    }
    // synergy with earlier picks
    let (mut syn, mut syn_why) = (0.0_f64, String::new());
    for p in picks {
        let has = |t: &str| p.tags.contains(t) || p.reqs.contains(t);
        let mut s = 0.0;
        for ((a, b), v) in COMBOS {
            if (tags.contains(*a) && has(b)) || (tags.contains(*b) && has(a) && a != b) {
                s += v;
            }
        }
        let s = f64::min(s, 3.0);
        if s > syn {
            syn_why = format!("hợp combo với {}", p.name_en);
        }
        syn += s;
    }
    let syn = f64::min(syn, 5.0);
    if syn > 0.0 {
        reasons_pos.push((syn, syn_why));
    }
    // redundancy / anti-synergy
    let mut red = 0.0;
    for (t, v) in DIMINISHING {
        if tags.contains(*t) && picks.iter().any(|p| p.tags.contains(*t)) {
            red += v;
        }
    }
    let ap_picks = picks.iter().filter(|p| p.tags.contains("ap")).count();
    let ad_picks = picks.iter().filter(|p| p.tags.contains("ad") || p.tags.contains("crit")).count();
    if prof.dmg == "hybrid" {
        if tags.contains("ad") && ap_picks > ad_picks {
            red += 1.5;
        }
        if tags.contains("ap") && ad_picks > ap_picks {
            red += 1.5;
        }
    }
    if red != 0.0 {
        reasons_neg.push((-red, "trùng loại với lõi đã chọn".into()));
    }
    // timing: stacking/quests are worth more early, less at the last pick
    let mut timing = 0.0;
    if tags.contains("stacking") && level != 0 {
        timing = if level <= 3 { 1.0 } else if level >= 15 { -1.0 } else { 0.0 };
    }
    let (tier, tier_why) = db.map(|d| d.tier_bonus(aug, &prof.id)).unwrap_or((0.0, String::new()));
    if !tier_why.is_empty() {
        if tier >= 0.0 {
            reasons_pos.push((tier.abs(), tier_why));
        } else {
            reasons_neg.push((tier, tier_why));
        }
    }
    let total = fit + syn - red + timing + tier;
    reasons_pos.sort_by(desc_tuple);
    reasons_neg.sort_by(|a, b| desc_tuple(b, a));
    CardScore {
        aug: aug.clone(),
        score: py_round(total, 1),
        fit: py_round(fit, 1),
        syn: py_round(syn, 1),
        red: py_round(red, 1),
        tier: py_round(tier, 1),
        pros: reasons_pos.into_iter().take(2).map(|r| r.1).collect(),
        cons: reasons_neg.into_iter().take(1).map(|r| r.1).collect(),
        pos: String::new(),
    }
}

/// Python `combo_hint(prof, picks)` (1060).
pub fn combo_hint(prof: &Profile, picks: &[Augment]) -> String {
    let w = champ_weights(prof);
    let mut best: Option<(f64, &str, &str)> = None;
    for (_, label, tags, prio) in ARCHETYPES {
        let s = tags.iter().take(3).fold(0.0, |s, t| s + w.get(t)) / 3.0
            + 1.5 * picks.iter().map(|p| tags.iter().take(2).filter(|t| p.tags.contains(**t)).count()).sum::<usize>() as f64;
        if best.is_none_or(|b| s > b.0) {
            best = Some((s, label, prio));
        }
    }
    let (_, label, prio) = best.unwrap_or((0.0, "", ""));
    if !picks.is_empty() {
        return format!("Đang đi hướng {label}: {prio}.");
    }
    format!("Hướng nên nhắm cho {}: {label}, {prio}.", prof.name)
}

/// Python `position_names(n)` (1073).
pub fn position_names(n: usize) -> Vec<String> {
    match n {
        1 => vec!["thẻ duy nhất".into()],
        2 => vec!["thẻ trái".into(), "thẻ phải".into()],
        3 => vec!["thẻ trái".into(), "thẻ giữa".into(), "thẻ phải".into()],
        _ => (0..n).map(|i| format!("thẻ {}", i + 1)).collect(),
    }
}

/// Python `aug_name(aug, lang)` (1078).
pub fn aug_name<'a>(aug: &'a Augment, lang: &str) -> &'a str {
    let n = match lang {
        "en" => &aug.name_en,
        "vi" => &aug.name_vi,
        _ => &aug.name_en,
    };
    if n.is_empty() { &aug.name_en } else { n }
}

/// Python `advise(offers, prof, picks, db, level, lang, first)` (1082) -> (short speech, full text).
/// `offers` = augments in screen order (left to right).
pub fn advise(offers: &[Augment], prof: &Profile, picks: &[Augment], db: Option<&AugmentDb>, level: i64, lang: &str, first: bool) -> (String, String) {
    let pos = position_names(offers.len());
    let mut ranked: Vec<CardScore> = offers
        .iter()
        .enumerate()
        .map(|(i, a)| CardScore { pos: pos[i].clone(), ..score_card(a, prof, picks, db, level) })
        .collect();
    ranked.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
    let n = ranked.len();
    let mut parts: Vec<String> = Vec::new();
    for (i, s) in ranked.iter().enumerate() {
        let nm = aug_name(&s.aug, lang);
        if i == 0 {
            let why = if s.pros.is_empty() { "ít điểm trừ nhất".to_string() } else { s.pros.join(", ") };
            parts.push(format!("{}, {nm}, hợp tướng nhất vì {why}", capitalize(&s.pos)));
        } else if (i == n - 1 && n > 2) || s.score < ranked[0].score - 3.0 {
            let why = if s.cons.is_empty() { "ít điểm cộng hơn".to_string() } else { s.cons.join(", ") };
            parts.push(format!("{}, {nm}, thấp hơn vì {why}", s.pos));
        } else {
            let why = s.pros.first().cloned().unwrap_or_else(|| "trung bình".into());
            parts.push(format!("{}, {nm}, xếp sau vì {why}", s.pos));
        }
    }
    if n > 1 && ranked[0].score - ranked[1].score < 0.6 {
        let p1 = ranked[1].pos.clone();
        parts[0].push_str(&format!("; ngang với {p1}"));
    }
    let hint = combo_hint(prof, picks);
    let has_data = db.is_some_and(|d| d.has_data());
    let note = if has_data { "" } else { " Điểm theo heuristic, không phải tỉ lệ thắng." };
    let lv = if level != 0 { format!("Lõi cấp {level}: ") } else { "Lõi: ".to_string() };
    let speech = format!("{lv}{}. {hint}{}", parts.join("; "), if first { note } else { "" });
    let mut lines = vec![format!("[{}] {} (nguồn hồ sơ: {})", chrono::Local::now().format("%H:%M:%S"), profile_vi(prof), prof.source)];
    lines.extend(prof.notes.iter().cloned());
    if !picks.is_empty() {
        lines.push(format!("Đã chọn: {}", picks.iter().map(|p| format!("{} / {}", p.name_en, p.name_vi)).collect::<Vec<_>>().join(", ")));
    }
    for s in &ranked {
        let a = &s.aug;
        let (tier, rec, per) = db.map(|d| d.real_tier(a, &prof.id)).unwrap_or((String::new(), None, false));
        let real = match rec.filter(|_| !tier.is_empty()) {
            Some(rec) => format!(
                " bậc {tier}{}, thắng {:.1}%, chọn {:.1}%, {} trận;",
                if per { "" } else { " (chung)" },
                rec.wr * 100.0,
                rec.pr.unwrap_or(0.0) * 100.0,
                rec.n
            ),
            None => String::new(),
        };
        let reqs: Vec<&str> = a.reqs.iter().map(String::as_str).collect();
        let short = short_tags_vi(a, 3);
        lines.push(format!(
            "- {}: {} / {} [{}]{real} điểm {} (hợp tướng {}, combo +{}, trùng -{}, dữ liệu {}) tag: {} cần={} | + {} | - {}",
            s.pos,
            a.name_en,
            a.name_vi,
            rarity_vi(a.rarity),
            py_float(s.score),
            py_float(s.fit),
            py_float(s.syn),
            py_float(s.red),
            py_float(s.tier),
            if short.is_empty() { "-".into() } else { short },
            if reqs.is_empty() { "-".into() } else { reqs.join(",") },
            if s.pros.is_empty() { "-".into() } else { s.pros.join("; ") },
            if s.cons.is_empty() { "-".into() } else { s.cons.join("; ") },
        ));
    }
    lines.push(hint);
    lines.push(if has_data {
        format!("Có cộng dữ liệu thật: {}.", db.map(|d| d.data_source()).unwrap_or_default())
    } else {
        "Điểm theo heuristic từ mô tả lõi và hồ sơ tướng, không phải tỉ lệ thắng.".into()
    });
    lines.push("Thông tin để tham khảo: bạn tự chọn thẻ, công cụ không bấm hộ.".into());
    lines.push(format!("Lời đọc: {speech}"));
    (speech, lines.join("\n"))
}
