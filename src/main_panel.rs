//! The floating capture panel (`TMainPanel` in the DFM).
//!
//! The original is a 309-px-wide borderless toolbar with a title row and a
//! single row of 16-px icons (the screenshots of 9.x/10.x show 309×75). The
//! prototype had only the tray icon and hotkeys, so a user whose hotkeys
//! conflict had no visible way to start a window, scrolling or magnifier
//! capture. This module draws that toolbar: Open, the six capture modes,
//! fixed region, magnifier, picker, Output and a More menu that exposes all
//! 23 `TBXToolbar2` commands.
//!
//! Commands are posted to the shell, which owns capture dispatch and the
//! preview loop; the panel never calls capture code on its own thread.

use std::mem;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, Ellipse as GdiEllipse, EndPaint,
    FillRect, GetDC, GetMonitorInfoW, InvalidateRect, LineTo, MonitorFromWindow, MoveToEx, Polygon,
    ReleaseDC, SelectObject, SetBkMode, SetTextColor, TextOutA, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PS_DOT, PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExA, DefWindowProcA, DestroyMenu, GetClientRect,
    GetCursorPos, GetWindowLongPtrA, GetWindowRect, KillTimer, LoadCursorA, MoveWindow,
    PostMessageA, RegisterClassExA, SetForegroundWindow, SetTimer, SetWindowLongPtrA, SetWindowPos,
    ShowWindow, TrackPopupMenu, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTCLIENT, IDC_ARROW,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOW,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_DESTROY, WM_DPICHANGED, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE,
    WM_LBUTTONUP, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSEXA, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::config::state::{load_panel_state, save_panel_state, PanelState, SavedDockEdge};
use crate::config::IconSize;
use crate::shell::WM_USER_FSC_PANEL;

/// Pure panel geometry derived from the icon tier (issue #14). Kept free of
/// Win32 handles so the layout can be unit-tested without a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelMetrics {
    pub panel_w: i32,
    pub panel_h: i32,
    pub header_h: i32,
    pub toolbar_top: i32,
    pub btn: i32,
    pub gap: i32,
    pub left: i32,
    pub icon: i32,
}

/// Derive every panel dimension from the icon tier. The `Small` tier
/// reproduces the baseline 309×60 panel, 23 px buttons and 16 px icons
/// exactly (PIPE-FLAG-001: default must not change the baseline look).
pub const fn panel_metrics(icon: IconSize) -> PanelMetrics {
    let icon = icon.pixels();
    let btn = icon + 7;
    let gap = 2;
    let left = 5;
    let header_h = 24;
    let toolbar_top = 26;
    // 12 visible buttons in one row; side/bottom margins match the baseline.
    let panel_w = left + TOOLBAR.len() as i32 * btn + (TOOLBAR.len() as i32 - 1) * gap + 6;
    let panel_h = toolbar_top + btn + 11;
    PanelMetrics {
        panel_w,
        panel_h,
        header_h,
        toolbar_top,
        btn,
        gap,
        left,
        icon,
    }
}

const fn scale_dpi(v: i32, dpi: i32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

/// Derive panel dimensions for an icon tier at `dpi` (96 = 100%). At 96 DPI
/// this is identical to [`panel_metrics`].
pub const fn panel_metrics_for_dpi(icon: IconSize, dpi: i32) -> PanelMetrics {
    let dpi = if dpi > 0 { dpi } else { 96 };
    let base = panel_metrics(icon);
    if dpi == 96 {
        return base;
    }
    let icon = scale_dpi(base.icon, dpi);
    let btn = scale_dpi(base.btn, dpi);
    let gap = scale_dpi(base.gap, dpi);
    let left = scale_dpi(base.left, dpi);
    let header_h = scale_dpi(base.header_h, dpi);
    let toolbar_top = scale_dpi(base.toolbar_top, dpi);
    let panel_w =
        left + TOOLBAR.len() as i32 * btn + (TOOLBAR.len() as i32 - 1) * gap + scale_dpi(6, dpi);
    let panel_h = toolbar_top + btn + scale_dpi(11, dpi);
    PanelMetrics {
        panel_w,
        panel_h,
        header_h,
        toolbar_top,
        btn,
        gap,
        left,
        icon,
    }
}

/// Tier the visible panel was created with. The panel is a single
/// process-wide instance, so one slot is enough; `wnd_proc` rebuilds the
/// layout from it without threading state through Win32 messages.
static ACTIVE_ICON: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// Per-window DPI for the floating panel, updated on creation and `WM_DPICHANGED`.
static ACTIVE_DPI: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(96);

pub fn active_dpi() -> i32 {
    let d = ACTIVE_DPI.load(std::sync::atomic::Ordering::Relaxed);
    if d > 0 {
        d
    } else {
        96
    }
}

fn active_metrics() -> PanelMetrics {
    let tier = active_tier();
    panel_metrics_for_dpi(tier, active_dpi())
}

/// Tier the visible panel currently follows. Reads the shared slot without
/// touching Win32, so the active tier can be asserted in tests.
pub fn active_tier() -> IconSize {
    IconSize::from_i8(ACTIVE_ICON.load(std::sync::atomic::Ordering::Relaxed) as i8)
        .unwrap_or_default()
}

/// Screen edge the floating panel is currently docked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockEdge {
    Top,
    Left,
    Right,
}

const TIMER_EDGE_HIDE: usize = 0xF5C1;
const EDGE_POLL_MS: u32 = 150;
/// Distance (px) from a work-area edge that snaps the panel into edge-hide.
const DOCK_SNAP_PX: i32 = 16;
/// Visible strip thickness (px) remaining on-screen when collapsed.
const DOCK_PEEK_PX: i32 = 3;
/// Consecutive polls outside the panel before collapsing (2 * 150 ms = 300 ms).
const DOCK_HIDE_DELAY_TICKS: u32 = 2;

#[derive(Debug, Default)]
struct DockState {
    edge: Option<DockEdge>,
    hidden: bool,
    dragging: bool,
    menu_open: bool,
    leave_ticks: u32,
}

static DOCK_STATE: Mutex<DockState> = Mutex::new(DockState {
    edge: None,
    hidden: false,
    dragging: false,
    menu_open: false,
    leave_ticks: 0,
});

/// Decide which edge (if any) a panel rectangle should snap to within `work`.
fn detect_dock_edge(rc: RECT, work: RECT) -> Option<DockEdge> {
    let d_top = (rc.top - work.top).abs();
    let d_left = (rc.left - work.left).abs();
    let d_right = (work.right - rc.right).abs();

    let mut best: Option<(i32, DockEdge)> = None;
    for (dist, edge) in [
        (d_top, DockEdge::Top),
        (d_left, DockEdge::Left),
        (d_right, DockEdge::Right),
    ] {
        if dist <= DOCK_SNAP_PX {
            match best {
                Some((best_dist, _)) if dist >= best_dist => {}
                _ => best = Some((dist, edge)),
            }
        }
    }
    best.map(|(_, edge)| edge)
}

/// Compute the target `(x, y)` origin for a docked panel in expanded or hidden state.
fn dock_origin(
    edge: DockEdge,
    hidden: bool,
    rc: RECT,
    work: RECT,
    panel_w: i32,
    panel_h: i32,
) -> (i32, i32) {
    match edge {
        DockEdge::Top => {
            let max_x = (work.right - panel_w).max(work.left);
            let x = rc.left.clamp(work.left, max_x);
            let y = if hidden {
                work.top - (panel_h - DOCK_PEEK_PX)
            } else {
                work.top
            };
            (x, y)
        }
        DockEdge::Left => {
            let max_y = (work.bottom - panel_h).max(work.top);
            let y = rc.top.clamp(work.top, max_y);
            let x = if hidden {
                work.left - (panel_w - DOCK_PEEK_PX)
            } else {
                work.left
            };
            (x, y)
        }
        DockEdge::Right => {
            let max_y = (work.bottom - panel_h).max(work.top);
            let y = rc.top.clamp(work.top, max_y);
            let x = if hidden {
                work.right - DOCK_PEEK_PX
            } else {
                work.right - panel_w
            };
            (x, y)
        }
    }
}

/// Whether the cursor hits the collapsed peek strip (with a small tolerance).
fn cursor_in_peek_zone(pt: POINT, edge: DockEdge, rc: RECT, work: RECT) -> bool {
    let pad = 2;
    match edge {
        DockEdge::Top => {
            pt.y <= work.top + DOCK_PEEK_PX + pad
                && pt.y >= work.top - pad
                && pt.x >= rc.left - pad
                && pt.x <= rc.right + pad
        }
        DockEdge::Left => {
            pt.x <= work.left + DOCK_PEEK_PX + pad
                && pt.x >= work.left - pad
                && pt.y >= rc.top - pad
                && pt.y <= rc.bottom + pad
        }
        DockEdge::Right => {
            pt.x >= work.right - DOCK_PEEK_PX - pad
                && pt.x <= work.right + pad
                && pt.y >= rc.top - pad
                && pt.y <= rc.bottom + pad
        }
    }
}

fn cursor_in_rect_with_margin(pt: POINT, rc: RECT, margin: i32) -> bool {
    pt.x >= rc.left - margin
        && pt.x <= rc.right + margin
        && pt.y >= rc.top - margin
        && pt.y <= rc.bottom + margin
}

fn work_area_for(hwnd: HWND) -> RECT {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !mon.is_null() {
            let mut info = MONITORINFO {
                cbSize: mem::size_of::<MONITORINFO>() as u32,
                rcMonitor: RECT::default(),
                rcWork: RECT::default(),
                dwFlags: 0,
            };
            if GetMonitorInfoW(mon, &mut info) != 0 {
                return info.rcWork;
            }
        }
        let sw = windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(0);
        let sh = windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(1);
        RECT {
            left: 0,
            top: 0,
            right: sw,
            bottom: sh,
        }
    }
}

fn move_panel_pos(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn poll_edge_hide(hwnd: HWND) {
    unsafe {
        if windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd) == 0 {
            return;
        }
    }
    let mut pt = POINT { x: 0, y: 0 };
    let mut rc = RECT::default();
    unsafe {
        if GetCursorPos(&mut pt) == 0 || GetWindowRect(hwnd, &mut rc) == 0 {
            return;
        }
    }
    let work = work_area_for(hwnd);
    let m = active_metrics();

    let action = {
        let Ok(mut st) = DOCK_STATE.lock() else {
            return;
        };
        if st.dragging || st.menu_open {
            return;
        }
        let Some(edge) = st.edge else {
            return;
        };
        if st.hidden {
            if cursor_in_peek_zone(pt, edge, rc, work) {
                st.hidden = false;
                st.leave_ticks = 0;
                Some((edge, false))
            } else {
                None
            }
        } else if cursor_in_rect_with_margin(pt, rc, 4) {
            st.leave_ticks = 0;
            None
        } else {
            st.leave_ticks = st.leave_ticks.saturating_add(1);
            if st.leave_ticks >= DOCK_HIDE_DELAY_TICKS {
                st.hidden = true;
                st.leave_ticks = 0;
                Some((edge, true))
            } else {
                None
            }
        }
    };

    if let Some((edge, hidden)) = action {
        let (x, y) = dock_origin(edge, hidden, rc, work, m.panel_w, m.panel_h);
        move_panel_pos(hwnd, x, y);
        persist_panel_state(hwnd);
    }
}

impl DockEdge {
    fn to_saved(self) -> SavedDockEdge {
        match self {
            Self::Top => SavedDockEdge::Top,
            Self::Left => SavedDockEdge::Left,
            Self::Right => SavedDockEdge::Right,
        }
    }

    fn from_saved(s: SavedDockEdge) -> Self {
        match s {
            SavedDockEdge::Top => Self::Top,
            SavedDockEdge::Left => Self::Left,
            SavedDockEdge::Right => Self::Right,
        }
    }
}

fn persist_panel_state(hwnd: HWND) {
    let mut rc = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return;
        }
    }
    let work = work_area_for(hwnd);
    let m = active_metrics();
    let (edge, hidden) = match DOCK_STATE.lock() {
        Ok(st) => (st.edge, st.hidden),
        Err(_) => return,
    };
    let (x, y) = if let Some(edge) = edge {
        // Always persist the expanded anchor origin so restoring onto a
        // resized monitor or different icon tier keeps the panel aligned.
        dock_origin(edge, false, rc, work, m.panel_w, m.panel_h)
    } else {
        (rc.left, rc.top)
    };
    let _ = save_panel_state(&PanelState {
        x: Some(x),
        y: Some(y),
        dock_edge: edge.map(DockEdge::to_saved),
        dock_hidden: edge.is_some() && hidden,
    });
}

fn work_area_for_point(x: i32, y: i32) -> RECT {
    unsafe {
        let mon = windows_sys::Win32::Graphics::Gdi::MonitorFromPoint(
            POINT { x, y },
            MONITOR_DEFAULTTONEAREST,
        );
        if !mon.is_null() {
            let mut info = MONITORINFO {
                cbSize: mem::size_of::<MONITORINFO>() as u32,
                rcMonitor: RECT::default(),
                rcWork: RECT::default(),
                dwFlags: 0,
            };
            if GetMonitorInfoW(mon, &mut info) != 0 {
                return info.rcWork;
            }
        }
        let sw = windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(0);
        let sh = windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(1);
        RECT {
            left: 0,
            top: 0,
            right: sw,
            bottom: sh,
        }
    }
}

fn restore_initial_placement(
    saved: PanelState,
    m: &PanelMetrics,
) -> (i32, i32, Option<DockEdge>, bool) {
    let sw = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(0) };
    let default_x = (sw - m.panel_w - 24).max(0);
    let default_y = 24;

    let (Some(sx), Some(sy)) = (saved.x, saved.y) else {
        return (default_x, default_y, None, false);
    };
    let work = work_area_for_point(sx + m.panel_w / 2, sy + m.panel_h / 2);
    let rc = RECT {
        left: sx,
        top: sy,
        right: sx + m.panel_w,
        bottom: sy + m.panel_h,
    };

    if let Some(edge) = saved.dock_edge.map(DockEdge::from_saved) {
        let hidden = saved.dock_hidden;
        let (x, y) = dock_origin(edge, hidden, rc, work, m.panel_w, m.panel_h);
        return (x, y, Some(edge), hidden);
    }

    let max_x = (work.right - m.panel_w).max(work.left);
    let max_y = (work.bottom - m.panel_h).max(work.top);
    (
        sx.clamp(work.left, max_x),
        sy.clamp(work.top, max_y),
        None,
        false,
    )
}

fn on_drag_finished(hwnd: HWND) {
    let mut rc = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return;
        }
    }
    let work = work_area_for(hwnd);
    let m = active_metrics();
    let new_edge = detect_dock_edge(rc, work);

    if let Ok(mut st) = DOCK_STATE.lock() {
        st.dragging = false;
        st.edge = new_edge;
        st.hidden = false;
        st.leave_ticks = 0;
    }

    if let Some(edge) = new_edge {
        let (x, y) = dock_origin(edge, false, rc, work, m.panel_w, m.panel_h);
        move_panel_pos(hwnd, x, y);
    }
    persist_panel_state(hwnd);
}

/// Re-apply a tier to the already-created panel: refresh the shared slot,
/// then resize/repaint the existing window so the new button size and panel
/// dimensions take effect without a restart (issue #22). A null HWND only
/// updates the slot, which keeps the call usable in headless tests.
pub fn apply_tier(hwnd: HWND, tier: IconSize) {
    ACTIVE_ICON.store(tier.as_i8() as i32, std::sync::atomic::Ordering::Relaxed);
    if hwnd.is_null() {
        return;
    }
    let m = panel_metrics_for_dpi(tier, active_dpi());
    unsafe {
        let mut rc = RECT::default();
        GetWindowRect(hwnd, &mut rc);
        let (x, y) = match DOCK_STATE.lock() {
            Ok(st) => {
                if let Some(edge) = st.edge {
                    let work = work_area_for(hwnd);
                    dock_origin(edge, st.hidden, rc, work, m.panel_w, m.panel_h)
                } else {
                    (rc.left, rc.top)
                }
            }
            Err(_) => (rc.left, rc.top),
        };
        // fRepaint=1 queues the repaint so the new metrics show this frame.
        MoveWindow(hwnd, x, y, m.panel_w, m.panel_h, 1);
    }
}

pub const CMD_WINDOW_OBJECT: i32 = 2;
pub const CMD_RECTANGLE: i32 = 3;
pub const CMD_SCROLLING: i32 = 6;
pub const CMD_MAGNIFIER: i32 = 1;
pub const CMD_ACTIVE_WINDOW: i32 = 20;
pub const CMD_OPEN_FILE: i32 = 10;
pub const CMD_FREEHAND: i32 = 4;
pub const CMD_FULL_SCREEN: i32 = 5;
pub const CMD_FIXED_REGION: i32 = 7;
pub const CMD_INTERVAL: i32 = 8;
pub const CMD_RECORDER: i32 = 9;
pub const CMD_FOCUS: i32 = 11;
pub const CMD_PICKER: i32 = 12;
pub const CMD_CROSSHAIR: i32 = 13;
pub const CMD_RULER: i32 = 14;
pub const CMD_REPEAT: i32 = 15;
pub const CMD_SCAN: i32 = 16;
pub const CMD_PDF: i32 = 17;
pub const CMD_JOIN: i32 = 18;
pub const CMD_DELAY: i32 = 21;
pub const CMD_OUTPUT: i32 = 22;
pub const CMD_SETTINGS: i32 = 23;
pub const CMD_EXIT: i32 = 99;
/// Panel-local command: open the 23-command overflow menu.
pub const CMD_MORE: i32 = 98;

pub struct Item {
    /// Resource key resolved through `i18n::t` at menu-build time.
    pub key: &'static str,
    pub cmd: i32,
    pub enabled: bool,
}

/// The 23 top-level commands of `TMainPanel.TBXToolbar2`, in DFM order.
/// The toolbar shows the common twelve; the rest live in the More menu so
/// the panel never invents a shorter command set than the original.
pub const ITEMS: &[Item] = &[
    Item {
        key: "cmd.open_file",
        cmd: CMD_OPEN_FILE,
        enabled: true,
    },
    Item {
        key: "cmd.active_window",
        cmd: CMD_ACTIVE_WINDOW,
        enabled: true,
    },
    Item {
        key: "cmd.window_object",
        cmd: CMD_WINDOW_OBJECT,
        enabled: true,
    },
    Item {
        key: "cmd.rectangle_region",
        cmd: CMD_RECTANGLE,
        enabled: true,
    },
    Item {
        key: "cmd.freehand_region",
        cmd: CMD_FREEHAND,
        enabled: true,
    },
    Item {
        key: "cmd.full_screen",
        cmd: CMD_FULL_SCREEN,
        enabled: true,
    },
    Item {
        key: "cmd.scrolling_window",
        cmd: CMD_SCROLLING,
        enabled: true,
    },
    Item {
        key: "cmd.fixed_region",
        cmd: CMD_FIXED_REGION,
        enabled: true,
    },
    Item {
        key: "cmd.interval_capture",
        cmd: CMD_INTERVAL,
        enabled: false,
    },
    Item {
        key: "cmd.recorder",
        cmd: CMD_RECORDER,
        enabled: false,
    },
    Item {
        key: "cmd.screen_focus",
        cmd: CMD_FOCUS,
        enabled: true,
    },
    Item {
        key: "cmd.magnifier",
        cmd: CMD_MAGNIFIER,
        enabled: true,
    },
    Item {
        key: "cmd.color_picker",
        cmd: CMD_PICKER,
        enabled: true,
    },
    Item {
        key: "cmd.crosshair",
        cmd: CMD_CROSSHAIR,
        enabled: true,
    },
    Item {
        key: "cmd.ruler",
        cmd: CMD_RULER,
        enabled: true,
    },
    Item {
        key: "cmd.repeat_last",
        cmd: CMD_REPEAT,
        enabled: true,
    },
    Item {
        key: "cmd.acquire_scanner",
        cmd: CMD_SCAN,
        enabled: false,
    },
    Item {
        key: "cmd.to_pdf",
        cmd: CMD_PDF,
        enabled: false,
    },
    Item {
        key: "cmd.join_images",
        cmd: CMD_JOIN,
        enabled: false,
    },
    Item {
        key: "cmd.delay_before",
        cmd: CMD_DELAY,
        enabled: true,
    },
    Item {
        key: "cmd.output",
        cmd: CMD_OUTPUT,
        enabled: true,
    },
    Item {
        key: "cmd.settings",
        cmd: CMD_SETTINGS,
        enabled: true,
    },
    Item {
        key: "cmd.exit",
        cmd: CMD_EXIT,
        enabled: true,
    },
];

/// One visible icon button. `cmd == 0` is a separator, `CMD_MORE` opens
/// the overflow menu, everything else is an `ITEMS` command.
const TOOLBAR: [i32; 12] = [
    CMD_OPEN_FILE,
    CMD_ACTIVE_WINDOW,
    CMD_WINDOW_OBJECT,
    CMD_RECTANGLE,
    CMD_FREEHAND,
    CMD_FULL_SCREEN,
    CMD_SCROLLING,
    CMD_FIXED_REGION,
    CMD_MAGNIFIER,
    CMD_PICKER,
    CMD_OUTPUT,
    CMD_MORE,
];

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | ((g as u32) << 8) | ((b as u32) << 16)
}

fn toolbar_rects(m: &PanelMetrics) -> Vec<(RECT, i32)> {
    TOOLBAR
        .iter()
        .enumerate()
        .map(|(i, cmd)| {
            let left = m.left + i as i32 * (m.btn + m.gap);
            (
                RECT {
                    left,
                    top: m.toolbar_top,
                    right: left + m.btn,
                    bottom: m.toolbar_top + m.btn,
                },
                *cmd,
            )
        })
        .collect()
}

fn enabled(cmd: i32) -> bool {
    match cmd {
        CMD_MORE => true,
        c => ITEMS.iter().any(|i| i.cmd == c && i.enabled),
    }
}

fn hit(x: i32, y: i32, m: &PanelMetrics) -> Option<i32> {
    if y < m.header_h {
        return None;
    }
    toolbar_rects(m)
        .into_iter()
        .find(|(r, cmd)| {
            enabled(*cmd) && (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
        })
        .map(|(_, cmd)| cmd)
}

fn title_button_width(m: &PanelMetrics) -> i32 {
    (m.header_h * 22 / 24).max(22)
}

fn title_hit(x: i32, y: i32, m: &PanelMetrics) -> Option<i32> {
    if y >= m.header_h {
        return None;
    }
    let btn_w = title_button_width(m);
    if x >= m.panel_w - btn_w {
        Some(CMD_EXIT)
    } else if x >= m.panel_w - btn_w * 2 {
        // Minimise is panel-local, not a capture command.
        Some(CMD_MORE + 1)
    } else {
        None
    }
}

unsafe fn line(hdc: *mut core::ffi::c_void, x0: i32, y0: i32, x1: i32, y1: i32) {
    MoveToEx(hdc, x0, y0, std::ptr::null_mut());
    LineTo(hdc, x1, y1);
}

/// Vector approximations of the DFM `ImageList1` glyphs, drawn at 16×16.
/// This keeps the panel crisp at 100/125/150 % without shipping a bitmap
/// that would have to be resampled.
unsafe fn icon(hdc: *mut core::ffi::c_void, cmd: i32, x: i32, y: i32, ink: u32) {
    let pen = CreatePen(PS_SOLID, 1, ink);
    let old = SelectObject(hdc, pen as *mut _);
    let hollow = windows_sys::Win32::Graphics::Gdi::GetStockObject(
        windows_sys::Win32::Graphics::Gdi::NULL_BRUSH,
    );
    let old_brush = SelectObject(hdc, hollow as *mut _);

    match cmd {
        CMD_OPEN_FILE => {
            // Folder with a rising arrow.
            let mut p = [
                POINT { x: x + 1, y: y + 5 },
                POINT { x: x + 6, y: y + 5 },
                POINT { x: x + 7, y: y + 3 },
                POINT {
                    x: x + 14,
                    y: y + 3,
                },
                POINT {
                    x: x + 14,
                    y: y + 13,
                },
                POINT {
                    x: x + 1,
                    y: y + 13,
                },
            ];
            Polygon(hdc, p.as_mut_ptr(), p.len() as i32);
            line(hdc, x + 8, y + 12, x + 8, y + 6);
            line(hdc, x + 8, y + 6, x + 5, y + 9);
            line(hdc, x + 8, y + 6, x + 11, y + 9);
        }
        CMD_ACTIVE_WINDOW | CMD_WINDOW_OBJECT => {
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, x + 1, y + 3, x + 14, y + 13);
            line(hdc, x + 1, y + 6, x + 14, y + 6);
            if cmd == CMD_ACTIVE_WINDOW {
                let blue = CreateSolidBrush(rgb(0, 80, 200));
                let b = SelectObject(hdc, blue as *mut _);
                windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, x + 2, y + 4, x + 13, y + 6);
                SelectObject(hdc, b);
                DeleteObject(blue as *mut _);
            } else {
                line(hdc, x + 2, y + 8, x + 5, y + 8);
                line(hdc, x + 2, y + 10, x + 5, y + 10);
            }
        }
        CMD_RECTANGLE => {
            let dot = CreatePen(PS_DOT, 1, ink);
            let oldp = SelectObject(hdc, dot as *mut _);
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, x + 1, y + 4, x + 14, y + 12);
            SelectObject(hdc, oldp);
            DeleteObject(dot as *mut _);
        }
        CMD_FREEHAND => {
            let mut p = [
                POINT {
                    x: x + 1,
                    y: y + 11,
                },
                POINT { x: x + 4, y: y + 6 },
                POINT { x: x + 7, y: y + 9 },
                POINT {
                    x: x + 11,
                    y: y + 3,
                },
                POINT {
                    x: x + 14,
                    y: y + 7,
                },
                POINT {
                    x: x + 12,
                    y: y + 12,
                },
                POINT {
                    x: x + 7,
                    y: y + 14,
                },
                POINT {
                    x: x + 3,
                    y: y + 12,
                },
                POINT {
                    x: x + 1,
                    y: y + 11,
                },
            ];
            windows_sys::Win32::Graphics::Gdi::Polyline(hdc, p.as_mut_ptr(), p.len() as i32);
        }
        CMD_FULL_SCREEN => {
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, x + 1, y + 3, x + 14, y + 13);
            line(hdc, x + 4, y + 6, x + 7, y + 6);
            line(hdc, x + 4, y + 6, x + 4, y + 9);
            line(hdc, x + 11, y + 10, x + 8, y + 10);
            line(hdc, x + 11, y + 10, x + 11, y + 7);
        }
        CMD_SCROLLING => {
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, x + 2, y + 1, x + 13, y + 14);
            for i in 0..3 {
                line(hdc, x + 4, y + 4 + i * 2, x + 11, y + 4 + i * 2);
            }
            line(hdc, x + 7, y + 10, x + 7, y + 12);
            line(hdc, x + 7, y + 12, x + 5, y + 10);
            line(hdc, x + 7, y + 12, x + 9, y + 10);
        }
        CMD_FIXED_REGION => {
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, x + 2, y + 3, x + 13, y + 13);
            line(hdc, x + 4, y + 5, x + 7, y + 5);
            line(hdc, x + 4, y + 5, x + 4, y + 8);
            line(hdc, x + 11, y + 11, x + 8, y + 11);
            line(hdc, x + 11, y + 11, x + 11, y + 8);
        }
        CMD_MAGNIFIER => {
            GdiEllipse(hdc, x + 2, y + 2, x + 11, y + 11);
            line(hdc, x + 10, y + 10, x + 14, y + 14);
        }
        CMD_PICKER => {
            line(hdc, x + 3, y + 13, x + 11, y + 5);
            line(hdc, x + 6, y + 8, x + 10, y + 12);
            line(hdc, x + 11, y + 5, x + 13, y + 3);
            line(hdc, x + 12, y + 2, x + 14, y + 4);
        }
        CMD_OUTPUT => {
            GdiEllipse(hdc, x + 1, y + 2, x + 14, y + 13);
            let w = CreateSolidBrush(rgb(255, 255, 255));
            let b = SelectObject(hdc, w as *mut _);
            GdiEllipse(hdc, x + 5, y + 7, x + 10, y + 11);
            SelectObject(hdc, b);
            DeleteObject(w as *mut _);
            for (dx, dy, c) in [
                (4, 5, rgb(220, 0, 0)),
                (8, 4, rgb(0, 140, 0)),
                (11, 7, rgb(0, 80, 200)),
                (9, 9, rgb(230, 180, 0)),
            ] {
                let br = CreateSolidBrush(c);
                let b = SelectObject(hdc, br as *mut _);
                GdiEllipse(hdc, x + dx - 1, y + dy - 1, x + dx + 1, y + dy + 1);
                SelectObject(hdc, b);
                DeleteObject(br as *mut _);
            }
        }
        CMD_MORE => {
            for i in 0..3 {
                let br = CreateSolidBrush(ink);
                let b = SelectObject(hdc, br as *mut _);
                GdiEllipse(hdc, x + 3 + i * 4, y + 7, x + 5 + i * 4, y + 9);
                SelectObject(hdc, b);
                DeleteObject(br as *mut _);
            }
        }
        _ => {
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, x + 3, y + 3, x + 13, y + 13);
        }
    }

    SelectObject(hdc, old_brush);
    SelectObject(hdc, old);
    DeleteObject(pen as *mut _);
}

fn paint(hwnd: HWND, m: &PanelMetrics, dpi: i32) {
    unsafe {
        let s = |v: i32| crate::capture::tips::scale(v, dpi);
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc);
        let hdc = GetDC(hwnd);
        if hdc.is_null() {
            return;
        }
        let bg = CreateSolidBrush(rgb(0xE8, 0xE8, 0xE8));
        FillRect(hdc, &rc, bg);
        DeleteObject(bg as *mut _);

        // Title row: silver gradient approximated with three bands.
        let band_h = (m.header_h / 3).max(1);
        for (i, c) in [0x00F4F4F4u32, 0x00E9E9E9, 0x00DCDCDC].iter().enumerate() {
            let top = i as i32 * band_h;
            let bottom = if i == 2 {
                m.header_h
            } else {
                (i as i32 + 1) * band_h
            };
            let band = RECT {
                left: 0,
                top,
                right: rc.right,
                bottom,
            };
            let br = CreateSolidBrush(*c);
            FillRect(hdc, &band, br);
            DeleteObject(br as *mut _);
        }
        let edge = CreateSolidBrush(rgb(0xA0, 0xA0, 0xA0));
        let line_rc = RECT {
            left: 0,
            top: m.header_h - 1,
            right: rc.right,
            bottom: m.header_h,
        };
        FillRect(hdc, &line_rc, edge);
        DeleteObject(edge as *mut _);

        // App mark: red/green triangle from the DFM icon.
        let red = CreateSolidBrush(rgb(0xD8, 0x10, 0x10));
        let old = SelectObject(hdc, red as *mut _);
        let mut tri = [
            POINT { x: s(7), y: s(18) },
            POINT { x: s(7), y: s(6) },
            POINT { x: s(17), y: s(10) },
        ];
        Polygon(hdc, tri.as_mut_ptr(), 3);
        SelectObject(hdc, old);
        DeleteObject(red as *mut _);
        let green = CreateSolidBrush(rgb(0x20, 0x90, 0x30));
        let old = SelectObject(hdc, green as *mut _);
        let mut tri = [
            POINT { x: s(7), y: s(18) },
            POINT { x: s(17), y: s(10) },
            POINT { x: s(14), y: s(19) },
        ];
        Polygon(hdc, tri.as_mut_ptr(), 3);
        SelectObject(hdc, old);
        DeleteObject(green as *mut _);

        let title_font = crate::win32_gdi::create_dpi_font(dpi, 13, 400, b"Segoe UI\0");
        let old_font = if !title_font.is_null() {
            SelectObject(hdc, title_font as *mut _)
        } else {
            std::ptr::null_mut()
        };
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, rgb(0x20, 0x20, 0x20));
        let title = b"FastStone Capture";
        let title_y = ((m.header_h - s(13)) / 2).max(1);
        TextOutA(hdc, s(22), title_y, title.as_ptr(), title.len() as i32);
        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
        if !title_font.is_null() {
            DeleteObject(title_font as *mut _);
        }

        // Minimise and close glyphs.
        let ink = CreatePen(PS_SOLID, s(1).max(1), rgb(0x30, 0x30, 0x30));
        let oldp = SelectObject(hdc, ink as *mut _);
        line(hdc, m.panel_w - s(36), s(12), m.panel_w - s(28), s(12));
        line(hdc, m.panel_w - s(17), s(9), m.panel_w - s(10), s(16));
        line(hdc, m.panel_w - s(10), s(9), m.panel_w - s(17), s(16));
        SelectObject(hdc, oldp);
        DeleteObject(ink as *mut _);

        for (i, (r, cmd)) in toolbar_rects(m).into_iter().enumerate() {
            let on = enabled(cmd);
            if on {
                let white = CreateSolidBrush(rgb(0xFF, 0xFF, 0xFF));
                FillRect(hdc, &r, white);
                DeleteObject(white as *mut _);
                let b = CreateSolidBrush(rgb(0xE0, 0xE0, 0xE0));
                let edge = RECT {
                    left: r.left,
                    top: r.bottom - 1,
                    right: r.right,
                    bottom: r.bottom,
                };
                FillRect(hdc, &edge, b);
                DeleteObject(b as *mut _);
            }
            let color = if on {
                rgb(0x20, 0x20, 0x20)
            } else {
                rgb(0xB0, 0xB0, 0xB0)
            };
            icon(
                hdc,
                cmd,
                r.left + (m.btn - m.icon) / 2,
                r.top + (m.btn - m.icon) / 2,
                color,
            );

            // Group separators after Open, Fixed and Picker.
            if matches!(i, 0 | 7 | 9) {
                let sep = CreateSolidBrush(rgb(0xC0, 0xC0, 0xC0));
                let x = r.right + (m.gap / 2);
                let sr = RECT {
                    left: x,
                    top: m.toolbar_top + 2,
                    right: x + 1,
                    bottom: m.toolbar_top + m.btn - 2,
                };
                FillRect(hdc, &sr, sep);
                DeleteObject(sep as *mut _);
            }
        }
        // Subtle outer border so the collapsed 3px peek strip stays visible
        // against light desktop/window backgrounds.
        let border_pen = CreatePen(PS_SOLID, 1, rgb(0x98, 0x98, 0x98));
        let old_bpen = SelectObject(hdc, border_pen as *mut _);
        let hollow = windows_sys::Win32::Graphics::Gdi::GetStockObject(
            windows_sys::Win32::Graphics::Gdi::NULL_BRUSH,
        );
        let old_bbrush = SelectObject(hdc, hollow as *mut _);
        windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, 0, 0, rc.right, rc.bottom);
        SelectObject(hdc, old_bbrush);
        SelectObject(hdc, old_bpen);
        DeleteObject(border_pen as *mut _);

        ReleaseDC(hwnd, hdc);
    }
}

fn show_more_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        for item in ITEMS {
            let flags = if item.enabled {
                MF_STRING
            } else {
                MF_STRING | MF_GRAYED
            };
            let label = crate::i18n::wide_nul(crate::i18n::t(item.key));
            AppendMenuW(menu, flags, item.cmd as usize, label.as_ptr());
            if item.cmd == CMD_FIXED_REGION || item.cmd == CMD_JOIN {
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            }
        }
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        if let Ok(mut st) = DOCK_STATE.lock() {
            st.menu_open = true;
            st.leave_ticks = 0;
        }
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        if let Ok(mut st) = DOCK_STATE.lock() {
            st.menu_open = false;
            st.leave_ticks = 0;
        }
        DestroyMenu(menu);
        if cmd != 0 {
            let parent = GetWindowLongPtrA(hwnd, GWLP_USERDATA) as HWND;
            if !parent.is_null() {
                PostMessageA(parent, WM_USER_FSC_PANEL, cmd as usize, hwnd as isize);
            }
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = mem::zeroed();
            BeginPaint(hwnd, &mut ps);
            let dpi = crate::capture::tips::window_dpi(hwnd);
            if dpi != active_dpi() {
                ACTIVE_DPI.store(dpi, std::sync::atomic::Ordering::Relaxed);
            }
            let m = panel_metrics_for_dpi(active_tier(), dpi);
            paint(hwnd, &m, dpi);
            EndPaint(hwnd, &ps);
            0
        }
        WM_DPICHANGED => {
            let new_dpi = (wp & 0xFFFF) as i32;
            let dpi = if new_dpi > 0 {
                new_dpi
            } else {
                crate::capture::tips::window_dpi(hwnd)
            };
            ACTIVE_DPI.store(dpi, std::sync::atomic::Ordering::Relaxed);
            let m = panel_metrics_for_dpi(active_tier(), dpi);
            let (x, y) = if lp != 0 {
                let suggested = *(lp as *const RECT);
                (suggested.left, suggested.top)
            } else {
                let mut wr = RECT::default();
                GetWindowRect(hwnd, &mut wr);
                (wr.left, wr.top)
            };
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                m.panel_w,
                m.panel_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            InvalidateRect(hwnd, std::ptr::null(), 1);
            0
        }
        m if m == WM_USER_FSC_PANEL => {
            // Forward panel commands posted directly to the panel HWND (e.g.
            // by automation/E2E harnesses) to the shell message window so they
            // are still handled while a nested Preview loop is running.
            let parent = GetWindowLongPtrA(hwnd, GWLP_USERDATA) as HWND;
            if !parent.is_null() {
                PostMessageA(parent, WM_USER_FSC_PANEL, wp, hwnd as isize);
            }
            0
        }
        WM_LBUTTONUP => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let m = active_metrics();
            if let Some(cmd) = title_hit(x, y, &m) {
                if cmd == CMD_EXIT {
                    let parent = GetWindowLongPtrA(hwnd, GWLP_USERDATA) as HWND;
                    if !parent.is_null() {
                        PostMessageA(parent, WM_USER_FSC_PANEL, CMD_EXIT as usize, hwnd as isize);
                    }
                } else {
                    ShowWindow(hwnd, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE);
                }
                return 0;
            }
            if let Some(cmd) = hit(x, y, &m) {
                if cmd == CMD_MORE {
                    show_more_menu(hwnd);
                } else {
                    let parent = GetWindowLongPtrA(hwnd, GWLP_USERDATA) as HWND;
                    if !parent.is_null() {
                        PostMessageA(parent, WM_USER_FSC_PANEL, cmd as usize, hwnd as isize);
                    }
                }
            }
            0
        }
        WM_NCHITTEST => {
            let x = ((lp & 0xFFFF) as i16) as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let mut wr = RECT::default();
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut wr);
            let cx = x - wr.left;
            let cy = y - wr.top;
            let m = active_metrics();
            if cy < m.header_h && cx < m.panel_w - title_button_width(&m) * 2 {
                windows_sys::Win32::UI::WindowsAndMessaging::HTCAPTION as LRESULT
            } else {
                HTCLIENT as LRESULT
            }
        }
        WM_ENTERSIZEMOVE => {
            if let Ok(mut st) = DOCK_STATE.lock() {
                st.dragging = true;
                st.hidden = false;
                st.leave_ticks = 0;
            }
            0
        }
        WM_EXITSIZEMOVE => {
            on_drag_finished(hwnd);
            0
        }
        WM_TIMER if wp == TIMER_EDGE_HIDE => {
            poll_edge_hide(hwnd);
            0
        }
        WM_DESTROY => {
            persist_panel_state(hwnd);
            KillTimer(hwnd, TIMER_EDGE_HIDE);
            0
        }
        _ => DefWindowProcA(hwnd, msg, wp, lp),
    }
}

/// Create the panel and show it at the upper-right of the primary work area.
pub fn create(parent: HWND, icon: IconSize) -> HWND {
    let saved = load_panel_state();
    let initial_dpi = unsafe {
        if let (Some(sx), Some(sy)) = (saved.x, saved.y) {
            crate::capture::tips::monitor_dpi_at(sx, sy)
        } else {
            crate::capture::tips::monitor_dpi_at(0, 0)
        }
    };
    ACTIVE_DPI.store(initial_dpi, std::sync::atomic::Ordering::Relaxed);
    let m = panel_metrics_for_dpi(icon, initial_dpi);
    ACTIVE_ICON.store(icon.as_i8() as i32, std::sync::atomic::Ordering::Relaxed);
    let class = b"FSCaptureMainPanel\0";
    let hinst = unsafe { GetModuleHandleA(std::ptr::null()) };
    let wc = WNDCLASSEXA {
        cbSize: mem::size_of::<WNDCLASSEXA>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: std::ptr::null_mut(),
        hCursor: unsafe { LoadCursorA(std::ptr::null_mut(), IDC_ARROW as *const u8) },
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr() as *const u8,
        hIconSm: std::ptr::null_mut(),
    };
    unsafe {
        RegisterClassExA(&wc);
    }
    let (x, y, edge, hidden) = restore_initial_placement(saved, &m);
    let hwnd = unsafe {
        CreateWindowExA(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr() as *const u8,
            b"FastStone Capture\0".as_ptr() as *const u8,
            WS_POPUP,
            x,
            y,
            m.panel_w,
            m.panel_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return hwnd;
    }
    unsafe {
        let actual_dpi = crate::capture::tips::window_dpi(hwnd);
        if actual_dpi != initial_dpi {
            ACTIVE_DPI.store(actual_dpi, std::sync::atomic::Ordering::Relaxed);
            let m2 = panel_metrics_for_dpi(icon, actual_dpi);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                m2.panel_w,
                m2.panel_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    if let Ok(mut st) = DOCK_STATE.lock() {
        *st = DockState {
            edge,
            hidden,
            dragging: false,
            menu_open: false,
            leave_ticks: 0,
        };
    }
    unsafe {
        SetWindowLongPtrA(hwnd, GWLP_USERDATA, parent as isize);
        SetTimer(hwnd, TIMER_EDGE_HIDE, EDGE_POLL_MS, None);
        ShowWindow(hwnd, SW_SHOW);
    }
    hwnd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_tier_matches_baseline_geometry() {
        // PIPE-FLAG-001: the Small tier must reproduce the baseline numbers
        // exactly (309×60 panel, 23 px buttons, 16 px icons).
        let m = panel_metrics(IconSize::Small);
        assert_eq!(m.panel_w, 309);
        assert_eq!(m.panel_h, 60);
        assert_eq!(m.btn, 23);
        assert_eq!(m.icon, 16);
        assert_eq!(m.gap, 2);
        assert_eq!(m.left, 5);
        assert_eq!(m.toolbar_top, 26);
        assert_eq!(m.header_h, 24);
    }

    #[test]
    fn panel_metrics_for_dpi_scales_cleanly_and_preserves_96_dpi_baseline() {
        let m96 = panel_metrics_for_dpi(IconSize::Small, 96);
        assert_eq!(m96, panel_metrics(IconSize::Small));

        let m144 = panel_metrics_for_dpi(IconSize::Small, 144);
        assert_eq!(m144.header_h, 36);
        assert!(m144.panel_w > m96.panel_w);
        assert!(m144.panel_h > m96.panel_h);

        let m192 = panel_metrics_for_dpi(IconSize::Small, 192);
        assert_eq!(m192.header_h, 48);
        assert_eq!(m192.panel_w, m96.panel_w * 2);
        assert_eq!(m192.panel_h, m96.panel_h * 2);
        assert_eq!(title_hit(m192.panel_w - 10, 10, &m192), Some(CMD_EXIT));
        assert_eq!(title_hit(m192.panel_w - 60, 10, &m192), Some(CMD_MORE + 1));
    }

    #[test]
    fn apply_tier_updates_shared_slot_without_a_window() {
        // Issue #22: a tier change refreshes the shared slot even when the
        // panel HWND is null (headless test path); active_metrics then read
        // the new tier on the next paint.
        apply_tier(std::ptr::null_mut(), IconSize::Large);
        assert_eq!(active_tier(), IconSize::Large);
    }

    #[test]
    fn toolbar_is_one_row_and_every_slot_is_distinct() {
        assert_eq!(TOOLBAR.len(), 12);
        for tier in IconSize::ALL {
            let m = panel_metrics(tier);
            let rs = toolbar_rects(&m);
            for (i, (a, _)) in rs.iter().enumerate() {
                assert!(a.right > a.left && a.bottom > a.top);
                assert!(
                    a.bottom <= m.panel_h,
                    "tier {tier:?} button {i} falls off the bottom"
                );
                assert!(
                    a.right <= m.panel_w,
                    "tier {tier:?} button {i} falls off the right"
                );
                for (j, (b, _)) in rs.iter().enumerate().skip(i + 1) {
                    let overlap = a.left < b.right
                        && b.left < a.right
                        && a.top < b.bottom
                        && b.top < a.bottom;
                    assert!(!overlap, "tier {tier:?} buttons {i} and {j} overlap");
                }
            }
        }
    }

    #[test]
    fn toolbar_covers_the_dfm_capture_modes_and_opens_overflow() {
        for tier in IconSize::ALL {
            let m = panel_metrics(tier);
            for (r, cmd) in toolbar_rects(&m) {
                let x = (r.left + r.right) / 2;
                let y = (r.top + r.bottom) / 2;
                assert_eq!(hit(x, y, &m), enabled(cmd).then_some(cmd));
            }
        }
        assert!(TOOLBAR.contains(&CMD_ACTIVE_WINDOW));
        assert!(TOOLBAR.contains(&CMD_WINDOW_OBJECT));
        assert!(TOOLBAR.contains(&CMD_RECTANGLE));
        assert!(TOOLBAR.contains(&CMD_SCROLLING));
        assert!(TOOLBAR.contains(&CMD_FULL_SCREEN));
        assert!(TOOLBAR.contains(&CMD_MAGNIFIER));
        assert!(TOOLBAR.contains(&CMD_MORE));
        assert_eq!(ITEMS.len(), 23, "TBXToolbar2 top-level commands");
    }

    #[test]
    fn title_buttons_are_not_draggable() {
        let m = panel_metrics(IconSize::Small);
        assert_eq!(title_hit(m.panel_w - 10, 10, &m), Some(CMD_EXIT));
        assert_eq!(title_hit(m.panel_w - 30, 10, &m), Some(CMD_MORE + 1));
        assert_eq!(title_hit(20, 10, &m), None);
        assert_eq!(hit(20, 10, &m), None, "title row is not a toolbar slot");
    }

    #[test]
    fn panel_grows_monotonically_and_icons_stay_inside_buttons() {
        let mut prev_w = 0;
        let mut prev_h = 0;
        for tier in IconSize::ALL {
            let m = panel_metrics(tier);
            assert!(m.panel_w >= prev_w, "panel width shrinks at {tier:?}");
            assert!(m.panel_h >= prev_h, "panel height shrinks at {tier:?}");
            prev_w = m.panel_w;
            prev_h = m.panel_h;
            // The icon box must sit centred inside its button with no overflow.
            assert!(m.icon <= m.btn, "icon {tier:?} wider than its button");
            let pad = (m.btn - m.icon) / 2;
            assert!(pad >= 0);
            for (r, _) in toolbar_rects(&m) {
                assert!(r.left + pad >= r.left);
                assert!(r.left + pad + m.icon <= r.right);
                assert!(r.top + pad + m.icon <= r.bottom);
            }
        }
        // XL: 12×39 buttons still fit a 1080p-width work area.
        let xl = panel_metrics(IconSize::XL);
        assert!(
            xl.panel_w < 900,
            "XL panel unreasonably wide: {}",
            xl.panel_w
        );
    }

    #[test]
    fn dock_edge_detection_and_origin_calculations() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let (pw, ph) = (309, 60);

        let top_rc = RECT {
            left: 500,
            top: 8,
            right: 500 + pw,
            bottom: 8 + ph,
        };
        assert_eq!(detect_dock_edge(top_rc, work), Some(DockEdge::Top));
        assert_eq!(
            dock_origin(DockEdge::Top, false, top_rc, work, pw, ph),
            (500, 0)
        );
        assert_eq!(
            dock_origin(DockEdge::Top, true, top_rc, work, pw, ph),
            (500, -(ph - DOCK_PEEK_PX))
        );

        let left_rc = RECT {
            left: 5,
            top: 200,
            right: 5 + pw,
            bottom: 200 + ph,
        };
        assert_eq!(detect_dock_edge(left_rc, work), Some(DockEdge::Left));
        assert_eq!(
            dock_origin(DockEdge::Left, true, left_rc, work, pw, ph),
            (-(pw - DOCK_PEEK_PX), 200)
        );

        let right_rc = RECT {
            left: 1920 - pw - 6,
            top: 200,
            right: 1920 - 6,
            bottom: 200 + ph,
        };
        assert_eq!(detect_dock_edge(right_rc, work), Some(DockEdge::Right));
        assert_eq!(
            dock_origin(DockEdge::Right, true, right_rc, work, pw, ph),
            (1920 - DOCK_PEEK_PX, 200)
        );

        let free_rc = RECT {
            left: 300,
            top: 300,
            right: 300 + pw,
            bottom: 300 + ph,
        };
        assert_eq!(detect_dock_edge(free_rc, work), None);

        let collapsed_top = RECT {
            left: 500,
            top: -(ph - DOCK_PEEK_PX),
            right: 500 + pw,
            bottom: DOCK_PEEK_PX,
        };
        assert!(cursor_in_peek_zone(
            POINT { x: 600, y: 1 },
            DockEdge::Top,
            collapsed_top,
            work
        ));
        assert!(!cursor_in_peek_zone(
            POINT { x: 600, y: 40 },
            DockEdge::Top,
            collapsed_top,
            work
        ));
    }
}
