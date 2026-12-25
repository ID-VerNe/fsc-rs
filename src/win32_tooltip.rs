//! Reusable Win32 tooltip control helper for custom GDI-painted windows
//! (Preview toolbar/tabs and Main Panel icons/titlebar buttons).
//!
//! Wraps `InitCommonControlsEx`, `CreateWindowExW` (`TOOLTIPS_CLASSW`), and
//! `TTM_ADDTOOLW` / `TTM_DELTOOLW` (`TTF_SUBCLASS`). Null parent handles are
//! treated as safe no-ops so headless unit tests never require a live window.

use std::mem;
use std::ptr;
use std::sync::Once;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, RECT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, TOOLTIPS_CLASSW, TTF_SUBCLASS,
    TTM_ADDTOOLW, TTM_DELTOOLW, TTM_SETMAXTIPWIDTH, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SendMessageW, SetWindowPos, CW_USEDEFAULT, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WS_EX_TOPMOST, WS_POPUP,
};

static INIT_CONTROLS: Once = Once::new();

fn ensure_common_controls() {
    INIT_CONTROLS.call_once(|| unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_WIN95_CLASSES,
        };
        InitCommonControlsEx(&icc);
    });
}

/// `TTTOOLINFOW_V2_SIZE`: size of `TTTOOLINFOW` excluding the trailing
/// `lpReserved` field, accepted by ComCtl32 v5.82 when no v6 manifest is
/// embedded.
const TOOLINFO_V2_SIZE: u32 =
    (mem::size_of::<TTTOOLINFOW>() - mem::size_of::<*mut core::ffi::c_void>()) as u32;

/// Owns a single Win32 `TOOLTIPS_CLASSW` window attached to `parent` and
/// tracks the currently registered tool IDs so `sync()` can cleanly replace
/// them on resize, tab change, icon-tier change, or language switch.
pub struct TooltipHost {
    parent: HWND,
    tooltip: HWND,
    ids: Vec<u32>,
    use_v2_size: bool,
}

impl TooltipHost {
    /// Inert placeholder with null handles for headless tests or before
    /// window creation.
    pub const fn empty() -> Self {
        Self {
            parent: ptr::null_mut(),
            tooltip: ptr::null_mut(),
            ids: Vec::new(),
            use_v2_size: false,
        }
    }

    /// Create a topmost tooltip control attached to `parent`. Returns an empty
    /// no-op host when `parent` is null or window creation fails.
    pub fn create(parent: HWND) -> Self {
        if parent.is_null() {
            return Self::empty();
        }
        ensure_common_controls();
        unsafe {
            let hinst = GetModuleHandleW(ptr::null()) as HINSTANCE;
            let tooltip = CreateWindowExW(
                WS_EX_TOPMOST,
                TOOLTIPS_CLASSW,
                ptr::null(),
                WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                parent,
                ptr::null_mut(),
                hinst,
                ptr::null(),
            );
            if tooltip.is_null() {
                return Self::empty();
            }
            SetWindowPos(
                tooltip,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            SendMessageW(tooltip, TTM_SETMAXTIPWIDTH, 0, 320);
            Self {
                parent,
                tooltip,
                ids: Vec::new(),
                use_v2_size: false,
            }
        }
    }

    /// Underlying tooltip window handle (null when inert).
    #[allow(dead_code)]
    pub fn hwnd(&self) -> HWND {
        self.tooltip
    }

    fn cb_size(&self) -> u32 {
        if self.use_v2_size {
            TOOLINFO_V2_SIZE
        } else {
            mem::size_of::<TTTOOLINFOW>() as u32
        }
    }

    /// Replace all registered tool rectangles on `parent` with `entries`.
    /// Each entry is `(tool_id, client_rect, localized_text)`.
    pub fn sync(&mut self, entries: &[(u32, RECT, &str)]) {
        if self.parent.is_null() || self.tooltip.is_null() {
            return;
        }
        let cb_size = self.cb_size();
        unsafe {
            for id in self.ids.drain(..) {
                let ti = TTTOOLINFOW {
                    cbSize: cb_size,
                    hwnd: self.parent,
                    uId: id as usize,
                    ..mem::zeroed()
                };
                SendMessageW(
                    self.tooltip,
                    TTM_DELTOOLW,
                    0,
                    &ti as *const TTTOOLINFOW as LPARAM,
                );
            }

            for &(id, rect, text) in entries {
                if text.is_empty() || rect.right <= rect.left || rect.bottom <= rect.top {
                    continue;
                }
                let mut wide = crate::i18n::wide_nul(text);
                let mut ti = TTTOOLINFOW {
                    cbSize: self.cb_size(),
                    uFlags: TTF_SUBCLASS,
                    hwnd: self.parent,
                    uId: id as usize,
                    rect,
                    hinst: ptr::null_mut(),
                    lpszText: wide.as_mut_ptr(),
                    lParam: 0,
                    lpReserved: ptr::null_mut(),
                };
                let mut ok = SendMessageW(
                    self.tooltip,
                    TTM_ADDTOOLW,
                    0,
                    &ti as *const TTTOOLINFOW as LPARAM,
                );
                if ok == 0 && !self.use_v2_size {
                    self.use_v2_size = true;
                    ti.cbSize = TOOLINFO_V2_SIZE;
                    ok = SendMessageW(
                        self.tooltip,
                        TTM_ADDTOOLW,
                        0,
                        &ti as *const TTTOOLINFOW as LPARAM,
                    );
                }
                if ok != 0 {
                    self.ids.push(id);
                }
            }
        }
    }

    /// Destroy the tooltip window and clear tracked IDs. Safe to call
    /// multiple times or on an empty host.
    pub fn destroy(&mut self) {
        if !self.tooltip.is_null() {
            unsafe {
                DestroyWindow(self.tooltip);
            }
            self.tooltip = ptr::null_mut();
        }
        self.parent = ptr::null_mut();
        self.ids.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_parent_is_a_safe_noop() {
        let mut host = TooltipHost::create(ptr::null_mut());
        assert!(host.hwnd().is_null());
        let rc = RECT {
            left: 0,
            top: 0,
            right: 24,
            bottom: 24,
        };
        host.sync(&[(1, rc, "Zoom In")]);
        assert!(host.ids.is_empty());
        host.destroy();
        assert!(host.hwnd().is_null());
    }
}
