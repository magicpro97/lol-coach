//! Match history: habits from past games + end-of-game report. Python lol_coach.py:
//! `load_bad_habits` (725: last 10 `match_*.json` in `~/lol_coach_logs`; habits "low_kp",
//! "mid_cs_drop", "mid_death_cluster"), `save_report` (2027: writes `match_<ts>.json`
//! snapshots + `match_<ts>.txt` summary). `Coach.summarize` (1931) is `SrCoach::summary_text`.
//!
//! File format must stay compatible: Python and Rust read each other's match logs during the
//! migration. Snapshot rows have at least `t`, `cs`, `deaths`, `kills`, `assists` (Python also
//! writes `gold`, `wardScore`, `pos`, `team_kills`, kept in `extra`).

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// One per-minute snapshot row (Python `Coach.snapshots` entries, line 1091).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct MatchRow {
    pub t: f64,
    pub cs: i64,
    pub deaths: i64,
    #[serde(default)]
    pub kills: i64,
    #[serde(default)]
    pub assists: i64,
    /// Any other keys Python writes are kept as-is.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Numeric field of a snapshot row; `None` when missing (Python raises KeyError there).
fn num(row: &Value, key: &str) -> Option<f64> {
    row.get(key).and_then(Value::as_f64)
}

/// Habits found in one match file, or `None` when the file has a row Python could not read
/// (missing `t`/`cs`/`deaths`: Python crashes with KeyError, Rust skips the file).
fn habits_of(snaps: &[Value]) -> Option<BTreeSet<&'static str>> {
    let mut out = BTreeSet::new();
    let last = snaps.last()?;
    let kills = num(last, "kills").unwrap_or(0.0);
    let assists = num(last, "assists").unwrap_or(0.0);
    if num(last, "t")? >= 1200.0 && kills + assists < 8.0 {
        out.insert("low_kp");
    }
    let mut cs15 = None;
    let mut cs20 = None;
    for s in snaps {
        let t = num(s, "t")?;
        if cs15.is_none() && t >= 900.0 {
            cs15 = Some(num(s, "cs")?);
        }
        if cs20.is_none() && t >= 1200.0 {
            cs20 = Some(num(s, "cs")?);
        }
    }
    if let (Some(a), Some(b)) = (cs15, cs20) {
        if b - a < 25.0 {
            out.insert("mid_cs_drop");
        }
    }
    let (mut prev_d, mut mid_deaths) = (0.0, 0);
    for s in snaps {
        let d = num(s, "deaths")?;
        if d > prev_d {
            prev_d = d;
            let t = num(s, "t")?;
            if (720.0..=1200.0).contains(&t) {
                mid_deaths += 1;
            }
        }
    }
    if mid_deaths >= 2 {
        out.insert("mid_death_cluster");
    }
    Some(out)
}

/// Python `load_bad_habits()` (line 725): scan the last 10 `match_*.json` (sorted by name).
pub fn load_bad_habits(log_dir: &Path) -> BTreeSet<String> {
    let mut habits = BTreeSet::new();
    let Ok(rd) = std::fs::read_dir(log_dir) else { return habits };
    let mut files: Vec<(String, PathBuf)> = rd
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let lower = name.to_lowercase(); // Windows glob is case-insensitive
            (lower.starts_with("match_") && lower.ends_with(".json") && e.path().is_file()).then(|| (name, e.path()))
        })
        .collect();
    files.sort();
    let skip = files.len().saturating_sub(10);
    for (_, path) in files.into_iter().skip(skip) {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(Value::Array(snaps)) = serde_json::from_str::<Value>(&text) else { continue };
        if snaps.is_empty() {
            continue;
        }
        if let Some(h) = habits_of(&snaps) {
            habits.extend(h.into_iter().map(String::from));
        }
    }
    habits
}

/// `time.strftime("%Y%m%d_%H%M%S")` (local time) from `lc_log::ts()` ("2026-11-30T14:05:09+07:00").
fn file_stamp() -> String {
    let iso = lc_log::ts();
    iso.chars()
        .take(19)
        .filter(|c| *c != '-' && *c != ':')
        .map(|c| if c == 'T' { '_' } else { c })
        .collect()
}

/// Python `json.dumps(obj)` text: `", "` / `": "` separators and `ensure_ascii`.
fn py_dumps(v: &Value) -> String {
    fn esc(s: &str, out: &mut String) {
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{08}' => out.push_str("\\b"),
                '\u{0c}' => out.push_str("\\f"),
                c if (c as u32) < 0x20 || (c as u32) > 0x7f => {
                    let mut buf = [0u16; 2];
                    for u in c.encode_utf16(&mut buf) {
                        out.push_str(&format!("\\u{:04x}", u));
                    }
                }
                c => out.push(c),
            }
        }
        out.push('"');
    }
    fn go(v: &Value, out: &mut String) {
        match v {
            Value::String(s) => esc(s, out),
            Value::Array(a) => {
                out.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    go(x, out);
                }
                out.push(']');
            }
            Value::Object(m) => {
                out.push('{');
                for (i, (k, x)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    esc(k, out);
                    out.push_str(": ");
                    go(x, out);
                }
                out.push('}');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut out = String::new();
    go(v, &mut out);
    out
}

/// Python `save_report(coach)` (line 2027): writes `match_<ts>.txt` (summary + newline, CRLF on
/// Windows like Python text mode) and `match_<ts>.json` (snapshot rows); returns the txt path.
/// `None` when there are no rows or the files cannot be written.
pub fn save_report(log_dir: &Path, rows: &[MatchRow], summary: &str) -> Option<PathBuf> {
    if rows.is_empty() {
        return None;
    }
    std::fs::create_dir_all(log_dir).ok()?;
    let ts = file_stamp();
    let txt_path = log_dir.join(format!("match_{ts}.txt"));
    let mut text = format!("{summary}\n");
    if cfg!(windows) {
        text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    std::fs::write(&txt_path, text).ok()?;
    let json = py_dumps(&serde_json::to_value(rows).ok()?);
    std::fs::write(log_dir.join(format!("match_{ts}.json")), json).ok()?;
    Some(txt_path)
}
