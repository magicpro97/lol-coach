//! `lc-tts`: Vietnamese-only speech, synthesized ON THIS MACHINE (no network on the normal path).
//!
//! * Primary: Piper `vi_VN-vais1000-medium` in process ([`piper`]): espeak-ng + onnxruntime, 1 thread,
//!   synth thread at BELOW_NORMAL. First audio after the FIRST sentence (~0.25 s on a Ryzen 5 4600H)
//!   instead of 2-5 s for edge-tts. Models in `%LOCALAPPDATA%\lol-coach\tts-models` ([`models`]),
//!   downloaded once (pinned SHA-256) when missing unless `LOL_COACH_TTS_DOWNLOAD=0`.
//! * Fallback: edge-tts WSS ([`edge`]), OFF by default; `LOL_COACH_TTS_EDGE_FALLBACK=1` enables it and it
//!   needs a credentials provider ([`edge::CredsFn`]). Only vi-VN voices, never English.
//! * Queue policy (= Python `tts_engine.TTSEngine` / old overlay-rs `Tts`): TTL 12 s high / 6 s low,
//!   one line per category (new replaces old), low lines dropped when >2 waiting, max 3 waiting,
//!   high jumps ahead, expired lines dropped at dequeue AND before playback. Synthesis overlaps
//!   playback (two threads); a multi-sentence line starts playing after its first sentence.
//! * Cache: memory (bounded) for every line; disk (`%LOCALAPPDATA%\lol-coach\tts-cache`, WAV/MP3) only
//!   for fixed lines (no digits) and prewarmed phrases. Fixed phrases are pre-synthesized at start-up.
//! * rodio plays in process. Errors are logged (ISO time via lc-log or the host's logger) and reported to
//!   the UI at most once per 60 s; "Thử giọng" always reports.
pub mod edge;
pub mod models;
pub mod piper;

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use lc_core::{Config, Priority};

pub use edge::{CredsFn, EdgeCreds};

const TTL_HIGH: f64 = 12.0;
const TTL_LOW: f64 = 6.0;
const TTL_TEST: f64 = 25.0;
const MAX_WAITING_BEFORE_LOW_DROP: usize = 2;
const MAX_QUEUE: usize = 3;
const MEM_CACHE_MAX: usize = 96;
const RETRY_LOAD_AFTER: Duration = Duration::from_secs(60);

/// Test line of the "Thử giọng" button.
pub const TEST_LINE: &str = "Thử giọng tiếng Việt: lol-coach đang đọc mẹo bình thường.";

/// Fixed lines (no numbers / names) pre-synthesized at start-up into the disk cache.
pub const FIXED_PHRASES: &[&str] = &[
    TEST_LINE,
    "Đã kết nối coach. Chúc bạn đánh tốt.",
    "Bình tĩnh, một mạng chưa quyết định trận. Lúc chờ, xem bản đồ và giờ mục tiêu.",
    "Team đang đánh nhau và đang hơn người. Chạy tới ngay, đừng ăn lính.",
    "Không đọc được thẻ lõi trên màn hình. Mở màn hình chọn lõi rồi bấm OCR, hoặc gõ tên.",
    "Chưa biết bạn chọn thẻ nào ở lần trước; gõ tên lõi đó khi tiện để tôi tính combo đúng.",
    "Đầu trận: tập trung last hit, không đẩy quá cao khi chưa thấy rừng địch.",
];

// ---------------------------------------------------------------- logging

static LOGGER: OnceLock<fn(&str)> = OnceLock::new();

/// Route TTS log lines to the host's logger (overlay-tauri writes overlay_tauri.log). Default: lc-log.
pub fn set_logger(f: fn(&str)) {
    let _ = LOGGER.set(f);
}

pub(crate) fn tlog(msg: &str) {
    match LOGGER.get() {
        Some(f) => f(msg),
        None => lc_log::log(msg),
    }
}

pub(crate) fn fnv64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Python `tts_engine.require_vietnamese_voice` / overlay-rs `tts::require_vietnamese`.
pub fn require_vietnamese(voice: &str) -> lc_core::Result<()> {
    require_vietnamese_str(voice).map_err(|_| lc_core::Error::NotVietnamese(voice.to_string()))
}

pub(crate) fn require_vietnamese_str(voice: &str) -> Result<(), String> {
    if voice.to_ascii_lowercase().starts_with("vi-") {
        Ok(())
    } else {
        Err(format!("Giọng TTS '{voice}' không phải tiếng Việt; chỉ hỗ trợ vi-VN"))
    }
}

// ---------------------------------------------------------------- audio + engines

#[derive(Clone, Debug)]
pub enum Audio {
    Mp3(Arc<Vec<u8>>),
    /// 16-bit mono PCM
    Pcm { rate: u32, samples: Arc<Vec<i16>> },
}

impl Audio {
    pub fn duration_ms(&self) -> f64 {
        match self {
            Audio::Mp3(b) => edge::mp3_ms(b.len()),
            Audio::Pcm { rate, samples } => samples.len() as f64 * 1000.0 / *rate as f64,
        }
    }
}

/// Concatenate the chunks of one line for the cache (all PCM at one rate, or one MP3).
fn join_chunks(chunks: &[Audio]) -> Option<Audio> {
    match chunks {
        [] => None,
        [one] => Some(one.clone()),
        [Audio::Pcm { rate, .. }, ..] => {
            let mut all = vec![];
            for c in chunks {
                match c {
                    Audio::Pcm { rate: r, samples } if r == rate => all.extend_from_slice(samples),
                    _ => return None,
                }
            }
            Some(Audio::Pcm { rate: *rate, samples: Arc::new(all) })
        }
        _ => None,
    }
}

/// A speech engine. `synth` calls `emit` once per ready chunk (sentence); `emit` returns false = stop.
pub trait Synth: Send {
    /// Cache namespace (engine + voice + rate).
    fn key(&self) -> String;
    /// Human label for logs / "Thử giọng".
    fn label(&self) -> String;
    /// Load lazily on the synth thread (may take seconds; may download models).
    fn prepare(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn synth(&mut self, text: &str, emit: &mut dyn FnMut(Audio) -> bool) -> Result<(), String>;
}

pub struct PiperSynth {
    root: PathBuf,
    rate: String,
    threads: usize,
    download: bool,
    voice: Option<piper::PiperVoice>,
}

impl PiperSynth {
    pub fn new(root: PathBuf, rate: &str, threads: usize, download: bool) -> Self {
        PiperSynth { root, rate: rate.into(), threads, download, voice: None }
    }
}

impl Synth for PiperSynth {
    fn key(&self) -> String {
        format!("piper|{}|{}", models::VOICE, self.rate)
    }
    fn label(&self) -> String {
        format!("Piper cục bộ ({})", models::VOICE)
    }
    fn prepare(&mut self) -> Result<(), String> {
        if self.voice.is_some() {
            return Ok(());
        }
        let p = models::ModelPaths::at(&self.root);
        let p = if p.missing().is_empty() {
            p
        } else if self.download {
            tlog(&format!("[TTS] thiếu giọng Piper ở {}, đang tải một lần (~80 MB)", self.root.display()));
            models::ensure(&self.root)?
        } else {
            return Err(format!("thiếu giọng Piper: {:?} (LOL_COACH_TTS_DOWNLOAD=0)", p.missing()));
        };
        let t0 = Instant::now();
        let mut v = piper::PiperVoice::load(&p, &self.rate, self.threads)?;
        let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let t1 = Instant::now();
        v.synth("Sẵn sàng.", &mut |_| true)?; // first run allocates; keep it off the first real line
        tlog(&format!(
            "[TTS] Piper sẵn sàng: {} {} Hz, nạp {load_ms:.0} ms, chạy thử {:.0} ms, {} luồng onnxruntime",
            p.voice_name,
            v.sample_rate,
            t1.elapsed().as_secs_f64() * 1000.0,
            self.threads.clamp(1, 2)
        ));
        self.voice = Some(v);
        Ok(())
    }
    fn synth(&mut self, text: &str, emit: &mut dyn FnMut(Audio) -> bool) -> Result<(), String> {
        self.prepare()?;
        let v = self.voice.as_mut().ok_or("Piper chưa nạp")?;
        let rate = v.sample_rate;
        v.synth(text, &mut |pcm| emit(Audio::Pcm { rate, samples: Arc::new(pcm) })).map(|_| ())
    }
}

pub struct EdgeSynth {
    client: edge::EdgeClient,
    voice: String,
    rate: String,
}

impl EdgeSynth {
    pub fn new(creds: CredsFn, voice: &str, rate: &str) -> Self {
        EdgeSynth { client: edge::EdgeClient::new(creds), voice: voice.into(), rate: rate.into() }
    }
}

impl Synth for EdgeSynth {
    fn key(&self) -> String {
        format!("edge|{}|{}", self.voice, self.rate)
    }
    fn label(&self) -> String {
        format!("edge-tts qua mạng ({})", self.voice)
    }
    fn synth(&mut self, text: &str, emit: &mut dyn FnMut(Audio) -> bool) -> Result<(), String> {
        let a = self.client.synth(text)?;
        emit(Audio::Mp3(Arc::new(a)));
        Ok(())
    }
}

/// Plays chunks of one line. Created on (and never leaves) the play thread: rodio's OutputStream is !Send.
pub trait Player {
    /// Start a new line (fresh sink). Err = no audio device (retried next line).
    fn begin(&mut self) -> Result<(), String>;
    fn append(&mut self, a: &Audio) -> Result<(), String>;
    fn busy(&self) -> bool;
    fn stop(&mut self);
}

pub type PlayerFactory = Box<dyn FnOnce() -> Box<dyn Player> + Send>;

#[derive(Default)]
pub struct RodioPlayer {
    out: Option<(rodio::OutputStream, rodio::OutputStreamHandle)>,
    sink: Option<rodio::Sink>,
}

impl Player for RodioPlayer {
    fn begin(&mut self) -> Result<(), String> {
        // the OutputStream must outlive every Sink; reopened lazily so a changed default device recovers
        if self.out.is_none() {
            let o = rodio::OutputStream::try_default().map_err(|e| format!("không mở được thiết bị âm thanh mặc định ({e})"))?;
            tlog("[TTS] đã mở thiết bị âm thanh mặc định");
            self.out = Some(o);
        }
        match rodio::Sink::try_new(&self.out.as_ref().unwrap().1) {
            Ok(s) => {
                self.sink = Some(s);
                Ok(())
            }
            Err(e) => {
                self.out = None;
                Err(format!("thiết bị âm thanh hỏng ({e}), sẽ mở lại ở câu sau"))
            }
        }
    }
    fn append(&mut self, a: &Audio) -> Result<(), String> {
        let sink = self.sink.as_ref().ok_or("chưa có sink")?;
        match a {
            Audio::Pcm { rate, samples } => sink.append(rodio::buffer::SamplesBuffer::new(1, *rate, samples.as_slice())),
            Audio::Mp3(b) => sink.append(rodio::Decoder::new_mp3(Cursor::new((**b).clone())).map_err(|e| format!("mp3 hỏng ({e})"))?),
        }
        Ok(())
    }
    fn busy(&self) -> bool {
        self.sink.as_ref().is_some_and(|s| !s.empty())
    }
    fn stop(&mut self) {
        if let Some(s) = self.sink.take() {
            s.stop();
        }
    }
}

// ---------------------------------------------------------------- cache

pub struct Cache {
    mem: Mutex<(HashMap<u64, Audio>, VecDeque<u64>)>,
    dir: Option<PathBuf>,
}

impl Cache {
    pub fn new(dir: Option<PathBuf>) -> Self {
        if let Some(d) = &dir {
            let _ = std::fs::create_dir_all(d);
        }
        Cache { mem: Mutex::default(), dir }
    }
    fn key(ns: &str, text: &str) -> u64 {
        fnv64(&format!("{ns}|{text}"))
    }
    fn file(&self, k: u64, ext: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(format!("{k:016x}.{ext}")))
    }
    pub fn get(&self, ns: &str, text: &str) -> Option<Audio> {
        let k = Self::key(ns, text);
        if let Some(a) = self.mem.lock().unwrap().0.get(&k) {
            return Some(a.clone());
        }
        let a = if let Some(d) = self.file(k, "wav").and_then(|p| std::fs::read(p).ok()).and_then(|b| wav_decode(&b)) {
            d
        } else {
            let b = self.file(k, "mp3").and_then(|p| std::fs::read(p).ok()).filter(|d| !d.is_empty())?;
            Audio::Mp3(Arc::new(b))
        };
        self.remember(k, a.clone());
        Some(a)
    }
    fn remember(&self, k: u64, a: Audio) {
        let mut g = self.mem.lock().unwrap();
        if g.0.insert(k, a).is_none() {
            g.1.push_back(k);
        }
        while g.1.len() > MEM_CACHE_MAX {
            if let Some(old) = g.1.pop_front() {
                g.0.remove(&old);
            }
        }
    }
    pub fn put(&self, ns: &str, text: &str, a: &Audio, disk: bool) {
        let k = Self::key(ns, text);
        if disk {
            let (ext, bytes) = match a {
                Audio::Mp3(b) => ("mp3", (**b).clone()),
                Audio::Pcm { rate, samples } => ("wav", wav_encode(*rate, samples)),
            };
            if let Some(p) = self.file(k, ext) {
                let tmp = p.with_extension("part");
                if std::fs::write(&tmp, &bytes).is_ok() {
                    let _ = std::fs::rename(&tmp, &p);
                }
            }
        }
        self.remember(k, a.clone());
    }
}

/// Fixed lines go to disk; lines with numbers (timers, %, CS) only to memory.
pub fn is_fixed_line(text: &str) -> bool {
    !text.chars().any(|c| c.is_ascii_digit())
}

pub fn wav_encode(rate: u32, s: &[i16]) -> Vec<u8> {
    let data = (s.len() * 2) as u32;
    let mut o = Vec::with_capacity(44 + data as usize);
    o.extend_from_slice(b"RIFF");
    o.extend_from_slice(&(36 + data).to_le_bytes());
    o.extend_from_slice(b"WAVEfmt ");
    o.extend_from_slice(&16u32.to_le_bytes());
    o.extend_from_slice(&1u16.to_le_bytes()); // PCM
    o.extend_from_slice(&1u16.to_le_bytes()); // mono
    o.extend_from_slice(&rate.to_le_bytes());
    o.extend_from_slice(&(rate * 2).to_le_bytes());
    o.extend_from_slice(&2u16.to_le_bytes());
    o.extend_from_slice(&16u16.to_le_bytes());
    o.extend_from_slice(b"data");
    o.extend_from_slice(&data.to_le_bytes());
    for v in s {
        o.extend_from_slice(&v.to_le_bytes());
    }
    o
}

/// Decode only what `wav_encode` writes (16-bit mono PCM, 44-byte header).
pub fn wav_decode(b: &[u8]) -> Option<Audio> {
    if b.len() < 44 || &b[0..4] != b"RIFF" || &b[8..16] != b"WAVEfmt " || &b[36..40] != b"data" {
        return None;
    }
    let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    if u16_at(20) != 1 || u16_at(22) != 1 || u16_at(34) != 16 {
        return None;
    }
    let rate = u32::from_le_bytes([b[24], b[25], b[26], b[27]]);
    let samples = b[44..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>();
    (!samples.is_empty()).then(|| Audio::Pcm { rate, samples: Arc::new(samples) })
}

// ---------------------------------------------------------------- queue

/// TTS status to the UI: (Vietnamese message, ok?). Every "Thử giọng" + errors at most once per 60 s.
pub type Report = Arc<dyn Fn(&str, bool) + Send + Sync>;

struct Reporter {
    cb: Option<Report>,
    last_err: Mutex<Option<Instant>>,
}

impl Reporter {
    fn test(&self, msg: &str, ok: bool) {
        if let Some(cb) = &self.cb {
            cb(msg, ok);
        }
    }
    fn error(&self, msg: &str) {
        let Some(cb) = &self.cb else { return };
        let mut g = self.last_err.lock().unwrap();
        if g.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
            *g = Some(Instant::now());
            drop(g);
            cb(msg, false);
        }
    }
    fn report(&self, test: bool, msg: &str) {
        if test {
            self.test(msg, false)
        } else {
            self.error(msg)
        }
    }
}

struct Item {
    text: String,
    high: bool,
    category: Option<String>,
    ttl: f64,
    t_enq: Instant,
    /// chunks from the synth thread; closed when the line is complete
    rx: Option<Receiver<Audio>>,
    first_ms: f64,
    engine: String,
    cached: bool,
    test: bool,
}

impl Item {
    fn expired(&self) -> bool {
        self.t_enq.elapsed().as_secs_f64() > self.ttl
    }
}

#[derive(Default)]
struct State {
    pending: Vec<Item>,
    ready: Option<Item>,
    prewarm: VecDeque<String>,
    closed: bool,
    stop_play: bool,
    /// bumped by flush(): the synth thread stops the line it is on
    gen: u64,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

/// Engines in order: primary (Piper) then the optional fallback (edge-tts).
pub struct Engines {
    pub primary: Box<dyn Synth>,
    pub fallback: Option<Box<dyn Synth>>,
}

#[derive(Clone)]
pub struct Options {
    /// edge-tts voice (fallback only); must be vi-VN
    pub voice: String,
    /// "+25%": edge prosody rate and Piper length_scale (1/1.25)
    pub rate: String,
    pub edge_fallback: bool,
    pub edge_creds: Option<CredsFn>,
    /// onnxruntime intra-op threads, 1..=2
    pub threads: usize,
    pub models_dir: PathBuf,
    pub download: bool,
    pub cache_dir: Option<PathBuf>,
    pub prewarm: Vec<String>,
    pub report: Option<Report>,
}

fn env_flag(name: &str, default: bool) -> bool {
    match std::env::var(name) {
        Ok(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"),
        Err(_) => default,
    }
}

impl Options {
    /// `from_env(&Config::from_env())` for hosts that do not hold an lc-core Config (overlay-tauri).
    pub fn from_env_default() -> Options {
        Options::from_env(&Config::from_env())
    }

    /// Defaults + env: `LOL_COACH_TTS_EDGE_FALLBACK` (0), `LOL_COACH_TTS_THREADS` (1),
    /// `LOL_COACH_TTS_DOWNLOAD` (1), `LOL_COACH_TTS_MODELS`, `LOL_COACH_VOICE`, `LOL_COACH_RATE`.
    pub fn from_env(cfg: &Config) -> Options {
        Options {
            voice: cfg.voice.clone(),
            rate: cfg.speech_rate.clone(),
            edge_fallback: env_flag("LOL_COACH_TTS_EDGE_FALLBACK", false),
            edge_creds: None,
            threads: std::env::var("LOL_COACH_TTS_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(1usize).clamp(1, 2),
            models_dir: models::models_dir(),
            download: env_flag("LOL_COACH_TTS_DOWNLOAD", true),
            cache_dir: Some(lc_core::paths::tts_cache_dir()),
            prewarm: FIXED_PHRASES.iter().map(|s| s.to_string()).collect(),
            report: None,
        }
    }
}

pub struct Tts {
    st: Shared,
}

impl Tts {
    /// lol-coach.exe: options from Config + env. Errors if the voice is not Vietnamese.
    pub fn start(cfg: &Config) -> lc_core::Result<Tts> {
        Tts::start_with(Options::from_env(cfg))
    }

    pub fn start_with(o: Options) -> lc_core::Result<Tts> {
        require_vietnamese(&o.voice)?;
        let primary: Box<dyn Synth> = Box::new(PiperSynth::new(o.models_dir.clone(), &o.rate, o.threads, o.download));
        let fallback: Option<Box<dyn Synth>> = match (o.edge_fallback, o.edge_creds.clone()) {
            (true, Some(c)) => Some(Box::new(EdgeSynth::new(c, &o.voice, &o.rate))),
            (true, None) => {
                tlog("[TTS] LOL_COACH_TTS_EDGE_FALLBACK=1 nhưng không có nguồn token edge-tts: fallback tắt");
                None
            }
            _ => None,
        };
        tlog(&format!(
            "[TTS] khởi tạo: chính = Piper cục bộ {} ({} luồng, ưu tiên thấp), fallback edge-tts = {}, giọng tải ở {}",
            models::VOICE,
            o.threads,
            if fallback.is_some() { "BẬT" } else { "tắt" },
            o.models_dir.display()
        ));
        let t = Tts::start_custom(Engines { primary, fallback }, Box::new(|| Box::new(RodioPlayer::default()) as Box<dyn Player>), Cache::new(o.cache_dir.clone()), o.report.clone());
        t.prewarm(&o.prewarm);
        Ok(t)
    }

    /// Seam for tests: any engines / player / cache.
    pub fn start_custom(engines: Engines, player: PlayerFactory, cache: Cache, report: Option<Report>) -> Tts {
        let st: Shared = Arc::default();
        let rep = Arc::new(Reporter { cb: report, last_err: Mutex::new(None) });
        let (s1, r1) = (st.clone(), rep.clone());
        let cache = Arc::new(cache);
        std::thread::Builder::new()
            .name("tts-synth".into())
            .spawn(move || {
                lower_thread_priority();
                synth_loop(s1, engines, cache, r1)
            })
            .expect("tts-synth thread");
        let s2 = st.clone();
        std::thread::Builder::new().name("tts-play".into()).spawn(move || play_loop(s2, player(), rep)).expect("tts-play thread");
        Tts { st }
    }

    /// overlay-rs `Tts::speak(text, "high"|"low", category)`.
    pub fn speak_str(&self, text: &str, priority: &str, category: Option<&str>) {
        self.enqueue(text, priority == "high", category, false);
    }

    /// Python `TTSEngine.speak`.
    pub fn speak(&self, text: &str, priority: Priority, category: Option<&str>) {
        self.enqueue(text, priority == Priority::High, category, false);
    }

    /// "Thử giọng": synthesize now (no cache) and report engine + time to first audio.
    pub fn speak_test(&self, text: &str) {
        self.enqueue(text, true, Some("tts_test"), true);
    }

    /// Python `TTSEngine.prewarm(texts)`: synthesize into the cache when idle, without playing.
    pub fn prewarm(&self, texts: &[String]) {
        let (m, cv) = &*self.st;
        let mut s = m.lock().unwrap();
        s.prewarm.extend(texts.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()));
        cv.notify_all();
    }

    fn enqueue(&self, text: &str, high: bool, category: Option<&str>, test: bool) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let item = Item {
            text: text.to_string(),
            high,
            category: category.map(str::to_string),
            ttl: if test {
                TTL_TEST
            } else if high {
                TTL_HIGH
            } else {
                TTL_LOW
            },
            t_enq: Instant::now(),
            rx: None,
            first_ms: 0.0,
            engine: String::new(),
            cached: false,
            test,
        };
        let (m, cv) = &*self.st;
        let mut s = m.lock().unwrap();
        if s.closed {
            return;
        }
        let mut dropped = vec![];
        if let Some(c) = &item.category {
            let (same, keep): (Vec<Item>, Vec<Item>) = s.pending.drain(..).partition(|i| i.category.as_ref() == Some(c));
            s.pending = keep;
            dropped.extend(same);
        }
        s.pending.push(item);
        while s.pending.len() > MAX_WAITING_BEFORE_LOW_DROP {
            match s.pending.iter().position(|i| !i.high) {
                Some(ix) => dropped.push(s.pending.remove(ix)),
                None => break,
            }
        }
        while s.pending.len() > MAX_QUEUE {
            dropped.push(s.pending.remove(0));
        }
        cv.notify_all();
        drop(s);
        for d in dropped {
            tlog(&format!("[COACH] (bỏ qua, hàng đợi) {}", d.text));
        }
    }

    /// Drop everything queued and cut the current line (pause button).
    pub fn flush(&self) {
        let (m, cv) = &*self.st;
        let mut s = m.lock().unwrap();
        s.pending.clear();
        s.ready = None;
        s.stop_play = true;
        s.gen += 1;
        cv.notify_all();
    }
}

impl Drop for Tts {
    fn drop(&mut self) {
        let (m, cv) = &*self.st;
        let mut s = m.lock().unwrap();
        s.closed = true;
        s.stop_play = true;
        s.gen += 1;
        cv.notify_all();
    }
}

fn lower_thread_priority() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

enum Job {
    Speak(Item),
    Prewarm(String),
}

/// Primary engine state: loaded lazily; after a failure retried at most every 60 s.
struct EngineSlot {
    synth: Box<dyn Synth>,
    ok: Option<bool>,
    last_try: Option<Instant>,
}

impl EngineSlot {
    fn ready(&mut self, rep: &Reporter) -> bool {
        if self.ok == Some(true) {
            return true;
        }
        if self.ok == Some(false) && self.last_try.is_some_and(|t| t.elapsed() < RETRY_LOAD_AFTER) {
            return false;
        }
        self.last_try = Some(Instant::now());
        match self.synth.prepare() {
            Ok(()) => self.ok = Some(true),
            Err(e) => {
                self.ok = Some(false);
                tlog(&format!("[TTS] {} không dùng được: {e}", self.synth.label()));
                rep.error(&format!("TTS lỗi: {} không dùng được ({e})", self.synth.label()));
            }
        }
        self.ok == Some(true)
    }
}

fn synth_loop(st: Shared, engines: Engines, cache: Arc<Cache>, rep: Arc<Reporter>) {
    let (m, cv) = &*st;
    let mut primary = EngineSlot { synth: engines.primary, ok: None, last_try: None };
    let mut fallback = engines.fallback;
    // load the local voice right away (not on the first tip)
    primary.ready(&rep);
    loop {
        let (job, gen) = {
            let mut s = m.lock().unwrap();
            loop {
                if s.closed {
                    return;
                }
                if s.ready.is_none() {
                    let mut fresh = vec![];
                    for i in s.pending.drain(..) {
                        if i.expired() {
                            tlog(&format!("[COACH] (bỏ qua, quá hạn) {}", i.text));
                        } else {
                            fresh.push(i);
                        }
                    }
                    s.pending = fresh;
                    if !s.pending.is_empty() {
                        let ix = s.pending.iter().position(|i| i.high).unwrap_or(0);
                        break (Job::Speak(s.pending.remove(ix)), s.gen);
                    }
                    if let Some(t) = s.prewarm.pop_front() {
                        break (Job::Prewarm(t), s.gen);
                    }
                }
                s = cv.wait(s).unwrap();
            }
        };
        match job {
            Job::Prewarm(text) => {
                if !primary.ready(&rep) {
                    continue; // no prewarm through the network fallback
                }
                let key = primary.synth.key();
                if cache.get(&key, &text).is_some() {
                    continue;
                }
                let mut chunks = vec![];
                match primary.synth.synth(&text, &mut |a| {
                    chunks.push(a);
                    true
                }) {
                    Ok(()) => {
                        if let Some(a) = join_chunks(&chunks) {
                            cache.put(&key, &text, &a, true);
                        }
                    }
                    Err(e) => tlog(&format!("[TTS] tổng hợp trước lỗi: {e}")),
                }
            }
            Job::Speak(item) => speak_one(&st, item, gen, &mut primary, &mut fallback, &cache, &rep),
        }
    }
}

fn speak_one(st: &Shared, item: Item, gen: u64, primary: &mut EngineSlot, fallback: &mut Option<Box<dyn Synth>>, cache: &Cache, rep: &Reporter) {
    let (m, cv) = &**st;
    let t0 = Instant::now();
    let use_primary = primary.ready(rep);
    let mut errors: Vec<String> = vec![];
    let mut item = Some(item);
    let text = item.as_ref().unwrap().text.clone();
    let test = item.as_ref().unwrap().test;
    let mut engines: Vec<&mut Box<dyn Synth>> = vec![];
    if use_primary {
        engines.push(&mut primary.synth);
    } else {
        errors.push("giọng Piper cục bộ chưa sẵn sàng".into());
    }
    if let Some(f) = fallback.as_mut() {
        engines.push(f);
    }
    for eng in engines {
        let key = eng.key();
        // publish the item to the play thread with its first chunk
        let publish = |it: &mut Option<Item>, rx: Receiver<Audio>, label: String, cached: bool| -> bool {
            let Some(mut i) = it.take() else { return true };
            i.rx = Some(rx);
            i.first_ms = t0.elapsed().as_secs_f64() * 1000.0;
            i.engine = label;
            i.cached = cached;
            let mut s = m.lock().unwrap();
            if s.closed || s.gen != gen {
                return false;
            }
            s.ready = Some(i);
            cv.notify_all();
            true
        };
        if !test {
            if let Some(a) = cache.get(&key, &text) {
                let (tx, rx) = mpsc::channel();
                let _ = tx.send(a);
                drop(tx);
                publish(&mut item, rx, eng.label(), true);
                return;
            }
        }
        let (tx, rx): (Sender<Audio>, Receiver<Audio>) = mpsc::channel();
        let mut rx = Some(rx);
        let mut chunks: Vec<Audio> = vec![];
        let mut stopped = false;
        let label = eng.label();
        let res = eng.synth(&text, &mut |a| {
            chunks.push(a.clone());
            if tx.send(a).is_err() {
                stopped = true; // play thread dropped the line (expired / flushed)
                return false;
            }
            if let Some(r) = rx.take() {
                if !publish(&mut item, r, label.clone(), false) {
                    stopped = true;
                    return false;
                }
            }
            let s = m.lock().unwrap();
            if s.closed || s.gen != gen {
                stopped = true;
                return false;
            }
            true
        });
        drop(tx);
        match res {
            Ok(()) => {
                if !stopped && !chunks.is_empty() {
                    if let Some(a) = join_chunks(&chunks) {
                        cache.put(&key, &text, &a, is_fixed_line(&text));
                    }
                }
                if item.is_some() && !stopped {
                    tlog(&format!("[COACH] (không có âm thanh để đọc) {text}"));
                }
                return;
            }
            Err(e) => {
                tlog(&format!("[TTS] {label} lỗi: {e}"));
                errors.push(format!("{label}: {e}"));
                if item.is_none() {
                    return; // part of the line already played; do not repeat it on another engine
                }
            }
        }
    }
    if fallback.is_none() && !use_primary {
        errors.push("fallback edge-tts tắt (LOL_COACH_TTS_EDGE_FALLBACK=1 để bật)".into());
    }
    let e = errors.join("; ");
    tlog(&format!("[COACH] (không tổng hợp được giọng tiếng Việt: {e}; tạm bỏ qua) {text}"));
    rep.report(test, &format!("TTS lỗi: không tổng hợp được giọng tiếng Việt ({e})"));
}

fn play_loop(st: Shared, mut player: Box<dyn Player>, rep: Arc<Reporter>) {
    let (m, cv) = &*st;
    loop {
        let item = {
            let mut s = m.lock().unwrap();
            loop {
                if s.closed {
                    return;
                }
                if let Some(i) = s.ready.take() {
                    s.stop_play = false;
                    cv.notify_all();
                    break i;
                }
                s = cv.wait(s).unwrap();
            }
        };
        if item.expired() {
            tlog(&format!("[COACH] (bỏ qua, quá hạn) {}", item.text));
            continue;
        }
        let Some(rx) = item.rx else { continue };
        let t_play = Instant::now();
        if let Err(e) = player.begin() {
            let msg = format!("TTS lỗi: {e}");
            tlog(&format!("[TTS] {msg}; bỏ câu: {}", item.text));
            rep.report(item.test, &msg);
            continue;
        }
        let mut open = true;
        let mut first = true;
        loop {
            if m.lock().unwrap().stop_play {
                player.stop();
                break;
            }
            if open {
                match rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(a) => {
                        if let Err(e) = player.append(&a) {
                            tlog(&format!("[TTS] {e}"));
                            rep.report(item.test, &format!("TTS lỗi: {e}"));
                        }
                        if first {
                            first = false;
                            let lat = item.t_enq.elapsed().as_secs_f64() * 1000.0;
                            if item.test {
                                rep.test(
                                    &format!(
                                        "Thử giọng OK: {}{}, tới âm đầu {:.0} ms, đang phát qua thiết bị âm thanh mặc định.",
                                        item.engine,
                                        if item.cached { " (cache)" } else { "" },
                                        lat
                                    ),
                                    true,
                                );
                            }
                            tlog(&format!(
                                "[COACH] (độ trễ {:.0} ms: chờ {:.0} + tới âm đầu {:.0} [{}{}] + mở phát {:.1}) {}",
                                lat,
                                (lat - item.first_ms - t_play.elapsed().as_secs_f64() * 1000.0).max(0.0),
                                item.first_ms,
                                item.engine,
                                if item.cached { ", cache" } else { "" },
                                t_play.elapsed().as_secs_f64() * 1000.0,
                                item.text
                            ));
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => open = false,
                }
            } else {
                if !player.busy() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_vietnamese_voice() {
        assert!(require_vietnamese("vi-VN-HoaiMyNeural").is_ok());
        assert!(require_vietnamese("en-US-AriaNeural").is_err());
        let mut o = Options::from_env(&Config::default());
        o.voice = "en-US-AriaNeural".into();
        assert!(Tts::start_with(o).is_err());
    }

    #[test]
    fn wav_roundtrip() {
        let w = wav_encode(22050, &[1, -2, 3]);
        match wav_decode(&w) {
            Some(Audio::Pcm { rate, samples }) => {
                assert_eq!(rate, 22050);
                assert_eq!(*samples, vec![1, -2, 3]);
            }
            _ => panic!("decode"),
        }
        assert!(wav_decode(b"RIFFxxxx").is_none());
    }

    #[test]
    fn fixed_lines_have_no_digits() {
        assert!(is_fixed_line("Bình tĩnh, một mạng chưa quyết định trận."));
        assert!(!is_fixed_line("Rồng ra lúc 5:00."));
    }

    #[test]
    fn edge_fallback_off_by_default() {
        std::env::remove_var("LOL_COACH_TTS_EDGE_FALLBACK");
        let o = Options::from_env(&Config::default());
        assert!(!o.edge_fallback);
        assert_eq!(o.threads, 1);
    }
}
