//! ARAM Mayhem build advice from the enemy team's REAL items (Live Client API) and the confirmed
//! augments. Port of `mayhem_build.py` (236 lines). Pure functions, no I/O; item names go through
//! the caller's name function (Data Dragon vi_VN via `lc_ddragon::items::item_name`).
//!
//! Rules: armor / MR stacking -> penetration for the owner's damage type; health stacking -> %-health
//! damage; enemy healing -> anti-heal (unless owned); 3+ AD (or AP) threats -> one defensive item;
//! augment "Upgrade <item>" -> that item first; 5 legendaries + boots -> sell boots unless needed;
//! level `ELIXIR_LEVEL` -> one 500-gold elixir.

use crate::profile::{ChampMap, Profile};
use crate::store::{ItemInfo, Items};
use crate::Augment;
use lc_core::{GameSnapshot, Player};
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::OnceLock;

pub const ARMOR_HEAVY: f64 = 60.0;
pub const MR_HEAVY: f64 = 50.0;
pub const HP_HEAVY: f64 = 800.0;
pub const STACKERS_NEEDED: i64 = 2;
pub const TANK_ARMOR: f64 = 120.0;
pub const THREAT_AD: f64 = 40.0;
pub const THREAT_AP: f64 = 60.0;
pub const THREATS_NEEDED: i64 = 3;
pub const HEAL_SOURCES_NEEDED: i64 = 2;
pub const FULL_BUILD: usize = 5;
pub const ELIXIR_LEVEL: i64 = 9;
pub const BUY_LIST_MAX: usize = 3;

pub const ELIXIR_IRON: i64 = 2138;
pub const ELIXIR_SORCERY: i64 = 2139;
pub const ELIXIR_WRATH: i64 = 2140;

fn pen_armor(style: &str) -> Option<&'static [i64]> {
    match style {
        "crit" => Some(&[3036]),
        "AD" => Some(&[6694, 3071]),
        "tank" => Some(&[3071]),
        _ => None,
    }
}
const PEN_MR_AP: &[i64] = &[3135, 3137];
fn pct_hp(k: &str) -> &'static [i64] {
    match k {
        "auto" => &[3153],
        "AP" => &[6653],
        _ => &[3036],
    }
}
fn antiheal(style: &str) -> &'static [i64] {
    match style {
        "AD" => &[3033, 6609],
        "crit" => &[3033],
        "AP" => &[3165, 3916],
        _ => &[3075],
    }
}
pub const ANTIHEAL_ITEMS: &[i64] = &[3033, 6609, 3123, 3165, 3916, 3075, 3076, 3011];
fn def_vs_ad(style: &str) -> &'static [i64] {
    match style {
        "tank" => &[3143, 3110],
        "AP" => &[3157],
        _ => &[6333],
    }
}
fn def_vs_ap(style: &str) -> &'static [i64] {
    match style {
        "tank" => &[4401, 2504],
        "AP" => &[3102],
        _ => &[3156, 3091],
    }
}
pub const BOOTS_VS_AD: i64 = 3047;
pub const BOOTS_VS_AP: i64 = 3111;
/// Python `HEALERS`: champions whose kit heals a lot (Data Dragon ids).
pub const HEALERS: &[&str] = &[
    "Soraka", "Yuumi", "Sona", "Nami", "Seraphine", "Milio", "Taric", "Vladimir", "Aatrox", "Swain", "Sylas", "Warwick", "DrMundo",
    "Fiddlesticks", "Briar", "Illaoi", "Olaf", "Senna", "Renata", "Maokai", "Volibear", "Nidalee", "Kayle", "Zac",
];

/// Python `item_info(items, iid)`: Mayhem may report 6-digit variants (e.g. 126697 Hubris).
pub fn item_info(items: &Items, iid: i64) -> Option<&ItemInfo> {
    let mut keys = vec![iid];
    if iid >= 100000 {
        keys.push(iid % 100000);
        keys.push(iid % 10000);
    }
    keys.into_iter().find_map(|k| items.get(&k.to_string()))
}

/// Python `player_items(p)`.
pub fn player_items(p: &Player) -> Vec<i64> {
    p.items.as_deref().unwrap_or(&[]).iter().map(|i| i.item_id).collect()
}

fn stat(items: &Items, ids: &[i64], key: &str) -> f64 {
    ids.iter().map(|&i| item_info(items, i).and_then(|x| x.stats.get(key).copied()).unwrap_or(0.0)).sum()
}

/// Python `is_legendary(info)`.
pub fn is_legendary(info: Option<&ItemInfo>) -> bool {
    let Some(info) = info else { return false };
    if info.tags.iter().any(|t| t == "Consumable" || t == "Boots" || t == "Trinket") {
        return false;
    }
    info.depth.max(1) >= 3 || (info.gold >= 2200.0 && !info.into)
}

/// Python `champ_key(p)`: Data Dragon id from rawChampionName ('game_character_displayname_LeeSin',
/// 'game_character_Seraphine_Name'), else championName without spaces/'/.
pub fn champ_key(p: &Player) -> String {
    static RAW: OnceLock<Regex> = OnceLock::new();
    let re = RAW.get_or_init(|| Regex::new(r"^game_character_(?:displayname_)?([A-Za-z0-9]+?)(?:_Name)?$").expect("regex"));
    let raw = match p.extra.get("rawChampionName") {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    if let Some(m) = re.captures(&raw).and_then(|c| c.get(1)) {
        return m.as_str().to_string();
    }
    p.champion_name.replace([' ', '\'', '.'], "")
}

/// Python `enemy_profile(...)` counts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EnemyProfile {
    pub n: usize,
    pub armor: i64,
    pub mr: i64,
    pub hp: i64,
    pub tank: i64,
    pub ad: i64,
    pub ap: i64,
    pub heal: i64,
    pub names: Vec<String>,
}

/// Python `enemy_profile(data, me, items)`: sum enemy item stats -> counts used by the rules.
pub fn enemy_profile(snap: &GameSnapshot, me: &Player, items: &Items) -> EnemyProfile {
    let team = &me.team;
    let mut prof = EnemyProfile::default();
    for p in snap.all_players.iter().filter(|p| !p.team.is_empty() && p.team != *team) {
        prof.n += 1;
        let ids = player_items(p);
        let (arm, mr, hp) = (stat(items, &ids, "FlatArmorMod"), stat(items, &ids, "FlatSpellBlockMod"), stat(items, &ids, "FlatHPPoolMod"));
        let (ad, ap) = (stat(items, &ids, "FlatPhysicalDamageMod"), stat(items, &ids, "FlatMagicDamageMod"));
        let crit = stat(items, &ids, "FlatCritChanceMod");
        prof.armor += i64::from(arm >= ARMOR_HEAVY);
        prof.tank += i64::from(arm >= TANK_ARMOR);
        prof.mr += i64::from(mr >= MR_HEAVY);
        prof.hp += i64::from(hp >= HP_HEAVY);
        prof.ad += i64::from(ad >= THREAT_AD || crit > 0.0);
        prof.ap += i64::from(ap >= THREAT_AP);
        let heal_items = ids
            .iter()
            .any(|&i| item_info(items, i).is_some_and(|x| x.tags.iter().any(|t| t == "LifeSteal" || t == "SpellVamp")));
        let key = champ_key(p);
        prof.heal += i64::from(HEALERS.contains(&key.as_str()) || heal_items);
        prof.names.push(key);
    }
    prof
}

/// Python `my_style(prof)`: AP | AD | crit | tank.
pub fn my_style(prof: &Profile) -> &'static str {
    if prof.dmg == "tank" || prof.role == "tank" {
        return "tank";
    }
    if prof.dmg == "AP" {
        return "AP";
    }
    if prof.role == "marksman" {
        return "crit";
    }
    "AD"
}

/// Python `augment_items(picks, items)`: confirmed augments named 'Upgrade <item>' -> [(item id,
/// augment name)] (ARAM-available items).
pub fn augment_items(picks: &[&Augment], items: &Items) -> Vec<(i64, String)> {
    let mut out = Vec::new();
    for a in picks {
        let en = &a.name_en;
        if !en.to_lowercase().starts_with("upgrade ") {
            continue;
        }
        let want = en.chars().skip(8).collect::<String>().trim().to_lowercase().replace('\'', "");
        let mut best: Option<&String> = None;
        for (k, v) in items {
            let nm = v.name.to_lowercase().replace('\'', "");
            if nm.is_empty() || !v.aram || k.parse::<i64>().map_or(true, |n| n >= 100000) {
                continue;
            }
            if nm == want || nm.starts_with(&format!("{want} ")) || nm.ends_with(&format!(" {want}")) || nm == format!("the {want}") {
                if best.is_none_or(|b| v.depth.max(1) > items[b].depth.max(1)) {
                    best = Some(k);
                }
            }
        }
        if let Some(b) = best {
            let name = if a.name_vi.is_empty() { en.clone() } else { a.name_vi.clone() };
            out.push((b.parse().unwrap_or(0), name));
        }
    }
    out
}

fn first_available(ids: &[i64], items: &Items, owned: &HashSet<i64>) -> Option<i64> {
    if ids.iter().any(|i| owned.contains(i)) {
        return None; // already has one of the answers
    }
    ids.iter().copied().find(|&i| item_info(items, i).is_none_or(|x| x.aram))
}

/// Python `buy_list(data, me, prof, picks, items)`: ordered [(item id, reason)], augment-required
/// items first, then counters to the enemy's real items.
pub fn buy_list(snap: &GameSnapshot, me: &Player, prof: &Profile, picks: &[&Augment], items: &Items) -> Vec<(i64, String)> {
    let mut owned: HashSet<i64> = player_items(me).into_iter().collect();
    let extra: Vec<i64> = owned.iter().filter(|&&i| i >= 100000).map(|i| i % 10000).collect();
    owned.extend(extra);
    let style = my_style(prof);
    let auto = prof.scaling.contains("auto");
    let ep = enemy_profile(snap, me, items);
    let mut out: Vec<(i64, String)> = Vec::new();
    let mut add = |iid: Option<i64>, why: &str| {
        if let Some(iid) = iid.filter(|i| *i != 0) {
            if !owned.contains(&iid) && out.iter().all(|(x, _)| *x != iid) {
                out.push((iid, why.to_string()));
            }
        }
    };
    for (iid, aug) in augment_items(picks, items) {
        add(Some(iid), &format!("lõi {aug} cần"));
    }
    let stackers = |v: i64| v >= STACKERS_NEEDED;
    if matches!(style, "AD" | "crit" | "tank") && (stackers(ep.armor) || ep.tank >= 1) {
        if let Some(ids) = pen_armor(style) {
            add(first_available(ids, items, &owned), "địch nhiều giáp");
        }
    }
    if style == "AP" && stackers(ep.mr) {
        add(first_available(PEN_MR_AP, items, &owned), "địch nhiều kháng phép");
    }
    if stackers(ep.hp) && style != "tank" {
        let k = if auto && style != "AP" { "auto" } else if style == "AP" { "AP" } else { "AD" };
        add(first_available(pct_hp(k), items, &owned), "địch nhiều máu");
    }
    if ep.heal >= HEAL_SOURCES_NEEDED && !ANTIHEAL_ITEMS.iter().any(|i| owned.contains(i)) {
        add(first_available(antiheal(style), items, &owned), "địch hồi máu");
    }
    let def_style = if style == "crit" { "AD" } else { style };
    if ep.ad >= THREATS_NEEDED && ep.ad > ep.ap {
        add(first_available(def_vs_ad(def_style), items, &owned), "địch nhiều sát thương vật lý");
    } else if ep.ap >= THREATS_NEEDED && ep.ap > ep.ad {
        add(first_available(def_vs_ap(def_style), items, &owned), "địch nhiều sát thương phép");
    }
    out.truncate(BUY_LIST_MAX);
    out
}

/// Python `buy_line(lst, name)`.
pub fn buy_line(lst: &[(i64, String)], name: &dyn Fn(i64) -> String) -> String {
    if lst.is_empty() {
        return String::new();
    }
    format!("Nên mua: {}.", lst.iter().map(|(i, why)| format!("{} vì {why}", name(*i))).collect::<Vec<_>>().join("; "))
}

/// Python `boots_tip(data, me, items)`: '' or the sell-boots line.
pub fn boots_tip(snap: &GameSnapshot, me: &Player, items: &Items) -> String {
    let ids = player_items(me);
    let infos: Vec<Option<&ItemInfo>> = ids.iter().map(|&i| item_info(items, i)).collect();
    let legend = infos.iter().filter(|x| is_legendary(**x)).count();
    let boots: Vec<i64> =
        ids.iter().zip(&infos).filter(|(_, x)| x.is_some_and(|x| x.tags.iter().any(|t| t == "Boots"))).map(|(i, _)| *i).collect();
    if legend < FULL_BUILD || boots.is_empty() {
        return String::new();
    }
    let ep = enemy_profile(snap, me, items);
    let b = if boots[0] >= 100000 { boots[0] % 10000 } else { boots[0] };
    if (b == BOOTS_VS_AD && ep.ad >= THREATS_NEEDED) || (b == BOOTS_VS_AP && ep.ap >= THREATS_NEEDED) {
        return String::new();
    }
    "Đủ 5 món rồi: bán giày, mua thêm một món lớn.".into()
}

/// Python `elixir_tip(data, me, prof, items, champs, name)`: one elixir line at `ELIXIR_LEVEL`+.
pub fn elixir_tip(snap: &GameSnapshot, me: &Player, prof: &Profile, items: &Items, champs: &ChampMap, name: &dyn Fn(i64) -> String) -> String {
    if me.level < ELIXIR_LEVEL {
        return String::new();
    }
    let ep = enemy_profile(snap, me, items);
    let front = snap
        .all_players
        .iter()
        .filter(|p| p.team == me.team && !std::ptr::eq(*p, me))
        .filter(|p| {
            champs
                .get(&champ_key(p))
                .and_then(|c| c.get("tags"))
                .and_then(Value::as_array)
                .is_some_and(|t| t.iter().any(|x| x.as_str() == Some("Tank")))
        })
        .count();
    let style = my_style(prof);
    let melee = !prof.ranged;
    let (iid, why) = if style == "tank" || (melee && (front == 0 || ep.ad + ep.ap >= THREATS_NEEDED + 1)) {
        (ELIXIR_IRON, if front == 0 && style != "tank" { "đội thiếu đỡ đòn" } else { "để lì đòn và giao tranh lâu" })
    } else if style == "AP" {
        (ELIXIR_SORCERY, "để dồn sát thương phép")
    } else {
        (ELIXIR_WRATH, "để thêm sát thương và hút máu")
    };
    format!("Cấp {ELIXIR_LEVEL}: có 500 vàng thì mua {}, {why}.", name(iid))
}
