//! `lol_coach` library: the engine the overlay links IN-PROCESS (no Python, no child process).
//!
//! ```no_run
//! use lol_coach::{Engine, EngineOptions};
//! let engine = Engine::start(EngineOptions::production(lc_core::Config::from_env()));
//! engine.send(lc_core::Command::Pause);
//! for ev in engine.event_rx.iter() {
//!     if ev == lc_core::EngineEvent::Exit { break; }
//!     // forward to the UI: tip / augments / augments_hide / status / error
//! }
//! ```
//!
//! The binary (`src/main.rs`) runs the same engine headless; overlay-tauri will call
//! [`Engine::start`] and forward [`lc_core::EngineEvent`]s to its windows.

pub mod engine;
pub mod sys;

pub use engine::{augment_cards, event_json, CommandSender, Engine, EngineCore, EngineOptions, Input, LoopStats, Speaker};
pub use lc_core::{AugmentCard, Command, EngineEvent, Part, TipOut};
