//! Ports of the Python self-tests in lol_coach.py (`run_self_test` 2046, `run_jungle_extension_tests`
//! 2346, `run_support_tests` 2552, `run_selector_tests` 2676) and the two Coach integration tests of
//! test_tip_selector.py. Assertions are literal (`has(tips, parts...)` = any line containing every
//! part). Payloads are `serde_json::Value`s mutated in place exactly like the Python dicts.
//! The golden test (golden.rs) covers exact text; these cover intent.

use lc_coach::consts::*;
use lc_coach::jungle::{predict_path, where_at, EnemyJungle, Sighting};
use lc_coach::pick::pick_advice;
use lc_coach::SrCoach;
use lc_core::{GameSnapshot, Player, Priority};
use lc_ddragon::items::item_name;
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn pl(rid: &str, team: &str, champ: &str, pos: &str, lvl: i64, cs: i64) -> Value {
    json!({"riotId": format!("{rid}#VN2"), "team": team, "championName": champ, "position": pos, "level": lvl,
           "isDead": false, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": cs}})
}

/// Python `_jg_game(t, gold, me_cs, me_lvl, me_champ)` (lol_coach.py line 2327).
pub fn jg_game(t: f64, gold: f64, me_cs: i64, me_lvl: i64, me_champ: &str) -> Value {
    json!({
        "gameData": {"gameTime": t, "gameMode": "CLASSIC", "mapNumber": 11},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": gold},
        "allPlayers": [
            pl("Me", "ORDER", me_champ, "JUNGLE", me_lvl, me_cs),
            pl("Top", "ORDER", "Garen", "TOP", 6, 40), pl("Mid", "ORDER", "Ahri", "MIDDLE", 6, 40),
            pl("Adc", "ORDER", "Jinx", "BOTTOM", 6, 40), pl("Sup", "ORDER", "Lulu", "UTILITY", 5, 5),
            pl("ETop", "CHAOS", "Darius", "TOP", 6, 40), pl("EMid", "CHAOS", "Zed", "MIDDLE", 6, 40),
            pl("EAdc", "CHAOS", "Caitlyn", "BOTTOM", 6, 40), pl("ESup", "CHAOS", "Thresh", "UTILITY", 5, 5),
            pl("EJg", "CHAOS", "Lee Sin", "JUNGLE", 6, 30),
        ],
        "events": {"Events": []},
    })
}

fn jg(t: f64) -> Value {
    jg_game(t, 0.0, 30, 6, "Graves")
}

/// Python `_sup_game(t, gold, me_lvl, me_champ, items, ward)` (lol_coach.py line 2525).
pub fn sup_game(t: f64, gold: f64, me_lvl: i64, me_champ: &str, items: Option<&[i64]>, ward: f64) -> Value {
    let mut me = pl("Me", "ORDER", me_champ, "UTILITY", me_lvl, 5);
    me["scores"]["wardScore"] = json!(ward);
    me["summonerSpells"] = json!({
        "summonerSpellOne": {"displayName": "Tốc Biến", "rawDisplayName": "GeneratedTip_SummonerSpell_SummonerFlash_DisplayName"},
        "summonerSpellTwo": {"displayName": "Kiệt Sức", "rawDisplayName": "GeneratedTip_SummonerSpell_SummonerExhaust_DisplayName"},
    });
    if let Some(items) = items {
        me["items"] = Value::Array(items.iter().map(|i| json!({"itemID": i, "count": 1, "price": 0})).collect());
    }
    json!({
        "gameData": {"gameTime": t, "gameMode": "CLASSIC", "mapNumber": 11},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": gold},
        "allPlayers": [
            me,
            pl("Top", "ORDER", "Garen", "TOP", 6, 40), pl("Mid", "ORDER", "Ahri", "MIDDLE", 6, 40),
            pl("Adc", "ORDER", "Jinx", "BOTTOM", 6, 40), pl("Jg", "ORDER", "Graves", "JUNGLE", 6, 30),
            pl("ETop", "CHAOS", "Darius", "TOP", 6, 40), pl("EMid", "CHAOS", "Zed", "MIDDLE", 6, 40),
            pl("EAdc", "CHAOS", "Caitlyn", "BOTTOM", 6, 40), pl("ESup", "CHAOS", "Thresh", "UTILITY", 5, 5),
            pl("EJg", "CHAOS", "Lee Sin", "JUNGLE", 6, 30),
        ],
        "events": {"Events": []},
    })
}

fn sup(t: f64) -> Value {
    sup_game(t, 0.0, 6, "Leona", None, 0.0)
}

/// Python `_lane_game(t, me_pos, me_lvl, opp_lvl, k, d)` (lol_coach.py line 2661).
fn lane_game(t: f64, me_pos: &str, me_lvl: i64, opp_lvl: i64, k: i64, d: i64) -> Value {
    let cs = (t / 10.0) as i64;
    let mut me = pl("Me", "ORDER", "Ahri", me_pos, me_lvl, cs);
    me["scores"]["kills"] = json!(k);
    me["scores"]["deaths"] = json!(d);
    json!({
        "gameData": {"gameTime": t, "gameMode": "CLASSIC", "mapNumber": 11},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 0.0},
        "allPlayers": [me, pl("Top", "ORDER", "Garen", "TOP", 6, cs), pl("EMid", "CHAOS", "Zed", "MIDDLE", opp_lvl, cs),
                       pl("ETop", "CHAOS", "Darius", "TOP", 6, cs), pl("EJg", "CHAOS", "Lee Sin", "JUNGLE", 6, cs)],
        "events": {"Events": []},
    })
}

fn lane(t: f64) -> Value {
    lane_game(t, "MIDDLE", 6, 6, 0, 0)
}

fn snap(v: &Value) -> GameSnapshot {
    GameSnapshot::from_value(v.clone()).unwrap()
}

/// Python `_live_coach(habits)`.
fn live(habits: &[&str]) -> SrCoach {
    SrCoach::for_test(habits.iter().map(|s| s.to_string()).collect())
}

/// Python `Coach(habits=...)` (not attached: first poll >= 60 s runs the catch-up).
fn fresh(habits: &[&str]) -> SrCoach {
    let mut c = SrCoach::new(Some(habits.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>()));
    c.write_status = false;
    c
}

fn say(c: &mut SrCoach, g: &Value) -> Vec<String> {
    c.detect_text(&snap(g))
}

/// Python `has(tips, *parts)`.
fn has(tips: &[String], parts: &[&str]) -> bool {
    tips.iter().any(|x| parts.iter().all(|p| x.contains(p)))
}

fn set_t(g: &mut Value, t: f64) {
    g["gameData"]["gameTime"] = json!(t);
}

/// Python `dict.update` on a JSON object.
fn upd(v: &mut Value, with: Value) {
    for (k, x) in with.as_object().unwrap() {
        v[k] = x.clone();
    }
}

fn ev(v: Value) -> Value {
    v
}

fn push_ev(g: &mut Value, e: Value) {
    g["events"]["Events"].as_array_mut().unwrap().push(e);
}

const SURE: &str = "chắc chắn";

#[test]
fn fixtures_parse() {
    let j = snap(&jg(400.0));
    assert_eq!(j.me().unwrap().position, "JUNGLE");
    let s = snap(&sup_game(40.0, 0.0, 1, "Leona", Some(&[3865]), 0.0));
    assert_eq!(s.me().unwrap().items.as_ref().unwrap()[0].item_id, 3865);
    assert_eq!(s.me().unwrap().spell_raw_names().len(), 2);
}

// ---- run_self_test (lol_coach.py line 2046) ----

#[test]
fn self_test_mid_lane_intro_gold_dragon_fed() {
    let mut c = live(&["mid_death_cluster", "mid_cs_drop", "low_kp"]);
    let mut base = json!({
        "gameData": {"gameTime": 255.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 1350.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Ahri", "position": "MIDDLE", "isDead": false, "scores": {"kills": 1, "deaths": 0, "assists": 0, "creepScore": 22}},
            {"riotId": "Enemy#VN2", "team": "CHAOS", "championName": "Zed", "position": "MIDDLE", "isDead": false, "scores": {"kills": 4, "deaths": 0, "assists": 0, "creepScore": 30}},
        ],
        "events": {"Events": []},
    });
    let tips = say(&mut c, &base);
    for part in ["Đánh Ahri", "Gặp Zed", "1350 vàng", "Đầu trận:", "Khái niệm macro:", "Còn 45 giây ra Rồng", "Zed đã có 4 mạng"] {
        assert!(has(&tips, &[part]), "{part}: {tips:?}");
    }
    set_t(&mut base, 305.0);
    base["allPlayers"][0]["scores"]["deaths"] = json!(1);
    let tips = say(&mut c, &base);
    assert!(has(&tips, &["CS đang"]), "{tips:?}");
    set_t(&mut base, 360.0);
    base["allPlayers"][0]["scores"]["deaths"] = json!(2);
    let tips = say(&mut c, &base);
    assert!(has(&tips, &["Chết 2 mạng"]), "{tips:?}");
    assert!(has(&tips, &["Vừa hồi sinh đừng chạy lại chỗ cũ"]), "{tips:?}");
    set_t(&mut base, 610.0);
    base["allPlayers"][1]["isDead"] = json!(true);
    base["allPlayers"].as_array_mut().unwrap().push(json!({"riotId": "Enemy2#VN2", "team": "CHAOS", "championName": "Lux", "isDead": true, "scores": {"kills": 0, "deaths": 1, "assists": 0, "creepScore": 10}}));
    let tips = say(&mut c, &base);
    assert!(has(&tips, &["Địch đang chết 2 người"]), "{tips:?}");
    assert!(has(&tips, &["Đẩy lính vào trụ địch rồi biến về"]), "{tips:?}");
    set_t(&mut base, 905.0);
    let tips = say(&mut c, &base);
    assert!(has(&tips, &["Cảnh báo thói quen cũ:"]), "{tips:?}");
    assert!(c.summary_text().contains("Ván sau tập trung:"));
}

#[test]
fn self_test_farm_denied_and_enemy_items() {
    let mut deny = json!({
        "gameData": {"gameTime": 600.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 500.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Jhin", "position": "BOTTOM", "isDead": false, "scores": {"kills": 0, "deaths": 1, "assists": 0, "creepScore": 40}},
            {"riotId": "Opp#VN2", "team": "CHAOS", "championName": "Caitlyn", "position": "BOTTOM", "isDead": false, "scores": {"kills": 2, "deaths": 0, "assists": 0, "creepScore": 70}},
        ],
        "events": {"Events": []},
    });
    let mut c3 = live(&[]);
    deny["allPlayers"][1]["items"] = json!([{"price": 2600}, {"price": 3000}]);
    let tips = say(&mut c3, &deny);
    assert!(has(&tips, &["2 món"]), "{tips:?}");
    set_t(&mut deny, 730.0);
    deny["allPlayers"][0]["scores"]["creepScore"] = json!(48);
    deny["allPlayers"][1]["scores"]["creepScore"] = json!(95);
    let tips = say(&mut c3, &deny);
    assert!(has(&tips, &["phá farm liên tục"]), "{tips:?}");
    // summary after a death cluster
    set_t(&mut deny, 780.0);
    deny["allPlayers"][0]["scores"]["deaths"] = json!(3);
    say(&mut c3, &deny);
    let summ = c3.summary_text();
    assert!(summ.contains("Chết ở phút:"), "{summ}");
    assert!(summ.contains("lính/phút"), "{summ}");
    assert!(summ.contains("Chết dồn cụm"), "{summ}");
}

#[test]
fn self_test_events_and_ganks() {
    let gank = json!({
        "gameData": {"gameTime": 400.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 0.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Ahri", "position": "MIDDLE", "isDead": false, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 50}},
            {"riotId": "Ally#VN2", "team": "ORDER", "championName": "Garen", "position": "TOP", "isDead": true, "scores": {"kills": 0, "deaths": 1, "assists": 0, "creepScore": 30}},
            {"riotId": "Jg#VN2", "team": "CHAOS", "championName": "LeeSin", "position": "JUNGLE", "isDead": false, "scores": {"kills": 0, "deaths": 0, "assists": 1, "creepScore": 20}},
        ],
        "events": {"Events": [{"EventID": 99, "EventName": "Kill", "EventTime": 399.0, "KillerName": "Enemy#VN2", "VictimName": "Ally#VN2", "Assisters": ["Jg#VN2"]}]},
    });
    let tips = say(&mut live(&[]), &gank);
    assert!(tips.iter().any(|x| x.contains("Rừng địch LeeSin") && x.contains("đường trên")), "{tips:?}");

    let over = json!({
        "gameData": {"gameTime": 800.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 0.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Jhin", "position": "BOTTOM", "level": 9, "isDead": true, "scores": {"kills": 3, "deaths": 1, "assists": 2, "creepScore": 70}},
            {"riotId": "Ally#VN2", "team": "ORDER", "championName": "Lulu", "position": "UTILITY", "level": 8, "isDead": false, "scores": {"kills": 1, "deaths": 0, "assists": 4, "creepScore": 6}},
        ],
        "events": {"Events": [{"EventID": 1, "EventName": "Kill", "EventTime": 790.0, "KillerName": "Me#VN2", "VictimName": "Opp#VN2", "Assisters": []}]},
    });
    let tips = say(&mut live(&[]), &over);
    assert!(has(&tips, &["ăn mạng xong lại chết"]), "{tips:?}");

    let mut tf = json!({
        "gameData": {"gameTime": 900.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 0.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Jhin", "position": "BOTTOM", "level": 11, "isDead": false, "scores": {"kills": 2, "deaths": 1, "assists": 2, "creepScore": 100}},
            {"riotId": "Ally#VN2", "team": "ORDER", "championName": "Garen", "position": "TOP", "level": 11, "isDead": false, "scores": {"kills": 2, "deaths": 1, "assists": 1, "creepScore": 90}},
            {"riotId": "AllySup#VN2", "team": "ORDER", "championName": "Lulu", "position": "UTILITY", "level": 9, "isDead": true, "scores": {"kills": 0, "deaths": 2, "assists": 3, "creepScore": 8}},
            {"riotId": "E1#VN2", "team": "CHAOS", "championName": "Zed", "position": "MIDDLE", "level": 11, "isDead": true, "scores": {"kills": 3, "deaths": 2, "assists": 0, "creepScore": 95}},
            {"riotId": "E2#VN2", "team": "CHAOS", "championName": "Malphite", "position": "TOP", "level": 11, "isDead": true, "scores": {"kills": 1, "deaths": 2, "assists": 1, "creepScore": 90}},
            {"riotId": "E3#VN2", "team": "CHAOS", "championName": "Jinx", "position": "BOTTOM", "level": 11, "isDead": false, "scores": {"kills": 4, "deaths": 0, "assists": 1, "creepScore": 110}},
        ],
        "events": {"Events": [{"EventID": 7, "EventName": "Kill", "EventTime": 896.0, "KillerName": "Ally#VN2", "VictimName": "E1#VN2", "Assisters": []}]},
    });
    let mut c5 = live(&[]);
    let tips = say(&mut c5, &tf);
    assert!(has(&tips, &["Team đang đánh nhau và đang hơn người"]), "{tips:?}");
    c5.last_fight_ping = -999.0;
    set_t(&mut tf, 1000.0);
    tf["events"]["Events"] = json!([{"EventID": 8, "EventName": "Kill", "EventTime": 996.0, "KillerName": "Me#VN2", "VictimName": "E3#VN2", "Assisters": []}]);
    for p in tf["allPlayers"].as_array_mut().unwrap() {
        p["isDead"] = json!(false);
    }
    let tips = say(&mut c5, &tf);
    assert!(has(&tips, &["đang đánh nhau. Ở gần thì vào cùng"]), "teamfight even call miss {tips:?}");

    // support in the base self-test: vision instead of CS, ADC CS gap, support summary
    let sup = json!({
        "gameData": {"gameTime": 600.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 500.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Lulu", "position": "UTILITY", "level": 6, "isDead": false, "scores": {"kills": 0, "deaths": 0, "assists": 5, "creepScore": 6, "wardScore": 3.0}},
            {"riotId": "Adc#VN2", "team": "ORDER", "championName": "Jinx", "position": "BOTTOM", "level": 7, "isDead": false, "scores": {"kills": 1, "deaths": 0, "assists": 0, "creepScore": 40}},
            {"riotId": "OppSup#VN2", "team": "CHAOS", "championName": "Thresh", "position": "UTILITY", "level": 8, "isDead": false, "scores": {"kills": 0, "deaths": 1, "assists": 2, "creepScore": 9}},
            {"riotId": "OppAdc#VN2", "team": "CHAOS", "championName": "Caitlyn", "position": "BOTTOM", "level": 8, "isDead": false, "scores": {"kills": 2, "deaths": 0, "assists": 0, "creepScore": 80}},
        ],
        "events": {"Events": []},
    });
    let mut c4 = live(&[]);
    let tips = say(&mut c4, &sup);
    assert!(!has(&tips, &["CS đang"]), "{tips:?}");
    assert!(!has(&tips, &["thua 2 cấp"]), "{tips:?}");
    assert!(has(&tips, &["Tầm nhìn", "mỗi phút"]), "{tips:?}");
    assert!(has(&tips, &["ADC mình kém"]), "{tips:?}");
    let summ = c4.summary_text();
    assert!(summ.contains("Tầm nhìn/phút") && !summ.contains("CS/phút"), "{summ}");

    assert!(pick_advice(&["Ornn".into(), "Sion".into()]).unwrap().contains("nhiều tank"));
    assert!(pick_advice(&["Tahm Kench".into(), "Malphite".into()]).unwrap().contains("nhiều tank"));
    assert!(pick_advice(&["Dr. Mundo".into()]).unwrap().contains("hồi máu"));
    assert!(pick_advice(&["Soraka".into()]).unwrap().contains("hồi máu"));
    assert!(pick_advice(&["Zed".into(), "Lux".into(), "Jinx".into(), "Ahri".into()]).unwrap().contains("mỏng"));
    assert!(pick_advice(&[]).is_none());
}

fn self_test_jg_payload() -> Value {
    json!({
        "gameData": {"gameTime": 170.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 0.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Graves", "position": "JUNGLE", "level": 3, "isDead": false, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 12}},
            {"riotId": "Top#VN2", "team": "ORDER", "championName": "Garen", "position": "TOP", "level": 5, "isDead": false, "scores": {"kills": 2, "deaths": 0, "assists": 0, "creepScore": 30}},
            {"riotId": "Mid#VN2", "team": "ORDER", "championName": "Ahri", "position": "MIDDLE", "level": 4, "isDead": false, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 25}},
            {"riotId": "Adc#VN2", "team": "ORDER", "championName": "Jinx", "position": "BOTTOM", "level": 3, "isDead": false, "scores": {"kills": 0, "deaths": 1, "assists": 0, "creepScore": 20}},
            {"riotId": "ETop#VN2", "team": "CHAOS", "championName": "Darius", "position": "TOP", "level": 3, "isDead": false, "scores": {"kills": 0, "deaths": 2, "assists": 0, "creepScore": 22}},
            {"riotId": "EMid#VN2", "team": "CHAOS", "championName": "Zed", "position": "MIDDLE", "level": 4, "isDead": false, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 25}},
            {"riotId": "EAdc#VN2", "team": "CHAOS", "championName": "Caitlyn", "position": "BOTTOM", "level": 4, "isDead": false, "scores": {"kills": 1, "deaths": 0, "assists": 0, "creepScore": 28}},
            {"riotId": "EJg#VN2", "team": "CHAOS", "championName": "Lee Sin", "position": "JUNGLE", "level": 3, "isDead": false, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 14}},
        ],
        "events": {"Events": []},
    })
}

#[test]
fn self_test_jungle_opening_timers_objectives() {
    let mut jg = self_test_jg_payload();
    let mut c6 = live(&[]);
    let tj = say(&mut c6, &jg);
    assert!(has(&tj, &["Rừng Graves"]), "{tj:?}");
    assert!(has(&tj, &["Trừng Phạt:"]), "{tj:?}");
    assert!(has(&tj, &["Cấp 3 rồi"]), "{tj:?}");
    assert!(has(&tj, &["Mở màn: chọn hướng dọn rừng"]), "{tj:?}");
    assert!(!has(&tj, &["tập trung last hit"]), "{tj:?}");
    assert!(!has(&tj, &["rừng địch sắp dọn xong"]), "{tj:?}");
    set_t(&mut jg, 215.0);
    let tj = say(&mut c6, &jg);
    assert!(has(&tj, &["Cua sông ra lúc 3:30"]), "{tj:?}");
    assert!(has(&tj, &["Ưu tiên gank đường trên", "Garen"]), "{tj:?}");
    assert!(has(&tj, &["giây ra Rồng", "giữ Trừng Phạt"]), "{tj:?}");

    // enemy jungler dies while Dragon is up (ChampionKill = real live API event name)
    set_t(&mut jg, 400.0);
    jg["activePlayer"]["currentGold"] = json!(1400.0);
    upd(&mut jg["allPlayers"][7], json!({"isDead": true, "respawnTimer": 12.0}));
    upd(&mut jg["allPlayers"][0]["scores"], json!({"kills": 1, "creepScore": 15}));
    jg["allPlayers"][1]["scores"]["kills"] = json!(3);
    jg["events"]["Events"] = json!([{"EventID": 1, "EventName": "ChampionKill", "EventTime": 398.0, "KillerName": "Me", "VictimName": "EJg", "Assisters": []}]);
    let tj = say(&mut c6, &jg);
    assert!(has(&tj, &["Rừng địch Lee Sin vừa chết", "12 giây", "Ăn Rồng ngay"]), "{tj:?}");
    assert!(has(&tj, &["Dọn nốt bãi gần rồi biến về"]), "{tj:?}");
    assert!(has(&tj, &["CS rừng đang"]), "{tj:?}");

    // objective events: we take Dragon, enemy takes grubs (3 HordeKill -> spoken once)
    set_t(&mut jg, 520.0);
    jg["activePlayer"]["currentGold"] = json!(0.0);
    upd(&mut jg["allPlayers"][7], json!({"isDead": false, "respawnTimer": 0.0}));
    for e in [
        json!({"EventID": 2, "EventName": "DragonKill", "EventTime": 430.0, "KillerName": "Me", "DragonType": "Fire", "Stolen": "False"}),
        json!({"EventID": 3, "EventName": "HordeKill", "EventTime": 500.0, "KillerName": "EJg"}),
        json!({"EventID": 4, "EventName": "HordeKill", "EventTime": 502.0, "KillerName": "EJg"}),
        json!({"EventID": 5, "EventName": "HordeKill", "EventTime": 504.0, "KillerName": "EJg"}),
        json!({"EventID": 6, "EventName": "ChampionKill", "EventTime": 515.0, "KillerName": "EAdc", "VictimName": "Adc", "Assisters": ["EJg"]}),
    ] {
        push_ev(&mut jg, e);
    }
    let tj = say(&mut c6, &jg);
    assert!(has(&tj, &["Team mình lấy Rồng", "12:10"]), "{tj:?}");
    assert_eq!(tj.iter().filter(|x| x.contains("Địch lấy Bọ Hư Không")).count(), 1, "{tj:?}");
    assert!(has(&tj, &["Rừng địch Lee Sin vừa gank đường dưới", "phía trên"]), "{tj:?}");
    let summ = c6.summary_text();
    assert!(summ.contains("Rừng: mục tiêu (mình-địch) Rồng 1-0, Bọ 0-3"), "{summ}");
    assert!(summ.contains("Tham gia giao tranh:"), "{summ}");
    assert!(summ.contains("Nhịp farm rừng chậm"), "{summ}");

    // soul point then Elder timer
    let mut c7 = live(&[]);
    jg["events"]["Events"] = Value::Array(
        [300.0, 700.0, 1100.0]
            .iter()
            .enumerate()
            .map(|(i, at)| json!({"EventID": 10 + i, "EventName": "DragonKill", "EventTime": at, "KillerName": "EJg", "DragonType": "Fire"}))
            .collect(),
    );
    set_t(&mut jg, 1325.0);
    let tj = say(&mut c7, &jg);
    assert!(has(&tj, &["Rồng linh hồn của địch"]), "{tj:?}");
    push_ev(&mut jg, json!({"EventID": 20, "EventName": "DragonKill", "EventTime": 1400.0, "KillerName": "EJg", "DragonType": "Fire"}));
    set_t(&mut jg, 1690.0);
    let tj = say(&mut c7, &jg);
    assert!(has(&tj, &["Còn 70 giây ra Rồng Ngàn Tuổi", "cả team"]), "{tj:?}");
}

#[test]
fn self_test_attach_mid_game_is_silent_about_past() {
    // `mid` = the jungle payload after the soul/Elder block of run_self_test
    let mut mid = self_test_jg_payload();
    upd(&mut mid["allPlayers"][7], json!({"isDead": false, "respawnTimer": 0.0}));
    upd(&mut mid["allPlayers"][0]["scores"], json!({"kills": 1, "creepScore": 15}));
    mid["allPlayers"][1]["scores"]["kills"] = json!(3);
    set_t(&mut mid, 845.0);
    mid["activePlayer"]["currentGold"] = json!(2500.0);
    upd(&mut mid["allPlayers"][0]["scores"], json!({"kills": 2, "deaths": 3, "assists": 4, "creepScore": 40}));
    mid["allPlayers"][4]["scores"]["kills"] = json!(6);
    mid["events"]["Events"] = json!([
        {"EventID": 0, "EventName": "GameStart", "EventTime": 0.0},
        {"EventID": 1, "EventName": "ChampionKill", "EventTime": 200.0, "KillerName": "EAdc", "VictimName": "Adc", "Assisters": ["EJg"]},
        {"EventID": 2, "EventName": "ChampionKill", "EventTime": 300.0, "KillerName": "ETop", "VictimName": "Me", "Assisters": []},
        {"EventID": 3, "EventName": "ChampionKill", "EventTime": 330.0, "KillerName": "EMid", "VictimName": "Me", "Assisters": []},
        {"EventID": 4, "EventName": "DragonKill", "EventTime": 360.0, "KillerName": "EJg", "DragonType": "Fire"},
        {"EventID": 5, "EventName": "ChampionKill", "EventTime": 500.0, "KillerName": "Me", "VictimName": "EJg", "Assisters": []},
        {"EventID": 6, "EventName": "HordeKill", "EventTime": 520.0, "KillerName": "Me"},
        {"EventID": 7, "EventName": "HordeKill", "EventTime": 522.0, "KillerName": "Me"},
        {"EventID": 8, "EventName": "HordeKill", "EventTime": 524.0, "KillerName": "Me"},
        {"EventID": 9, "EventName": "TurretKilled", "EventTime": 600.0, "TurretKilled": "Turret_T2_R_03_A", "KillerName": "ETop"},
        {"EventID": 10, "EventName": "DragonKill", "EventTime": 700.0, "KillerName": "Me", "DragonType": "Water"},
        {"EventID": 11, "EventName": "ChampionKill", "EventTime": 800.0, "KillerName": "EJg", "VictimName": "Top", "Assisters": []},
        {"EventID": 12, "EventName": "ChampionKill", "EventTime": 838.0, "KillerName": "ETop", "VictimName": "Me", "Assisters": []},
    ]);
    let mut c8 = fresh(&["mid_death_cluster", "low_kp"]);
    let t_att = say(&mut c8, &mid);
    assert_eq!(t_att, vec!["Đã kết nối, trận đang ở phút 14. Sứ Giả ra lúc 15:00.".to_string()]);
    let mine = &c8.obj_taken["mine"];
    assert_eq!((mine.len(), mine["HordeKill"], mine["DragonKill"]), (2, 3, 1), "{:?}", c8.obj_taken);
    let theirs = &c8.obj_taken["theirs"];
    assert_eq!((theirs.len(), theirs["DragonKill"]), (1, 1), "{:?}", c8.obj_taken);
    assert_eq!(c8.enemy_jg_seen, Some((800.0, "top".to_string())));
    // tracker seeded silently from history
    assert_eq!(c8.ejg.confirmed, Some((800.0, "đường trên".to_string(), "top".to_string())));
    assert!(c8.death_times.is_empty() && c8.prev_deaths == 3, "{:?}", c8.death_times);
    assert_eq!(c8.seen_events.len(), 13);
    assert_eq!(c8.objective_lost_while_dead, 0);
    let past = [
        "Địch lấy", "Team mình lấy", "vừa gank", "vừa chết", "Chết 2 mạng", "Khái niệm macro", "Mở màn", "Đầu trận", "Cấp 3",
        "Cua sông", "Trừng Phạt:", "đã có 6 mạng", "thói quen cũ", "vàng",
    ];
    set_t(&mut mid, 850.0);
    let t_after = say(&mut c8, &mid);
    assert!(!t_after.iter().any(|x| past.iter().any(|k| x.contains(k))), "{t_after:?}");
    // something new after attach is spoken
    set_t(&mut mid, 860.0);
    upd(&mut mid["allPlayers"][7], json!({"isDead": true, "respawnTimer": 20.0}));
    push_ev(&mut mid, json!({"EventID": 13, "EventName": "ChampionKill", "EventTime": 856.0, "KillerName": "Mid", "VictimName": "EJg", "Assisters": ["Me"]}));
    let t_new = say(&mut c8, &mid);
    assert!(has(&t_new, &["Rừng địch Lee Sin vừa chết"]), "{t_new:?}");
    push_ev(&mut mid, json!({"EventID": 14, "EventName": "ChampionKill", "EventTime": 862.0, "KillerName": "EMid", "VictimName": "Me", "Assisters": []}));
    mid["allPlayers"][0]["scores"]["deaths"] = json!(4);
    set_t(&mut mid, 865.0);
    say(&mut c8, &mid);
    assert_eq!(c8.death_times, vec![865.0]);
    // early first poll (< CATCHUP_MIN_T) keeps normal opening flow
    let mut early = self_test_jg_payload();
    set_t(&mut early, 40.0);
    assert!(has(&say(&mut fresh(&[]), &early), &["Mở màn"]));
    // victim jungler -> killer's lane
    assert_eq!(c8.ejg.confirmed, Some((856.0, "đường giữa".to_string(), "mid".to_string())));
}

// ---- run_jungle_extension_tests (lol_coach.py line 2346) ----
const ME: usize = 0;
const TOP: usize = 1;
const MID: usize = 2;
const ETOP: usize = 5;
const ESUP: usize = 8;
const EJG: usize = 9;

#[test]
fn jungle_gank_cases() {
    let mut g = jg(400.0);
    upd(&mut g["allPlayers"][MID], json!({"level": 7}));
    g["allPlayers"][MID]["scores"]["kills"] = json!(1);
    let tips = say(&mut live(&[]), &g);
    assert!(has(&tips, &["Ưu tiên gank đường giữa", "Ahri"]), "{tips:?}");
    assert!(has(&tips, &["Cấp 6 rồi, nhớ nâng chiêu cuối", "cửa gank"]), "{tips:?}");
    let mut g = jg(400.0);
    upd(&mut g["allPlayers"][MID], json!({"level": 8}));
    g["allPlayers"][MID]["scores"]["kills"] = json!(3);
    assert!(has(&say(&mut live(&[]), &g), &["Có thể lặn trụ đường giữa"]), "dive miss");
    let mut g = jg(400.0);
    g["allPlayers"][ESUP]["isDead"] = json!(true);
    assert!(has(&say(&mut live(&[]), &g), &["Hỗ trợ địch Thresh đang chết", "gank đường dưới"]), "bot double-kill window miss");
    let mut g = jg(400.0);
    upd(&mut g["allPlayers"][TOP], json!({"isDead": true, "respawnTimer": 8.0}));
    assert!(has(&say(&mut live(&[]), &g), &["Darius đang đẩy vào trụ", "Garen"]), "overextended top miss");
    let mut g = jg(400.0);
    g["allPlayers"][TOP]["scores"]["deaths"] = json!(3);
    g["allPlayers"][ETOP]["scores"]["kills"] = json!(3);
    assert!(has(&say(&mut live(&[]), &g), &["Garen ở đường trên đang thua", "Phục bụi gần trụ nhà"]), "counter-gank cover miss");
    // reverse gank: enemy jungler shown bot -> top gank gets the safety note; then failed-gank etiquette
    let mut cg = live(&[]);
    let mut g = jg(400.0);
    g["events"]["Events"] = json!([{"EventID": 1, "EventName": "ChampionKill", "EventTime": 396.0, "KillerName": "EAdc", "VictimName": "Adc", "Assisters": ["EJg"]}]);
    let tips = say(&mut cg, &g);
    assert!(has(&tips, &["Rừng địch Lee Sin vừa gank đường dưới", "4 giây trước"]), "{tips:?}");
    set_t(&mut g, 405.0);
    g["allPlayers"][TOP]["scores"]["kills"] = json!(2);
    let tips = say(&mut cg, &g);
    assert!(has(&tips, &["Ưu tiên gank đường trên", "lần cuối ở đường dưới", "phía này an toàn hơn"]), "{tips:?}");
    set_t(&mut g, 455.0);
    assert!(has(&say(&mut cg, &g), &["Nếu gank đường trên vừa rồi không ra mạng", "dọn bãi gần nhất"]), "failed gank miss");
    // objective trade -> gank the other side
    set_t(&mut g, 470.0);
    push_ev(&mut g, json!({"EventID": 2, "EventName": "DragonKill", "EventTime": 466.0, "KillerName": "EJg", "DragonType": "Fire", "Assisters": []}));
    assert!(has(&say(&mut cg, &g), &["Địch lấy Rồng", "gank đường trên lúc này an toàn hơn"]), "objective trade gank miss");
}

#[test]
fn jungle_farm_pace_and_backs() {
    let mut cf = live(&[]);
    let tips = say(&mut cf, &jg_game(230.0, 0.0, 8, 3, "Graves"));
    assert!(has(&tips, &["Vòng rừng đầu chậm", "mới 8 lính"]), "{tips:?}");
    assert!(has(&tips, &["lộ trình gợi ý dọn đủ 6 bãi: Đỏ, Đá, Chim, Sói, Xanh, Ếch", "phe xanh"]), "{tips:?}");
    assert!(has(&tips, &["Kiểu gank đấu sĩ"]), "{tips:?}");
    assert!(has(&say(&mut cf, &jg_game(610.0, 0.0, 30, 6, "Graves")), &["CS rừng đang", "phút 10 chuẩn khoảng 56"]), "cs checkpoint miss");
    assert!(has(&say(&mut live(&[]), &jg_game(500.0, 1500.0, 30, 6, "Graves")), &["Đã ở ngoài 8 phút", "biến về"]), "back timing miss");
    assert!(has(&say(&mut live(&[]), &jg_game(180.0, 1200.0, 30, 3, "Graves")), &["Còn 120 giây ra Rồng", "biến về ngay"]), "objective back miss");
    let mut g = jg(400.0);
    g["activePlayer"]["championStats"] = json!({"currentHealth": 100.0, "maxHealth": 1000.0});
    assert!(has(&say(&mut live(&[]), &g), &["Máu còn 10%", "Đừng gank"]), "low hp back miss");
    // a back (gold spent) resets the out-of-base clock
    let mut cb = live(&[]);
    say(&mut cb, &jg_game(500.0, 900.0, 30, 6, "Graves"));
    say(&mut cb, &jg_game(505.0, 100.0, 30, 6, "Graves"));
    assert_eq!(cb.last_back_t, 505.0);
}

#[test]
fn jungle_enemy_tracker_evidence() {
    let mut ct = live(&[]);
    let mut g = jg(400.0);
    say(&mut ct, &g);
    let cases = [
        (json!({"EventName": "ChampionKill", "KillerName": "EJg", "VictimName": "Mid", "Assisters": []}), "đường giữa"),
        (json!({"EventName": "ChampionKill", "KillerName": "Top", "VictimName": "EJg", "Assisters": []}), "đường trên"),
        (json!({"EventName": "ChampionKill", "KillerName": "EAdc", "VictimName": "Sup", "Assisters": ["EJg"]}), "đường dưới"),
        (json!({"EventName": "DragonKill", "KillerName": "EAdc", "Assisters": ["EJg"], "DragonType": "Water"}), "hố Rồng"),
        (json!({"EventName": "HordeKill", "KillerName": "EJg"}), "hố Baron/Sứ Giả"),
        (json!({"EventName": "TurretKilled", "TurretKilled": "Turret_T1_L_03_A", "KillerName": "Minion_T200L", "Assisters": ["EJg"]}), "trụ đường trên"),
        (json!({"EventName": "InhibKilled", "InhibKilled": "Barracks_T1_R1", "KillerName": "EAdc", "Assisters": ["EJg"]}), "nhà lính đường dưới"),
    ];
    let mut now = 400.0;
    for (i, (e, where_)) in cases.into_iter().enumerate() {
        now += 10.0;
        let mut e = ev(e);
        e["EventID"] = json!(100 + i);
        e["EventTime"] = json!(now - 3.0);
        let name = e["EventName"].as_str().unwrap().to_string();
        push_ev(&mut g, e);
        set_t(&mut g, now);
        let tips = say(&mut ct, &g);
        assert_eq!(ct.ejg.answer(now), (where_.to_string(), Some(3), SURE.to_string()), "{name}");
        if name == "TurretKilled" {
            assert!(has(&tips, &["Rừng địch Lee Sin vừa lộ ở trụ đường trên, 3 giây trước"]), "{tips:?}");
        }
    }
    // respawn -> base, then unknown
    g["allPlayers"][EJG]["isDead"] = json!(true);
    now += 10.0;
    set_t(&mut g, now);
    say(&mut ct, &g);
    g["allPlayers"][EJG]["isDead"] = json!(false);
    now += 10.0;
    set_t(&mut g, now);
    assert!(has(&say(&mut ct, &g), &["Rừng địch Lee Sin vừa hồi sinh"]), "respawn speech miss");
    assert_eq!(ct.ejg.answer(now).0, "căn cứ/gần suối");
    assert_eq!(ct.ejg.answer(now + 30.0).0, "đã rời căn cứ, chưa rõ phía");
    // CS jump -> farming, side unknown; then a CS stall -> maybe in a lane (weak) + spoken warning
    g["allPlayers"][EJG]["scores"]["creepScore"] = json!(40);
    now += 30.0;
    set_t(&mut g, now);
    say(&mut ct, &g);
    assert_eq!(ct.ejg.answer(now), ("đang farm rừng, chưa rõ phía".to_string(), Some(0), "thấp".to_string()));
    now += 50.0;
    set_t(&mut g, now);
    assert!(has(&say(&mut ct, &g), &["CS rừng địch đứng 50 giây", "khả năng đang ở một đường"]), "stall miss");
    assert!(ct.ejg.answer(now).0.starts_with("có thể đang ở một đường"));
    let ans = ct.jungle_answer();
    assert!(ans.starts_with("Rừng địch Lee Sin:") && ans.contains("0/0/0, cấp 6"), "{ans}");
    // staleness reminder in a quiet step
    let mut cs = live(&[]);
    let mut g = jg_game(700.0, 0.0, 100, 6, "Graves");
    g["events"]["Events"] = json!([{"EventID": 1, "EventName": "DragonKill", "EventTime": 690.0, "KillerName": "EJg", "DragonType": "Fire", "Assisters": []}]);
    say(&mut cs, &g);
    set_t(&mut g, 790.0);
    g["allPlayers"][EJG]["scores"]["creepScore"] = json!(45);
    let tips = say(&mut cs, &g);
    assert!(!tips.is_empty() && tips[0].starts_with("Mất dấu rừng địch 100 giây, lần cuối ở hố Rồng"), "{tips:?}");
    assert_eq!(tips.len(), 1, "low-priority line is said alone: {tips:?}");
}

#[test]
fn jungle_meta_path_prediction() {
    let (go, gc) = (predict_path("Graves", "ORDER"), predict_path("Graves", "CHAOS"));
    assert_eq!((go.end_side.as_str(), gc.end_side.as_str()), ("top", "bot"));
    assert!(go.order == gc.order && go.order[0] == "red");
    let am = predict_path("Amumu", "ORDER");
    assert!(am.order[0] == "blue" && am.order != go.order && am.end_side == "bot", "{:?}", am.order);
    let unk = predict_path("Zzzz", "CHAOS");
    let full_red: Vec<String> = route_order("full", "red").unwrap().iter().map(|s| s.to_string()).collect();
    assert!(!unk.known && unk.order == full_red);
    assert_eq!(where_at(&go, 95.0), ("bãi Đỏ".to_string(), "bot".to_string()));
    let tips = say(&mut live(&[]), &jg_game(40.0, 0.0, 30, 6, "Zzzz"));
    assert!(has(&tips, &["Chưa có dữ liệu riêng cho tướng này, dùng lộ trình chung"]), "{tips:?}");
    assert!(has(&tips, &["Dự đoán theo meta: rừng địch Lee Sin (phe đỏ) thường bắt đầu Đỏ rồi Xanh"]), "{tips:?}");
    let mut ci = live(&[]);
    say(&mut ci, &jg(40.0));
    assert!(has(&say(&mut ci, &jg_game(110.0, 0.0, 30, 1, "Graves")), &["bãi Ếch của địch dự kiến còn nguyên"]), "invade window miss");
    // contradicting evidence lowers confidence, a confirmed sighting re-anchors
    let p: Player = serde_json::from_value(json!({"championName": "Graves", "team": "CHAOS", "scores": {"creepScore": 0}})).unwrap();
    let mut ej = EnemyJungle::new();
    ej.bind(&p);
    assert!(ej.meta_conf == 3 && ej.meta_now(100.0).contains("lúc này có thể đang ở"), "{}", ej.meta_now(100.0));
    ej.record(Sighting::new(120.0, "đường trên", "top", CONF_SURE, "kill"));
    assert_eq!(ej.meta_conf, 2);
    assert!(ej.meta_now(130.0).starts_with("neo theo lần lộ ở đường trên lúc 2:00"), "{}", ej.meta_now(130.0));
    let mut ej2 = EnemyJungle::new();
    let p2: Player = serde_json::from_value(json!({"championName": "Graves", "team": "CHAOS", "isDead": false, "scores": {"creepScore": 0}})).unwrap();
    ej2.bind(&p2);
    for tt in [90.0, 100.0, 125.0, 150.0] {
        ej2.observe(tt, &p2);
    }
    assert!(ej2.meta_conf < 3, "CS far behind the predicted clear");
}

#[test]
fn jungle_death_cause_mode_guard_status_file() {
    // death cause + summary habit line
    let mut cd = live(&[]);
    let mut g = jg(400.0);
    g["allPlayers"][ME]["scores"]["deaths"] = json!(1);
    g["events"]["Events"] = json!([{"EventID": 1, "EventName": "ChampionKill", "EventTime": 398.0, "KillerName": "EJg", "VictimName": "Me", "Assisters": []}]);
    assert!(has(&say(&mut cd, &g), &["Nguyên nhân chết: bị rừng địch bắt lẻ"]), "death cause miss");
    let summ = cd.summary_text();
    assert!(summ.contains("Thói quen đắt nhất: bị rừng địch bắt lẻ (1 lần chết)"), "{summ}");

    // game-mode guard: ARAM and unknown modes stay silent
    for gd in [json!({"gameMode": "ARAM", "mapNumber": 12}), json!({"gameMode": "CHERRY", "mapNumber": 30}), json!({"gameMode": "SWIFTPLAY", "mapNumber": 11}), json!({"gameMode": "KIWI", "mapNumber": 12})] {
        let mut cm = fresh(&[]);
        let mut g = jg(40.0);
        upd(&mut g["gameData"], gd.clone());
        assert!(say(&mut cm, &g).is_empty(), "{gd}");
        set_t(&mut g, 400.0);
        assert!(say(&mut cm, &g).is_empty(), "{gd}");
        assert!(!lc_coach::mode_supported(&snap(&g)));
    }

    // enemy_jungler.txt is written with the answer (background writer: wait for it)
    let dir = std::env::temp_dir().join(format!("lc_coach_ejg_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cw = live(&[]);
    cw.write_status = true;
    cw.status_path = dir.join("enemy_jungler.txt");
    say(&mut cw, &jg(300.0));
    let mut txt = String::new();
    for _ in 0..200 {
        if let Ok(s) = std::fs::read_to_string(&cw.status_path) {
            txt = s;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(txt.contains("Rừng địch Lee Sin") && txt.contains("API không có vị trí thật"), "{txt}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- run_support_tests (lol_coach.py line 2552) ----
const ADC: usize = 3;
const EMID: usize = 6;
const EADC: usize = 7;

#[test]
fn support_intro_lines() {
    let mut c = live(&[]);
    let tips = say(&mut c, &sup_game(40.0, 0.0, 1, "Leona", None, 0.0));
    assert!(has(&tips, &["Hỗ trợ Leona, kiểu mở giao tranh"]), "{tips:?}");
    assert!(has(&tips, &["Lộ trình hỗ trợ", "1:20"]), "{tips:?}");
    assert!(has(&tips, &["Hỗ trợ địch: Thresh móc"]), "{tips:?}");
    assert!(has(&tips, &["Địch có Zed", "đứng gần ADC"]), "{tips:?}");
    assert!(has(&tips, &["Kiệt Sức hồi khoảng 4 phút", "Kiệt Sức nên giữ"]), "{tips:?}");
    assert!(!has(&tips, &["Tốc Biến hồi"]), "{tips:?}");
    let tips = say(&mut c, &sup(80.0));
    assert!(has(&tips, &["Cấp 2 ở đường dưới", "cùng ADC đẩy nhanh"]), "{tips:?}");
    assert!(has(&tips, &["Cấp 6 rồi, nhớ nâng chiêu cuối", "mở giao tranh khi ADC đã sẵn sàng"]), "{tips:?}");
    let tips = say(&mut c, &sup(160.0));
    assert!(has(&tips, &["Đồ gợi ý cho Leona", &item_name(LOCKET)]), "{tips:?}");
    let tips = say(&mut c, &sup(225.0));
    let lens = item_name(ORACLE_LENS);
    assert!(has(&tips, &["Còn 75 giây ra Rồng", "cắm mắt quanh hang", &lens]), "{tips:?}");
    let timer = tips.iter().find(|x| x.contains("Còn 75 giây ra Rồng")).unwrap();
    assert_eq!(lc_core::tip_meta(timer).0, Priority::High);
    assert!(!has(&say(&mut c, &sup(230.0)), &["Lộ trình hỗ trợ"]), "route repeated");
}

#[test]
fn support_first_back() {
    let tips = say(&mut live(&[]), &sup_game(400.0, 1050.0, 6, "Leona", None, 0.0));
    assert!(has(&tips, &["lần về đầu của hỗ trợ", "mắt kiểm soát"]), "{tips:?}");
    assert!(!has(&tips, &["Tìm góc đẩy lính"]), "{tips:?}");
}

#[test]
fn support_protect_adc() {
    let mut g = sup_game(400.0, 600.0, 6, "Leona", None, 0.0);
    upd(&mut g["allPlayers"][ADC], json!({"isDead": true, "respawnTimer": 15.0}));
    assert!(has(&say(&mut live(&[]), &g), &["ADC Jinx đang chết, hồi sinh sau 15 giây", "về nhà"]), "adc down back miss");
    g["activePlayer"]["currentGold"] = json!(100.0);
    assert!(has(&say(&mut live(&[]), &g), &["ADC Jinx đang chết", "roam đường giữa"]), "adc down roam miss");
    let mut g = sup(400.0);
    upd(&mut g["allPlayers"][EADC], json!({"isDead": true, "respawnTimer": 10.0}));
    assert!(has(&say(&mut live(&[]), &g), &["ADC địch Caitlyn đang chết, hồi sinh sau 10 giây", "2 đánh 1"]), "enemy adc down miss");
    g["allPlayers"][ESUP]["isDead"] = json!(true);
    assert!(has(&say(&mut live(&[]), &g), &["Cả hai địch đường dưới đang chết"]), "bot duo down miss");
}

#[test]
fn support_items() {
    let start = item_name(SUP_ITEM_START);
    let tips = say(&mut live(&[]), &sup_game(200.0, 0.0, 6, "Leona", Some(&[1001]), 0.0));
    assert!(has(&tips, &[&format!("Chưa thấy đồ hỗ trợ {start}")]), "no support item miss {tips:?}");
    let lens = item_name(ORACLE_LENS);
    let tips = say(&mut live(&[]), &sup_game(700.0, 0.0, 9, "Leona", Some(&[3867, STEALTH_WARD]), 0.0));
    assert!(has(&tips, &[&lens]) && has(&tips, &["xong nhiệm vụ"]), "{tips:?}");
    assert!(!has(&tips, &["Chưa thấy đồ hỗ trợ"]), "{tips:?}");
    let tips = say(&mut live(&[]), &sup_game(700.0, 0.0, 9, "Leona", Some(&[3869, ORACLE_LENS]), 0.0));
    assert!(!has(&tips, &[&format!("{lens} để quét")]), "lens already owned {tips:?}");
    let mut cb = live(&[]);
    say(&mut cb, &sup_game(500.0, 900.0, 6, "Leona", Some(&[3866]), 0.0));
    let cw = item_name(CONTROL_WARD);
    let tips = say(&mut cb, &sup_game(505.0, 100.0, 6, "Leona", Some(&[3866]), 0.0));
    assert!(has(&tips, &[&format!("chưa có {cw}")]), "control ward miss {tips:?}");
    say(&mut cb, &sup_game(510.0, 25.0, 6, "Leona", Some(&[3866, CONTROL_WARD]), 0.0));
    assert_eq!(cb.sup_cw_buys, 1);
    let summ = cb.summary_text();
    assert!(summ.contains("Hỗ trợ: tầm nhìn/phút") && summ.contains("Mắt kiểm soát đã mua: 1") && !summ.contains("CS/phút"), "{summ}");
}

#[test]
fn support_fights_roam_attach() {
    // engage vs peel in fights, fed assassin peel, kill participation, mid-game role shift
    let mut g = sup(900.0);
    upd(&mut g["allPlayers"][EMID], json!({"isDead": true}));
    g["allPlayers"][EMID]["scores"]["kills"] = json!(4);
    g["allPlayers"][TOP]["scores"]["kills"] = json!(6);
    g["allPlayers"][ME]["scores"]["assists"] = json!(1);
    g["events"]["Events"] = json!([{"EventID": 1, "EventName": "ChampionKill", "EventTime": 896.0, "KillerName": "Adc#VN2", "VictimName": "EMid#VN2", "Assisters": []}]);
    let mut ck = live(&[]);
    let tips = say(&mut ck, &g);
    assert!(has(&tips, &["Team đang đánh nhau và đang hơn người", "Hỗ trợ có thể mở giao tranh"]), "{tips:?}");
    assert!(has(&tips, &["Zed đã có 4 mạng", "Hỗ trợ nên đứng gần ADC"]), "{tips:?}");
    assert!(has(&tips, &["Tham gia giao tranh 17%", "trên 60%"]), "{tips:?}");
    set_t(&mut g, 905.0);
    assert!(has(&say(&mut ck, &g), &["Giữa trận: hết giáp trụ, hỗ trợ", "Giao tranh tổng"]), "support mid phase miss");
    assert!(ck.summary_text().contains("Tham gia giao tranh: 17%"), "{}", ck.summary_text());
    let mut g = sup_game(900.0, 0.0, 6, "Lulu", None, 0.0);
    g["events"]["Events"] = json!([{"EventID": 1, "EventName": "ChampionKill", "EventTime": 896.0, "KillerName": "Adc#VN2", "VictimName": "EMid#VN2", "Assisters": []}]);
    assert!(has(&say(&mut live(&[]), &g), &["Team đang đánh nhau.", "Hỗ trợ đứng gần ADC"]), "peel call miss");

    // roam window is a low-priority line said alone in a quiet step
    let mut cr = live(&[]);
    let said: Vec<Vec<String>> = (0..20)
        .map(|i| {
            let t = 240.0 + 10.0 * i as f64;
            say(&mut cr, &sup_game(t, 0.0, 6, "Leona", None, t / 60.0))
        })
        .collect();
    let roam: Vec<&Vec<String>> = said.iter().filter(|s| has(s, &["Cửa roam"])).collect();
    assert!(roam.len() == 1 && roam[0].len() == 1, "{said:?}");

    // attach mid-game: nothing from the past is read out, new events still are
    let mut mid = sup_game(845.0, 1500.0, 9, "Leona", Some(&[3867, STEALTH_WARD]), 0.0);
    upd(&mut mid["allPlayers"][ME]["scores"], json!({"deaths": 2, "assists": 3}));
    upd(&mut mid["allPlayers"][ADC], json!({"isDead": true, "respawnTimer": 20.0}));
    upd(&mut mid["allPlayers"][EADC], json!({"isDead": true, "respawnTimer": 18.0}));
    mid["events"]["Events"] = json!([
        {"EventID": 0, "EventName": "GameStart", "EventTime": 0.0},
        {"EventID": 1, "EventName": "ChampionKill", "EventTime": 200.0, "KillerName": "EAdc", "VictimName": "Me", "Assisters": ["ESup"]},
        {"EventID": 2, "EventName": "ChampionKill", "EventTime": 320.0, "KillerName": "EAdc", "VictimName": "Me", "Assisters": []},
        {"EventID": 3, "EventName": "DragonKill", "EventTime": 400.0, "KillerName": "EJg", "DragonType": "Fire"},
        {"EventID": 4, "EventName": "ChampionKill", "EventTime": 800.0, "KillerName": "EAdc", "VictimName": "Adc", "Assisters": []},
    ]);
    let mut ca = fresh(&[]);
    let t_att = say(&mut ca, &mid);
    assert!(t_att.len() == 1 && t_att[0].starts_with("Đã kết nối, trận đang ở phút 14."), "{t_att:?}");
    assert!(ca.death_times.is_empty() && ca.prev_deaths == 2 && ca.sup_cw_buys == 0);
    let (lens, cw) = (item_name(ORACLE_LENS), item_name(CONTROL_WARD));
    let past = [
        "Lộ trình hỗ trợ", "Hỗ trợ Leona", "Hỗ trợ địch", "Địch có Zed", "Phép bổ trợ", "Cấp 2 ở đường dưới", "Đồ gợi ý", lens.as_str(),
        "xong nhiệm vụ", "Cấp 6 rồi", "đang chết", "Giữa trận", "Đầu trận", "Khái niệm macro", "Mở màn", "vàng", "Chết 2 mạng",
        "Địch lấy", "mắt kiểm soát", cw.as_str(),
    ];
    set_t(&mut mid, 850.0);
    let t_after = say(&mut ca, &mid);
    assert!(!t_after.iter().any(|x| past.iter().any(|k| x.contains(k))), "{t_after:?}");
    set_t(&mut mid, 860.0);
    mid["allPlayers"][ESUP]["isDead"] = json!(true);
    push_ev(&mut mid, json!({"EventID": 5, "EventName": "ChampionKill", "EventTime": 858.0, "KillerName": "Me#VN2", "VictimName": "ESup#VN2", "Assisters": []}));
    assert!(has(&say(&mut ca, &mid), &["Team đang đánh nhau", "Hỗ trợ"]), "new fight after attach miss");
}

// ---- run_selector_tests (lol_coach.py line 2676) ----

#[test]
fn selector_detectors_teamfight_kda_levels() {
    // teamfight: 3 kills inside 10 s, enemies died more -> won call, once
    let mut c = live(&[]);
    say(&mut c, &lane(600.0));
    let mut g = lane(606.0);
    g["events"]["Events"] = Value::Array(
        [(598.0, "EMid"), (601.0, "ETop"), (604.0, "Me")]
            .iter()
            .enumerate()
            .map(|(i, (at, v))| json!({"EventID": 50 + i, "EventName": "ChampionKill", "EventTime": at, "KillerName": "Top", "VictimName": v, "Assisters": []}))
            .collect(),
    );
    let tips = say(&mut c, &g);
    assert!(has(&tips, &["Thắng giao tranh 2-1"]), "{tips:?}");
    set_t(&mut g, 607.0);
    assert!(!has(&say(&mut c, &g), &["giao tranh 2-1"]), "teamfight repeated");

    // single death -> calm line; 0/3 -> play safe; 3/0 -> press the lead
    let mut c = live(&[]);
    say(&mut c, &lane(400.0));
    assert!(has(&say(&mut c, &lane_game(410.0, "MIDDLE", 6, 6, 0, 1)), &["Bình tĩnh"]), "death calm miss");
    say(&mut c, &lane_game(500.0, "MIDDLE", 6, 6, 0, 2));
    assert!(has(&say(&mut c, &lane_game(700.0, "MIDDLE", 6, 6, 0, 3)), &["Đang 0/3", "chơi an toàn"]), "kda bad miss");
    let mut c = live(&[]);
    assert!(has(&say(&mut c, &lane_game(400.0, "MIDDLE", 6, 6, 3, 0)), &["Đang 3/0", "lấn lên"]), "kda good miss");
    assert!(!has(&say(&mut c, &lane_game(405.0, "MIDDLE", 6, 6, 3, 0)), &["Đang 3/0"]), "kda repeated");

    // level milestones: 2 before the opponent, 6 names the opponent, 9 once
    let mut c = live(&[]);
    assert!(has(&say(&mut c, &lane_game(100.0, "MIDDLE", 2, 1, 0, 0)), &["Cấp 2 trước đối thủ"]), "lvl2 miss");
    assert!(has(&say(&mut c, &lane_game(400.0, "MIDDLE", 6, 6, 0, 0)), &["Cấp 6 rồi, nhớ nâng chiêu cuối", "Zed"]), "lvl6 miss");
    assert!(has(&say(&mut c, &lane_game(700.0, "MIDDLE", 9, 6, 0, 0)), &["Cấp 9"]), "lvl9 miss");
    assert!(!has(&say(&mut c, &lane_game(705.0, "MIDDLE", 9, 6, 0, 0)), &["Cấp 9"]), "lvl9 repeated");
}

#[test]
fn selector_detectors_low_hp_items_lane_question() {
    // laner low HP -> back; enemy lane opponent completes an item -> named once
    let mut c = live(&[]);
    let mut g = lane(400.0);
    g["activePlayer"]["championStats"] = json!({"currentHealth": 120.0, "maxHealth": 1000.0});
    assert!(has(&say(&mut c, &g), &["Máu còn 12%", "biến về"]), "low hp miss");
    let mut g = lane(600.0);
    g["allPlayers"][2]["items"] = json!([]);
    say(&mut c, &g);
    set_t(&mut g, 610.0);
    g["allPlayers"][2]["items"] = json!([{"itemID": 3089, "price": 3600, "count": 1}]);
    let name = item_name(3089);
    assert!(has(&say(&mut c, &g), &["Zed vừa xong", &name]), "enemy item miss");
    set_t(&mut g, 615.0);
    assert!(!has(&say(&mut c, &g), &["Zed vừa xong"]), "enemy item repeated");

    // missing lane: inferred from Smite (no question), else asked exactly once
    let mut g = lane_game(40.0, "", 6, 6, 0, 0);
    g["allPlayers"][0]["summonerSpells"] = json!({"a": {"rawDisplayName": "GeneratedTip_SummonerSpell_SummonerSmite_DisplayName"}});
    let tips = say(&mut live(&[]), &g);
    assert!(!has(&tips, &["Chưa rõ"]) && has(&tips, &["Mở màn: chọn hướng dọn rừng"]), "{tips:?}");
    let mut c = live(&[]);
    c.ask_keys = true;
    assert!(has(&say(&mut c, &lane_game(40.0, "", 6, 6, 0, 0)), &["Chưa rõ bạn đi đường nào", "bấm 1"]), "ask miss");
    assert!(!has(&say(&mut c, &lane_game(45.0, "", 6, 6, 0, 0)), &["Chưa rõ"]), "asked twice");
    assert_eq!(c.set_position("3").as_deref(), Some("Đã ghi nhận: đường giữa."));
    assert_eq!(c.pos_override, "MIDDLE");
    assert!(!has(&say(&mut live(&[]), &lane(40.0)), &["Chưa rõ"]), "asked although API has the lane");
}

#[test]
fn selector_step_one_line_per_turn() {
    // step(): one line per turn, best score first, never a stale timer, opening lines drain in order
    let mut c = live(&[]);
    let first = c.step_text(&snap(&lane(40.0)));
    assert_eq!(first.len(), 1, "{first:?}");
    let mut spoken = first;
    for i in 1..40 {
        spoken.extend(c.step_text(&snap(&lane(40.0 + i as f64))));
    }
    let uniq: BTreeSet<&String> = spoken.iter().collect();
    assert_eq!(uniq.len(), spoken.len(), "{spoken:?}");
    assert!((2..=1 + 39 / 4).contains(&spoken.len()), "TURN_GAP 4 s between lines: {spoken:?}");
    // an objective timer outranks the opening lessons queued at the same moment
    let mut c = live(&[]);
    let said = c.step_text(&snap(&lane(255.0)));
    assert!(said.len() == 1 && said[0].starts_with("Còn 45 giây ra Rồng"), "{said:?}");
}

// ---- test_tip_selector.py Coach integration ----

#[test]
fn coach_step_speaks_one_line() {
    let mut c = live(&[]);
    assert_eq!(c.step_text(&snap(&lane(40.0))).len(), 1);
}

#[test]
fn attach_mid_game_still_says_only_connect_line() {
    let mut c = fresh(&[]);
    let out = c.step_text(&snap(&lane(845.0)));
    assert!(out.len() == 1 && out[0].starts_with("Đã kết nối, trận đang ở phút 14."), "{out:?}");
}

// ---- SR fight ownership + ranked tactics (intentionally deviates from the Python port) ----

fn ck(id: i64, at: f64, killer: &str, victim: &str, assisters: &[&str]) -> Value {
    json!({"EventID": id, "EventName": "ChampionKill", "EventTime": at, "KillerName": killer, "VictimName": victim,
           "Assisters": assisters})
}

fn no_teamfight(tips: &[String]) -> bool {
    !tips.iter().any(|x| x.contains("Thắng giao tranh") || x.contains("Thua giao tranh") || x.contains("Giao tranh hòa"))
}

#[test]
fn teamfight_only_speaks_my_fight() {
    // (a) jungler ganks mid: my participation in the burst -> spoken
    let mut c = live(&[]);
    let mut g = jg_game(600.0, 0.0, 60, 6, "Graves");
    g["events"]["Events"] = json!([
        ck(1, 596.0, "Me#VN2", "EMid#VN2", &[]),
        ck(2, 598.0, "EAdc#VN2", "Adc#VN2", &["Me#VN2"]),
        ck(3, 600.0, "Me#VN2", "ETop#VN2", &[]),
    ]);
    let tips = say(&mut c, &g);
    assert!(has(&tips, &["Thắng giao tranh 2-1"]), "jungler gank miss {tips:?}");

    // (b) my lane opponent dies in a 3-kill burst in my lane, I am absent -> spoken
    let mut c = live(&[]);
    let mut g = lane_game(600.0, "MIDDLE", 6, 6, 0, 0);
    g["events"]["Events"] = json!([
        ck(11, 596.0, "Top#VN2", "EMid#VN2", &[]),
        ck(12, 598.0, "EMid#VN2", "Top#VN2", &[]),
        ck(13, 600.0, "Top#VN2", "EMid#VN2", &[]),
    ]);
    let tips = say(&mut c, &g);
    assert!(has(&tips, &["Thắng giao tranh 2-1"]), "lane-opponent fight miss {tips:?}");

    // (c) another lane's 3-kill burst without me -> silent, but still logged/burst-counted
    let mut c = live(&[]);
    let mut g = lane_game(600.0, "MIDDLE", 6, 6, 0, 0);
    g["events"]["Events"] = json!([
        ck(21, 596.0, "ETop#VN2", "Top#VN2", &[]),
        ck(22, 598.0, "Top#VN2", "ETop#VN2", &[]),
        ck(23, 600.0, "ETop#VN2", "Top#VN2", &[]),
    ]);
    let tips = say(&mut c, &g);
    assert!(no_teamfight(&tips), "other lane's fight was spoken {tips:?}");
    assert_eq!(c.kill_log.len(), 3, "other-lane kills must stay logged for bookkeeping");

    // (d) mixed burst, my participation only in one kill -> spoken
    let mut c = live(&[]);
    let mut g = lane_game(600.0, "MIDDLE", 6, 6, 0, 0);
    g["events"]["Events"] = json!([
        ck(31, 596.0, "ETop#VN2", "Top#VN2", &["Me#VN2"]),
        ck(32, 598.0, "ETop#VN2", "Top#VN2", &[]),
        ck(33, 600.0, "Top#VN2", "ETop#VN2", &[]),
    ]);
    let tips = say(&mut c, &g);
    assert!(has(&tips, &["Thua giao tranh 1-2"]), "mixed burst miss {tips:?}");

    // (e) UTILITY counts as the bot lane: my side's fight is spoken even without me
    let mut c = live(&[]);
    let mut g = sup_game(600.0, 0.0, 6, "Leona", None, 0.0);
    g["events"]["Events"] = json!([
        ck(41, 596.0, "EAdc#VN2", "Adc#VN2", &[]),
        ck(42, 598.0, "Adc#VN2", "EAdc#VN2", &[]),
        ck(43, 600.0, "EAdc#VN2", "Adc#VN2", &[]),
    ]);
    let tips = say(&mut c, &g);
    assert!(has(&tips, &["Thua giao tranh 1-2"]), "support bot-lane fight miss {tips:?}");

    // (f) objective announcements stay unchanged next to a silent other-lane burst
    let mut c = live(&[]);
    let mut g = jg_game(600.0, 0.0, 60, 6, "Graves");
    g["events"]["Events"] = json!([
        {"EventID": 51, "EventName": "DragonKill", "EventTime": 596.0, "KillerName": "Me#VN2", "DragonType": "Fire"},
        ck(52, 596.0, "ETop#VN2", "Top#VN2", &[]),
        ck(53, 598.0, "Top#VN2", "ETop#VN2", &[]),
        ck(54, 600.0, "ETop#VN2", "Top#VN2", &[]),
    ]);
    let tips = say(&mut c, &g);
    assert!(has(&tips, &["Team mình lấy Rồng"]), "dragon announcement lost {tips:?}");
    assert!(no_teamfight(&tips), "other lane's fight was spoken {tips:?}");
}

#[test]
fn ranked_tactics_fire_once() {
    // dragon soul point: enemy reaches 3 dragons -> one line, then quiet
    let mut c = live(&[]);
    let mut g = jg(700.0);
    g["events"]["Events"] = json!([
        {"EventID": 61, "EventName": "DragonKill", "EventTime": 300.0, "KillerName": "EJg#VN2", "DragonType": "Fire"},
        {"EventID": 62, "EventName": "DragonKill", "EventTime": 500.0, "KillerName": "EJg#VN2", "DragonType": "Water"},
        {"EventID": 63, "EventName": "DragonKill", "EventTime": 690.0, "KillerName": "EJg#VN2", "DragonType": "Air"},
    ]);
    let tips = say(&mut c, &g);
    assert!(has(&tips, &["Địch đã 3 rồng", "linh hồn"]), "soul point miss {tips:?}");
    set_t(&mut g, 705.0);
    assert!(!has(&say(&mut c, &g), &["Địch đã 3 rồng"]), "soul point repeated");

    // baron setup 90-45 s before spawn, laners only, once
    let mut c = live(&[]);
    let mut g = lane_game(1120.0, "MIDDLE", 11, 11, 0, 0);
    let tips = say(&mut c, &g);
    assert!(has(&tips, &["Baron ra lúc 20:00", "đẩy lính"]), "baron setup miss {tips:?}");
    set_t(&mut g, 1130.0);
    assert!(!has(&say(&mut c, &g), &["Baron ra lúc 20:00"]), "baron setup repeated");

    // baron trap when clearly ahead -> once
    let mut c = live(&[]);
    let mut g = lane_game(1250.0, "MIDDLE", 11, 11, 5, 0);
    let tips = say(&mut c, &g);
    assert!(has(&tips, &["giả vờ ăn Baron", "bắt người"]), "baron bait miss {tips:?}");
    set_t(&mut g, 1260.0);
    assert!(!has(&say(&mut c, &g), &["giả vờ ăn Baron"]), "baron bait repeated");

    // sidelane pressure: enemy jungler shows top -> push bot as a low line, once per sighting
    let mut c = live(&[]);
    let mut g = lane_game(600.0, "MIDDLE", 6, 6, 0, 0);
    g["events"]["Events"] = json!([ck(71, 596.0, "EJg#VN2", "Top#VN2", &[])]);
    say(&mut c, &g);
    set_t(&mut g, 601.0);
    let tips = say(&mut c, &g);
    assert!(has(&tips, &["Rừng địch vừa lộ phía trên", "đẩy lính đường dưới"]), "side push miss {tips:?}");
    set_t(&mut g, 602.0);
    assert!(!has(&say(&mut c, &g), &["Rừng địch vừa lộ phía trên"]), "side push repeated");
}

// ---- performance: step() must stay ~1 ms per poll ----

#[test]
fn step_is_fast() {
    // a busy 30-minute jungle game: 10 players, growing event list, items on every enemy
    let mut c = live(&["mid_death_cluster", "mid_cs_drop", "low_kp"]);
    let mut g = jg(0.0);
    for p in g["allPlayers"].as_array_mut().unwrap() {
        p["items"] = json!([{"itemID": 3089, "price": 3600, "count": 1}, {"itemID": 1001, "price": 300, "count": 1}]);
    }
    let mut snaps = Vec::new();
    let mut eid = 0;
    let mut t = 0.0;
    while t <= 1800.0 {
        set_t(&mut g, t);
        g["allPlayers"][ME]["scores"]["creepScore"] = json!((t / 60.0 * 5.5) as i64);
        g["allPlayers"][ME]["level"] = json!((1 + (t / 90.0) as i64).min(18));
        g["activePlayer"]["currentGold"] = json!((t * 3.0) % 1800.0);
        if (t as i64) % 20 == 0 && t > 60.0 {
            eid += 1;
            let (k, v) = if eid % 2 == 0 { ("EJg#VN2", "Mid#VN2") } else { ("Top#VN2", "ETop#VN2") };
            push_ev(&mut g, json!({"EventID": eid, "EventName": "ChampionKill", "EventTime": t - 1.0, "KillerName": k, "VictimName": v, "Assisters": ["EJg#VN2"]}));
        }
        snaps.push(snap(&g));
        t += 0.5;
    }
    let start = std::time::Instant::now();
    let mut spoken = 0;
    for s in &snaps {
        spoken += c.step_text(s).len();
    }
    let per = start.elapsed().as_secs_f64() * 1000.0 / snaps.len() as f64;
    eprintln!("step(): {per:.4} ms/poll over {} polls, {spoken} lines, {eid} events", snaps.len());
    // release builds must be well under 1 ms; unoptimised test builds get headroom
    let limit = if cfg!(debug_assertions) { 3.0 } else { 1.0 };
    assert!(per < limit, "step() {per:.3} ms/poll >= {limit} ms");
    assert!(spoken > 20, "{spoken}");
}
