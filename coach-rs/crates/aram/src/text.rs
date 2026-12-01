//! Text helpers and the fuzzy augment-name index.
//! Python: `aram_mayhem.fold` (137), `clean_desc` (171); `mayhem_store.nfc_key` (81), `fold_key` (88),
//! `jaro_winkler` (98), `edit_distance` (133), `max_edits` (147), `NameIndex` (151), `MATCH_*` (69-73).

use regex::Regex;
use std::sync::OnceLock;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// Python `MATCH_MIN` (0.86, Jaro-Winkler with diacritics, NFC case-folded).
pub const MATCH_MIN: f64 = 0.86;
/// Python `MATCH_MIN_FOLD` (0.88, accent-free layer).
pub const MATCH_MIN_FOLD: f64 = 0.88;
/// Python `MATCH_MAX_EDITS` / `MATCH_EDITS_PER_CHARS`: 2 wrong characters, +1 per 10 characters.
pub const MATCH_MAX_EDITS: usize = 2;
pub const MATCH_EDITS_PER_CHARS: usize = 10;
pub const JW_PREFIX_SCALE: f64 = 0.1;

fn strip_marks(s: &str) -> String {
    s.replace('đ', "d").replace('Đ', "D").nfkd().filter(|c| !is_combining_mark(*c)).collect()
}

fn collapse_non(s: &str, keep: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = false;
    for c in s.chars() {
        if keep(c) {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(c);
        } else {
            gap = true;
        }
    }
    out
}

/// Python `fold(s)`: lowercase, diacritics stripped (đ -> d), a-z0-9 runs joined by one space.
pub fn fold(s: &str) -> String {
    collapse_non(&strip_marks(s).to_lowercase(), |c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Python `nfc_key(s)`: NFC, case-folded, punctuation -> space, keeps Vietnamese letters with marks.
pub fn nfc_key(s: &str) -> String {
    let n: String = s.nfc().collect::<String>().to_lowercase();
    collapse_non(&n, |c| c.is_alphanumeric())
}

/// Python `fold_key(s)`: accent-free, OCR look-alikes (1 l | ! -> i, 0 -> o, 5 $ -> s, € -> c).
pub fn fold_key(s: &str) -> String {
    let base = strip_marks(s).to_lowercase();
    let mapped: String = base
        .chars()
        .map(|c| match c {
            '1' | 'l' | '|' | '!' => 'i',
            '0' => 'o',
            '5' | '$' => 's',
            '€' => 'c',
            c => c,
        })
        .collect();
    collapse_non(&mapped, |c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Python `jaro_winkler(a, b)` (98), over Unicode scalar values like Python str indexing.
pub fn jaro_winkler(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a == b {
        return if a.is_empty() { 0.0 } else { 1.0 };
    }
    let (la, lb) = (a.len(), b.len());
    if la == 0 || lb == 0 {
        return 0.0;
    }
    let win = (la.max(lb) / 2).saturating_sub(1);
    let mut ma = vec![false; la];
    let mut mb = vec![false; lb];
    let mut m = 0usize;
    for (i, ca) in a.iter().enumerate() {
        let lo = i.saturating_sub(win);
        let hi = (i + win + 1).min(lb);
        for j in lo..hi {
            if !mb[j] && b[j] == *ca {
                ma[i] = true;
                mb[j] = true;
                m += 1;
                break;
            }
        }
    }
    if m == 0 {
        return 0.0;
    }
    let (mut t, mut k) = (0usize, 0usize);
    for i in 0..la {
        if ma[i] {
            while !mb[k] {
                k += 1;
            }
            if a[i] != b[k] {
                t += 1;
            }
            k += 1;
        }
    }
    let mf = m as f64;
    let jaro = (mf / la as f64 + mf / lb as f64 + (mf - t as f64 / 2.0) / mf) / 3.0;
    let mut pre = 0usize;
    for (x, y) in a.iter().take(4).zip(b.iter().take(4)) {
        if x != y {
            break;
        }
        pre += 1;
    }
    jaro + pre as f64 * JW_PREFIX_SCALE * (1.0 - jaro)
}

/// Python `edit_distance(a, b)` (133): Levenshtein over characters.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a == b {
        return 0;
    }
    if a.is_empty() || b.is_empty() {
        return a.len() + b.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let v = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + usize::from(ca != cb));
            cur.push(v);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Python `max_edits(n)`.
pub fn max_edits(n: usize) -> usize {
    MATCH_MAX_EDITS + n / MATCH_EDITS_PER_CHARS
}

/// Python `NameIndex` (151): fuzzy lookup of augment names (vi + en). Layer 1: NFC with diacritics,
/// Jaro-Winkler >= `MATCH_MIN`; layer 2: both sides accent-free, >= `MATCH_MIN_FOLD`. A hit must also
/// be within `max_edits` character edits (an OCR error of 1-2 characters is accepted, a different
/// augment sharing a prefix is not). `P` is the payload (augment index in the DB).
#[derive(Debug, Clone, Default)]
pub struct NameIndex<P: Clone> {
    rows: Vec<(String, String, P, String)>,
}

impl<P: Clone> NameIndex<P> {
    /// entries: (display name, payload, lang)
    pub fn new(entries: impl IntoIterator<Item = (String, P, String)>) -> Self {
        let mut rows = Vec::new();
        for (name, payload, lang) in entries {
            let nk = nfc_key(&name);
            let fk = fold_key(&name);
            if !nk.is_empty() {
                rows.push((nk.replace(' ', ""), fk.replace(' ', ""), payload, lang));
            }
        }
        NameIndex { rows }
    }

    /// Python `lookup(text)` -> (payload, score 0..1, lang, layer "exact"|"nfc"|"fold"|"").
    pub fn lookup(&self, text: &str) -> (Option<P>, f64, String, &'static str) {
        let q = nfc_key(text);
        if q.is_empty() {
            return (None, 0.0, String::new(), "");
        }
        let qn = q.replace(' ', "");
        let qf = fold_key(text).replace(' ', "");
        let mut best: (Option<P>, f64, String, &'static str) = (None, 0.0, String::new(), "");
        for (nn, nf, payload, lang) in &self.rows {
            if *nn == qn {
                return (Some(payload.clone()), 1.0, lang.clone(), "exact");
            }
            if !nf.is_empty() && *nf == qf && best.1 < 1.0 {
                best = (Some(payload.clone()), 1.0, lang.clone(), "fold");
                continue;
            }
            for (layer, a, b, need) in [("nfc", &qn, nn, MATCH_MIN), ("fold", &qf, nf, MATCH_MIN_FOLD)] {
                if a.is_empty() || b.is_empty() {
                    continue;
                }
                let (na, nb) = (a.chars().count(), b.chars().count());
                if na.abs_diff(nb) > max_edits(na.max(nb)) {
                    continue;
                }
                let s = jaro_winkler(a, b);
                if s < need || s <= best.1 {
                    continue;
                }
                if edit_distance(a, b) > max_edits(na.max(nb)) {
                    continue;
                }
                best = (Some(payload.clone()), s, lang.clone(), layer);
            }
        }
        best
    }
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("static regex"))
}

/// Python `clean_desc(s)` (171): strip CommunityDragon markup.
pub fn clean_desc(s: &str) -> String {
    static R1: OnceLock<Regex> = OnceLock::new();
    static R2: OnceLock<Regex> = OnceLock::new();
    static R3: OnceLock<Regex> = OnceLock::new();
    static R4: OnceLock<Regex> = OnceLock::new();
    static R5: OnceLock<Regex> = OnceLock::new();
    static R6: OnceLock<Regex> = OnceLock::new();
    static R7: OnceLock<Regex> = OnceLock::new();
    let s = re(&R1, r"(?i)\{\{\s*Item_Keyword_OnHit\s*\}\}").replace_all(s, "On-Hit");
    let s = re(&R2, r"(?i)\{\{\s*SpellName\s*\}\}").replace_all(&s, "the chosen ability");
    let s = re(&R3, r"\{\{[^}]*\}\}").replace_all(&s, "");
    let s = re(&R4, r"(?i)<br\s*/?>").replace_all(&s, " ");
    let s = re(&R5, r"<[^>]+>").replace_all(&s, "");
    let s = re(&R6, r"%i:[^%]*%").replace_all(&s, "");
    let s = re(&R7, r"@[^@]*@").replace_all(&s, "X");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_and_keys() {
        assert_eq!(fold("Ngày Tập Chân!"), "ngay tap chan");
        assert_eq!(fold("Đòn Đánh"), "don danh");
        assert_eq!(nfc_key("QUYỀN NĂNG, Khổng-Lồ"), "quyền năng khổng lồ");
        assert_eq!(fold_key("Witchfu1 Thinkinq"), "witchfui thinkinq");
        assert!((jaro_winkler("martha", "marhta") - 0.9611).abs() < 1e-3);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }

    #[test]
    fn clean() {
        assert_eq!(clean_desc("Gain @X@ <b>AP</b>{{ Item_Keyword_OnHit }}<br>ok %i:icon%"), "Gain X APOn-Hit ok");
    }
}
