//! Cầu nối engine in-process (crate `lol_coach`) <-> giao diện React. Thuần (không Tauri, không Win32) để test
//! được không cần GUI:
//!
//! * lệnh từ giao diện (`engine_cmd`: "ocr" | "pause" | "resume" | "reset" | "pick" 1-3 | "choose" 1-3 |
//!   "tts_test") -> [`lol_coach::Command`] gửi qua `CommandSender`;
//! * [`EngineEvent`] -> [`Action`] mà main.rs áp lên cửa sổ, với payload đúng kiểu TS trong `src/api.ts`
//!   (`Tip`, `Status`, `CardsPayload`/`AugmentCardData`).
//!
//! TTS: tip `say=true` ĐÃ được engine đọc (lc-tts Piper vi-VN, qua trait `Speaker`). [`Action::Tip`] mang cờ
//! `say` CHỈ để hiển thị (chế độ "chỉ tip đang đọc" + hình tròn màu lam); overlay không có đường nào đọc lại.
use std::sync::Arc;

use lol_coach::{AugmentCard, Command, EngineEvent, Part};
use serde::Serialize;

/// Một dòng tip cho cửa sổ log (`Tip` trong api.ts).
#[derive(Serialize, Clone, Debug)]
pub struct TipOut {
    pub id: u64,
    /// HH:MM:SS (chỉ để hiển thị; file log dùng ISO)
    pub when: String,
    /// thời điểm (ms epoch) để cửa sổ log dọn tip hết hạn
    pub ts: u64,
    pub text: String,
    /// `{text, kind}`; kind = "item" | "champion" | "objective" | "spell" | null
    pub parts: Vec<Part>,
    pub category: String,
    pub high: bool,
    pub error: bool,
    /// engine đã đưa tip này cho TTS (say=true). Chỉ hiển thị.
    pub spoken: bool,
    /// ước lượng lúc đọc xong (ms epoch; 0 = không đọc). lc-tts không báo hết câu nên ước theo độ dài câu
    /// và hàng đợi (các câu đọc nối tiếp nhau) — xem [`speak_ms`].
    pub speak_end: u64,
}

/// Ước lượng thời gian đọc một câu tiếng Việt (Piper vi-VN, tốc độ mặc định ~13 ký tự/s) + độ trễ tổng hợp.
pub fn speak_ms(text: &str) -> u64 {
    let n = text.chars().filter(|c| !c.is_whitespace()).count() as u64;
    (700 + n * 75).clamp(1200, 15_000)
}

/// `Status` trong api.ts.
#[derive(Serialize, Clone, Debug)]
pub struct StatusOut {
    pub paused: bool,
    pub in_game: bool,
    pub engine_dead: Option<String>,
    pub collapsed: bool,
    /// header đang nhận chuột (luôn true trừ chế độ header_requires_ctrl)
    pub interactive: bool,
    pub requires_ctrl: bool,
    pub bg_alpha: f32,
    pub font_tip: f32,
    pub font_entity: f32,
    pub hide_after_s: f32,
    pub max_tips: usize,
    pub log_width: f32,
    /// cửa sổ thẻ lõi đang có dữ liệu (header hiện "Đổi lõi" + nút "Chọn lõi 1..n")
    pub cards_shown: bool,
    /// số thẻ đang hiện (0..3): số nút "Chọn lõi"
    pub cards_n: usize,
    pub aug_card_w: f32,
    pub aug_gap: f32,
    /// nút "Lịch sử": true = hiện các tip gần đây; false = chỉ tip đang đọc (lưu overlay_config.json)
    pub show_history: bool,
    /// hình tròn màu lam tới mốc này (ms epoch): đang OCR hoặc đang đọc TTS (ước lượng); 0 = rảnh
    pub busy_until: u64,
    /// TTS đang bật (false: chế độ "chỉ tip đang đọc" hiện tip mới nhất thay vì tip được đọc)
    pub tts: bool,
}

/// `CardsPayload` trong api.ts. `picked` = thẻ người chơi vừa xác nhận (1-based) -> huy hiệu "Đã chọn".
#[derive(Serialize, Clone, Debug)]
pub struct CardsOut {
    pub cards: Arc<[AugmentCard]>,
    pub level: u32,
    pub picked: Option<u32>,
}

/// Việc overlay làm với một sự kiện engine.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// `say`: engine đã đọc tip này (chỉ để hiển thị)
    Tip { text: String, parts: Vec<Part>, category: String, high: bool, error: bool, say: bool },
    Cards { level: u32, cards: Vec<AugmentCard> },
    HideCards,
    Status { paused: bool, in_game: bool },
    /// engine đã dừng (sự kiện cuối)
    Exit,
}

pub fn action(ev: EngineEvent) -> Action {
    match ev {
        EngineEvent::Tip(t) => Action::Tip {
            category: t.category.as_str().to_string(),
            high: t.priority == lc_core::Priority::High,
            error: false,
            say: t.say,
            parts: t.parts,
            text: t.text,
        },
        EngineEvent::Augments { level, cards } => Action::Cards { level: level.clamp(0, 99) as u32, cards: normalize_cards(cards) },
        EngineEvent::AugmentsHide => Action::HideCards,
        EngineEvent::Status { paused, in_game } => Action::Status { paused, in_game },
        EngineEvent::Error { text } => Action::Tip { text: format!("[LỖI] {text}"), parts: vec![], category: "error".into(), high: false, error: true, say: false },
        EngineEvent::Exit => Action::Exit,
    }
}

/// Lệnh từ giao diện -> Command. Chỉ các lệnh này (OCR chỉ khi người dùng bấm nút; bản thân Command không
/// bấm/gõ vào game — phím 1..3 do main.rs `pick_card` gửi riêng sau `Pick`).
pub fn command(cmd: &str, which: Option<&str>) -> Result<Command, String> {
    let card = || match which.map(str::trim) {
        Some(w @ ("1" | "2" | "3")) => Ok(w),
        _ => Err("lựa chọn không hợp lệ (1-3)".to_string()),
    };
    Ok(match cmd {
        "ocr" => Command::Ocr,
        "pause" => Command::Pause,
        "resume" => Command::Resume,
        "reset" => Command::Reset,
        "tts_test" => Command::TtsTest,
        "pick" => Command::Pick { index: card()?.parse().unwrap_or(1) },
        "choose" => Command::Choose { which: card()?.to_string() },
        _ => return Err(format!("lệnh không cho phép: {cmd}")),
    })
}

fn rate(x: Option<f64>) -> Option<f64> {
    let x = x.filter(|v| v.is_finite())?;
    Some(if x > 1.0 { x / 100.0 } else { x }.clamp(0.0, 1.0))
}

/// Tối đa 3 thẻ (thứ tự trái -> phải trên màn hình), bậc ∈ {S+,S,A,B}, tỉ lệ 0..1, tag <= 48 ký tự.
pub fn normalize_cards(cards: Vec<AugmentCard>) -> Vec<AugmentCard> {
    cards
        .into_iter()
        .take(3)
        .enumerate()
        .map(|(i, mut c)| {
            let tier = c.tier.trim().to_uppercase();
            c.tier = if ["S+", "S", "A", "B"].contains(&tier.as_str()) { tier } else { "B".into() };
            if c.id.is_empty() {
                c.id = format!("card{i}");
            }
            c.win_rate = rate(c.win_rate);
            c.pick_rate = rate(c.pick_rate);
            if c.tag.chars().count() > 48 {
                c.tag = c.tag.chars().take(48).collect();
            }
            c
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::sync::mpsc::Receiver;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use lc_core::{Category, Config, Priority, SpanKind, Tip};
    use lol_coach::{Engine, EngineCore, EngineOptions, Input, Speaker};
    use serde_json::Value;

    const API_TS: &str = include_str!("../../src/api.ts");

    /// Tên trường của `export interface <name> { ... }` trong api.ts.
    fn ts_fields(iface: &str) -> BTreeSet<String> {
        let start = API_TS.find(&format!("export interface {iface} {{")).unwrap_or_else(|| panic!("api.ts thiếu interface {iface}"));
        let body = &API_TS[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find("\n}").unwrap()];
        body.lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("/") && !l.starts_with('*'))
            .filter_map(|l| l.split(':').next().filter(|_| l.contains(':')))
            .map(|k| k.trim().trim_end_matches('?').to_string())
            .filter(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .collect()
    }

    fn keys(v: &Value) -> BTreeSet<String> {
        v.as_object().expect("object").keys().cloned().collect()
    }

    fn card(id: &str, tier: &str, wr: Option<f64>) -> AugmentCard {
        AugmentCard { id: id.into(), name: format!("Lõi {id}"), tier: tier.into(), win_rate: wr, pick_rate: Some(0.08), tag: "Tốc đánh".into(), is_best_pick: id == "b" }
    }

    fn status() -> StatusOut {
        StatusOut {
            paused: false,
            in_game: true,
            engine_dead: None,
            collapsed: false,
            interactive: true,
            requires_ctrl: false,
            bg_alpha: 0.78,
            font_tip: 18.0,
            font_entity: 21.0,
            hide_after_s: 30.0,
            max_tips: 6,
            log_width: 540.0,
            cards_shown: true,
            cards_n: 3,
            aug_card_w: 0.2,
            aug_gap: 0.05,
            show_history: false,
            busy_until: 0,
            tts: true,
        }
    }

    #[test]
    fn speak_estimate_is_bounded_and_monotonic() {
        assert_eq!(speak_ms(""), 1200);
        let short = speak_ms("Rồng sắp lên");
        let long = speak_ms("Rồng sắp lên, về giữ mục tiêu và mua Giáp Gai trước khi giao tranh");
        assert!(short < long, "{short} {long}");
        assert!(long <= 15_000);
        assert_eq!(speak_ms(&"a".repeat(10_000)), 15_000);
    }

    /// Speaker giả: ghi lại câu sẽ đọc.
    #[derive(Clone, Default)]
    struct Rec(Arc<Mutex<Vec<String>>>);
    impl Speaker for Rec {
        fn speak(&self, tip: &Tip) {
            self.0.lock().unwrap().push(tip.text.clone());
        }
        fn flush(&self) {
            self.0.lock().unwrap().push("<flush>".into());
        }
        fn test(&self) {
            self.0.lock().unwrap().push("<test>".into());
        }
    }

    fn next(rx: &Receiver<EngineEvent>) -> EngineEvent {
        rx.recv_timeout(Duration::from_secs(5)).expect("engine không phát sự kiện trong 5 s")
    }

    /// Engine headless: Live Client trỏ cổng đóng (không có game, không mạng), speaker = Rec.
    fn headless(rec: &Rec) -> Engine {
        let cfg = Config {
            api_url: "http://127.0.0.1:9/liveclientdata/allgamedata".into(),
            poll_sec: 0.05,
            poll_idle_sec: 0.05,
            api_connect_timeout: Duration::from_millis(50),
            ..Config::default()
        };
        let mut o = EngineOptions::headless(cfg);
        o.speaker = Some(Box::new(rec.clone()));
        Engine::start(o)
    }

    #[test]
    fn tip_json_matches_api_ts() {
        let ev = EngineEvent::Tip(lol_coach::TipOut {
            text: "Mua Giáp Gai".into(),
            category: Category::ObjectiveTimer,
            priority: Priority::High,
            say: true,
            ttl: Some(8.0),
            parts: vec![Part { text: "Mua ".into(), kind: None }, Part { text: "Giáp Gai".into(), kind: Some(SpanKind::Item) }],
        });
        let Action::Tip { text, parts, category, high, error, say } = action(ev) else { panic!("không phải tip") };
        assert_eq!((category.as_str(), high, error, say), ("objective_timer", true, false, true));
        let speak_end = 1 + speak_ms(&text);
        let t = TipOut { id: 1, when: "12:00:00".into(), ts: 1, text, parts, category, high, error, spoken: say, speak_end };
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(keys(&v), ts_fields("Tip"));
        assert_eq!(keys(&v["parts"][0]), ts_fields("Part"));
        assert_eq!(v["parts"][0]["kind"], Value::Null);
        assert_eq!(v["parts"][1]["kind"], "item");
    }

    #[test]
    fn status_and_cards_json_match_api_ts() {
        assert_eq!(keys(&serde_json::to_value(status()).unwrap()), ts_fields("Status"));
        let Action::Cards { level, cards } = action(EngineEvent::Augments { level: 7, cards: vec![card("a", "a", Some(52.4)), card("b", "S+", Some(0.571)), card("c", "?", None), card("d", "S", None)] }) else {
            panic!("không phải thẻ")
        };
        assert_eq!(level, 7);
        assert_eq!(cards.len(), 3, "tối đa 3 thẻ");
        assert_eq!(cards.iter().map(|c| c.tier.as_str()).collect::<Vec<_>>(), ["A", "S+", "B"]);
        assert_eq!(cards[0].win_rate, Some(0.524), "0..100 đổi về 0..1");
        let out = CardsOut { cards: cards.into(), level, picked: Some(2) };
        let v = serde_json::to_value(&out).unwrap();
        assert_eq!(keys(&v), ts_fields("CardsPayload"));
        assert_eq!(keys(&v["cards"][0]), ts_fields("AugmentCardData"));
        assert_eq!(v["cards"][1]["isBestPick"], true);
        assert_eq!(v["cards"][2]["winRate"], Value::Null);
        assert_eq!(v["picked"], 2);
        assert_eq!(action(EngineEvent::AugmentsHide), Action::HideCards);
    }

    #[test]
    fn ui_commands_map_to_engine_commands() {
        assert_eq!(command("ocr", None), Ok(Command::Ocr));
        assert_eq!(command("pause", None), Ok(Command::Pause));
        assert_eq!(command("resume", None), Ok(Command::Resume));
        assert_eq!(command("reset", None), Ok(Command::Reset));
        assert_eq!(command("tts_test", None), Ok(Command::TtsTest));
        assert_eq!(command("pick", Some("2")), Ok(Command::Pick { index: 2 }));
        assert_eq!(command("choose", Some("3")), Ok(Command::Choose { which: "3".into() }));
        assert!(command("pick", Some("4")).is_err());
        assert!(command("pick", None).is_err());
        assert!(command("quit", None).is_err(), "giao diện không được tắt engine bằng engine_cmd");
        // cùng lệnh dạng JSON (giao thức stdin cũ) cũng ra đúng Command
        assert_eq!(serde_json::from_str::<Command>(r#"{"cmd":"pick","index":2}"#).unwrap(), Command::Pick { index: 2 });
    }

    #[test]
    fn engine_headless_round_trip() {
        let rec = Rec::default();
        let eng = headless(&rec);
        // lời chào: status rồi tip "Engine sẵn sàng" (không đọc)
        assert_eq!(action(next(&eng.event_rx)), Action::Status { paused: false, in_game: false });
        match action(next(&eng.event_rx)) {
            Action::Tip { text, error: false, .. } => assert_eq!(text, lol_coach::engine::READY_LINE),
            a => panic!("{a:?}"),
        }
        let tx = eng.cmd_tx.clone();
        assert!(tx.send(command("pause", None).unwrap()));
        assert_eq!(action(next(&eng.event_rx)), Action::Status { paused: true, in_game: false });
        assert!(tx.send(command("resume", None).unwrap()));
        assert_eq!(action(next(&eng.event_rx)), Action::Status { paused: false, in_game: false });
        assert!(tx.send(command("tts_test", None).unwrap()));
        // headless không có MayhemAdvisor: Pick -> lỗi hiện thành tip đỏ
        tx.send_json(r#"{"cmd":"pick","index":2}"#).unwrap();
        match action(next(&eng.event_rx)) {
            Action::Tip { text, error: true, category, .. } => {
                assert!(text.starts_with("[LỖI] "), "{text}");
                assert_eq!(category, "error");
            }
            a => panic!("{a:?}"),
        }
        let spoken = rec.0.lock().unwrap().clone();
        assert_eq!(spoken, ["<flush>", "<test>"], "Pause xả hàng đợi TTS, Thử giọng gọi Speaker::test");
        assert!(tx.send(Command::Quit));
        while action(next(&eng.event_rx)) != Action::Exit {}
    }

    /// Tip say=true: engine đọc ĐÚNG một lần (Speaker); overlay chỉ hiển thị (`say` trong Action::Tip chỉ để vẽ, không đọc lại).
    #[test]
    fn spoken_tip_is_spoken_once_by_engine() {
        let rec = Rec::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut o = EngineOptions::headless(Config::default());
        o.speaker = Some(Box::new(rec.clone()));
        let mut core = EngineCore::new(o, tx);
        let mut t = Tip::with("Rồng sắp lên, về giữ mục tiêu", Category::ObjectiveTimer, Priority::High);
        t.say = true;
        assert!(core.on_input(Input::Draft(t)));
        let ev = rx.try_recv().unwrap();
        let EngineEvent::Tip(ref out) = ev else { panic!("{ev:?}") };
        assert!(out.say);
        assert!(matches!(action(ev), Action::Tip { high: true, say: true, .. }));
        assert_eq!(*rec.0.lock().unwrap(), ["Rồng sắp lên, về giữ mục tiêu"]);
    }
}
