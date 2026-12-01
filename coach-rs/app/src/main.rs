//! lol-coach: one binary, no Python. Runs the engine (`lol_coach::Engine`: Live Client poll,
//! SR coach / ARAM advisor, champ-select thread, Piper vi-VN TTS) headless; the overlay
//! (overlay-tauri) links the same `Engine` in-process. Single instance, BELOW_NORMAL priority,
//! ISO 8601 log (`~/lol_coach_logs`).

#![cfg_attr(all(windows, not(feature = "console")), windows_subsystem = "windows")]

use lol_coach::{Engine, EngineEvent, EngineOptions};

fn main() {
    lc_log::init("lol_coach_rs");
    let Some(_instance) = lol_coach::sys::single_instance("lol-coach-rs-engine") else {
        lc_log::log("[ENGINE] lol-coach đã chạy rồi: thoát.");
        return;
    };
    lol_coach::sys::lower_process_priority();
    let engine = Engine::start(EngineOptions::production(lc_core::Config::from_env()));
    for ev in engine.event_rx.iter() {
        match ev {
            EngineEvent::Exit => break,
            EngineEvent::Error { text } => lc_log::log(&format!("[LỖI] {text}")),
            EngineEvent::Tip(t) if !t.say => lc_log::log(&t.text),
            _ => {}
        }
    }
}
