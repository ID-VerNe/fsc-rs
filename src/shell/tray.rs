use std::mem;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconA, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_MODIFY, NOTIFYICONDATAA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

use crate::config::IconSize;
use crate::editor::host::EditorHandle;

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
    let mask_bytes = vec![0u8; ((spec.size as usize + 15) / 16 * 2) * spec.size as usize];
    let mask = CreateBitmap(spec.size, spec.size, 1, 1, mask_bytes.as_ptr() as *const _);
    let mut ii: ICONINFO = mem::zeroed();
    ii.fIcon = 1;
    ii.hbmMask = mask;
    ii.hbmColor = color;
    let hicon = CreateIconIndirect(&ii);
    if !mask.is_null() {
        DeleteObject(mask as _);
    }
    DeleteObject(color as _);
    hicon
}

pub(super) fn add_tray(hwnd: HWND, tier: IconSize) {
    // NIF_ICON requires a valid hIcon; without one Windows 11 silently
    // drops the notification. The icon edge follows the active tier
    // (issue #47); a placeholder stock icon is fine for the skeleton.
    let hicon = unsafe { load_tray_icon(tray_icon_for(tier)) };
    let mut nid: NOTIFYICONDATAA = unsafe { mem::zeroed() };
    nid.cbSize = mem::size_of::<NOTIFYICONDATAA>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_TIP | NIF_ICON;
    nid.hIcon = hicon;
    nid.uCallbackMessage = WM_USER_FSC_TRAY;
    let tip = b"FastStone Capture (Rust skeleton)\0";
    for (i, b) in tip.iter().enumerate() {
        nid.szTip[i] = *b as i8;
    }
    unsafe {
        Shell_NotifyIconA(NIM_ADD, &nid);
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
        let mut nid: NOTIFYICONDATAA = unsafe { mem::zeroed() };
        nid.cbSize = mem::size_of::<NOTIFYICONDATAA>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_ICON;
        nid.hIcon = hicon;
        unsafe {
            Shell_NotifyIconA(NIM_MODIFY, &nid);
        }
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
