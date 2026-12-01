//! Vietnamese-only TTS: edge-tts over a kept-alive WSS connection + in-process rodio playback.
//!
//! Mirrors tts_engine.TTSEngine's queue policy (TTL 12 s high / 6 s low, one line per category,
//! low lines dropped when >2 waiting, max 3) with two threads: synth overlaps playback.
//! The Sec-MS-GEC token is signed by the edge_tts Python lib via the engine (CredsSource),
//! so this file holds no DRM code. Audio is cached in memory and on disk (fixed phrases).
use std::collections::HashMap;
use std::io::Cursor;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tungstenite::client::IntoClientRequest;
use tungstenite::http::{HeaderName, HeaderValue};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::engine::CredsSource;
use crate::log;

const TTL_HIGH: f64 = 12.0;
const TTL_LOW: f64 = 6.0;
const MAX_WAITING_BEFORE_LOW_DROP: usize = 2;
const MAX_QUEUE: usize = 3;
const READ_TIMEOUT: Duration = Duration::from_secs(8);
const MP3_BYTES_PER_SEC: f64 = 48_000.0 / 8.0; // audio-24khz-48kbitrate-mono-mp3 (CBR)

pub fn require_vietnamese(voice: &str) -> Result<(), String> {
    if voice.to_ascii_lowercase().starts_with("vi-") {
        Ok(())
    } else {
        Err(format!("Giọng TTS '{voice}' không phải tiếng Việt; chỉ hỗ trợ vi-VN"))
    }
}

fn fnv64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn js_date() -> String {
    chrono::Utc::now().format("%a %b %d %Y %H:%M:%S GMT+0000 (Coordinated Universal Time)").to_string()
}

fn req_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
    format!("{:016x}{:016x}", fnv64(&format!("{t}")), t ^ N.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e3779b97f4a7c15))
}

fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if (c as u32) < 32 && c != '\n' && c != '\r' => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ConnUse {
    /// audio from the local cache
    Cache,
    /// pre-opened spare connection (connect cost paid in the background)
    Warm,
    /// had to connect on demand
    Cold,
}

pub struct EdgeClient {
    src: CredsSource,
    ws: Option<(Ws, Instant)>,
    pub voice: String,
    pub rate: String,
    pub last_connect_ms: f64,
}

impl EdgeClient {
    pub fn new(src: CredsSource) -> Self {
        EdgeClient { src, ws: None, voice: "vi-VN-HoaiMyNeural".into(), rate: "+25%".into(), last_connect_ms: 0.0 }
    }

    pub fn idle_for(&self) -> Option<Duration> {
        self.ws.as_ref().map(|(_, t)| t.elapsed())
    }

    pub fn disconnect(&mut self) {
        if let Some((mut ws, _)) = self.ws.take() {
            let _ = ws.close(None);
        }
    }

    /// Token + TLS + WebSocket handshake only. speech.config is sent by `turn`, immediately before the SSML:
    /// since 2026-11 the server closes (10054 / close 257) any socket where the SSML does not follow
    /// speech.config at once, any pre-opened idle socket after a few seconds, and any 2nd turn on a socket
    /// (measured with a Python probe: config+ssml at once OK; 3 s gap / spare / 2nd turn -> closed).
    pub fn connect(&mut self) -> Result<(), String> {
        self.disconnect();
        let t0 = Instant::now();
        let c = self.src.fetch(Duration::from_secs(4))?;
        require_vietnamese(&c.voice)?;
        self.voice = c.voice.clone();
        self.rate = c.rate.clone();
        let mut req = c.url.as_str().into_client_request().map_err(|e| e.to_string())?;
        for (k, v) in &c.headers {
            if k.eq_ignore_ascii_case("Sec-WebSocket-Version") || k.eq_ignore_ascii_case("Accept-Encoding") {
                continue;
            }
            if let (Ok(n), Ok(v)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
                req.headers_mut().insert(n, v);
            }
        }
        let (mut ws, _resp) = tungstenite::connect(req).map_err(|e| format!("WSS connect: {e}"))?;
        match ws.get_mut() {
            MaybeTlsStream::Rustls(s) => {
                let _ = s.get_ref().set_read_timeout(Some(READ_TIMEOUT));
                let _ = s.get_ref().set_nodelay(true);
            }
            MaybeTlsStream::Plain(s) => {
                let _ = s.set_read_timeout(Some(READ_TIMEOUT));
            }
            _ => {}
        }
        self.last_connect_ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.ws = Some((ws, Instant::now()));
        Ok(())
    }

    /// One synthesis on the open socket: speech.config + SSML back to back, then read until turn.end.
    pub fn turn(&mut self, text: &str) -> Result<Vec<u8>, String> {
        let (ws, last) = self.ws.as_mut().ok_or("chưa kết nối")?;
        let cfg = format!(
            "X-Timestamp:{}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n\
             {{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"false\",\
             \"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":\"audio-24khz-48kbitrate-mono-mp3\"}}}}}}}}\r\n",
            js_date()
        );
        ws.send(Message::Text(cfg.into())).map_err(|e| e.to_string())?;
        let ssml = format!(
            "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}Z\r\nPath:ssml\r\n\r\n\
             <speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='en-US'>\
             <voice name='{}'><prosody pitch='+0Hz' rate='{}' volume='+0%'>{}</prosody></voice></speak>",
            req_id(),
            js_date(),
            self.voice,
            self.rate,
            xml_escape(text)
        );
        ws.send(Message::Text(ssml.into())).map_err(|e| e.to_string())?;
        let mut audio = Vec::new();
        loop {
            match ws.read().map_err(|e| e.to_string())? {
                Message::Binary(b) => {
                    if b.len() < 2 {
                        continue;
                    }
                    let hl = u16::from_be_bytes([b[0], b[1]]) as usize;
                    if 2 + hl > b.len() {
                        return Err("binary header length lỗi".into());
                    }
                    let head = &b[2..2 + hl];
                    if head.windows(10).any(|w| w == b"Path:audio") {
                        audio.extend_from_slice(&b[2 + hl..]);
                    }
                }
                Message::Text(t) => {
                    if t.contains("Path:turn.end") {
                        break;
                    }
                }
                Message::Close(f) => return Err(format!("server đóng kết nối: {f:?}")),
                _ => {}
            }
        }
        *last = Instant::now();
        if audio.is_empty() {
            return Err("không nhận được audio".into());
        }
        Ok(audio)
    }

    /// Synthesize on a FRESH connection (the server allows one turn per socket and drops pre-opened
    /// ones, see `connect`); one retry on another fresh connection. Always disconnects afterwards.
    pub fn synth(&mut self, text: &str) -> Result<(Vec<u8>, ConnUse), String> {
        let first = self.connect().and_then(|_| self.turn(text));
        self.disconnect();
        let r = match first {
            Ok(a) => Ok((a, ConnUse::Cold)),
            Err(e) => {
                log(&format!("[TTS] lượt tổng hợp lỗi ({e}), thử lại trên kết nối mới"));
                let second = self.connect().and_then(|_| self.turn(text));
                self.disconnect();
                second.map(|a| (a, ConnUse::Cold)).map_err(|e2| format!("{e2} (lần đầu: {e})"))
            }
        };
        r
    }
}

pub struct Cache {
    mem: Mutex<HashMap<u64, Arc<Vec<u8>>>>,
    dir: PathBuf,
}

impl Cache {
    pub fn new() -> Self {
        let base = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join("lol-coach").join("tts-cache");
        let _ = std::fs::create_dir_all(&dir);
        Cache { mem: Mutex::default(), dir }
    }
    fn key(voice: &str, rate: &str, text: &str) -> u64 {
        fnv64(&format!("{voice}|{rate}|{text}"))
    }
    pub fn get(&self, voice: &str, rate: &str, text: &str) -> Option<Arc<Vec<u8>>> {
        let k = Self::key(voice, rate, text);
        if let Some(v) = self.mem.lock().unwrap().get(&k) {
            return Some(v.clone());
        }
        let p = self.dir.join(format!("{k:016x}.mp3"));
        let data = std::fs::read(p).ok().filter(|d| !d.is_empty())?;
        let a = Arc::new(data);
        self.mem.lock().unwrap().insert(k, a.clone());
        Some(a)
    }
    pub fn put(&self, voice: &str, rate: &str, text: &str, data: Vec<u8>) -> Arc<Vec<u8>> {
        let k = Self::key(voice, rate, text);
        let p = self.dir.join(format!("{k:016x}.mp3"));
        let tmp = p.with_extension("part");
        if std::fs::write(&tmp, &data).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
        let a = Arc::new(data);
        self.mem.lock().unwrap().insert(k, a.clone());
        a
    }
}

struct Item {
    text: String,
    high: bool,
    category: Option<String>,
    ttl: f64,
    t_enq: Instant,
    audio: Option<Arc<Vec<u8>>>,
    synth_ms: f64,
    conn: ConnUse,
    /// "Thử giọng": bỏ qua cache (kiểm mạng thật) và báo kết quả qua Report
    test: bool,
}

/// Báo trạng thái TTS ra UI: (thông điệp tiếng Việt, ok?). Gọi cho mọi lượt "Thử giọng" và cho lỗi thường
/// (tối đa 1 lần / 60 s) để lỗi không còn im lặng.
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
        if g.map_or(true, |t| t.elapsed() > Duration::from_secs(60)) {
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

impl Item {
    fn expired(&self) -> bool {
        self.t_enq.elapsed().as_secs_f64() > self.ttl
    }
}

#[derive(Default)]
struct State {
    pending: Vec<Item>,
    ready: Option<Item>,
    closed: bool,
    stop_play: bool,
}

pub struct Tts {
    st: Arc<(Mutex<State>, Condvar)>,
}

impl Tts {
    pub fn start(src: CredsSource) -> Tts {
        Tts::start_with(src, None)
    }

    pub fn start_with(src: CredsSource, report: Option<Report>) -> Tts {
        let st: Arc<(Mutex<State>, Condvar)> = Arc::default();
        let cache = Arc::new(Cache::new());
        let rep = Arc::new(Reporter { cb: report, last_err: Mutex::new(None) });
        let (s1, r1) = (st.clone(), rep.clone());
        std::thread::Builder::new()
            .name("tts-synth".into())
            .spawn(move || synth_loop(s1, EdgeClient::new(src), cache, r1))
            .expect("tts-synth thread");
        let s2 = st.clone();
        std::thread::Builder::new().name("tts-play".into()).spawn(move || play_loop(s2, rep)).expect("tts-play thread");
        log("[TTS] khởi tạo xong (edge-tts vi-VN, mỗi câu một kết nối mới, cache đĩa %LOCALAPPDATA%/lol-coach/tts-cache)");
        Tts { st }
    }

    pub fn speak(&self, text: &str, priority: &str, category: Option<&str>) {
        self.enqueue(text, priority == "high", category, false);
    }

    /// Nút "Thử giọng": luôn tổng hợp qua mạng (không dùng cache), báo kết quả qua Report.
    pub fn speak_test(&self, text: &str) {
        self.enqueue(text, true, Some("tts_test"), true);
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
            ttl: if test { 25.0 } else if high { TTL_HIGH } else { TTL_LOW },
            t_enq: Instant::now(),
            audio: None,
            synth_ms: 0.0,
            conn: ConnUse::Cache,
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
            log(&format!("[COACH] (bỏ qua, hàng đợi) {}", d.text));
        }
    }

    /// Drop everything queued and cut the current line (pause button).
    pub fn flush(&self) {
        let (m, cv) = &*self.st;
        let mut s = m.lock().unwrap();
        s.pending.clear();
        s.ready = None;
        s.stop_play = true;
        cv.notify_all();
    }
}

impl Drop for Tts {
    fn drop(&mut self) {
        let (m, cv) = &*self.st;
        let mut s = m.lock().unwrap();
        s.closed = true;
        s.stop_play = true;
        cv.notify_all();
    }
}

fn synth_loop(st: Arc<(Mutex<State>, Condvar)>, mut edge: EdgeClient, cache: Arc<Cache>, rep: Arc<Reporter>) {
    let (m, cv) = &*st;
    // no pre-connect / spare socket: the server drops sockets that do not get config+SSML at once (see EdgeClient::connect)
    loop {
        let mut item = {
            let mut s = m.lock().unwrap();
            loop {
                if s.closed {
                    edge.disconnect();
                    return;
                }
                if s.ready.is_none() {
                    let mut fresh = vec![];
                    for i in s.pending.drain(..) {
                        if i.expired() {
                            log(&format!("[COACH] (bỏ qua, quá hạn) {}", i.text));
                        } else {
                            fresh.push(i);
                        }
                    }
                    s.pending = fresh;
                    if !s.pending.is_empty() {
                        let ix = s.pending.iter().position(|i| i.high).unwrap_or(0);
                        break s.pending.remove(ix);
                    }
                }
                s = cv.wait(s).unwrap();
            }
        };
        let t0 = Instant::now();
        let cached = if item.test { None } else { cache.get(&edge.voice, &edge.rate, &item.text) };
        let res = match cached {
            Some(a) => Ok((a, ConnUse::Cache)),
            None => edge.synth(&item.text).map(|(a, u)| (cache.put(&edge.voice, &edge.rate, &item.text, a), u)),
        };
        match res {
            Ok((a, u)) => {
                item.audio = Some(a);
                item.conn = u;
                item.synth_ms = t0.elapsed().as_secs_f64() * 1000.0;
                let mut s = m.lock().unwrap();
                if s.closed {
                    return;
                }
                s.ready = Some(item);
                cv.notify_all();
            }
            Err(e) => {
                edge.disconnect();
                log(&format!("[COACH] (không tổng hợp được giọng tiếng Việt: {e}; tạm bỏ qua) {}", item.text));
                rep.report(item.test, &format!("TTS lỗi: không tổng hợp được giọng tiếng Việt ({e})"));
            }
        }
    }
}

fn play_loop(st: Arc<(Mutex<State>, Condvar)>, rep: Arc<Reporter>) {
    let (m, cv) = &*st;
    // The OutputStream must outlive every Sink (dropping it silences playback): it lives in this
    // thread for its whole life and is (re)opened lazily, so a missing / changed default device is
    // retried on the next line instead of muting TTS for the whole session.
    let mut out: Option<(rodio::OutputStream, rodio::OutputStreamHandle)> = None;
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
            log(&format!("[COACH] (bỏ qua, quá hạn) {}", item.text));
            continue;
        }
        let Some(audio) = item.audio.clone() else { continue };
        let wait_ms = item.t_enq.elapsed().as_secs_f64() * 1000.0 - item.synth_ms;
        let t_play = Instant::now();
        if out.is_none() {
            match rodio::OutputStream::try_default() {
                Ok(x) => {
                    log("[TTS] đã mở thiết bị âm thanh mặc định");
                    out = Some(x);
                }
                Err(e) => {
                    let msg = format!("TTS lỗi: không mở được thiết bị âm thanh mặc định ({e})");
                    log(&format!("[TTS] {msg}; bỏ câu: {}", item.text));
                    rep.report(item.test, &msg);
                    continue;
                }
            }
        }
        let sink = match out.as_ref().map(|o| rodio::Sink::try_new(&o.1)) {
            Some(Ok(s)) => s,
            Some(Err(e)) => {
                let msg = format!("TTS lỗi: thiết bị âm thanh hỏng ({e}), sẽ mở lại ở câu sau");
                log(&format!("[TTS] {msg}"));
                rep.report(item.test, &msg);
                out = None;
                continue;
            }
            None => continue,
        };
        match rodio::Decoder::new_mp3(Cursor::new((*audio).clone())) {
            Ok(src) => sink.append(src),
            Err(e) => {
                log(&format!("[TTS] mp3 lỗi: {e}"));
                rep.report(item.test, &format!("TTS lỗi: mp3 hỏng ({e})"));
                continue;
            }
        }
        if item.test {
            rep.test(&format!("Thử giọng OK: tổng hợp qua mạng {:.0} ms, đang phát qua thiết bị âm thanh mặc định.", item.synth_ms), true);
        }
        log(&format!(
            "[COACH] (độ trễ {:.0} ms: chờ {:.0} + synth {:.0} [{:?}] + mở phát {:.1}) {}",
            item.t_enq.elapsed().as_secs_f64() * 1000.0,
            wait_ms.max(0.0),
            item.synth_ms,
            item.conn,
            t_play.elapsed().as_secs_f64() * 1000.0,
            item.text
        ));
        while !sink.empty() {
            if m.lock().unwrap().stop_play {
                sink.stop();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Duration of a CBR 48 kbps mp3 in ms.
pub fn mp3_ms(bytes: usize) -> f64 {
    bytes as f64 / MP3_BYTES_PER_SEC * 1000.0
}
