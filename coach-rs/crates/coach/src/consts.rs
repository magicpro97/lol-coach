//! Numeric constants and small name maps from lol_coach.py (lines 37-202, 369-395, 407, 439-449).
//! Same names as Python (SCREAMING_CASE). Patch-dependent values (16.21) are marked "ponytail";
//! keep that note when tuning. Long Vietnamese tip text lives in [`crate::tables`].
//!
//! Representation: Python dicts -> `&[(key, value)]` slices in Python insertion order, looked up
//! with [`lookup`]; Python sets -> `&[&str]` / `&[i64]` slices (use `.contains`).
//! Not here: `_HIGH_KEYS` / `_tip_meta` (line 211) live in `lc_core::tip`.

/// Exact-key lookup in a ported Python dict (`d.get(key)`).
pub fn lookup<K: PartialEq + ?Sized, V: Copy>(table: &[(&K, V)], key: &K) -> Option<V> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

// ---------------------------------------------------------------- runtime (lines 37-43)
/// Python `API_URL` (line 37).
pub const API_URL: &str = "https://127.0.0.1:2999/liveclientdata/allgamedata";
/// Python `POLL_SEC` (line 39): in game.
pub const POLL_SEC: f64 = 0.5;
/// Python `POLL_IDLE_SEC` (line 40): no game running.
pub const POLL_IDLE_SEC: f64 = 2.0;
/// Python `API_CONNECT_TIMEOUT` (line 41).
pub const API_CONNECT_TIMEOUT: f64 = 0.3;
/// Python `VOICE` (line 42). Vietnamese only (hard rule).
pub const VOICE: &str = "vi-VN-HoaiMyNeural";
/// Python `SPEECH_RATE` (line 43).
pub const SPEECH_RATE: &str = "+25%";

// ---------------------------------------------------------------- objectives (lines 65-72)
// ponytail: objective timers change by patch; tune here, nothing else hardcodes them
pub const DRAGON_FIRST: f64 = 300.0;
pub const DRAGON_RESPAWN: f64 = 300.0;
pub const ELDER_RESPAWN: f64 = 360.0;
pub const BARON_FIRST: f64 = 1200.0;
pub const BARON_RESPAWN: f64 = 360.0;
pub const GRUBS_SPAWN: f64 = 480.0;
pub const HERALD_SPAWN: f64 = 900.0;
pub const SCUTTLE_SPAWN: f64 = 210.0;

/// Python `SUPPORTED_MODES` (line 71): Summoner's Rift modes only.
pub const SUPPORTED_MODES: &[&str] = &["CLASSIC", "PRACTICETOOL"];
/// Python `SR_MAP` (line 72).
pub const SR_MAP: i64 = 11;

// ---------------------------------------------------------------- jungle (lines 74-96)
// ponytail: PATCH-DEPENDENT jungle constants (patch 16.21). Tune here only.
// Sources: xAllow/jungle-clear-tracker jct/patch.json (camp gold, 100 s single-camp respawn,
// passive gold, buff coordinates) + common values (buff 5:00, multi-camp 2:15, scuttle 2:30).
/// first jungle camps at 1:30
pub const CAMP_SPAWN: f64 = 90.0;
pub const BUFF_RESPAWN: f64 = 300.0;
pub const SMALL_CAMP_RESPAWN: f64 = 135.0;
pub const SCUTTLE_RESPAWN: f64 = 150.0;
/// patch.json value for single-monster camps (Gromp); unverified in game.
pub const SINGLE_CAMP_RESPAWN: f64 = 100.0;
/// Python `CAMP_GOLD` (line 82).
pub const CAMP_GOLD: &[(&str, i64)] = &[("blue", 90), ("red", 90), ("gromp", 80), ("wolves", 85), ("raptors", 75), ("krugs", 109)];
/// Python `FULL_CLEAR_GOLD = sum(CAMP_GOLD.values())` (line 83) = 529.
pub const FULL_CLEAR_GOLD: i64 = 90 + 90 + 80 + 85 + 75 + 109;
pub const PASSIVE_GOLD_PER_SEC: f64 = 2.1;
pub const SMITE_CHARGES: i64 = 2;
pub const SMITE_RECHARGE: f64 = 90.0;
/// creepScore after the first clear, checked at 3:45; verify in Practice Tool after CS/camp patches.
pub const FULL_CLEAR_CS: i64 = 20;
pub const THREE_CAMP_CS: i64 = 12;
pub const FIRST_CLEAR_CHECK: f64 = 225.0;
/// Python `JG_CS_TARGETS` (line 89): (minute, expected creepScore), ~5.5/min after minute 6;
/// warn below 80%.
pub const JG_CS_TARGETS: &[(i64, i64)] = &[(4, 20), (6, 32), (8, 44), (10, 56), (12, 68), (15, 85), (20, 112), (25, 140)];
/// back ~1300 gold
pub const JG_BACK_GOLD: i64 = 1300;
/// > 7 min out = late back
pub const JG_MAX_OUT: f64 = 420.0;
pub const JG_LOW_HP: f64 = 0.30;
// CS-stall seconds. ponytail: if the API turns out to update creepScore in steps of 10, raise these
pub const JG_STALL_EARLY: f64 = 45.0;
pub const JG_STALL_LATE: f64 = 75.0;
pub const LANE_STALL: f64 = 60.0;
pub const OWN_STALL: f64 = 90.0;
/// "lost track of the enemy jungler" reminder after this many seconds.
pub const JG_STALE_AFTER: f64 = 75.0;
/// min seconds between low-priority lines (farm tips, reminders).
pub const LOW_TALK_GAP: f64 = 25.0;
/// Python `CLEAR_SEC` (line 96): meta heuristic, seconds per camp including walking.
pub const CLEAR_SEC: &[(&str, f64)] = &[("fast", 15.0), ("medium", 18.0), ("slow", 21.0)];

/// Python `CAMP_VI` (line 98).
pub const CAMP_VI: &[(&str, &str)] =
    &[("blue", "Xanh"), ("gromp", "Ếch"), ("wolves", "Sói"), ("raptors", "Chim"), ("red", "Đỏ"), ("krugs", "Đá")];
/// Python `CAMP_POS` (line 101): map coords 0..15000, ORDER (blue side) base bottom-left. Only
/// used to reason which half a camp is on, never for live tracking. Use [`camp_pos`].
pub const CAMP_POS: &[(&str, &[(&str, (i32, i32))])] = &[
    (
        "ORDER",
        &[("blue", (3746, 7948)), ("gromp", (2090, 8430)), ("wolves", (3800, 6500)), ("raptors", (7000, 5400)), ("red", (7769, 4027)), ("krugs", (8400, 2700))],
    ),
    (
        "CHAOS",
        &[("blue", (11080, 6948)), ("gromp", (12700, 6440)), ("wolves", (11000, 8400)), ("raptors", (7850, 9500)), ("red", (7095, 10900)), ("krugs", (6300, 12250))],
    ),
];

/// Python `CAMP_POS[team][camp]`.
pub fn camp_pos(team: &str, camp: &str) -> Option<(i32, i32)> {
    lookup(CAMP_POS, team).and_then(|camps| lookup(camps, camp))
}

/// Python `SIDE_VI` (line 107).
pub const SIDE_VI: &[(&str, &str)] = &[("top", "phía đường trên"), ("bot", "phía đường dưới")];
/// Python `TEAM_VI` (line 108).
pub const TEAM_VI: &[(&str, &str)] = &[("ORDER", "phe xanh"), ("CHAOS", "phe đỏ")];
/// Python `ROUTE_ORDERS` (line 109): (plan, start camp) -> camp order. Use [`route_order`].
pub const ROUTE_ORDERS: &[((&str, &str), &[&str])] = &[
    (("full", "red"), &["red", "krugs", "raptors", "wolves", "blue", "gromp"]),
    (("full", "blue"), &["blue", "gromp", "wolves", "raptors", "red", "krugs"]),
    (("full", "krugs"), &["krugs", "red", "raptors", "wolves", "blue", "gromp"]),
    (("full", "gromp"), &["gromp", "blue", "wolves", "raptors", "red", "krugs"]),
    (("3camp", "red"), &["red", "blue", "gromp"]),
    (("3camp", "blue"), &["blue", "red", "krugs"]),
];

/// Python `ROUTE_ORDERS.get((plan, start))`.
pub fn route_order(plan: &str, start: &str) -> Option<&'static [&'static str]> {
    ROUTE_ORDERS.iter().find(|((p, s), _)| *p == plan && *s == start).map(|(_, o)| *o)
}

// ---------------------------------------------------------------- lanes / events (lines 177-202)
/// Python `TURRET_LANE` (line 177): turret name lane letter -> (Vietnamese lane, side).
pub const TURRET_LANE: &[(&str, (&str, &str))] = &[("L", ("đường trên", "top")), ("C", ("đường giữa", "mid")), ("R", ("đường dưới", "bot"))];
/// Python `CONF_SURE` (line 178): confidence text of a real sighting.
pub const CONF_SURE: &str = "chắc chắn";
/// Python `CONF_VI` (line 179).
pub const CONF_VI: &[(i64, &str)] = &[(3, "cao"), (2, "vừa"), (1, "thấp")];

/// Python `KILL_EVENTS` (line 190). ponytail: live API names champion kills "ChampionKill";
/// "Kill" kept for older mocks.
pub const KILL_EVENTS: &[&str] = &["Kill", "ChampionKill"];
/// Python `CATCHUP_MIN_T` (line 192): first poll at/after this game time = mid-game attach.
pub const CATCHUP_MIN_T: f64 = 60.0;
/// Python `OBJ_VI` (line 193).
pub const OBJ_VI: &[(&str, &str)] = &[("DragonKill", "Rồng"), ("BaronKill", "Baron"), ("HeraldKill", "Sứ Giả"), ("HordeKill", "Bọ Hư Không")];
/// Python `LANE_VI` (line 194).
pub const LANE_VI: &[(&str, &str)] =
    &[("TOP", "đường trên"), ("MIDDLE", "đường giữa"), ("BOTTOM", "đường dưới"), ("UTILITY", "đường dưới")];
/// Python `LANE_SIDE` (line 195): mid has no side.
pub const LANE_SIDE: &[(&str, &str)] = &[("TOP", "top"), ("BOTTOM", "bot"), ("UTILITY", "bot")];
/// Python `POS_KEYS` (line 197): lane question keys (asked once, only when nothing infers the lane).
pub const POS_KEYS: &[(&str, &str)] = &[("1", "TOP"), ("2", "JUNGLE"), ("3", "MIDDLE"), ("4", "BOTTOM"), ("5", "UTILITY")];
/// Python `POS_VI` (line 198).
pub const POS_VI: &[(&str, &str)] =
    &[("TOP", "đường trên"), ("JUNGLE", "đi rừng"), ("MIDDLE", "đường giữa"), ("BOTTOM", "xạ thủ đường dưới"), ("UTILITY", "hỗ trợ")];
/// Python `FIGHT_WINDOW` (line 200): teamfight = `FIGHT_MIN_KILLS`+ champion kills inside 10 s.
pub const FIGHT_WINDOW: f64 = 10.0;
/// Python `FIGHT_MIN_KILLS` (line 200).
pub const FIGHT_MIN_KILLS: usize = 3;
/// Python `LOW_HP_BACK` (line 201): laners below this HP fraction back off / recall.
pub const LOW_HP_BACK: f64 = 0.30;
/// Python `TAB_CHECK_GAP` (line 202): "press Tab" reminder interval after laning.
pub const TAB_CHECK_GAP: f64 = 300.0;

// ---------------------------------------------------------------- support (lines 369-407)
/// Python `ASSASSINS` (line 369). Python also keeps `_ASSASSINS_N` = lowercased names.
pub const ASSASSINS: &[&str] = &[
    "Zed", "Talon", "Khazix", "Rengar", "Akali", "Katarina", "Qiyana", "Fizz", "Evelynn", "Naafiri", "Leblanc", "Kayn", "Nocturne", "Shaco", "Pyke",
];
/// Python `name in _ASSASSINS_N` where `name_lower` is already lowercased.
pub fn is_assassin_lower(name_lower: &str) -> bool {
    ASSASSINS.iter().any(|a| a.to_lowercase() == name_lower)
}
/// Python `SUP_VIS_TARGETS` (line 372): vision score per minute targets (from second, per minute).
/// 0.8/min by 10:00, 1.0/min mid-game (verify in Practice Tool).
pub const SUP_VIS_TARGETS: &[(f64, f64)] = &[(0.0, 0.5), (300.0, 0.6), (600.0, 0.8), (900.0, 1.0)];
/// lower than other roles (1300) before 12:00
pub const SUP_GOLD_WARN: i64 = 1000;
pub const SUP_GOLD_EARLY_UNTIL: f64 = 720.0;
/// Python `SUP_FIRST_BACK` (line 374): first back window in gold; quest progress is unreadable.
pub const SUP_FIRST_BACK: (i64, i64) = (500, 1100);
/// percent
pub const SUP_KP_TARGET: i64 = 60;
/// seconds before the objective to ward its pit
pub const SUP_OBJ_WARN: (i64, i64) = (60, 90);
pub const SUP_ROAM_MIN_T: f64 = 180.0;
/// trinket swap to ORACLE_LENS
pub const SUP_LENS_LEVEL: i64 = 9;
/// min seconds between "roam window" reminders
pub const SUP_ROAM_GAP: f64 = 240.0;
/// min seconds between "ADC down / enemy bot down" calls
pub const SUP_ADC_DEAD_GAP: f64 = 90.0;
/// kill participation check cadence after 15:00
pub const SUP_KP_CHECK: f64 = 300.0;
// live API item ids (verify after big item patches)
pub const CONTROL_WARD: i64 = 2055;
pub const STEALTH_WARD: i64 = 3340;
pub const ORACLE_LENS: i64 = 3364;
/// support quest item, first of the line
pub const SUP_ITEM_START: i64 = 3865;
/// Python `SUP_QUEST_ITEMS` (line 385): support quest line + its 5 upgrades.
pub const SUP_QUEST_ITEMS: &[i64] = &[3865, 3866, 3867, 3869, 3870, 3871, 3876, 3877];
/// quest finished, pick the upgrade in the shop
pub const SUP_QUEST_DONE: i64 = 3867;
/// support anti-heal item
pub const ANTIHEAL_SUP: i64 = 3011;
pub const LOCKET: i64 = 3190;
/// Python `SUP_BUILD` (line 389). ponytail: heuristic first items per style (item IDs), tune per
/// patch: (first options, then options).
pub const SUP_BUILD: &[(&str, (&[i64], &[i64]))] = &[
    ("enchanter", (&[6617, 3504], &[3107, 3222])),
    ("engage", (&[3190, 3050], &[3109])),
    ("pick", (&[3190, 3002], &[3050])),
    ("poke", (&[6653, 4005], &[3157])),
];
/// Python `SUP_SPELL_CD` (line 407): summoner spell key -> (Vietnamese name, cooldown s, no haste).
pub const SUP_SPELL_CD: &[(&str, (&str, i64))] = &[
    ("SummonerExhaust", ("Kiệt Sức", 240)),
    ("SummonerDot", ("Thiêu Đốt", 180)),
    ("SummonerHeal", ("Hồi Máu", 240)),
    ("SummonerBarrier", ("Lá Chắn", 180)),
];

/// Python `HEALERS` (line 439). Python matches `_norm(name)` against `_HEALERS_N` (case kept).
pub const HEALERS: &[&str] = &["Aatrox", "Soraka", "DrMundo", "Vladimir", "Sylas", "Warwick", "Swain", "Briar", "Yuumi", "Zac"];
/// Python `TANKS` (line 440). Python matches `_norm(name)` against `_TANKS_N` (case kept).
pub const TANKS: &[&str] = &["Malphite", "Rammus", "Ornn", "KSante", "Leona", "Nautilus", "Alistar", "Braum", "Maokai", "Sejuani", "Sion", "TahmKench"];

/// Python `_norm(name) in _TANKS_N` (case-sensitive, like Python).
pub fn is_tank(name: &str) -> bool {
    let n = crate::tables::norm(name);
    TANKS.iter().any(|t| crate::tables::norm(t) == n)
}
/// Python `_norm(name) in _HEALERS_N` (case-sensitive, like Python).
pub fn is_healer(name: &str) -> bool {
    let n = crate::tables::norm(name);
    HEALERS.iter().any(|t| crate::tables::norm(t) == n)
}

/// Python `LCU_LOCKFILES` (line 444): client lockfile candidates for champ select.
pub const LCU_LOCKFILES: &[&str] = &[
    r"F:\Games\Riot Games\League of Legends\lockfile",
    r"C:\Riot Games\League of Legends\lockfile",
    r"D:\Riot Games\League of Legends\lockfile",
];
