//! edge-tts over WSS: FALLBACK ONLY, off by default (`LOL_COACH_TTS_EDGE_FALLBACK=1`).
//! Moved from overlay-rs/src/tts.rs (`EdgeClient`): one fresh connection per line (the server closes
//! idle / reused sockets since 2026-11), one retry, Vietnamese voice only.
//!
//! The signed URL (Sec-MS-GEC) comes from an injected [`CredsFn`]. overlay-tauri gets it from the
//! Python engine (`{"cmd":"edge_token"}`, edge_tts lib). A pure-Rust signer is NOT ported: edge_tts
//! 7.3 replaced the plain SHA-256 token with a modified hash (custom constants in edge_tts/drm.py),
//! so without a provider the fallback reports "không có token" and stays silent.
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tungstenite::client::IntoClientRequest;
use tungstenite::http::{HeaderName, HeaderValue};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::{require_vietnamese_str, tlog};

const READ_TIMEOUT: Duration = Duration::from_secs(8);
/// audio-24khz-48kbitrate-mono-mp3 (CBR)
const MP3_BYTES_PER_SEC: f64 = 48_000.0 / 8.0;

/// Signed endpoint for one WSS connection.
#[derive(Clone, Debug)]
pub struct EdgeCreds {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub voice: String,
    pub rate: String,
}

/// Returns fresh credentials within the timeout.
pub type CredsFn = Arc<dyn Fn(Duration) -> Result<EdgeCreds, String> + Send + Sync>;

fn js_date() -> String {
    chrono::Utc::now().format("%a %b %d %Y %H:%M:%S GMT+0000 (Coordinated Universal Time)").to_string()
}

fn req_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
    format!("{:016x}{:016x}", crate::fnv64(&format!("{t}")), t ^ N.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e3779b97f4a7c15))
}

pub fn xml_escape(s: &str) -> String {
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

pub struct EdgeClient {
    src: CredsFn,
    ws: Option<Ws>,
    pub voice: String,
    pub rate: String,
    pub last_connect_ms: f64,
}

impl EdgeClient {
    pub fn new(src: CredsFn) -> Self {
        EdgeClient { src, ws: None, voice: "vi-VN-HoaiMyNeural".into(), rate: "+25%".into(), last_connect_ms: 0.0 }
    }

    pub fn disconnect(&mut self) {
        if let Some(mut ws) = self.ws.take() {
            let _ = ws.close(None);
        }
    }

    /// Token + TLS + WebSocket handshake. speech.config is sent by `turn` right before the SSML.
    pub fn connect(&mut self) -> Result<(), String> {
        self.disconnect();
        let t0 = Instant::now();
        let c = (self.src)(Duration::from_secs(4))?;
        require_vietnamese_str(&c.voice)?;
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
        self.ws = Some(ws);
        Ok(())
    }

    /// One synthesis on the open socket: speech.config + SSML back to back, read until turn.end.
    pub fn turn(&mut self, text: &str) -> Result<Vec<u8>, String> {
        let ws = self.ws.as_mut().ok_or("chưa kết nối")?;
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
        if audio.is_empty() {
            return Err("không nhận được audio".into());
        }
        Ok(audio)
    }

    /// Synthesize on a FRESH connection, one retry on another fresh one. Always disconnects.
    pub fn synth(&mut self, text: &str) -> Result<Vec<u8>, String> {
        let first = self.connect().and_then(|_| self.turn(text));
        self.disconnect();
        match first {
            Ok(a) => Ok(a),
            Err(e) => {
                tlog(&format!("[TTS] edge-tts lỗi ({e}), thử lại trên kết nối mới"));
                let second = self.connect().and_then(|_| self.turn(text));
                self.disconnect();
                second.map_err(|e2| format!("{e2} (lần đầu: {e})"))
            }
        }
    }
}

/// Duration of a CBR 48 kbps mp3 in ms.
pub fn mp3_ms(bytes: usize) -> f64 {
    bytes as f64 / MP3_BYTES_PER_SEC * 1000.0
}

#[cfg(test)]
mod tests {
    #[test]
    fn escapes_ssml() {
        assert_eq!(super::xml_escape("a<b>&'\"\u{1}"), "a&lt;b&gt;&amp;&apos;&quot; ");
    }

    #[test]
    fn rejects_english_creds_voice() {
        let src: super::CredsFn = std::sync::Arc::new(|_| {
            Ok(super::EdgeCreds { url: "wss://127.0.0.1:9/x".into(), headers: vec![], voice: "en-US-AriaNeural".into(), rate: "+0%".into() })
        });
        let e = super::EdgeClient::new(src).connect().unwrap_err();
        assert!(e.contains("tiếng Việt"), "{e}");
    }
}
