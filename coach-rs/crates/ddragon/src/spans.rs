//! Display highlight spans. Python `tip_spans.py` (118 lines):
//! - lexicon = vi_VN item names + champion names (en, vi) + `OBJECTIVES` (line 21) +
//!   `SUMMONER_SPELLS` (line 27) + abilities of champions in the current game (`add_game`, 92);
//! - match case-sensitive, longest name first, on word boundaries (`_compile`, line 84);
//! - `parts(text)` (105) returns segments whose concatenation is exactly `text`.
//!
//! Rust contract: [`Lexicon::spans`] returns `lc_core::Span` byte ranges over `text` (the spoken
//! text is never changed). Must be cheap: called once per emitted tip, not per frame.
//!
//! The Python regex `(?<!\w)(n1|n2|...)(?!\w)` (longest first) is evaluated by hand here (the
//! `regex` crate has no look-around): at each position not preceded by a word char, the longest
//! name that matches and is not followed by a word char wins; otherwise move one char on.

use lc_core::{GameSnapshot, Span, SpanKind};
use std::collections::HashMap;

/// Python `tip_spans.OBJECTIVES` (line 21). Port verbatim.
pub const OBJECTIVES: &[&str] = &[
    "Rồng Ngàn Tuổi", "Linh Hồn Rồng", "Rồng Lửa", "Rồng Nước", "Rồng Đất", "Rồng Gió", "Rồng Công Nghệ",
    "Rồng Hóa Kỹ", "Rồng", "Baron Nashor", "Baron", "Sứ Giả Khe Nứt", "Sứ Giả", "Bọ Hư Không",
    "Nhà Chính", "nhà chính", "Nhà Lính", "nhà lính", "trụ", "Trụ", "Bùa Xanh", "Bùa Đỏ", "bùa xanh", "bùa đỏ",
    "Cua Kỳ Cục",
];
/// Python `tip_spans.SUMMONER_SPELLS` (line 27). Port verbatim.
pub const SUMMONER_SPELLS: &[&str] = &[
    "Tốc Biến", "Trừng Phạt", "Thiêu Đốt", "Hồi Máu", "Kiệt Sức", "Dịch Chuyển", "Lá Chắn", "Thanh Tẩy",
    "Tốc Hành", "Ném Tuyết", "Flash", "Smite", "Ignite", "Exhaust", "Teleport", "Cleanse", "Ghost",
];

#[derive(Debug, Default)]
pub struct Lexicon {
    /// name -> kind (Python `_lex`).
    pub names: HashMap<String, SpanKind>,
    /// champion (en or vi) -> vi ability names (Python `_champ_spells`).
    pub champ_spells: HashMap<String, Vec<String>>,
    /// first char -> names starting with it, longest (in chars) first (Python `_rx`).
    index: HashMap<char, Vec<String>>,
    /// `names.len()` when `index` was built; a mismatch means rebuild.
    indexed_len: usize,
}

/// Python `\w` (Unicode): letters, digits (incl. marks via is_alphanumeric) and underscore.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Lexicon {
    /// Python `_add(name, kind)` (line 40): strip, keep names of 3+ chars, first kind wins.
    fn add(&mut self, name: &str, kind: SpanKind) {
        let name = name.trim();
        if name.chars().count() < 3 || self.names.contains_key(name) {
            return;
        }
        self.names.insert(name.to_string(), kind);
    }

    /// Python `_load` (line 47): items + champions from on-disk caches only (no network for
    /// champions; item names go through [`crate::items::ensure_loaded`], which may fetch once at
    /// start-up exactly like Python).
    pub fn load() -> Lexicon {
        let items = crate::items::ensure_loaded();
        let champs = crate::champions::Champions::load(&lc_core::paths::draft_dir(), false);
        Self::build(Some(items), champs.as_ref())
    }

    /// [`Lexicon::load`] from given data (tests, or a caller that already loaded the tables).
    pub fn build(items: Option<&crate::items::ItemNames>, champs: Option<&crate::champions::Champions>) -> Lexicon {
        let mut lx = Lexicon::default();
        for n in OBJECTIVES {
            lx.add(n, SpanKind::Objective);
        }
        for n in SUMMONER_SPELLS {
            lx.add(n, SpanKind::Spell);
        }
        let mut item_names: Vec<&str> = items.map(|t| t.names.values().map(String::as_str).collect()).unwrap_or_default();
        item_names.extend(crate::items::FALLBACK_VI.iter().map(|(_, n)| *n));
        item_names.sort_unstable();
        item_names.dedup();
        for n in item_names {
            if n.chars().count() >= 4 {
                lx.add(n, SpanKind::Item);
            }
        }
        if let Some(champs) = champs {
            let mut keys: Vec<&String> = champs.by_id.keys().collect();
            keys.sort();
            for k in keys {
                let c = &champs.by_id[k];
                // "Sóng Âm / Vô Ảnh Cước": each half is its own name
                let spells: Vec<String> = c
                    .spells_vi
                    .iter()
                    .flat_map(|s| s.split('/'))
                    .map(str::trim)
                    .filter(|p| p.chars().count() >= 4)
                    .map(str::to_string)
                    .collect();
                for name in [c.name_vi.as_str(), c.name_en.as_str(), c.id.as_str()] {
                    if name.is_empty() {
                        continue;
                    }
                    lx.champ_spells.insert(name.to_string(), spells.clone());
                    lx.champ_spells.insert(name.to_lowercase(), spells.clone());
                    lx.add(name, SpanKind::Champion);
                }
            }
        }
        lx.rebuild();
        lx
    }

    /// Python `add_game(data)` (line 92): add this game's champions and their abilities.
    pub fn add_game(&mut self, snap: &GameSnapshot) {
        for p in &snap.all_players {
            let name = p.champion_name.as_str();
            self.add(name, SpanKind::Champion);
            let spells = self
                .champ_spells
                .get(name)
                .filter(|v| !v.is_empty())
                .or_else(|| self.champ_spells.get(&name.to_lowercase()))
                .cloned()
                .unwrap_or_default();
            for s in spells {
                self.add(&s, SpanKind::Spell);
            }
        }
        self.rebuild();
    }

    /// Python `_compile` (line 84).
    fn rebuild(&mut self) {
        let mut index: HashMap<char, Vec<String>> = HashMap::new();
        for n in self.names.keys() {
            if let Some(c) = n.chars().next() {
                index.entry(c).or_default().push(n.clone());
            }
        }
        for v in index.values_mut() {
            v.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()).then_with(|| a.cmp(b)));
        }
        self.index = index;
        self.indexed_len = self.names.len();
    }

    /// Python `parts(text)` (line 105) as spans: only the highlighted segments, as byte ranges
    /// into `text`, in order and non-overlapping.
    pub fn spans(&self, text: &str) -> Vec<Span> {
        if self.indexed_len != self.names.len() || (self.index.is_empty() && !self.names.is_empty()) {
            // `names` was edited directly: index on the fly (rare; normal path is prebuilt).
            let mut tmp = Lexicon { names: self.names.clone(), ..Default::default() };
            tmp.rebuild();
            return tmp.spans(text);
        }
        let mut out = Vec::new();
        let mut prev: Option<char> = None;
        let mut pos = 0;
        while pos < text.len() {
            let rest = &text[pos..];
            let Some(c) = rest.chars().next() else { break };
            if prev.is_none_or_not_word() {
                if let Some(cands) = self.index.get(&c) {
                    let hit = cands.iter().find(|n| {
                        rest.starts_with(n.as_str()) && !rest[n.len()..].chars().next().is_some_and(is_word)
                    });
                    if let Some(n) = hit {
                        let end = pos + n.len();
                        out.push(Span { start: pos, end, kind: self.names[n] });
                        prev = n.chars().last();
                        pos = end;
                        continue;
                    }
                }
            }
            prev = Some(c);
            pos += c.len_utf8();
        }
        out
    }
}

trait PrevChar {
    fn is_none_or_not_word(&self) -> bool;
}

impl PrevChar for Option<char> {
    fn is_none_or_not_word(&self) -> bool {
        !self.is_some_and(is_word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::champions::{ChampionData, Champions};
    use crate::items::ItemNames;

    fn lex() -> Lexicon {
        let items = ItemNames {
            version: Some("1.1.1".into()),
            names: [(3031, "Vô Cực Kiếm".to_string()), (1001, "Giày".to_string()), (3006, "Giày Cuồng Nộ".to_string())].into(),
        };
        let mut champs = Champions::default();
        champs.by_id.insert(
            "leesin".into(),
            ChampionData {
                id: "LeeSin".into(),
                name_en: "Lee Sin".into(),
                name_vi: "Lee Sin".into(),
                spells_vi: vec!["Sóng Âm / Vô Ảnh Cước".into(), "Hộ Thể".into(), "Nộ Long Cước".into()],
                ..Default::default()
            },
        );
        Lexicon::build(Some(&items), Some(&champs))
    }

    fn parts<'a>(lx: &Lexicon, text: &'a str) -> Vec<(&'a str, SpanKind)> {
        lx.spans(text).iter().map(|s| (&text[s.start..s.end], s.kind)).collect()
    }

    #[test]
    fn longest_first_word_bounded() {
        let lx = lex();
        assert_eq!(
            parts(&lx, "Mua Giày Cuồng Nộ rồi Vô Cực Kiếm, canh Rồng Ngàn Tuổi và Baron."),
            vec![
                ("Giày Cuồng Nộ", SpanKind::Item),
                ("Vô Cực Kiếm", SpanKind::Item),
                ("Rồng Ngàn Tuổi", SpanKind::Objective),
                ("Baron", SpanKind::Objective),
            ]
        );
        // "Giày" (4 chars) is an item; "trụ" inside "trục" is not a word match.
        assert_eq!(parts(&lx, "Giày, trục, trụ"), vec![("Giày", SpanKind::Item), ("trụ", SpanKind::Objective)]);
        assert_eq!(parts(&lx, "Lee Sin dùng Tốc Biến"), vec![("Lee Sin", SpanKind::Champion), ("Tốc Biến", SpanKind::Spell)]);
        assert!(lx.spans("").is_empty());
        assert!(lx.spans("không có gì").is_empty());
    }

    #[test]
    fn add_game_adds_champion_abilities() {
        let mut lx = lex();
        assert!(parts(&lx, "né Nộ Long Cước").is_empty());
        let snap = GameSnapshot::from_value(serde_json::json!({
            "allPlayers": [{"championName": "Lee Sin"}, {"championName": "Jhin"}]
        })).unwrap();
        lx.add_game(&snap);
        assert_eq!(parts(&lx, "né Nộ Long Cước"), vec![("Nộ Long Cước", SpanKind::Spell)]);
        assert_eq!(parts(&lx, "Vô Ảnh Cước"), vec![("Vô Ảnh Cước", SpanKind::Spell)]);
        assert_eq!(parts(&lx, "Jhin"), vec![("Jhin", SpanKind::Champion)]);
    }
}
