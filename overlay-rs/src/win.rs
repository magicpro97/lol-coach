//! Win32 side of the overlay. No GPU: the UI is rasterized on the CPU (raster.rs) into a BGRA
//! premultiplied DIB and pushed with UpdateLayeredWindow(ULW_ALPHA), only when it changes.
//!
//! * capture exclusion: SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE), fallback WDA_MONITOR,
//!   applied on every window creation and re-checked by a timer;
//! * the window is ALWAYS click-through (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE |
//!   WS_EX_TOOLWINDOW, WM_NCHITTEST = HTTRANSPARENT): every mouse button and the wheel go to the
//!   game underneath, nothing is ever focused or activated;
//! * the header is driven by a WH_MOUSE_LL hook on its own thread: a LEFT press inside the header
//!   rectangle (and its release) is swallowed and posted to the UI thread; everything else passes
//!   untouched. The hook only compares atomics and posts a message (no work, no allocation).

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering::Relaxed};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetWindowDisplayAffinity, PostMessageW,
    PostQuitMessage, RegisterClassW, SetWindowDisplayAffinity, SetWindowsHookExW, ShowWindow, TranslateMessage,
    UpdateLayeredWindow, HTTRANSPARENT, MA_NOACTIVATE, MSG, MSLLHOOKSTRUCT, SW_SHOWNOACTIVATE, ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE,
    WDA_MONITOR, WH_MOUSE_LL, WM_APP, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::log;

pub const WM_APP_WAKE: u32 = WM_APP + 1;
/// wparam: MOUSE_MOVE / MOUSE_DOWN / MOUSE_UP, lparam: packed screen x (low 16) / y (high 16)
pub const WM_APP_MOUSE: u32 = WM_APP + 2;
pub const MOUSE_MOVE: usize = 0;
pub const MOUSE_DOWN: usize = 1;
pub const MOUSE_UP: usize = 2;

static HWND_UI: AtomicIsize = AtomicIsize::new(0);
/// header rectangle in screen pixels (left, top, right, bottom); empty = nothing interactive
static HDR: [AtomicI32; 4] = [AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0)];
/// a left press was swallowed: swallow its release too and forward moves (drag)
static CAPTURED: AtomicBool = AtomicBool::new(false);
static HOVER: AtomicBool = AtomicBool::new(false);
pub static MOVE_PENDING: AtomicBool = AtomicBool::new(false);
/// config: header only reacts to the left button while Ctrl is held
pub static NEED_CTRL: AtomicBool = AtomicBool::new(false);
pub static QUITTING: AtomicBool = AtomicBool::new(false);

pub fn ui_hwnd() -> HWND {
    HWND_UI.load(Relaxed) as HWND
}

pub fn set_header_rect(l: i32, t: i32, r: i32, b: i32) {
    HDR[0].store(l, Relaxed);
    HDR[1].store(t, Relaxed);
    HDR[2].store(r, Relaxed);
    HDR[3].store(b, Relaxed);
}

#[inline]
fn in_header(x: i32, y: i32) -> bool {
    x >= HDR[0].load(Relaxed) && x < HDR[2].load(Relaxed) && y >= HDR[1].load(Relaxed) && y < HDR[3].load(Relaxed)
}

pub fn unpack(lp: LPARAM) -> (i32, i32) {
    ((lp & 0xffff) as u16 as i16 as i32, ((lp >> 16) & 0xffff) as u16 as i16 as i32)
}

fn pack(x: i32, y: i32) -> LPARAM {
    ((x as i16 as u16 as u32) | ((y as i16 as u16 as u32) << 16)) as LPARAM
}

fn post(kind: usize, x: i32, y: i32) {
    let h = HWND_UI.load(Relaxed);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_APP_MOUSE, kind, pack(x, y)) };
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam as *const MSLLHOOKSTRUCT);
        let (x, y) = (info.pt.x, info.pt.y);
        match wparam as u32 {
            WM_LBUTTONDOWN => {
                if in_header(x, y) && (!NEED_CTRL.load(Relaxed) || GetAsyncKeyState(VK_CONTROL as i32) < 0) {
                    CAPTURED.store(true, Relaxed);
                    post(MOUSE_DOWN, x, y);
                    return 1; // swallowed: the game never sees this left press
                }
            }
            WM_LBUTTONUP => {
                if CAPTURED.swap(false, Relaxed) {
                    post(MOUSE_UP, x, y);
                    return 1;
                }
            }
            WM_MOUSEMOVE => {
                let inside = in_header(x, y);
                let was = HOVER.swap(inside, Relaxed);
                if (inside || was || CAPTURED.load(Relaxed)) && !MOVE_PENDING.swap(true, Relaxed) {
                    post(MOUSE_MOVE, x, y);
                }
            }
            _ => {} // right / middle / X buttons, wheel: never touched
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

pub fn start_hook() {
    std::thread::Builder::new()
        .name("mouse-hook".into())
        .spawn(|| unsafe {
            let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), GetModuleHandleW(std::ptr::null()), 0);
            if hook.is_null() {
                log(&format!("[WIN] LỖI SetWindowsHookExW(WH_MOUSE_LL): {} — header không bấm được (overlay vẫn click-through)", last_err()));
                return;
            }
            log("[WIN] hook chuột WH_MOUSE_LL OK: chỉ chuột trái trên header được overlay xử lý");
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .expect("mouse-hook thread");
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_DESTROY => {
            // only our own close quits; a window destroyed by anything else is re-created
            if QUITTING.load(Relaxed) {
                PostQuitMessage(0);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn last_err() -> String {
    let e = std::io::Error::last_os_error();
    format!("{} ({e})", e.raw_os_error().unwrap_or(0))
}

/// Create the overlay window (hidden content until the first present) and protect it from capture.
pub fn create_window(x: i32, y: i32, w: i32, h: i32) -> HWND {
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let class = wide("lol_coach_overlay");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc); // fails harmlessly if already registered (re-creation)
        let title = wide("lol-coach");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            inst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            log(&format!("[WIN] LỖI CreateWindowExW: {}", last_err()));
            return hwnd;
        }
        // before the window is ever shown: no frame of it can reach a capture
        apply_affinity(hwnd);
        HWND_UI.store(hwnd as isize, Relaxed);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        hwnd
    }
}

/// Returns the affinity now in effect (0 = none, the overlay would show in captures).
pub fn apply_affinity(hwnd: HWND) -> u32 {
    if std::env::var("LOL_COACH_ALLOW_CAPTURE").as_deref() == Ok("1") {
        log("[WIN] CẢNH BÁO: LOL_COACH_ALLOW_CAPTURE=1 -> KHÔNG chống capture (chỉ để debug)");
        return u32::MAX;
    }
    unsafe {
        if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) != 0 {
            log(&format!("[WIN] SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) OK trên HWND {:#x}: overlay vắng mặt khỏi chụp/quay/chia sẻ màn hình", hwnd as isize));
            return WDA_EXCLUDEFROMCAPTURE;
        }
        log(&format!("[WIN] LỖI SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) thất bại: {} — thử WDA_MONITOR", last_err()));
        if SetWindowDisplayAffinity(hwnd, WDA_MONITOR) != 0 {
            log("[WIN] WDA_MONITOR OK: overlay hiện thành khung đen trong ảnh chụp (không lộ nội dung)");
            return WDA_MONITOR;
        }
        log(&format!("[WIN] LỖI NGHIÊM TRỌNG WDA_MONITOR cũng thất bại: {} — overlay CÓ THỂ BỊ LỘ khi capture", last_err()));
        0
    }
}

/// true if the window still has a capture-protecting affinity
pub fn affinity_ok(hwnd: HWND) -> bool {
    if std::env::var("LOL_COACH_ALLOW_CAPTURE").as_deref() == Ok("1") {
        return true;
    }
    let mut cur = 0u32;
    unsafe { GetWindowDisplayAffinity(hwnd, &mut cur) != 0 && cur != 0 }
}

/// Top-down 32-bit DIB section selected into a memory DC.
pub struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub w: usize,
    pub h: usize,
}

impl Dib {
    pub fn new(w: usize, h: usize) -> Option<Dib> {
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                log(&format!("[WIN] LỖI CreateDIBSection {w}x{h}: {}", last_err()));
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp);
            Some(Dib { dc, bmp, old, bits: bits as *mut u32, w, h })
        }
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.w * self.h) }
    }

    /// Push the bitmap to the layered window at screen position (x, y).
    pub fn present(&self, hwnd: HWND, x: i32, y: i32) -> bool {
        let pos = POINT { x, y };
        let size = SIZE { cx: self.w as i32, cy: self.h as i32 };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe { UpdateLayeredWindow(hwnd, std::ptr::null_mut(), &pos, &size, self.dc, &src, 0, &blend, ULW_ALPHA) != 0 }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}
