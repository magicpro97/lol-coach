//! Score-based tip selector. Port of `tip_selector.py` (184 lines).
//!
//! `Coach::detect` yields every candidate; the selector keeps pending candidates, scores each
//! (`KINDS` base priority x `PHASE_WEIGHTS[phase][category]`, x `SAME_CATEGORY_FACTOR` if same
//! category as the last line), releases at most ONE line per turn (`TURN_GAP` = 4 s game time, or
//! `URGENT_GAP` = 1.5 s if score >= `URGENT_SCORE` = 85), anti-repeat over the last `HISTORY_MAX`
//! = 20 lines (`REPEAT_SEC` = 300 s for the same text; kind window per `KINDS`), pending lines
//! expire by kind TTL. Ties: earliest offered (`-seq`).
//!
//! Pure CPU, no I/O, O(pending + history) per poll.

use std::collections::{HashMap, VecDeque};

/// remembered spoken lines (Beacon PROMPT_HISTORY_MAX)
pub const HISTORY_MAX: usize = 20;
/// same text / same reminder kind not again within 5 minutes
pub const REPEAT_SEC: f64 = 300.0;
/// game seconds between two spoken lines (one TTS line ~3-4 s)
pub const TURN_GAP: f64 = 4.0;
/// a line scoring this high may cut the turn gap short...
pub const URGENT_SCORE: f64 = 85.0;
/// ...but never closer than this to the previous line
pub const URGENT_GAP: f64 = 1.5;
/// Beacon skips a category used last turn; here it only loses rank
pub const SAME_CATEGORY_FACTOR: f64 = 0.7;

/// Python `PHASES` (line 24): phase boundaries in game seconds (Beacon phases.ts), checked in order.
pub const PHASES: &[(&str, f64)] = &[("late_game", 1500.0), ("mid_game", 840.0), ("mid_laning", 480.0), ("early_laning", 0.0)];

/// Python `PHASE_WEIGHTS` (line 28): category weight per phase (0.4..1.5). Missing category = 1.0.
pub const PHASE_WEIGHTS: &[(&str, &[(&str, f64)])] = &[
    (
        "early_laning",
        &[("wave", 1.5), ("trading", 1.2), ("vision", 0.8), ("objectives", 1.0), ("macro", 0.8), ("reset", 1.2), ("map", 1.0), ("mental", 1.0), ("fight", 1.0), ("jungle", 1.2)],
    ),
    (
        "mid_laning",
        &[("wave", 1.2), ("trading", 1.0), ("vision", 1.2), ("objectives", 1.2), ("macro", 1.0), ("reset", 1.0), ("map", 1.2), ("mental", 1.0), ("fight", 1.1), ("jungle", 1.1)],
    ),
    (
        "mid_game",
        &[("wave", 0.7), ("trading", 0.7), ("vision", 1.3), ("objectives", 1.5), ("macro", 1.5), ("reset", 1.0), ("map", 1.3), ("mental", 1.0), ("fight", 1.2), ("jungle", 1.0)],
    ),
    (
        "late_game",
        &[("wave", 0.5), ("trading", 0.4), ("vision", 1.3), ("objectives", 1.5), ("macro", 1.5), ("reset", 1.3), ("map", 1.0), ("mental", 1.3), ("fight", 1.3), ("jungle", 0.8)],
    ),
];

/// One `KINDS` row: (category, base priority 0..100, kind repeat window s, pending ttl s).
/// Repeat window 0 = event-driven line with its own cooldown in Coach: only the exact text is
/// blocked. Reminders (gold, cs, vision, map...) get a kind window.
#[derive(Debug, Clone, PartialEq)]
pub struct KindMeta {
    pub category: String,
    pub base: f64,
    pub window: f64,
    pub ttl: f64,
}

impl KindMeta {
    pub fn new(category: &str, base: f64, window: f64, ttl: f64) -> Self {
        Self { category: category.to_string(), base, window, ttl }
    }
}

/// Python `KINDS` (line 41): kind -> (category, base, window, ttl).
pub const KINDS: &[(&str, (&str, f64, f64, f64))] = &[
    ("connect", ("intro", 100.0, 0.0, 30.0)),
    ("death", ("mental", 95.0, 0.0, 15.0)),
    ("teamfight", ("fight", 90.0, 20.0, 8.0)),
    ("objective_timer", ("objectives", 88.0, 0.0, 6.0)),
    ("fight_ping", ("fight", 82.0, 60.0, 8.0)),
    ("objective_taken", ("objectives", 80.0, 0.0, 15.0)),
    ("jungle_track", ("jungle", 80.0, 0.0, 12.0)),
    ("gank", ("jungle", 78.0, 0.0, 12.0)),
    ("low_hp", ("reset", 75.0, 60.0, 8.0)),
    ("level", ("trading", 72.0, 0.0, 20.0)),
    ("numbers", ("macro", 70.0, 60.0, 10.0)),
    ("enemy_item", ("trading", 70.0, 0.0, 30.0)),
    ("fed_enemy", ("trading", 65.0, 0.0, 30.0)),
    ("kda", ("mental", 60.0, 0.0, 30.0)),
    ("phase", ("macro", 60.0, 0.0, 90.0)),
    ("gold", ("reset", 55.0, 60.0, 20.0)),
    ("habit", ("mental", 55.0, 0.0, 90.0)),
    ("ask", ("intro", 55.0, 0.0, 90.0)),
    ("tip", ("macro", 50.0, 0.0, 60.0)),
    ("cs", ("wave", 45.0, 120.0, 30.0)),
    ("jungle_stale", ("jungle", 40.0, 120.0, 20.0)),
    ("vision", ("vision", 30.0, REPEAT_SEC, 30.0)),
    ("map", ("map", 25.0, 85.0, 20.0)),
    // ARAM Mayhem build advice (MayhemAdvisor passes these kinds explicitly; augment-card advice
    // itself is spoken at once, it never waits here)
    ("mayhem_item", ("mayhem", 76.0, 0.0, 40.0)),
    ("mayhem_counter", ("mayhem", 68.0, 0.0, 40.0)),
    ("mayhem_elixir", ("reset", 58.0, 0.0, 60.0)),
    ("mayhem_boots", ("reset", 50.0, 0.0, 60.0)),
];

/// Python `DEFAULT_KIND` (line 67).
pub const DEFAULT_KIND: &str = "tip";

/// Python `RULES`: text -> kind for lines Coach did not tag explicitly. First match wins.
pub const RULES: &[(&[&str], &str)] = &[
    (&["Đã kết nối"], "connect"),
    (&["Chưa rõ bạn", "Chưa rõ tướng"], "ask"),
    (&["thói quen cũ"], "habit"),
    (&["Khái niệm macro", "Mở màn", "Đầu trận", "Giữa trận", "Cuối trận", "Phút 3"], "phase"),
    (&["Dự đoán theo meta", "Cướp được bãi", "Bạn là ", "Kiểu gank", "Cửa roam", "đang có trên bản đồ", "chưa tham gia giao tranh"], "tip"),
    (&["Nguyên nhân chết", "lại chết ngay", "Chết 2 mạng", "Vừa hồi sinh", "Bình tĩnh"], "death"),
    (&["Thắng giao tranh", "Thua giao tranh"], "teamfight"),
    (&["Team đang đánh nhau"], "fight_ping"),
    (&["giây ra "], "objective_timer"),
    (&["Team mình lấy", "Địch lấy", "Team vừa ăn Baron"], "objective_taken"),
    (&["Mất dấu rừng địch", "Chưa thấy rừng địch"], "jungle_stale"),
    (&["Ưu tiên gank", "lặn trụ", "gank vừa rồi", "Có mạng rồi", "đang đẩy vào trụ", "Phục bụi"], "gank"),
    (&["đang chết", "Đồng đội chết"], "numbers"),
    (&["Rừng địch", "rừng địch"], "jungle_track"),
    (&["Máu còn"], "low_hp"),
    (&["Cấp "], "level"),
    (&["vừa xong", "món hoàn chỉnh"], "enemy_item"),
    (&["Đang 0/", "chơi an toàn"], "kda"),
    (&["mạng. Giữ vị trí"], "fed_enemy"),
    (&["vàng"], "gold"),
    (&["CS ", "lính", "farm"], "cs"),
    (&["bản đồ nhỏ", "Bấm Tab"], "map"),
    (&["tầm nhìn", "Tầm nhìn", "mắt"], "vision"),
];

/// Python `phase_of(t)`: "late_game" >= 1500 s, "mid_game" >= 840, "mid_laning" >= 480, else
/// "early_laning". (Python raises StopIteration for t < 0 or NaN; Rust returns "early_laning".)
pub fn phase_of(t: f64) -> &'static str {
    PHASES.iter().find(|(_, at)| t >= *at).map(|(n, _)| *n).unwrap_or("early_laning")
}

/// Python `classify(text)`: first `RULES` entry with a key that is a substring -> kind.
pub fn classify(text: &str) -> &'static str {
    RULES.iter().find(|(keys, _)| keys.iter().any(|k| text.contains(k))).map(|(_, kind)| *kind).unwrap_or(DEFAULT_KIND)
}

/// Python `word_count(text)`: whitespace-separated words.
pub fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

fn phase_weight(phase: &str, category: &str) -> f64 {
    PHASE_WEIGHTS
        .iter()
        .find(|(p, _)| *p == phase)
        .and_then(|(_, w)| w.iter().find(|(c, _)| *c == category))
        .map(|(_, w)| *w)
        .unwrap_or(1.0)
}

fn builtin_kind(kind: &str) -> Option<KindMeta> {
    KINDS.iter().find(|(k, _)| *k == kind).map(|(_, (c, b, w, ttl))| KindMeta::new(c, *b, *w, *ttl))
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
    repeat_sec: f64,
    turn_gap: f64,
    history_max: usize,
    /// Python `kinds=` overrides merged over `KINDS` (`dict(KINDS, **kinds)`).
    kind_overrides: HashMap<String, KindMeta>,
    /// (text, kind, t) of the last `history_max` spoken lines, oldest first.
    history: VecDeque<(String, String, f64)>,
    pending: HashMap<String, Cand>,
    last_said: f64,
    /// Category of the last spoken line (public like the Python attribute; tests set it).
    pub last_category: Option<String>,
    seq: u64,
}

impl Default for TipSelector {
    fn default() -> Self {
        Self::new()
    }
}

impl TipSelector {
    /// Python `TipSelector()` with the module defaults.
    pub fn new() -> Self {
        Self::with_config(HISTORY_MAX, REPEAT_SEC, TURN_GAP, HashMap::new())
    }

    /// Python `TipSelector(history_max, repeat_sec, turn_gap, kinds)`; `kinds` adds or replaces
    /// rows of `KINDS`.
    pub fn with_config(history_max: usize, repeat_sec: f64, turn_gap: f64, kinds: HashMap<String, KindMeta>) -> Self {
        Self {
            repeat_sec,
            turn_gap,
            history_max,
            kind_overrides: kinds,
            history: VecDeque::with_capacity(history_max),
            pending: HashMap::new(),
            last_said: -1e9,
            last_category: None,
            seq: 0,
        }
    }

    /// Python `_meta(kind)`: unknown kind -> the `DEFAULT_KIND` row.
    pub fn meta(&self, kind: &str) -> KindMeta {
        self.kind_overrides
            .get(kind)
            .cloned()
            .or_else(|| builtin_kind(kind))
            .or_else(|| self.kind_overrides.get(DEFAULT_KIND).cloned())
            .or_else(|| builtin_kind(DEFAULT_KIND))
            .expect("DEFAULT_KIND is in KINDS")
    }

    /// Spoken history (text, kind, t), oldest first; at most `history_max` entries.
    pub fn history(&self) -> &VecDeque<(String, String, f64)> {
        &self.history
    }

    /// Number of pending candidates (Python `len(s.pending)`).
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Python `score(kind, t)`.
    pub fn score(&self, kind: &str, t: f64) -> f64 {
        let m = self.meta(kind);
        let mut s = m.base * phase_weight(phase_of(t), &m.category);
        if self.last_category.as_deref() == Some(m.category.as_str()) {
            s *= SAME_CATEGORY_FACTOR;
        }
        s
    }

    /// Python `blocked(text, kind, t)`.
    pub fn blocked(&self, text: &str, kind: &str, t: f64) -> bool {
        let window = self.meta(kind).window;
        let kind_window = if window != 0.0 { window.min(self.repeat_sec) } else { 0.0 };
        self.history.iter().any(|(h_text, h_kind, h_t)| {
            let age = t - h_t;
            (h_text == text && age < self.repeat_sec) || (kind_window != 0.0 && h_kind == kind && age < kind_window)
        })
    }

    /// Python `offer(text, t, kind)`. Empty or `None` kind -> `classify(text)`.
    pub fn offer(&mut self, text: &str, t: f64, kind: Option<&str>) {
        if text.is_empty() || self.pending.contains_key(text) {
            return;
        }
        let kind = match kind {
            Some(k) if !k.is_empty() => k.to_string(),
            _ => classify(text).to_string(),
        };
        self.seq += 1;
        let expires = t + self.meta(&kind).ttl;
        self.pending.insert(text.to_string(), Cand { kind, seq: self.seq, expires });
    }

    /// Python `select(tips, t, kinds)`: add this poll's candidates, return at most one line to
    /// speak now. `kinds` = explicit kind per text (Python `Coach.kinds`, set by `Coach._tag`).
    pub fn select(&mut self, tips: &[String], t: f64, kinds: &HashMap<String, String>) -> Vec<String> {
        for text in tips {
            self.offer(text, t, kinds.get(text).map(String::as_str));
        }
        // expire stale lines and drop ones the repeat rules forbid
        let drop: Vec<String> =
            self.pending.iter().filter(|(text, c)| c.expires < t || self.blocked(text, &c.kind, t)).map(|(text, _)| text.clone()).collect();
        for text in drop {
            self.pending.remove(&text);
        }
        // max by (score, -seq): highest score, earliest offered on ties
        let mut best: Option<(&String, &Cand, f64)> = None;
        for (text, c) in &self.pending {
            let s = self.score(&c.kind, t);
            let better = match best {
                None => true,
                Some((_, bc, bs)) => s > bs || (s == bs && c.seq < bc.seq),
            };
            if better {
                best = Some((text, c, s));
            }
        }
        let Some((text, cand, best_score)) = best else { return Vec::new() };
        let gap = t - self.last_said;
        if gap < self.turn_gap && !(best_score >= URGENT_SCORE && gap >= URGENT_GAP) {
            return Vec::new();
        }
        let (text, kind) = (text.clone(), cand.kind.clone());
        self.pending.remove(&text);
        if self.history.len() >= self.history_max {
            self.history.pop_front();
        }
        if self.history_max > 0 {
            self.history.push_back((text.clone(), kind.clone(), t));
        }
        self.last_said = t;
        self.last_category = Some(self.meta(&kind).category);
        vec![text]
    }
}
