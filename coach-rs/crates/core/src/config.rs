//! Runtime configuration: the Python module-level constants that are not game data.
//! Game-data constants (tip tables, timers, champion lists) live in the crate that uses them.

use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Config {
    /// In-game poll interval. Python `lol_coach.POLL_SEC` = 0.5 (line 39).
    pub poll_sec: f64,
    /// Out-of-game poll interval. Python `POLL_IDLE_SEC` = 2.0 (line 40).
    pub poll_idle_sec: f64,
    /// TCP connect probe to 127.0.0.1:2999. Python `API_CONNECT_TIMEOUT` = 0.3 (line 41).
    pub api_connect_timeout: Duration,
    /// Full request timeout once the API is up. Python `urlopen(..., timeout=2)` (line 245).
    pub api_read_timeout: Duration,
    /// LCU request timeout. Python `draft_coach.LcuClient.get` timeout=2.0 (line 730).
    pub lcu_timeout: Duration,
    /// edge-tts voice. MUST be vi-VN (`lc_tts::require_vietnamese`). Python `VOICE` (line 42).
    pub voice: String,
    /// Python `SPEECH_RATE` = "+25%" (line 43).
    pub speech_rate: String,
    /// Live Client endpoint. Python `API_URL` (line 37).
    pub api_url: String,
    /// Data Dragon base. Python `item_names.DDRAGON` (line 20).
    pub ddragon_url: String,
    /// Language for item/champion names. Always "vi_VN" (hard constraint).
    pub ddragon_locale: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            poll_sec: 0.5,
            poll_idle_sec: 2.0,
            api_connect_timeout: Duration::from_millis(300),
            api_read_timeout: Duration::from_secs(2),
            lcu_timeout: Duration::from_secs(2),
            voice: "vi-VN-HoaiMyNeural".into(),
            speech_rate: "+25%".into(),
            api_url: "https://127.0.0.1:2999/liveclientdata/allgamedata".into(),
            ddragon_url: "https://ddragon.leagueoflegends.com".into(),
            ddragon_locale: "vi_VN".into(),
        }
    }
}

impl Config {
    /// Defaults overridden by env vars (`LOL_COACH_VOICE`, `LOL_COACH_RATE`).
    /// A non-vi-VN voice is rejected later by `lc_tts::require_vietnamese`.
    pub fn from_env() -> Self {
        let mut c = Self::default();
        if let Ok(v) = std::env::var("LOL_COACH_VOICE") {
            c.voice = v;
        }
        if let Ok(v) = std::env::var("LOL_COACH_RATE") {
            c.speech_rate = v;
        }
        c
    }
}
