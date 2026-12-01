//! A coaching line. Python had three parallel representations that this struct unifies:
//! 1. the plain `str` returned by `Coach.step` / `MayhemAdvisor.step`;
//! 2. `_tip_meta(text) -> (priority, category)` (lol_coach.py line 214) used for TTS queueing;
//! 3. the overlay JSON `{"type":"tip","text","category","priority","say","tts_category","parts"}`
//!    (overlay_engine.py `tip`, lines 52-64), where `parts` comes from `tip_spans.parts`.
//!
//! `text` is exactly what TTS speaks (Vietnamese only) and what golden tests compare.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tip {
    /// Spoken + displayed text. Never altered by display highlighting.
    pub text: String,
    /// Overlay colour group + TTS one-per-category rule.
    pub category: Category,
    pub priority: Priority,
    /// Speak it (false = display only, e.g. "=== Kết thúc trận ===").
    #[serde(default = "yes")]
    pub say: bool,
    /// Selector kind (tip_selector.KINDS key: "death", "objective_timer", ...). `None` = classify
    /// from text (Python `tip_selector.classify`). Not sent to the UI.
    #[serde(skip)]
    pub kind: Option<String>,
    /// Display-only highlight spans (Python `tip_spans.parts`); empty = plain text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<Span>,
    /// Seconds after which the line is stale (the UI drops it). `None` = the TTS queue TTL of its
    /// priority. Wave 3: [`Category::default_ttl`] gives champ-select (`Pick`) lines 15 s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<f64>,
}

fn yes() -> bool {
    true
}

impl Tip {
    /// Low-priority general line, spoken.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            category: Category::General,
            priority: Priority::Low,
            say: true,
            kind: None,
            spans: Vec::new(),
            ttl: None,
        }
    }

    pub fn with(text: impl Into<String>, category: Category, priority: Priority) -> Self {
        Self { ttl: category.default_ttl(), category, priority, ..Self::new(text) }
    }

    /// Display-only line (not spoken).
    pub fn silent(text: impl Into<String>, category: Category) -> Self {
        Self { say: false, category, ..Self::new(text) }
    }

    pub fn kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Low,
    High,
}

impl Priority {
    /// TTS queue TTL seconds (Python `tts_engine.DEFAULT_TTL`, line 35; overlay-rs tts.rs TTL_*).
    pub fn ttl_secs(self) -> f64 {
        match self {
            Priority::High => 12.0,
            Priority::Low => 6.0,
        }
    }
}

/// Overlay/TTS category. Strings match the Python `category` values on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    General,
    /// `_tip_meta` "objective_timer" (dragon/baron/herald countdowns).
    ObjectiveTimer,
    /// `_tip_meta` "jungle" (enemy jungler / gank lines).
    Jungle,
    /// ARAM Mayhem augment advice.
    Mayhem,
    /// Champion-select pick/ban advice (draft_coach / champ_select_tip).
    Pick,
    /// Engine/system messages ("Engine sẵn sàng", OCR status, reset).
    System,
    #[serde(untagged)]
    Other(String),
}

impl Category {
    /// Wire name (`"general"`, `"objective_timer"`, ...; `Other` keeps its string).
    pub fn as_str(&self) -> &str {
        match self {
            Category::General => "general",
            Category::ObjectiveTimer => "objective_timer",
            Category::Jungle => "jungle",
            Category::Mayhem => "mayhem",
            Category::Pick => "pick",
            Category::System => "system",
            Category::Other(s) => s,
        }
    }

    /// Staleness TTL by category: champ-select advice is stale after [`PICK_TTL_SECS`] (the pick
    /// timer moves on); everything else uses the TTS queue TTL of its priority (`None`).
    pub fn default_ttl(&self) -> Option<f64> {
        match self {
            Category::Pick => Some(PICK_TTL_SECS),
            _ => None,
        }
    }
}

/// TTL of champion-select lines (proposal of the lc-draft worker).
pub const PICK_TTL_SECS: f64 = 15.0;

/// One display segment: `text` plus highlight kind (`None` = plain). Concatenating every `text`
/// gives back `Tip::text` (Python `tip_spans.parts`; overlay `{text, kind}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub text: String,
    pub kind: Option<SpanKind>,
}

/// Split `text` into display parts by `spans` (byte ranges, sorted, non-overlapping; invalid ranges ignored).
pub fn parts(text: &str, spans: &[Span]) -> Vec<Part> {
    let mut out = Vec::new();
    let mut at = 0usize;
    for s in spans {
        let ok = s.start >= at
            && s.end > s.start
            && s.end <= text.len()
            && text.is_char_boundary(s.start)
            && text.is_char_boundary(s.end);
        if !ok {
            continue;
        }
        if s.start > at {
            out.push(Part { text: text[at..s.start].to_string(), kind: None });
        }
        out.push(Part { text: text[s.start..s.end].to_string(), kind: Some(s.kind) });
        at = s.end;
    }
    if at < text.len() || out.is_empty() {
        out.push(Part { text: text[at..].to_string(), kind: None });
    }
    out
}

/// A tip as the UI receives it (`EngineEvent::Tip`): wire shape of overlay_engine.py `tip()`
/// (`{"type":"tip","text","category","priority","say","parts"}`) plus `ttl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TipOut {
    pub text: String,
    pub category: Category,
    pub priority: Priority,
    pub say: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<f64>,
    #[serde(default)]
    pub parts: Vec<Part>,
}

impl TipOut {
    pub fn from_tip(t: &Tip, spans: &[Span]) -> TipOut {
        TipOut {
            text: t.text.clone(),
            category: t.category.clone(),
            priority: t.priority,
            say: t.say,
            ttl: t.ttl,
            parts: parts(&t.text, spans),
        }
    }
}

/// One ARAM augment card for the overlay (`EngineEvent::Augments`). Wire names match overlay-tauri
/// `AugmentCardData` (camelCase, `isBestPick`; `isBest` accepted). Rates are 0..1, `None` = no data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AugmentCard {
    pub id: String,
    pub name: String,
    /// "S+" | "S" | "A" | "B".
    pub tier: String,
    pub win_rate: Option<f64>,
    pub pick_rate: Option<f64>,
    pub tag: String,
    #[serde(alias = "isBest")]
    pub is_best_pick: bool,
}

/// Highlight span over `Tip::text`, byte offsets (UTF-8) into `text`.
/// Python `tip_spans.parts` returns `[[segment, kind|None], ...]`; concatenating the segments
/// gives back `text`. Here only the highlighted ranges are stored; gaps are plain text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: SpanKind,
}

/// Python `tip_spans.KINDS` (line 31).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpanKind {
    Item,
    Champion,
    Objective,
    Spell,
}

/// Python `lol_coach._tip_meta` (lines 211-220): timers and enemy-jungler/gank lines are high
/// priority with their own category, everything else low/general. Ported verbatim (pure, tiny)
/// so the TTS contract is fixed in core; `lc-coach` sets it on every tip it emits.
pub fn tip_meta(text: &str) -> (Priority, Category) {
    const HIGH_KEYS: [&str; 11] = [
        "giây ra ", "ra Rồng", "ra Baron", "Sứ Giả", "Bọ Hư Không", "Rừng địch", "rừng địch",
        "Ưu tiên gank", "lặn trụ", "Ăn Baron", "Mất dấu",
    ];
    if text.contains("giây ra ") || text.contains("ra Rồng") || text.contains("ra Baron") {
        return (Priority::High, Category::ObjectiveTimer);
    }
    if HIGH_KEYS.iter().any(|k| text.contains(k)) {
        return (Priority::High, Category::Jungle);
    }
    (Priority::Low, Category::General)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tip_meta_matches_python() {
        assert_eq!(tip_meta("Còn 45 giây ra Rồng"), (Priority::High, Category::ObjectiveTimer));
        assert_eq!(tip_meta("Rừng địch vừa xuất hiện"), (Priority::High, Category::Jungle));
        assert_eq!(tip_meta("Farm đều tay"), (Priority::Low, Category::General));
    }

    #[test]
    fn parts_rebuild_text() {
        let text = "Mua Giáp Gai trước Rồng";
        let rong = text.find("Rồng").unwrap();
        let sp = [Span { start: 4, end: 13, kind: SpanKind::Item }, Span { start: rong, end: text.len(), kind: SpanKind::Objective }];
        let p = parts(text, &sp);
        assert_eq!(p.iter().map(|x| x.text.as_str()).collect::<String>(), text);
        assert_eq!(p[1], Part { text: "Giáp Gai".into(), kind: Some(SpanKind::Item) });
        assert_eq!(p.last().unwrap().kind, Some(SpanKind::Objective));
        assert_eq!(parts("", &[]), vec![Part { text: String::new(), kind: None }]);
        // a range cutting a UTF-8 char is ignored, never panics
        assert_eq!(parts("Giáp", &[Span { start: 0, end: 3, kind: SpanKind::Item }]).len(), 1);
    }

    #[test]
    fn pick_ttl() {
        assert_eq!(Tip::with("x", Category::Pick, Priority::Low).ttl, Some(15.0));
        assert_eq!(Tip::with("x", Category::General, Priority::Low).ttl, None);
        assert_eq!(Category::ObjectiveTimer.as_str(), "objective_timer");
    }

    #[test]
    fn category_wire_names() {
        assert_eq!(serde_json::to_string(&Category::ObjectiveTimer).unwrap(), "\"objective_timer\"");
        let c: Category = serde_json::from_str("\"weird\"").unwrap();
        assert_eq!(c, Category::Other("weird".into()));
    }
}
