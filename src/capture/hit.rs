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

use std::collections::HashMap;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, HRGN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowLongA, GetWindowRect, GetWindowThreadProcessId, WindowFromPoint, GWL_EXSTYLE,
    GWL_STYLE, WS_DLGFRAME, WS_EX_TOOLWINDOW,
};

/// DWMWA_EXTENDED_FRAME_BOUNDS, loaded dynamically (dwmapi is always
/// present on Vista+; the fallback keeps 3.0 builds working).
type DwumGetAttrFn = unsafe extern "system" fn(HWND, i32, *mut std::ffi::c_void, u32) -> i32;

/// Resolve `DwmGetWindowAttribute` once per process instead of calling
/// `GetModuleHandleA` + `GetProcAddress` on every window bounds query.
fn dwm_get_window_attribute_fn() -> Option<DwumGetAttrFn> {
    static FN: OnceLock<Option<DwumGetAttrFn>> = OnceLock::new();
    *FN.get_or_init(|| unsafe {
        let lib =
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(c"dwmapi".as_ptr().cast());
        if lib.is_null() {
            return None;
        }
        let p = windows_sys::Win32::System::LibraryLoader::GetProcAddress(
            lib,
            c"DwmGetWindowAttribute".as_ptr().cast(),
        )?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            DwumGetAttrFn,
        >(p))
    })
}

fn dwm_extended_frame_bounds(hwnd: HWND, out: *mut RECT) -> bool {
    let Some(f) = dwm_get_window_attribute_fn() else {
        return false;
    };
    unsafe {
        // DWMWA_EXTENDED_FRAME_BOUNDS = 9
        f(
            hwnd,
            9,
            out as *mut std::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        ) == 0
    }
}

/// Cached per-HWND geometry queried once during a capture session.
#[derive(Clone, Copy)]
pub struct CachedBounds {
    /// Visible bounds (DWM extended frame bounds clamped to monitor, or raw `GetWindowRect`).
    pub rect: RECT,
    /// Whether DWM extended frame bounds were used.
    pub dwm: bool,
    /// Raw `GetWindowRect` result, reused when offsetting `GetWindowRgn`.
    pub window_rect: RECT,
}

/// Per-capture-session cache of Win32/DWM window attribute queries.
///
/// During overlay startup (`build_grid`), a 32x32 tile grid samples 2,000–12,000
/// desktop points that map to only ~10–30 distinct HWNDs. Caching `visible_bounds`
/// (which calls `GetWindowRect`, `GetWindowLongA`, `DwmGetWindowAttribute`, and
/// `MonitorFromPoint`/`GetMonitorInfoA`) and `is_own_process` (`GetWindowThreadProcessId`)
/// per HWND eliminates >99% of redundant syscalls during `build_grid`, hover, and
/// wheel-escalation ancestor walks.
#[derive(Default)]
pub struct WindowQueryCache {
    bounds: HashMap<usize, CachedBounds>,
    own_process: HashMap<usize, bool>,
    bounds_hits: usize,
    bounds_misses: usize,
    own_process_hits: usize,
    own_process_misses: usize,
}

impl WindowQueryCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear all cached entries (e.g. between capture sessions).
    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.bounds.clear();
        self.own_process.clear();
        self.bounds_hits = 0;
        self.bounds_misses = 0;
        self.own_process_hits = 0;
        self.own_process_misses = 0;
    }

    #[cfg(test)]
    pub fn bounds_stats(&self) -> (usize, usize) {
        (self.bounds_hits, self.bounds_misses)
    }

    #[cfg(test)]
    pub fn own_process_stats(&self) -> (usize, usize) {
        (self.own_process_hits, self.own_process_misses)
    }

    /// Query `visible_bounds` with an injectable provider (used by Win32 path
    /// and deterministic unit tests).
    pub fn visible_bounds_with<F>(&mut self, hwnd_key: usize, query: F) -> CachedBounds
    where
        F: FnOnce() -> CachedBounds,
    {
        if let Some(&cached) = self.bounds.get(&hwnd_key) {
            self.bounds_hits += 1;
            return cached;
        }
        self.bounds_misses += 1;
        let entry = query();
        self.bounds.insert(hwnd_key, entry);
        entry
    }

    /// Query `is_own_process` with an injectable provider.
    pub fn is_own_process_with<F>(&mut self, hwnd_key: usize, query: F) -> bool
    where
        F: FnOnce() -> bool,
    {
        if let Some(&cached) = self.own_process.get(&hwnd_key) {
            self.own_process_hits += 1;
            return cached;
        }
        self.own_process_misses += 1;
        let val = query();
        self.own_process.insert(hwnd_key, val);
        val
    }

    /// Cached visible bounds `(rect, dwm)` for `hwnd`.
    pub fn visible_bounds(&mut self, hwnd: HWND) -> (RECT, bool) {
        let entry = self.visible_bounds_with(hwnd as usize, || query_visible_bounds_entry(hwnd));
        (entry.rect, entry.dwm)
    }

    /// Cached check for whether `hwnd` belongs to the current process.
    pub fn is_own_process(&mut self, hwnd: HWND) -> bool {
        self.is_own_process_with(hwnd as usize, || unsafe {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            pid != 0 && pid == std::process::id()
        })
    }

    /// Build a [`WindowItem`] for `hwnd` using cached visible bounds and raw
    /// `GetWindowRect` coordinates.
    pub fn item_for(&mut self, hwnd: HWND) -> Option<WindowItem> {
        let entry = self.visible_bounds_with(hwnd as usize, || query_visible_bounds_entry(hwnd));
        item_from_cached_bounds(hwnd, entry)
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

fn query_visible_bounds_entry(hwnd: HWND) -> CachedBounds {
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
                    return CachedBounds {
                        rect: clamped,
                        dwm: true,
                        window_rect: wr,
                    };
                }
            }
        }
        CachedBounds {
            rect: wr,
            dwm: false,
            window_rect: wr,
        }
    }
}

/// Visible bounds of a window (screen coords, right/bottom exclusive).
/// Falls back to GetWindowRect when DWM bounds fail or are not wanted.
#[allow(dead_code)]
pub fn visible_bounds(hwnd: HWND) -> (RECT, bool) {
    let entry = query_visible_bounds_entry(hwnd);
    (entry.rect, entry.dwm)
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
        item_for(hwnd)
    }
}

/// Build the window item for a specific hwnd (test hook). Returns None
/// when the window has no usable bounds.
pub fn item_for(hwnd: HWND) -> Option<WindowItem> {
    let entry = query_visible_bounds_entry(hwnd);
    item_from_cached_bounds(hwnd, entry)
}

fn item_from_cached_bounds(hwnd: HWND, entry: CachedBounds) -> Option<WindowItem> {
    unsafe {
        let rect = entry.rect;
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return None;
        }
        // GetWindowRgn copies the window's region (in window-relative coords)
        // into an existing HRGN and returns ERROR (0) when the window has no
        // region. Fall back to a synthetic rect region (spec 03 §3.3).
        let rgn = CreateRectRgn(0, 0, 0, 0);
        let got = if !rgn.is_null() {
            windows_sys::Win32::Graphics::Gdi::GetWindowRgn(hwnd, rgn)
        } else {
            0
        };
        let (region, kind) = if got != 0 {
            windows_sys::Win32::Graphics::Gdi::OffsetRgn(
                rgn,
                entry.window_rect.left,
                entry.window_rect.top,
            );
            (rgn, ShapeKind::Region)
        } else {
            if !rgn.is_null() {
                DeleteObject(rgn as _);
            }
            (
                CreateRectRgn(rect.left, rect.top, rect.right, rect.bottom),
                ShapeKind::Rect,
            )
        };
        if region.is_null() {
            return None;
        }
        Some(WindowItem {
            hwnd,
            rect,
            region,
            kind,
            dwm: entry.dwm,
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

    #[test]
    fn window_query_cache_eliminates_redundant_grid_queries() {
        let mut cache = WindowQueryCache::new();
        let mut bounds_syscalls = 0usize;
        let mut pid_syscalls = 0usize;

        // Simulate a 1920x1080 grid (60x34 = 2,040 cells) across 10 distinct HWNDs.
        const CELLS: usize = 60 * 34;
        const DISTINCT_HWNDS: usize = 10;
        for cell in 0..CELLS {
            let hwnd_key = 0x1000 + (cell % DISTINCT_HWNDS) * 0x10;
            let own = cache.is_own_process_with(hwnd_key, || {
                pid_syscalls += 1;
                false
            });
            assert!(!own);
            let entry = cache.visible_bounds_with(hwnd_key, || {
                bounds_syscalls += 1;
                CachedBounds {
                    rect: RECT {
                        left: 10,
                        top: 20,
                        right: 810,
                        bottom: 620,
                    },
                    dwm: true,
                    window_rect: RECT {
                        left: 0,
                        top: 0,
                        right: 820,
                        bottom: 630,
                    },
                }
            });
            assert_eq!(entry.rect.right - entry.rect.left, 800);
            assert!(entry.dwm);
        }

        assert_eq!(bounds_syscalls, DISTINCT_HWNDS);
        assert_eq!(pid_syscalls, DISTINCT_HWNDS);
        assert_eq!(
            cache.bounds_stats(),
            (CELLS - DISTINCT_HWNDS, DISTINCT_HWNDS)
        );
        assert_eq!(
            cache.own_process_stats(),
            (CELLS - DISTINCT_HWNDS, DISTINCT_HWNDS)
        );

        // Clearing resets the session cache cleanly.
        cache.clear();
        assert_eq!(cache.bounds_stats(), (0, 0));
        assert_eq!(cache.own_process_stats(), (0, 0));
    }
}
