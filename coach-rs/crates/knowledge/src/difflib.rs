//! Port of the parts of Python `difflib` that `draft_search._Resolver.fuzzy` uses:
//! `SequenceMatcher(None, a, b).ratio()` (with its `real_quick_ratio` / `quick_ratio` pre-checks)
//! and `get_close_matches(word, possibilities, n=1, cutoff)`. `strsim` ratios are NOT identical
//! to difflib, hence this port. Elements are Unicode code points, like Python `str`.

use std::collections::HashMap;

struct Matcher<'a> {
    a: &'a [char],
    b: &'a [char],
    b2j: HashMap<char, Vec<usize>>,
}

impl<'a> Matcher<'a> {
    fn new(a: &'a [char], b: &'a [char]) -> Self {
        // Python `__chain_b`: no isjunk; autojunk drops "popular" elements when len(b) >= 200.
        let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
        for (i, c) in b.iter().enumerate() {
            b2j.entry(*c).or_default().push(i);
        }
        let n = b.len();
        if n >= 200 {
            let ntest = n / 100 + 1;
            b2j.retain(|_, v| v.len() <= ntest);
        }
        Matcher { a, b, b2j }
    }

    /// Python `find_longest_match(alo, ahi, blo, bhi)` (no junk; popular elements can still be
    /// absorbed by the first extension loop because `isbjunk` only tests the junk set).
    fn find_longest_match(&self, alo: usize, ahi: usize, blo: usize, bhi: usize) -> (usize, usize, usize) {
        let (a, b) = (self.a, self.b);
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0usize);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for i in alo..ahi {
            let mut newj2len: HashMap<usize, usize> = HashMap::new();
            if let Some(js) = self.b2j.get(&a[i]) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = if j > 0 { j2len.get(&(j - 1)).copied().unwrap_or(0) } else { 0 } + 1;
                    newj2len.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = newj2len;
        }
        while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi && bestj + bestsize < bhi && a[besti + bestsize] == b[bestj + bestsize] {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    }

    /// Sum of `get_matching_blocks()` sizes.
    fn matches(&self) -> usize {
        let mut queue = vec![(0usize, self.a.len(), 0usize, self.b.len())];
        let mut total = 0;
        while let Some((alo, ahi, blo, bhi)) = queue.pop() {
            let (i, j, k) = self.find_longest_match(alo, ahi, blo, bhi);
            if k > 0 {
                total += k;
                if alo < i && blo < j {
                    queue.push((alo, i, blo, j));
                }
                if i + k < ahi && j + k < bhi {
                    queue.push((i + k, ahi, j + k, bhi));
                }
            }
        }
        total
    }
}

fn calc_ratio(m: usize, len: usize) -> f64 {
    if len > 0 {
        2.0 * m as f64 / len as f64
    } else {
        1.0
    }
}

/// Python `SequenceMatcher(None, a, b).ratio()`.
pub fn ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    calc_ratio(Matcher::new(&a, &b).matches(), a.len() + b.len())
}

fn quick_ratio(a: &[char], b: &[char]) -> f64 {
    let mut full: HashMap<char, isize> = HashMap::new();
    for c in b {
        *full.entry(*c).or_default() += 1;
    }
    let mut avail: HashMap<char, isize> = HashMap::new();
    let mut matches = 0;
    for c in a {
        let n = *avail.get(c).unwrap_or_else(|| full.get(c).unwrap_or(&0));
        avail.insert(*c, n - 1);
        if n > 0 {
            matches += 1;
        }
    }
    calc_ratio(matches, a.len() + b.len())
}

/// Python `difflib.get_close_matches(word, possibilities, n=1, cutoff)`: the best match, ties
/// broken like `heapq.nlargest` on `(score, x)` (the larger string wins).
pub fn best_close_match<'p, I>(word: &str, possibilities: I, cutoff: f64) -> Option<&'p str>
where
    I: IntoIterator<Item = &'p str>,
{
    let w: Vec<char> = word.chars().collect();
    let mut best: Option<(f64, &'p str)> = None;
    for x in possibilities {
        let a: Vec<char> = x.chars().collect();
        let total = a.len() + w.len();
        // real_quick_ratio, quick_ratio, ratio (seq1 = x, seq2 = word)
        if calc_ratio(a.len().min(w.len()), total) < cutoff || quick_ratio(&a, &w) < cutoff {
            continue;
        }
        let r = calc_ratio(Matcher::new(&a, &w).matches(), total);
        if r < cutoff {
            continue;
        }
        let better = match best {
            None => true,
            Some((bs, bx)) => r > bs || (r == bs && x > bx),
        };
        if better {
            best = Some((r, x));
        }
    }
    best.map(|(_, x)| x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratios_match_python() {
        // values from Python difflib
        assert!((ratio("malphite", "malfite") - 0.8).abs() < 1e-12);
        assert!((ratio("abcd", "bcde") - 0.75).abs() < 1e-12);
        assert_eq!(ratio("", ""), 1.0);
        assert_eq!(best_close_match("malfite", ["malphite", "soraka"], 0.72), Some("malphite"));
        assert_eq!(best_close_match("zzqqxx", ["malphite", "soraka"], 0.72), None);
    }
}
