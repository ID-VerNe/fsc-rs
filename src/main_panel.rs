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

use std::cell::RefCell;
use std::mem;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreatePen, CreateSolidBrush, DeleteObject, Ellipse as GdiEllipse,
    EndPaint, FillRect, GetDC, GetMonitorInfoW, GetSysColor, InvalidateRect, LineTo,
    MonitorFromWindow, MoveToEx, Polygon, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    COLOR_HIGHLIGHT, COLOR_WINDOW, COLOR_WINDOWFRAME, COLOR_WINDOWTEXT, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PS_DOT, PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, RegisterHotKey, SetFocus, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, VK_APPS, VK_ESCAPE, VK_F10, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExA, DefWindowProcA, DestroyMenu, GetClientRect,
    GetCursorPos, GetWindowLongPtrA, GetWindowRect, KillTimer, LoadCursorA, MoveWindow,
    PostMessageA, RegisterClassExA, SetForegroundWindow, SetTimer, SetWindowLongPtrA, SetWindowPos,
    ShowWindow, SystemParametersInfoW, TrackPopupMenu, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA,
    HTCLIENT, IDC_ARROW, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, SPI_GETHIGHCONTRAST,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_CONTEXTMENU, WM_DESTROY, WM_DPICHANGED, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_GETOBJECT,
    WM_HOTKEY, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONUP, WM_NCHITTEST, WM_PAINT, WM_SETFOCUS,
    WM_SYSCOLORCHANGE, WM_TIMER, WNDCLASSEXA, WS_EX_TOPMOST, WS_POPUP,
};

use crate::a11y::{self, A11yAction, ControlRole, NodeId, NodeInfo, TreeSnapshot};
use crate::config::state::{load_panel_state, save_panel_state, PanelState, SavedDockEdge};
use crate::config::IconSize;
use crate::dpi::{scale_i32, window_dpi, BASE_DPI, MIN_TARGET_PX};
use crate::shell::WM_USER_FSC_PANEL;
use crate::ui_focus::{draw_focus_ring, FocusList};

/// Pure panel geometry derived from the icon tier and window DPI (issue #14).
/// Kept free of Win32 handles so the layout can be unit-tested without a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelMetrics {
    pub panel_w: i32,
    pub panel_h: i32,
    pub header_h: i32,
    pub title_btn_w: i32,
    pub toolbar_top: i32,
    pub btn: i32,
    pub gap: i32,
    pub left: i32,
    pub icon: i32,
    pub dpi: u32,
}

/// Derive every panel dimension from the icon tier at 96 DPI (100% scale).
/// Enforces WCAG 2.2 SC 2.5.8 minimum 24×24 logical px pointer targets for
/// all toolbar buttons and titlebar controls.
#[cfg(test)]
pub const fn panel_metrics(icon: IconSize) -> PanelMetrics {
    panel_metrics_for_dpi(icon, BASE_DPI)
}

/// Derive every panel dimension from the icon tier scaled to `dpi`.
pub const fn panel_metrics_for_dpi(icon: IconSize, dpi: u32) -> PanelMetrics {
    let eff_dpi = if dpi == 0 { BASE_DPI } else { dpi };
    let icon_logical = icon.pixels();
    let raw_btn = icon_logical + 7;
    let btn_logical = if raw_btn < MIN_TARGET_PX {
        MIN_TARGET_PX
    } else {
        raw_btn
    };
    let gap_logical = 2;
    let left_logical = 5;
    let right_logical = 6;
    let header_h_logical = MIN_TARGET_PX;
    let title_btn_w_logical = MIN_TARGET_PX;
    let toolbar_top_logical = header_h_logical + 2;
    let bottom_logical = 11;

    let icon_px = scale_i32(icon_logical, eff_dpi);
    let btn = scale_i32(btn_logical, eff_dpi);
    let raw_gap = scale_i32(gap_logical, eff_dpi);
    let gap = if raw_gap < 1 { 1 } else { raw_gap };
    let left = scale_i32(left_logical, eff_dpi);
    let right = scale_i32(right_logical, eff_dpi);
    let header_h = scale_i32(header_h_logical, eff_dpi);
    let title_btn_w = scale_i32(title_btn_w_logical, eff_dpi);
    let toolbar_top = scale_i32(toolbar_top_logical, eff_dpi);
    let bottom = scale_i32(bottom_logical, eff_dpi);

    // 12 visible buttons in one row.
    let panel_w = left + TOOLBAR.len() as i32 * btn + (TOOLBAR.len() as i32 - 1) * gap + right;
    let panel_h = toolbar_top + btn + bottom;
    PanelMetrics {
        panel_w,
        panel_h,
        header_h,
        title_btn_w,
        toolbar_top,
        btn,
        gap,
        left,
        icon: icon_px,
        dpi: eff_dpi,
    }
}

/// Tier the visible panel was created with. The panel is a single
/// process-wide instance, so one slot is enough; `wnd_proc` rebuilds the
/// layout from it without threading state through Win32 messages.
static ACTIVE_ICON: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

thread_local! {
    static PANEL_TOOLTIP: RefCell<(crate::win32_tooltip::TooltipHost, Option<crate::i18n::Lang>)> =
        const { RefCell::new((crate::win32_tooltip::TooltipHost::empty(), None)) };
}

fn active_metrics_for_hwnd(hwnd: HWND) -> PanelMetrics {
    panel_metrics_for_dpi(active_tier(), window_dpi(hwnd))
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
const HOTKEY_REVEAL_PANEL: i32 = 0xF5C2;
const EDGE_POLL_MS: u32 = 150;
/// Standard Windows baseline DPI (100% scaling).
const DEFAULT_DPI: u32 = 96;
/// Distance (logical px at 96 DPI) from a work-area edge that snaps the panel into edge-hide.
const DOCK_SNAP_LOGICAL_PX: i32 = 16;
/// Minimum visible handle thickness (logical px at 96 DPI) remaining on-screen when collapsed
/// to satisfy WCAG 2.2 SC 2.5.8 (24x24 CSS px minimum target size).
const DOCK_PEEK_LOGICAL_PX: i32 = 24;
/// Consecutive polls outside the panel before collapsing (2 * 150 ms = 300 ms).
const DOCK_HIDE_DELAY_TICKS: u32 = 2;

/// Scale a logical pixel measurement (96 DPI baseline) for the given monitor DPI.
const fn scale_px(logical_px: i32, dpi: u32) -> i32 {
    let dpi = if dpi == 0 { DEFAULT_DPI } else { dpi };
    ((logical_px as i64 * dpi as i64 + (DEFAULT_DPI as i64 / 2)) / DEFAULT_DPI as i64) as i32
}

/// Effective dock snap threshold in physical pixels for `dpi`.
const fn dock_snap_px(dpi: u32) -> i32 {
    let scaled = scale_px(DOCK_SNAP_LOGICAL_PX, dpi);
    if scaled < DOCK_SNAP_LOGICAL_PX {
        DOCK_SNAP_LOGICAL_PX
    } else {
        scaled
    }
}

/// Effective collapsed handle thickness in physical pixels for `dpi` (at least 24 logical px).
const fn dock_peek_px(dpi: u32) -> i32 {
    let scaled = scale_px(DOCK_PEEK_LOGICAL_PX, dpi);
    if scaled < DOCK_PEEK_LOGICAL_PX {
        DOCK_PEEK_LOGICAL_PX
    } else {
        scaled
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct DockState {
    edge: Option<DockEdge>,
    hidden: bool,
    dragging: bool,
    menu_open: bool,
    focused: bool,
    pinned: bool,
    dismissed_until_leave: bool,
    leave_ticks: u32,
}

impl DockState {
    /// Evaluate one edge-hide poll tick. Returns `Some((edge, next_hidden))` when the
    /// panel should move between collapsed and expanded states.
    fn poll_step(&mut self, pt: POINT, rc: RECT, work: RECT, dpi: u32) -> Option<(DockEdge, bool)> {
        if self.dragging || self.menu_open {
            return None;
        }
        let edge = self.edge?;
        if self.pinned {
            self.leave_ticks = 0;
            if self.hidden {
                self.hidden = false;
                return Some((edge, false));
            }
            return None;
        }
        if self.hidden {
            let in_peek = cursor_in_peek_zone(pt, edge, rc, work, dpi);
            if self.dismissed_until_leave {
                if !in_peek {
                    self.dismissed_until_leave = false;
                }
                None
            } else if in_peek {
                self.hidden = false;
                self.leave_ticks = 0;
                Some((edge, false))
            } else {
                None
            }
        } else if self.focused || cursor_in_rect_with_margin(pt, rc, scale_px(4, dpi)) {
            self.leave_ticks = 0;
            None
        } else {
            self.leave_ticks = self.leave_ticks.saturating_add(1);
            if self.leave_ticks >= DOCK_HIDE_DELAY_TICKS {
                self.hidden = true;
                self.leave_ticks = 0;
                Some((edge, true))
            } else {
                None
            }
        }
    }

    /// Record keyboard focus gain; expands a hidden docked panel immediately.
    fn on_focus_gained(&mut self) -> Option<(DockEdge, bool)> {
        self.focused = true;
        self.dismissed_until_leave = false;
        self.leave_ticks = 0;
        if let Some(edge) = self.edge {
            if self.hidden {
                self.hidden = false;
                return Some((edge, false));
            }
        }
        None
    }

    /// Record keyboard focus loss.
    fn on_focus_lost(&mut self) {
        self.focused = false;
        self.leave_ticks = 0;
    }

    /// Dismiss an expanded, unpinned docked panel via `Escape` without moving the pointer.
    /// Sets `dismissed_until_leave` so hover does not immediately re-expand it.
    fn on_escape(&mut self) -> Option<(DockEdge, bool)> {
        let edge = self.edge?;
        if self.hidden || self.pinned {
            return None;
        }
        self.hidden = true;
        self.focused = false;
        self.dismissed_until_leave = true;
        self.leave_ticks = 0;
        Some((edge, true))
    }

    /// Explicitly reveal a hidden docked panel (hotkey, tray click, or click on collapsed handle).
    fn on_reveal(&mut self) -> Option<(DockEdge, bool)> {
        self.dismissed_until_leave = false;
        self.leave_ticks = 0;
        let edge = self.edge?;
        if self.hidden {
            self.hidden = false;
            return Some((edge, false));
        }
        None
    }
}

static DOCK_STATE: Mutex<DockState> = Mutex::new(DockState {
    edge: None,
    hidden: false,
    dragging: false,
    menu_open: false,
    focused: false,
    pinned: false,
    dismissed_until_leave: false,
    leave_ticks: 0,
});

/// Keyboard focusable control on the floating panel, in reading/visual order:
/// the 12 toolbar buttons followed by the header Minimize and Close actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelFocusItem {
    Toolbar(usize),
    Minimize,
    Close,
}

#[derive(Debug)]
struct PanelFocusState {
    has_focus: bool,
    list: FocusList,
}

static PANEL_FOCUS: Mutex<PanelFocusState> = Mutex::new(PanelFocusState {
    has_focus: false,
    list: FocusList::new(),
});

fn panel_focus_items() -> Vec<PanelFocusItem> {
    let mut items = Vec::with_capacity(TOOLBAR.len() + 2);
    for i in 0..TOOLBAR.len() {
        items.push(PanelFocusItem::Toolbar(i));
    }
    items.push(PanelFocusItem::Minimize);
    items.push(PanelFocusItem::Close);
    items
}

fn panel_focus_item_enabled(item: PanelFocusItem) -> bool {
    match item {
        PanelFocusItem::Toolbar(i) => TOOLBAR.get(i).copied().map(enabled).unwrap_or(false),
        PanelFocusItem::Minimize | PanelFocusItem::Close => true,
    }
}

fn panel_focus_rect(item: PanelFocusItem, m: &PanelMetrics) -> RECT {
    match item {
        PanelFocusItem::Toolbar(i) => {
            let left = m.left + i as i32 * (m.btn + m.gap);
            RECT {
                left,
                top: m.toolbar_top,
                right: left + m.btn,
                bottom: m.toolbar_top + m.btn,
            }
        }
        PanelFocusItem::Minimize => {
            let r = minimize_button_rect(m);
            let inset_x = scale_i32(1, m.dpi).max(1);
            let inset_y = scale_i32(2, m.dpi).max(1);
            RECT {
                left: r.left + inset_x,
                top: r.top + inset_y,
                right: r.right - inset_x,
                bottom: r.bottom - inset_y,
            }
        }
        PanelFocusItem::Close => {
            let r = close_button_rect(m);
            let inset_x = scale_i32(1, m.dpi).max(1);
            let inset_y = scale_i32(2, m.dpi).max(1);
            RECT {
                left: r.left + inset_x,
                top: r.top + inset_y,
                right: r.right - inset_x,
                bottom: r.bottom - inset_y,
            }
        }
    }
}

fn focused_panel_item() -> Option<(bool, PanelFocusItem)> {
    let items = panel_focus_items();
    let st = PANEL_FOCUS.lock().ok()?;
    let idx = st.list.index().min(items.len().saturating_sub(1));
    Some((st.has_focus, items[idx]))
}

fn anchor_screen_point_for_rect(hwnd: HWND, rc: RECT) -> POINT {
    let mut pt = POINT {
        x: rc.left,
        y: rc.bottom,
    };
    unsafe {
        ClientToScreen(hwnd, &mut pt);
    }
    pt
}

/// Decide which edge (if any) a panel rectangle should snap to within `work`.
fn detect_dock_edge(rc: RECT, work: RECT, dpi: u32) -> Option<DockEdge> {
    let snap_px = dock_snap_px(dpi);
    let d_top = (rc.top - work.top).abs();
    let d_left = (rc.left - work.left).abs();
    let d_right = (work.right - rc.right).abs();

    let mut best: Option<(i32, DockEdge)> = None;
    for (dist, edge) in [
        (d_top, DockEdge::Top),
        (d_left, DockEdge::Left),
        (d_right, DockEdge::Right),
    ] {
        if dist <= snap_px {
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
    dpi: u32,
) -> (i32, i32) {
    let peek = dock_peek_px(dpi);
    match edge {
        DockEdge::Top => {
            let max_x = (work.right - panel_w).max(work.left);
            let x = rc.left.clamp(work.left, max_x);
            let visible = peek.min(panel_h);
            let y = if hidden {
                work.top - (panel_h - visible)
            } else {
                work.top
            };
            (x, y)
        }
        DockEdge::Left => {
            let max_y = (work.bottom - panel_h).max(work.top);
            let y = rc.top.clamp(work.top, max_y);
            let visible = peek.min(panel_w);
            let x = if hidden {
                work.left - (panel_w - visible)
            } else {
                work.left
            };
            (x, y)
        }
        DockEdge::Right => {
            let max_y = (work.bottom - panel_h).max(work.top);
            let y = rc.top.clamp(work.top, max_y);
            let visible = peek.min(panel_w);
            let x = if hidden {
                work.right - visible
            } else {
                work.right - panel_w
            };
            (x, y)
        }
    }
}

/// Whether the cursor hits the collapsed DPI-scaled reveal handle (with a small tolerance).
fn cursor_in_peek_zone(pt: POINT, edge: DockEdge, rc: RECT, work: RECT, dpi: u32) -> bool {
    let peek = dock_peek_px(dpi);
    let pad = scale_px(2, dpi);
    match edge {
        DockEdge::Top => {
            pt.y <= work.top + peek + pad
                && pt.y >= work.top - pad
                && pt.x >= rc.left - pad
                && pt.x <= rc.right + pad
        }
        DockEdge::Left => {
            pt.x <= work.left + peek + pad
                && pt.x >= work.left - pad
                && pt.y >= rc.top - pad
                && pt.y <= rc.bottom + pad
        }
        DockEdge::Right => {
            pt.x >= work.right - peek - pad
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

fn apply_dock_transition(hwnd: HWND, edge: DockEdge, hidden: bool) {
    let mut rc = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return;
        }
    }
    let work = work_area_for(hwnd);
    let dpi = window_dpi(hwnd);
    let m = active_metrics_for_hwnd(hwnd);
    let (x, y) = dock_origin(edge, hidden, rc, work, m.panel_w, m.panel_h, dpi);
    move_panel_pos(hwnd, x, y);
    unsafe {
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
    persist_panel_state(hwnd);
}

/// Show, expand (if collapsed on a docked edge), and focus the capture panel.
/// Called by the global reveal hotkey and tray menu / tray icon click.
pub fn reveal_and_focus(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
    }
    let action = DOCK_STATE.lock().ok().and_then(|mut st| st.on_reveal());
    if let Some((edge, hidden)) = action {
        apply_dock_transition(hwnd, edge, hidden);
    }
    unsafe {
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}

fn dock_panel_to_edge(hwnd: HWND, edge: DockEdge) {
    if let Ok(mut st) = DOCK_STATE.lock() {
        st.edge = Some(edge);
        st.hidden = false;
        st.dismissed_until_leave = false;
        st.leave_ticks = 0;
    }
    apply_dock_transition(hwnd, edge, false);
}

fn undock_panel(hwnd: HWND) {
    let mut rc = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return;
        }
    }
    let work = work_area_for(hwnd);
    let dpi = window_dpi(hwnd);
    let m = active_metrics_for_hwnd(hwnd);
    let inset = dock_snap_px(dpi) + scale_px(8, dpi);
    let min_x = (work.left + inset).min((work.right - m.panel_w).max(work.left));
    let max_x = (work.right - m.panel_w - inset).max(min_x);
    let min_y = (work.top + inset).min((work.bottom - m.panel_h).max(work.top));
    let max_y = (work.bottom - m.panel_h - inset).max(min_y);
    let x = rc.left.clamp(min_x, max_x);
    let y = rc.top.clamp(min_y, max_y);

    if let Ok(mut st) = DOCK_STATE.lock() {
        st.edge = None;
        st.hidden = false;
        st.dismissed_until_leave = false;
        st.leave_ticks = 0;
    }
    move_panel_pos(hwnd, x, y);
    unsafe {
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
    persist_panel_state(hwnd);
}

fn toggle_pin_panel(hwnd: HWND) {
    let expand = match DOCK_STATE.lock() {
        Ok(mut st) => {
            st.pinned = !st.pinned;
            st.leave_ticks = 0;
            if st.pinned {
                st.dismissed_until_leave = false;
                if let Some(edge) = st.edge {
                    if st.hidden {
                        st.hidden = false;
                        Some(edge)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        }
        Err(_) => return,
    };
    if let Some(edge) = expand {
        apply_dock_transition(hwnd, edge, false);
    } else {
        persist_panel_state(hwnd);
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
    let dpi = window_dpi(hwnd);
    let m = active_metrics_for_hwnd(hwnd);

    let action = {
        let Ok(mut st) = DOCK_STATE.lock() else {
            return;
        };
        if PANEL_FOCUS.lock().map(|f| f.has_focus).unwrap_or(false) {
            st.leave_ticks = 0;
            return;
        }
        st.poll_step(pt, rc, work, dpi)
    };

    if let Some((edge, hidden)) = action {
        let (x, y) = dock_origin(edge, hidden, rc, work, m.panel_w, m.panel_h, dpi);
        move_panel_pos(hwnd, x, y);
        unsafe {
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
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
    let dpi = window_dpi(hwnd);
    let m = active_metrics_for_hwnd(hwnd);
    let (edge, hidden, pinned) = match DOCK_STATE.lock() {
        Ok(st) => (st.edge, st.hidden, st.pinned),
        Err(_) => return,
    };
    let (x, y) = if let Some(edge) = edge {
        // Always persist the expanded anchor origin so restoring onto a
        // resized monitor or different icon tier keeps the panel aligned.
        dock_origin(edge, false, rc, work, m.panel_w, m.panel_h, dpi)
    } else {
        (rc.left, rc.top)
    };
    let _ = save_panel_state(&PanelState {
        x: Some(x),
        y: Some(y),
        dock_edge: edge.map(DockEdge::to_saved),
        dock_hidden: edge.is_some() && hidden && !pinned,
        dock_pinned: pinned,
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

/// Pure initial placement calculation. Restores `dock_edge` and `dock_pinned`,
/// but always launches a docked panel in its expanded position (`hidden = false`)
/// even when `saved.dock_hidden` is true so keyboard users are never locked out
/// on startup.
fn restore_initial_placement_in_work(
    saved: PanelState,
    m: &PanelMetrics,
    work: RECT,
    default_sw: i32,
    dpi: u32,
) -> (i32, i32, Option<DockEdge>, bool, bool) {
    let default_x = (default_sw - m.panel_w - 24).max(0);
    let default_y = 24;

    let (Some(sx), Some(sy)) = (saved.x, saved.y) else {
        return (default_x, default_y, None, false, saved.dock_pinned);
    };
    let rc = RECT {
        left: sx,
        top: sy,
        right: sx + m.panel_w,
        bottom: sy + m.panel_h,
    };

    if let Some(edge) = saved.dock_edge.map(DockEdge::from_saved) {
        let hidden = false;
        let (x, y) = dock_origin(edge, hidden, rc, work, m.panel_w, m.panel_h, dpi);
        return (x, y, Some(edge), hidden, saved.dock_pinned);
    }

    let max_x = (work.right - m.panel_w).max(work.left);
    let max_y = (work.bottom - m.panel_h).max(work.top);
    (
        sx.clamp(work.left, max_x),
        sy.clamp(work.top, max_y),
        None,
        false,
        saved.dock_pinned,
    )
}

fn restore_initial_placement(
    saved: PanelState,
    m: &PanelMetrics,
) -> (i32, i32, Option<DockEdge>, bool, bool) {
    let sw = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(0) };
    let work = match (saved.x, saved.y) {
        (Some(sx), Some(sy)) => work_area_for_point(sx + m.panel_w / 2, sy + m.panel_h / 2),
        _ => RECT {
            left: 0,
            top: 0,
            right: sw,
            bottom: unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(1) },
        },
    };
    restore_initial_placement_in_work(saved, m, work, sw, DEFAULT_DPI)
}

fn on_drag_finished(hwnd: HWND) {
    let mut rc = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return;
        }
    }
    let work = work_area_for(hwnd);
    let dpi = window_dpi(hwnd);
    let m = active_metrics_for_hwnd(hwnd);
    let new_edge = detect_dock_edge(rc, work, dpi);

    if let Ok(mut st) = DOCK_STATE.lock() {
        st.dragging = false;
        st.edge = new_edge;
        st.hidden = false;
        st.dismissed_until_leave = false;
        st.leave_ticks = 0;
    }

    if let Some(edge) = new_edge {
        let (x, y) = dock_origin(edge, false, rc, work, m.panel_w, m.panel_h, dpi);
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
    let dpi = window_dpi(hwnd);
    let m = panel_metrics_for_dpi(tier, dpi);
    unsafe {
        let mut rc = RECT::default();
        GetWindowRect(hwnd, &mut rc);
        let (x, y) = match DOCK_STATE.lock() {
            Ok(st) => {
                if let Some(edge) = st.edge {
                    let work = work_area_for(hwnd);
                    dock_origin(edge, st.hidden, rc, work, m.panel_w, m.panel_h, dpi)
                } else {
                    (rc.left, rc.top)
                }
            }
            Err(_) => (rc.left, rc.top),
        };
        // fRepaint=1 queues the repaint so the new metrics show this frame.
        MoveWindow(hwnd, x, y, m.panel_w, m.panel_h, 1);
    }
    sync_panel_tooltips(&m);
    a11y::update_snapshot(hwnd, build_a11y_snapshot(&m));
    a11y::notify_children_invalidated(hwnd, NodeId::ROOT);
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
/// Panel-local dock / undock / pin menu commands (handled inside `show_more_menu`).
const CMD_PANEL_DOCK_TOP: i32 = 101;
const CMD_PANEL_DOCK_LEFT: i32 = 102;
const CMD_PANEL_DOCK_RIGHT: i32 = 103;
const CMD_PANEL_UNDOCK: i32 = 104;
const CMD_PANEL_TOGGLE_PIN: i32 = 105;
/// Panel-local command: hide the floating panel to the tray.
const CMD_MINIMIZE: i32 = CMD_MORE + 1;
/// Panel-local message posted by the UI Automation `Invoke` handler so
/// commands execute on the panel's UI thread through the same path as clicks.
const WM_APP_PANEL_A11Y_INVOKE: u32 = 0x8000 + 0x61;
const WM_APP_PANEL_A11Y_SET_FOCUS: u32 = 0x8000 + 0x62;

const NODE_BTN_MINIMIZE: NodeId = NodeId(1);
const NODE_BTN_CLOSE: NodeId = NodeId(2);
const NODE_TOOLBAR_BASE: i32 = 10;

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

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | ((g as u32) << 8) | ((b as u32) << 16)
}

/// Win32 `HIGHCONTRASTW` layout for `SystemParametersInfoW(SPI_GETHIGHCONTRAST, ...)`.
#[repr(C)]
struct HighContrastW {
    cb_size: u32,
    dw_flags: u32,
    lpsz_default_scheme: *mut u16,
}

const HCF_HIGHCONTRASTON: u32 = 0x0000_0001;

fn is_high_contrast() -> bool {
    let mut hc = HighContrastW {
        cb_size: mem::size_of::<HighContrastW>() as u32,
        dw_flags: 0,
        lpsz_default_scheme: std::ptr::null_mut(),
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cb_size,
            &mut hc as *mut HighContrastW as *mut core::ffi::c_void,
            0,
        )
    };
    ok != 0 && (hc.dw_flags & HCF_HIGHCONTRASTON) != 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SystemColors {
    window: u32,
    window_text: u32,
    window_frame: u32,
    highlight: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PanelPalette {
    bg: u32,
    header_bands: [u32; 3],
    header_divider: u32,
    text: u32,
    glyph_ink: u32,
    btn_bg: u32,
    btn_edge: u32,
    icon_enabled: u32,
    icon_disabled: u32,
    separator: u32,
    outer_border: u32,
    inner_border: u32,
    focus_ring: u32,
}

/// Resolve the panel color palette. In normal mode, uses `#6E6E6E` for the outer
/// border (5.10:1 on `#FFFFFF`, 4.47:1 on `#F0F0F0`, 4.16:1 on `#E8E8E8`) paired
/// with a `#FFFFFF` 1px inner border for dark desktops (WCAG 2.2 SC 1.4.11).
/// In High Contrast mode, uses system colors (technique G174).
const fn resolve_palette(high_contrast: bool, sys: SystemColors) -> PanelPalette {
    if high_contrast {
        PanelPalette {
            bg: sys.window,
            header_bands: [sys.window, sys.window, sys.window],
            header_divider: sys.window_frame,
            text: sys.window_text,
            glyph_ink: sys.window_text,
            btn_bg: sys.window,
            btn_edge: sys.window_frame,
            icon_enabled: sys.window_text,
            icon_disabled: sys.window_frame,
            separator: sys.window_frame,
            outer_border: sys.window_frame,
            inner_border: sys.window,
            focus_ring: sys.highlight,
        }
    } else {
        PanelPalette {
            bg: rgb(0xE8, 0xE8, 0xE8),
            header_bands: [0x00F4F4F4, 0x00E9E9E9, 0x00DCDCDC],
            header_divider: rgb(0xA0, 0xA0, 0xA0),
            text: rgb(0x20, 0x20, 0x20),
            glyph_ink: rgb(0x30, 0x30, 0x30),
            btn_bg: rgb(0xFF, 0xFF, 0xFF),
            btn_edge: rgb(0xE0, 0xE0, 0xE0),
            icon_enabled: rgb(0x20, 0x20, 0x20),
            icon_disabled: rgb(0xB0, 0xB0, 0xB0),
            separator: rgb(0xC0, 0xC0, 0xC0),
            outer_border: rgb(0x6E, 0x6E, 0x6E),
            inner_border: rgb(0xFF, 0xFF, 0xFF),
            focus_ring: rgb(0x00, 0x5A, 0x9E),
        }
    }
}

fn active_palette() -> PanelPalette {
    let hc = is_high_contrast();
    let sys = if hc {
        unsafe {
            SystemColors {
                window: GetSysColor(COLOR_WINDOW),
                window_text: GetSysColor(COLOR_WINDOWTEXT),
                window_frame: GetSysColor(COLOR_WINDOWFRAME),
                highlight: GetSysColor(COLOR_HIGHLIGHT),
            }
        }
    } else {
        SystemColors {
            window: 0,
            window_text: 0,
            window_frame: 0,
            highlight: 0,
        }
    };
    resolve_palette(hc, sys)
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

fn close_button_rect(m: &PanelMetrics) -> RECT {
    RECT {
        left: m.panel_w - m.title_btn_w,
        top: 0,
        right: m.panel_w,
        bottom: m.header_h,
    }
}

fn minimize_button_rect(m: &PanelMetrics) -> RECT {
    RECT {
        left: m.panel_w - 2 * m.title_btn_w,
        top: 0,
        right: m.panel_w - m.title_btn_w,
        bottom: m.header_h,
    }
}

fn title_button_rects(m: &PanelMetrics) -> [(RECT, &'static str); 2] {
    [
        (minimize_button_rect(m), "tray.minimize"),
        (close_button_rect(m), "panel.close_tip"),
    ]
}

fn toolbar_tooltip_key(cmd: i32) -> &'static str {
    match cmd {
        CMD_MORE => "panel.more_tip",
        c => ITEMS
            .iter()
            .find(|i| i.cmd == c)
            .map(|i| i.key)
            .unwrap_or(""),
    }
}

/// Pure tooltip layout builder for Main Panel: all 12 toolbar icon buttons
/// plus the Minimize and Close titlebar buttons.
fn panel_tooltip_specs(m: &PanelMetrics) -> Vec<(u32, RECT, &'static str)> {
    let mut out = Vec::with_capacity(TOOLBAR.len() + 2);
    for (i, (rc, cmd)) in toolbar_rects(m).into_iter().enumerate() {
        out.push((i as u32, rc, toolbar_tooltip_key(cmd)));
    }
    for (j, (rc, key)) in title_button_rects(m).into_iter().enumerate() {
        out.push((100 + j as u32, rc, key));
    }
    out
}

fn sync_panel_tooltips(m: &PanelMetrics) {
    let lang = crate::i18n::current();
    let specs = panel_tooltip_specs(m);
    let entries: Vec<(u32, RECT, &str)> = specs
        .into_iter()
        .map(|(id, rc, key)| (id, rc, crate::i18n::tr(lang, key)))
        .collect();
    PANEL_TOOLTIP.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            slot.0.sync(&entries);
            slot.1 = Some(lang);
        }
    });
}

fn sync_panel_tooltips_if_lang_changed(m: &PanelMetrics) {
    let lang = crate::i18n::current();
    let stale = PANEL_TOOLTIP.with(|cell| {
        cell.try_borrow()
            .map(|slot| slot.1 != Some(lang))
            .unwrap_or(false)
    });
    if stale {
        sync_panel_tooltips(m);
    }
}

fn title_hit(x: i32, y: i32, m: &PanelMetrics) -> Option<i32> {
    let close = close_button_rect(m);
    if (close.left..close.right).contains(&x) && (close.top..close.bottom).contains(&y) {
        return Some(CMD_EXIT);
    }
    let min = minimize_button_rect(m);
    if (min.left..min.right).contains(&x) && (min.top..min.bottom).contains(&y) {
        // Minimise is panel-local, not a capture command.
        return Some(CMD_MINIMIZE);
    }
    None
}

fn command_label(cmd: i32) -> &'static str {
    match cmd {
        CMD_MORE => crate::i18n::t("a11y.more_menu"),
        CMD_MINIMIZE => crate::i18n::t("tray.minimize"),
        c => ITEMS
            .iter()
            .find(|i| i.cmd == c)
            .map(|i| crate::i18n::t(i.key))
            .unwrap_or(""),
    }
}

fn node_id_to_command(id: NodeId) -> Option<i32> {
    if id == NODE_BTN_MINIMIZE {
        Some(CMD_MINIMIZE)
    } else if id == NODE_BTN_CLOSE {
        Some(CMD_EXIT)
    } else if id.0 >= NODE_TOOLBAR_BASE {
        let idx = (id.0 - NODE_TOOLBAR_BASE) as usize;
        TOOLBAR.get(idx).copied()
    } else {
        None
    }
}

fn panel_focus_item_to_node_id(item: PanelFocusItem) -> NodeId {
    match item {
        PanelFocusItem::Toolbar(i) => NodeId(NODE_TOOLBAR_BASE + i as i32),
        PanelFocusItem::Minimize => NODE_BTN_MINIMIZE,
        PanelFocusItem::Close => NODE_BTN_CLOSE,
    }
}

fn node_id_to_panel_focus_index(id: NodeId) -> Option<usize> {
    let items = panel_focus_items();
    if id == NODE_BTN_MINIMIZE {
        items.iter().position(|&it| it == PanelFocusItem::Minimize)
    } else if id == NODE_BTN_CLOSE {
        items.iter().position(|&it| it == PanelFocusItem::Close)
    } else if id.0 >= NODE_TOOLBAR_BASE {
        let idx = (id.0 - NODE_TOOLBAR_BASE) as usize;
        if idx < TOOLBAR.len() {
            items
                .iter()
                .position(|&it| it == PanelFocusItem::Toolbar(idx))
        } else {
            None
        }
    } else {
        None
    }
}

fn focused_panel_node_id() -> Option<NodeId> {
    let (has_focus, item) = focused_panel_item()?;
    if has_focus {
        Some(panel_focus_item_to_node_id(item))
    } else {
        None
    }
}

fn apply_panel_a11y_set_focus(node_id: NodeId) -> bool {
    let items = panel_focus_items();
    let idx = if node_id == NodeId::ROOT {
        items.iter().position(|&it| panel_focus_item_enabled(it))
    } else {
        node_id_to_panel_focus_index(node_id)
    };
    let Some(idx) = idx else {
        return false;
    };
    if !panel_focus_item_enabled(items[idx]) {
        return false;
    }
    if let Ok(mut st) = PANEL_FOCUS.lock() {
        st.has_focus = true;
        st.list.set(idx, items.len());
        true
    } else {
        false
    }
}

fn sync_panel_a11y_focus(hwnd: HWND) {
    a11y::set_focused_node(hwnd, focused_panel_node_id());
}

fn build_a11y_snapshot(m: &PanelMetrics) -> TreeSnapshot {
    let min_rc = minimize_button_rect(m);
    let close_rc = close_button_rect(m);
    let tb_rects = toolbar_rects(m);
    let mut children = Vec::with_capacity(2 + tb_rects.len());
    children.push(NODE_BTN_MINIMIZE);
    children.push(NODE_BTN_CLOSE);
    for i in 0..tb_rects.len() {
        children.push(NodeId(NODE_TOOLBAR_BASE + i as i32));
    }

    let mut snap = TreeSnapshot::new(NodeInfo {
        id: NodeId::ROOT,
        parent: None,
        children,
        role: ControlRole::Window,
        name: crate::i18n::t("app.title").to_string(),
        automation_id: "main_panel".to_string(),
        rect_client: RECT {
            left: 0,
            top: 0,
            right: m.panel_w,
            bottom: m.panel_h,
        },
        enabled: true,
        offscreen: false,
        live_setting: None,
        can_invoke: false,
        selection_container: false,
        selection_item: None,
    });

    snap.insert(NodeInfo::button(
        NODE_BTN_MINIMIZE,
        NodeId::ROOT,
        command_label(CMD_MINIMIZE),
        "panel.minimize",
        min_rc,
        true,
    ));
    snap.insert(NodeInfo::button(
        NODE_BTN_CLOSE,
        NodeId::ROOT,
        command_label(CMD_EXIT),
        "panel.close",
        close_rc,
        true,
    ));

    for (i, (rc, cmd)) in tb_rects.into_iter().enumerate() {
        snap.insert(NodeInfo::button(
            NodeId(NODE_TOOLBAR_BASE + i as i32),
            NodeId::ROOT,
            command_label(cmd),
            format!("panel.cmd.{cmd}"),
            rc,
            enabled(cmd),
        ));
    }
    snap.focused = focused_panel_node_id();
    snap
}

unsafe fn execute_panel_command(hwnd: HWND, cmd: i32) {
    if cmd == CMD_MINIMIZE {
        ShowWindow(hwnd, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE);
    } else if cmd == CMD_MORE {
        show_more_menu(hwnd, None);
    } else {
        let parent = GetWindowLongPtrA(hwnd, GWLP_USERDATA) as HWND;
        if !parent.is_null() {
            PostMessageA(parent, WM_USER_FSC_PANEL, cmd as usize, hwnd as isize);
        }
    }
}

unsafe fn line(hdc: *mut core::ffi::c_void, x0: i32, y0: i32, x1: i32, y1: i32) {
    MoveToEx(hdc, x0, y0, std::ptr::null_mut());
    LineTo(hdc, x1, y1);
}

/// Map a coordinate `v` on the 16-unit icon reference grid to `[0, size]`,
/// rounding half away from zero. At `size == 16` (96 DPI Small tier) this is
/// the identity map so baseline icons stay pixel-identical.
const fn icon_coord(v: i32, size: i32) -> i32 {
    let s = if size < 1 { 1 } else { size };
    if s == 16 {
        return v;
    }
    let num = v as i64 * s as i64;
    let scaled = if num >= 0 {
        ((num + 8) / 16) as i32
    } else {
        ((num - 8) / 16) as i32
    };
    if scaled < 0 {
        0
    } else if scaled > s {
        s
    } else {
        scaled
    }
}

/// Scale the 1-px reference stroke thickness for Main Panel icons to `dpi`,
/// clamping to at least 1 physical pixel.
const fn icon_stroke_width(dpi: u32) -> i32 {
    let w = scale_i32(1, dpi);
    if w < 1 {
        1
    } else {
        w
    }
}

/// Vector approximations of the DFM `ImageList1` glyphs, defined on a 16×16
/// reference grid and scaled proportionally to `m.icon` physical pixels with
/// DPI-scaled stroke thickness from `m.dpi`.
unsafe fn icon(
    hdc: *mut core::ffi::c_void,
    cmd: i32,
    x: i32,
    y: i32,
    m: &PanelMetrics,
    ink: u32,
    pal: &PanelPalette,
) {
    let size = m.icon;
    let stroke = icon_stroke_width(m.dpi);
    let px = |v: i32| x + icon_coord(v, size);
    let py = |v: i32| y + icon_coord(v, size);

    let pen = CreatePen(PS_SOLID, stroke, ink);
    let old = SelectObject(hdc, pen as *mut _);
    let hollow = windows_sys::Win32::Graphics::Gdi::GetStockObject(
        windows_sys::Win32::Graphics::Gdi::NULL_BRUSH,
    );
    let old_brush = SelectObject(hdc, hollow as *mut _);

    match cmd {
        CMD_OPEN_FILE => {
            // Folder with a rising arrow.
            let mut p = [
                POINT { x: px(1), y: py(5) },
                POINT { x: px(6), y: py(5) },
                POINT { x: px(7), y: py(3) },
                POINT {
                    x: px(14),
                    y: py(3),
                },
                POINT {
                    x: px(14),
                    y: py(13),
                },
                POINT {
                    x: px(1),
                    y: py(13),
                },
            ];
            Polygon(hdc, p.as_mut_ptr(), p.len() as i32);
            line(hdc, px(8), py(12), px(8), py(6));
            line(hdc, px(8), py(6), px(5), py(9));
            line(hdc, px(8), py(6), px(11), py(9));
        }
        CMD_ACTIVE_WINDOW | CMD_WINDOW_OBJECT => {
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, px(1), py(3), px(14), py(13));
            line(hdc, px(1), py(6), px(14), py(6));
            if cmd == CMD_ACTIVE_WINDOW {
                let blue = CreateSolidBrush(rgb(0, 80, 200));
                let b = SelectObject(hdc, blue as *mut _);
                windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, px(2), py(4), px(13), py(6));
                SelectObject(hdc, b);
                DeleteObject(blue as *mut _);
            } else {
                line(hdc, px(2), py(8), px(5), py(8));
                line(hdc, px(2), py(10), px(5), py(10));
            }
        }
        CMD_RECTANGLE => {
            // Win32 GDI cosmetic PS_DOT pens only draw dotted at width 1.
            let dot = CreatePen(PS_DOT, 1, ink);
            let oldp = SelectObject(hdc, dot as *mut _);
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, px(1), py(4), px(14), py(12));
            SelectObject(hdc, oldp);
            DeleteObject(dot as *mut _);
        }
        CMD_FREEHAND => {
            let mut p = [
                POINT {
                    x: px(1),
                    y: py(11),
                },
                POINT { x: px(4), y: py(6) },
                POINT { x: px(7), y: py(9) },
                POINT {
                    x: px(11),
                    y: py(3),
                },
                POINT {
                    x: px(14),
                    y: py(7),
                },
                POINT {
                    x: px(12),
                    y: py(12),
                },
                POINT {
                    x: px(7),
                    y: py(14),
                },
                POINT {
                    x: px(3),
                    y: py(12),
                },
                POINT {
                    x: px(1),
                    y: py(11),
                },
            ];
            windows_sys::Win32::Graphics::Gdi::Polyline(hdc, p.as_mut_ptr(), p.len() as i32);
        }
        CMD_FULL_SCREEN => {
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, px(1), py(3), px(14), py(13));
            line(hdc, px(4), py(6), px(7), py(6));
            line(hdc, px(4), py(6), px(4), py(9));
            line(hdc, px(11), py(10), px(8), py(10));
            line(hdc, px(11), py(10), px(11), py(7));
        }
        CMD_SCROLLING => {
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, px(2), py(1), px(13), py(14));
            for i in 0..3 {
                line(hdc, px(4), py(4 + i * 2), px(11), py(4 + i * 2));
            }
            line(hdc, px(7), py(10), px(7), py(12));
            line(hdc, px(7), py(12), px(5), py(10));
            line(hdc, px(7), py(12), px(9), py(10));
        }
        CMD_FIXED_REGION => {
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, px(2), py(3), px(13), py(13));
            line(hdc, px(4), py(5), px(7), py(5));
            line(hdc, px(4), py(5), px(4), py(8));
            line(hdc, px(11), py(11), px(8), py(11));
            line(hdc, px(11), py(11), px(11), py(8));
        }
        CMD_MAGNIFIER => {
            GdiEllipse(hdc, px(2), py(2), px(11), py(11));
            line(hdc, px(10), py(10), px(14), py(14));
        }
        CMD_PICKER => {
            line(hdc, px(3), py(13), px(11), py(5));
            line(hdc, px(6), py(8), px(10), py(12));
            line(hdc, px(11), py(5), px(13), py(3));
            line(hdc, px(12), py(2), px(14), py(4));
        }
        CMD_OUTPUT => {
            GdiEllipse(hdc, px(1), py(2), px(14), py(13));
            let w = CreateSolidBrush(pal.btn_bg);
            let b = SelectObject(hdc, w as *mut _);
            GdiEllipse(hdc, px(5), py(7), px(10), py(11));
            SelectObject(hdc, b);
            DeleteObject(w as *mut _);
            let dots = if is_high_contrast() {
                [
                    (4, 5, ink),
                    (8, 4, ink),
                    (11, 7, ink),
                    (9, 9, rgb(0x94, 0x68, 0x00)),
                ]
            } else {
                [
                    (4, 5, rgb(220, 0, 0)),
                    (8, 4, rgb(0, 140, 0)),
                    (11, 7, rgb(0, 80, 200)),
                    (9, 9, rgb(0x94, 0x68, 0x00)),
                ]
            };
            for (dx, dy, c) in dots {
                let br = CreateSolidBrush(c);
                let b = SelectObject(hdc, br as *mut _);
                GdiEllipse(hdc, px(dx - 1), py(dy - 1), px(dx + 1), py(dy + 1));
                SelectObject(hdc, b);
                DeleteObject(br as *mut _);
            }
        }
        CMD_MORE => {
            for i in 0..3 {
                let br = CreateSolidBrush(ink);
                let b = SelectObject(hdc, br as *mut _);
                GdiEllipse(hdc, px(3 + i * 4), py(7), px(5 + i * 4), py(9));
                SelectObject(hdc, b);
                DeleteObject(br as *mut _);
            }
        }
        _ => {
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, px(3), py(3), px(13), py(13));
        }
    }

    SelectObject(hdc, old_brush);
    SelectObject(hdc, old);
    DeleteObject(pen as *mut _);
}

fn paint(hwnd: HWND, m: &PanelMetrics) {
    let pal = active_palette();
    let focused = DOCK_STATE.lock().map(|st| st.focused).unwrap_or(false);
    unsafe {
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc);
        let hdc = GetDC(hwnd);
        if hdc.is_null() {
            return;
        }
        let bg = CreateSolidBrush(pal.bg);
        FillRect(hdc, &rc, bg);
        DeleteObject(bg as *mut _);

        // Title row: silver gradient approximated with bands scaled to header height
        // (or flat system bg in HC).
        let bands = pal.header_bands;
        let band_h = (m.header_h / bands.len() as i32).max(1);
        for (i, c) in bands.iter().enumerate() {
            let top = i as i32 * band_h;
            let bottom = if i + 1 == bands.len() {
                m.header_h
            } else {
                top + band_h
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
        let edge = CreateSolidBrush(pal.header_divider);
        let line_rc = RECT {
            left: 0,
            top: m.header_h - 1,
            right: rc.right,
            bottom: m.header_h,
        };
        FillRect(hdc, &line_rc, edge);
        DeleteObject(edge as *mut _);

        let s = |v: i32| scale_i32(v, m.dpi);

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

        let title_font = crate::win32_gdi::create_dpi_font(m.dpi as i32, 13, 400, b"Segoe UI\0");
        let old_font = if !title_font.is_null() {
            SelectObject(hdc, title_font as *mut _)
        } else {
            std::ptr::null_mut()
        };
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, pal.text);
        let title_y = ((m.header_h - s(13)) / 2).max(1);
        crate::win32_gdi::text_out_w(hdc, s(22), title_y, crate::i18n::t("app.title"));
        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
        if !title_font.is_null() {
            DeleteObject(title_font as *mut _);
        }

        // Minimise and close button bounds + centered glyphs (matching title_hit).
        let min_rc = minimize_button_rect(m);
        let close_rc = close_button_rect(m);
        let ink = CreatePen(PS_SOLID, s(1).max(1), pal.glyph_ink);
        let oldp = SelectObject(hdc, ink as *mut _);
        let min_cx = (min_rc.left + min_rc.right) / 2;
        let min_cy = (min_rc.top + min_rc.bottom) / 2;
        let min_half = s(4).max(3);
        line(hdc, min_cx - min_half, min_cy, min_cx + min_half, min_cy);
        let close_cx = (close_rc.left + close_rc.right) / 2;
        let close_cy = (close_rc.top + close_rc.bottom) / 2;
        let close_half = s(4).max(3);
        line(
            hdc,
            close_cx - close_half,
            close_cy - close_half,
            close_cx + close_half,
            close_cy + close_half,
        );
        line(
            hdc,
            close_cx + close_half,
            close_cy - close_half,
            close_cx - close_half,
            close_cy + close_half,
        );
        SelectObject(hdc, oldp);
        DeleteObject(ink as *mut _);

        for (i, (r, cmd)) in toolbar_rects(m).into_iter().enumerate() {
            let on = enabled(cmd);
            if on {
                let white = CreateSolidBrush(pal.btn_bg);
                FillRect(hdc, &r, white);
                DeleteObject(white as *mut _);
                let b = CreateSolidBrush(pal.btn_edge);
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
                pal.icon_enabled
            } else {
                pal.icon_disabled
            };
            icon(
                hdc,
                cmd,
                r.left + (m.btn - m.icon) / 2,
                r.top + (m.btn - m.icon) / 2,
                m,
                color,
                &pal,
            );

            // Group separators after Open, Fixed and Picker.
            if matches!(i, 0 | 7 | 9) {
                let sep = CreateSolidBrush(pal.separator);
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
        // High-contrast outer border (#6E6E6E) paired with a 1px light inner
        // border (#FFFFFF) so the collapsed handle keeps >= 3:1 contrast against
        // both light and dark desktop backgrounds (WCAG 2.2 SC 1.4.11).
        let hollow = windows_sys::Win32::Graphics::Gdi::GetStockObject(
            windows_sys::Win32::Graphics::Gdi::NULL_BRUSH,
        );
        let old_bbrush = SelectObject(hdc, hollow as *mut _);

        let outer_pen = CreatePen(PS_SOLID, 1, pal.outer_border);
        let old_bpen = SelectObject(hdc, outer_pen as *mut _);
        windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, 0, 0, rc.right, rc.bottom);
        SelectObject(hdc, old_bpen);
        DeleteObject(outer_pen as *mut _);

        if rc.right > 2 && rc.bottom > 2 {
            let inner_pen = CreatePen(PS_SOLID, 1, pal.inner_border);
            let old_ipen = SelectObject(hdc, inner_pen as *mut _);
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, 1, 1, rc.right - 1, rc.bottom - 1);
            SelectObject(hdc, old_ipen);
            DeleteObject(inner_pen as *mut _);
        }

        // Visible 2px keyboard focus ring when the panel holds focus (WCAG G195).
        if focused && rc.right > 4 && rc.bottom > 4 {
            let focus_pen = CreatePen(PS_SOLID, 1, pal.focus_ring);
            let old_fpen = SelectObject(hdc, focus_pen as *mut _);
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, 1, 1, rc.right - 1, rc.bottom - 1);
            windows_sys::Win32::Graphics::Gdi::Rectangle(hdc, 2, 2, rc.right - 2, rc.bottom - 2);
            SelectObject(hdc, old_fpen);
            DeleteObject(focus_pen as *mut _);
        }

        SelectObject(hdc, old_bbrush);

        if let Some((true, item)) = focused_panel_item() {
            let focus_rc = panel_focus_rect(item, m);
            draw_focus_ring(hdc, &focus_rc);
        }
        ReleaseDC(hwnd, hdc);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoreMenuEntry {
    Command { key: &'static str, cmd: i32 },
    Separator,
}

fn more_menu_entries() -> Vec<MoreMenuEntry> {
    let mut entries = Vec::with_capacity(ITEMS.len() + 2);
    for item in ITEMS {
        if !item.enabled {
            continue;
        }
        entries.push(MoreMenuEntry::Command {
            key: item.key,
            cmd: item.cmd,
        });
        if item.cmd == CMD_FIXED_REGION || item.cmd == CMD_REPEAT {
            entries.push(MoreMenuEntry::Separator);
        }
    }
    entries
}

fn show_more_menu(hwnd: HWND, anchor: Option<POINT>) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let (cur_edge, cur_pinned) = DOCK_STATE
            .lock()
            .map(|st| (st.edge, st.pinned))
            .unwrap_or((None, false));

        for entry in more_menu_entries() {
            match entry {
                MoreMenuEntry::Command { key, cmd } => {
                    if cmd == CMD_EXIT {
                        // Insert dock / undock / pin controls above Exit so
                        // keyboard users can manage edge-docking without
                        // pointer dragging.
                        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                        for (edge, cmd_id, dock_key) in [
                            (DockEdge::Top, CMD_PANEL_DOCK_TOP, "panel.dock_top"),
                            (DockEdge::Left, CMD_PANEL_DOCK_LEFT, "panel.dock_left"),
                            (DockEdge::Right, CMD_PANEL_DOCK_RIGHT, "panel.dock_right"),
                        ] {
                            let mut flags = MF_STRING;
                            if cur_edge == Some(edge) {
                                flags |= MF_CHECKED;
                            }
                            let label = crate::i18n::wide_nul(crate::i18n::t(dock_key));
                            AppendMenuW(menu, flags, cmd_id as usize, label.as_ptr());
                        }
                        let undock_flags = if cur_edge.is_some() {
                            MF_STRING
                        } else {
                            MF_STRING | MF_GRAYED
                        };
                        let undock_label = crate::i18n::wide_nul(crate::i18n::t("panel.undock"));
                        AppendMenuW(
                            menu,
                            undock_flags,
                            CMD_PANEL_UNDOCK as usize,
                            undock_label.as_ptr(),
                        );
                        let pin_flags = if cur_pinned {
                            MF_STRING | MF_CHECKED
                        } else {
                            MF_STRING
                        };
                        let pin_label = crate::i18n::wide_nul(crate::i18n::t("panel.pin"));
                        AppendMenuW(
                            menu,
                            pin_flags,
                            CMD_PANEL_TOGGLE_PIN as usize,
                            pin_label.as_ptr(),
                        );
                        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                    }
                    let label = crate::i18n::wide_nul(crate::i18n::t(key));
                    AppendMenuW(menu, MF_STRING, cmd as usize, label.as_ptr());
                }
                MoreMenuEntry::Separator => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                }
            }
        }
        let pt = match anchor {
            Some(p) => p,
            None => {
                let mut cur = POINT { x: 0, y: 0 };
                GetCursorPos(&mut cur);
                cur
            }
        };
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
        match cmd as i32 {
            0 => {}
            CMD_PANEL_DOCK_TOP => dock_panel_to_edge(hwnd, DockEdge::Top),
            CMD_PANEL_DOCK_LEFT => dock_panel_to_edge(hwnd, DockEdge::Left),
            CMD_PANEL_DOCK_RIGHT => dock_panel_to_edge(hwnd, DockEdge::Right),
            CMD_PANEL_UNDOCK => undock_panel(hwnd),
            CMD_PANEL_TOGGLE_PIN => toggle_pin_panel(hwnd),
            other => {
                let parent = GetWindowLongPtrA(hwnd, GWLP_USERDATA) as HWND;
                if !parent.is_null() {
                    PostMessageA(parent, WM_USER_FSC_PANEL, other as usize, hwnd as isize);
                }
            }
        }
    }
}

fn invoke_focus_item(hwnd: HWND, item: PanelFocusItem, m: &PanelMetrics) {
    unsafe {
        match item {
            PanelFocusItem::Toolbar(i) => {
                let Some(&cmd) = TOOLBAR.get(i) else {
                    return;
                };
                if !enabled(cmd) {
                    return;
                }
                if cmd == CMD_MORE {
                    let pt = anchor_screen_point_for_rect(hwnd, panel_focus_rect(item, m));
                    show_more_menu(hwnd, Some(pt));
                } else {
                    let parent = GetWindowLongPtrA(hwnd, GWLP_USERDATA) as HWND;
                    if !parent.is_null() {
                        PostMessageA(parent, WM_USER_FSC_PANEL, cmd as usize, hwnd as isize);
                    }
                }
            }
            PanelFocusItem::Minimize => {
                ShowWindow(hwnd, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE);
            }
            PanelFocusItem::Close => {
                let parent = GetWindowLongPtrA(hwnd, GWLP_USERDATA) as HWND;
                if !parent.is_null() {
                    PostMessageA(parent, WM_USER_FSC_PANEL, CMD_EXIT as usize, hwnd as isize);
                }
            }
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let m = active_metrics_for_hwnd(hwnd);
            sync_panel_tooltips_if_lang_changed(&m);
            let mut ps = mem::zeroed();
            BeginPaint(hwnd, &mut ps);
            paint(hwnd, &m);
            EndPaint(hwnd, &ps);
            0
        }
        WM_DPICHANGED => {
            let new_dpi = (wp & 0xFFFF) as u32;
            let m = panel_metrics_for_dpi(active_tier(), new_dpi);
            let suggested = lp as *const RECT;
            let (x, y) = if !suggested.is_null() {
                ((*suggested).left, (*suggested).top)
            } else {
                let mut rc = RECT::default();
                GetWindowRect(hwnd, &mut rc);
                (rc.left, rc.top)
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
            sync_panel_tooltips(&m);
            InvalidateRect(hwnd, std::ptr::null(), 1);
            0
        }
        WM_GETOBJECT => {
            if let Some(lr) = a11y::handle_wm_getobject(hwnd, wp, lp) {
                return lr;
            }
            DefWindowProcA(hwnd, msg, wp, lp)
        }
        m if m == WM_APP_PANEL_A11Y_INVOKE => {
            execute_panel_command(hwnd, wp as i32);
            0
        }
        m if m == WM_APP_PANEL_A11Y_SET_FOCUS => {
            if apply_panel_a11y_set_focus(NodeId(wp as i32)) {
                let action = DOCK_STATE
                    .lock()
                    .ok()
                    .and_then(|mut st| st.on_focus_gained());
                if let Some((edge, hidden)) = action {
                    apply_dock_transition(hwnd, edge, hidden);
                }
                SetFocus(hwnd);
                InvalidateRect(hwnd, std::ptr::null(), 0);
                sync_panel_a11y_focus(hwnd);
            }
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
        WM_HOTKEY if wp as i32 == HOTKEY_REVEAL_PANEL => {
            reveal_and_focus(hwnd);
            0
        }
        WM_LBUTTONUP => {
            // Clicking the collapsed reveal handle expands the docked panel
            // without accidentally firing an underlying toolbar button.
            let expanded = DOCK_STATE.lock().ok().and_then(|mut st| st.on_reveal());
            if let Some((edge, hidden)) = expanded {
                apply_dock_transition(hwnd, edge, hidden);
                return 0;
            }
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let m = active_metrics_for_hwnd(hwnd);
            if let Some(cmd) = title_hit(x, y, &m) {
                execute_panel_command(hwnd, cmd);
                return 0;
            }
            if let Some(cmd) = hit(x, y, &m) {
                if let Some(idx) = TOOLBAR.iter().position(|&c| c == cmd) {
                    if let Ok(mut st) = PANEL_FOCUS.lock() {
                        st.list.set(idx, TOOLBAR.len() + 2);
                    }
                    sync_panel_a11y_focus(hwnd);
                }
                execute_panel_command(hwnd, cmd);
            }
            0
        }
        WM_SETFOCUS => {
            let items = panel_focus_items();
            if let Ok(mut st) = PANEL_FOCUS.lock() {
                st.has_focus = true;
                st.list
                    .ensure_enabled(items.len(), |i| panel_focus_item_enabled(items[i]));
            }
            // If the panel was edge-docked and collapsed, expand it so the
            // keyboard user can see the focused control.
            let action = DOCK_STATE
                .lock()
                .ok()
                .and_then(|mut st| st.on_focus_gained());
            if let Some((edge, hidden)) = action {
                apply_dock_transition(hwnd, edge, hidden);
            } else {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            sync_panel_a11y_focus(hwnd);
            0
        }
        WM_KILLFOCUS => {
            if let Ok(mut st) = PANEL_FOCUS.lock() {
                st.has_focus = false;
            }
            if let Ok(mut st) = DOCK_STATE.lock() {
                st.on_focus_lost();
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            sync_panel_a11y_focus(hwnd);
            0
        }
        WM_KEYDOWN => {
            const VK_TAB_U8: u8 = 0x09;
            const VK_RETURN_U8: u8 = 0x0D;
            const VK_SPACE_U8: u8 = 0x20;
            const VK_END_U8: u8 = 0x23;
            const VK_HOME_U8: u8 = 0x24;
            const VK_LEFT_U8: u8 = 0x25;
            const VK_UP_U8: u8 = 0x26;
            const VK_RIGHT_U8: u8 = 0x27;
            const VK_DOWN_U8: u8 = 0x28;

            let vk = wp as u16;
            let shift = (GetKeyState(VK_SHIFT as i32) as u32 & 0x8000) != 0;
            if vk == VK_ESCAPE {
                let action = DOCK_STATE.lock().ok().and_then(|mut st| st.on_escape());
                if let Some((edge, hidden)) = action {
                    apply_dock_transition(hwnd, edge, hidden);
                }
                return 0;
            }
            if vk == VK_APPS || (vk == VK_F10 && shift) {
                let m = active_metrics_for_hwnd(hwnd);
                let anchor = focused_panel_item().map(|(_, item)| {
                    anchor_screen_point_for_rect(hwnd, panel_focus_rect(item, &m))
                });
                show_more_menu(hwnd, anchor);
                return 0;
            }
            let items = panel_focus_items();
            let moved = match wp as u8 {
                VK_TAB_U8 if shift => PANEL_FOCUS
                    .lock()
                    .ok()
                    .and_then(|mut st| {
                        st.has_focus = true;
                        st.list
                            .prev_where(items.len(), |i| panel_focus_item_enabled(items[i]))
                    })
                    .is_some(),
                VK_TAB_U8 | VK_RIGHT_U8 | VK_DOWN_U8 => PANEL_FOCUS
                    .lock()
                    .ok()
                    .and_then(|mut st| {
                        st.has_focus = true;
                        st.list
                            .next_where(items.len(), |i| panel_focus_item_enabled(items[i]))
                    })
                    .is_some(),
                VK_LEFT_U8 | VK_UP_U8 => PANEL_FOCUS
                    .lock()
                    .ok()
                    .and_then(|mut st| {
                        st.has_focus = true;
                        st.list
                            .prev_where(items.len(), |i| panel_focus_item_enabled(items[i]))
                    })
                    .is_some(),
                VK_HOME_U8 => PANEL_FOCUS
                    .lock()
                    .ok()
                    .and_then(|mut st| {
                        st.has_focus = true;
                        st.list
                            .first_where(items.len(), |i| panel_focus_item_enabled(items[i]))
                    })
                    .is_some(),
                VK_END_U8 => PANEL_FOCUS
                    .lock()
                    .ok()
                    .and_then(|mut st| {
                        st.has_focus = true;
                        st.list
                            .last_where(items.len(), |i| panel_focus_item_enabled(items[i]))
                    })
                    .is_some(),
                VK_RETURN_U8 | VK_SPACE_U8 => {
                    let expanded = DOCK_STATE.lock().ok().and_then(|mut st| st.on_reveal());
                    if let Some((edge, hidden)) = expanded {
                        apply_dock_transition(hwnd, edge, hidden);
                    } else if let Some((_, item)) = focused_panel_item() {
                        invoke_focus_item(hwnd, item, &active_metrics_for_hwnd(hwnd));
                    }
                    return 0;
                }
                _ => false,
            };
            if moved {
                InvalidateRect(hwnd, std::ptr::null(), 0);
                sync_panel_a11y_focus(hwnd);
                return 0;
            }
            DefWindowProcA(hwnd, msg, wp, lp)
        }
        WM_CONTEXTMENU => {
            let m = active_metrics_for_hwnd(hwnd);
            let anchor = if lp == -1 {
                focused_panel_item()
                    .map(|(_, item)| anchor_screen_point_for_rect(hwnd, panel_focus_rect(item, &m)))
            } else {
                Some(POINT {
                    x: (lp & 0xFFFF) as i16 as i32,
                    y: ((lp >> 16) & 0xFFFF) as i16 as i32,
                })
            };
            show_more_menu(hwnd, anchor);
            0
        }
        WM_NCHITTEST => {
            // When collapsed to the 24x24 reveal handle, treat the entire
            // visible tab as client area so clicking expands it via WM_LBUTTONUP.
            if DOCK_STATE.lock().map(|st| st.hidden).unwrap_or(false) {
                return HTCLIENT as LRESULT;
            }
            let x = ((lp & 0xFFFF) as i16) as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let mut wr = RECT::default();
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut wr);
            let cx = x - wr.left;
            let cy = y - wr.top;
            let m = active_metrics_for_hwnd(hwnd);
            if cy < m.header_h && cx < m.panel_w - 2 * m.title_btn_w {
                windows_sys::Win32::UI::WindowsAndMessaging::HTCAPTION as LRESULT
            } else {
                HTCLIENT as LRESULT
            }
        }
        WM_ENTERSIZEMOVE => {
            if let Ok(mut st) = DOCK_STATE.lock() {
                st.dragging = true;
                st.hidden = false;
                st.dismissed_until_leave = false;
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
        WM_SYSCOLORCHANGE => {
            crate::theme::refresh();
            InvalidateRect(hwnd, std::ptr::null(), 1);
            0
        }
        WM_DESTROY => {
            a11y::disconnect_window(hwnd);
            persist_panel_state(hwnd);
            KillTimer(hwnd, TIMER_EDGE_HIDE);
            PANEL_TOOLTIP.with(|cell| {
                if let Ok(mut slot) = cell.try_borrow_mut() {
                    slot.0.destroy();
                    slot.1 = None;
                }
            });
            UnregisterHotKey(hwnd, HOTKEY_REVEAL_PANEL);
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
            crate::capture::tips::monitor_dpi_at(sx, sy) as u32
        } else {
            crate::capture::tips::monitor_dpi_at(0, 0) as u32
        }
    };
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
        lpszClassName: class.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    unsafe {
        RegisterClassExA(&wc);
    }
    let (x, y, edge, hidden, pinned) = restore_initial_placement(saved, &m);
    let hwnd = unsafe {
        CreateWindowExA(
            WS_EX_TOPMOST,
            class.as_ptr(),
            c"FastStone Capture".as_ptr().cast(),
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
    if let Ok(mut st) = DOCK_STATE.lock() {
        *st = DockState {
            edge,
            hidden,
            dragging: false,
            menu_open: false,
            focused: false,
            pinned,
            dismissed_until_leave: false,
            leave_ticks: 0,
        };
    }
    unsafe {
        SetWindowLongPtrA(hwnd, GWLP_USERDATA, parent as isize);
        let dpi = window_dpi(hwnd);
        if dpi != initial_dpi {
            let scaled = panel_metrics_for_dpi(icon, dpi);
            let (sx, sy) = if let Some(e) = edge {
                let mut rc = RECT::default();
                GetWindowRect(hwnd, &mut rc);
                let work = work_area_for(hwnd);
                dock_origin(e, hidden, rc, work, scaled.panel_w, scaled.panel_h, dpi)
            } else {
                (x, y)
            };
            MoveWindow(hwnd, sx, sy, scaled.panel_w, scaled.panel_h, 1);
        }
        let a11y_m = panel_metrics_for_dpi(icon, window_dpi(hwnd));
        let hwnd_raw = hwnd as usize;
        a11y::register_window(
            hwnd,
            build_a11y_snapshot(&a11y_m),
            Some(std::sync::Arc::new(move |act| match act {
                A11yAction::Invoke(node_id) => {
                    if let Some(cmd) = node_id_to_command(node_id) {
                        PostMessageA(hwnd_raw as HWND, WM_APP_PANEL_A11Y_INVOKE, cmd as usize, 0);
                    }
                }
                A11yAction::SetFocus(node_id) => {
                    PostMessageA(
                        hwnd_raw as HWND,
                        WM_APP_PANEL_A11Y_SET_FOCUS,
                        node_id.0 as usize,
                        0,
                    );
                }
                A11yAction::Select(_) => {}
            })),
        );
        SetTimer(hwnd, TIMER_EDGE_HIDE, EDGE_POLL_MS, None);
        if RegisterHotKey(
            hwnd,
            HOTKEY_REVEAL_PANEL,
            MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
            b'F' as u32,
        ) == 0
        {
            eprintln!(
                "[panel] reveal hotkey Ctrl+Alt+Shift+F registration failed (last_error={}); \
                 use tray menu or Alt+Tab to focus panel",
                GetLastError()
            );
        }
        ShowWindow(hwnd, SW_SHOW);
    }
    PANEL_TOOLTIP.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            slot.0.destroy();
            slot.0 = crate::win32_tooltip::TooltipHost::create(hwnd);
            slot.1 = None;
        }
    });
    sync_panel_tooltips(&m);
    hwnd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_tier_matches_baseline_geometry() {
        // WCAG 2.2 SC 2.5.8: Small tier enforces >= 24x24 logical px targets
        // for all 12 toolbar buttons and titlebar Minimize/Close buttons.
        let m = panel_metrics(IconSize::Small);
        assert_eq!(m.panel_w, 321);
        assert_eq!(m.panel_h, 61);
        assert_eq!(m.btn, 24);
        assert_eq!(m.title_btn_w, 24);
        assert_eq!(m.icon, 16);
        assert_eq!(m.gap, 2);
        assert_eq!(m.left, 5);
        assert_eq!(m.toolbar_top, 26);
        assert_eq!(m.header_h, 24);
        assert_eq!(m.dpi, BASE_DPI);
    }

    #[test]
    fn panel_metrics_and_title_hit_keep_24px_logical_targets_across_dpi() {
        for (dpi, expected_min_px) in [(96u32, 24), (120, 30), (144, 36), (192, 48)] {
            for tier in IconSize::ALL {
                let m = panel_metrics_for_dpi(tier, dpi);
                assert!(
                    m.btn >= expected_min_px,
                    "tier {tier:?} at {dpi} DPI: btn {} < {expected_min_px}",
                    m.btn
                );
                assert!(
                    m.title_btn_w >= expected_min_px,
                    "tier {tier:?} at {dpi} DPI: title_btn_w {} < {expected_min_px}",
                    m.title_btn_w
                );
                assert!(
                    m.header_h >= expected_min_px,
                    "tier {tier:?} at {dpi} DPI: header_h {} < {expected_min_px}",
                    m.header_h
                );
                let close = close_button_rect(&m);
                let min = minimize_button_rect(&m);
                assert_eq!(close.right - close.left, m.title_btn_w);
                assert_eq!(close.bottom - close.top, m.header_h);
                assert_eq!(min.right - min.left, m.title_btn_w);
                assert_eq!(min.bottom - min.top, m.header_h);
                assert_eq!(
                    title_hit(close.left, close.top, &m),
                    Some(CMD_EXIT),
                    "close left edge at {dpi} DPI"
                );
                assert_eq!(
                    title_hit(close.right - 1, close.bottom - 1, &m),
                    Some(CMD_EXIT),
                    "close right edge at {dpi} DPI"
                );
                assert_eq!(
                    title_hit(min.left, min.top, &m),
                    Some(CMD_MORE + 1),
                    "minimize left edge at {dpi} DPI"
                );
                assert_eq!(
                    title_hit(min.right - 1, min.bottom - 1, &m),
                    Some(CMD_MORE + 1),
                    "minimize right edge at {dpi} DPI"
                );
                assert_eq!(
                    title_hit(min.left - 1, min.top, &m),
                    None,
                    "draggable title area left of minimize at {dpi} DPI"
                );
            }
        }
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
        let peek = dock_peek_px(DEFAULT_DPI);
        assert_eq!(peek, 24);

        let top_rc = RECT {
            left: 500,
            top: 8,
            right: 500 + pw,
            bottom: 8 + ph,
        };
        assert_eq!(
            detect_dock_edge(top_rc, work, DEFAULT_DPI),
            Some(DockEdge::Top)
        );
        assert_eq!(
            dock_origin(DockEdge::Top, false, top_rc, work, pw, ph, DEFAULT_DPI),
            (500, 0)
        );
        assert_eq!(
            dock_origin(DockEdge::Top, true, top_rc, work, pw, ph, DEFAULT_DPI),
            (500, -(ph - peek))
        );

        let left_rc = RECT {
            left: 5,
            top: 200,
            right: 5 + pw,
            bottom: 200 + ph,
        };
        assert_eq!(
            detect_dock_edge(left_rc, work, DEFAULT_DPI),
            Some(DockEdge::Left)
        );
        assert_eq!(
            dock_origin(DockEdge::Left, true, left_rc, work, pw, ph, DEFAULT_DPI),
            (-(pw - peek), 200)
        );

        let right_rc = RECT {
            left: 1920 - pw - 6,
            top: 200,
            right: 1920 - 6,
            bottom: 200 + ph,
        };
        assert_eq!(
            detect_dock_edge(right_rc, work, DEFAULT_DPI),
            Some(DockEdge::Right)
        );
        assert_eq!(
            dock_origin(DockEdge::Right, true, right_rc, work, pw, ph, DEFAULT_DPI),
            (1920 - peek, 200)
        );

        let free_rc = RECT {
            left: 300,
            top: 300,
            right: 300 + pw,
            bottom: 300 + ph,
        };
        assert_eq!(detect_dock_edge(free_rc, work, DEFAULT_DPI), None);

        let collapsed_top = RECT {
            left: 500,
            top: -(ph - peek),
            right: 500 + pw,
            bottom: peek,
        };
        assert!(cursor_in_peek_zone(
            POINT { x: 600, y: 20 },
            DockEdge::Top,
            collapsed_top,
            work,
            DEFAULT_DPI
        ));
        assert!(!cursor_in_peek_zone(
            POINT { x: 600, y: 40 },
            DockEdge::Top,
            collapsed_top,
            work,
            DEFAULT_DPI
        ));
    }

    #[test]
    fn panel_focus_order_covers_all_toolbar_buttons_and_header_actions() {
        let items = panel_focus_items();
        assert_eq!(items.len(), TOOLBAR.len() + 2);
        assert_eq!(items[0], PanelFocusItem::Toolbar(0));
        assert_eq!(items[TOOLBAR.len() - 1], PanelFocusItem::Toolbar(11));
        assert_eq!(items[TOOLBAR.len()], PanelFocusItem::Minimize);
        assert_eq!(items[TOOLBAR.len() + 1], PanelFocusItem::Close);

        // Every focusable item has a valid non-empty rect within the panel bounds.
        for tier in IconSize::ALL {
            let m = panel_metrics(tier);
            for &item in &items {
                let r = panel_focus_rect(item, &m);
                assert!(r.right > r.left && r.bottom > r.top);
                assert!(r.left >= 0 && r.top >= 0 && r.right <= m.panel_w && r.bottom <= m.panel_h);
            }
        }

        // Wrap-around traversal visits every enabled item and wraps cleanly.
        let mut list = FocusList::new();
        assert_eq!(
            list.ensure_enabled(items.len(), |i| panel_focus_item_enabled(items[i])),
            Some(0)
        );
        assert_eq!(
            list.prev_where(items.len(), |i| panel_focus_item_enabled(items[i])),
            Some(items.len() - 1)
        );
        assert_eq!(
            list.next_where(items.len(), |i| panel_focus_item_enabled(items[i])),
            Some(0)
        );
    }

    #[test]
    fn panel_tooltip_specs_cover_all_buttons_and_resolve_in_both_languages() {
        for tier in IconSize::ALL {
            let m = panel_metrics(tier);
            let specs = panel_tooltip_specs(&m);
            let tb = toolbar_rects(&m);
            // 12 toolbar buttons + 2 titlebar buttons (Minimize, Close).
            assert_eq!(specs.len(), TOOLBAR.len() + 2);
            for (spec, (tb_rc, _)) in specs.iter().zip(tb.iter()) {
                assert_eq!(spec.1.left, tb_rc.left);
                assert_eq!(spec.1.top, tb_rc.top);
                assert_eq!(spec.1.right, tb_rc.right);
                assert_eq!(spec.1.bottom, tb_rc.bottom);
            }
            for (i, (_, a, key)) in specs.iter().enumerate() {
                assert!(a.left >= 0 && a.top >= 0);
                assert!(a.right > a.left && a.bottom > a.top);
                assert!(
                    a.right <= m.panel_w,
                    "tier {tier:?} rect {i} overflows right"
                );
                assert!(
                    a.bottom <= m.panel_h,
                    "tier {tier:?} rect {i} overflows bottom"
                );
                for lang in crate::i18n::Lang::ALL {
                    let text = crate::i18n::tr(lang, key);
                    assert!(
                        !text.is_empty(),
                        "panel tooltip key {key} empty in {lang:?}"
                    );
                    assert_ne!(text, *key, "panel tooltip key {key} leaked in {lang:?}");
                }
                for (j, (_, b, _)) in specs.iter().enumerate().skip(i + 1) {
                    let overlap = a.left < b.right
                        && b.left < a.right
                        && a.top < b.bottom
                        && b.top < a.bottom;
                    assert!(!overlap, "tier {tier:?} tooltip rects {i} and {j} overlap");
                }
            }
        }
    }

    #[test]
    fn more_menu_shows_only_enabled_items_with_clean_separators() {
        let entries = more_menu_entries();
        let expected_enabled: Vec<i32> =
            ITEMS.iter().filter(|i| i.enabled).map(|i| i.cmd).collect();
        let actual_cmds: Vec<i32> = entries
            .iter()
            .filter_map(|e| match *e {
                MoreMenuEntry::Command { cmd, .. } => Some(cmd),
                MoreMenuEntry::Separator => None,
            })
            .collect();
        assert_eq!(actual_cmds, expected_enabled);
        assert_eq!(actual_cmds.len(), 18);

        for disabled_cmd in [CMD_INTERVAL, CMD_RECORDER, CMD_SCAN, CMD_PDF, CMD_JOIN] {
            assert!(
                !actual_cmds.contains(&disabled_cmd),
                "disabled command {disabled_cmd} must not appear in More menu"
            );
        }

        // No leading, trailing, or adjacent separators.
        assert_ne!(entries.first(), Some(&MoreMenuEntry::Separator));
        assert_ne!(entries.last(), Some(&MoreMenuEntry::Separator));
        for pair in entries.windows(2) {
            assert!(
                !(pair[0] == MoreMenuEntry::Separator && pair[1] == MoreMenuEntry::Separator),
                "adjacent separators in More menu"
            );
        }

        // Separators appear immediately after CMD_FIXED_REGION and CMD_REPEAT.
        let sep_preceding_cmds: Vec<i32> = entries
            .windows(2)
            .filter_map(|pair| match (pair[0], pair[1]) {
                (MoreMenuEntry::Command { cmd, .. }, MoreMenuEntry::Separator) => Some(cmd),
                _ => None,
            })
            .collect();
        assert_eq!(sep_preceding_cmds, vec![CMD_FIXED_REGION, CMD_REPEAT]);
    }

    #[test]
    fn dpi_scaled_collapsed_handle_meets_24x24_target_minimum() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let (pw, ph) = (309, 60);

        for (dpi, expected_peek, expected_snap) in [(96, 24, 16), (120, 30, 20), (144, 36, 24)] {
            assert_eq!(dock_peek_px(dpi), expected_peek, "dpi {dpi}");
            assert_eq!(dock_snap_px(dpi), expected_snap, "dpi {dpi}");

            let top_rc = RECT {
                left: 400,
                top: 0,
                right: 400 + pw,
                bottom: ph,
            };
            let (_, y) = dock_origin(DockEdge::Top, true, top_rc, work, pw, ph, dpi);
            let visible_h = (y + ph) - work.top;
            assert_eq!(visible_h, expected_peek, "top visible height at dpi {dpi}");
            assert!(pw >= expected_peek, "top visible width at dpi {dpi}");

            let left_rc = RECT {
                left: 0,
                top: 200,
                right: pw,
                bottom: 200 + ph,
            };
            let (lx, _) = dock_origin(DockEdge::Left, true, left_rc, work, pw, ph, dpi);
            let visible_w = (lx + pw) - work.left;
            assert_eq!(visible_w, expected_peek, "left visible width at dpi {dpi}");
            assert!(ph >= expected_peek, "left visible height at dpi {dpi}");

            let right_rc = RECT {
                left: work.right - pw,
                top: 200,
                right: work.right,
                bottom: 200 + ph,
            };
            let (rx, _) = dock_origin(DockEdge::Right, true, right_rc, work, pw, ph, dpi);
            let visible_rw = work.right - rx;
            assert_eq!(
                visible_rw, expected_peek,
                "right visible width at dpi {dpi}"
            );
        }
        // Null HWND falls back to 96 DPI in headless tests.
        assert_eq!(window_dpi(std::ptr::null_mut()), DEFAULT_DPI);
    }

    #[test]
    fn escape_dismissal_and_focus_persistence_transitions() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let expanded_rc = RECT {
            left: 500,
            top: 0,
            right: 809,
            bottom: 60,
        };
        let collapsed_rc = RECT {
            left: 500,
            top: -36,
            right: 809,
            bottom: 24,
        };
        let inside_peek = POINT { x: 600, y: 12 };
        let outside = POINT { x: 600, y: 400 };

        let mut st = DockState {
            edge: Some(DockEdge::Top),
            hidden: false,
            focused: true,
            ..Default::default()
        };

        // Focused panel stays expanded even when pointer leaves.
        for _ in 0..5 {
            assert_eq!(st.poll_step(outside, expanded_rc, work, DEFAULT_DPI), None);
            assert!(!st.hidden);
        }

        // Escape collapses without moving the pointer and arms dismissed_until_leave.
        assert_eq!(st.on_escape(), Some((DockEdge::Top, true)));
        assert!(st.hidden);
        assert!(!st.focused);
        assert!(st.dismissed_until_leave);

        // Pointer still sitting on the handle does NOT immediately re-expand.
        assert_eq!(
            st.poll_step(inside_peek, collapsed_rc, work, DEFAULT_DPI),
            None
        );
        assert!(st.hidden);
        assert!(st.dismissed_until_leave);

        // Moving pointer out clears dismissed_until_leave.
        assert_eq!(st.poll_step(outside, collapsed_rc, work, DEFAULT_DPI), None);
        assert!(st.hidden);
        assert!(!st.dismissed_until_leave);

        // Re-entering the handle expands again.
        assert_eq!(
            st.poll_step(inside_peek, collapsed_rc, work, DEFAULT_DPI),
            Some((DockEdge::Top, false))
        );
        assert!(!st.hidden);

        // Pinned panel never auto-hides and ignores Escape dismissal.
        st.pinned = true;
        assert_eq!(st.on_escape(), None);
        for _ in 0..5 {
            assert_eq!(st.poll_step(outside, expanded_rc, work, DEFAULT_DPI), None);
            assert!(!st.hidden);
        }

        // Focus gain or explicit reveal expands a hidden docked panel even if dismissed_until_leave.
        st.pinned = false;
        st.hidden = true;
        st.dismissed_until_leave = true;
        assert_eq!(st.on_focus_gained(), Some((DockEdge::Top, false)));
        assert!(!st.hidden);
        assert!(st.focused);
        assert!(!st.dismissed_until_leave);
    }

    #[test]
    fn startup_placement_never_launches_collapsed_when_dock_hidden_is_true() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let m = panel_metrics(IconSize::Small);
        let saved = PanelState {
            x: Some(500),
            y: Some(0),
            dock_edge: Some(SavedDockEdge::Top),
            dock_hidden: true,
            dock_pinned: true,
        };
        let (x, y, edge, hidden, pinned) =
            restore_initial_placement_in_work(saved, &m, work, 1920, DEFAULT_DPI);
        assert_eq!(edge, Some(DockEdge::Top));
        assert!(!hidden, "docked panel must launch expanded on startup");
        assert!(pinned, "dock_pinned must be restored");
        assert_eq!((x, y), (500, 0));
    }

    #[test]
    fn border_contrast_meets_wcag_3_to_1_and_high_contrast_uses_system_colors() {
        fn channel_lin(c: u8) -> f64 {
            let s = c as f64 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        fn rel_lum(color: u32) -> f64 {
            let r = (color & 0xFF) as u8;
            let g = ((color >> 8) & 0xFF) as u8;
            let b = ((color >> 16) & 0xFF) as u8;
            0.2126 * channel_lin(r) + 0.7152 * channel_lin(g) + 0.0722 * channel_lin(b)
        }
        fn contrast(a: u32, b: u32) -> f64 {
            let (l1, l2) = (rel_lum(a), rel_lum(b));
            let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
            (hi + 0.05) / (lo + 0.05)
        }

        let dummy_sys = SystemColors {
            window: rgb(0x00, 0x00, 0x00),
            window_text: rgb(0xFF, 0xFF, 0xFF),
            window_frame: rgb(0x00, 0xFF, 0xFF),
            highlight: rgb(0xFF, 0xFF, 0x00),
        };
        let normal = resolve_palette(false, dummy_sys);
        assert_eq!(normal.outer_border, rgb(0x6E, 0x6E, 0x6E));
        assert!(contrast(normal.outer_border, rgb(0xFF, 0xFF, 0xFF)) >= 5.0);
        assert!(contrast(normal.outer_border, rgb(0xF0, 0xF0, 0xF0)) >= 4.4);
        assert!(contrast(normal.outer_border, normal.bg) >= 4.1);
        assert!(contrast(normal.inner_border, rgb(0x1E, 0x1E, 0x1E)) >= 3.0);
        assert!(contrast(normal.focus_ring, normal.bg) >= 3.0);

        let hc = resolve_palette(true, dummy_sys);
        assert_eq!(hc.bg, dummy_sys.window);
        assert_eq!(hc.text, dummy_sys.window_text);
        assert_eq!(hc.outer_border, dummy_sys.window_frame);
        assert_eq!(hc.focus_ring, dummy_sys.highlight);
    }

    #[test]
    fn a11y_snapshot_exposes_all_fourteen_buttons_with_localized_names() {
        let m = panel_metrics(IconSize::Small);
        let snap = build_a11y_snapshot(&m);
        let root = snap.node(NodeId::ROOT).expect("root node");
        assert_eq!(root.children.len(), 14, "2 titlebar + 12 toolbar buttons");
        for &cid in &root.children {
            let n = snap.node(cid).expect("child button");
            assert_eq!(n.role, ControlRole::Button);
            assert!(n.can_invoke);
            assert!(
                !n.name.is_empty(),
                "button {:?} missing localized name",
                cid
            );
            assert!(n.rect_client.right > n.rect_client.left);
            assert!(n.rect_client.bottom > n.rect_client.top);
            assert!(node_id_to_command(cid).is_some());
        }
    }

    #[test]
    fn panel_focus_rect_title_buttons_stay_within_button_bounds_across_dpi_and_tiers() {
        for dpi in [96, 120, 144, 192] {
            for tier in IconSize::ALL {
                let m = panel_metrics_for_dpi(tier, dpi);
                let min_btn = minimize_button_rect(&m);
                let close_btn = close_button_rect(&m);
                let min_focus = panel_focus_rect(PanelFocusItem::Minimize, &m);
                let close_focus = panel_focus_rect(PanelFocusItem::Close, &m);

                assert!(
                    min_focus.left >= min_btn.left
                        && min_focus.top >= min_btn.top
                        && min_focus.right <= min_btn.right
                        && min_focus.bottom <= min_btn.bottom
                        && min_focus.right > min_focus.left
                        && min_focus.bottom > min_focus.top,
                    "minimize focus rect out of bounds at {dpi} DPI / {tier:?}"
                );
                assert!(
                    close_focus.left >= close_btn.left
                        && close_focus.top >= close_btn.top
                        && close_focus.right <= close_btn.right
                        && close_focus.bottom <= close_btn.bottom
                        && close_focus.right > close_focus.left
                        && close_focus.bottom > close_focus.top,
                    "close focus rect out of bounds at {dpi} DPI / {tier:?}"
                );
                assert!(
                    min_focus.right <= close_focus.left,
                    "minimize and close focus rects overlap at {dpi} DPI / {tier:?}"
                );
            }
        }
    }

    #[test]
    fn icon_coord_scales_proportionally_without_clipping_across_dpi_and_tiers() {
        // 96-DPI Small tier (size == 16) is exact identity for every grid point.
        for v in 0..=16 {
            assert_eq!(icon_coord(v, 16), v);
        }
        assert_eq!(icon_stroke_width(96), 1);

        for dpi in [96, 120, 144, 192] {
            let stroke = icon_stroke_width(dpi);
            assert!(stroke >= 1, "stroke must be >= 1 at {dpi} DPI");
            for tier in IconSize::ALL {
                let m = panel_metrics_for_dpi(tier, dpi);
                assert_eq!(icon_coord(0, m.icon), 0);
                assert_eq!(icon_coord(16, m.icon), m.icon);
                let mut prev = 0;
                for v in 0..=16 {
                    let mapped = icon_coord(v, m.icon);
                    assert!(
                        (0..=m.icon).contains(&mapped),
                        "mapped coord {mapped} outside 0..={} at {dpi} DPI / {tier:?}",
                        m.icon
                    );
                    assert!(
                        mapped >= prev,
                        "icon_coord must be monotonic at {dpi} DPI / {tier:?}"
                    );
                    prev = mapped;
                }
            }
        }
    }

    #[test]
    fn a11y_snapshot_tracks_panel_focus_and_set_focus_action() {
        let m = panel_metrics(IconSize::Small);
        // Save and restore PANEL_FOCUS so test ordering stays isolated.
        let prev = {
            let st = PANEL_FOCUS.lock().unwrap();
            (st.has_focus, st.list.index())
        };

        {
            let mut st = PANEL_FOCUS.lock().unwrap();
            st.has_focus = false;
        }
        assert_eq!(build_a11y_snapshot(&m).focused, None);

        assert!(apply_panel_a11y_set_focus(NODE_BTN_CLOSE));
        assert_eq!(build_a11y_snapshot(&m).focused, Some(NODE_BTN_CLOSE));

        assert!(apply_panel_a11y_set_focus(NodeId(NODE_TOOLBAR_BASE)));
        assert_eq!(
            build_a11y_snapshot(&m).focused,
            Some(NodeId(NODE_TOOLBAR_BASE))
        );

        // Unknown node id is rejected without changing focus.
        assert!(!apply_panel_a11y_set_focus(NodeId(9999)));
        assert_eq!(
            build_a11y_snapshot(&m).focused,
            Some(NodeId(NODE_TOOLBAR_BASE))
        );

        {
            let mut st = PANEL_FOCUS.lock().unwrap();
            st.has_focus = prev.0;
            st.list.set(prev.1, panel_focus_items().len());
        }
    }
}
