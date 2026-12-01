//! Where the local voice lives: `%LOCALAPPDATA%\lol-coach\tts-models` (override `LOL_COACH_TTS_MODELS`).
//!
//! ```text
//! tts-models/
//!   espeak-ng/espeak-ng.dll, espeak-ng/espeak-ng-data/   from rhasspy/piper release 2023.11.14-2 (GPL-3.0)
//!   onnxruntime-1.22.0/onnxruntime.dll, LICENSE          from the Microsoft onnxruntime 1.22.0 wheel on PyPI (MIT)
//!   voices/vi_VN-vais1000-medium/{.onnx,.onnx.json,MODEL_CARD}  huggingface rhasspy/piper-voices (CC BY 4.0 dataset)
//! ```
//! Every download is pinned to a URL + SHA-256; a mismatch is deleted and reported, never used.
//! Download needs `tar.exe` (Windows 10 1803+) to unpack the zip/wheel.
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

pub const VOICE: &str = "vi_VN-vais1000-medium";
const ORT_DIR: &str = "onnxruntime-1.22.0";

const PIPER_ZIP_URL: &str = "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_windows_amd64.zip";
const PIPER_ZIP_SHA: &str = "f3c58906402b24f3a96d92145f58acba6d86c9b5db896d207f78dc80811efcea";
const ESPEAK_DLL_SHA: &str = "9588480f8197df62fd8461a8431f8eaec6e8e7749c5ffcbe7fee656fe40a2189";
const ORT_WHL_URL: &str = "https://files.pythonhosted.org/packages/89/a5/1c6c10322201566015183b52ef011dfa932f5dd1b278de8d75c3b948411d/onnxruntime-1.22.0-cp311-cp311-win_amd64.whl";
const ORT_WHL_SHA: &str = "03d3ef7fb11adf154149d6e767e21057e0e577b947dd3f66190b212528e1db31";
const ORT_DLL_SHA: &str = "20e5f96903515680d100e4a4a1857392264bc265a749f0734f0770906567b359";
const HF: &str = "https://huggingface.co/rhasspy/piper-voices/resolve/main/vi/vi_VN/vais1000/medium/";
const VOICE_FILES: [(&str, &str); 3] = [
    ("vi_VN-vais1000-medium.onnx", "0567643f67b8329a46b3f0b549befc58e1e7e21ef558677768068d23a41d8471"),
    ("vi_VN-vais1000-medium.onnx.json", "19240ab1eb13e5eb9c7dd00f9d1de5db08ff88d591c5008cbd24f1a25f51e13a"),
    ("MODEL_CARD", "30ddb0c918c28fea1af865c7b2e0b23b77a938734e5db8e667dc50b3b80e9993"),
];

#[derive(Clone, Debug)]
pub struct ModelPaths {
    pub root: PathBuf,
    pub espeak_dll: PathBuf,
    pub espeak_data: PathBuf,
    pub ort_dll: PathBuf,
    pub voice_onnx: PathBuf,
    pub voice_json: PathBuf,
    pub voice_name: String,
}

pub fn models_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("LOL_COACH_TTS_MODELS") {
        return PathBuf::from(d);
    }
    lc_core::paths::tts_cache_dir().parent().map(Path::to_path_buf).unwrap_or_default().join("tts-models")
}

impl ModelPaths {
    pub fn at(root: &Path) -> ModelPaths {
        let v = root.join("voices").join(VOICE);
        ModelPaths {
            root: root.to_path_buf(),
            espeak_dll: root.join("espeak-ng").join("espeak-ng.dll"),
            espeak_data: root.join("espeak-ng").join("espeak-ng-data"),
            ort_dll: root.join(ORT_DIR).join("onnxruntime.dll"),
            voice_onnx: v.join(format!("{VOICE}.onnx")),
            voice_json: v.join(format!("{VOICE}.onnx.json")),
            voice_name: VOICE.into(),
        }
    }

    /// Files that are missing (empty = ready).
    pub fn missing(&self) -> Vec<PathBuf> {
        [&self.espeak_dll, &self.ort_dll, &self.voice_onnx, &self.voice_json]
            .into_iter()
            .filter(|p| !p.is_file())
            .cloned()
            .chain((!self.espeak_data.join("phontab").is_file()).then(|| self.espeak_data.clone()))
            .collect()
    }
}

pub fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    let mut f = std::fs::File::open(p)?;
    std::io::copy(&mut f, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}

fn download(url: &str, dest: &Path, sha: &str) -> Result<(), String> {
    crate::tlog(&format!("[TTS] tải {url}"));
    let tmp = dest.with_extension("part");
    let resp = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .build()
        .and_then(|c| c.get(url).send())
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("tải {url}: {e}"))?;
    let bytes = resp.bytes().map_err(|e| format!("tải {url}: {e}"))?;
    std::fs::write(&tmp, &bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let got = sha256_file(&tmp).map_err(|e| e.to_string())?;
    if got != sha {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("SHA-256 sai cho {url}: {got} (cần {sha})"));
    }
    std::fs::rename(&tmp, dest).map_err(|e| e.to_string())
}

fn untar(archive: &Path, dir: &Path, members: &[&str]) -> Result<(), String> {
    let tar = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("tar.exe")).unwrap_or_else(|| "tar".into());
    let st = Command::new(tar)
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(dir)
        .args(members)
        .status()
        .map_err(|e| format!("tar.exe: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("tar.exe giải nén {} lỗi ({st})", archive.display()))
    }
}

fn check(p: &Path, sha: &str) -> Result<(), String> {
    let got = sha256_file(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if got == sha {
        Ok(())
    } else {
        let _ = std::fs::remove_file(p);
        Err(format!("SHA-256 sai cho {}: {got}", p.display()))
    }
}

/// Download whatever is missing (blocking, ~100 MB the first time). Safe to call when complete.
pub fn ensure(root: &Path) -> Result<ModelPaths, String> {
    let p = ModelPaths::at(root);
    if p.missing().is_empty() {
        return Ok(p);
    }
    let dl = root.join("download");
    std::fs::create_dir_all(&dl).map_err(|e| e.to_string())?;
    if !p.espeak_dll.is_file() || !p.espeak_data.join("phontab").is_file() {
        let zip = dl.join("piper_windows_amd64.zip");
        download(PIPER_ZIP_URL, &zip, PIPER_ZIP_SHA)?;
        untar(&zip, &dl, &["piper/espeak-ng.dll", "piper/espeak-ng-data"])?;
        let target = root.join("espeak-ng");
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(dl.join("piper"), &target).map_err(|e| e.to_string())?;
        check(&p.espeak_dll, ESPEAK_DLL_SHA)?;
    }
    if !p.ort_dll.is_file() {
        let whl = dl.join("onnxruntime.whl");
        download(ORT_WHL_URL, &whl, ORT_WHL_SHA)?;
        untar(&whl, &dl, &["onnxruntime/capi/onnxruntime.dll", "onnxruntime/LICENSE"])?;
        let target = root.join(ORT_DIR);
        std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
        std::fs::rename(dl.join("onnxruntime").join("capi").join("onnxruntime.dll"), &p.ort_dll).map_err(|e| e.to_string())?;
        let _ = std::fs::rename(dl.join("onnxruntime").join("LICENSE"), target.join("LICENSE"));
        check(&p.ort_dll, ORT_DLL_SHA)?;
    }
    let vdir = p.voice_onnx.parent().unwrap_or(root).to_path_buf();
    std::fs::create_dir_all(&vdir).map_err(|e| e.to_string())?;
    for (f, sha) in VOICE_FILES {
        let dest = vdir.join(f);
        if !dest.is_file() {
            download(&format!("{HF}{f}"), &dest, sha)?;
        }
    }
    let _ = std::fs::remove_dir_all(&dl);
    let miss = p.missing();
    if miss.is_empty() {
        crate::tlog(&format!("[TTS] đã có giọng Piper cục bộ ở {}", root.display()));
        Ok(p)
    } else {
        Err(format!("vẫn thiếu: {miss:?}"))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn layout_and_missing() {
        let d = std::env::temp_dir().join(format!("lc-tts-models-{}", std::process::id()));
        let p = super::ModelPaths::at(&d);
        assert!(p.voice_onnx.ends_with("voices/vi_VN-vais1000-medium/vi_VN-vais1000-medium.onnx"));
        assert_eq!(p.missing().len(), 5);
    }

    /// Downloads ~100 MB from GitHub / PyPI / Hugging Face: `cargo test -p lc-tts -- --ignored ensure`.
    #[test]
    #[ignore = "network, ~100 MB"]
    fn ensure_downloads_pinned_files_into_empty_dir() {
        let d = std::env::temp_dir().join(format!("lc-tts-ensure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = super::ensure(&d).expect("ensure");
        assert!(p.missing().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
