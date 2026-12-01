//! `lc-core`: types every other crate speaks. No I/O, no threads, no heavy deps.
//!
//! Contracts frozen in phase 1 (change only with a note in docs/MIGRATION.md):
//! - [`GameSnapshot`]: typed view of `GET https://127.0.0.1:2999/liveclientdata/allgamedata`
//!   (the `data: dict` every Python `step(data)` receives).
//! - [`Tip`]: one line for the overlay / TTS (Python: the `{"type":"tip",...}` JSON line that
//!   `overlay_engine.py::tip` emits, lines 52-64).
//! - [`Coach`]: anything that turns snapshots into tips (Python `Coach.step`, `MayhemAdvisor.step`).
//! - [`Config`]: constants that were module globals in Python (POLL_SEC, VOICE, ...).
//! - [`Command`] / [`EngineEvent`]: the UI <-> engine messages (was the stdin/stdout JSON
//!   protocol between overlay-rs and overlay_engine.py; now an in-process channel).

pub mod config;
pub mod error;
pub mod golden;
pub mod paths;
pub mod snapshot;
pub mod tip;

pub use config::Config;
pub use error::{Error, Result};
pub use snapshot::{ActivePlayer, Event, GameData, GameSnapshot, Item, Player, Scores, SummonerSpell};
pub use tip::{parts, tip_meta, AugmentCard, Category, Part, Priority, Span, SpanKind, Tip, TipOut, PICK_TTL_SECS};

/// UI -> engine commands. Python: the stdin JSON protocol of `overlay_engine.py` (docstring
/// lines 1-12, handled in `main` lines 97-150). In the single binary these travel over a channel
/// (`lol_coach::Engine::cmd_tx`); the JSON form (`{"cmd":"pick","index":2}`) stays for tests/tools.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// OCR the ARAM augment cards now (button). Besides this, OCR runs only in ARAM Mayhem at an
    /// augment milestone level not read yet (decided inside lc-aram `MayhemAdvisor::step`); never in SR.
    Ocr,
    Pause,
    Resume,
    TogglePause,
    /// ARAM: choose card "1" | "2" | "3" or a typed name (Python `MayhemAdvisor.choose`, line 1423).
    Choose { which: String },
    /// ARAM: the player confirms the card taken, 1..=3 (Python overlay cmd "pick" ->
    /// `MayhemAdvisor.pick`). Wave 3 addition.
    Pick {
        #[serde(alias = "which")]
        index: u32,
    },
    /// ARAM: reset game state, keep champion (overlay_engine.py lines 137-141).
    Reset,
    /// Lane answer for "Chưa rõ bạn đi đường nào" (Python `Coach.set_position`, line 844, keys 1-5).
    SetPosition { key: String },
    /// "Where is the enemy jungler?" (Python console key `j` -> `Coach.jungle_answer`, line 1826).
    JungleAnswer,
    /// "Thử giọng": speak a fixed Vietnamese line now (lc-tts `speak_test`). Wave 3 addition.
    TtsTest,
    Quit,
}

/// Engine -> UI events. Python: stdout JSON lines of `overlay_engine.py` (`emit`, lines 43-50).
/// The JSON shape is what overlay-tauri `handle` already parses (`type` = tip | augments |
/// augments_hide | status | error | exit).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EngineEvent {
    /// One line for the log window. When `say` is true the ENGINE has already sent it to TTS:
    /// the UI must not speak it again.
    Tip(TipOut),
    /// ARAM augment choice screen: up to 3 cards in screen order (left -> right). Wave 3 addition.
    Augments { level: i64, cards: Vec<AugmentCard> },
    /// Hide the cards (card picked, left ARAM, game over). Wave 3 addition.
    AugmentsHide,
    Status { paused: bool, in_game: bool },
    Error { text: String },
    Exit,
}

/// Something that coaches from live snapshots.
///
/// Python sources: `lol_coach.Coach` (`detect` line 872, `step` line 834, `summarize` 1931) and
/// `aram_mayhem.MayhemAdvisor` (`step` 1313). Implementations must be cheap: `step` runs every
/// `Config::poll_sec` (0.5 s) in game and must never block on network or OCR.
pub trait Coach: Send {
    /// Short id for logs ("sr", "aram").
    fn name(&self) -> &'static str;

    /// Every candidate line of this poll, unranked (Python `Coach.detect`).
    /// Golden tests compare this list exactly (text + order).
    fn detect(&mut self, snap: &GameSnapshot) -> Vec<Tip>;

    /// Lines to speak now: `detect` + selection (Python `Coach.step`: TipSelector picks at most
    /// one per turn). Default = everything `detect` returns (MayhemAdvisor has no selector).
    fn step(&mut self, snap: &GameSnapshot) -> Vec<Tip> {
        self.detect(snap)
    }

    /// React to a UI command; default ignores it.
    fn command(&mut self, _cmd: &Command, _snap: Option<&GameSnapshot>) -> Vec<Tip> {
        Vec::new()
    }

    /// End-of-game summary text (Python `Coach.summarize`), if this coach has one.
    fn summarize(&self) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_json_matches_python_protocol() {
        let c: Command = serde_json::from_str(r#"{"cmd":"choose","which":"2"}"#).unwrap();
        assert_eq!(c, Command::Choose { which: "2".into() });
        let c: Command = serde_json::from_str(r#"{"cmd":"toggle_pause"}"#).unwrap();
        assert_eq!(c, Command::TogglePause);
        let c: Command = serde_json::from_str(r#"{"cmd":"pick","index":2}"#).unwrap();
        assert_eq!(c, Command::Pick { index: 2 });
        let c: Command = serde_json::from_str(r#"{"cmd":"pick","which":3}"#).unwrap();
        assert_eq!(c, Command::Pick { index: 3 });
        let c: Command = serde_json::from_str(r#"{"cmd":"tts_test"}"#).unwrap();
        assert_eq!(c, Command::TtsTest);
    }

    #[test]
    fn event_json_matches_overlay_protocol() {
        let t = Tip::with("Mua Giáp Gai", Category::General, Priority::Low);
        let ev = EngineEvent::Tip(TipOut::from_tip(&t, &[Span { start: 4, end: 13, kind: SpanKind::Item }]));
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["type"], "tip");
        assert_eq!(v["text"], "Mua Giáp Gai");
        assert_eq!(v["category"], "general");
        assert_eq!(v["priority"], "low");
        assert_eq!(v["say"], true);
        assert_eq!(v["parts"], serde_json::json!([{"text": "Mua ", "kind": null}, {"text": "Giáp Gai", "kind": "item"}]));
        let card = AugmentCard {
            id: "a".into(),
            name: "Lõi".into(),
            tier: "S".into(),
            win_rate: Some(0.55),
            pick_rate: None,
            tag: "x".into(),
            is_best_pick: true,
        };
        let v = serde_json::to_value(EngineEvent::Augments { level: 7, cards: vec![card] }).unwrap();
        assert_eq!(v["type"], "augments");
        assert_eq!(v["cards"][0]["winRate"], 0.55);
        assert_eq!(v["cards"][0]["isBestPick"], true);
        let back: EngineEvent = serde_json::from_value(v).unwrap();
        assert!(matches!(back, EngineEvent::Augments { level: 7, .. }));
        assert_eq!(serde_json::to_value(EngineEvent::AugmentsHide).unwrap()["type"], "augments_hide");
        let s: EngineEvent = serde_json::from_str(r#"{"type":"status","paused":false,"in_game":true}"#).unwrap();
        assert_eq!(s, EngineEvent::Status { paused: false, in_game: true });
    }
}
