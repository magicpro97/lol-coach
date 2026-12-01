//! Screen OCR of the augment cards. Python `windows_ocr` (aram_mayhem.py 1192) ran a PowerShell
//! script (`OCR_PS1`, 1131): capture the primary screen (DPI aware), crop `OCR_REGION`, upscale
//! x`OCR_SCALE` bicubic, `Windows.Media.Ocr` with language `OCR_LANG` "vi" -> user profile language ->
//! en-US, lines with coordinates as fractions of the SCREEN.
//!
//! Rust port, no PowerShell: GDI `StretchBlt` (HALFTONE) of ONLY the card band (one small blit, no
//! continuous capture, nothing written to disk) -> `SoftwareBitmap` (BGRA8) ->
//! `Windows.Media.Ocr.OcrEngine` -> `RecognizeAsync(..).get()` (event wait, no busy loop). The calling
//! thread runs at THREAD_PRIORITY_LOWEST for the duration. The vi-VN OCR pack is checked with
//! `OcrEngine::IsLanguageSupported` (no PowerShell/admin); if missing, the install steps are logged once.
//!
//! HARD CONSTRAINT: only called by `MayhemAdvisor::read_screen` (button) and the Mayhem milestone
//! burst (see crate docs). Never by tests (they inject a fake OCR).

use crate::augments::AugmentDb;
use crate::score::aug_name;
use crate::text::fold;
use crate::Augment;

/// One OCR line; coordinates are fractions (0..1) of the whole primary screen (like Python).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OcrLine {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub x2: f64,
    pub y2: f64,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OcrResult {
    /// BCP-47 tag of the engine used ("vi", "en-US").
    pub lang: String,
    pub lines: Vec<OcrLine>,
    #[serde(default)]
    pub width: i32,
    #[serde(default)]
    pub height: i32,
}

/// Python `OCR_REGION` (116): title band, fractions of the primary screen (x0, y0, x1, y1).
pub const OCR_REGION: (f64, f64, f64, f64) = (0.10, 0.30, 0.90, 0.50);
/// Python `OCR_SCALE` (117). Capped so the image stays within `OcrEngine::MaxImageDimension`.
pub const OCR_SCALE: f64 = 2.0;
/// Python `OCR_LANG` (118).
pub const OCR_LANG: &str = "vi";
/// Python `OCR_MATCH_MIN` (= mayhem_store.MATCH_MIN).
pub const OCR_MATCH_MIN: f64 = crate::text::MATCH_MIN;
/// Python `OCR_COLUMN_GAP` (125).
pub const OCR_COLUMN_GAP: f64 = 0.07;
/// Python `OCR_LOG_MAX_CHARS`, `OCR_LOG_MAX_LINES` (124).
pub const OCR_LOG_MAX_CHARS: usize = 40;
pub const OCR_LOG_MAX_LINES: usize = 8;

/// How to install the Vietnamese OCR pack (logged once when it is missing).
pub const VI_OCR_HELP: &str = "Thiếu gói OCR tiếng Việt (vi-VN) nên OCR dùng ngôn ngữ khác, tên lõi tiếng Việt sẽ khó khớp. Cài: Settings > Time & Language > Language > Add a language > Tiếng Việt (chọn Optical character recognition), hoặc PowerShell quyền admin: Add-WindowsCapability -Online -Name 'Language.OCR~~~vi-VN~0.0.1.0'";

/// True when Windows has the vi-VN OCR language (API check, no admin, no PowerShell).
#[cfg(windows)]
pub fn vi_ocr_available() -> bool {
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Media::Ocr::OcrEngine;
    Language::CreateLanguage(&HSTRING::from(OCR_LANG)).and_then(|l| OcrEngine::IsLanguageSupported(&l)).unwrap_or(false)
}

#[cfg(not(windows))]
pub fn vi_ocr_available() -> bool {
    false
}

/// Python `windows_ocr(region)` (1192): capture `region` of the primary screen and OCR it.
/// `None` on failure (logged), never panics.
#[cfg(windows)]
pub fn windows_ocr(region: (f64, f64, f64, f64)) -> Option<OcrResult> {
    let _prio = imp::LowPriority::enter();
    match imp::run(region) {
        Ok(r) => Some(r),
        Err(e) => {
            lc_log::log(&format!("[MAYHEM] OCR lỗi: {e}"));
            None
        }
    }
}

#[cfg(not(windows))]
pub fn windows_ocr(_region: (f64, f64, f64, f64)) -> Option<OcrResult> {
    None
}

#[cfg(windows)]
mod imp {
    use super::{OcrLine, OcrResult, OCR_LANG, OCR_SCALE, VI_OCR_HELP};
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
        SetBrushOrgEx, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HALFTONE, SRCCOPY,
    };
    use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY, THREAD_PRIORITY_LOWEST};
    use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    static WARNED: AtomicBool = AtomicBool::new(false);

    /// Lowest thread priority while OCR runs, restored on drop.
    pub struct LowPriority(i32);
    impl LowPriority {
        pub fn enter() -> Self {
            unsafe {
                let old = GetThreadPriority(GetCurrentThread());
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
                LowPriority(old)
            }
        }
    }
    impl Drop for LowPriority {
        fn drop(&mut self) {
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(self.0));
            }
        }
    }

    /// Per-monitor DPI awareness for this thread only (Python SetProcessDPIAware), restored on drop.
    struct DpiScope(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);
    impl Drop for DpiScope {
        fn drop(&mut self) {
            unsafe {
                if !self.0 .0.is_null() {
                    SetThreadDpiAwarenessContext(self.0);
                }
            }
        }
    }

    fn engine() -> windows::core::Result<OcrEngine> {
        let lang = Language::CreateLanguage(&HSTRING::from(OCR_LANG))?;
        if OcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
            if let Ok(e) = OcrEngine::TryCreateFromLanguage(&lang) {
                return Ok(e);
            }
        } else if !WARNED.swap(true, Ordering::SeqCst) {
            lc_log::log(&format!("[MAYHEM] {VI_OCR_HELP}"));
        }
        if let Ok(e) = OcrEngine::TryCreateFromUserProfileLanguages() {
            return Ok(e);
        }
        OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from("en-US"))?)
    }

    /// Capture `region` scaled by `scale` -> (BGRA top-down pixels, width, height, screen w, screen h, rx, ry).
    unsafe fn capture(region: (f64, f64, f64, f64), max_dim: f64) -> Result<(Vec<u8>, i32, i32, i32, i32, i32, i32, f64), String> {
        let _dpi = DpiScope(SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2));
        let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        if w <= 0 || h <= 0 {
            return Err("không đọc được kích thước màn hình".into());
        }
        let (x0, y0, x1, y1) = region;
        let rx = (x0 * w as f64) as i32;
        let ry = (y0 * h as f64) as i32;
        let rw = ((x1 - x0) * w as f64) as i32;
        let rh = ((y1 - y0) * h as f64) as i32;
        if rw <= 0 || rh <= 0 {
            return Err("vùng OCR rỗng".into());
        }
        let mut scale = OCR_SCALE;
        if max_dim > 0.0 && rw.max(rh) as f64 * scale > max_dim {
            scale = max_dim / rw.max(rh) as f64;
        }
        let (sw, sh) = (((rw as f64) * scale) as i32, ((rh as f64) * scale) as i32);
        let screen = GetDC(HWND::default());
        if screen.is_invalid() {
            return Err("GetDC lỗi".into());
        }
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, sw, sh);
        let old = SelectObject(mem, bmp);
        SetStretchBltMode(mem, HALFTONE);
        let _ = SetBrushOrgEx(mem, 0, 0, None);
        let ok = StretchBlt(mem, 0, 0, sw, sh, screen, rx, ry, rw, rh, SRCCOPY).as_bool();
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: sw,
                biHeight: -sh,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (sw as usize) * (sh as usize) * 4];
        SelectObject(mem, old);
        let rows = GetDIBits(mem, bmp, 0, sh as u32, Some(buf.as_mut_ptr().cast()), &mut bi, DIB_RGB_COLORS);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem);
        ReleaseDC(HWND::default(), screen);
        if !ok || rows == 0 {
            return Err("chụp vùng thẻ lõi lỗi (StretchBlt/GetDIBits)".into());
        }
        for px in buf.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Ok((buf, sw, sh, w, h, rx, ry, scale))
    }

    pub fn run(region: (f64, f64, f64, f64)) -> Result<OcrResult, String> {
        let eng = engine().map_err(|e| format!("không tạo được OcrEngine: {e}"))?;
        let max_dim = OcrEngine::MaxImageDimension().map(f64::from).unwrap_or(0.0);
        let (buf, sw, sh, w, h, rx, ry, scale) = unsafe { capture(region, max_dim)? };
        let werr = |e: windows::core::Error| e.to_string();
        let writer = DataWriter::new().map_err(werr)?;
        writer.WriteBytes(&buf).map_err(werr)?;
        let ibuf = writer.DetachBuffer().map_err(werr)?;
        let sb = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&ibuf, BitmapPixelFormat::Bgra8, sw, sh, BitmapAlphaMode::Premultiplied)
            .map_err(werr)?;
        let res = eng.RecognizeAsync(&sb).map_err(werr)?.get().map_err(werr)?;
        let mut lines = Vec::new();
        for ln in res.Lines().map_err(werr)? {
            let text = ln.Text().map_err(werr)?.to_string_lossy();
            let (mut lx, mut ly, mut lx2, mut ly2) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for wd in ln.Words().map_err(werr)? {
                let r = wd.BoundingRect().map_err(werr)?;
                lx = lx.min(r.X as f64);
                ly = ly.min(r.Y as f64);
                lx2 = lx2.max((r.X + r.Width) as f64);
                ly2 = ly2.max((r.Y + r.Height) as f64);
            }
            if lx == f64::MAX {
                continue;
            }
            let (wf, hf) = (w as f64, h as f64);
            lines.push(OcrLine {
                text,
                x: (rx as f64 + lx / scale) / wf,
                y: (ry as f64 + ly / scale) / hf,
                x2: (rx as f64 + lx2 / scale) / wf,
                y2: (ry as f64 + ly2 / scale) / hf,
            });
        }
        let lang = eng.RecognizerLanguage().and_then(|l| l.LanguageTag()).map(|t| t.to_string_lossy()).unwrap_or_default();
        Ok(OcrResult { lang, lines, width: w, height: h })
    }
}

/// Python `offers_from_ocr(res, db)` (1225): OCR lines -> augment cards left to right (max 4) + the
/// name language they were read in ("en" | "vi" | "").
pub fn offers_from_ocr(res: Option<&OcrResult>, db: &AugmentDb) -> (Vec<Augment>, String) {
    use unicode_normalization::UnicodeNormalization;
    let Some(res) = res else { return (Vec::new(), String::new()) };
    let lines: Vec<&OcrLine> = res.lines.iter().filter(|l| !l.text.is_empty()).collect();
    // (score, center x, y, augment index into db.augs via id, lang)
    let mut cands: Vec<(f64, f64, f64, Augment, String)> = Vec::new();
    let mut missed: Vec<String> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let mut texts = vec![l.text.clone()];
        // two-line titles: join with the next line if it sits right under it in the same column
        for m in lines.iter().skip(i + 1).take(2) {
            if ((m.x + m.x2) / 2.0 - (l.x + l.x2) / 2.0).abs() < 0.04 && 0.0 < m.y - l.y2 && m.y - l.y2 < 0.03 {
                texts.push(format!("{} {}", l.text, m.text));
            }
        }
        for (k, t) in texts.iter().enumerate() {
            let ft = fold(t).chars().count();
            if ft < 3 {
                continue;
            }
            let (a, s, lang) = db.match_title(t);
            match a {
                Some(a) if s >= OCR_MATCH_MIN && (ft as f64) <= 1.6 * fold(aug_name(a, &lang)).chars().count() as f64 + 3.0 => {
                    cands.push((s, (l.x + l.x2) / 2.0, l.y, a.clone(), lang));
                }
                _ => {
                    if k == 0 && ft <= OCR_LOG_MAX_CHARS {
                        missed.push(t.clone());
                    }
                }
            }
        }
    }
    cands.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut chosen: Vec<(f64, f64, f64, Augment, String)> = Vec::new();
    for c in cands {
        if chosen.iter().any(|k| (c.1 - k.1).abs() < OCR_COLUMN_GAP || c.3.id == k.3.id) {
            continue;
        }
        chosen.push(c);
        if chosen.len() == 4 {
            break;
        }
    }
    chosen.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    if !missed.is_empty() && chosen.len() < crate::AUTO_OCR_MIN_CARDS {
        let shown: Vec<String> = missed.iter().take(OCR_LOG_MAX_LINES).map(|t| format!("'{}'", t.nfc().collect::<String>())).collect();
        lc_log::log(&format!("[MAYHEM] OCR không khớp tên lõi ({} thẻ nhận ra): {}", chosen.len(), shown.join(" | ")));
    }
    let lang = most_common(chosen.iter().map(|c| c.4.as_str()));
    (chosen.into_iter().map(|c| c.3).collect(), lang)
}

/// Python `max(set(langs), key=langs.count)`; ties -> first seen (Python's tie order is hash-random).
pub(crate) fn most_common<'a>(it: impl Iterator<Item = &'a str>) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for l in it {
        match counts.iter_mut().find(|(k, _)| *k == l) {
            Some(c) => c.1 += 1,
            None => counts.push((l, 1)),
        }
    }
    let mut best: Option<(&str, usize)> = None;
    for (k, n) in counts {
        if best.is_none_or(|b| n > b.1) {
            best = Some((k, n));
        }
    }
    best.map(|b| b.0.to_string()).unwrap_or_default()
}
