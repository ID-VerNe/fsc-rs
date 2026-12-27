//! Shared keyboard cursor stepping, modifier scaling, and Win32 live-status
//! announcer for capture overlays (WCAG 2.2 SC 2.1.1 / SC 4.1.3).

use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Accessibility::NotifyWinEvent;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_DOWN, VK_END, VK_HOME, VK_INSERT, VK_LEFT, VK_LWIN, VK_MENU,
    VK_RIGHT, VK_RWIN, VK_SHIFT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetClassNameW, GetCursorPos, GetWindowTextW, SetCursorPos,
    SetWindowTextW, CHILDID_SELF, EVENT_OBJECT_LIVEREGIONCHANGED, EVENT_OBJECT_NAMECHANGE,
    OBJID_CLIENT, WS_CHILD,
};

use crate::capture::freeze::DesktopRect;

/// Fine cursor step when no modifier is held.
pub const STEP_FINE: i32 = 1;
/// Medium cursor step when Shift is held.
pub const STEP_MEDIUM: i32 = 10;
/// Coarse cursor step when Ctrl is held.
pub const STEP_COARSE: i32 = 50;

/// Default debounce interval for rapid status announcements (ms).
pub const DEFAULT_DEBOUNCE_MS: u64 = 80;

/// Compute the pixel step size for keyboard cursor navigation.
///
/// - Plain arrow: 1 px
/// - Shift + arrow: 10 px
/// - Ctrl + arrow: 50 px
pub fn step_for_modifiers(shift: bool, ctrl: bool) -> i32 {
    if ctrl {
        STEP_COARSE
    } else if shift {
        STEP_MEDIUM
    } else {
        STEP_FINE
    }
}

/// Read the live Shift and Ctrl modifier state from Win32.
pub fn current_modifiers() -> (bool, bool) {
    unsafe {
        let shift = GetAsyncKeyState(VK_SHIFT as i32) < 0;
        let ctrl = GetAsyncKeyState(VK_CONTROL as i32) < 0;
        (shift, ctrl)
    }
}

/// Read the live Alt (`VK_MENU`) modifier state from Win32.
pub fn alt_is_down() -> bool {
    unsafe { GetAsyncKeyState(VK_MENU as i32) < 0 }
}

/// Evaluate whether a single-character overlay shortcut should fire under `mode`.
pub const fn single_key_shortcut_allowed(
    mode: crate::config::SingleKeyShortcutMode,
    ctrl: bool,
    alt: bool,
) -> bool {
    mode.matches_single_key(ctrl, alt)
}

/// Returns true when a screen-reader or OS modifier key (Alt, Win, Insert)
/// is held so low-level keyboard hooks (`WH_KEYBOARD_LL`) pass those chords
/// through `CallNextHookEx` untouched.
pub fn has_screen_reader_or_os_modifier() -> bool {
    unsafe {
        GetAsyncKeyState(VK_MENU as i32) < 0
            || GetAsyncKeyState(VK_LWIN as i32) < 0
            || GetAsyncKeyState(VK_RWIN as i32) < 0
            || GetAsyncKeyState(VK_INSERT as i32) < 0
    }
}

/// Returns true for virtual-key codes that are pure modifier keys (including
/// left/right variants emitted by `WH_KEYBOARD_LL`).
pub fn is_modifier_vk(vk: u16) -> bool {
    matches!(
        vk,
        0x10 // VK_SHIFT
        | 0x11 // VK_CONTROL
        | 0x12 // VK_MENU
        | 0x5B // VK_LWIN
        | 0x5C // VK_RWIN
        | 0xA0 // VK_LSHIFT
        | 0xA1 // VK_RSHIFT
        | 0xA2 // VK_LCONTROL
        | 0xA3 // VK_RCONTROL
        | 0xA4 // VK_LMENU
        | 0xA5 // VK_RMENU
    )
}

/// Map an arrow virtual-key code to a `(dx, dy)` step scaled by modifiers.
pub fn arrow_delta(vk: u16, shift: bool, ctrl: bool) -> Option<(i32, i32)> {
    let step = step_for_modifiers(shift, ctrl);
    match vk {
        x if x == VK_LEFT => Some((-step, 0)),
        x if x == VK_RIGHT => Some((step, 0)),
        x if x == VK_UP => Some((0, -step)),
        x if x == VK_DOWN => Some((0, step)),
        _ => None,
    }
}

/// Clamp screen coordinates `(x, y)` to the inclusive bounds of `desktop`.
pub fn clamp_point_to_desktop(x: i32, y: i32, desktop: DesktopRect) -> (i32, i32) {
    let max_x = desktop.left + desktop.width.saturating_sub(1).max(0);
    let max_y = desktop.top + desktop.height.saturating_sub(1).max(0);
    (x.clamp(desktop.left, max_x), y.clamp(desktop.top, max_y))
}

/// Advance `(x, y)` by `(dx, dy)` and clamp to `desktop`.
pub fn step_point_on_desktop(x: i32, y: i32, dx: i32, dy: i32, desktop: DesktopRect) -> (i32, i32) {
    clamp_point_to_desktop(x.saturating_add(dx), y.saturating_add(dy), desktop)
}

/// Compute a Home/End desktop edge jump from `(x, y)` clamped to `desktop`.
///
/// - `Home`: jump to the left edge of the virtual desktop (top-left with Ctrl).
/// - `End`: jump to the right edge of the virtual desktop (bottom-right with Ctrl).
pub fn edge_jump_on_desktop(
    x: i32,
    y: i32,
    vk: u16,
    ctrl: bool,
    desktop: DesktopRect,
) -> Option<(i32, i32)> {
    let max_x = desktop.left + desktop.width.saturating_sub(1).max(0);
    let max_y = desktop.top + desktop.height.saturating_sub(1).max(0);
    let _ = x;
    match vk {
        k if k == VK_HOME => {
            let ny = if ctrl {
                desktop.top
            } else {
                y.clamp(desktop.top, max_y)
            };
            Some((desktop.left, ny))
        }
        k if k == VK_END => {
            let ny = if ctrl {
                max_y
            } else {
                y.clamp(desktop.top, max_y)
            };
            Some((max_x, ny))
        }
        _ => None,
    }
}

/// Compute the next cursor position for an arrow or Home/End key without
/// touching Win32 state.
pub fn next_cursor_for_key(
    x: i32,
    y: i32,
    vk: u16,
    shift: bool,
    ctrl: bool,
    desktop: DesktopRect,
) -> Option<(i32, i32)> {
    if let Some((dx, dy)) = arrow_delta(vk, shift, ctrl) {
        return Some(step_point_on_desktop(x, y, dx, dy, desktop));
    }
    edge_jump_on_desktop(x, y, vk, ctrl, desktop)
}

/// Move the OS cursor in response to an arrow or Home/End key, clamped to
/// `desktop`. Returns the new screen coordinates when the key was handled.
pub unsafe fn move_cursor_by_key(
    vk: u16,
    shift: bool,
    ctrl: bool,
    desktop: DesktopRect,
) -> Option<(i32, i32)> {
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    let (nx, ny) = next_cursor_for_key(pt.x, pt.y, vk, shift, ctrl, desktop)?;
    SetCursorPos(nx, ny);
    Some((nx, ny))
}

/// Format a screen-reader status announcement for parent-window hierarchy
/// escalation in `window_overlay`.
pub fn format_window_depth_status(depth: usize, chain_len: usize, title: &str) -> String {
    let total = chain_len.max(1);
    let level = (depth + 1).min(total);
    let clean = title.trim();
    let label = if clean.is_empty() {
        "Untitled window"
    } else {
        clean
    };
    format!("Level {level} of {total}: {label}")
}

/// Format a screen-reader status announcement for scrolling capture mode
/// transitions.
pub fn format_scroll_mode_status(mode: &str, detail: Option<&str>) -> String {
    match detail.map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => format!("Scroll capture: {mode}. {d}"),
        None => format!("Scroll capture: {mode}"),
    }
}

/// Read a human-readable window title for `hwnd`, falling back to its Win32
/// class name when the title is empty.
pub unsafe fn window_title(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 256];
    let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n > 0 {
        let s = String::from_utf16_lossy(&buf[..n as usize]);
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let cn = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if cn > 0 {
        let s = String::from_utf16_lossy(&buf[..cn as usize]);
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "Window".to_string()
}

/// Pure deduplication and debounce gate for status announcements.
#[derive(Debug, Clone)]
pub struct StatusAnnouncerCore {
    last_text: String,
    last_sent_ms: Option<u64>,
    debounce_ms: u64,
}

impl StatusAnnouncerCore {
    pub fn new(debounce_ms: u64) -> Self {
        Self {
            last_text: String::new(),
            last_sent_ms: None,
            debounce_ms,
        }
    }

    /// Decide whether `text` should be announced at `now_ms`.
    ///
    /// - Empty or whitespace-only messages are suppressed.
    /// - Identical consecutive messages are deduplicated.
    /// - When `force` is false, messages arriving within `debounce_ms` of the
    ///   previous announcement are suppressed to avoid flooding screen-reader
    ///   speech queues during rapid wheel ticks or held arrow keys.
    pub fn accept(&mut self, text: &str, now_ms: u64, force: bool) -> bool {
        let clean = text.trim();
        if clean.is_empty() || clean == self.last_text {
            return false;
        }
        if !force {
            if let Some(prev) = self.last_sent_ms {
                if now_ms.saturating_sub(prev) < self.debounce_ms {
                    return false;
                }
            }
        }
        self.last_text.clear();
        self.last_text.push_str(clean);
        self.last_sent_ms = Some(now_ms);
        true
    }

    pub fn last_text(&self) -> &str {
        &self.last_text
    }
}

/// Lightweight Win32 live-status announcer backed by a hidden non-focusable
/// `STATIC` child window. Updates never steal keyboard focus (WCAG 2.2 SC 4.1.3).
pub struct StatusAnnouncer {
    hwnd: HWND,
    core: StatusAnnouncerCore,
    epoch: Instant,
}

impl Default for StatusAnnouncer {
    fn default() -> Self {
        Self::empty()
    }
}

impl StatusAnnouncer {
    /// An unattached announcer (no-op until `attach` is called).
    pub fn empty() -> Self {
        Self {
            hwnd: ptr::null_mut(),
            core: StatusAnnouncerCore::new(DEFAULT_DEBOUNCE_MS),
            epoch: Instant::now(),
        }
    }

    /// Create a hidden `STATIC` child control under `parent` for live-status
    /// announcements. Does not show or focus the child control.
    pub unsafe fn attach(&mut self, parent: HWND) {
        self.detach();
        if parent.is_null() {
            return;
        }
        let hinst = GetModuleHandleA(ptr::null());
        let cls = crate::i18n::wide_nul("STATIC");
        let empty = crate::i18n::wide_nul("");
        // WS_CHILD without WS_VISIBLE or WS_TABSTOP: never receives focus or
        // paints over the overlay.
        self.hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            empty.as_ptr(),
            WS_CHILD,
            0,
            0,
            1,
            1,
            parent,
            ptr::null_mut(),
            hinst,
            ptr::null(),
        );
    }

    /// Destroy the hidden status child if still alive.
    pub unsafe fn detach(&mut self) {
        if !self.hwnd.is_null() {
            DestroyWindow(self.hwnd);
            self.hwnd = ptr::null_mut();
        }
    }

    /// Announce a discrete state/mode transition immediately (deduplicated,
    /// bypassing the rapid-scroll debounce window).
    pub fn announce_immediate(&mut self, text: &str) {
        self.announce_with_mode(text, true);
    }

    fn announce_with_mode(&mut self, text: &str, force: bool) {
        let now_ms = self
            .epoch
            .elapsed()
            .min(Duration::from_secs(u64::MAX / 1000))
            .as_millis() as u64;
        if !self.core.accept(text, now_ms, force) {
            return;
        }
        if self.hwnd.is_null() {
            return;
        }
        let wide = crate::i18n::wide_nul(self.core.last_text());
        unsafe {
            SetWindowTextW(self.hwnd, wide.as_ptr());
            NotifyWinEvent(
                EVENT_OBJECT_NAMECHANGE,
                self.hwnd,
                OBJID_CLIENT,
                CHILDID_SELF as i32,
            );
            NotifyWinEvent(
                EVENT_OBJECT_LIVEREGIONCHANGED,
                self.hwnd,
                OBJID_CLIENT,
                CHILDID_SELF as i32,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dual_monitor_desktop() -> DesktopRect {
        DesktopRect {
            left: -1920,
            top: 0,
            width: 3840,
            height: 1080,
        }
    }

    #[test]
    fn step_scaling_matches_modifiers() {
        assert_eq!(step_for_modifiers(false, false), 1);
        assert_eq!(step_for_modifiers(true, false), 10);
        assert_eq!(step_for_modifiers(false, true), 50);
        assert_eq!(step_for_modifiers(true, true), 50);
    }

    #[test]
    fn arrow_delta_maps_directions_and_ignores_non_arrows() {
        assert_eq!(arrow_delta(VK_LEFT, false, false), Some((-1, 0)));
        assert_eq!(arrow_delta(VK_RIGHT, true, false), Some((10, 0)));
        assert_eq!(arrow_delta(VK_UP, false, true), Some((0, -50)));
        assert_eq!(arrow_delta(VK_DOWN, true, true), Some((0, 50)));
        assert_eq!(arrow_delta(0x41, false, false), None);
    }

    #[test]
    fn cursor_stepping_clamps_to_multi_monitor_desktop() {
        let d = dual_monitor_desktop();
        assert_eq!(step_point_on_desktop(-1915, 5, -50, -50, d), (-1920, 0));
        assert_eq!(step_point_on_desktop(1910, 1075, 50, 50, d), (1919, 1079));
        assert_eq!(step_point_on_desktop(0, 500, 10, -10, d), (10, 490));
    }

    #[test]
    fn home_and_end_jump_to_desktop_edges() {
        let d = dual_monitor_desktop();
        assert_eq!(
            next_cursor_for_key(100, 500, VK_HOME, false, false, d),
            Some((-1920, 500))
        );
        assert_eq!(
            next_cursor_for_key(100, 500, VK_END, false, false, d),
            Some((1919, 500))
        );
        assert_eq!(
            next_cursor_for_key(100, 500, VK_HOME, false, true, d),
            Some((-1920, 0))
        );
        assert_eq!(
            next_cursor_for_key(100, 500, VK_END, false, true, d),
            Some((1919, 1079))
        );
    }

    #[test]
    fn format_window_depth_status_handles_titles_and_bounds() {
        assert_eq!(
            format_window_depth_status(0, 3, "Address Bar"),
            "Level 1 of 3: Address Bar"
        );
        assert_eq!(
            format_window_depth_status(2, 3, "File Explorer"),
            "Level 3 of 3: File Explorer"
        );
        assert_eq!(
            format_window_depth_status(1, 2, "   "),
            "Level 2 of 2: Untitled window"
        );
    }

    #[test]
    fn format_scroll_mode_status_includes_optional_detail() {
        assert_eq!(
            format_scroll_mode_status("Custom", Some("Press Enter to set start corner")),
            "Scroll capture: Custom. Press Enter to set start corner"
        );
        assert_eq!(
            format_scroll_mode_status("Auto", None),
            "Scroll capture: Auto"
        );
    }

    #[test]
    fn status_announcer_core_deduplicates_and_debounces() {
        let mut core = StatusAnnouncerCore::new(100);
        assert!(!core.accept("   ", 0, false));
        assert!(core.accept("Level 1 of 3: Button", 10, false));
        // Duplicate text is suppressed even after debounce expires.
        assert!(!core.accept("Level 1 of 3: Button", 500, false));
        // Rapid change within debounce window is suppressed when not forced.
        assert!(!core.accept("Level 2 of 3: Toolbar", 50, false));
        // After debounce expires, the new message is accepted.
        assert!(core.accept("Level 2 of 3: Toolbar", 120, false));
        // Forced discrete transition bypasses debounce.
        assert!(core.accept("Level 3 of 3: Window", 130, true));
    }
}
