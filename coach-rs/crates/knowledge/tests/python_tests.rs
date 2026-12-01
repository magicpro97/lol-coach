//! Ports of test_draft_search.py (229 lines, unittest classes T, TIncremental, TNoFTS).
//! Python builds a temp KB from a tiny fake championFull (`champ(...)` helper line 16, `Base`
//! class line 75) with `configure(base=tmp, offline=True)`; here each test builds its own
//! fixture in a fresh temp dir with `KbConfig { offline: true, .. }`.

use std::path::PathBuf;
use std::time::Instant;

use lc_knowledge::index::build_index;
use lc_knowledge::text::fold;
use lc_knowledge::{counters_for, explain, resolve_champion, search, stats, Kb, KbConfig, StaticTables};
use serde_json::{json, Value};

const V: &str = "99.1.1";

type Pair<'a> = (&'a str, &'a str);

#[allow(clippy::too_many_arguments)]
fn champ(
    cid: &str,
    key: i64,
    name_en: &str,
    name_vi: &str,
    tags: &[&str],
    rng: i64,
    info: (i64, i64, i64),
    passive: Pair,
    spells: &[Pair],
    enemytips: &[Pair],
) -> (String, Value, Value) {
    let mk = |name: &str, p: &str, sp: Vec<&str>, et: Vec<&str>| {
        json!({
            "id": cid, "key": key.to_string(), "name": name, "title": format!("{name} title"), "tags": tags,
            "info": {"attack": info.0, "defense": info.1, "magic": info.2}, "stats": {"attackrange": rng},
            "passive": {"name": "P", "description": p},
            "spells": sp.iter().enumerate().map(|(i, d)| json!({"name": format!("S{i}"), "description": d,
                "cooldownBurn": "10", "rangeBurn": "600"})).collect::<Vec<_>>(),
            "enemytips": et, "allytips": [],
        })
    };
    (
        cid.to_string(),
        mk(name_en, passive.0, spells.iter().map(|s| s.0).collect(), enemytips.iter().map(|t| t.0).collect()),
        mk(name_vi, passive.1, spells.iter().map(|s| s.1).collect(), enemytips.iter().map(|t| t.1).collect()),
    )
}

fn fixture() -> Vec<(String, Value, Value)> {
    vec![
        champ("Malphite", 54, "Malphite", "Malphite", &["Tank", "Mage"], 125, (5, 9, 7),
              ("Malphite gains a shield equal to 10% of maximum health.",
               "Malphite được bảo hộ bởi lá chắn bằng 10% máu tối đa."),
              &[("Throws a shard that slows.", "Ném mảnh đá làm chậm kẻ địch."),
                ("Unstoppable Force: charges and knocks up enemies.", "Lao tới và hất tung kẻ địch.")],
              &[("Malphite is weak to magic damage.", "Malphite yếu trước sát thương phép.")]),
        champ("Soraka", 16, "Soraka", "Soraka", &["Support", "Mage"], 550, (2, 5, 7),
              ("Soraka runs faster toward low allies.", "Soraka chạy nhanh hơn về phía đồng minh thấp máu."),
              &[("Astral Infusion: Soraka heals an ally.", "Soraka hồi máu cho đồng minh."),
                ("Wish: heals all allied champions.", "Điều Ước hồi máu cho toàn đội."),
                ("Equinox silences enemies in an area.", "Tạo vùng câm lặng kẻ địch.")],
              &[("Attack Soraka when she goes to the frontline to heal.", "Tấn công Soraka khi cô lên tuyến đầu để hồi máu."),
                ("Grievous wounds reduce her healing a lot.", "Vết Thương Sâu làm giảm mạnh lượng hồi máu của cô.")]),
        champ("LeeSin", 64, "Lee Sin", "Lee Sin", &["Fighter", "Assassin"], 125, (8, 5, 3),
              ("Lee Sin gains attack speed after casting.", "Lee Sin được tăng tốc độ đánh sau khi dùng chiêu."),
              &[("Sonic Wave, then dash to the target.", "Sóng Âm rồi lướt tới mục tiêu."),
                ("Safeguard: dash to an ally and gain a shield.", "Lướt tới đồng minh và nhận lá chắn."),
                ("Dragon's Rage kicks the target, knocking back.", "Nộ Long Cước đá văng mục tiêu.")],
              &[("Spread out to reduce the impact of Dragon's Rage.", "Hãy tản ra xa để giảm tác động của Nộ Long Cước.")]),
        champ("Khazix", 121, "Kha'Zix", "Kha'Zix", &["Assassin"], 125, (9, 4, 3),
              ("Unseen Threat: isolated enemies take bonus damage.", "Kẻ địch đứng một mình nhận thêm sát thương."),
              &[("Taste Their Fear deals damage and applies grievous wounds.", "Gây sát thương và gây Vết Thương Sâu, giảm hồi máu."),
                ("Leap to an area.", "Nhảy tới một khu vực."),
                ("Void Assault: becomes invisible.", "Trở nên tàng hình.")],
              &[("Stay grouped against Kha'Zix.", "Hãy đi cùng đồng đội khi đối đầu Kha'Zix.")]),
        champ("MonkeyKing", 62, "Wukong", "Ngộ Không", &["Fighter", "Tank"], 175, (8, 5, 2),
              ("Stone Skin grants armor.", "Da Đá tăng giáp."),
              &[("Cyclone knocks up enemies.", "Lốc Xoáy hất tung kẻ địch."),
                ("Nimbus Strike: dash to an enemy.", "Lướt tới kẻ địch.")],
              &[("Wukong's decoy can fool you.", "Phân thân của Ngộ Không có thể đánh lừa bạn.")]),
    ]
}

/// The tables of test_draft_search.py's `COACH_PY` (as lc-draft would pass them).
fn tables() -> StaticTables {
    let s = |x: &str| x.to_string();
    StaticTables {
        counters: vec![
            (s("UTILITY"), s("Soraka"), s("Khazix"), s("giảm hồi máu và bắt lẻ")),
            (s("TOP"), s("Malphite"), s("LeeSin"), s("cơ động, né chiêu cuối")),
        ],
        combos: vec![(s("MonkeyKing"), s("Malphite"), s("hất tung"), s("Malphite R rồi Ngộ Không R."))],
        roles: vec![
            (s("Malphite"), vec![s("TS")]),
            (s("Soraka"), vec![s("S")]),
            (s("LeeSin"), vec![s("J")]),
            (s("Khazix"), vec![s("J")]),
            (s("MonkeyKing"), vec![s("JT")]),
        ],
        tiers: vec![],
    }
}

/// Python `Base.setUpClass` (line 75) + `tearDownClass`.
struct Fx {
    tmp: PathBuf,
    cfg: KbConfig,
    tables: StaticTables,
}

impl Fx {
    fn new(tag: &str, no_fts: bool) -> Fx {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let tmp = std::env::temp_dir().join(format!("dstest_{tag}_{}_{nanos}", std::process::id()));
        let draft = tmp.join("draft");
        let base = tmp.join(if no_fts { "kb_nofts" } else { "kb" });
        std::fs::create_dir_all(base.join("cache")).unwrap();
        std::fs::create_dir_all(&draft).unwrap();
        let fx = fixture();
        for (loc, idx) in [("en_US", 1), ("vi_VN", 2)] {
            let data: serde_json::Map<String, Value> =
                fx.iter().map(|c| (c.0.clone(), if idx == 1 { c.1.clone() } else { c.2.clone() })).collect();
            let doc = json!({"type": "champion", "version": V, "data": data});
            std::fs::write(base.join("cache").join(format!("{loc}_championFull_{V}.json")), doc.to_string()).unwrap();
        }
        std::fs::write(draft.join("notes.md"), "# notes\nLee Sin: chơi tốt nhất khi có đồng đội đi cùng\n").unwrap();
        let m = json!({"patch": "26.23", "min_games": 100, "matchups": {"TOP": {"Malphite": {
            "Wukong": {"winrate": 54.0, "games": 900}, "Lee Sin": {"winrate": 0.6, "games": 5}}}}});
        std::fs::write(draft.join("matchups.json"), m.to_string()).unwrap();
        let cfg = KbConfig {
            db_path: base.join("kb.sqlite"),
            base,
            draft_dir: draft,
            offline: true,
            vectors: "hash".into(),
            force_no_fts: no_fts,
        };
        let tables = tables();
        build_index(&cfg, &tables, true).unwrap();
        Fx { tmp, cfg, tables }
    }

    fn kb(&self) -> Kb {
        Kb::open(self.cfg.clone(), &self.tables).unwrap()
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

fn champs(hits: &[lc_knowledge::SearchHit]) -> Vec<&str> {
    hits.iter().map(|h| h.champion.as_str()).collect()
}

// ---------------------------------------------------------------- class T(Base)

#[test]
fn test_build() {
    let fx = Fx::new("build", false);
    let st = stats(&fx.kb());
    assert_eq!(st["champions"], 5);
    assert_eq!(st["vector_backend"], "hash");
    assert!(st["kinds"]["counter_note"].as_i64().unwrap_or(0) > 0, "{st}");
    assert!(st["kinds"]["combo"].as_i64().unwrap_or(0) > 0, "{st}");
    assert_eq!(st["matchup_rows"], 1); // the 5-game row is below min_games
}

#[test]
fn test_alias_resolution() {
    let fx = Fx::new("alias", false);
    let kb = fx.kb();
    let cases = [
        ("Lee Sin", "LeeSin"), ("LeeSin", "LeeSin"), ("lee", "LeeSin"), ("Kha'Zix", "Khazix"), ("khazix", "Khazix"),
        ("Wukong", "MonkeyKing"), ("MonkeyKing", "MonkeyKing"), ("Ngộ Không", "MonkeyKing"),
        ("ngo khong", "MonkeyKing"), ("malfite", "Malphite"), ("SORAKA", "Soraka"),
    ];
    for (q, want) in cases {
        assert_eq!(resolve_champion(&kb, q).as_deref(), Some(want), "{q}");
    }
    assert_eq!(resolve_champion(&kb, "zzqqxx"), None);
}

#[test]
fn test_fts_ranking() {
    let fx = Fx::new("fts", false);
    let kb = fx.kb();
    let hits = search(&kb, "heal ally", 3, None, &[], true);
    assert_eq!(hits[0].champion, "Soraka", "{hits:?}");
    let hits = search(&kb, "hất tung", 5, None, &[], true);
    assert!(champs(&hits).iter().any(|c| *c == "Malphite" || *c == "MonkeyKing"), "{hits:?}");
}

#[test]
fn test_vietnamese_no_diacritics() {
    let fx = Fx::new("vi", false);
    let kb = fx.kb();
    let a = search(&kb, "địch hồi máu nhiều", 3, None, &[], true);
    let b = search(&kb, "dich hoi mau nhieu", 3, None, &[], true);
    assert_eq!(a[0].champion, "Soraka", "{a:?}");
    assert_eq!(b[0].champion, "Soraka", "{b:?}");
}

#[test]
fn test_role_and_kind_filters() {
    let fx = Fx::new("filters", false);
    let kb = fx.kb();
    let hits = search(&kb, "lướt", 10, Some("JUNGLE"), &["spell"], true);
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|h| h.kind == "spell"), "{hits:?}");
    assert!(hits.iter().all(|h| ["LeeSin", "Khazix", "MonkeyKing"].contains(&h.champion.as_str())), "{hits:?}");
}

#[test]
fn test_vector_fuzzy_typo() {
    let fx = Fx::new("vec", false);
    let kb = fx.kb();
    let vec = kb.vector(&fold("malfite"), 80);
    let top = vec[0].0;
    assert_eq!(kb.doc(top).unwrap().champion, "Malphite");
    assert_eq!(search(&kb, "malfite", 1, None, &[], true)[0].champion, "Malphite");
}

#[test]
fn test_counters_with_reasons() {
    let fx = Fx::new("counters", false);
    let kb = fx.kb();
    let res = counters_for(&kb, "Soraka", None, 5);
    assert!(!res.is_empty());
    let kz: Vec<_> = res.iter().filter(|r| r.champion == "Khazix").collect();
    assert!(!kz.is_empty(), "{res:?}");
    assert!(!kz[0].reasons.is_empty());
    assert!(kz[0].reasons.iter().any(|x| x.contains("hồi máu")), "{:?}", kz[0].reasons);
    assert!(!kz[0].evidence.is_empty(), "{:?}", kz[0]);
    let mres = counters_for(&kb, "Malphite", Some("TOP"), 5);
    let mk: Vec<_> = mres.iter().filter(|r| r.champion == "MonkeyKing").collect();
    assert!(!mk.is_empty() && mk[0].reasons.iter().any(|x| x.contains("54.0%")), "{mres:?}");
    assert!(counters_for(&kb, "not a champ", None, 5).is_empty());
}

#[test]
fn test_explain() {
    let fx = Fx::new("explain", false);
    let kb = fx.kb();
    let t = explain(&kb, "lee sin");
    assert!(t.contains("Lee Sin"), "{t}");
    assert!(t.contains("Đi rừng"), "{t}");
    assert!(t.contains("đồng đội đi cùng"), "{t}"); // owner's note
    assert!(explain(&kb, "zzqqxx").contains("Không tìm thấy"));
}

#[test]
fn test_performance_smoke() {
    let fx = Fx::new("perf", false);
    let kb = fx.kb();
    search(&kb, "warm up", 5, None, &[], true);
    let qs = ["địch hồi máu nhiều", "malfite", "lá chắn", "khống chế cứng", "Lee Sin lướt"];
    let t = Instant::now();
    for _ in 0..20 {
        for q in qs {
            search(&kb, q, 5, None, &[], true);
        }
        counters_for(&kb, "Soraka", None, 5);
    }
    let per = t.elapsed().as_secs_f64() * 1000.0 / (20.0 * (qs.len() as f64 + 1.0));
    assert!(per < 50.0, "{per:.1} ms per call");
}

// ---------------------------------------------------------------- class TIncremental(Base)

#[test]
fn test_incremental_and_notes() {
    let fx = Fx::new("incr", false);
    let again = build_index(&fx.cfg, &fx.tables, false).unwrap();
    assert!(again.rebuilt_groups.is_empty(), "{:?}", again.rebuilt_groups);
    {
        let kb = fx.kb();
        let hits = search(&kb, "chuyên gia bắt rồng", 1, None, &[], true);
        assert_ne!(hits[0].kind, "note");
    }
    std::thread::sleep(std::time::Duration::from_millis(1100));
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(fx.cfg.notes_path()).unwrap();
        f.write_all("Soraka [UTILITY]: chuyen gia bat rong khi doi minh manh\n".as_bytes()).unwrap();
        f.write_all("Malphite > Soraka: lao vào bắt Soraka đứng sai vị trí\n".as_bytes()).unwrap();
    }
    let r = build_index(&fx.cfg, &fx.tables, false).unwrap();
    assert_eq!(r.rebuilt_groups, vec!["notes".to_string()]);
    let kb = fx.kb();
    let hit = &search(&kb, "chuyên gia bắt rồng", 1, None, &[], true)[0];
    assert_eq!((hit.champion.as_str(), hit.kind.as_str(), hit.role.as_deref()), ("Soraka", "note", Some("UTILITY")));
    let c = counters_for(&kb, "Soraka", None, 5);
    let m: Vec<_> = c.iter().filter(|x| x.champion == "Malphite").collect();
    assert!(!m.is_empty() && m[0].explicit && m[0].sources.iter().any(|s| s == "notes.md"), "{c:?}");
}

// ---------------------------------------------------------------- class TNoFTS(Base)

#[test]
fn test_fallback_bm25() {
    let fx = Fx::new("nofts", true);
    let kb = fx.kb();
    assert_eq!(stats(&kb)["fts5"], false);
    assert!(!kb.fts());
    assert_eq!(search(&kb, "dich hoi mau nhieu", 1, None, &[], true)[0].champion, "Soraka");
    assert_eq!(search(&kb, "heal ally", 1, None, &[], true)[0].champion, "Soraka");
    assert!(!counters_for(&kb, "Soraka", None, 5).is_empty());
}

#[test]
fn test_no_vectors() {
    let fx = Fx::new("novec", true);
    let mut cfg = fx.cfg.clone();
    cfg.vectors = "off".into();
    build_index(&cfg, &fx.tables, true).unwrap();
    let kb = Kb::open(cfg.clone(), &fx.tables).unwrap();
    assert_eq!(stats(&kb)["vectors"], 0);
    assert_eq!(search(&kb, "Soraka heal", 1, None, &[], true)[0].champion, "Soraka");
    cfg.vectors = "hash".into();
    build_index(&cfg, &fx.tables, true).unwrap();
}

#[test]
fn rusqlite_bundled_has_fts5() {
    // runs now: the bundled SQLite must have FTS5, otherwise the Python fallback path is mandatory
    let c = rusqlite::Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE VIRTUAL TABLE t USING fts5(x); INSERT INTO t VALUES('rong baron');").unwrap();
    let n: i64 = c.query_row("SELECT count(*) FROM t WHERE t MATCH 'baron'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
}

/// Reads a kb.sqlite built by Python draft_search.py (schema v3) without rebuilding it.
/// Run: `LC_KB_PYTHON_DB=%USERPROFILE%\lol_coach_logs\draft_search\kb.sqlite cargo test -p lc-knowledge -- --ignored`
/// (the file is copied to a temp dir first; the original is never written).
#[test]
#[ignore = "needs LC_KB_PYTHON_DB pointing at a Python-built kb.sqlite"]
fn reads_python_built_db() {
    let src = PathBuf::from(std::env::var("LC_KB_PYTHON_DB").expect("LC_KB_PYTHON_DB"));
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let tmp = std::env::temp_dir().join(format!("dspy_{nanos}"));
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::copy(&src, tmp.join("kb.sqlite")).unwrap();
    let cfg = KbConfig { offline: true, ..KbConfig::with_base(&tmp) };
    let kb = Kb::load(cfg).unwrap();
    let st = stats(&kb);
    assert!(st["champions"].as_i64().unwrap() > 100, "{st}");
    assert_eq!(resolve_champion(&kb, "ngo khong").as_deref(), Some("MonkeyKing"));
    assert_eq!(search(&kb, "dich hoi mau nhieu", 3, None, &[], true).len(), 3);
    assert!(!counters_for(&kb, "Soraka", None, 5).is_empty());
    assert!(explain(&kb, "Lee Sin").contains("Lee Sin"));
    drop(kb);
    let _ = std::fs::remove_dir_all(&tmp);
}
