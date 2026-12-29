use std::mem;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP,
    NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NINF_KEY, NIN_BALLOONUSERCLICK,
    NIN_SELECT, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, NOTIFYICON_VERSION_4,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, HICON, ICONINFO, WM_CONTEXTMENU, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_RBUTTONUP,
};

use crate::config::IconSize;
use crate::editor::host::EditorHandle;

const TRAY_ICON_UID: u32 = 1;
/// `NIN_KEYSELECT = NIN_SELECT | NINF_KEY` from `shellapi.h` (not re-exported
/// as a standalone constant by `windows-sys` 0.101).
pub(super) const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

/// Owned handle of the currently active tray icon so icon refreshes can
/// destroy the previous `HICON` and shell teardown can destroy the final one.
static ACTIVE_TRAY_ICON: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
static TRAY_V4_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Decoded action from a `WM_USER_FSC_TRAY` callback message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TrayAction {
    /// Restore and focus the main capture panel (`NIN_SELECT`, `NIN_KEYSELECT`,
    /// or left-click / double-click).
    Activate,
    /// Open the tray context menu (`WM_CONTEXTMENU`, or `WM_RBUTTONUP` when
    /// `NOTIFYICON_VERSION_4` is unavailable).
    ContextMenu { anchor: Option<(i32, i32)> },
    /// User clicked the tray balloon notification (`NIN_BALLOONUSERCLICK`).
    BalloonClick,
}

/// Decode a tray callback `(wParam, lParam)` under `NOTIFYICON_VERSION_4` (or
/// legacy fallback when `v4_active` is false).
pub(super) fn decode_tray_event(wp: WPARAM, lp: LPARAM, v4_active: bool) -> Option<TrayAction> {
    let event = (lp & 0xFFFF) as u32;
    match event {
        e if e == NIN_SELECT || e == NIN_KEYSELECT => Some(TrayAction::Activate),
        e if e == NIN_BALLOONUSERCLICK => Some(TrayAction::BalloonClick),
        WM_LBUTTONUP | WM_LBUTTONDBLCLK => Some(TrayAction::Activate),
        WM_CONTEXTMENU => {
            let x = (wp & 0xFFFF) as i16 as i32;
            let y = ((wp >> 16) & 0xFFFF) as i16 as i32;
            let anchor = if v4_active && (x != 0 || y != 0) {
                Some((x, y))
            } else {
                None
            };
            Some(TrayAction::ContextMenu { anchor })
        }
        WM_RBUTTONUP if !v4_active => Some(TrayAction::ContextMenu { anchor: None }),
        _ => None,
    }
}

pub(super) fn tray_v4_active() -> bool {
    TRAY_V4_ACTIVE.load(Ordering::Acquire)
}

/// Localized tooltip text for the system tray notification icon.
pub(super) fn tray_tooltip_text() -> &'static str {
    crate::i18n::t("app.title")
}

/// Query the bounding screen rectangle of the system tray icon via
/// `Shell_NotifyIconGetRect` for keyboard-triggered menu anchoring.
pub(super) fn tray_icon_rect(hwnd: HWND) -> Option<RECT> {
    if hwnd.is_null() {
        return None;
    }
    let mut id: NOTIFYICONIDENTIFIER = unsafe { mem::zeroed() };
    id.cbSize = mem::size_of::<NOTIFYICONIDENTIFIER>() as u32;
    id.hWnd = hwnd;
    id.uID = TRAY_ICON_UID;
    let mut rc = RECT::default();
    let hr = unsafe { Shell_NotifyIconGetRect(&id, &mut rc) };
    if hr >= 0 && (rc.right > rc.left || rc.bottom > rc.top) {
        Some(rc)
    } else {
        None
    }
}

/// Resolve the screen anchor point for a tray context menu. Prefers the exact
/// pointer coordinate when inside the tray icon rectangle, and uses the tray
/// icon rectangle center from `Shell_NotifyIconGetRect` for keyboard triggers.
pub(super) fn resolve_tray_menu_anchor(
    hwnd: HWND,
    event_anchor: Option<(i32, i32)>,
) -> Option<POINT> {
    if let Some(rc) = tray_icon_rect(hwnd) {
        if let Some((x, y)) = event_anchor {
            if x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom {
                return Some(POINT { x, y });
            }
        }
        return Some(POINT {
            x: (rc.left + rc.right) / 2,
            y: (rc.top + rc.bottom) / 2,
        });
    }
    event_anchor.map(|(x, y)| POINT { x, y })
}

/// Update the tray icon tooltip text in place (e.g. after switching UI language).
pub(super) fn refresh_tray_tooltip(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    let mut nid: NOTIFYICONDATAW = unsafe { mem::zeroed() };
    nid.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_UID;
    nid.uFlags = NIF_TIP;
    let tip = tray_tooltip_text();
    for (dst, ch) in nid.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
        *dst = ch;
    }
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Shows a tray balloon notification (used when a background update download
/// has been verified and is ready to install).
pub(super) fn show_tray_balloon(hwnd: HWND, title: &str, body: &str) {
    if hwnd.is_null() {
        return;
    }
    let mut nid: NOTIFYICONDATAW = unsafe { mem::zeroed() };
    nid.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_UID;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    for (dst, ch) in nid
        .szInfoTitle
        .iter_mut()
        .take(63)
        .zip(title.encode_utf16())
    {
        *dst = ch;
    }
    for (dst, ch) in nid.szInfo.iter_mut().take(255).zip(body.encode_utf16()) {
        *dst = ch;
    }
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Swap in `new_icon` as the active tray `HICON`, destroying any previous
/// owned handle.
unsafe fn replace_active_tray_icon(new_icon: HICON) {
    let prev = ACTIVE_TRAY_ICON.swap(new_icon, Ordering::AcqRel);
    if !prev.is_null() && prev != new_icon {
        DestroyIcon(prev);
    }
}

/// Which notification icon the tray shows for a tier (issue #47 / #74).
/// Each tier renders a dedicated `size`×`size` BGRA bitmap rather than scaling
/// a single stock `IDI_APPLICATION` icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TrayIconSpec {
    pub(super) size: i32,
}

pub(super) fn tray_icon_for(tier: IconSize) -> TrayIconSpec {
    TrayIconSpec {
        size: tier.pixels(),
    }
}

/// Render a crisp `size`×`size` BGRA viewfinder icon for the system tray
/// (issue #74): blue rounded frame, white inner aperture, and red capture dot.
pub(super) fn render_tray_bgra(size: i32) -> Vec<u8> {
    let s = size.max(1) as usize;
    let mut buf = vec![0u8; s * s * 4];
    let pad = (s / 8).max(1);
    let border = (s / 8).max(1);
    let cx = s as f32 / 2.0 - 0.5;
    let r2 = ((s as f32 * 0.22).max(1.5)).powi(2);

    for y in 0..s {
        for x in 0..s {
            let idx = (y * s + x) * 4;
            let in_outer = x >= pad && x < s - pad && y >= pad && y < s - pad;
            if !in_outer {
                continue;
            }
            let on_frame = x < pad + border
                || x >= s - pad - border
                || y < pad + border
                || y >= s - pad - border;
            let dx = x as f32 - cx;
            let dy = y as f32 - cx;
            let in_dot = dx * dx + dy * dy <= r2;
            let (b, g, r, a) = if in_dot {
                (0x33u8, 0x44u8, 0xE8u8, 0xFFu8)
            } else if on_frame {
                (0xD7u8, 0x78u8, 0x00u8, 0xFFu8)
            } else {
                (0xFAu8, 0xFAu8, 0xFAu8, 0xFFu8)
            };
            buf[idx] = b;
            buf[idx + 1] = g;
            buf[idx + 2] = r;
            buf[idx + 3] = a;
        }
    }
    buf
}

/// Build a native `size`×`size` `HICON` from `render_tray_bgra`.
unsafe fn load_tray_icon(spec: TrayIconSpec) -> HICON {
    let bgra = render_tray_bgra(spec.size);
    let color = CreateBitmap(spec.size, spec.size, 1, 32, bgra.as_ptr() as *const _);
    if color.is_null() {
        return std::ptr::null_mut();
    }
    let mask_bytes = vec![0u8; ((spec.size as usize).div_ceil(16) * 2) * spec.size as usize];
    let mask = CreateBitmap(spec.size, spec.size, 1, 1, mask_bytes.as_ptr() as *const _);
    if mask.is_null() {
        DeleteObject(color as _);
        return std::ptr::null_mut();
    }
    let mut ii: ICONINFO = mem::zeroed();
    ii.fIcon = 1;
    ii.hbmMask = mask;
    ii.hbmColor = color;
    let hicon = CreateIconIndirect(&ii);
    DeleteObject(mask as _);
    DeleteObject(color as _);
    hicon
}

/// RAII guard for the system-tray notification icon and its owned `HICON`.
///
/// On drop (normal exit or unwind), removes the icon from the shell tray via
/// `Shell_NotifyIconW(NIM_DELETE, ...)` and destroys the active `HICON` with
/// `DestroyIcon`.
pub(super) struct TrayGuard {
    hwnd: HWND,
    active: bool,
}

impl TrayGuard {
    /// Explicitly tear down the tray icon and destroy its active `HICON`.
    /// Safe to call more than once; subsequent calls are no-ops.
    pub(super) fn remove(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        remove_tray(self.hwnd);
    }
}

impl Drop for TrayGuard {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Remove the notification icon via `Shell_NotifyIconW(NIM_DELETE, ...)` and
/// destroy the active owned `HICON`.
pub(super) fn remove_tray(hwnd: HWND) {
    if !hwnd.is_null() {
        let mut nid: NOTIFYICONDATAW = unsafe { mem::zeroed() };
        nid.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ICON_UID;
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }
    unsafe {
        replace_active_tray_icon(std::ptr::null_mut());
    }
}

#[must_use = "keep TrayGuard alive for the shell lifetime so NIM_DELETE and DestroyIcon run on exit"]
pub(super) fn add_tray(hwnd: HWND, tier: IconSize) -> TrayGuard {
    // NIF_ICON requires a valid hIcon; without one Windows 11 silently
    // drops the notification. The icon edge follows the active tier
    // (issue #47); a placeholder stock icon is fine for the skeleton.
    let hicon = unsafe { load_tray_icon(tray_icon_for(tier)) };
    let mut nid: NOTIFYICONDATAW = unsafe { mem::zeroed() };
    nid.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_UID;
    nid.uFlags = NIF_MESSAGE | NIF_TIP | NIF_ICON;
    nid.hIcon = hicon;
    nid.uCallbackMessage = WM_USER_FSC_TRAY;
    let tip = tray_tooltip_text();
    for (dst, ch) in nid.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
        *dst = ch;
    }
    let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 };
    if added {
        let mut ver_nid: NOTIFYICONDATAW = unsafe { mem::zeroed() };
        ver_nid.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
        ver_nid.hWnd = hwnd;
        ver_nid.uID = TRAY_ICON_UID;
        ver_nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let v4_ok = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &ver_nid) != 0 };
        TRAY_V4_ACTIVE.store(v4_ok, Ordering::Release);
        unsafe {
            replace_active_tray_icon(hicon);
        }
        TrayGuard { hwnd, active: true }
    } else {
        TRAY_V4_ACTIVE.store(false, Ordering::Release);
        if !hicon.is_null() {
            unsafe {
                DestroyIcon(hicon);
            }
        }
        TrayGuard {
            hwnd,
            active: false,
        }
    }
}

/// Tray callback message (arbitrary; the original uses TTntTrayIcon which
/// posts WM_TRAYNOTIFY-equivalents to the panel).
pub(super) const WM_USER_FSC_TRAY: u32 = 0x8001;
/// Panel button / tray command: wParam = mode, lParam = panel HWND.
pub const WM_USER_FSC_PANEL: u32 = 0x8002;

/// Tray-notification backend, injected so the tier-change path can be
/// asserted without a real notification icon (issue #22 验收③).
pub trait TrayIconSink: 'static {
    /// Re-set the notification icon for the chosen tier (NIM_MODIFY/NIF_ICON).
    fn set_tier(&self, tier: IconSize);
}

/// Win32 backend: updates the existing tray icon in place. The tier selects
/// the icon size through [`tray_icon_for`]; the placeholder build still loads
/// the shared stock icon until per-tier `.ico` assets exist.
pub(super) struct WinTraySink {
    pub(super) hwnd: HWND,
}

impl TrayIconSink for WinTraySink {
    fn set_tier(&self, tier: IconSize) {
        if self.hwnd.is_null() {
            return;
        }
        let hicon = unsafe { load_tray_icon(tray_icon_for(tier)) };
        if hicon.is_null() {
            return;
        }
        let mut nid: NOTIFYICONDATAW = unsafe { mem::zeroed() };
        nid.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_UID;
        nid.uFlags = NIF_ICON;
        nid.hIcon = hicon;
        let updated = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) != 0 };
        if updated {
            unsafe {
                replace_active_tray_icon(hicon);
            }
        } else {
            unsafe {
                DestroyIcon(hicon);
            }
        }
    }
}

/// Pure lifecycle state machine mirroring the tray icon ownership protocol,
/// exposed to unit tests so replacement and teardown semantics can be verified
/// without a live desktop notification area.
#[cfg(test)]
pub(super) struct TrayLifecycle<H: Copy + Eq, D: FnMut(H), R: FnMut()> {
    active_icon: Option<H>,
    installed: bool,
    destroy_icon: D,
    delete_tray: R,
}

#[cfg(test)]
impl<H: Copy + Eq, D: FnMut(H), R: FnMut()> TrayLifecycle<H, D, R> {
    pub(super) fn new(destroy_icon: D, delete_tray: R) -> Self {
        Self {
            active_icon: None,
            installed: false,
            destroy_icon,
            delete_tray,
        }
    }

    pub(super) fn add(&mut self, icon: H, notify_ok: bool) {
        if notify_ok {
            self.installed = true;
            if let Some(prev) = self.active_icon.replace(icon) {
                if prev != icon {
                    (self.destroy_icon)(prev);
                }
            }
        } else {
            (self.destroy_icon)(icon);
        }
    }

    pub(super) fn update(&mut self, icon: H, notify_ok: bool) {
        if notify_ok {
            if let Some(prev) = self.active_icon.replace(icon) {
                if prev != icon {
                    (self.destroy_icon)(prev);
                }
            }
        } else {
            (self.destroy_icon)(icon);
        }
    }

    pub(super) fn teardown(&mut self) {
        if self.installed {
            self.installed = false;
            (self.delete_tray)();
        }
        if let Some(prev) = self.active_icon.take() {
            (self.destroy_icon)(prev);
        }
    }
}

#[cfg(test)]
impl<H: Copy + Eq, D: FnMut(H), R: FnMut()> Drop for TrayLifecycle<H, D, R> {
    fn drop(&mut self) {
        self.teardown();
    }
}

/// Apply a tier change across the panel, Draw page and tray in one place.
/// Split out from the message loop so each refresh side can be asserted in
/// a headless test (issue #22 验收③).
pub(super) fn apply_icon_size_change(
    panel: HWND,
    editor: &Option<EditorHandle>,
    sink: &dyn TrayIconSink,
    tier: IconSize,
) {
    crate::main_panel::apply_tier(panel, tier);
    if let Some(editor) = editor {
        editor.set_icon_size(tier);
    }
    sink.set_tier(tier);
    // An open preview reads the shared tier slot on its next repaint; queue
    // that repaint so the change shows without a restart (issue #47).
    if let Some(h) = crate::preview::hwnd() {
        unsafe {
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(h, std::ptr::null(), 1);
        }
    }
}
