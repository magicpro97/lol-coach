//! Queries. Python `draft_search.py` lines 1009-1450: `_Store.lexical` (1025), `_Store.vector`
//! (1082), `resolve_champion` (1168), `_parse_query` (1175), `search` (1208), `_counter_rules`
//! (1259), `_mech_snippet` (1289), `counters_for` (1302), `explain` (1389), `stats` (1432).
//! Output strings are Vietnamese and compared by golden tests.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::index::{h, hash_feats};
use crate::text::{as_role, compact, fold, is_stop, mech_res, mech_vi, role_vi, tag_vi, tokens, SYNONYMS};
use crate::{meta_get, query_vec, Bm25, Champion, Kb, Resolver, VecIndex};

/// Python `search(...)` result row: `{champion, name, kind, text, score, source, role, vs, patch}`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SearchHit {
    pub champion: String,
    pub name: String,
    pub kind: String,
    pub text: String,
    pub score: f64,
    pub source: String,
    pub role: Option<String>,
    pub vs: Option<String>,
    pub patch: Option<String>,
}

/// Python `counters_for(...)` result row:
/// `{champion, name, score, reasons, evidence, sources, explicit, enemy_tips}`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CounterHit {
    pub champion: String,
    pub name: String,
    pub score: f64,
    pub reasons: Vec<String>,
    pub evidence: Vec<String>,
    pub sources: Vec<String>,
    pub explicit: bool,
    /// The enemy's first two Data Dragon enemy tips (same on every row).
    pub enemy_tips: Vec<String>,
}

fn round_to(x: f64, places: i32) -> f64 {
    let m = 10f64.powi(places);
    (x * m).round() / m
}

/// Sort `(id, score)` by score desc (ties: smaller id first) and keep `limit`.
fn top(mut v: Vec<(i64, f64)>, limit: usize) -> Vec<(i64, f64)> {
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    v.truncate(limit);
    v
}

impl Kb {
    /// Python `_Store.bm25_index` (line 1010).
    fn bm25_index(&self) -> &Bm25 {
        self.bm25.get_or_init(|| {
            let mut post: HashMap<String, Vec<(i64, f64)>> = HashMap::new();
            let mut lens = HashMap::new();
            let conn = self.conn();
            let rows: Vec<(i64, String)> = query_vec(&conn, "SELECT id, fold FROM docs", [], |r| {
                Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default()))
            })
            .unwrap_or_default();
            for (did, f) in rows {
                let toks = tokens(&f);
                lens.insert(did, toks.len() as f64);
                let mut tf: Vec<(String, f64)> = Vec::new();
                let mut pos: HashMap<String, usize> = HashMap::new();
                let grams = toks.iter().cloned().chain(toks.windows(2).map(|w| format!("{}_{}", w[0], w[1])));
                for t in grams {
                    match pos.get(&t) {
                        Some(&i) => tf[i].1 += 1.0,
                        None => {
                            pos.insert(t.clone(), tf.len());
                            tf.push((t, 1.0));
                        }
                    }
                }
                for (t, c) in tf {
                    post.entry(t).or_default().push((did, c));
                }
            }
            let avg = if lens.is_empty() { 1.0 } else { lens.values().sum::<f64>() / lens.len() as f64 };
            Bm25 { post, lens, avg }
        })
    }

    /// Python `_Store.lexical(terms, phrases, raw_terms, limit=80)` (line 1025): doc id -> score.
    pub(crate) fn lexical(&self, terms: &[String], phrases: &[String], raw_terms: &[String], limit: usize) -> HashMap<i64, f64> {
        if terms.is_empty() && phrases.is_empty() {
            return HashMap::new();
        }
        if self.fts {
            let parts: Vec<String> = phrases.iter().chain(terms.iter()).map(|p| format!("\"{p}\"")).collect();
            let mut q = format!("fold : ({})", parts.join(" OR "));
            if !raw_terms.is_empty() {
                let raw: Vec<String> = raw_terms.iter().map(|t| format!("\"{}\"", t.replace('"', ""))).collect();
                q = format!("({q}) OR (raw : ({}))", raw.join(" OR "));
            }
            let conn = self.conn();
            let r: rusqlite::Result<Vec<(i64, f64)>> = query_vec(
                &conn,
                "SELECT rowid, bm25(docs_fts, 1.0, 0.6) FROM docs_fts WHERE docs_fts MATCH ? ORDER BY 2 LIMIT ?",
                rusqlite::params![q, limit as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            );
            if let Ok(rows) = r {
                return rows.into_iter().map(|(id, s)| (id, -s)).collect();
            }
        }
        let bm = self.bm25_index();
        let n = if bm.lens.is_empty() { 1.0 } else { bm.lens.len() as f64 };
        let (k1, b) = (1.2, 0.75);
        let mut scores: HashMap<i64, f64> = HashMap::new();
        let bigrams = phrases.iter().filter(|p| p.matches(' ').count() == 1).map(|p| p.replace(' ', "_"));
        for t in terms.iter().cloned().chain(bigrams) {
            let Some(pl) = bm.post.get(&t) else { continue };
            if pl.is_empty() {
                continue;
            }
            let df = pl.len() as f64;
            let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
            for (did, tf) in pl {
                let len = bm.lens.get(did).copied().unwrap_or(0.0);
                *scores.entry(*did).or_default() += idf * tf * (k1 + 1.0) / (tf + k1 * (1.0 - b + b * len / bm.avg));
            }
        }
        top(scores.into_iter().collect(), limit).into_iter().collect()
    }

    /// Python `_Store.vec_index` (line 1053). `None` when the backend is not "hash" (Python's
    /// dense "st"/custom embedders are not ported: their vectors are ignored).
    fn vec_index(&self) -> Option<&VecIndex> {
        self.vec
            .get_or_init(|| {
                if self.backend != "hash" {
                    return None;
                }
                let conn = self.conn();
                let idf: HashMap<u32, f64> = query_vec(&conn, "SELECT h, idf FROM vec_idf", [], |r| {
                    Ok((r.get::<_, i64>(0)? as u32, r.get::<_, f64>(1)?))
                })
                .unwrap_or_default()
                .into_iter()
                .collect();
                let rows: Vec<(i64, Vec<u8>)> =
                    query_vec(&conn, "SELECT doc_id, data FROM vectors", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or_default();
                let mut post: HashMap<u32, Vec<(i64, f32)>> = HashMap::new();
                for (did, blob) in rows {
                    let n = blob.len() / 8;
                    for i in 0..n {
                        let ix = u32::from_le_bytes(blob[4 * i..4 * i + 4].try_into().expect("4 bytes"));
                        let o = 4 * n + 4 * i;
                        let v = f32::from_le_bytes(blob[o..o + 4].try_into().expect("4 bytes"));
                        post.entry(ix).or_default().push((did, v));
                    }
                }
                Some(VecIndex { post, idf })
            })
            .as_ref()
    }

    /// Python `_Store.vector(qfold, limit=80)` (line 1082): cosine over hashed n-grams,
    /// `(doc id, score)` best first.
    pub fn vector(&self, qfold: &str, limit: usize) -> Vec<(i64, f64)> {
        let Some(vi) = self.vec_index() else { return Vec::new() };
        let mut q: HashMap<u32, f64> = HashMap::new();
        for (k, tf) in hash_feats(qfold) {
            let hh = h(&k);
            if let Some(idf) = vi.idf.get(&hh) {
                *q.entry(hh).or_default() += (1.0 + (tf as f64).ln()) * idf;
            }
        }
        let norm = q.values().map(|v| v * v).sum::<f64>().sqrt();
        let norm = if norm == 0.0 { 1.0 } else { norm };
        let mut acc: HashMap<i64, f64> = HashMap::new();
        for (hh, w) in &q {
            if let Some(p) = vi.post.get(hh) {
                let wn = w / norm;
                for (did, v) in p {
                    *acc.entry(*did).or_default() += *v as f64 * wn;
                }
            }
        }
        top(acc.into_iter().collect(), limit)
    }
}

/// Python `resolve_champion(text)` (line 1168): exact alias, then fuzzy (cutoff 0.72, difflib
/// ratio ported in `difflib.rs`).
pub fn resolve_champion(kb: &Kb, text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    kb.res.fuzzy(text, 0.72)
}

struct Parsed {
    qf: String,
    terms: Vec<String>,
    phrases: Vec<String>,
    raw_terms: Vec<String>,
    mentioned: BTreeSet<String>,
}

fn synonym_res() -> &'static [(Regex, &'static [&'static str])] {
    static R: OnceLock<Vec<(Regex, &'static [&'static str])>> = OnceLock::new();
    R.get_or_init(|| {
        SYNONYMS
            .iter()
            .map(|(k, v)| (Regex::new(&format!(r"\b{}\b", regex::escape(k))).expect("synonym regex"), *v))
            .collect()
    })
}

/// Python `_parse_query(query, res)` (line 1175).
fn parse_query(query: &str, res: &Resolver) -> Parsed {
    static WORD: OnceLock<Regex> = OnceLock::new();
    let qf = fold(query);
    let toks = tokens(&qf);
    let mut mentioned = BTreeSet::new();
    let mut used: HashSet<usize> = HashSet::new();
    for n in [3usize, 2, 1] {
        if toks.len() < n {
            continue;
        }
        for i in 0..=toks.len() - n {
            if (i..i + n).any(|j| used.contains(&j)) {
                continue;
            }
            let w = toks[i..i + n].join(" ");
            let mut c = res.exact(&w);
            if c.is_none() && n == 1 && w.chars().count() >= 5 && !is_stop(&w) {
                c = res.fuzzy(&w, 0.8);
            }
            if let Some(c) = c {
                mentioned.insert(c);
                used.extend(i..i + n);
            }
        }
    }
    let rest: Vec<&String> = toks.iter().enumerate().filter(|(j, _)| !used.contains(j)).map(|(_, t)| t).collect();
    let content: Vec<String> = rest.iter().filter(|t| !is_stop(t)).map(|t| t.to_string()).collect();
    let phrases: Vec<String> = rest
        .windows(2)
        .filter(|w| !is_stop(w[0]) || !is_stop(w[1]))
        .map(|w| format!("{} {}", w[0], w[1]))
        .collect();
    let joined = rest.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ");
    let mut expansions: Vec<String> = Vec::new();
    for (re, v) in synonym_res() {
        if re.is_match(&joined) {
            expansions.extend(v.iter().map(|s| s.to_string()));
        }
    }
    let mut terms: Vec<String> = Vec::new();
    for t in content.into_iter().chain(expansions).chain(mentioned.iter().map(|c| compact(c))) {
        if !terms.contains(&t) {
            terms.push(t);
        }
    }
    let word = WORD.get_or_init(|| Regex::new(r"\w+").expect("regex"));
    let lower = query.to_lowercase();
    let raw_terms: Vec<String> =
        word.find_iter(&lower).map(|m| m.as_str().to_string()).filter(|w| fold(w) != *w).collect();
    Parsed { qf, terms, phrases, raw_terms, mentioned }
}

/// Python `search(query, k=5, role=None, kinds=None, vectors=True)` (line 1208): hybrid
/// lexical + vector ranking, champion-name-only queries return that champion's best docs.
/// `kinds` empty = all kinds.
pub fn search(kb: &Kb, query: &str, k: usize, role: Option<&str>, kinds: &[&str], vectors: bool) -> Vec<SearchHit> {
    let role = role.and_then(as_role);
    let p = parse_query(query, &kb.res);
    let lex = kb.lexical(&p.terms, &p.phrases, &p.raw_terms, 80);
    let vec: HashMap<i64, f64> =
        if vectors && kb.backend != "off" { kb.vector(&p.qf, 80).into_iter().collect() } else { HashMap::new() };
    let mx = lex.values().cloned().fold(0.0f64, f64::max);
    let vmx = vec.values().cloned().fold(0.0f64, f64::max);
    let mut cand: BTreeSet<i64> = lex.keys().chain(vec.keys()).copied().collect();
    let mentioned_c: HashSet<String> = p.mentioned.iter().map(|c| compact(c)).collect();
    if !p.mentioned.is_empty() && p.terms.iter().all(|t| mentioned_c.contains(t)) {
        // query is just a champion name: return that champion's best docs
        for c in &p.mentioned {
            cand.extend(kb.by_champ.get(c).into_iter().flatten().copied());
        }
    }
    let mut out: Vec<(i64, f64)> = Vec::new();
    for did in cand {
        let Some(d) = kb.docs.get(&did) else { continue };
        if !kinds.is_empty() && !kinds.contains(&d.kind.as_str()) {
            continue;
        }
        if let Some(role) = role {
            if d.role.as_deref().is_some_and(|r| !r.is_empty() && r != role) {
                continue;
            }
            let no_role = d.role.as_deref().map(str::is_empty).unwrap_or(true);
            if no_role {
                if let Some(ch) = kb.champs.get(&d.champion) {
                    if !ch.roles.iter().any(|r| r == role) {
                        continue;
                    }
                }
            }
        }
        let l = if mx > 0.0 { lex.get(&did).copied().unwrap_or(0.0) / mx } else { 0.0 };
        let v = if vmx > 0.0 { vec.get(&did).copied().unwrap_or(0.0) / vmx } else { 0.0 };
        let mut s = if !lex.is_empty() { 0.75 * l + 0.25 * v } else { v };
        if p.mentioned.contains(&d.champion) {
            s += 0.5;
        } else if d.vs.as_ref().is_some_and(|x| p.mentioned.contains(x)) {
            s += 0.2;
        }
        s *= d.weight;
        out.push((did, s));
    }
    top(out, k)
        .into_iter()
        .map(|(did, s)| {
            let d = &kb.docs[&did];
            SearchHit {
                champion: d.champion.clone(),
                name: kb.champs.get(&d.champion).map(|c| c.name_vi.clone()).unwrap_or_else(|| d.champion.clone()),
                kind: d.kind.clone(),
                text: d.text.clone(),
                score: round_to(s, 4),
                source: d.source.clone(),
                role: d.role.clone(),
                vs: d.vs.clone(),
                patch: d.patch.clone(),
            }
        })
        .collect()
}

/// Fill a Python `%s ... %s` template.
fn fill(tmpl: &str, a: &str, b: &str) -> String {
    tmpl.replacen("%s", a, 1).replacen("%s", b, 1)
}

/// Python `_counter_rules(e, c, lane_role)` (line 1259): `(points, mechanic, reason template)`.
fn counter_rules(e: &Champion, c: &Champion, lane_role: Option<&str>) -> Vec<(f64, Option<&'static str>, &'static str)> {
    let has = |v: &[String], x: &str| v.iter().any(|y| y == x);
    let (em, cm, et, ct) = (&e.mechanics, &c.mechanics, &e.tags, &c.tags);
    let mut r = Vec::new();
    if has(em, "heal") && has(cm, "antiheal") {
        r.push((2.0, Some("antiheal"), "%s có hiệu ứng giảm hồi máu, khắc chế khả năng hồi máu của %s"));
    }
    if has(em, "heal") && (has(cm, "true_damage") || has(cm, "pct_hp")) && has(et, "Support") {
        r.push((0.6, Some("pct_hp"), "%s dồn sát thương lớn (chuẩn/% máu) nhanh hơn lượng hồi của %s"));
    }
    if has(em, "dash") && has(cm, "hard_cc") {
        r.push((1.4, Some("hard_cc"), "%s có khống chế cứng để bắt %s, vốn phụ thuộc vào lướt/nhảy"));
    }
    if e.range_type == "melee" && c.range_type == "ranged" && matches!(lane_role, Some("TOP") | Some("MIDDLE") | None) {
        r.push((1.3, None, "%s đánh xa, cấu máu được %s cận chiến ở giai đoạn đi đường"));
    }
    if (has(et, "Marksman") || has(et, "Mage") || has(et, "Support"))
        && e.info_num("defense", 5.0) <= 4.0
        && has(cm, "dash")
        && (has(ct, "Assassin") || has(ct, "Fighter") || has(cm, "hard_cc"))
    {
        r.push((1.2, Some("dash"), "%s có lướt/áp sát để bắt %s mỏng máu, ít cơ động"));
    }
    if (has(et, "Tank") || e.info_num("defense", 0.0) >= 7.0) && (has(cm, "pct_hp") || has(cm, "true_damage")) {
        r.push((
            1.4,
            Some(if has(cm, "pct_hp") { "pct_hp" } else { "true_damage" }),
            "%s gây sát thương theo % máu/sát thương chuẩn, xuyên lớp chống chịu của %s",
        ));
    }
    if has(em, "hard_cc") && has(cm, "cc_immune") {
        r.push((0.9, Some("cc_immune"), "%s có kỹ năng miễn khống chế/không thể chọn, né được khống chế của %s"));
    }
    if has(em, "stealth") && has(cm, "hard_cc") && c.range_type == "melee" {
        r.push((0.3, None, "%s có khống chế điểm-chọn để phản công khi %s lộ diện"));
    }
    if has(em, "shield") && has(cm, "true_damage") {
        r.push((0.5, Some("true_damage"), "%s có sát thương chuẩn, giảm giá trị lá chắn của %s"));
    }
    if has(et, "Assassin") && (has(ct, "Tank") || has(cm, "shield")) && has(cm, "hard_cc") {
        r.push((0.8, Some("shield"), "%s chống chịu tốt và có khống chế, khó bị %s hạ gục trong một combo"));
    }
    r
}

fn truncate_chars(t: &str, max: usize, keep: usize) -> String {
    if t.chars().count() > max {
        format!("{}...", t.chars().take(keep).collect::<String>())
    } else {
        t.to_string()
    }
}

/// Python `_mech_snippet(st, champ, mech)` (line 1289): a spell/passive line showing the mechanic.
fn mech_snippet(kb: &Kb, champ: &str, mech: Option<&str>) -> Option<String> {
    let mech = mech?;
    let (_, _, re_vi) = mech_res().iter().find(|(k, _, _)| *k == mech)?;
    kb.docs_of(champ)
        .filter(|d| d.kind == "spell" || d.kind == "passive")
        .find(|d| re_vi.is_match(&fold(&d.text)))
        .map(|d| truncate_chars(&d.text, 160, 157))
}

/// Python `counters_for(enemy_champion, role=None, k=5)` (line 1302): candidate counter picks with
/// Vietnamese reasons drawn from the docs.
pub fn counters_for(kb: &Kb, enemy: &str, role: Option<&str>, k: usize) -> Vec<CounterHit> {
    let Some(eid) = kb.res.fuzzy(enemy, 0.72) else { return Vec::new() };
    let Some(e) = kb.champs.get(&eid) else { return Vec::new() };
    let role = role.and_then(as_role);
    let ename = e.name_vi.as_str();
    let mut tiers: HashMap<&str, String> = HashMap::new();
    for d in kb.docs.values() {
        if d.kind == "meta_tier" && (role.is_none() || d.role.as_deref().map(str::is_empty).unwrap_or(true) || d.role.as_deref() == role) {
            if let Ok(v) = serde_json::from_str::<Value>(d.extra.as_deref().unwrap_or("{}")) {
                let t = match v.get("tier") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(x) => x.to_string(),
                };
                tiers.insert(d.champion.as_str(), t);
            }
        }
    }
    let mut scores: HashMap<String, f64> = HashMap::new();
    let mut reasons: HashMap<String, Vec<String>> = HashMap::new();
    let mut evidence: HashMap<String, Vec<String>> = HashMap::new();
    let mut sources: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut explicit: HashSet<String> = HashSet::new();
    // explicit data: counter notes / matchups
    for d in kb.docs.values() {
        if d.kind == "counter_note" && d.vs.as_deref() == Some(eid.as_str()) && d.champion != eid {
            if let (Some(r), Some(dr)) = (role, d.role.as_deref()) {
                if !dr.is_empty() && dr != r {
                    continue;
                }
            }
            let w = if d.sgroup == "notes" { 3.5 } else { 3.0 };
            *scores.entry(d.champion.clone()).or_default() += w;
            reasons.entry(d.champion.clone()).or_default().push(d.text.clone());
            sources.entry(d.champion.clone()).or_default().insert(d.source.clone());
            explicit.insert(d.champion.clone());
        }
    }
    type Row = (String, String, Option<String>, f64, Option<i64>, Option<String>, Option<String>);
    let rows: Vec<Row> = {
        let conn = kb.conn();
        query_vec(
            &conn,
            "SELECT champion, vs, role, winrate, games, patch, source FROM matchups WHERE champion=? OR vs=?",
            [&eid, &eid],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    r.get(2)?,
                    r.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .unwrap_or_default()
    };
    for (a, b, r, wr, games, patch, src) in rows {
        if let (Some(role), Some(r)) = (role, r.as_deref()) {
            if !r.is_empty() && r != role {
                continue;
            }
        }
        let (cand, cwr) = if a == eid { (b, 1.0 - wr) } else { (a, wr) };
        if cand == eid {
            continue;
        }
        let g = games.unwrap_or(0);
        let conf = if g != 0 { (g as f64 / 500.0).min(1.0) } else { 0.3 };
        let delta = (cwr - 0.5) * 40.0 * conf;
        *scores.entry(cand.clone()).or_default() += delta;
        let sign = if cwr >= 0.5 { "thắng" } else { "thua" };
        let cname = kb.champs.get(&cand).map(|c| c.name_vi.as_str()).unwrap_or(&cand);
        let ptxt = match patch.as_deref() {
            Some(p) if !p.is_empty() => format!(", patch {p}"),
            _ => String::new(),
        };
        reasons
            .entry(cand.clone())
            .or_default()
            .push(format!("Dữ liệu matchup: {cname} {sign} {ename} với tỉ lệ thắng {:.1}% ({g} trận{ptxt})", cwr * 100.0));
        sources.entry(cand.clone()).or_default().insert(src.unwrap_or_else(|| "None".into()));
        if delta > 0.0 {
            explicit.insert(cand);
        }
    }
    // mechanic heuristics
    for (cid, c) in &kb.champs {
        if *cid == eid {
            continue;
        }
        if let Some(role) = role {
            if !c.roles.iter().any(|r| r == role) && !explicit.contains(cid) {
                continue;
            }
        }
        let mut rules = counter_rules(e, c, role);
        rules.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        for (pts, mech, tmpl) in rules.into_iter().take(3) {
            *scores.entry(cid.clone()).or_default() += pts;
            reasons.entry(cid.clone()).or_default().push(fill(tmpl, &c.name_vi, ename));
            if let Some(snip) = mech_snippet(kb, cid, mech) {
                let ev = evidence.entry(cid.clone()).or_default();
                if !ev.contains(&snip) {
                    ev.push(snip);
                }
            }
            sources.entry(cid.clone()).or_default().insert("ddragon".into());
        }
        let t = tiers.get(cid.as_str()).map(|t| t.to_uppercase()).unwrap_or_default();
        if !t.is_empty() && scores.contains_key(cid) {
            let key = if t == "S+" { "S+" } else { t.trim_end_matches(['+', '-']) };
            let bonus = match key {
                "S+" => 1.0,
                "S" => 0.8,
                "A" => 0.4,
                "B" => 0.1,
                _ => 0.0,
            };
            if bonus != 0.0 {
                *scores.entry(cid.clone()).or_default() += bonus;
                reasons.entry(cid.clone()).or_default().push(format!("Meta hiện tại: hạng {t}"));
                sources.entry(cid.clone()).or_default().insert("meta_tiers".into());
            }
        }
    }
    // enemy weakness from its enemytips, shown on every row
    let tips: Vec<String> = kb
        .docs_of(&eid)
        .filter(|d| d.kind == "enemytip")
        .map(|d| d.text.split_once(": ").map(|(_, b)| b).unwrap_or(&d.text).to_string())
        .take(2)
        .collect();
    let mut ranked: Vec<(f64, String)> = scores.into_iter().filter(|(_, s)| *s > 0.0).map(|(c, s)| (s, c)).collect();
    ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.1.cmp(&b.1)));
    ranked
        .into_iter()
        .take(k)
        .map(|(s, cid)| CounterHit {
            name: kb.champs.get(&cid).map(|c| c.name_vi.clone()).unwrap_or_else(|| cid.clone()),
            score: round_to(s, 2),
            reasons: reasons.remove(&cid).unwrap_or_default(),
            evidence: evidence.remove(&cid).unwrap_or_default(),
            sources: sources.remove(&cid).map(|s| s.into_iter().collect()).unwrap_or_default(),
            explicit: explicit.contains(&cid),
            enemy_tips: tips.clone(),
            champion: cid,
        })
        .collect()
}

/// Python `explain(champion)` (line 1389): short Vietnamese digest, or
/// "Không tìm thấy tướng '<x>'.".
pub fn explain(kb: &Kb, champion: &str) -> String {
    let cid = kb.res.fuzzy(champion, 0.72);
    let Some(c) = cid.as_ref().and_then(|id| kb.champs.get(id)) else {
        return format!("Không tìm thấy tướng '{champion}'.");
    };
    let cid = c.id.as_str();
    let docs: Vec<&crate::Doc> = kb.docs_of(cid).collect();
    let tags = c.tags.iter().map(|t| tag_vi(t)).collect::<Vec<_>>().join(", ");
    let roles = c.roles.iter().map(|r| role_vi(r)).collect::<Vec<_>>().join(", ");
    let dmg = match c.damage_type.as_str() {
        "AP" => "sát thương phép (AP)",
        "AD" => "sát thương vật lý (AD)",
        _ => "sát thương hỗn hợp",
    };
    let mut lines = vec![
        format!("{} - {}", c.name_vi, c.title_vi)
            + &if c.name_vi == c.name_en { String::new() } else { format!(" ({})", c.name_en) },
        format!("Lớp tướng: {tags}. Vị trí thường gặp: {roles}."),
        format!(
            "{}, tầm đánh {}, {dmg}.",
            if c.range_type == "ranged" { "Đánh xa" } else { "Cận chiến" },
            c.attack_range.trunc() as i64
        ),
    ];
    if !c.mechanics.is_empty() {
        let m: Vec<&str> = c.mechanics.iter().filter_map(|m| mech_vi(m)).collect();
        lines.push(format!("Cơ chế đáng chú ý: {}.", m.join(", ")));
    }
    if let Some(u) = docs.iter().find(|d| d.kind == "spell" && d.text.contains(" - R ")) {
        let t = u.text.split_once(" - ").map(|(_, b)| b).unwrap_or(&u.text);
        lines.push(format!("Chiêu cuối: {}", truncate_chars(t, 180, 180)));
    }
    let tiers: Vec<&str> = docs.iter().filter(|d| d.kind == "meta_tier").map(|d| d.text.as_str()).take(3).collect();
    if !tiers.is_empty() {
        lines.push(format!("Meta: {}.", tiers.join("; ")));
    }
    let after = |t: &str| -> String { t.split_once(": ").map(|(_, b)| b).unwrap_or(t).to_string() };
    let et: Vec<String> = docs.iter().filter(|d| d.kind == "enemytip").map(|d| after(&d.text)).take(2).collect();
    if !et.is_empty() {
        lines.push(format!("Khi đối đầu: {}", et.join(" ")));
    }
    let notes: Vec<String> = docs.iter().filter(|d| d.kind == "note").map(|d| after(&d.text)).take(3).collect();
    if !notes.is_empty() {
        lines.push(format!("Ghi chú của ngài: {}", notes.join(" | ")));
    }
    let name_of = |id: &str| kb.champs.get(id).map(|c| c.name_vi.clone()).unwrap_or_else(|| id.to_string());
    let mut good: Vec<String> = Vec::new();
    for d in kb.docs.values().filter(|d| d.kind == "counter_note" && d.vs.as_deref() == Some(cid)) {
        good.push(name_of(&d.champion));
    }
    let mu: Vec<String> = {
        let conn = kb.conn();
        query_vec(
            &conn,
            "SELECT champion, winrate, games FROM matchups WHERE vs=? AND winrate>0.5 ORDER BY winrate DESC LIMIT 3",
            [cid],
            |r| Ok(r.get::<_, Option<String>>(0)?.unwrap_or_default()),
        )
        .unwrap_or_default()
    };
    good.extend(mu.iter().map(|m| name_of(m)));
    let mut seen = HashSet::new();
    good.retain(|g| seen.insert(g.clone()));
    if !good.is_empty() {
        lines.push(format!("Bị khắc chế bởi (dữ liệu): {}.", good.iter().take(5).cloned().collect::<Vec<_>>().join(", ")));
    } else {
        let cs = counters_for(kb, cid, None, 3);
        if !cs.is_empty() {
            lines.push(format!(
                "Gợi ý khắc chế (suy từ kỹ năng): {}.",
                cs.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    lines.join("\n")
}

/// Python `stats()` (line 1432) for the DB at `path`.
pub(crate) fn stats_at(path: &Path) -> Value {
    if !path.exists() {
        return json!({"built": false});
    }
    let Ok(c) = Connection::open(path) else { return json!({"built": false}) };
    let count = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
    let group = |sql: &str| -> serde_json::Map<String, Value> {
        query_vec(&c, sql, [], |r| Ok((r.get::<_, Option<String>>(0)?.unwrap_or_else(|| "None".into()), r.get::<_, i64>(1)?)))
            .unwrap_or_default()
            .into_iter()
            .map(|(k, v)| (k, json!(v)))
            .collect()
    };
    let kinds = group("SELECT kind, count(*) FROM docs GROUP BY kind");
    let groups = group("SELECT sgroup, count(*) FROM docs GROUP BY sgroup");
    let docs: i64 = kinds.values().filter_map(Value::as_i64).sum();
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) as f64;
    json!({
        "built": true,
        "db_path": path.display().to_string(),
        "db_mb": round_to(size / 1048576.0, 2),
        "ddragon_version": meta_get(&c, "ddragon_version"),
        "built_at": meta_get(&c, "built_at"),
        "fts5": meta_get(&c, "fts").as_deref() == Some("1"),
        "vector_backend": meta_get(&c, "vec_backend"),
        "numpy": false,
        "champions": count("SELECT count(*) FROM champions"),
        "docs": docs,
        "kinds": kinds,
        "sources": groups,
        "matchup_rows": count("SELECT count(*) FROM matchups"),
        "vectors": count("SELECT count(*) FROM vectors"),
    })
}

/// Python `stats()` (line 1432).
pub fn stats(kb: &Kb) -> Value {
    stats_at(&kb.cfg.db_path)
}
