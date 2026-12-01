//! Worker B of lc-coach: jungle / support / history / pick helpers. Assertions are ported from
//! lol_coach.py self-tests (`run_self_test` 2182-2187, `run_jungle_extension_tests` 2411-2492,
//! `run_support_tests` 2551) where they test these helpers directly; the rest of those blocks
//! need `SrCoach` and stay in python_selftests.rs. Exact strings were derived from the Python
//! source by hand (same constants, same format strings).

use lc_coach::history::{load_bad_habits, save_report, MatchRow};
use lc_coach::jungle::{map_side, predict_path, route_text, where_at, EnemyJungle, Sighting};
use lc_coach::pick::pick_advice;
use lc_coach::support::{infer_pos, item_counts, or_items, spell_keys, sup_build_text, sup_class, sup_spell_cd, sup_vis_target};
use lc_core::Player;
use serde_json::json;

const SURE: &str = "chắc chắn";

fn player(v: serde_json::Value) -> Player {
    serde_json::from_value(v).unwrap()
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

// ---- predict_path / where_at / route_text (lines 2465-2474) ----

#[test]
fn meta_path_mirrors_by_team() {
    let go = predict_path("Graves", "ORDER");
    let gc = predict_path("Graves", "CHAOS");
    assert_eq!((go.end_side.as_str(), gc.end_side.as_str()), ("top", "bot"));
    assert_eq!(go.order, gc.order);
    assert_eq!(go.order[0], "red");
    let am = predict_path("Amumu", "ORDER");
    assert_eq!(am.order[0], "blue");
    assert_ne!(am.order, go.order);
    assert_eq!(am.end_side, "bot");
    let unk = predict_path("Zzzz", "CHAOS");
    assert!(!unk.known);
    assert_eq!(unk.order, names(&["red", "krugs", "raptors", "wolves", "blue", "gromp"]));
    assert_eq!(unk.style, "fighter");
    assert_eq!(predict_path("Ornn", "CHAOS").style, "tank"); // unknown tank -> tank style
    assert_eq!(where_at(&go, 95.0), ("bãi Đỏ".to_string(), "bot".to_string()));
    assert_eq!(where_at(&go, 10.0).0, "đường tới bãi Đỏ");
    assert_eq!(where_at(&go, 9999.0), (String::new(), String::new()));
}

#[test]
fn meta_path_numbers_and_text() {
    let go = predict_path("Graves", "ORDER"); // fast: 15 s per camp
    assert_eq!(go.per_camp, 15.0);
    assert_eq!(go.clear_end, 180.0);
    assert_eq!(go.gank_win, (180.0, 225.0));
    assert_eq!(go.gank_lane, "đường trên");
    assert_eq!(go.timeline.len(), 9);
    let scut = &go.timeline[7];
    assert_eq!((scut.start, scut.end, scut.place.as_str()), (180.0, 225.0, "khu Cua hoặc cửa gank đường trên"));
    assert_eq!(go.timeline[8].place, "căn cứ (biến về)");
    assert_eq!(route_text(&go), "dọn đủ 6 bãi: Đỏ, Đá, Chim, Sói, Xanh, Ếch, rồi Cua");
    let lee = predict_path("Lee Sin", "ORDER"); // display name with a space, 3-camp plan
    assert!(lee.known);
    assert_eq!(route_text(&lee), "3 bãi: Đỏ, Xanh, Ếch, rồi Cua");
    let elise = predict_path("Elise", "CHAOS"); // no scuttle: gank window ends the clear
    assert_eq!(route_text(&elise), "3 bãi: Đỏ, Xanh, Ếch");
    assert_eq!(elise.timeline[4].place, "cửa gank đường dưới"); // CHAOS ends at Gromp, bot half
    let diana = predict_path("Diana", "ORDER"); // fixed mid gank lane
    assert_eq!((diana.gank_side.as_str(), diana.gank_lane.as_str()), ("mid", "đường giữa"));
    assert_eq!(map_side((100, 200)), "top");
    assert_eq!(map_side((200, 200)), "bot");
}

// ---- EnemyJungle: contradiction + re-anchor (lines 2481-2492) ----

#[test]
fn contradiction_lowers_confidence_and_sighting_reanchors() {
    let mut ej = EnemyJungle::default();
    ej.bind(&player(json!({"championName": "Graves", "team": "CHAOS", "scores": {"creepScore": 0}})));
    assert_eq!(ej.meta_conf, 3);
    assert_eq!(ej.meta_now(100.0), "lúc này có thể đang ở bãi Đỏ phía đường trên, kết thúc vòng đầu phía đường dưới");
    assert!(ej.record(Sighting::new(120.0, "đường trên", "top", SURE, "kill")));
    assert_eq!(ej.meta_conf, 2);
    assert_eq!(ej.meta_now(130.0), "neo theo lần lộ ở đường trên lúc 2:00, rồi khả năng quay về dọn rừng phía đường trên");
    // an older confirmed sighting is ignored
    assert!(!ej.record(Sighting::new(110.0, "đường giữa", "mid", SURE, "kill")));

    let mut ej2 = EnemyJungle::default();
    let p2 = player(json!({"championName": "Graves", "team": "CHAOS", "isDead": false, "scores": {"creepScore": 0}}));
    ej2.bind(&p2);
    for tt in [90.0, 100.0, 125.0, 150.0] {
        ej2.observe(tt, &p2);
    }
    assert!(ej2.meta_conf < 3, "{}", ej2.meta_conf); // CS far behind the predicted clear
}

#[test]
fn weak_evidence_never_hides_fresh_sighting() {
    let mut ej = EnemyJungle::default();
    assert!(ej.record(Sighting::new(500.0, "hố Rồng", "bot", SURE, "dragon")));
    assert!(!ej.record(Sighting::new(510.0, "đang farm rừng, chưa rõ phía", "", "thấp", "cs")));
    assert!(ej.record(Sighting::new(521.0, "đang farm rừng, chưa rõ phía", "", "thấp", "cs")));
    assert_eq!(ej.answer(521.0), ("đang farm rừng, chưa rõ phía".to_string(), Some(0), "thấp".to_string()));
}

// ---- EnemyJungle: respawn / CS jump / stall evidence (lines 2436-2454) ----

#[test]
fn tracker_respawn_farm_stall() {
    let mut ej = EnemyJungle::default();
    let mut row = json!({"riotId": "EJg#VN2", "team": "CHAOS", "championName": "Lee Sin", "position": "JUNGLE",
                         "level": 6, "isDead": false, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 30}});
    let step = |ej: &mut EnemyJungle, t: f64, row: &serde_json::Value| {
        let p = player(row.clone());
        ej.bind(&p);
        ej.observe(t, &p)
    };
    assert!(step(&mut ej, 400.0, &row).is_empty());
    assert_eq!(ej.answer(400.0).0, "chưa lộ lần nào"); // prediction timeline over, no sighting yet
    row["isDead"] = json!(true);
    step(&mut ej, 480.0, &row);
    row["isDead"] = json!(false);
    assert_eq!(step(&mut ej, 490.0, &row), vec![("respawn".to_string(), 0)]);
    assert_eq!(ej.answer(490.0).0, "căn cứ/gần suối");
    assert_eq!(ej.answer(520.0).0, "đã rời căn cứ, chưa rõ phía");
    row["scores"]["creepScore"] = json!(40);
    step(&mut ej, 520.0, &row);
    assert_eq!(ej.answer(520.0), ("đang farm rừng, chưa rõ phía".to_string(), Some(0), "thấp".to_string()));
    assert_eq!(step(&mut ej, 570.0, &row), vec![("stall".to_string(), 50)]);
    assert_eq!(ej.answer(570.0).0, "có thể đang ở một đường (CS đứng 50 giây)");
    let line = ej.status_line(570.0);
    assert!(line.starts_with("Rừng địch Lee Sin:") && line.contains("0/0/0, cấp 6"), "{line}");
    assert_eq!(line, "Rừng địch Lee Sin: có thể đang ở một đường (CS đứng 50 giây), 0 giây trước (độ tin thấp), 0/0/0, cấp 6.");
}

#[test]
fn tracker_answer_before_any_sighting() {
    let ej = EnemyJungle::default();
    assert_eq!(ej.status_line(100.0), "Chưa có dữ liệu rừng địch.");
    assert_eq!(ej.answer(100.0), ("chưa lộ lần nào".to_string(), None, "không có".to_string()));
    let mut ej = EnemyJungle::default();
    ej.bind(&player(json!({"championName": "Graves", "team": "CHAOS", "level": 2})));
    assert_eq!(ej.answer(95.0), ("chưa lộ; dự đoán theo meta: bãi Đỏ".to_string(), None, "cao".to_string()));
    assert_eq!(ej.status_line(95.0), "Rừng địch Graves: chưa lộ; dự đoán theo meta: bãi Đỏ (độ tin cao), 0/0/0, cấp 2.");
    // an old confirmed sighting is reported as stale
    ej.record(Sighting::new(300.0, "đường giữa", "mid", SURE, "kill"));
    assert_eq!(ej.answer(400.0), ("đường giữa".to_string(), Some(100), "thấp, tin cũ".to_string()));
}

// ---- pick_advice (lines 2182-2187) ----

#[test]
fn pick_advice_rules() {
    assert!(pick_advice(&names(&["Ornn", "Sion"])).unwrap().contains("nhiều tank"));
    assert!(pick_advice(&names(&["Tahm Kench", "Malphite"])).unwrap().contains("nhiều tank"));
    assert!(pick_advice(&names(&["Dr. Mundo"])).unwrap().contains("hồi máu"));
    assert!(pick_advice(&names(&["Soraka"])).unwrap().contains("hồi máu"));
    assert!(pick_advice(&names(&["Zed", "Lux", "Jinx", "Ahri"])).unwrap().contains("mỏng"));
    assert_eq!(pick_advice(&[]), None);
    assert_eq!(pick_advice(&names(&["", ""])), None);
    assert_eq!(pick_advice(&names(&["Zed"])).unwrap(), "Chọn tướng: chưa lộ rõ đội hình, giữ tướng tủ thay vì pick lạ.");
    assert_eq!(
        pick_advice(&names(&["Soraka", "Warwick", "Zac"])).unwrap(),
        "Chọn tướng: địch có hồi máu (Soraka, Warwick), chọn tướng có Giảm hồi máu hoặc lên Giảm hồi máu sớm."
    );
}

// ---- support helpers (used by run_support_tests, lines 2551-2658) ----

fn sup_me(items: Option<&[i64]>, spell2: &str) -> Player {
    let mut v = json!({"riotId": "Me#VN2", "team": "ORDER", "championName": "Leona", "position": "",
        "summonerSpells": {
            "summonerSpellOne": {"displayName": "Tốc Biến", "rawDisplayName": "GeneratedTip_SummonerSpell_SummonerFlash_DisplayName"},
            "summonerSpellTwo": {"displayName": "x", "rawDisplayName": format!("GeneratedTip_SummonerSpell_{spell2}_DisplayName")},
        }});
    if let Some(items) = items {
        v["items"] = json!(items.iter().map(|i| json!({"itemID": i, "count": 1, "price": 0})).collect::<Vec<_>>());
    }
    player(v)
}

#[test]
fn support_spells_items_and_inferred_position() {
    let me = sup_me(None, "SummonerExhaust");
    assert_eq!(spell_keys(&me).into_iter().collect::<Vec<_>>(), vec!["SummonerExhaust".to_string()]);
    assert_eq!(sup_spell_cd("SummonerExhaust"), Some(("Kiệt Sức", 240)));
    assert_eq!(item_counts(&me), None);
    assert_eq!(infer_pos(&me), "");
    assert_eq!(infer_pos(&sup_me(Some(&[3865]), "SummonerExhaust")), "UTILITY");
    assert_eq!(infer_pos(&sup_me(Some(&[1001]), "SummonerExhaust")), "");
    assert_eq!(infer_pos(&sup_me(Some(&[3865]), "SummonerSmite")), "JUNGLE"); // Smite wins
    let c = item_counts(&player(json!({"items": [{"itemID": 2055, "count": 2}, {"itemID": 2055}, {"itemID": 3340, "count": 0}]}))).unwrap();
    assert_eq!(c.get(&2055), Some(&3));
    assert_eq!(c.get(&3340), Some(&1));
}

#[test]
fn support_class_vision_build() {
    assert_eq!(sup_class("Leona"), "engage");
    assert_eq!(sup_class("Vel'Koz"), "poke");
    assert_eq!(sup_class("Lulu"), "enchanter");
    assert_eq!(sup_class("Garen"), "");
    assert_eq!(sup_vis_target(0.0), 0.5);
    assert_eq!(sup_vis_target(299.0), 0.5);
    assert_eq!(sup_vis_target(600.0), 0.8);
    assert_eq!(sup_vis_target(2000.0), 1.0);
    let n = lc_ddragon::items::item_name;
    assert_eq!(sup_build_text("engage"), format!("{} hoặc {}, sau đó {}", n(3190), n(3050), n(3109)));
    assert_eq!(sup_build_text(""), format!("món bảo vệ đồng đội như {}, sau đó tùy đội hình địch", n(3190)));
    assert_eq!(or_items(&[6617, 3504]), format!("{} hoặc {}", n(6617), n(3504)));
}

// ---- history: load_bad_habits / save_report ----

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lc_coach_hist_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn row(t: f64, cs: i64, deaths: i64, kills: i64, assists: i64) -> serde_json::Value {
    json!({"t": t, "gold": 0, "cs": cs, "deaths": deaths, "kills": kills, "assists": assists, "wardScore": 0.0, "pos": "MIDDLE", "team_kills": 0})
}

#[test]
fn bad_habits_from_match_logs() {
    let d = tmp("habits");
    assert!(load_bad_habits(&d.join("missing")).is_empty());
    // all three habits: 2 deaths between 12:00 and 20:00, +10 CS from 15:00 to 20:00, KP 3 at 20:00
    let bad = json!([row(600.0, 60, 0, 1, 1), row(780.0, 80, 1, 1, 1), row(900.0, 100, 1, 1, 1), row(1000.0, 105, 2, 1, 2), row(1200.0, 110, 2, 1, 2)]);
    std::fs::write(d.join("match_20260101_120000.json"), bad.to_string()).unwrap();
    std::fs::write(d.join("match_20260101_130000.json"), "[]").unwrap();
    std::fs::write(d.join("match_20260101_140000.json"), "not json").unwrap();
    std::fs::write(d.join("other.json"), bad.to_string()).unwrap();
    let h = load_bad_habits(&d);
    assert_eq!(h.into_iter().collect::<Vec<_>>(), vec!["low_kp", "mid_cs_drop", "mid_death_cluster"]);
    // a good game alone -> no habit; only the last 10 files (by name) are read
    let d2 = tmp("habits10");
    std::fs::write(d2.join("match_20250101_000000.json"), bad.to_string()).unwrap();
    let good = json!([row(900.0, 100, 0, 5, 5), row(1200.0, 140, 0, 6, 6)]);
    for i in 0..10 {
        std::fs::write(d2.join(format!("match_2026010{i}_000000.json")), good.to_string()).unwrap();
    }
    assert!(load_bad_habits(&d2).is_empty());
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&d2);
}

#[test]
fn save_report_round_trip() {
    let d = tmp("report");
    assert_eq!(save_report(&d, &[], "x"), None);
    let rows: Vec<MatchRow> = serde_json::from_value(json!([row(60.0, 8, 0, 0, 0), row(1260.0, 150, 0, 1, 2)])).unwrap();
    let txt = save_report(&d, &rows, "Dòng 1\nDòng 2").unwrap();
    let name = txt.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("match_") && name.ends_with(".txt") && name.len() == "match_20260101_120000.txt".len(), "{name}");
    let body = std::fs::read_to_string(&txt).unwrap();
    assert_eq!(body.replace("\r\n", "\n"), "Dòng 1\nDòng 2\n");
    let json_path = txt.with_extension("json");
    let text = std::fs::read_to_string(&json_path).unwrap();
    assert!(text.is_ascii() && text.contains("\"cs\": 150"), "{text}");
    let back: Vec<MatchRow> = serde_json::from_str(&text).unwrap();
    assert_eq!(back.len(), 2);
    assert_eq!(back[1].extra.get("pos").and_then(|v| v.as_str()), Some("MIDDLE"));
    // the file feeds load_bad_habits (late game, KP 3 < 8)
    assert!(load_bad_habits(&d).contains("low_kp"));
    let _ = std::fs::remove_dir_all(&d);
}
