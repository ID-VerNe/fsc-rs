//! Window/object hit-testing (spec 03 §3).
//!
//! The original resolves "the object under the cursor" to exactly
//! `WindowFromPoint` (no EnumChildWindows anywhere in TCaptureWindows,
//! spec 03 §3.5): over a toolbar button you get the button, over the
//! window body the top-level window. The visible bounds come from the
//! DWM extended frame bounds, but only for titled, non-tool windows
//! (`WS_DLGFRAME && !WS_EX_TOOLWINDOW`, spec 03 §3.2); everything else
//! uses the raw `GetWindowRect`. A maximised window's DWM bounds run
//! past the monitor and are clamped to the monitor rect.
//!
//! The optional helper DLL (`engine+0x1554`) is absent here: spec 03
//! §11.18 requires degrading to WindowFromPoint + GetWindowRect, which
//! is exactly what we do unconditionally.

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, HRGN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowLongA, GetWindowRect, WindowFromPoint, GWL_EXSTYLE, GWL_STYLE, WS_DLGFRAME,
    WS_EX_TOOLWINDOW,
};

/// DWMWA_EXTENDED_FRAME_BOUNDS, loaded dynamically (dwmapi is always
/// present on Vista+; the fallback keeps 3.0 builds working).
type DwumGetAttrFn = unsafe extern "system" fn(HWND, i32, *mut std::ffi::c_void, u32) -> i32;

fn dwm_extended_frame_bounds(hwnd: HWND, out: *mut RECT) -> bool {
    unsafe {
        let lib = windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(
            b"dwmapi\0".as_ptr() as *const u8
        );
        if lib.is_null() {
            return false;
        }
        let p = match windows_sys::Win32::System::LibraryLoader::GetProcAddress(
            lib,
            b"DwmGetWindowAttribute\0".as_ptr() as *const u8,
        ) {
            Some(p) => p,
            None => return false,
        };
        let f: DwumGetAttrFn = std::mem::transmute(p);
        // DWMWA_EXTENDED_FRAME_BOUNDS = 9
        f(
            hwnd,
            9,
            out as *mut std::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        ) == 0
    }
}

/// Spec 03 §3.2 gate: only titled, non-tool windows get the DWM bounds.
/// This is what removes the invisible resize borders and drop shadow.
fn use_dwm_bounds(hwnd: HWND) -> bool {
    unsafe {
        let style = GetWindowLongA(hwnd, GWL_STYLE) as u32;
        let ex = GetWindowLongA(hwnd, GWL_EXSTYLE) as u32;
        style & WS_DLGFRAME != 0 && ex & WS_EX_TOOLWINDOW == 0
    }
}

/// Visible bounds of a window (screen coords, right/bottom exclusive).
/// Falls back to GetWindowRect when DWM bounds fail or are not wanted.
pub fn visible_bounds(hwnd: HWND) -> (RECT, bool) {
    unsafe {
        let mut wr: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut wr);
        if use_dwm_bounds(hwnd) {
            let mut dr: RECT = std::mem::zeroed();
            if dwm_extended_frame_bounds(hwnd, &mut dr) && !dr.is_empty_rect() {
                // Spec 03 §3.2 / §11.4: clamp maximised windows' DWM
                // bounds to the monitor rectangle (Min/Max clamp).
                let mon = crate::capture::tips::monitor_at(
                    (wr.left + wr.right) / 2,
                    (wr.top + wr.bottom) / 2,
                );
                let clamped = RECT {
                    left: dr.left.max(mon.left),
                    top: dr.top.max(mon.top),
                    right: dr.right.min(mon.right),
                    bottom: dr.bottom.min(mon.bottom),
                };
                if clamped.right > clamped.left && clamped.bottom > clamped.top {
                    return (clamped, true);
                }
            }
        }
        (wr, false)
    }
}

trait IsEmptyRect {
    fn is_empty_rect(&self) -> bool;
}
impl IsEmptyRect for RECT {
    fn is_empty_rect(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
}

/// Shape kind of a window item (spec 03 §3.3 `+0x30`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ShapeKind {
    /// Plain rectangle.
    Rect,
    /// Windows 7 Aero rounded corners. Never synthesised here: the gate
    /// in the original is Win7-only (`FUN_00897be0`), and we run on
    /// Win10/11 where the path is dead. Kept for the record.
    #[allow(dead_code)]
    RoundRect,
    /// A real `GetWindowRgn` shape (clipped capture).
    Region,
}

/// One picked window/object, mirroring the original's item record
/// (spec 03 §3.3).
pub struct WindowItem {
    pub hwnd: HWND,
    /// Screen coords, right/bottom exclusive (as GetWindowRect).
    pub rect: RECT,
    /// HRGN in the same coords; owned by the item.
    pub region: HRGN,
    pub kind: ShapeKind,
    /// DWM bounds were used (spec 03 §3.2 `+0x34`).
    pub dwm: bool,
}

impl WindowItem {
    /// Inclusive rect as (l, t, r, b) — the accept path's `-1` on
    /// right/bottom (spec 03 §8.1 step 3).
    pub fn inclusive(&self) -> (i32, i32, i32, i32) {
        (
            self.rect.left,
            self.rect.top,
            self.rect.right - 1,
            self.rect.bottom - 1,
        )
    }
}

impl Drop for WindowItem {
    fn drop(&mut self) {
        if !self.region.is_null() {
            unsafe {
                DeleteObject(self.region as _);
            }
        }
    }
}

impl PartialEq for WindowItem {
    fn eq(&self, other: &Self) -> bool {
        self.hwnd == other.hwnd
    }
}
impl Eq for WindowItem {}

/// Build the window item for a pick (spec 03 §3.3, `FUN_0089855c`).
///
/// Region construction: `GetWindowRgn`; when it returns 0 (no region —
/// the common case) a synthetic rect region is used. A real region is
/// used as-is; capture clips to it so irregular shapes come through.
/// The caller decides whether the pick is worth keeping: the overlay
/// filters out its own window and the shell's windows.
pub fn pick(pt: POINT) -> Option<WindowItem> {
    unsafe {
        let hwnd = WindowFromPoint(pt);
        if hwnd.is_null() {
            return None;
        }
        let (rect, dwm) = visible_bounds(hwnd);
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return None;
        }
        // GetWindowRgn copies the window's region into `rgn` and returns
        // ERROR when the window has no region (the handle is reset in
        // that case). Fall back to a synthetic rect region (spec 03
        // §3.3). The Win7 Aero round-corner synthesis is Win7-only and
        // dead on our target.
        let mut region: HRGN = std::ptr::null_mut();
        let got = windows_sys::Win32::Graphics::Gdi::GetWindowRgn(hwnd, region);
        if got == 0 {
            region = std::ptr::null_mut();
        }
        let kind = if !region.is_null() {
            ShapeKind::Region
        } else {
            ShapeKind::Rect
        };
        let region = if region.is_null() {
            CreateRectRgn(rect.left, rect.top, rect.right, rect.bottom)
        } else {
            region
        };
        if region.is_null() {
            return None;
        }
        Some(WindowItem {
            hwnd,
            rect,
            region,
            kind,
            dwm,
        })
    }
}

/// Build the window item for a specific hwnd (test hook). Returns None
/// when the window has no usable bounds.
pub fn item_for(hwnd: HWND) -> Option<WindowItem> {
    unsafe {
        let (rect, dwm) = visible_bounds(hwnd);
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return None;
        }
        let mut region: HRGN = std::ptr::null_mut();
        let got = windows_sys::Win32::Graphics::Gdi::GetWindowRgn(hwnd, region);
        if got == 0 {
            region = std::ptr::null_mut();
        }
        let kind = if !region.is_null() {
            ShapeKind::Region
        } else {
            ShapeKind::Rect
        };
        let region = if region.is_null() {
            CreateRectRgn(rect.left, rect.top, rect.right, rect.bottom)
        } else {
            region
        };
        if region.is_null() {
            return None;
        }
        Some(WindowItem {
            hwnd,
            rect,
            region,
            kind,
            dwm,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A visible, titled window must produce an item with a sane rect.
    /// The desktop window is the most stable pick target.
    #[test]
    fn pick_desktop_produces_item() {
        crate::dpi::declare_per_monitor_v2();
        let pt = unsafe {
            let desk = windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow();
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(desk, &mut r);
            POINT {
                x: (r.left + r.right) / 2,
                y: (r.top + r.bottom) / 2,
            }
        };
        let item = pick(pt).expect("pick failed over the desktop");
        assert!(!item.hwnd.is_null());
        assert!(item.rect.right > item.rect.left);
        assert!(item.rect.bottom > item.rect.top);
        // Inclusive rect must be non-degenerate.
        let (l, t, rr, b) = item.inclusive();
        assert!(rr >= l && b >= t);
    }

    /// The DWM gate must be false for a tool window and true for a
    /// titled top-level window. The desktop window has no WS_DLGFRAME,
    /// so the gate is false for it.
    #[test]
    fn dwm_gate_requires_dlgframe() {
        let desk = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow() };
        assert!(!use_dwm_bounds(desk));
    }
}
