//! The part of `tip_selector.TipSelector` (tip_selector.py) the Mayhem advisor uses for its build
//! lines: explicit `mayhem_*` kinds, one line per turn, anti-repeat, pending TTL. Same algorithm and
//! constants as Python; only the four mayhem kinds + the default "tip" kind are carried, because the
//! advisor always passes an explicit kind. lc-coach owns the full selector (other worker); once it is
//! ported this module can be replaced by `lc_coach::selector::TipSelector` (no cycle: lc-coach does not
//! depend on lc-aram).

use std::collections::{HashMap, VecDeque};

pub const HISTORY_MAX: usize = 20;
pub const REPEAT_SEC: f64 = 300.0;
pub const TURN_GAP: f64 = 4.0;
pub const URGENT_SCORE: f64 = 85.0;
pub const URGENT_GAP: f64 = 1.5;
pub const SAME_CATEGORY_FACTOR: f64 = 0.7;
pub const PHASES: &[(&str, f64)] = &[("late_game", 1500.0), ("mid_game", 840.0), ("mid_laning", 480.0), ("early_laning", 0.0)];
pub const DEFAULT_KIND: &str = "tip";

/// Python `KINDS` rows used here: kind -> (category, base priority, kind repeat window, pending ttl).
pub const KINDS: &[(&str, (&str, f64, f64, f64))] = &[
    ("tip", ("macro", 50.0, 0.0, 60.0)),
    ("mayhem_item", ("mayhem", 76.0, 0.0, 40.0)),
    ("mayhem_counter", ("mayhem", 68.0, 0.0, 40.0)),
    ("mayhem_elixir", ("reset", 58.0, 0.0, 60.0)),
    ("mayhem_boots", ("reset", 50.0, 0.0, 60.0)),
];

/// Python `phase_of(t)`.
pub fn phase_of(t: f64) -> &'static str {
    PHASES.iter().find(|(_, at)| t >= *at).map(|(n, _)| *n).unwrap_or("early_laning")
}

/// Python `PHASE_WEIGHTS[phase][category]` for the categories above ("mayhem" is not listed -> 1.0).
fn phase_weight(phase: &str, cat: &str) -> f64 {
    match (phase, cat) {
        ("early_laning", "macro") => 0.8,
        ("early_laning", "reset") => 1.2,
        ("mid_laning", "macro") => 1.0,
        ("mid_laning", "reset") => 1.0,
        ("mid_game", "macro") => 1.5,
        ("mid_game", "reset") => 1.0,
        ("late_game", "macro") => 1.5,
        ("late_game", "reset") => 1.3,
        _ => 1.0,
    }
}

fn meta(kind: &str) -> (&'static str, f64, f64, f64) {
    KINDS.iter().find(|(k, _)| *k == kind).or_else(|| KINDS.iter().find(|(k, _)| *k == DEFAULT_KIND)).map(|(_, m)| *m).unwrap_or(("macro", 50.0, 0.0, 60.0))
}

#[derive(Debug, Clone)]
struct Cand {
    kind: String,
    seq: u64,
    expires: f64,
}

/// Python `class TipSelector`.
#[derive(Debug)]
pub struct TipSelector {
    history: VecDeque<(String, String, f64)>,
    pending: HashMap<String, Cand>,
    last_said: f64,
    last_category: Option<&'static str>,
    seq: u64,
}

impl Default for TipSelector {
    fn default() -> Self {
        Self::new()
    }
}

impl TipSelector {
    pub fn new() -> Self {
        TipSelector { history: VecDeque::new(), pending: HashMap::new(), last_said: -1e9, last_category: None, seq: 0 }
    }

    pub fn score(&self, kind: &str, t: f64) -> f64 {
        let (cat, base, _, _) = meta(kind);
        let mut s = base * phase_weight(phase_of(t), cat);
        if Some(cat) == self.last_category {
            s *= SAME_CATEGORY_FACTOR;
        }
        s
    }

    pub fn blocked(&self, text: &str, kind: &str, t: f64) -> bool {
        let window = meta(kind).2;
        let kind_window = if window != 0.0 { window.min(REPEAT_SEC) } else { 0.0 };
        self.history.iter().any(|(h_text, h_kind, h_t)| {
            let age = t - h_t;
            (h_text == text && age < REPEAT_SEC) || (kind_window != 0.0 && h_kind == kind && age < kind_window)
        })
    }

    pub fn offer(&mut self, text: &str, t: f64, kind: Option<&str>) {
        if text.is_empty() || self.pending.contains_key(text) {
            return;
        }
        let kind = kind.unwrap_or(DEFAULT_KIND).to_string();
        self.seq += 1;
        let expires = t + meta(&kind).3;
        self.pending.insert(text.to_string(), Cand { kind, seq: self.seq, expires });
    }

    /// Python `select(tips, t, kinds)`: add this poll's candidates, return at most one line.
    pub fn select(&mut self, tips: &[String], t: f64, kinds: &HashMap<String, String>) -> Vec<String> {
        for text in tips {
            self.offer(text, t, kinds.get(text).map(String::as_str));
        }
        let drop: Vec<String> =
            self.pending.iter().filter(|(text, c)| c.expires < t || self.blocked(text, &c.kind, t)).map(|(k, _)| k.clone()).collect();
        for k in drop {
            self.pending.remove(&k);
        }
        let Some((best_text, best)) = self
            .pending
            .iter()
            .max_by(|a, b| {
                let (sa, sb) = (self.score(&a.1.kind, t), self.score(&b.1.kind, t));
                sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal).then_with(|| b.1.seq.cmp(&a.1.seq))
            })
            .map(|(k, c)| (k.clone(), c.clone()))
        else {
            return Vec::new();
        };
        let gap = t - self.last_said;
        if gap < TURN_GAP && !(self.score(&best.kind, t) >= URGENT_SCORE && gap >= URGENT_GAP) {
            return Vec::new();
        }
        self.pending.remove(&best_text);
        if self.history.len() == HISTORY_MAX {
            self.history.pop_front();
        }
        self.history.push_back((best_text.clone(), best.kind.clone(), t));
        self.last_said = t;
        self.last_category = Some(meta(&best.kind).0);
        vec![best_text]
    }
}
