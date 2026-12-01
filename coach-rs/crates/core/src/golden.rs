//! Golden-test file format (written by `tools/record_golden.py`, read by `#[test]`s in each crate).
//!
//! Layout: `coach-rs/tests/golden/<module>/<scenario>.json`, module = "lol_coach" | "aram_mayhem" |
//! "draft_coach" | "tip_selector" | "draft_search". One file per scenario:
//!
//! ```json
//! {
//!   "format": 1,
//!   "module": "lol_coach",
//!   "scenario": "jungle_graves_full",
//!   "source": "lol_coach.py sha1=<hash of the Python file used>",
//!   "setup": { "habits": [], "...": "scenario-specific constructor args" },
//!   "ticks": [
//!     { "input": { ...snapshot or session JSON... },
//!       "command": null,
//!       "detect": ["...every candidate line, in order..."],
//!       "step":   ["...what step() spoke this tick (0 or 1 line)..."] }
//!   ],
//!   "final": { "summary": "...", "jungle_answer": "..." }
//! }
//! ```
//!
//! `detect` comes from a coach that only ever called `detect`; `step` from a SECOND fresh coach
//! that only ever called `step` (both mutate state, so one coach cannot produce both).
//! `command` (optional) is applied before `input` on both coaches (e.g. `{"cmd":"set_position","key":"2"}`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoldenFile {
    pub format: u32,
    pub module: String,
    pub scenario: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub setup: serde_json::Value,
    pub ticks: Vec<GoldenTick>,
    #[serde(default, rename = "final")]
    pub final_: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoldenTick {
    pub input: serde_json::Value,
    #[serde(default)]
    pub command: Option<serde_json::Value>,
    #[serde(default)]
    pub detect: Vec<String>,
    #[serde(default)]
    pub step: Vec<String>,
}

/// `coach-rs/tests/golden`, located from any crate's `CARGO_MANIFEST_DIR`.
pub fn golden_root(manifest_dir: &str) -> PathBuf {
    let mut p = Path::new(manifest_dir).to_path_buf();
    for _ in 0..4 {
        let cand = p.join("tests").join("golden");
        if cand.is_dir() {
            return cand;
        }
        if !p.pop() {
            break;
        }
    }
    Path::new(manifest_dir).join("../../tests/golden")
}

/// All golden files of one module, sorted by file name. Missing dir -> empty.
pub fn load_module(manifest_dir: &str, module: &str) -> Vec<(PathBuf, GoldenFile)> {
    let dir = golden_root(manifest_dir).join(module);
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&dir) else { return out };
    let mut paths: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    paths.sort();
    for p in paths {
        if let Ok(text) = std::fs::read_to_string(&p) {
            match serde_json::from_str::<GoldenFile>(&text) {
                Ok(g) => out.push((p, g)),
                Err(e) => panic!("bad golden file {}: {e}", p.display()),
            }
        }
    }
    out
}

/// Assert two line lists are equal, with a readable diff of the first mismatch.
pub fn assert_lines(ctx: &str, expected: &[String], got: &[String]) {
    if expected == got {
        return;
    }
    let n = expected.len().max(got.len());
    for i in 0..n {
        let e = expected.get(i).map(String::as_str).unwrap_or("<none>");
        let g = got.get(i).map(String::as_str).unwrap_or("<none>");
        if e != g {
            panic!("{ctx}: line {i} differs\n  python: {e}\n  rust:   {g}\n  python all: {expected:?}\n  rust all:   {got:?}");
        }
    }
}
