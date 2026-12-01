//! Ports of test_draft_coach.py (28 tests, same names) + the golden replay of
//! `tools/record_golden.py record_draft` (tests/golden/draft_coach/*.json).
//! Like Python: the embedded mini champion table, default tiers, no matchups, no network.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lc_draft::analyzer::{best_enemytip, render_full, BASIS_LOCAL, BASIS_TABLE};
use lc_draft::champ::{Champ, ChampDb};
use lc_draft::coach::{demo_steps, read_state, DraftCoach, ReadCache};
use lc_draft::session::{act, parse_session, row, Fx, FxRow};
use lc_draft::tables::{self, load_matchups, load_meta_tiers, patch_note, MetaTiers, Matchups, COUNTERS, TIER_BONUS};
use lc_draft::{Analyzer, Suggestion};
use serde_json::{json, Value};

fn db() -> ChampDb {
    ChampDb::mini()
}
fn tiers() -> MetaTiers {
    load_meta_tiers(Some(Path::new("does-not-exist.json")))
}
fn az() -> Analyzer {
    Analyzer::with_data(db(), tiers(), Matchups::default())
}
fn id(k: &str) -> i64 {
    let ids: HashMap<String, i64> = db().champs.iter().map(|(k, c)| (k.clone(), c.cid)).collect();
    *ids.get(k).unwrap_or_else(|| panic!("no champion {k} in the mini table"))
}
fn c(k: &str) -> Champ {
    db().champs[k].clone()
}
fn empty() -> Vec<FxRow> {
    (5..10).map(|i| row(i, 0, "")).collect()
}
fn my_roles() -> Vec<FxRow> {
    vec![row(0, 0, "middle"), row(1, 0, "top"), row(2, 0, "jungle"), row(3, 0, "bottom"), row(4, 0, "utility")]
}
fn keys(s: &[Suggestion]) -> Vec<String> {
    s.iter().map(|x| x.key.clone()).collect()
}
fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-draft-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Manual clock (Python `t = [0.0]; clock=lambda: t[0]`).
#[derive(Clone)]
struct Clock(Arc<Mutex<f64>>);
impl Clock {
    fn new() -> Clock {
        Clock(Arc::new(Mutex::new(0.0)))
    }
    fn set(&self, t: f64) {
        *self.0.lock().unwrap() = t;
    }
    fn boxed(&self) -> Box<dyn Fn() -> f64 + Send> {
        let c = self.0.clone();
        Box::new(move || *c.lock().unwrap())
    }
}

/// Python `DraftCoach(AZ, speak=..., clock=..., out_dir=None, printer=lambda s: None)`.
fn coach(clock: &Clock) -> DraftCoach {
    let mut c = DraftCoach::new(az(), clock.boxed());
    c.out_dir = None;
    c.log_lines = false;
    c
}

/// `coach.feed("ChampSelect", parse_session(sess, DB))` -> spoken texts.
fn feed(co: &mut DraftCoach, sess: &Value) -> Vec<String> {
    let d = parse_session(sess, &co.az.db, None, None);
    co.feed(Some("ChampSelect"), Some(&d)).into_iter().map(|t| t.text).collect()
}

#[test]
fn test_role_inference_ranked_blank_positions() {
    let db = db();
    let th = [row(5, id("zed"), ""), row(6, id("malphite"), ""), row(7, id("amumu"), ""), row(8, id("jinx"), ""), row(9, id("leona"), "")];
    let d = parse_session(&Fx::new(&my_roles(), &th).build(), &db, None, None);
    let roles: HashMap<String, Option<String>> = d.enemies.iter().map(|e| (db.name(e.key.as_deref().unwrap()), e.role.clone())).collect();
    let want: HashMap<String, Option<String>> =
        [("Zed", "MIDDLE"), ("Malphite", "TOP"), ("Amumu", "JUNGLE"), ("Jinx", "BOTTOM"), ("Leona", "UTILITY")]
            .iter()
            .map(|(n, r)| (n.to_string(), Some(r.to_string())))
            .collect();
    assert_eq!(roles, want);
    assert!(d.enemies.iter().all(|e| !e.role_known));
}

#[test]
fn test_role_inference_smite_and_unclaimed() {
    // Zed with Smite is the jungler; Lux takes the open mid
    let th = [row(5, id("zed"), "").spells(4, 11), row(6, id("lux"), "")];
    let d = parse_session(&Fx::new(&my_roles(), &th).build(), &db(), None, None);
    let r: HashMap<String, Option<String>> = d.enemies.iter().filter_map(|e| e.key.clone().map(|k| (k, e.role.clone()))).collect();
    assert_eq!(r["zed"].as_deref(), Some("JUNGLE"), "{r:?}");
    assert!(matches!(r["lux"].as_deref(), Some("MIDDLE") | Some("UTILITY")), "{r:?}");
}

#[test]
fn test_counter_table_lookup_and_basis() {
    let az = az();
    let th = [row(5, id("zed"), "middle")];
    let d = parse_session(&Fx::new(&my_roles(), &th).build(), &az.db, None, None);
    let an = az.analyze(&d);
    let laner = an.laner.as_ref().unwrap();
    assert!(laner.key.as_deref() == Some("zed") && !an.laner_inferred);
    assert_eq!(keys(&an.counters)[0], "lissandra", "{:?}", keys(&an.counters));
    assert!(an.counters[0].basis.iter().any(|b| b == BASIS_TABLE));
    assert_eq!(COUNTERS[&("MIDDLE".to_string(), "zed".to_string())][0].0, "lissandra");
}

#[test]
fn test_banned_and_picked_excluded() {
    let az = az();
    let th = [row(5, id("zed"), "middle")];
    let mut my = vec![row(0, 0, "middle"), row(1, id("malzahar"), "top")];
    my.extend(my_roles()[2..].iter().cloned());
    let sess = Fx::new(&my, &th).bans(json!({"myTeamBans": [id("lissandra")], "theirTeamBans": [id("vex")], "numBans": 6})).build();
    let an = az.analyze(&parse_session(&sess, &az.db, None, None));
    let k = keys(&an.counters);
    assert!(!k.iter().any(|x| ["lissandra", "vex", "malzahar", "zed"].contains(&x.as_str())), "{k:?}");
}

#[test]
fn test_pickable_pool_respected() {
    let az = az();
    let th = [row(5, id("zed"), "middle")];
    let an = az.analyze(&parse_session(&Fx::new(&my_roles(), &th).build(), &az.db, Some(&[id("annie"), id("ahri")]), None));
    assert!(keys(&an.counters).iter().all(|k| k == "annie" || k == "ahri"), "{:?}", keys(&an.counters));
}

#[test]
fn test_heuristic_ranged_vs_melee() {
    let az = az();
    let (s, why) = az.heuristic(&c("vayne"), Some(&c("darius")), &[&c("darius")], Some("TOP"));
    assert!(s > 0.0 && why.iter().any(|w| w.contains("tầm xa")), "{why:?}");
    let (s2, _) = az.heuristic(&c("zed"), Some(&c("lux")), &[&c("lux")], Some("MIDDLE"));
    let (s3, _) = az.heuristic(&c("annie"), Some(&c("zed")), &[&c("zed")], Some("MIDDLE"));
    assert!(s3 > s2);
}

#[test]
fn test_heuristic_antiheal_vs_soraka() {
    let az = az();
    let th = [row(9, id("soraka"), "utility"), row(5, id("warwick"), "")];
    let an = az.analyze(&parse_session(&Fx::new(&my_roles(), &th).build(), &az.db, None, None));
    assert!(an.threats.iter().any(|t| t.contains("hồi máu")), "{:?}", an.threats);
    let (_, why) = az.heuristic(&c("zed"), Some(&c("warwick")), &[&c("soraka"), &c("warwick")], Some("MIDDLE"));
    assert!(why.iter().any(|w| w.contains("Giảm hồi máu")), "{why:?}");
}

#[test]
fn test_heuristic_tank_killer_vs_three_tanks() {
    let az = az();
    let enemies = [c("malphite"), c("ornn"), c("sejuani")];
    let e: Vec<&Champ> = enemies.iter().collect();
    let (s_v, why) = az.heuristic(&c("vayne"), None, &e, Some("BOTTOM"));
    let (s_c, _) = az.heuristic(&c("caitlyn"), None, &e, Some("BOTTOM"));
    assert!(s_v > s_c && why.iter().any(|w| w.contains("phần trăm máu")), "{s_v} {s_c} {why:?}");
}

#[test]
fn test_combo_yasuo_malphite() {
    let az = az();
    let (s, why, line) = az.synergy_score(&c("yasuo"), &[&c("malphite")]);
    let line = line.unwrap();
    assert!(s >= 2.5 && why[0].contains("hất tung") && line.contains("Malphite R"), "{why:?} {line}");
    let (s2, _, line2) = az.synergy_score(&c("malphite"), &[&c("yasuo")]);
    assert!(s2 >= 2.5 && line2.unwrap().contains("Yasuo"));
}

#[test]
fn test_synergy_ranking_uses_teammates() {
    let az = az();
    let mut my = vec![row(0, 0, "middle"), row(1, id("malphite"), "top")];
    my.extend(my_roles()[2..].iter().cloned());
    let an = az.analyze(&parse_session(&Fx::new(&my, &empty()).build(), &az.db, None, None));
    let got: Vec<(String, f64)> = an.synergy.iter().map(|(s, _)| (s.key.clone(), s.score)).collect();
    assert!(!an.synergy.is_empty() && ["yasuo", "yone", "orianna"].contains(&an.synergy[0].0.key.as_str()), "{got:?}");
}

#[test]
fn test_team_gap_detection() {
    let az = az();
    let allies = [c("zed"), c("jinx"), c("lucian")];
    let a: Vec<&Champ> = allies.iter().collect();
    let gaps = az.team_gaps(&a);
    for g in ["sát thương phép", "tướng đỡ đòn", "tướng khống chế mở giao tranh"] {
        assert!(gaps.iter().any(|x| x == g), "{gaps:?}");
    }
    let (_, why, _) = az.synergy_score(&c("malphite"), &a);
    assert!(why.iter().any(|w| w == "đội thiếu đỡ đòn") && why.iter().any(|w| w == "đội thiếu sát thương phép"), "{why:?}");
}

#[test]
fn test_threat_assassins_and_ap() {
    let az = az();
    let enemies = [c("zed"), c("leblanc"), c("ahri"), c("annie")];
    let t = az.threats(&enemies.iter().collect::<Vec<_>>());
    assert!(t.iter().any(|x| x.contains("sát thủ")) && t.iter().any(|x| x.contains("phép")), "{t:?}");
}

#[test]
fn test_blind_pick_no_enemy_info() {
    let az = az();
    let mut sess = Fx::new(&my_roles(), &empty()).build();
    sess["bans"] = json!({"myTeamBans": [], "theirTeamBans": [], "numBans": 0});
    let d = parse_session(&sess, &az.db, None, None);
    assert!(d.blind);
    let an = az.analyze(&d);
    assert!(an.counters.is_empty() && an.laner.is_none());
}

#[test]
fn test_aram_bench_swap() {
    let az = az();
    let my = [row(0, id("zed"), ""), row(1, id("malphite"), ""), row(2, id("jinx"), ""), row(3, id("leona"), ""), row(4, id("annie"), "")];
    let sess = Fx::new(&my, &empty()).bench(&[id("yasuo"), id("teemo")]).build();
    let d = parse_session(&sess, &az.db, None, Some(&json!({"gameMode": "ARAM"})));
    assert!(d.is_aram && d.me().unwrap().locked);
    let an = az.analyze(&d);
    let line = an.bench_line.clone().unwrap_or_default();
    assert!(line.contains("Yasuo") && line.contains("cân nhắc"), "{line}");
    assert!(an.counters.is_empty());
}

#[test]
fn test_meta_tier_lookup() {
    let az = az();
    assert_eq!(az.tier("ahri", Some("MIDDLE")).as_deref(), Some("S+"));
    assert_eq!(az.tier("kaisa", Some("BOTTOM")).as_deref(), Some("S+"));
    assert_eq!(az.tier("leblanc", Some("MIDDLE")).as_deref(), Some("A"));
    assert_eq!(az.tier("jarvaniv", Some("JUNGLE")).as_deref(), Some("S"));
    assert_eq!(az.tier("ahri", Some("TOP")), None);
    let t = tiers();
    assert!(t.len() == 30 && t.patch == "26.23");
}

#[test]
fn test_meta_tier_file_overrides_and_appends() {
    let d = tmp_dir("tiers");
    let p = d.join("meta_tiers.json");
    std::fs::write(&p, json!({"patch": "26.24", "tiers": [{"champion": "Lissandra", "role": "MIDDLE", "tier": "b"}]}).to_string()).unwrap();
    let t = load_meta_tiers(Some(&p));
    let rows: Vec<((String, String), String)> = t.iter().map(|(k, v)| (k.clone(), v.to_string())).collect();
    assert_eq!(rows, vec![(("lissandra".to_string(), "MIDDLE".to_string()), "B".to_string())]);
    assert_eq!(t.patch, "26.24");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn test_tier_bonus_ordering_and_unknown_no_penalty() {
    let vals: Vec<f64> = ["S+", "S", "A", "B", "C", "D"].iter().map(|t| tables::tier_bonus(t).unwrap()).collect();
    let mut sorted = vals.clone();
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap());
    assert!(vals == sorted && *vals.last().unwrap() == 0.0);
    assert_eq!(TIER_BONUS.len(), 6);
    let az1 = az();
    assert_eq!(az1.tier_bonus("lissandra", Some("MIDDLE")), 0.0); // unknown: no tier, no penalty
    // a table counter (>=3.0) always beats a high-tier non-counter
    let th = [row(5, id("zed"), "middle")];
    let sess = Fx::new(&my_roles(), &th).build();
    let an = az1.analyze(&parse_session(&sess, &az1.db, None, None));
    assert!(keys(&an.counters)[0] == "lissandra" && an.counters[0].tier.is_none());
    // among otherwise equal candidates the tier decides
    let az2 = Analyzer::with_data(db(), MetaTiers::from_rows("26.23", &[("vex", "MIDDLE", "S+")]), Matchups::default());
    let an2 = az2.analyze(&parse_session(&sess, &az2.db, None, None));
    let (k1, k2) = (keys(&an.counters), keys(&an2.counters));
    let pos = |k: &[String]| k.iter().position(|x| x == "vex").unwrap_or_else(|| panic!("vex not in {k:?}"));
    assert!(k2[0] == "lissandra" && pos(&k2) <= pos(&k1), "{k1:?} {k2:?}");
    assert!(an2.counters[pos(&k2)].score > an.counters[pos(&k1)].score);
}

#[test]
fn test_patch_mismatch_note() {
    assert_eq!(patch_note(Some("16.23.8418428+branch"), "26.23"), None); // client 16.x == patch 26.x
    assert_eq!(patch_note(Some("26.23"), "26.23"), None);
    let n = patch_note(Some("16.24.1"), "26.23").unwrap();
    assert!(n.contains("26.23") && n.contains("26.24"));
    assert_eq!(patch_note(None, "26.23"), None);
    let az = az();
    let mut d = parse_session(&Fx::new(&my_roles(), &[row(5, id("zed"), "middle")]).build(), &az.db, None, None);
    d.patch = Some("16.25.1".into());
    let an = az.analyze(&d);
    assert!(an.notes.iter().any(|x| x.contains("lỗi thời")));
    assert!(render_full(&d, &an, &az).contains("lỗi thời"));
}

#[test]
fn test_local_matchups_json() {
    let dir = tmp_dir("matchups");
    let p = dir.join("matchups.json");
    std::fs::write(
        &p,
        json!({"min_games": 100, "matchups": {"MIDDLE": {"Zed": {
            "Annie": {"winrate": 56.0, "games": 500}, "Ahri": {"winrate": 0.6, "games": 10}}}}})
        .to_string(),
    )
    .unwrap();
    let m = load_matchups(Some(&p));
    let k = |c: &str| ("MIDDLE".to_string(), "zed".to_string(), c.to_string());
    assert!(m.table.contains_key(&k("annie")) && !m.table.contains_key(&k("ahri")));
    let az = Analyzer::with_data(db(), tiers(), m);
    let sess = Fx::new(&my_roles(), &[row(5, id("zed"), "middle")]).build();
    let an = az.analyze(&parse_session(&sess, &az.db, Some(&[id("annie"), id("ahri")]), None));
    let annie = an.counters.iter().find(|s| s.key == "annie").expect("annie suggested");
    assert!(annie.basis.iter().any(|b| b == BASIS_LOCAL) && annie.reasons.join(" ").contains("56.0%"), "{annie:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_enemytips_fixture() {
    let zed = Champ::from_ddragon_json(
        &json!({"id": "Zed", "key": "238", "name": "Zed", "tags": ["Assassin"], "stats": {"attackrange": 125},
                "info": {"attack": 9, "magic": 1, "defense": 2}, "spells": [],
                "enemytips": ["Zed rất mạnh khi lên cấp 6.", "Khống chế Zed sau khi hắn dùng Phân Thân Bóng Tối là cách tốt nhất."]}),
        None,
    );
    let liss = Champ::from_ddragon_json(
        &json!({"id": "Lissandra", "key": "127", "name": "Lissandra", "tags": ["Mage"],
                "stats": {"attackrange": 550}, "info": {"attack": 2, "magic": 8, "defense": 5},
                "spells": [{"description": "Stuns and roots enemies.", "range": [725], "cooldown": [8]},
                           {"description": "Roots nearby enemies.", "range": [450], "cooldown": [14]}],
                "enemytips": ["Né Q của Lissandra."]}),
        None,
    );
    let tips_db = ChampDb::new([("zed".to_string(), zed), ("lissandra".to_string(), liss)].into_iter().collect(), "fixture");
    let (zed, liss) = (&tips_db.champs["zed"], &tips_db.champs["lissandra"]);
    assert!(liss.hardcc == 2 && liss.ranged() && liss.max_range == 725, "{liss:?}");
    let tip = best_enemytip(Some(zed), Some(liss)).unwrap();
    assert!(tip.starts_with("Khống chế Zed"), "{tip}");
    assert_eq!(best_enemytip(Some(liss), None).as_deref(), Some("Né Q của Lissandra."));
    assert_eq!(best_enemytip(Some(&Champ::new("x", 0, "X", Vec::new())), None), None);
    assert_eq!(tips_db.get_id(238).map(|c| c.key.as_str()), Some("zed"));
}

#[test]
fn test_debounce_dedupe_and_cooldown() {
    let t = Clock::new();
    let mut co = coach(&t);
    let mut spoken: Vec<String> = Vec::new();
    let th = [row(5, id("zed"), "middle")];
    let sess = Fx::new(&my_roles(), &th).actions(json!([[act(1, 5, "pick", id("zed"), true, false)]])).build();
    spoken.extend(feed(&mut co, &sess));
    assert!(spoken.is_empty(), "must wait for the 2 s debounce");
    t.set(1.0);
    spoken.extend(feed(&mut co, &sess));
    assert!(spoken.is_empty());
    t.set(2.5);
    spoken.extend(feed(&mut co, &sess));
    assert!(spoken.len() == 1 && spoken[0].contains("Lissandra"), "{spoken:?}");
    for x in [3.0, 5.0, 20.0, 40.0] {
        t.set(x);
        spoken.extend(feed(&mut co, &sess));
    }
    assert_eq!(spoken.len(), 1, "same advice never repeats");
    // enemy changes within cooldown: new line waits for cooldown
    let th2 = [row(5, id("zed"), "middle"), row(6, id("malphite"), "")];
    let sess2 = Fx::new(&my_roles(), &th2).actions(json!([[act(1, 5, "pick", id("zed"), true, false)]])).build();
    t.set(41.0);
    spoken.extend(feed(&mut co, &sess2));
    t.set(43.5);
    spoken.extend(feed(&mut co, &sess2));
    assert!(spoken.len() <= 2);
}

#[test]
fn test_pick_turn_lock_and_phase_exit() {
    let t = Clock::new();
    let mut co = coach(&t);
    let mut spoken: Vec<String> = Vec::new();
    let mut my = vec![row(0, 0, "middle"), row(1, id("malphite"), "top")];
    my.extend(my_roles()[2..].iter().cloned());
    let th = [row(5, id("zed"), "middle")];
    let done = json!([act(2, 1, "pick", id("malphite"), true, false), act(3, 5, "pick", id("zed"), true, false)]);
    let turn = Fx::new(&my, &th).actions(json!([done, [act(5, 0, "pick", 0, false, true)]])).time_left_ms(15000).build();
    spoken.extend(feed(&mut co, &turn));
    let last = spoken.last().cloned().unwrap_or_default();
    assert!(last.starts_with("Đến lượt bạn chọn, còn 15 giây") && last.contains("Lissandra"), "{spoken:?}");
    let n = spoken.len();
    t.set(1.0);
    spoken.extend(feed(&mut co, &turn));
    assert_eq!(spoken.len(), n, "pick-turn line is said once per action");
    let mut my_l = vec![row(0, id("yasuo"), "middle")];
    my_l.extend(my[1..].iter().cloned());
    t.set(3.0);
    let locked = Fx::new(&my_l, &th).actions(json!([done, [act(5, 0, "pick", id("yasuo"), true, false)]])).build();
    spoken.extend(feed(&mut co, &locked));
    let last = spoken.last().cloned().unwrap_or_default();
    assert!(last.starts_with("Bạn đã chốt Yasuo, đối đầu Zed") && last.contains("Malphite"), "{last}");
    let n = spoken.len();
    t.set(30.0);
    assert!(co.feed(Some("InProgress"), None).is_empty() && !co.active);
    spoken.extend(feed(&mut co, &locked)); // new session resets cleanly
    assert!(spoken.len() >= n);
}

#[test]
fn test_short_line_when_time_tight() {
    let t = Clock::new();
    let mut co = coach(&t);
    let th = [row(5, id("zed"), "middle")];
    let sess = Fx::new(&my_roles(), &th)
        .actions(json!([[act(3, 5, "pick", id("zed"), true, false)], [act(5, 0, "pick", 0, false, true)]]))
        .time_left_ms(6000)
        .build();
    assert_eq!(feed(&mut co, &sess), vec!["Còn 6 giây. Lissandra khắc Zed.".to_string()]);
}

#[test]
fn test_ban_phase_hint() {
    let t = Clock::new();
    let mut co = coach(&t);
    let sess = Fx::new(&my_roles(), &empty()).actions(json!([[act(1, 0, "ban", 0, false, true)]])).bans(json!({"numBans": 6})).build();
    let spoken = feed(&mut co, &sess);
    assert!(!spoken.is_empty() && spoken[0].starts_with("Gợi ý cấm:") && spoken[0].contains("S+"), "{spoken:?}");
    // with a hovered champion: its table counters come first
    let az = az();
    let mut my = vec![row(0, 0, "middle").intent(id("zed"))];
    my.extend(my_roles()[1..].iter().cloned());
    let d = parse_session(
        &Fx::new(&my, &empty()).actions(json!([[act(1, 0, "ban", 0, false, true)]])).bans(json!({"numBans": 6})).build(),
        &az.db,
        None,
        None,
    );
    let bans = az.ban_hints(&d, Some("MIDDLE"));
    assert_eq!(bans[0].0, "lissandra", "{bans:?}");
}

#[test]
fn test_last_advice_written_with_basis() {
    let dir = tmp_dir("advice");
    let t = Clock::new();
    let mut co = coach(&t);
    co.out_dir = Some(dir.clone());
    feed(&mut co, &Fx::new(&my_roles(), &[row(5, id("zed"), "middle")]).build());
    let txt = std::fs::read_to_string(dir.join("last_advice.txt")).unwrap();
    for want in ["KHẮC CHẾ CÙNG ĐƯỜNG", "theo bảng tay", "26.23", "không theo từng cặp đấu"] {
        assert!(txt.contains(want), "{want} missing in:\n{txt}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Mock LCU: records each request head, answers `body` with 200.
fn mock(body: &'static str, seen: Arc<Mutex<Vec<String>>>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            seen.lock().unwrap().push(String::from_utf8_lossy(&req).to_string());
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

#[test]
fn test_never_write_get_only() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let port = mock(r#""ChampSelect""#, seen.clone());
    let creds = lc_api::LcuCredentials { port: port.to_string(), token: "tok".into(), source: "test".into() };
    let c = lc_api::LcuClient::with_base_url(creds, &format!("http://127.0.0.1:{port}")).unwrap();
    assert_eq!(c.get("/lol-gameflow/v1/gameflow-phase"), Some(json!("ChampSelect")));
    let (phase, d) = read_state(&c, &db(), &mut ReadCache::default());
    assert_eq!(phase.as_deref(), Some("ChampSelect"));
    assert!(d.is_none()); // the mock's "session" is not an object
    let reqs = seen.lock().unwrap().clone();
    assert!(reqs.len() >= 3, "{reqs:?}");
    assert!(reqs.iter().all(|r| r.starts_with("GET ")), "{reqs:?}");
    // this crate's source has no write verbs and no request body anywhere
    let src = [
        include_str!("../src/lib.rs"),
        include_str!("../src/coach.rs"),
        include_str!("../src/analyzer.rs"),
        include_str!("../src/session.rs"),
        include_str!("../src/champ.rs"),
        include_str!("../src/tables.rs"),
    ]
    .concat();
    for verb in [".post(", ".put(", ".patch(", ".delete(", ".head(", ".request(", ".body(", "Method::"] {
        assert!(!src.contains(verb), "{verb}");
    }
}

#[test]
fn test_cmdline_parse() {
    let cmd = r#""C:/x/LeagueClientUx.exe" "--riotclient-auth-token=abc" "--app-port=52180" "--remoting-auth-token=Zx_9-q" "--install-directory=F:/Game""#;
    assert_eq!(lc_api::lcu::parse_cmdline(cmd), Some(("52180".into(), "Zx_9-q".into())));
    assert_eq!(lc_api::lcu::parse_cmdline("nothing"), None);
}

#[test]
fn test_lockfile_fallback() {
    let dir = tmp_dir("lockfile");
    let lf = dir.join("lockfile");
    std::fs::write(&lf, "LeagueClient:1:4242:secret:https").unwrap();
    let found = lc_api::discover_credentials(&[lf.clone()]);
    let want = lc_api::LcuCredentials { port: "4242".into(), token: "secret".into(), source: format!("lockfile {}", lf.display()) };
    assert!(found.contains(&want), "{found:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Replays `tests/golden/draft_coach/*.json` (recorded from Python with `record_golden.py
/// draft_coach`): mini ChampDB, `Analyzer(db)` (tiers/matchups from ~/lol_coach_logs/draft, like
/// the recorder, so record and compare on the same machine), fixed clock.
#[test]
fn draft_coach_golden() {
    let files = lc_core::golden::load_module(env!("CARGO_MANIFEST_DIR"), "draft_coach");
    assert!(!files.is_empty(), "no golden files: run `python tools/record_golden.py draft_coach` first");
    for (path, g) in files.into_iter().filter(|(_, g)| g.setup["kind"] != "render") {
        assert_eq!(g.setup["champdb"], "mini", "{}", path.display());
        let t = Clock::new();
        let mut co = DraftCoach::new(Analyzer::new(ChampDb::mini()), t.boxed());
        co.out_dir = None;
        co.log_lines = false;
        for (i, tick) in g.ticks.iter().enumerate() {
            t.set(tick.input["clock"].as_f64().unwrap());
            let phase = tick.input["phase"].as_str();
            let d = tick.input.get("session").filter(|s| !s.is_null()).map(|s| parse_session(s, &co.az.db, None, None));
            let got: Vec<String> = co.feed(phase, d.as_ref()).into_iter().map(|t| t.text).collect();
            lc_core::golden::assert_lines(&format!("{} tick {i}", g.scenario), &tick.step, &got);
        }
    }
}

/// Replays `render_scenarios.json` (crates/draft/tools/record_render_golden.py): for each session,
/// `render_full` without its timestamp line + counter/short/synergy/gaps text, line by line.
/// Mini ChampDB, default tiers, no matchups (machine independent).
#[test]
fn draft_render_golden() {
    let files = lc_core::golden::load_module(env!("CARGO_MANIFEST_DIR"), "draft_coach");
    let renders: Vec<_> = files.into_iter().filter(|(_, g)| g.setup["kind"] == "render").collect();
    assert!(!renders.is_empty(), "run `python crates/draft/tools/record_render_golden.py` first");
    let az = az();
    let opt = |s: Option<String>| s.unwrap_or_else(|| "None".into());
    for (_, g) in renders {
        for (i, tick) in g.ticks.iter().enumerate() {
            let inp = &tick.input;
            let pickable: Option<Vec<i64>> = inp["pickable"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect());
            let queue = Some(&inp["queue"]).filter(|q| !q.is_null());
            let mut d = parse_session(&inp["session"], &az.db, pickable.as_deref(), queue);
            d.patch = inp["patch"].as_str().map(str::to_string);
            let an = az.analyze(&d);
            let full = render_full(&d, &an, &az);
            let mut got: Vec<String> = full.split_once('\n').map(|x| x.1).unwrap_or("").split('\n').map(str::to_string).collect();
            got.push(format!("counter: {}", opt(lc_draft::analyzer::counter_text(&an, &az, false))));
            got.push(format!("short: {}", opt(lc_draft::analyzer::counter_text(&an, &az, true))));
            got.push(format!("synergy: {}", opt(lc_draft::analyzer::synergy_text(&an, &az))));
            got.push(format!("gaps: {}", opt(lc_draft::analyzer::gaps_text(&an))));
            lc_core::golden::assert_lines(&format!("{} tick {i}", g.scenario), &tick.detect, &got);
        }
    }
}

/// The Rust demo sequence is the recorder's sequence: same sessions as the golden inputs.
#[test]
fn demo_steps_match_golden_inputs() {
    let files = lc_core::golden::load_module(env!("CARGO_MANIFEST_DIR"), "draft_coach");
    let Some((_, g)) = files.iter().find(|(_, g)| g.scenario == "demo_mini_db") else { return };
    let steps = demo_steps(&db());
    assert_eq!(steps.len(), g.ticks.len());
    for ((when, phase, sess), tick) in steps.iter().zip(&g.ticks) {
        assert_eq!(*when, tick.input["clock"].as_f64().unwrap());
        assert_eq!(*phase, tick.input["phase"].as_str().unwrap());
        assert_eq!(sess.clone().unwrap_or(Value::Null), tick.input["session"]);
    }
}

#[test]
fn static_tables_feed_knowledge_in_table_order() {
    let st = tables::static_tables();
    assert_eq!(st.counters[0].0, "TOP");
    assert_eq!(st.counters[0].1, "Darius");
    assert_eq!(st.counters[0].2, "Vayne");
    assert!(st.counters.iter().any(|r| r == &("MIDDLE".into(), "Zed".into(), "Lissandra".into(), "R tự đóng băng, khống chế khi Zed lao vào".into())));
    assert_eq!(st.tiers.len(), 30);
    assert!(st.roles.iter().any(|(n, r)| n == "MonkeyKing" && r == &vec!["JT".to_string()]));
}
