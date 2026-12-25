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

use crate::capture::freeze::DesktopRect;

/// DWMWA_EXTENDED_FRAME_BOUNDS, loaded dynamically (dwmapi is always
/// present on Vista+; the fallback keeps 3.0 builds working).
type DwumGetAttrFn = unsafe extern "system" fn(HWND, i32, *mut std::ffi::c_void, u32) -> i32;

fn dwm_get_window_attribute() -> Option<DwumGetAttrFn> {
    static DWM_GET_WINDOW_ATTRIBUTE: OnceLock<Option<DwumGetAttrFn>> = OnceLock::new();
    *DWM_GET_WINDOW_ATTRIBUTE.get_or_init(|| unsafe {
        let lib = windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(
            b"dwmapi\0".as_ptr() as *const u8
        );
        if lib.is_null() {
            return None;
        }
        let p = windows_sys::Win32::System::LibraryLoader::GetProcAddress(
            lib,
            b"DwmGetWindowAttribute\0".as_ptr() as *const u8,
        )?;
        let f: DwumGetAttrFn = std::mem::transmute(p);
        Some(f)
    })
}

fn dwm_extended_frame_bounds(hwnd: HWND, out: *mut RECT) -> bool {
    let Some(f) = dwm_get_window_attribute() else {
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
        item_for(hwnd)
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
            let mut wr: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut wr);
            windows_sys::Win32::Graphics::Gdi::OffsetRgn(rgn, wr.left, wr.top);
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
            dwm,
        })
    }
}

/// Returns true if `hwnd` belongs to our own process (our overlay, main
/// panel, hidden shell, etc.) so overlays skip only our own windows and
/// never the user's active foreground window.
pub unsafe fn is_own_process_window(hwnd: HWND) -> bool {
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    pid != 0 && pid == std::process::id()
}

/// Build a `tile`-spaced window grid over `desktop`, memoizing own-process
/// and visible-bounds queries per `HWND` for the duration of this scan.
///
/// Returns `(cols, grid)` where `grid[(ry * cols + rx) as usize]` is
/// `Some(hwnd)` when the window at that tile's centre is external (not null,
/// not `skip_hwnd`, not owned by our process) and has non-empty visible bounds.
pub fn build_window_grid_with<FPoint, FOwn, FBounds>(
    desktop: DesktopRect,
    tile: i32,
    skip_hwnd: HWND,
    mut window_from_point: FPoint,
    mut is_own_process: FOwn,
    mut visible_bounds_fn: FBounds,
) -> (i32, Vec<Option<HWND>>)
where
    FPoint: FnMut(POINT) -> HWND,
    FOwn: FnMut(HWND) -> bool,
    FBounds: FnMut(HWND) -> (RECT, bool),
{
    if tile <= 0 || desktop.width <= 0 || desktop.height <= 0 {
        return (0, Vec::new());
    }
    let cols = (desktop.width + tile - 1) / tile;
    let rows = (desktop.height + tile - 1) / tile;
    let mut grid = vec![None; (cols * rows) as usize];
    // Scoped to a single build_grid scan so stale geometry never leaks across captures.
    let mut cache: HashMap<HWND, Option<RECT>> = HashMap::new();
    for ry in 0..rows {
        for rx in 0..cols {
            // Cell centre in screen coords.
            let cx = desktop.left + rx * tile + tile / 2;
            let cy = desktop.top + ry * tile + tile / 2;
            let hwnd = window_from_point(POINT { x: cx, y: cy });
            if hwnd.is_null() || hwnd == skip_hwnd {
                continue;
            }
            let bounds = *cache.entry(hwnd).or_insert_with(|| {
                if is_own_process(hwnd) {
                    return None;
                }
                let (rect, _) = visible_bounds_fn(hwnd);
                if rect.right > rect.left && rect.bottom > rect.top {
                    Some(rect)
                } else {
                    None
                }
            });
            if bounds.is_some() {
                grid[(ry * cols + rx) as usize] = Some(hwnd);
            }
        }
    }
    (cols, grid)
}

/// Build the window grid over `desktop` while the overlay is still hidden:
/// once shown, `WindowFromPoint` returns the overlay at every point.
/// Cells with no usable external window get `None`.
pub unsafe fn build_window_grid(
    desktop: DesktopRect,
    tile: i32,
    skip_hwnd: HWND,
) -> (i32, Vec<Option<HWND>>) {
    build_window_grid_with(
        desktop,
        tile,
        skip_hwnd,
        |pt| WindowFromPoint(pt),
        |hwnd| is_own_process_window(hwnd),
        visible_bounds,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_hwnd(id: usize) -> HWND {
        id as HWND
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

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
    fn build_window_grid_caches_per_hwnd_and_matches_uncached() {
        let desktop = DesktopRect {
            left: -1920,
            top: -100,
            width: 320,
            height: 192,
        };
        let tile = 32;
        let skip_hwnd = fake_hwnd(1);
        let own_hwnd = fake_hwnd(2);
        let empty_hwnd = fake_hwnd(3);
        let win_a = fake_hwnd(10);
        let win_b = fake_hwnd(11);

        let window_at = |pt: POINT| -> HWND {
            let rx = (pt.x - desktop.left) / tile;
            let ry = (pt.y - desktop.top) / tile;
            match (rx, ry) {
                (0, _) => std::ptr::null_mut(),
                (1, _) => skip_hwnd,
                (2, _) => own_hwnd,
                (3, _) => empty_hwnd,
                (x, _) if x < 7 => win_a,
                _ => win_b,
            }
        };
        let is_own = |hwnd: HWND| hwnd == own_hwnd;
        let bounds_of = |hwnd: HWND| -> (RECT, bool) {
            if hwnd == empty_hwnd {
                (rect(10, 10, 10, 50), false)
            } else {
                (rect(0, 0, 200, 100), true)
            }
        };

        // Uncached reference scan.
        let expected_cols = (desktop.width + tile - 1) / tile;
        let expected_rows = (desktop.height + tile - 1) / tile;
        let mut expected_grid = vec![None; (expected_cols * expected_rows) as usize];
        for ry in 0..expected_rows {
            for rx in 0..expected_cols {
                let pt = POINT {
                    x: desktop.left + rx * tile + tile / 2,
                    y: desktop.top + ry * tile + tile / 2,
                };
                let hwnd = window_at(pt);
                if hwnd.is_null() || hwnd == skip_hwnd || is_own(hwnd) {
                    continue;
                }
                let (r, _) = bounds_of(hwnd);
                if r.right > r.left && r.bottom > r.top {
                    expected_grid[(ry * expected_cols + rx) as usize] = Some(hwnd);
                }
            }
        }

        let mut own_calls: HashMap<HWND, usize> = HashMap::new();
        let mut bounds_calls: HashMap<HWND, usize> = HashMap::new();
        let (cols, grid) = build_window_grid_with(
            desktop,
            tile,
            skip_hwnd,
            window_at,
            |hwnd| {
                *own_calls.entry(hwnd).or_insert(0) += 1;
                is_own(hwnd)
            },
            |hwnd| {
                *bounds_calls.entry(hwnd).or_insert(0) += 1;
                bounds_of(hwnd)
            },
        );

        assert_eq!(cols, expected_cols);
        assert_eq!(grid, expected_grid);

        // Null and skip_hwnd are filtered before any per-HWND query.
        assert!(!own_calls.contains_key(&std::ptr::null_mut()));
        assert!(!own_calls.contains_key(&skip_hwnd));
        assert!(!bounds_calls.contains_key(&std::ptr::null_mut()));
        assert!(!bounds_calls.contains_key(&skip_hwnd));

        // Own-process window is checked once and never queries visible_bounds.
        assert_eq!(own_calls.get(&own_hwnd), Some(&1));
        assert!(!bounds_calls.contains_key(&own_hwnd));

        // Each unique external HWND (whether empty or valid bounds) is queried once.
        for hwnd in [empty_hwnd, win_a, win_b] {
            assert_eq!(own_calls.get(&hwnd), Some(&1));
            assert_eq!(bounds_calls.get(&hwnd), Some(&1));
        }
    }

    #[test]
    fn build_window_grid_12000_tiles_reduces_lookups_to_unique_windows() {
        let desktop = DesktopRect {
            left: 0,
            top: 0,
            width: 7680,
            height: 1600,
        };
        let tile = 32;
        let skip_hwnd = fake_hwnd(1);
        let windows: [HWND; 10] = std::array::from_fn(|i| fake_hwnd(100 + i));

        let mut own_calls = 0usize;
        let mut bounds_calls = 0usize;
        let (cols, grid) = build_window_grid_with(
            desktop,
            tile,
            skip_hwnd,
            |pt| {
                let band = ((pt.x / (desktop.width / 10)) as usize).min(windows.len() - 1);
                windows[band]
            },
            |_| {
                own_calls += 1;
                false
            },
            |_| {
                bounds_calls += 1;
                (rect(0, 0, 768, 1600), true)
            },
        );

        assert_eq!(cols, 240);
        assert_eq!(grid.len(), 12_000);
        assert_eq!(own_calls, 10);
        assert_eq!(bounds_calls, 10);
        assert!(grid.iter().all(|cell| cell.is_some()));
    }
}
