//! Support-role helpers. Python lol_coach.py lines 310-437 (tables/consts) and `Coach._infer_pos`
//! (852). The `if is_support:` block of `Coach._step` (1322-1451) lives in `coach.rs` with the
//! rest of `_step`; it calls these helpers. Tests: `run_support_tests` (2551).
//!
//! Tables come from [`crate::consts`] / [`crate::tables`] (single copy).

use crate::consts::{lookup, LOCKET, SUP_BUILD, SUP_QUEST_ITEMS, SUP_SPELL_CD, SUP_VIS_TARGETS};
use lc_core::Player;
use std::collections::{BTreeMap, BTreeSet};

/// Python `SUP_SPELL_CD[key]` (line 407): Vietnamese spell name and cooldown (s, no haste).
pub fn sup_spell_cd(key: &str) -> Option<(&'static str, i64)> {
    lookup(SUP_SPELL_CD, key)
}

/// Python `sup_vis_target(t)` (line 410): vision score/min target from `SUP_VIS_TARGETS`.
/// (Python raises StopIteration for t < 0; this returns the first target instead.)
pub fn sup_vis_target(t: f64) -> f64 {
    SUP_VIS_TARGETS.iter().rev().find(|(a, _)| t >= *a).map(|(_, v)| *v).unwrap_or(SUP_VIS_TARGETS[0].1)
}

/// Python `_sup_class(champ)` (line 414): "enchanter" | "engage" | "pick" | "poke" | "".
pub fn sup_class(champ: &str) -> &'static str {
    crate::tables::sup_class_of(&crate::tables::norm_key(champ)).unwrap_or("")
}

/// Python `sup_build_text(cls)` (line 401): first items per style, names via lc_ddragon vi_VN.
pub fn sup_build_text(cls: &str) -> String {
    match lookup(SUP_BUILD, cls) {
        None => format!("món bảo vệ đồng đội như {}, sau đó tùy đội hình địch", lc_ddragon::items::item_name(LOCKET)),
        Some((first, then)) => format!("{}, sau đó {}", or_items(first), or_items(then)),
    }
}

/// Python `_or_items(ids)` (line 397): "A hoặc B" with Vietnamese item names.
pub fn or_items(ids: &[i64]) -> String {
    ids.iter().map(|&i| lc_ddragon::items::item_name(i)).collect::<Vec<_>>().join(" hoặc ")
}

/// Python `_item_counts(p)` (line 418): item id -> count; `None` when `items` is absent
/// (mocks, loading screen: item-based calls stay silent). `count` 0/missing counts as 1.
pub fn item_counts(p: &Player) -> Option<BTreeMap<i64, i64>> {
    let items = p.items.as_ref()?;
    let mut out = BTreeMap::new();
    for it in items {
        let n = if it.count == 0 { 1 } else { it.count };
        *out.entry(it.item_id).or_insert(0) += n;
    }
    Some(out)
}

/// `rawDisplayName` of every summoner-spell slot, as Python `str(slot.get("rawDisplayName", ""))`.
fn raw_spell_names(p: &Player) -> Vec<String> {
    p.summoner_spells
        .values()
        // `(slot or {}).get(...)`: a null/non-object slot has no key -> ""
        .map(|slot| match slot.get("rawDisplayName") {
            None => String::new(),
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
        })
        .collect()
}

/// Python `_spell_keys(p)` (line 430): subset of `SUP_SPELL_CD` keys ("SummonerExhaust", ...)
/// found in the locale-independent `rawDisplayName`.
pub fn spell_keys(p: &Player) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for raw in raw_spell_names(p) {
        for (k, _) in SUP_SPELL_CD {
            if raw.contains(&format!("_{k}_")) {
                keys.insert(k.to_string());
            }
        }
    }
    keys
}

/// Python `Coach._infer_pos(me)` (line 852): Smite = "JUNGLE", a support quest item =
/// "UTILITY", otherwise "" (unknown).
pub fn infer_pos(me: &Player) -> &'static str {
    let raw = raw_spell_names(me).join(" ");
    if raw.contains("SummonerSmite") {
        return "JUNGLE";
    }
    match item_counts(me) {
        Some(c) if c.keys().any(|k| SUP_QUEST_ITEMS.contains(k)) => "UTILITY",
        _ => "",
    }
}
