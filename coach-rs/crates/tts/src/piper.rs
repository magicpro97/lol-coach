//! Local Vietnamese Piper TTS, in process: espeak-ng (phonemes) + onnxruntime (VITS model).
//!
//! Port of piper1-gpl `piper.voice.PiperVoice.synthesize` (piper-tts 1.8.0, the version the
//! `vi_VN-vais1000-medium` voice needs: "Requires Piper 1.5 or higher", tone digits + vowel clusters
//! in its phoneme map). Phonemes from the espeak-ng 1.52 DLL were checked identical to piper-tts's
//! `espeakbridge.get_phonemes` on 15 coach lines (spike 2026-12-01).
//!
//! Both native libraries are loaded at runtime from the model folder (see [`crate::models`]); nothing
//! is linked at build time, so the GNU toolchain build needs no MSVC and no download.
//! CPU: onnxruntime 1 intra-op + 1 inter-op thread, no spinning; the calling thread (tts-synth) runs
//! at BELOW_NORMAL, so synthesis competes as little as possible with the game.
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use unicode_normalization::UnicodeNormalization;

use crate::models::ModelPaths;

const PAD: &str = "_";
const BOS: &str = "^";
const EOS: &str = "$";

// espeak-ng speak_lib.h
const AUDIO_OUTPUT_SYNCHRONOUS: c_int = 2;
const ESPEAK_CHARS_UTF8: c_int = 1;
const ESPEAK_PHONEMES_IPA: c_int = 0x02;
// espeak-ng translate.h clause flags (terminator & 0x000FFFFF)
const CLAUSE_TYPE_SENTENCE: c_int = 0x0008_0000;
const CLAUSE_PERIOD: c_int = 0x0008_0028;
const CLAUSE_QUESTION: c_int = 0x0008_2028;
const CLAUSE_EXCLAMATION: c_int = 0x0008_302d;
const CLAUSE_COMMA: c_int = 0x0004_1014;
const CLAUSE_COLON: c_int = 0x0004_001e;
const CLAUSE_SEMICOLON: c_int = 0x0004_101e;

type FnInit = unsafe extern "C" fn(c_int, c_int, *const c_char, c_int) -> c_int;
type FnSetVoice = unsafe extern "C" fn(*const c_char) -> c_int;
type FnToPhonemes = unsafe extern "C" fn(*mut *const c_void, c_int, c_int, *mut c_int) -> *const c_char;

/// espeak-ng keeps global state: one instance per process, used under a lock.
struct Espeak {
    _lib: libloading::Library,
    to_phonemes: FnToPhonemes,
}

static ESPEAK: OnceLock<Result<Mutex<Espeak>, String>> = OnceLock::new();

fn espeak(dll: &Path, data_dir: &Path) -> Result<&'static Mutex<Espeak>, String> {
    ESPEAK
        .get_or_init(|| unsafe {
            let lib = libloading::Library::new(dll).map_err(|e| format!("không nạp được {}: {e}", dll.display()))?;
            let init: FnInit = *lib.get::<FnInit>(b"espeak_Initialize\0").map_err(|e| e.to_string())?;
            let set_voice: FnSetVoice = *lib.get::<FnSetVoice>(b"espeak_SetVoiceByName\0").map_err(|e| e.to_string())?;
            let to_phonemes: FnToPhonemes =
                *lib.get::<FnToPhonemes>(b"espeak_TextToPhonemesWithTerminator\0").map_err(|e| e.to_string())?;
            let data = CString::new(data_dir.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
            if init(AUDIO_OUTPUT_SYNCHRONOUS, 0, data.as_ptr(), 0) < 0 {
                return Err(format!("espeak_Initialize lỗi ({})", data_dir.display()));
            }
            if set_voice(c"vi".as_ptr()) != 0 {
                return Err("espeak-ng không có giọng 'vi'".into());
            }
            Ok(Mutex::new(Espeak { _lib: lib, to_phonemes }))
        })
        .as_ref()
        .map_err(|e| e.clone())
}

impl Espeak {
    /// `espeakbridge.get_phonemes`: (IPA phonemes, terminator, end_of_sentence) per clause.
    fn clauses(&self, text: &str) -> Vec<(String, &'static str, bool)> {
        let Ok(c) = CString::new(text.replace('\0', " ")) else { return vec![] };
        let mut ptr = c.as_ptr() as *const c_void;
        let mut out = vec![];
        while !ptr.is_null() {
            let mut term: c_int = 0;
            let ph = unsafe { (self.to_phonemes)(&mut ptr, ESPEAK_CHARS_UTF8, ESPEAK_PHONEMES_IPA, &mut term) };
            if ph.is_null() {
                break;
            }
            let ph = unsafe { CStr::from_ptr(ph) }.to_string_lossy().into_owned();
            let t = term & 0x000F_FFFF;
            let punct = match t {
                CLAUSE_PERIOD => ".",
                CLAUSE_QUESTION => "?",
                CLAUSE_EXCLAMATION => "!",
                CLAUSE_COMMA => ",",
                CLAUSE_COLON => ":",
                CLAUSE_SEMICOLON => ";",
                _ => "",
            };
            out.push((ph, punct, t & CLAUSE_TYPE_SENTENCE != 0));
        }
        out
    }
}

/// Remove espeak language-switch flags like `(en)` / `(vi)` (piper `re.sub(r"\([^)]+\)", "", ...)`).
fn strip_lang_flags(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c == '(' {
            if let Some(end) = s[i + 1..].find(')') {
                if end > 0 {
                    // skip "(...)"
                    let stop = i + 1 + end;
                    while let Some(&(j, _)) = it.peek() {
                        if j > stop {
                            break;
                        }
                        it.next();
                    }
                    continue;
                }
            }
        }
        o.push(c);
    }
    o
}

/// piper `EspeakPhonemizer.phonemize`: clause list -> phonemes (NFD code points) grouped by sentence,
/// known vowel clusters merged.
pub fn group_sentences(clauses: &[(String, &str, bool)], clusters: &HashSet<Vec<String>>) -> Vec<Vec<String>> {
    let mut all = vec![];
    let mut cur: Vec<String> = vec![];
    for (ph, term, eos) in clauses {
        let mut s = strip_lang_flags(ph);
        s.push_str(term);
        if matches!(*term, "," | ":" | ";") {
            s.push(' ');
        }
        cur.extend(s.nfd().map(|c| c.to_string()));
        if *eos {
            all.push(merge_clusters(std::mem::take(&mut cur), clusters));
        }
    }
    if !cur.is_empty() {
        all.push(merge_clusters(cur, clusters));
    }
    all.retain(|s: &Vec<String>| s.iter().any(|p| !p.trim().is_empty()));
    all
}

fn merge_clusters(phones: Vec<String>, clusters: &HashSet<Vec<String>>) -> Vec<String> {
    let max_len = clusters.iter().map(Vec::len).max().unwrap_or(0);
    if max_len < 2 {
        return phones;
    }
    let mut out = Vec::with_capacity(phones.len());
    let mut i = 0;
    while i < phones.len() {
        let mut hit = 0;
        for n in (2..=max_len.min(phones.len() - i)).rev() {
            if clusters.contains(&phones[i..i + n].to_vec()) {
                hit = n;
                break;
            }
        }
        if hit > 0 {
            out.push(phones[i..i + hit].concat());
            i += hit;
        } else {
            out.push(phones[i].clone());
            i += 1;
        }
    }
    out
}

/// `phoneme_ids.phonemes_to_ids`: BOS PAD (id PAD)* EOS; unknown phonemes are skipped (returned).
pub fn phonemes_to_ids(phonemes: &[String], map: &HashMap<String, Vec<i64>>) -> (Vec<i64>, Vec<String>) {
    let get = |k: &str| map.get(k).cloned().unwrap_or_default();
    let mut ids = get(BOS);
    ids.extend(get(PAD));
    let mut missing = vec![];
    for p in phonemes {
        match map.get(p) {
            Some(v) => {
                ids.extend(v);
                ids.extend(get(PAD));
            }
            None => missing.push(p.clone()),
        }
    }
    ids.extend(get(EOS));
    (ids, missing)
}

#[derive(serde::Deserialize)]
struct VoiceJson {
    audio: AudioCfg,
    espeak: EspeakCfg,
    #[serde(default)]
    inference: Inference,
    phoneme_id_map: HashMap<String, Vec<i64>>,
    #[serde(default)]
    num_speakers: u32,
    #[serde(default)]
    vowel_clusters: Vec<Vec<String>>,
    #[serde(default)]
    phoneme_type: Option<String>,
}
#[derive(serde::Deserialize)]
struct AudioCfg {
    sample_rate: u32,
}
#[derive(serde::Deserialize)]
struct EspeakCfg {
    voice: String,
}
#[derive(serde::Deserialize)]
struct Inference {
    #[serde(default = "d_noise")]
    noise_scale: f32,
    #[serde(default = "d_len")]
    length_scale: f32,
    #[serde(default = "d_noise_w")]
    noise_w: f32,
}
fn d_noise() -> f32 {
    0.667
}
fn d_len() -> f32 {
    1.0
}
fn d_noise_w() -> f32 {
    0.8
}
impl Default for Inference {
    fn default() -> Self {
        Inference { noise_scale: d_noise(), length_scale: d_len(), noise_w: d_noise_w() }
    }
}

/// edge-tts style rate ("+25%") -> Piper length_scale (1 / 1.25 = 0.8). Clamped to 0.5..2.
pub fn length_scale_for_rate(base: f32, rate: &str) -> f32 {
    let r = rate.trim().trim_end_matches('%').parse::<f32>().unwrap_or(0.0);
    let speed = (1.0 + r / 100.0).clamp(0.5, 2.0);
    (base / speed).clamp(0.5, 2.0)
}

static ORT_INIT: OnceLock<Result<(), String>> = OnceLock::new();

fn ort_init(dll: &Path) -> Result<(), String> {
    ORT_INIT
        .get_or_init(|| {
            ort::init_from(dll.to_string_lossy().to_string())
                .with_name("lol-coach-tts")
                .commit()
                .map(|_| ())
                .map_err(|e| format!("onnxruntime ({}): {e}", dll.display()))
        })
        .clone()
}

pub struct PiperVoice {
    session: ort::session::Session,
    espeak: &'static Mutex<Espeak>,
    id_map: HashMap<String, Vec<i64>>,
    clusters: HashSet<Vec<String>>,
    pub sample_rate: u32,
    noise_scale: f32,
    length_scale: f32,
    noise_w: f32,
    pub name: String,
    warned: HashSet<String>,
}

impl PiperVoice {
    /// Load espeak-ng + onnxruntime + the voice. `threads` = onnxruntime intra-op threads (1..=2).
    pub fn load(p: &ModelPaths, rate: &str, threads: usize) -> Result<PiperVoice, String> {
        let cfg: VoiceJson = serde_json::from_slice(&std::fs::read(&p.voice_json).map_err(|e| format!("{}: {e}", p.voice_json.display()))?)
            .map_err(|e| format!("{}: {e}", p.voice_json.display()))?;
        if !cfg.espeak.voice.to_ascii_lowercase().starts_with("vi") {
            return Err(format!("giọng Piper '{}' không phải tiếng Việt", cfg.espeak.voice));
        }
        if cfg.phoneme_type.as_deref().is_some_and(|t| t != "espeak") {
            return Err(format!("phoneme_type {:?} chưa hỗ trợ", cfg.phoneme_type));
        }
        if cfg.num_speakers > 1 {
            return Err("giọng nhiều người nói chưa hỗ trợ (cần sid)".into());
        }
        let espeak = espeak(&p.espeak_dll, &p.espeak_data)?;
        ort_init(&p.ort_dll)?;
        let threads = threads.clamp(1, 2);
        let session = ort::session::Session::builder()
            .and_then(|b| b.with_intra_threads(threads))
            .and_then(|b| b.with_inter_threads(1))
            .and_then(|b| b.with_intra_op_spinning(false))
            .and_then(|b| b.with_inter_op_spinning(false))
            .and_then(|b| b.commit_from_file(&p.voice_onnx))
            .map_err(|e| format!("onnx {}: {e}", p.voice_onnx.display()))?;
        Ok(PiperVoice {
            session,
            espeak,
            id_map: cfg.phoneme_id_map,
            clusters: cfg.vowel_clusters.into_iter().filter(|c| c.len() > 1).collect(),
            sample_rate: cfg.audio.sample_rate,
            noise_scale: cfg.inference.noise_scale,
            length_scale: length_scale_for_rate(cfg.inference.length_scale, rate),
            noise_w: cfg.inference.noise_w,
            name: p.voice_name.clone(),
            warned: HashSet::new(),
        })
    }

    pub fn phonemize(&self, text: &str) -> Vec<Vec<String>> {
        let clauses = self.espeak.lock().map(|e| e.clauses(text)).unwrap_or_default();
        group_sentences(&clauses, &self.clusters)
    }

    /// Synthesize sentence by sentence; `emit(samples)` gets 16-bit mono PCM at `sample_rate` as soon
    /// as each sentence is ready (first audio after the first sentence). `emit` returns false to stop.
    pub fn synth(&mut self, text: &str, emit: &mut dyn FnMut(Vec<i16>) -> bool) -> Result<usize, String> {
        let mut n = 0;
        for ph in self.phonemize(text) {
            let (ids, missing) = phonemes_to_ids(&ph, &self.id_map);
            for m in missing {
                if self.warned.insert(m.clone()) {
                    crate::tlog(&format!("[TTS] Piper: âm vị không có trong giọng: {m:?}"));
                }
            }
            if ids.len() <= 3 {
                continue;
            }
            let pcm = self.infer(ids)?;
            n += 1;
            if !emit(pcm) {
                break;
            }
        }
        Ok(n)
    }

    fn infer(&mut self, ids: Vec<i64>) -> Result<Vec<i16>, String> {
        use ort::value::Tensor;
        let len = ids.len() as i64;
        let input = Tensor::from_array((vec![1i64, len], ids)).map_err(|e| e.to_string())?;
        let lengths = Tensor::from_array((vec![1i64], vec![len])).map_err(|e| e.to_string())?;
        let scales =
            Tensor::from_array((vec![3i64], vec![self.noise_scale, self.length_scale, self.noise_w])).map_err(|e| e.to_string())?;
        let out = self
            .session
            .run(ort::inputs!["input" => input, "input_lengths" => lengths, "scales" => scales])
            .map_err(|e| format!("onnx run: {e}"))?;
        let (_shape, audio) = out[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        Ok(to_pcm16(audio))
    }
}

/// piper `normalize_audio`: scale to peak 1.0, clip, then 16-bit.
pub fn to_pcm16(audio: &[f32]) -> Vec<i16> {
    let peak = audio.iter().fold(0f32, |m, v| m.max(v.abs()));
    if peak < 1e-8 {
        return vec![0; audio.len()];
    }
    audio.iter().map(|v| ((v / peak).clamp(-1.0, 1.0) * 32767.0) as i16).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_language_flags() {
        assert_eq!(strip_lang_flags("kˌɔ2n (en)bˈaɹən(vi) x"), "kˌɔ2n bˈaɹən x");
        assert_eq!(strip_lang_flags("a () b"), "a () b");
    }

    #[test]
    fn groups_sentences_like_piper() {
        // espeak clauses of "Máu còn 19%: lùi lại." (values recorded from espeakbridge)
        let clauses = vec![("aɪ".to_string(), ":", false), ("ab".to_string(), ".", true), ("c".to_string(), "", true)];
        let clusters: HashSet<Vec<String>> = [vec!["a".to_string(), "ɪ".to_string()]].into_iter().collect();
        let g = group_sentences(&clauses, &clusters);
        assert_eq!(g, vec![vec!["aɪ", ":", " ", "a", "b", "."], vec!["c"]]);
    }

    #[test]
    fn nfd_splits_combining_marks() {
        let g = group_sentences(&[("ĩ".to_string(), ".", true)], &HashSet::new());
        assert_eq!(g, vec![vec!["i", "\u{303}", "."]]);
    }

    #[test]
    fn ids_bos_pad_eos_and_missing() {
        let m: HashMap<String, Vec<i64>> =
            [("_", 0), ("^", 1), ("$", 2), ("a", 14)].into_iter().map(|(k, v)| (k.to_string(), vec![v])).collect();
        let (ids, missing) = phonemes_to_ids(&["a".into(), "?x".into(), "a".into()], &m);
        assert_eq!(ids, vec![1, 0, 14, 0, 14, 0, 2]);
        assert_eq!(missing, vec!["?x".to_string()]);
    }

    #[test]
    fn rate_to_length_scale() {
        assert!((length_scale_for_rate(1.0, "+25%") - 0.8).abs() < 1e-6);
        assert!((length_scale_for_rate(1.0, "-50%") - 2.0).abs() < 1e-6);
        assert!((length_scale_for_rate(1.0, "bad") - 1.0).abs() < 1e-6);
    }

    #[test]
    fn pcm_normalized_to_peak() {
        assert_eq!(to_pcm16(&[0.5, -0.25, 0.0]), vec![32767, -16383, 0]);
        assert_eq!(to_pcm16(&[0.0, 0.0]), vec![0, 0]);
    }
}
