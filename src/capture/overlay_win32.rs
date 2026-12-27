//! Shared Win32 helpers used by capture overlay windows.
//!
//! Centralizes foreground activation, own-process window filtering, client-space
//! region offsetting, window hit-testing grids, and signed 16-bit `LPARAM`
//! pointer coordinate decoding so focus and multi-monitor fixes stay consistent
//! across all capture modes.

use std::mem;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, WAIT_OBJECT_0};
use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, OffsetRgn, HRGN, RGN_COPY};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, DispatchMessageW, GetForegroundWindow, GetWindowThreadProcessId,
    MsgWaitForMultipleObjects, PeekMessageW, SetForegroundWindow, TranslateMessage,
    WindowFromPoint, PM_REMOVE, QS_ALLINPUT,
};

use crate::capture::freeze::DesktopRect;
use crate::capture::hit::{self, WindowItem};

/// Window-grid tile size in px (spec 03 §3.4 grid index; the original's
/// tile is DPI-scaled, we use a fixed 32 — fine enough for hover, coarse
/// enough to build fast).
const GRID_TILE: i32 = 32;

/// Short bounded deadline for waiting on foreground activation after issuing
/// `SetForegroundWindow` + `BringWindowToTop`.
const FOREGROUND_WAIT_DEADLINE: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForegroundWaitOutcome {
    Done,
    Foreground,
    TimedOut,
}

/// Event-driven bounded wait for foreground activation.
///
/// Exits immediately when `is_done()` or `is_foreground()` becomes `true`, and
/// otherwise blocks via `wait_for_input(timeout_ms)` (backed by
/// `MsgWaitForMultipleObjects`) and drains queued messages until `deadline`
/// elapses.
fn wait_for_foreground_bounded(
    deadline: Duration,
    mut is_done: impl FnMut() -> bool,
    mut is_foreground: impl FnMut() -> bool,
    mut wait_for_input: impl FnMut(u32) -> bool,
    mut drain_messages: impl FnMut(),
) -> ForegroundWaitOutcome {
    let start = Instant::now();
    loop {
        if is_done() {
            return ForegroundWaitOutcome::Done;
        }
        if is_foreground() {
            return ForegroundWaitOutcome::Foreground;
        }
        let remaining = match deadline.checked_sub(start.elapsed()) {
            Some(rem) if !rem.is_zero() => rem,
            _ => return ForegroundWaitOutcome::TimedOut,
        };
        let timeout_ms = remaining.as_millis().clamp(1, u32::MAX as u128) as u32;
        if !wait_for_input(timeout_ms) {
            if is_done() {
                return ForegroundWaitOutcome::Done;
            }
            if is_foreground() {
                return ForegroundWaitOutcome::Foreground;
            }
            return ForegroundWaitOutcome::TimedOut;
        }
        drain_messages();
    }
}

/// Attach to the current foreground thread's input queue only for the duration
/// of `SetForegroundWindow` + `BringWindowToTop`, detaching immediately so a
/// hung foreground application cannot deadlock our UI thread during any wait
/// or message dispatch.
unsafe fn activate_foreground_once(hwnd: HWND) {
    let fg = GetForegroundWindow();
    if fg.is_null() || fg == hwnd {
        SetForegroundWindow(hwnd);
        BringWindowToTop(hwnd);
        return;
    }
    let fg_tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
    let my_tid = GetCurrentThreadId();
    let attached = fg_tid != 0 && fg_tid != my_tid && AttachThreadInput(my_tid, fg_tid, 1) != 0;
    SetForegroundWindow(hwnd);
    BringWindowToTop(hwnd);
    if attached {
        AttachThreadInput(my_tid, fg_tid, 0);
    }
}

/// Activate `hwnd` as the foreground window and wait up to
/// [`FOREGROUND_WAIT_DEADLINE`] for `GetForegroundWindow() == hwnd` or
/// `is_done()` to become `true`, pumping Unicode messages via
/// `MsgWaitForMultipleObjects` (`QS_ALLINPUT`) without busy-waiting.
///
/// When `skip_foreground_if_done` is `true`, foreground activation is skipped
/// if `is_done()` is `true` (e.g. Esc/`WM_CLOSE` arrived before or during the
/// message pump).
pub(crate) unsafe fn force_foreground(
    hwnd: HWND,
    skip_foreground_if_done: bool,
    is_done: impl Fn() -> bool,
) {
    if is_done() {
        if !skip_foreground_if_done {
            activate_foreground_once(hwnd);
        }
        return;
    }

    activate_foreground_once(hwnd);

    let outcome = wait_for_foreground_bounded(
        FOREGROUND_WAIT_DEADLINE,
        &is_done,
        || GetForegroundWindow() == hwnd,
        |timeout_ms| {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, timeout_ms, QS_ALLINPUT)
                == WAIT_OBJECT_0
        },
        || {
            let mut msg = mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
                if is_done() {
                    break;
                }
            }
        },
    );

    match outcome {
        ForegroundWaitOutcome::Foreground => {}
        ForegroundWaitOutcome::Done => {
            if !skip_foreground_if_done {
                activate_foreground_once(hwnd);
            }
        }
        ForegroundWaitOutcome::TimedOut => {
            if !skip_foreground_if_done || !is_done() {
                activate_foreground_once(hwnd);
            }
        }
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

    #[test]
    fn bounded_wait_exits_immediately_when_already_done() {
        let mut waited = false;
        let mut drained = false;
        let outcome = wait_for_foreground_bounded(
            FOREGROUND_WAIT_DEADLINE,
            || true,
            || false,
            |_| {
                waited = true;
                false
            },
            || drained = true,
        );
        assert_eq!(outcome, ForegroundWaitOutcome::Done);
        assert!(!waited);
        assert!(!drained);
    }

    #[test]
    fn bounded_wait_exits_immediately_when_already_foreground() {
        let mut waited = false;
        let mut drained = false;
        let outcome = wait_for_foreground_bounded(
            FOREGROUND_WAIT_DEADLINE,
            || false,
            || true,
            |_| {
                waited = true;
                false
            },
            || drained = true,
        );
        assert_eq!(outcome, ForegroundWaitOutcome::Foreground);
        assert!(!waited);
        assert!(!drained);
    }

    #[test]
    fn bounded_wait_exits_after_pumped_message_activates_or_cancels() {
        use std::cell::Cell;

        let fg_ready = Cell::new(false);
        let mut drains = 0usize;
        let outcome = wait_for_foreground_bounded(
            FOREGROUND_WAIT_DEADLINE,
            || false,
            || fg_ready.get(),
            |timeout_ms| {
                assert!(timeout_ms > 0 && timeout_ms <= 120);
                true
            },
            || {
                drains += 1;
                if drains == 2 {
                    fg_ready.set(true);
                }
            },
        );
        assert_eq!(outcome, ForegroundWaitOutcome::Foreground);
        assert_eq!(drains, 2);

        let done = Cell::new(false);
        let outcome_done = wait_for_foreground_bounded(
            FOREGROUND_WAIT_DEADLINE,
            || done.get(),
            || false,
            |_| true,
            || done.set(true),
        );
        assert_eq!(outcome_done, ForegroundWaitOutcome::Done);
    }

    #[test]
    fn bounded_wait_times_out_within_short_deadline() {
        let deadline = Duration::from_millis(30);
        let t0 = Instant::now();
        let outcome = wait_for_foreground_bounded(
            deadline,
            || false,
            || false,
            |timeout_ms| {
                std::thread::sleep(Duration::from_millis(u64::from(timeout_ms.min(5))));
                true
            },
            || {},
        );
        let elapsed = t0.elapsed();
        assert_eq!(outcome, ForegroundWaitOutcome::TimedOut);
        assert!(
            elapsed < Duration::from_millis(150),
            "bounded wait exceeded 150 ms: {elapsed:?}"
        );

        // Also verify immediate exit when wait_for_input reports WAIT_TIMEOUT (false).
        let mut drained = false;
        let outcome_wait_timeout = wait_for_foreground_bounded(
            FOREGROUND_WAIT_DEADLINE,
            || false,
            || false,
            |_| false,
            || drained = true,
        );
        assert_eq!(outcome_wait_timeout, ForegroundWaitOutcome::TimedOut);
        assert!(!drained);
    }
}
