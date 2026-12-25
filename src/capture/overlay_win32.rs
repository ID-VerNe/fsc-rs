//! Shared Win32 helpers used by capture overlay windows.
//!
//! Centralizes foreground activation, own-process window filtering, client-space
//! region offsetting, window hit-testing grids, and signed 16-bit `LPARAM`
//! pointer coordinate decoding so focus and multi-monitor fixes stay consistent
//! across all capture modes.

use std::mem;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT};
use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, OffsetRgn, HRGN, RGN_COPY};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageA, GetForegroundWindow, GetWindowThreadProcessId, PeekMessageA,
    SetForegroundWindow, TranslateMessage, WindowFromPoint,
};

use crate::capture::freeze::DesktopRect;
use crate::capture::hit::{self, WindowItem};

/// Window-grid tile size in px (spec 03 §3.4 grid index; the original's
/// tile is DPI-scaled, we use a fixed 32 — fine enough for hover, coarse
/// enough to build fast).
const GRID_TILE: i32 = 32;

/// Poll `WindowFromPoint` at the overlay's top-left corner (`d.left + 5, d.top + 5`)
/// until it returns `hwnd`, 1000 ms elapses, or `is_done()` becomes `true`,
/// pumping messages while attached to the foreground thread's input queue so
/// `SetForegroundWindow` succeeds.
///
/// When `skip_foreground_if_done` is `true`, `SetForegroundWindow(hwnd)` is
/// skipped if `is_done()` is `true` (e.g. Esc/`WM_CLOSE` arrived while pumping).
pub(crate) unsafe fn force_foreground(
    hwnd: HWND,
    d: DesktopRect,
    skip_foreground_if_done: bool,
    is_done: impl Fn() -> bool,
) {
    let fg = GetForegroundWindow();
    let fg_tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
    let my_tid = GetCurrentThreadId();
    if fg_tid != 0 && fg_tid != my_tid {
        AttachThreadInput(my_tid, fg_tid, 1);
    }

    let start = GetTickCount();
    let mut msg = mem::zeroed();
    loop {
        if is_done() {
            break;
        }
        let pt = POINT {
            x: d.left + 5,
            y: d.top + 5,
        };
        if WindowFromPoint(pt) == hwnd {
            break;
        }
        if GetTickCount().wrapping_sub(start) > 1000 {
            break;
        }
        if PeekMessageA(&mut msg, std::ptr::null_mut(), 0, 0, 1 /* PM_REMOVE */) != 0 {
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }
    }
    if !skip_foreground_if_done || !is_done() {
        SetForegroundWindow(hwnd);
    }

    if fg_tid != 0 && fg_tid != my_tid {
        AttachThreadInput(my_tid, fg_tid, 0);
    }
}

/// Return `true` if `hwnd` belongs to the current process.
pub(crate) unsafe fn is_own_process_window(hwnd: HWND) -> bool {
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    pid != 0 && pid == std::process::id()
}

/// Clone `region` (screen coords) and offset it into overlay client coords
/// (`(-desktop.left, -desktop.top)`) for negative-origin multi-monitor setups.
pub(crate) unsafe fn clone_region_to_client(region: HRGN, desktop: DesktopRect) -> HRGN {
    let tmp = CreateRectRgn(0, 0, 0, 0);
    CombineRgn(tmp, region, std::ptr::null_mut(), RGN_COPY);
    if desktop.left != 0 || desktop.top != 0 {
        OffsetRgn(tmp, -desktop.left, -desktop.top);
    }
    tmp
}

/// Precomputed window hit-testing grid over the virtual desktop (spec 03 §3.4).
///
/// Built while the overlay is still hidden, because once it is shown
/// `WindowFromPoint` returns the overlay itself at every point and hover would
/// never highlight anything. Cell index = `(y - top) / GRID_TILE * cols +
/// (x - left) / GRID_TILE`. Stores HWNDs only; the item record is rebuilt on
/// lookup via [`hit::WindowQueryCache`].
#[derive(Default)]
pub(crate) struct WindowGrid {
    cells: Vec<Option<HWND>>,
    cols: i32,
}

impl WindowGrid {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Build the window grid over `desktop`. Must run while `overlay_hwnd` is
    /// still hidden. Cells with no usable window get `None`.
    pub(crate) unsafe fn build(
        desktop: DesktopRect,
        overlay_hwnd: HWND,
        query_cache: &mut hit::WindowQueryCache,
    ) -> Self {
        let cols = (desktop.width + GRID_TILE - 1) / GRID_TILE;
        let rows = (desktop.height + GRID_TILE - 1) / GRID_TILE;
        let mut cells = vec![None; (cols * rows) as usize];
        for ry in 0..rows {
            for rx in 0..cols {
                // Cell centre in screen coords.
                let cx = desktop.left + rx * GRID_TILE + GRID_TILE / 2;
                let cy = desktop.top + ry * GRID_TILE + GRID_TILE / 2;
                let pt = POINT { x: cx, y: cy };
                let hwnd = WindowFromPoint(pt);
                if hwnd.is_null() || hwnd == overlay_hwnd || query_cache.is_own_process(hwnd) {
                    continue;
                }
                // Only keep windows with usable bounds (the pick gate).
                let (rect, _) = query_cache.visible_bounds(hwnd);
                if rect.right > rect.left && rect.bottom > rect.top {
                    cells[(ry * cols + rx) as usize] = Some(hwnd);
                }
            }
        }
        Self { cells, cols }
    }

    /// Look up the precomputed grid cell's HWND at screen point `(sx, sy)`.
    pub(crate) fn hwnd_at(&self, desktop: DesktopRect, sx: i32, sy: i32) -> Option<HWND> {
        if sx < desktop.left || sy < desktop.top {
            return None;
        }
        let rx = (sx - desktop.left) / GRID_TILE;
        let ry = (sy - desktop.top) / GRID_TILE;
        if rx >= self.cols {
            return None;
        }
        let idx = (ry * self.cols + rx) as usize;
        self.cells.get(idx).copied().flatten()
    }

    /// Deduplicated non-empty HWNDs in grid scan order (for Tab cycling).
    pub(crate) fn unique_targets(&self) -> Vec<HWND> {
        let mut out = Vec::new();
        for item in self.cells.iter().flatten() {
            if !out.contains(item) {
                out.push(*item);
            }
        }
        out
    }

    /// Resolve the object under a screen point via the precomputed grid.
    pub(crate) fn pick_object(
        &self,
        desktop: DesktopRect,
        sx: i32,
        sy: i32,
        query_cache: &mut hit::WindowQueryCache,
    ) -> Option<WindowItem> {
        let hwnd = self.hwnd_at(desktop, sx, sy)?;
        query_cache.item_for(hwnd)
    }
}

/// Extract the signed 16-bit low word (`x` coordinate) from a Win32 `LPARAM`.
pub(crate) fn loword_i16(lp: LPARAM) -> i32 {
    (lp as usize & 0xFFFF) as u16 as i16 as i32
}

/// Extract the signed 16-bit high word (`y` coordinate) from a Win32 `LPARAM`.
pub(crate) fn hiword_i16(lp: LPARAM) -> i32 {
    ((lp as usize >> 16) & 0xFFFF) as u16 as i16 as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack_lparam(x: i16, y: i16) -> LPARAM {
        let lo = (x as u16) as usize;
        let hi = ((y as u16) as usize) << 16;
        (lo | hi) as LPARAM
    }

    #[test]
    fn loword_hiword_decode_positive_and_zero_coords() {
        assert_eq!(loword_i16(pack_lparam(0, 0)), 0);
        assert_eq!(hiword_i16(pack_lparam(0, 0)), 0);

        let lp = pack_lparam(1920, 1080);
        assert_eq!(loword_i16(lp), 1920);
        assert_eq!(hiword_i16(lp), 1080);
    }

    #[test]
    fn loword_hiword_decode_negative_multimonitor_coords() {
        let lp = pack_lparam(-1920, -1080);
        assert_eq!(loword_i16(lp), -1920);
        assert_eq!(hiword_i16(lp), -1080);

        let neg_one = pack_lparam(-1, -1);
        assert_eq!(loword_i16(neg_one), -1);
        assert_eq!(hiword_i16(neg_one), -1);
    }

    #[test]
    fn loword_hiword_decode_i16_boundaries_and_mixed_signs() {
        let bounds = pack_lparam(i16::MIN, i16::MAX);
        assert_eq!(loword_i16(bounds), i16::MIN as i32);
        assert_eq!(hiword_i16(bounds), i16::MAX as i32);

        let swapped = pack_lparam(i16::MAX, i16::MIN);
        assert_eq!(loword_i16(swapped), i16::MAX as i32);
        assert_eq!(hiword_i16(swapped), i16::MIN as i32);

        let mixed = pack_lparam(-256, 512);
        assert_eq!(loword_i16(mixed), -256);
        assert_eq!(hiword_i16(mixed), 512);
    }

    #[test]
    fn window_grid_hwnd_at_handles_negative_origin_and_bounds() {
        let desktop = DesktopRect {
            left: -1920,
            top: -1080,
            width: 64,
            height: 64,
        };
        let hwnd_a = 0x1001usize as HWND;
        let hwnd_b = 0x2002usize as HWND;
        let grid = WindowGrid {
            cols: 2,
            cells: vec![Some(hwnd_a), None, None, Some(hwnd_b)],
        };

        // Top-left cell on negative-origin monitor.
        assert_eq!(grid.hwnd_at(desktop, -1920, -1080), Some(hwnd_a));
        assert_eq!(grid.hwnd_at(desktop, -1889, -1049), Some(hwnd_a));
        // Empty cell (1, 0).
        assert_eq!(grid.hwnd_at(desktop, -1888, -1080), None);
        // Bottom-right cell (1, 1).
        assert_eq!(grid.hwnd_at(desktop, -1888, -1048), Some(hwnd_b));
        // Out of bounds (left, top, right, bottom).
        assert_eq!(grid.hwnd_at(desktop, -1921, -1080), None);
        assert_eq!(grid.hwnd_at(desktop, -1920, -1081), None);
        assert_eq!(grid.hwnd_at(desktop, -1856, -1080), None);
        assert_eq!(grid.hwnd_at(desktop, -1920, -1016), None);
    }
}
