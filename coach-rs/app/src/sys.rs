//! Process-level helpers: single instance and BELOW_NORMAL priority (overlay-rs main.rs).

/// Held for the life of the process; dropping it releases the single-instance mutex.
pub struct InstanceGuard {
    #[cfg(windows)]
    handle: isize,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: handle came from CreateMutexW and is closed once.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.handle as _);
        }
    }
}

/// Named mutex `Local\<name>`: `None` when another process already holds it.
#[cfg(windows)]
pub fn single_instance(name: &str) -> Option<InstanceGuard> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let wide: Vec<u16> = format!("Local\\{name}").encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: valid NUL-terminated UTF-16 name, default security, no initial owner.
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, wide.as_ptr());
        if h.is_null() {
            return Some(InstanceGuard { handle: 0 }); // cannot tell: do not block start-up
        }
        let guard = InstanceGuard { handle: h as isize };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return None;
        }
        Some(guard)
    }
}

#[cfg(not(windows))]
pub fn single_instance(_name: &str) -> Option<InstanceGuard> {
    Some(InstanceGuard {})
}

/// BELOW_NORMAL_PRIORITY_CLASS for the whole process: the game always runs first.
pub fn lower_process_priority() {
    #[cfg(windows)]
    // SAFETY: pseudo-handle of the current process.
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS};
        SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
}
