//! `cargo run --release -p lc-tts --example e2e_local`: the real queue + real local Piper voice, with a
//! silent player (no sound on the speakers). Prints speak() -> first chunk handed to the player.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lc_tts::{Audio, Cache, Engines, PiperSynth, Player, Tts};

struct Silent(Arc<Mutex<Vec<Instant>>>, Option<Instant>);
impl Player for Silent {
    fn begin(&mut self) -> Result<(), String> {
        self.1 = None;
        Ok(())
    }
    fn append(&mut self, a: &Audio) -> Result<(), String> {
        if self.1.is_none() {
            self.0.lock().unwrap().push(Instant::now());
        }
        let now = Instant::now();
        self.1 = Some(self.1.unwrap_or(now).max(now) + Duration::from_secs_f64(a.duration_ms() / 1000.0));
        Ok(())
    }
    fn busy(&self) -> bool {
        self.1.is_some_and(|t| Instant::now() < t)
    }
    fn stop(&mut self) {
        self.1 = None;
    }
}

fn main() {
    let starts = Arc::new(Mutex::new(vec![]));
    let s2 = starts.clone();
    let cache_dir = std::env::temp_dir().join("lc-tts-e2e-cache");
    let _ = std::fs::remove_dir_all(&cache_dir);
    let tts = Tts::start_custom(
        Engines { primary: Box::new(PiperSynth::new(lc_tts::models::models_dir(), "+25%", 1, false)), fallback: None },
        Box::new(move || Box::new(Silent(s2, None)) as Box<dyn Player>),
        Cache::new(Some(cache_dir.clone())),
        Some(Arc::new(|m: &str, ok: bool| println!("REPORT ok={ok}: {m}"))),
    );
    tts.prewarm(&lc_tts::FIXED_PHRASES.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    std::thread::sleep(Duration::from_secs(8)); // load + prewarm
    let lines = [
        ("Bình tĩnh, một mạng chưa quyết định trận. Lúc chờ, xem bản đồ và giờ mục tiêu.", "prewarmed"),
        ("Còn 47 giây ra Baron. Đẩy lính rồi cắm mắt quanh hang Baron.", "new, 2 sentences"),
        ("Máu còn 16%: lùi lại hoặc biến về, đừng đổi chiêu tiếp.", "new"),
    ];
    for (l, what) in lines {
        let n = starts.lock().unwrap().len();
        let t0 = Instant::now();
        tts.speak_str(l, "high", None);
        while starts.lock().unwrap().len() == n && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(2));
        }
        println!("{what}: speak -> first audio {:.0} ms", (starts.lock().unwrap()[n] - t0).as_secs_f64() * 1000.0);
        std::thread::sleep(Duration::from_secs(5));
    }
    tts.speak_test(lc_tts::TEST_LINE);
    std::thread::sleep(Duration::from_secs(3));
    println!("disk cache files: {}", std::fs::read_dir(&cache_dir).map(|d| d.count()).unwrap_or(0));
}
