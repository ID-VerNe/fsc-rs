//! Main-panel skeleton: tray icon + global hotkey registration.
//!
//! Mirrors `TMainPanel` (spec 04): the panel window never takes focus
//! (`WS_EX_NOACTIVATE`, 0x7663e8:458), and a failed `RegisterHotKey` leaves
//! that slot unassigned instead of losing the action (spec 04 §1.6).
//!
//! Slot -> mode mapping is spec 04 §1.4 (verified against fsc.db bytes):
//!   slot 2 -> window/object capture   slot 3 -> rectangle capture
//!   slot 6 -> scrolling-window capture
//! All 15 slots are read from settings; nothing is hard-coded.

use std::mem;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateBitmap, CreateFontW, CreateSolidBrush, DeleteDC, DeleteObject, EndPaint,
    FillRect, GetDC, GetDeviceCaps, InvalidateRect, ReleaseDC, SelectObject, SetBkMode,
    SetStretchBltMode, SetTextColor, StretchDIBits, TextOutW, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HALFTONE, HDC, HORZRES, LOGPIXELSX, SRCCOPY, TRANSPARENT, VERTRES,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Controls::Dialogs::{
    PrintDlgW, PD_NOPAGENUMS, PD_NOSELECTION, PD_RETURNDC, PRINTDLGW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconA, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_MODIFY, NOTIFYICONDATAA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExA, DefWindowProcA, DestroyMenu,
    DestroyWindow, DispatchMessageA, GetClientRect, GetCursorPos, GetMessageA, GetSystemMetrics,
    GetWindowRect, KillTimer, MessageBoxW, MoveWindow, PeekMessageA, RegisterClassExA,
    SetForegroundWindow, SetTimer, ShowWindow, SystemParametersInfoA, TrackPopupMenu,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, HICON, HMENU, ICONINFO, MB_ICONERROR, MB_ICONWARNING,
    MB_OK, MF_CHECKED, MF_DISABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, PM_REMOVE,
    SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_DESTROY, WM_HOTKEY, WM_PAINT, WM_TIMER, WNDCLASSEXA, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::config::{IconSize, ProgramSettings};
use crate::editor::host::{EditorHandle, Result as DrawResult};
use crate::winvis::force_foreground;
use crate::winvis::{Action, Role, VisState, WinEvent};

/// Capture-mode ids (spec 04 §1.4: slot number == mode id for 1..=15).
pub const MODE_ACTIVE_WINDOW: i32 = 1;
pub const MODE_WINDOW_OBJECT: i32 = 2;
pub const MODE_RECTANGLE: i32 = 3;
pub const MODE_FREEHAND: i32 = 4;
pub const MODE_FULL_SCREEN: i32 = 5;
pub const MODE_SCROLLING: i32 = 6;
pub const MODE_MAGNIFIER: i32 = 7;
pub const MODE_PICKER: i32 = 8;
pub const MODE_RULER: i32 = 9;
pub const MODE_FIXED_REGION: i32 = 10;
pub const MODE_REPEAT: i32 = 11;
pub const MODE_PASTE_CLIPBOARD: i32 = 12;
pub const MODE_CROSSHAIR: i32 = 13;
pub const MODE_SETTINGS: i32 = 14;
pub const MODE_FOCUS: i32 = 15;

/// Output destination (`CaptureDestination` in `fsc.db`, spec 04 §4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureDest {
    Editor = 0,
    Clipboard = 1,
    File = 2,
    AutoSave = 3,
    Printer = 4,
    Draw = 9,
}

impl CaptureDest {
    pub(crate) fn from_setting(v: Option<i8>) -> Self {
        match v {
            Some(0) => Self::Editor,
            Some(1) => Self::Clipboard,
            Some(2) => Self::File,
            Some(3) => Self::AutoSave,
            Some(4) => Self::Printer,
            Some(9) => Self::Draw,
            _ => Self::Editor,
        }
    }

    pub(crate) const fn as_setting(self) -> i8 {
        self as i8
    }

    /// Map the Output submenu index (0..=5) to the persisted `CaptureDestination` enum.
    pub(crate) fn from_menu_index(idx: usize) -> Option<Self> {
        Some(match idx {
            0 => Self::Editor,
            1 => Self::Draw,
            2 => Self::Clipboard,
            3 => Self::File,
            4 => Self::AutoSave,
            5 => Self::Printer,
            _ => return None,
        })
    }

    /// Inverse of [`Self::from_menu_index`]: which Output submenu row should be checked.
    pub(crate) const fn menu_index(self) -> usize {
        match self {
            Self::Editor => 0,
            Self::Draw => 1,
            Self::Clipboard => 2,
            Self::File => 3,
            Self::AutoSave => 4,
            Self::Printer => 5,
        }
    }
}

/// Map a Delay submenu row index to delay seconds (`0 => 0`, `2..=10 => 1..=9`).
/// Row 1 is the separator between "No Delay" and "1 second".
pub(crate) fn delay_secs_from_menu_index(idx: usize) -> Option<i32> {
    match idx {
        0 => Some(0),
        2..=10 => Some((idx - 1) as i32),
        _ => None,
    }
}

/// Inverse of [`delay_secs_from_menu_index`]: which Delay submenu row gets `MF_CHECKED`.
pub(crate) fn delay_menu_index(secs: i32) -> usize {
    if secs <= 0 {
        0
    } else {
        (secs.clamp(1, 9) + 1) as usize
    }
}

/// One hotkey slot. RegisterHotKey id = slot index (the original uses
/// GlobalAddAtom ids, an implementation detail unobservable to us).
#[derive(Clone)]
pub(crate) struct Slot {
    pub(crate) id: i32,
    pub(crate) mods: u32,
    pub(crate) vk: u32,
    pub(crate) mode: i32,
    pub(crate) registered: bool,
    /// `GetLastError()` captured right after `RegisterHotKey`; 0 when the
    /// call succeeded. Recorded so a conflict report can name the OS error.
    pub(crate) last_error: u32,
}

/// Read (HotkeyCtrlN, HotkeyCodeN) from settings. Delphi Int8 widened to
/// dword. Returns None when the slot is unassigned (code == 0 -> not
/// registered, spec 04 §1.1 guard).
fn ctrl_code(s: &ProgramSettings, n: usize) -> Option<(u32, u32)> {
    let ctrl_field: Option<i8> = match n {
        1 => s.hotkey_ctrl1,
        2 => s.hotkey_ctrl2,
        3 => s.hotkey_ctrl3,
        4 => s.hotkey_ctrl4,
        5 => s.hotkey_ctrl5,
        6 => s.hotkey_ctrl6,
        7 => s.hotkey_ctrl7,
        8 => s.hotkey_ctrl8,
        9 => s.hotkey_ctrl9,
        10 => s.hotkey_ctrl10,
        11 => s.hotkey_ctrl11,
        12 => s.hotkey_ctrl12,
        13 => s.hotkey_ctrl13,
        14 => s.hotkey_ctrl14,
        15 => s.hotkey_ctrl15,
        _ => None,
    };
    let code_field: Option<i8> = match n {
        1 => s.hotkey_code1,
        2 => s.hotkey_code2,
        3 => s.hotkey_code3,
        4 => s.hotkey_code4,
        5 => s.hotkey_code5,
        6 => s.hotkey_code6,
        7 => s.hotkey_code7,
        8 => s.hotkey_code8,
        9 => s.hotkey_code9,
        10 => s.hotkey_code10,
        11 => s.hotkey_code11,
        12 => s.hotkey_code12,
        13 => s.hotkey_code13,
        14 => s.hotkey_code14,
        15 => s.hotkey_code15,
        _ => None,
    };
    let ctrl = ctrl_field?;
    let code = code_field?;
    if code == 0 {
        return None;
    }
    Some((ctrl as u32, code as u32))
}

/// Decode the configured hotkey slots into the shell/probe slot table.
///
/// The shell loop then calls `RegisterHotKey` per slot and updates
/// `registered` / `last_error`; the probe keeps the table read-only
/// (`registered=true`) and never touches the OS hotkey table (issue #30).
pub(crate) fn decode_slots(settings: &ProgramSettings) -> Vec<Slot> {
    let mut slots: Vec<Slot> = Vec::new();
    for slot in 1..=15usize {
        let Some((ctrl, code)) = ctrl_code(settings, slot) else {
            continue;
        };
        let mods = mods_to_win32(ctrl);
        slots.push(Slot {
            id: slot as i32,
            mods,
            vk: code,
            mode: mode_for_slot(slot),
            registered: true,
            last_error: 0,
        });
    }
    slots
}

/// Resolve a `WM_HOTKEY` wParam to its slot. Shared by the shell loop and the
/// `--hotkey-probe` dispatch check so the routing rule lives in one place.
pub(crate) fn resolve_hotkey(slots: &[Slot], id: i32) -> Option<&Slot> {
    slots.iter().find(|s| s.id == id)
}

/// Spec 04 §1.3: bit0=Alt, bit1=Ctrl, bit2=Shift, bit3=Win.
fn mods_to_win32(ctrl: u32) -> u32 {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
    };
    let mut m = 0u32;
    if ctrl & 1 != 0 {
        m |= MOD_ALT;
    }
    if ctrl & 2 != 0 {
        m |= MOD_CONTROL;
    }
    if ctrl & 4 != 0 {
        m |= MOD_SHIFT;
    }
    if ctrl & 8 != 0 {
        m |= MOD_WIN;
    }
    m
}

/// Slot → capture-mode mapping (spec 04 §1.4, verified against fsc.db).
///
/// | slot | mode id | action |
/// |------|---------|--------|
/// | 1    | 1  (`MODE_ACTIVE_WINDOW`)    | capture active window |
/// | 2    | 2  (`MODE_WINDOW_OBJECT`)    | window / object picker overlay |
/// | 3    | 3  (`MODE_RECTANGLE`)        | rectangular region overlay |
/// | 4    | 4  (`MODE_FREEHAND`)         | freehand region overlay |
/// | 5    | 5  (`MODE_FULL_SCREEN`)      | full virtual screen capture |
/// | 6    | 6  (`MODE_SCROLLING`)        | scrolling-window stitch overlay |
/// | 7    | 7  (`MODE_MAGNIFIER`)        | screen magnifier toggle |
/// | 8    | 8  (`MODE_PICKER`)           | screen color picker |
/// | 9    | 9  (`MODE_RULER`)            | screen ruler |
/// | 10   | 10 (`MODE_FIXED_REGION`)     | fixed-size region overlay |
/// | 11   | 11 (`MODE_REPEAT`)           | repeat last capture |
/// | 12   | 12 (`MODE_PASTE_CLIPBOARD`)  | import from clipboard |
/// | 13   | 13 (`MODE_CROSSHAIR`)        | screen crosshair |
/// | 14   | 14 (`MODE_SETTINGS`)         | settings dialog |
/// | 15   | 15 (`MODE_FOCUS`)            | screen focus |
fn mode_for_slot(slot: usize) -> i32 {
    match slot {
        1 => MODE_ACTIVE_WINDOW,
        2 => MODE_WINDOW_OBJECT,
        3 => MODE_RECTANGLE,
        4 => MODE_FREEHAND,
        5 => MODE_FULL_SCREEN,
        6 => MODE_SCROLLING,
        7 => MODE_MAGNIFIER,
        8 => MODE_PICKER,
        9 => MODE_RULER,
        10 => MODE_FIXED_REGION,
        11 => MODE_REPEAT,
        12 => MODE_PASTE_CLIPBOARD,
        13 => MODE_CROSSHAIR,
        14 => MODE_SETTINGS,
        15 => MODE_FOCUS,
        _ => 0,
    }
}

/// Human-readable label for a Win32 `MOD_*` modifier bitmask.
fn mods_label(mods: u32) -> String {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
    };
    let mut parts: Vec<&str> = Vec::new();
    if mods & MOD_CONTROL != 0 {
        parts.push("Ctrl");
    }
    if mods & MOD_ALT != 0 {
        parts.push("Alt");
    }
    if mods & MOD_SHIFT != 0 {
        parts.push("Shift");
    }
    if mods & MOD_WIN != 0 {
        parts.push("Win");
    }
    if parts.is_empty() {
        crate::i18n::t("combo.no_modifiers").to_string()
    } else {
        parts.join("+")
    }
}

/// Human-readable label for a virtual-key code.
fn vk_label(vk: u32) -> String {
    match vk {
        0 => crate::i18n::t("combo.vk_unassigned").to_string(),
        0x08 => "Backspace".to_string(),
        0x09 => "Tab".to_string(),
        0x0D => "Enter".to_string(),
        0x10 => "Shift".to_string(),
        0x11 => "Ctrl".to_string(),
        0x12 => "Alt".to_string(),
        0x1B => "Esc".to_string(),
        0x20 => "Space".to_string(),
        0x2C => "PrintScreen".to_string(),
        0x2D => "Insert".to_string(),
        0x2E => "Delete".to_string(),
        0xBC => crate::i18n::t("combo.vk_comma").to_string(),
        v if (0x30..=0x39).contains(&v) || (0x41..=0x5A).contains(&v) => {
            ((v as u8) as char).to_string()
        }
        v if (0x70..=0x7B).contains(&v) => format!("F{}", v - 0x6F),
        v => format!("VK_{v:#04X}"),
    }
}

/// Full combo label, e.g. `Alt+Shift+A` / `Ctrl+Alt+Shift+A`.
pub(crate) fn combo_label(mods: u32, vk: u32) -> String {
    format!("{}+{}", mods_label(mods), vk_label(vk))
}

/// i18n key for a capture mode's display name.
fn mode_key(mode: i32) -> &'static str {
    match mode {
        MODE_ACTIVE_WINDOW => "mode.active_window",
        MODE_WINDOW_OBJECT => "mode.window_object",
        MODE_RECTANGLE => "mode.rectangle",
        MODE_FREEHAND => "mode.freehand",
        MODE_FULL_SCREEN => "mode.full_screen",
        MODE_SCROLLING => "mode.scrolling",
        MODE_MAGNIFIER => "mode.magnifier",
        MODE_PICKER => "mode.picker",
        MODE_RULER => "mode.ruler",
        MODE_FIXED_REGION => "mode.fixed_region",
        MODE_REPEAT => "mode.repeat",
        MODE_PASTE_CLIPBOARD => "mode.paste_clipboard",
        MODE_CROSSHAIR => "mode.crosshair",
        MODE_SETTINGS => "mode.settings",
        MODE_FOCUS => "mode.focus",
        _ => "mode.unknown",
    }
}

/// Short human name for a capture mode, used in prompts and messages.
fn mode_label(mode: i32) -> &'static str {
    crate::i18n::t(mode_key(mode))
}

/// Startup readiness marker matched by the e2e harnesses on stderr
/// (issue #9, NIT-4): every `e2e-*.ps1` startup loop greps `skeleton
/// running` out of the stderr log, so the marker stays on the stderr
/// channel. The format lives in one place so the harness regex and the
/// trace line cannot drift apart.
fn readiness_marker(slots: usize) -> String {
    format!("skeleton running, {slots} hotkey slot(s):")
}

/// i18n key for the suggested alternative combo of a mode.
fn suggest_key(mode: i32) -> &'static str {
    match mode {
        MODE_WINDOW_OBJECT => "hk.suggest.window_object",
        MODE_SCROLLING => "hk.suggest.scrolling",
        MODE_RECTANGLE => "hk.suggest.rectangle",
        MODE_MAGNIFIER => "hk.suggest.magnifier",
        MODE_ACTIVE_WINDOW => "hk.suggest.active_window",
        MODE_FULL_SCREEN => "hk.suggest.full_screen",
        _ => "hk.suggest.fallback",
    }
}

/// Suggested alternative combos when a mode's hotkey is occupied.
fn suggested_alternatives(mode: i32) -> &'static str {
    crate::i18n::t(suggest_key(mode))
}

/// Build the conflict report for the slots whose `RegisterHotKey` failed.
///
/// Pure function: lists each occupied combo, its mode, the OS error code
/// and a suggested alternative. Kept free of Win32 calls so it can be
/// unit-tested without a desktop.
fn build_conflict_report(failed: &[Slot]) -> String {
    let mut out = String::from(crate::i18n::t("hk.conflict_header"));
    for s in failed {
        let entry = crate::i18n::t("hk.conflict_entry")
            .replace("{id}", &s.id.to_string())
            .replace("{combo}", &combo_label(s.mods, s.vk))
            .replace("{mode}", mode_label(s.mode))
            .replace("{suggest}", suggested_alternatives(s.mode));
        out.push_str(&entry);
        if s.last_error != 0 {
            out.push_str(
                &crate::i18n::t("hk.conflict_error_code")
                    .replace("{code}", &s.last_error.to_string()),
            );
        }
    }
    out.push_str(crate::i18n::t("hk.conflict_footer"));
    out
}

/// Visible non-blocking message box for a capture failure.
fn show_messagebox(text: &str, icon: u32) {
    let caption = crate::i18n::wide_nul(crate::i18n::t("app.title"));
    let body = crate::i18n::wide_nul(text);
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body.as_ptr(),
            caption.as_ptr(),
            icon | MB_OK,
        );
    }
}

/// Which notification icon the tray shows for a tier (issue #47 / #74).
/// Each tier renders a dedicated `size`×`size` BGRA bitmap rather than scaling
/// a single stock `IDI_APPLICATION` icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrayIconSpec {
    size: i32,
}

fn tray_icon_for(tier: IconSize) -> TrayIconSpec {
    TrayIconSpec {
        size: tier.pixels(),
    }
}

/// Render a crisp `size`×`size` BGRA viewfinder icon for the system tray
/// (issue #74): blue rounded frame, white inner aperture, and red capture dot.
fn render_tray_bgra(size: i32) -> Vec<u8> {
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

fn add_tray(hwnd: HWND, tier: IconSize) {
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
const WM_USER_FSC_TRAY: u32 = 0x8001;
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
struct WinTraySink {
    hwnd: HWND,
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

static HOTKEY_SLOTS: Mutex<Vec<Slot>> = Mutex::new(Vec::new());

fn register_hotkey_slots(hwnd: HWND, settings: &ProgramSettings) -> Vec<Slot> {
    let mut slots = decode_slots(settings);
    if hwnd.is_null() {
        return slots;
    }
    for s in slots.iter_mut() {
        let ok = unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey(
                hwnd, s.id, s.mods, s.vk,
            )
        };
        s.registered = ok != 0;
        s.last_error = if ok == 0 {
            unsafe { GetLastError() }
        } else {
            0
        };
    }
    slots
}

fn reload_hotkeys(hwnd: HWND, settings: &ProgramSettings) {
    if hwnd.is_null() {
        return;
    }
    if let Ok(prev) = HOTKEY_SLOTS.lock() {
        for s in prev.iter() {
            if s.registered {
                unsafe {
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey(hwnd, s.id);
                }
            }
        }
    }
    let slots = register_hotkey_slots(hwnd, settings);
    let failed: Vec<Slot> = slots.iter().filter(|s| !s.registered).cloned().collect();
    if !failed.is_empty() {
        eprintln!("{}", build_conflict_report(&failed));
    }
    if let Ok(mut guard) = HOTKEY_SLOTS.lock() {
        *guard = slots;
    }
}

/// Apply a tier change across the panel, Draw page and tray in one place.
/// Split out from the message loop so each refresh side can be asserted in
/// a headless test (issue #22 验收③).
fn apply_icon_size_change(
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

pub fn run(settings: ProgramSettings, db_path: std::path::PathBuf) -> Result<(), String> {
    // Spawn the Draw page *before* anything else. Its first egui frame costs
    // 205-260 ms on this machine (see src/editor/host.rs), and that cost has
    // to land somewhere: either here, while the user is still reaching for
    // the hotkey, or on the `D` press, where it would blow the 100 ms budget
    // by 2.5x. Starting it first is the entire reason the architecture is
    // shaped this way.
    let theme = crate::editor::host::Theme::from_settings(&settings);
    let editor = crate::editor::host::spawn_once(theme, settings.icon_size());
    match &editor {
        Some(_) => println!("[draw] page spawned, window built hidden"),
        None => eprintln!("[draw] page thread failed to start; D will not work"),
    }

    let class_name = b"FSCaptureSkeletonPanel\0";
    let hinstance = unsafe { GetModuleHandleA(std::ptr::null()) };

    let wc = WNDCLASSEXA {
        cbSize: mem::size_of::<WNDCLASSEXA>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr() as *const u8,
        hIconSm: std::ptr::null_mut(),
    };
    if unsafe { RegisterClassExA(&wc) } == 0 && unsafe { GetLastError() } != 1410 {
        return Err("RegisterClassExA failed".into());
    }

    // Zero-size popup, never activated. The tray icon is the user-facing
    // surface for now; the preview host window arrives in step 3.
    let hwnd = unsafe {
        CreateWindowExA(
            WS_EX_NOACTIVATE,
            class_name.as_ptr() as *const u8,
            b"FSCapture Skeleton\0".as_ptr() as *const u8,
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(), // hwndParent
            std::ptr::null_mut(), // hmenu
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExA failed".into());
    }

    // --- Register the 15 hotkey slots from settings -----------------------
    let slots = register_hotkey_slots(hwnd, &settings);
    if let Ok(mut guard) = HOTKEY_SLOTS.lock() {
        *guard = slots.clone();
    }

    // Conflict visibility: build the report, always log it to stderr.
    // `not_show_hotkey_conflict` defaults to True (suppress the dialog);
    // when it is False, show a non-blocking warning once at startup. The
    // toolbar affordance for the slot survives later, so the action is not
    // lost.
    let failed: Vec<Slot> = slots.iter().filter(|s| !s.registered).cloned().collect();
    if !failed.is_empty() {
        let report = build_conflict_report(&failed);
        eprintln!("{report}");
        let suppress = settings.not_show_hotkey_conflict.unwrap_or(true);
        if !suppress {
            show_messagebox(&report, MB_ICONWARNING);
        }
    }

    add_tray(hwnd, settings.icon_size());
    let panel = crate::main_panel::create(hwnd, settings.icon_size());
    if panel.is_null() {
        eprintln!("[panel] creation failed; tray and hotkeys remain usable");
    }

    let trace = std::env::var_os("FSC_RS_TRACE").is_some();
    // Readiness marker and slot table go to stderr: the e2e harnesses match
    // `skeleton running` in the stderr log (issue #9, NIT-4); stdout used to
    // leave every startup loop waiting the full 15 s deadline.
    eprintln!("{}", readiness_marker(slots.len()));
    for s in &slots {
        // Internal trace stays English by design (see i18n.rs module docs).
        let mode = crate::i18n::tr(crate::i18n::Lang::EnUs, mode_key(s.mode));
        if s.registered {
            eprintln!(
                "  slot {:2}  combo={:<22} mode={}({}) registered=true",
                s.id,
                combo_label(s.mods, s.vk),
                s.mode,
                mode
            );
        } else {
            eprintln!(
                "  slot {:2}  combo={:<22} mode={}({}) registered=false last_error={}",
                s.id,
                combo_label(s.mods, s.vk),
                s.mode,
                mode,
                s.last_error
            );
        }
        if trace {
            eprintln!(
                "    [trace] slot {} mods={:#04x} vk={:#04x}",
                s.id, s.mods, s.vk
            );
        }
    }
    eprintln!("press Ctrl+C to exit");

    // Sync runtime atomics from persisted settings (spec 04 §4.1 / §3.1).
    sync_atomics_from_settings(&settings);
    if let Some(ref p) = settings.lastest_file_name_w {
        if !p.is_empty() {
            if let Ok(mut g) = LAST_SAVED_PATH.lock() {
                *g = Some(PathBuf::from(p));
            }
        }
    }

    // Install thread-local shell state so `shell::wnd_proc` handles WM_HOTKEY,
    // WM_USER_FSC_PANEL, WM_USER_FSC_TRAY, and DRAW_POLL_TIMER even while a
    // nested Preview message loop is running (enabling 2nd-capture new tabs).
    SHELL.with(|c| {
        *c.borrow_mut() = Some(ShellState {
            hwnd,
            panel,
            db_path,
            editor,
            settings,
            vis: VisState::new(),
            in_dispatch: false,
            direct_draw_active: false,
            exit_requested: false,
            preview_run_seq: 0,
        });
    });

    // Message loop: DispatchMessageA routes all shell messages into `wnd_proc`.
    let mut msg = unsafe { mem::zeroed() };
    loop {
        let r = unsafe { GetMessageA(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break; // WM_QUIT (0) or error (-1)
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }
        if shell_exit_requested() {
            break;
        }
    }
    SHELL.with(|c| {
        *c.borrow_mut() = None;
    });
    unsafe {
        DestroyWindow(hwnd);
    }
    Ok(())
}

/// Tray menu, mirroring `TMainPanel.TrayMenu` (spec 04 §2.2). The DFM has
/// capture entries, Output/Destination, Delay, Options, Open File, tools,
/// PDF/Join, Settings and panel-position commands; this builds the same
/// tree instead of a hand-written subset. Commands this build has no
/// backend for stay visible but greyed, so the surface is never shortened.
fn tray_menu(
    owner: HWND,
    panel: HWND,
    settings: &mut ProgramSettings,
    db_path: &Path,
) -> Option<i32> {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        let item = |m: HMENU, flags: u32, id: usize, text: &str| {
            let label = crate::i18n::wide_nul(text);
            AppendMenuW(m, flags, id, label.as_ptr());
        };
        let sep = |m: HMENU| AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        let sub = |m: HMENU, text: &str, build: &dyn Fn(HMENU)| {
            let child = CreatePopupMenu();
            build(child);
            let label = crate::i18n::wide_nul(text);
            AppendMenuW(m, MF_POPUP, child as usize, label.as_ptr());
        };

        item(
            menu,
            MF_STRING,
            TRAY_MINIMIZE,
            crate::i18n::t("tray.minimize"),
        );
        sep(menu);

        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_ACTIVE_WINDOW as usize,
            crate::i18n::t("cmd.active_window"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_WINDOW_OBJECT as usize,
            crate::i18n::t("cmd.window_object"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_RECTANGLE as usize,
            crate::i18n::t("cmd.rectangle_region"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_FREEHAND as usize,
            crate::i18n::t("cmd.freehand_region"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_FULL_SCREEN as usize,
            crate::i18n::t("cmd.full_screen"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_SCROLLING as usize,
            crate::i18n::t("cmd.scrolling_window"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_FIXED_REGION as usize,
            crate::i18n::t("cmd.fixed_region"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_REPEAT as usize,
            crate::i18n::t("cmd.repeat_last"),
        );
        sep(menu);

        sub(menu, crate::i18n::t("cmd.output"), &|m| {
            populate_output_menu(m, settings, false);
        });
        sub(menu, crate::i18n::t("tray.options"), &|m| {
            sub(m, crate::i18n::t("cmd.delay_before"), &|m| {
                populate_delay_menu(m, settings);
            });
            sep(m);
            item(
                m,
                MF_STRING
                    | if settings.display_mouse_cursor.unwrap_or(false) {
                        MF_CHECKED
                    } else {
                        0
                    },
                TRAY_TOGGLE_BASE,
                crate::i18n::t("tray.include_pointer"),
            );
            item(
                m,
                MF_STRING
                    | if settings.auto_copy_to_clipboard.unwrap_or(false) {
                        MF_CHECKED
                    } else {
                        0
                    },
                TRAY_TOGGLE_AUTO_COPY,
                crate::i18n::t("tray.copy_clipboard"),
            );
            item(
                m,
                MF_GRAYED | MF_STRING,
                TRAY_TOGGLE_BASE + 2,
                crate::i18n::t("tray.auto_caption"),
            );
            item(
                m,
                MF_GRAYED | MF_STRING,
                TRAY_TOGGLE_BASE + 3,
                crate::i18n::t("tray.auto_watermark"),
            );
            item(
                m,
                MF_STRING
                    | if settings.preview_in_editor.unwrap_or(false) {
                        MF_CHECKED
                    } else {
                        0
                    },
                TRAY_TOGGLE_PREVIEW_EDITOR,
                crate::i18n::t("tray.preview_editor"),
            );
            sep(m);
            sub(m, crate::i18n::t("tray.icon_size"), &|m| {
                for tier in IconSize::ALL {
                    let mut flags = MF_STRING;
                    if settings.icon_size() == tier {
                        flags |= MF_CHECKED;
                    }
                    item(
                        m,
                        flags,
                        TRAY_ICON_BASE + tier.as_i8() as usize,
                        crate::i18n::t(tier.i18n_key()),
                    );
                }
            });
        });
        sep(menu);

        sub(menu, crate::i18n::t("cmd.open_file"), &|m| {
            item(
                m,
                MF_GRAYED | MF_STRING,
                1500,
                crate::i18n::t("tray.open_file_new"),
            );
            item(
                m,
                MF_STRING,
                TRAY_OPEN_FILE_OPEN,
                crate::i18n::t("tray.open_file_open"),
            );
            item(
                m,
                MF_STRING,
                TRAY_OPEN_FILE_CLIPBOARD,
                crate::i18n::t("tray.open_file_clipboard"),
            );
        });
        item(
            menu,
            MF_STRING,
            TRAY_OPEN_LAST_LOCATION,
            crate::i18n::t("tray.open_last_location"),
        );
        sep(menu);

        item(
            menu,
            MF_GRAYED | MF_STRING,
            1510,
            crate::i18n::t("cmd.interval_capture"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1511,
            crate::i18n::t("cmd.recorder"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_FOCUS as usize,
            crate::i18n::t("cmd.screen_focus"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_MAGNIFIER as usize,
            crate::i18n::t("cmd.magnifier"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_PICKER as usize,
            crate::i18n::t("cmd.color_picker"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_CROSSHAIR as usize,
            crate::i18n::t("cmd.crosshair"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_RULER as usize,
            crate::i18n::t("cmd.ruler"),
        );
        sep(menu);

        item(
            menu,
            MF_GRAYED | MF_STRING,
            1520,
            crate::i18n::t("cmd.acquire_scanner"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1521,
            crate::i18n::t("cmd.to_pdf"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1522,
            crate::i18n::t("cmd.join_images"),
        );
        sep(menu);

        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_SETTINGS as usize,
            crate::i18n::t("cmd.settings"),
        );
        item(
            menu,
            MF_STRING,
            TRAY_RESET_POS,
            crate::i18n::t("tray.reset_position"),
        );
        item(
            menu,
            MF_STRING,
            TRAY_POS_UR,
            crate::i18n::t("tray.upper_right"),
        );
        item(
            menu,
            MF_STRING,
            TRAY_POS_LR,
            crate::i18n::t("tray.lower_right"),
        );
        sep(menu);
        sub(menu, crate::i18n::t("tray.language"), &|m| {
            for lang in crate::i18n::Lang::ALL {
                let mut flags = MF_STRING;
                if crate::i18n::current() == lang {
                    flags |= MF_CHECKED;
                }
                item(
                    m,
                    flags,
                    TRAY_LANG_BASE + lang.as_i8() as usize,
                    lang.label(),
                );
            }
        });
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_EXIT as usize,
            crate::i18n::t("cmd.exit"),
        );

        let mut pt = mem::zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            owner,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        if cmd == 0 {
            return None;
        }
        let cmd = cmd as i32;
        if tray_local_command(cmd, panel, settings, Some(db_path)) {
            return None;
        }
        Some(cmd)
    }
}

/// Populate the Output destination menu (shared by the tray submenu and the
/// main panel's Output button popup).
unsafe fn populate_output_menu(m: HMENU, settings: &ProgramSettings, include_options: bool) {
    let item = |flags: u32, id: usize, text: &str| {
        let label = crate::i18n::wide_nul(text);
        AppendMenuW(m, flags, id, label.as_ptr());
    };
    item(
        MF_STRING | MF_DISABLED,
        0,
        crate::i18n::t("tray.dest_caption"),
    );
    AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
    let active_idx = CaptureDest::from_setting(settings.capture_destination).menu_index();
    for (i, key) in DESTINATIONS.iter().enumerate() {
        let id = TRAY_DEST_BASE + i;
        let mut flags = MF_STRING;
        if active_idx == i {
            flags |= MF_CHECKED;
        }
        if CaptureDest::from_menu_index(i).is_none() {
            flags |= MF_GRAYED;
        }
        item(flags, id, crate::i18n::t(key));
    }
    if include_options {
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        item(
            MF_STRING
                | if settings.auto_copy_to_clipboard.unwrap_or(false) {
                    MF_CHECKED
                } else {
                    0
                },
            TRAY_TOGGLE_AUTO_COPY,
            crate::i18n::t("tray.copy_clipboard"),
        );
        item(
            MF_STRING
                | if settings.preview_in_editor.unwrap_or(false) {
                    MF_CHECKED
                } else {
                    0
                },
            TRAY_TOGGLE_PREVIEW_EDITOR,
            crate::i18n::t("tray.preview_editor"),
        );
    }
}

/// Populate the Delay-before-Capture menu (shared by the tray submenu and the
/// main panel's Delay command).
unsafe fn populate_delay_menu(m: HMENU, settings: &ProgramSettings) {
    let item = |flags: u32, id: usize, text: &str| {
        let label = crate::i18n::wide_nul(text);
        AppendMenuW(m, flags, id, label.as_ptr());
    };
    let cur = settings.delay_before_capture.unwrap_or(0).clamp(0, 9) as i32;
    let checked_idx = delay_menu_index(cur);
    for (i, key) in DELAY_LABELS.iter().enumerate() {
        if i == 1 {
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            continue;
        }
        let mut flags = MF_STRING;
        if checked_idx == i {
            flags |= MF_CHECKED;
        }
        item(flags, TRAY_DELAY_BASE + i, crate::i18n::t(key));
    }
    AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
    item(
        MF_STRING
            | if settings.delay_auto_clear.unwrap_or(false) {
                MF_CHECKED
            } else {
                0
            },
        TRAY_DELAY_AUTO_RESET,
        crate::i18n::t("tray.delay_auto_reset"),
    );
}

fn show_output_popup(owner: HWND, settings: &mut ProgramSettings, db_path: Option<&Path>) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        populate_output_menu(menu, settings, true);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            owner,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        if cmd != 0 {
            tray_local_command(cmd as i32, std::ptr::null_mut(), settings, db_path);
        }
    }
}

fn show_delay_popup(owner: HWND, settings: &mut ProgramSettings, db_path: Option<&Path>) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        populate_delay_menu(menu, settings);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            owner,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        if cmd != 0 {
            tray_local_command(cmd as i32, std::ptr::null_mut(), settings, db_path);
        }
    }
}

/// DFM tray-menu command ids that do not go through `run_panel_command`.
const TRAY_MINIMIZE: usize = 1002;
const TRAY_OPEN_FILE_OPEN: usize = 1501;
const TRAY_OPEN_FILE_CLIPBOARD: usize = 1502;
const TRAY_OPEN_LAST_LOCATION: usize = 1503;
const TRAY_RESET_POS: usize = 1531;
const TRAY_POS_UR: usize = 1532;
const TRAY_POS_LR: usize = 1533;
const TRAY_DEST_BASE: usize = 1600;
const TRAY_DELAY_BASE: usize = 1612;
const TRAY_DELAY_AUTO_RESET: usize = 1625;
const TRAY_TOGGLE_BASE: usize = 1630;
const TRAY_TOGGLE_AUTO_COPY: usize = 1631;
const TRAY_TOGGLE_PREVIEW_EDITOR: usize = 1634;
/// Icon-size radio commands (issue #14): `TRAY_ICON_BASE + tier.as_i8()`.
const TRAY_ICON_BASE: usize = 1640;
/// Language radio commands: `TRAY_LANG_BASE + Lang::as_i8()`.
const TRAY_LANG_BASE: usize = 1650;
/// Timer id for polling direct-to-Draw completion in the shell message loop.
const DRAW_POLL_TIMER: usize = 0x5101;

/// Resource keys for the Output destination submenu.
const DESTINATIONS: [&str; 12] = [
    "tray.dest.0",
    "tray.dest.1",
    "tray.dest.2",
    "tray.dest.3",
    "tray.dest.4",
    "tray.dest.5",
    "tray.dest.6",
    "tray.dest.7",
    "tray.dest.8",
    "tray.dest.9",
    "tray.dest.10",
    "tray.dest.11",
];
const DELAY_LABELS: [&str; 11] = [
    "tray.delay.0",
    "tray.delay.1",
    "tray.delay.2",
    "tray.delay.3",
    "tray.delay.4",
    "tray.delay.5",
    "tray.delay.6",
    "tray.delay.7",
    "tray.delay.8",
    "tray.delay.9",
    "tray.delay.10",
];

static CAPTURE_DEST: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static DELAY_SECS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static INCLUDE_CURSOR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LAST_SAVED_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

fn sync_atomics_from_settings(settings: &ProgramSettings) {
    let dest = CaptureDest::from_setting(settings.capture_destination);
    CAPTURE_DEST.store(dest.as_setting() as i32, Ordering::Relaxed);
    let delay = settings.delay_before_capture.unwrap_or(0).clamp(0, 9) as i32;
    DELAY_SECS.store(delay, Ordering::Relaxed);
    INCLUDE_CURSOR.store(
        settings.display_mouse_cursor.unwrap_or(false),
        Ordering::Relaxed,
    );
}

fn persist_settings(db_path: Option<&Path>, settings: &ProgramSettings, label: &str) {
    if let Some(path) = db_path {
        if let Err(e) = crate::config::save(path, settings) {
            eprintln!("[settings] {label} not persisted: {e}");
        }
    }
}

fn record_last_saved_path(path: &Path, settings: &mut ProgramSettings, db_path: Option<&Path>) {
    if let Ok(mut g) = LAST_SAVED_PATH.lock() {
        *g = Some(path.to_path_buf());
    }
    settings.lastest_file_name_w = Some(path.to_string_lossy().into_owned());
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            settings.last_save_as_path_w = Some(parent.to_string_lossy().into_owned());
        }
    }
    persist_settings(db_path, settings, "last save path");
}

fn tray_local_command(
    cmd: i32,
    panel: HWND,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
) -> bool {
    match cmd as usize {
        TRAY_MINIMIZE => {
            if !panel.is_null() {
                unsafe { ShowWindow(panel, SW_HIDE) };
            }
            true
        }
        TRAY_RESET_POS => {
            move_panel(panel, 528, 240);
            true
        }
        TRAY_POS_UR => {
            let x = unsafe { GetSystemMetrics(SM_CXSCREEN) } - panel_width(panel) - 24;
            move_panel(panel, x, 24);
            true
        }
        TRAY_POS_LR => {
            let x = unsafe { GetSystemMetrics(SM_CXSCREEN) } - panel_width(panel) - 24;
            let y = unsafe { GetSystemMetrics(SM_CYSCREEN) } - panel_height(panel) - 64;
            move_panel(panel, x, y);
            true
        }
        n if (TRAY_DEST_BASE..TRAY_DEST_BASE + DESTINATIONS.len()).contains(&n) => {
            if let Some(dest) = CaptureDest::from_menu_index(n - TRAY_DEST_BASE) {
                CAPTURE_DEST.store(dest.as_setting() as i32, Ordering::Relaxed);
                settings.capture_destination = Some(dest.as_setting());
                persist_settings(db_path, settings, "capture destination");
            }
            true
        }
        n if (TRAY_DELAY_BASE..TRAY_DELAY_BASE + DELAY_LABELS.len()).contains(&n) => {
            if let Some(secs) = delay_secs_from_menu_index(n - TRAY_DELAY_BASE) {
                DELAY_SECS.store(secs, Ordering::Relaxed);
                settings.delay_before_capture = Some(secs as i8);
                persist_settings(db_path, settings, "delay before capture");
            }
            true
        }
        TRAY_DELAY_AUTO_RESET => {
            let next = !settings.delay_auto_clear.unwrap_or(false);
            settings.delay_auto_clear = Some(next);
            persist_settings(db_path, settings, "delay auto reset");
            true
        }
        TRAY_TOGGLE_BASE => {
            let next = !settings.display_mouse_cursor.unwrap_or(false);
            INCLUDE_CURSOR.store(next, Ordering::Relaxed);
            settings.display_mouse_cursor = Some(next);
            persist_settings(db_path, settings, "include mouse pointer");
            true
        }
        TRAY_TOGGLE_AUTO_COPY => {
            let next = !settings.auto_copy_to_clipboard.unwrap_or(false);
            settings.auto_copy_to_clipboard = Some(next);
            persist_settings(db_path, settings, "auto copy to clipboard");
            true
        }
        TRAY_TOGGLE_PREVIEW_EDITOR => {
            let next = !settings.preview_in_editor.unwrap_or(false);
            settings.preview_in_editor = Some(next);
            persist_settings(db_path, settings, "preview in editor");
            true
        }
        TRAY_OPEN_LAST_LOCATION => {
            open_last_saved_location(settings);
            true
        }
        _ => false,
    }
}

fn panel_rect(panel: HWND) -> (i32, i32, i32, i32) {
    if panel.is_null() {
        return (0, 0, 309, 192);
    }
    let mut rc = windows_sys::Win32::Foundation::RECT::default();
    unsafe {
        GetWindowRect(panel, &mut rc);
    }
    (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
}

fn panel_width(panel: HWND) -> i32 {
    panel_rect(panel).2
}

fn panel_height(panel: HWND) -> i32 {
    panel_rect(panel).3
}

fn move_panel(panel: HWND, x: i32, y: i32) {
    if panel.is_null() {
        return;
    }
    let (_, _, w, h) = panel_rect(panel);
    unsafe {
        MoveWindow(panel, x, y, w, h, 1);
        ShowWindow(panel, SW_SHOW);
    }
}

fn run_panel_command(
    cmd: i32,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
    vis: &mut VisState,
) {
    use crate::main_panel::{
        CMD_ACTIVE_WINDOW, CMD_CROSSHAIR, CMD_DELAY, CMD_FIXED_REGION, CMD_FOCUS, CMD_FREEHAND,
        CMD_FULL_SCREEN, CMD_MAGNIFIER, CMD_OPEN_FILE, CMD_OUTPUT, CMD_PICKER, CMD_RECTANGLE,
        CMD_REPEAT, CMD_RULER, CMD_SCROLLING, CMD_SETTINGS, CMD_WINDOW_OBJECT,
    };
    let popup_owner = if !panel.is_null() { panel } else { shell_hwnd };
    match cmd {
        CMD_OPEN_FILE => open_file_in_editor(settings, editor, panel, vis),
        c if c == TRAY_OPEN_FILE_OPEN as i32 => open_file_in_editor(settings, editor, panel, vis),
        c if c == TRAY_OPEN_FILE_CLIPBOARD as i32 => {
            import_from_clipboard(settings, editor, panel, vis)
        }
        CMD_ACTIVE_WINDOW => dispatch_mode(
            MODE_ACTIVE_WINDOW,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_WINDOW_OBJECT => dispatch_mode(
            MODE_WINDOW_OBJECT,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_RECTANGLE => dispatch_mode(
            MODE_RECTANGLE,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_FREEHAND => dispatch_mode(
            MODE_FREEHAND,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_FULL_SCREEN => dispatch_mode(
            MODE_FULL_SCREEN,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_SCROLLING => dispatch_mode(
            MODE_SCROLLING,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_FIXED_REGION => dispatch_mode(
            MODE_FIXED_REGION,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_MAGNIFIER => dispatch_mode(
            MODE_MAGNIFIER,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_PICKER => dispatch_mode(
            MODE_PICKER,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_CROSSHAIR => dispatch_mode(
            MODE_CROSSHAIR,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_RULER => dispatch_mode(
            MODE_RULER, settings, db_path, editor, shell_hwnd, panel, vis,
        ),
        CMD_FOCUS => dispatch_mode(
            MODE_FOCUS, settings, db_path, editor, shell_hwnd, panel, vis,
        ),
        CMD_REPEAT => dispatch_mode(
            MODE_REPEAT,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_OUTPUT => show_output_popup(popup_owner, settings, db_path),
        CMD_DELAY => show_delay_popup(popup_owner, settings, db_path),
        CMD_SETTINGS => dispatch_mode(
            MODE_SETTINGS,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        _ => {}
    }
}

/// Last capture mode for `BntRepeat`; 0 means nothing captured yet.
static LAST_MODE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// `BntOpenFile` / `TRAY` Open: choose an image and show it in the same
/// preview window a capture uses (spec 04 §7: open/save/copy all operate on
/// the editor's image). A decode error is visible, not silent.
fn open_file_in_editor(
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    let initial_dir = settings
        .last_save_as_path_w
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let Some(path) =
        crate::editor::filedialog::open_image(initial_dir.as_deref(), std::ptr::null_mut())
    else {
        return;
    };
    match crate::image::RgbaImage::load_image(&path) {
        Ok(img) => {
            println!("[open] {} ({}x{})", path.display(), img.width, img.height);
            open_preview_image(settings, img, editor, panel, vis);
        }
        Err(e) => {
            let text = crate::i18n::wide_nul(&format!(
                "{} {}:\n{e}",
                crate::i18n::t("err.open_file"),
                path.display()
            ));
            let caption = crate::i18n::wide_nul(crate::i18n::t("app.title"));
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    text.as_ptr(),
                    caption.as_ptr(),
                    MB_ICONERROR | MB_OK,
                );
            }
        }
    }
}

/// `TRAY` Open File -> Import from Clipboard / hotkey slot 12.
fn import_from_clipboard(
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    match crate::editor::clipboard::get_image() {
        Some(clip) => match crate::image::RgbaImage::from_raw(clip.width, clip.height, clip.rgba) {
            Some(img) => {
                println!("[clipboard] imported {}x{}", img.width, img.height);
                open_preview_image(settings, img, editor, panel, vis);
            }
            None => {
                show_messagebox(crate::i18n::t("err.clipboard_format"), MB_ICONERROR);
            }
        },
        None => {
            show_messagebox(crate::i18n::t("err.clipboard_empty"), MB_ICONWARNING);
        }
    }
}

/// `TRAY` Open Last File Location: reveal the most recently saved file in
/// Explorer, or open the configured auto-save folder.
fn open_last_saved_location(settings: &ProgramSettings) {
    let saved_file = LAST_SAVED_PATH
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .or_else(|| {
            settings
                .lastest_file_name_w
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        });
    if let Some(path) = saved_file {
        if path.is_file() {
            let arg = format!("/select,{}", path.display());
            let _ = std::process::Command::new("explorer.exe").arg(arg).spawn();
            return;
        }
        if path.is_dir() {
            let _ = std::process::Command::new("explorer.exe")
                .arg(&path)
                .spawn();
            return;
        }
    }
    if let Some(dir) = settings
        .last_save_as_path_w
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
    {
        if dir.is_dir() {
            let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
            return;
        }
    }
    show_messagebox(
        crate::i18n::t("err.open_last_location_empty"),
        MB_ICONWARNING,
    );
}

/// Advance the visibility state after a headless active-window capture.
///
/// `accepted` mirrors the overlay accept (`Some` result) vs the failure /
/// no-foreground path (`None`). Split out so the success-vs-cancel state
/// mapping is unit-testable without a real foreground window.
fn plan_capture_outcome(vis: &mut VisState, accepted: bool) -> Vec<Action> {
    let raw = if accepted {
        vis.plan(WinEvent::CaptureAccepted)
    } else {
        vis.plan(WinEvent::CaptureCancelled)
    };
    // Translate `Restore` snapshot actions into concrete Show/Hide for the
    // execution layer; the accepted path has no restore actions.
    vis.resolve(&raw)
}

fn capture_active_window(
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
    vis: &mut VisState,
) {
    // Rule 1: step the panel, preview and Draw aside before the overlay asks
    // the OS who is foreground.
    apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
    if !wait_capture_delay(settings, db_path) {
        apply_actions(&plan_capture_outcome(vis, false), panel, editor);
        return;
    }
    // Let focus return to the window the user was working in before asking
    // the OS who is foreground.
    std::thread::sleep(Duration::from_millis(120));
    unsafe {
        let hwnd = windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        if hwnd.is_null() {
            eprintln!("[active] no foreground window");
            show_messagebox(
                crate::i18n::t("err.active_window_no_foreground"),
                MB_ICONERROR,
            );
            apply_actions(&plan_capture_outcome(vis, false), panel, editor);
            return;
        }
        let mut rc = RECT::default();
        GetWindowRect(hwnd, &mut rc);
        let pt = POINT {
            x: (rc.left + rc.right) / 2,
            y: (rc.top + rc.bottom) / 2,
        };
        match crate::capture::run_window_headless(settings, pt, hwnd) {
            Some(r) => {
                println!(
                    "[capture] active window {}x{} at ({},{})",
                    r.width, r.height, r.left, r.top
                );
                let _ = plan_capture_outcome(vis, true);
                route_capture_output(settings, db_path, &r, editor, shell_hwnd, panel, vis);
            }
            None => {
                eprintln!("[active] capture failed");
                let err = crate::capture::take_capture_failure()
                    .unwrap_or_else(|| "headless window capture returned no image".into());
                show_messagebox(
                    &crate::i18n::t("err.active_window_failed").replace("{err}", &err),
                    MB_ICONERROR,
                );
                apply_actions(&plan_capture_outcome(vis, false), panel, editor);
            }
        }
    }
}

struct ShellState {
    hwnd: HWND,
    panel: HWND,
    db_path: PathBuf,
    editor: Option<EditorHandle>,
    settings: ProgramSettings,
    vis: VisState,
    in_dispatch: bool,
    direct_draw_active: bool,
    exit_requested: bool,
    preview_run_seq: u64,
}

thread_local! {
    static SHELL: std::cell::RefCell<Option<ShellState>> = const { std::cell::RefCell::new(None) };
}

fn shell_exit_requested() -> bool {
    SHELL.with(|c| {
        c.borrow()
            .as_ref()
            .map(|s| s.exit_requested)
            .unwrap_or(false)
    })
}

fn request_shell_exit() {
    SHELL.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.exit_requested = true;
        }
    });
    if let Some(prev_hwnd) = crate::preview::hwnd() {
        unsafe {
            DestroyWindow(prev_hwnd);
        }
    }
}

struct DispatchGuard;

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        SHELL.with(|c| {
            if let Some(st) = c.borrow_mut().as_mut() {
                st.in_dispatch = false;
            }
        });
    }
}

fn set_direct_draw_active(active: bool) {
    SHELL.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.direct_draw_active = active;
        }
    });
}

fn is_direct_draw_active() -> bool {
    SHELL.with(|c| {
        c.borrow()
            .as_ref()
            .map(|s| s.direct_draw_active)
            .unwrap_or(false)
    })
}

fn handle_shell_message(msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    match msg {
        WM_TIMER if wp == DRAW_POLL_TIMER => {
            let snapshot = SHELL.with(|c| {
                let mut b = c.borrow_mut();
                let st = b.as_mut()?;
                if st.in_dispatch {
                    return None;
                }
                st.in_dispatch = true;
                Some((
                    st.hwnd,
                    st.panel,
                    st.settings.clone(),
                    st.editor.clone(),
                    st.vis,
                ))
            });
            let Some((hwnd, panel, settings, editor, mut vis)) = snapshot else {
                return true;
            };
            let _guard = DispatchGuard;
            poll_direct_draw(hwnd, &settings, &editor, panel, &mut vis);
            SHELL.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.vis = vis;
                }
            });
            true
        }
        WM_HOTKEY => {
            let id = wp as i32;
            let trace = std::env::var_os("FSC_RS_TRACE").is_some();
            let matched = HOTKEY_SLOTS
                .lock()
                .ok()
                .and_then(|s| resolve_hotkey(&s, id).cloned());
            if trace {
                match &matched {
                    Some(s) => eprintln!(
                        "[trace] WM_HOTKEY id={} mode={} registered={}",
                        id, s.mode, s.registered
                    ),
                    None => eprintln!("[trace] WM_HOTKEY id={} no matching slot", id),
                }
            }
            let Some(s) = matched else {
                return true;
            };
            if !s.registered {
                return true;
            }
            let snapshot = SHELL.with(|c| {
                let mut b = c.borrow_mut();
                let st = b.as_mut()?;
                if st.in_dispatch {
                    return None;
                }
                st.in_dispatch = true;
                Some((
                    st.hwnd,
                    st.panel,
                    st.db_path.clone(),
                    st.editor.clone(),
                    st.settings.clone(),
                    st.vis,
                    st.preview_run_seq,
                ))
            });
            let Some((hwnd, panel, db_path, editor, mut settings, mut vis, seq_before)) = snapshot
            else {
                return true;
            };
            let _guard = DispatchGuard;
            dispatch_mode(
                s.mode,
                &mut settings,
                Some(&db_path),
                &editor,
                hwnd,
                panel,
                &mut vis,
            );
            SHELL.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    if st.preview_run_seq == seq_before {
                        st.settings = settings;
                    }
                    st.vis = vis;
                }
            });
            true
        }
        WM_USER_FSC_TRAY => {
            let event = (lp & 0xFFFF) as u32;
            if event == 0x0202 || event == 0x0203 {
                // Left click / double click on the tray icon restores the
                // capture panel; it must not terminate the process (the
                // old placeholder did).
                let panel = SHELL.with(|c| c.borrow().as_ref().map(|s| s.panel));
                if let Some(panel) = panel {
                    if !panel.is_null() {
                        unsafe { ShowWindow(panel, SW_SHOW) };
                    }
                }
            } else if event == 0x0205 {
                let snapshot = SHELL.with(|c| {
                    let mut b = c.borrow_mut();
                    let st = b.as_mut()?;
                    if st.in_dispatch {
                        return None;
                    }
                    st.in_dispatch = true;
                    Some((
                        st.hwnd,
                        st.panel,
                        st.db_path.clone(),
                        st.editor.clone(),
                        st.settings.clone(),
                        st.vis,
                    ))
                });
                let Some((hwnd, panel, db_path, editor, mut settings, mut vis)) = snapshot else {
                    return true;
                };
                let _guard = DispatchGuard;
                let sink = WinTraySink { hwnd };
                if let Some(cmd) = tray_menu(hwnd, panel, &mut settings, &db_path) {
                    if cmd == crate::main_panel::CMD_EXIT {
                        request_shell_exit();
                        return true;
                    }
                    if let Some(tier) = IconSize::ALL
                        .iter()
                        .find(|t| TRAY_ICON_BASE + t.as_i8() as usize == cmd as usize)
                    {
                        settings.icon_size = Some(tier.as_i8());
                        persist_settings(Some(&db_path), &settings, "icon size");
                        apply_icon_size_change(panel, &editor, &sink, *tier);
                    } else {
                        let lang_idx = (cmd as usize).wrapping_sub(TRAY_LANG_BASE);
                        if (1..=2).contains(&lang_idx) {
                            if let Some(lang) = crate::i18n::Lang::from_i8(lang_idx as i8) {
                                crate::i18n::set_current(lang);
                                settings.language_no = Some(lang.as_i8());
                                persist_settings(Some(&db_path), &settings, "language");
                            }
                        } else {
                            run_panel_command(
                                cmd,
                                &mut settings,
                                Some(&db_path),
                                &editor,
                                hwnd,
                                panel,
                                &mut vis,
                            );
                        }
                    }
                }
                SHELL.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        st.settings = settings;
                        st.vis = vis;
                    }
                });
            }
            true
        }
        WM_USER_FSC_PANEL => {
            let cmd = wp as i32;
            if cmd == crate::main_panel::CMD_EXIT {
                request_shell_exit();
                return true;
            }
            let snapshot = SHELL.with(|c| {
                let mut b = c.borrow_mut();
                let st = b.as_mut()?;
                if st.in_dispatch {
                    return None;
                }
                st.in_dispatch = true;
                Some((
                    st.hwnd,
                    st.panel,
                    st.db_path.clone(),
                    st.editor.clone(),
                    st.settings.clone(),
                    st.vis,
                    st.preview_run_seq,
                ))
            });
            let Some((hwnd, panel, db_path, editor, mut settings, mut vis, seq_before)) = snapshot
            else {
                return true;
            };
            let _guard = DispatchGuard;
            let keep_panel_visible = matches!(
                cmd,
                crate::main_panel::CMD_OUTPUT
                    | crate::main_panel::CMD_DELAY
                    | crate::main_panel::CMD_SETTINGS
            );
            let preview_was_open = crate::preview::is_open();
            if !keep_panel_visible && !preview_was_open && !panel.is_null() {
                unsafe { ShowWindow(panel, SW_HIDE) };
            }
            run_panel_command(
                cmd,
                &mut settings,
                Some(&db_path),
                &editor,
                hwnd,
                panel,
                &mut vis,
            );
            if !keep_panel_visible
                && !panel.is_null()
                && !crate::preview::is_open()
                && !is_direct_draw_active()
            {
                unsafe { ShowWindow(panel, SW_SHOW) };
            }
            SHELL.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    if st.preview_run_seq == seq_before {
                        st.settings = settings;
                    }
                    st.vis = vis;
                }
            });
            true
        }
        _ => false,
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            // Issue #78: a panel destroy must not post WM_QUIT. The shell loop
            // breaks only on the explicit `CMD_EXIT` command; leaking a WM_QUIT
            // here would terminate the process behind any close gesture.
            0
        }
        _ => {
            if handle_shell_message(msg, wp, lp) {
                0
            } else {
                unsafe { DefWindowProcA(hwnd, msg, wp, lp) }
            }
        }
    }
}

/// Shared accept / cancel / failure handling for the capture overlays.
///
/// A `None` result means either the user cancelled (Esc / right-click) or the
/// overlay could not start (freeze / DIB / DC / window / foreground failure).
/// The overlay records the latter in the capture-failure channel; when it is
/// present we show a visible error instead of silently treating the failure
/// as a cancel.
fn handle_capture_result(
    mode: i32,
    result: Option<crate::capture::overlay::CaptureResult>,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
    vis: &mut VisState,
) {
    match result {
        Some(r) => {
            println!(
                "[capture] accepted {}x{} at ({},{})",
                r.width, r.height, r.left, r.top
            );
            vis.plan(WinEvent::CaptureAccepted);
            route_capture_output(settings, db_path, &r, editor, shell_hwnd, panel, vis);
        }
        None => match crate::capture::take_capture_failure() {
            Some(err) => {
                eprintln!(
                    "[capture] mode {mode} ({}) failed: {err}",
                    crate::i18n::tr(crate::i18n::Lang::EnUs, mode_key(mode))
                );
                let body = crate::i18n::t("err.capture_start_failed")
                    .replace("{mode}", mode_label(mode))
                    .replace("{err}", &err);
                show_messagebox(&body, MB_ICONERROR);
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
            }
            None => {
                println!("[capture] cancelled");
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
            }
        },
    }
}

// ---------------------------------------------------------------------------
// Delay-before-capture countdown HUD (spec 04 §3.1)
// ---------------------------------------------------------------------------

static COUNTDOWN_SECS_DISPLAY: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

unsafe extern "system" fn countdown_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    if msg == WM_PAINT {
        let mut ps = mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if !hdc.is_null() {
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc);
            let bg = CreateSolidBrush(0x0024_2424);
            FillRect(hdc, &rc, bg);
            DeleteObject(bg as _);
            let border = CreateSolidBrush(0x00D7_7800);
            let top_bar = RECT {
                left: 0,
                top: 0,
                right: rc.right,
                bottom: 4,
            };
            FillRect(hdc, &top_bar, border);
            DeleteObject(border as _);

            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, 0x00FF_FFFF);
            let secs = COUNTDOWN_SECS_DISPLAY.load(Ordering::Relaxed);
            let num = crate::i18n::wide_nul(&secs.to_string());
            let font_face = crate::i18n::wide_nul("Segoe UI");
            let big_h = ((rc.bottom - rc.top) * 55 / 100).max(24);
            let big_font = CreateFontW(
                -big_h,
                0,
                0,
                0,
                700,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                font_face.as_ptr(),
            );
            let old_f = if !big_font.is_null() {
                SelectObject(hdc, big_font as _)
            } else {
                std::ptr::null_mut()
            };
            let num_x = (rc.right - rc.left) / 2 - big_h / 4;
            let num_y = 8;
            TextOutW(
                hdc,
                num_x.max(4),
                num_y,
                num.as_ptr(),
                (num.len() - 1) as i32,
            );
            if !big_font.is_null() {
                SelectObject(hdc, old_f);
                DeleteObject(big_font as _);
            }

            SetTextColor(hdc, 0x00B8_B8B8);
            let hint = crate::i18n::wide_nul(crate::i18n::t("countdown.cancel_hint"));
            let small_h = ((rc.bottom - rc.top) * 18 / 100).max(11);
            let small_font = CreateFontW(
                -small_h,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                font_face.as_ptr(),
            );
            let old_sf = if !small_font.is_null() {
                SelectObject(hdc, small_font as _)
            } else {
                std::ptr::null_mut()
            };
            TextOutW(
                hdc,
                8,
                rc.bottom - small_h - 6,
                hint.as_ptr(),
                (hint.len() - 1) as i32,
            );
            if !small_font.is_null() {
                SelectObject(hdc, old_sf);
                DeleteObject(small_font as _);
            }
        }
        EndPaint(hwnd, &ps);
        return 0;
    }
    DefWindowProcA(hwnd, msg, wp, lp)
}

/// Wait `delay_secs` before capturing, showing a small non-stealing countdown
/// window at bottom-right when `show_countdown` is true. Returns `false` if
/// cancelled with Esc.
fn run_countdown(delay_secs: i32, show_countdown: bool) -> bool {
    if delay_secs <= 0 {
        return true;
    }
    let hwnd = if show_countdown {
        unsafe {
            let class = b"FSCaptureCountdown\0";
            let hinst = GetModuleHandleA(std::ptr::null());
            let wc = WNDCLASSEXA {
                cbSize: mem::size_of::<WNDCLASSEXA>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(countdown_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            RegisterClassExA(&wc);
            let dpi = {
                let dc = GetDC(std::ptr::null_mut());
                let d = if !dc.is_null() {
                    let v = GetDeviceCaps(dc, LOGPIXELSX as i32);
                    ReleaseDC(std::ptr::null_mut(), dc);
                    v
                } else {
                    96
                };
                d.max(96)
            };
            let w = (100 * dpi + 48) / 96;
            let h = (80 * dpi + 48) / 96;
            let mut wa = RECT::default();
            let got_wa =
                SystemParametersInfoA(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut _, 0) != 0;
            let (x, y) = if got_wa {
                (wa.right - w - 16, wa.bottom - h - 16)
            } else {
                (
                    GetSystemMetrics(SM_CXSCREEN) - w - 16,
                    GetSystemMetrics(SM_CYSCREEN) - h - 48,
                )
            };
            COUNTDOWN_SECS_DISPLAY.store(delay_secs, Ordering::Relaxed);
            let hwnd = CreateWindowExA(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                b"Countdown\0".as_ptr(),
                WS_POPUP,
                x.max(0),
                y.max(0),
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                InvalidateRect(hwnd, std::ptr::null(), 1);
            }
            hwnd
        }
    } else {
        std::ptr::null_mut()
    };

    let deadline = Instant::now() + Duration::from_secs(delay_secs as u64);
    let mut last_shown = delay_secs;
    let mut completed = true;
    let mut msg = unsafe { mem::zeroed() };
    // Clear any stale "key pressed since last call" latch (bit 0) before the loop.
    unsafe {
        let _ = GetAsyncKeyState(VK_ESCAPE as i32);
    }
    while Instant::now() < deadline {
        unsafe {
            while PeekMessageA(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageA(&msg);
            }
            // Check both currently-down (0x8000) and pressed-since-last-poll (0x0001)
            // so a quick Esc tap during the 20 ms sleep is never missed.
            if (GetAsyncKeyState(VK_ESCAPE as i32) as u16) & 0x8001 != 0 {
                completed = false;
                break;
            }
        }
        let rem = deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f32()
            .ceil() as i32;
        let rem = rem.clamp(1, delay_secs);
        if rem != last_shown {
            last_shown = rem;
            COUNTDOWN_SECS_DISPLAY.store(rem, Ordering::Relaxed);
            if !hwnd.is_null() {
                unsafe {
                    InvalidateRect(hwnd, std::ptr::null(), 1);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    if !hwnd.is_null() {
        unsafe {
            DestroyWindow(hwnd);
        }
    }
    completed
}

/// Apply configured delay-before-capture (and auto-reset to 0 when enabled).
/// Returns `false` if the user cancelled during countdown.
fn wait_capture_delay(settings: &mut ProgramSettings, db_path: Option<&Path>) -> bool {
    let delay = settings.delay_before_capture.unwrap_or(0).clamp(0, 9) as i32;
    if delay <= 0 {
        return true;
    }
    let show = settings.show_count_down.unwrap_or(true);
    let ok = run_countdown(delay, show);
    if ok && settings.delay_auto_clear.unwrap_or(false) {
        DELAY_SECS.store(0, Ordering::Relaxed);
        settings.delay_before_capture = Some(0);
        persist_settings(db_path, settings, "delay auto clear");
    }
    ok
}

// ---------------------------------------------------------------------------
// Settings dialog integration
// ---------------------------------------------------------------------------

fn run_settings_dialog(
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
) {
    if crate::settings_dialog::show(settings) {
        persist_settings(db_path, settings, "settings dialog");
        sync_atomics_from_settings(settings);
        crate::i18n::set_current(settings.language());
        let sink = WinTraySink { hwnd: shell_hwnd };
        apply_icon_size_change(panel, editor, &sink, settings.icon_size());
        reload_hotkeys(shell_hwnd, settings);
    }
}

pub(crate) fn dispatch_mode(
    mode: i32,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
    vis: &mut VisState,
) {
    if matches!(
        mode,
        MODE_ACTIVE_WINDOW
            | MODE_WINDOW_OBJECT
            | MODE_RECTANGLE
            | MODE_FREEHAND
            | MODE_FULL_SCREEN
            | MODE_SCROLLING
            | MODE_FIXED_REGION
    ) {
        LAST_MODE.store(mode, Ordering::Relaxed);
    }
    match mode {
        MODE_ACTIVE_WINDOW => {
            println!("[hotkey] active window (mode 1)");
            capture_active_window(settings, db_path, editor, shell_hwnd, panel, vis);
        }
        MODE_WINDOW_OBJECT => {
            println!("[hotkey] window/object capture (mode 2)");
            if std::env::var_os("FSC_RS_TRACE").is_some() {
                crate::capture::probe_environment();
            }
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::run_window(settings);
            handle_capture_result(
                MODE_WINDOW_OBJECT,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_RECTANGLE => {
            println!("[hotkey] rectangle capture (mode 3)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::run(settings);
            handle_capture_result(
                MODE_RECTANGLE,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_FREEHAND => {
            println!("[hotkey] freehand capture (mode 4)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::freehand::run(settings);
            handle_capture_result(
                MODE_FREEHAND,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_FULL_SCREEN => {
            println!("[hotkey] full screen (mode 5)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::run_full_screen(settings);
            handle_capture_result(
                MODE_FULL_SCREEN,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_SCROLLING => {
            println!("[hotkey] scrolling capture (mode 6)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::run_scrolling(settings);
            handle_capture_result(
                MODE_SCROLLING,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_MAGNIFIER => {
            println!("[hotkey] screen magnifier (mode 7)");
            crate::capture::magnifier::run(settings);
        }
        MODE_PICKER => {
            println!("[hotkey] color picker (mode 8)");
            crate::capture::color_picker::run(settings);
        }
        MODE_RULER => {
            println!("[hotkey] screen ruler (mode 9)");
            crate::capture::ruler::run(settings);
        }
        MODE_FIXED_REGION => {
            println!("[hotkey] fixed-size region (mode 10)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::fixed_region::run(settings);
            handle_capture_result(
                MODE_FIXED_REGION,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_REPEAT => {
            let last = LAST_MODE.load(Ordering::Relaxed);
            if last != 0 && last != MODE_REPEAT {
                dispatch_mode(last, settings, db_path, editor, shell_hwnd, panel, vis);
            }
        }
        MODE_PASTE_CLIPBOARD => {
            println!("[hotkey] paste from clipboard (mode 12)");
            import_from_clipboard(settings, editor, panel, vis);
        }
        MODE_CROSSHAIR => {
            println!("[hotkey] screen crosshair (mode 13)");
            crate::capture::crosshair::run(settings);
        }
        MODE_SETTINGS => {
            println!("[hotkey] settings dialog (mode 14)");
            run_settings_dialog(settings, db_path, editor, shell_hwnd, panel);
        }
        MODE_FOCUS => {
            println!("[hotkey] screen focus (mode 15)");
            crate::capture::focus::run(settings);
        }
        0 => println!("[hotkey] slot registered but no handler wired yet"),
        m => println!("[hotkey] mode {m} -- not implemented"),
    }
}

/// Translate the state machine's action set into Win32 / channel calls.
///
/// The panel HWND is owned here; the preview HWND and the Draw page are
/// reached through their existing handles. Missing handles are skipped rather
/// than panicked, matching the existing null-HWND guards elsewhere.
fn apply_actions(actions: &[Action], panel: HWND, editor: &Option<EditorHandle>) {
    let preview_hwnd = crate::preview::hwnd();
    for action in actions {
        unsafe {
            match *action {
                Action::Show(Role::Panel) => {
                    if !panel.is_null() {
                        ShowWindow(panel, SW_SHOW);
                    }
                }
                Action::Hide(Role::Panel) => {
                    if !panel.is_null() {
                        ShowWindow(panel, SW_HIDE);
                    }
                }
                Action::Foreground(Role::Panel) => {
                    if !panel.is_null() {
                        force_foreground(panel);
                    }
                }
                Action::Show(Role::Preview) => {
                    if let Some(h) = preview_hwnd {
                        ShowWindow(h, SW_SHOW);
                    }
                }
                Action::Hide(Role::Preview) => {
                    if let Some(h) = preview_hwnd {
                        ShowWindow(h, SW_HIDE);
                    }
                }
                Action::Foreground(Role::Preview) => {
                    if let Some(h) = preview_hwnd {
                        force_foreground(h);
                    }
                }
                Action::Show(Role::Draw) | Action::Foreground(Role::Draw) => {
                    if let Some(e) = editor {
                        e.raise();
                    }
                }
                Action::Hide(Role::Draw) => {
                    if let Some(e) = editor {
                        e.close();
                    }
                }
                Action::Restore(_) => {
                    // Resolved to Show/Hide by `VisState::resolve` before this
                    // layer runs; an unresolved restore here is a wiring bug, so
                    // log and skip rather than guess a visibility.
                    eprintln!(
                        "[shell] unresolved Restore action reached the execution layer; skipping"
                    );
                }
            }
        }
    }
}

/// Route an accepted capture according to `settings.capture_destination`,
/// `settings.auto_copy_to_clipboard`, and `settings.preview_in_editor`
/// (spec 04 §4.1).
fn route_capture_output(
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    r: &crate::capture::overlay::CaptureResult,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
    vis: &mut VisState,
) {
    let image = bgr_to_rgba(r);
    // Always leave a debug PNG behind for the harness when requested.
    save_debug_png(r);

    let dest = CaptureDest::from_setting(settings.capture_destination);
    let auto_copy = settings.auto_copy_to_clipboard.unwrap_or(false);
    let preview_after = settings.preview_in_editor.unwrap_or(false);

    if auto_copy && dest != CaptureDest::Clipboard {
        if crate::editor::clipboard::set_image_with_owner(
            shell_hwnd,
            &image.data,
            image.width,
            image.height,
        ) {
            println!(
                "[output] auto-copied {}x{} to clipboard",
                image.width, image.height
            );
        } else {
            eprintln!("[output] auto-copy to clipboard failed");
        }
    }

    match dest {
        CaptureDest::Editor => {
            open_preview_image(settings, image, editor, panel, vis);
        }
        CaptureDest::Draw => {
            if let Some(ed) = editor {
                println!(
                    "[output] opening {}x{} directly in Draw host",
                    image.width, image.height
                );
                let _ = vis.plan(WinEvent::DrawRequested);
                set_direct_draw_active(true);
                ed.open(image);
                ed.raise();
                if !shell_hwnd.is_null() {
                    unsafe {
                        SetTimer(shell_hwnd, DRAW_POLL_TIMER, 50, None);
                    }
                }
            } else {
                eprintln!("[output] Draw host unavailable; falling back to Preview");
                open_preview_image(settings, image, editor, panel, vis);
            }
        }
        CaptureDest::Clipboard => {
            if crate::editor::clipboard::set_image_with_owner(
                shell_hwnd,
                &image.data,
                image.width,
                image.height,
            ) {
                println!(
                    "[output] copied {}x{} to clipboard",
                    image.width, image.height
                );
            } else {
                eprintln!("[output] clipboard copy failed");
                show_messagebox(crate::i18n::t("err.copy_failed"), MB_ICONERROR);
            }
            if preview_after {
                open_preview_image(settings, image, editor, panel, vis);
            } else {
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
        CaptureDest::File => {
            let initial_dir = auto_save_dir(settings);
            let serial = (settings.auto_serial.unwrap_or(0).max(0) as u32) + 1;
            let tpl = settings
                .filename_template_w
                .as_deref()
                .unwrap_or("$Y-$M-$D_#####");
            let stem = expand_filename_template(tpl, LocalDateTime::now(), serial);
            let ext = auto_save_extension(settings);
            let default_name = format!("{stem}.{ext}");
            if let Some(path) =
                crate::editor::filedialog::save_image(&default_name, Some(&initial_dir), panel)
            {
                let quality = settings.jpeg_quality.unwrap_or(90).clamp(1, 100) as u8;
                match save_rgba_to_path(&image, &path, quality) {
                    Ok(()) => {
                        println!("[output] saved to {}", path.display());
                        record_last_saved_path(&path, settings, db_path);
                    }
                    Err(e) => {
                        eprintln!("[output] save failed: {e}");
                        show_messagebox(
                            &format!("{}\n{e}", crate::i18n::t("err.save")),
                            MB_ICONERROR,
                        );
                    }
                }
            }
            if preview_after {
                open_preview_image(settings, image, editor, panel, vis);
            } else {
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
        CaptureDest::AutoSave => {
            match auto_save_image(&image, settings, db_path) {
                Ok(path) => {
                    println!("[output] auto-saved to {}", path.display());
                }
                Err(e) => {
                    eprintln!("[output] auto-save failed: {e}");
                    show_messagebox(
                        &format!("{}\n{e}", crate::i18n::t("err.save")),
                        MB_ICONERROR,
                    );
                }
            }
            if preview_after {
                open_preview_image(settings, image, editor, panel, vis);
            } else {
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
        CaptureDest::Printer => {
            if let Err(e) = print_image(&image, panel) {
                eprintln!("[output] print failed: {e}");
                show_messagebox(
                    &format!("{}\n{e}", crate::i18n::t("err.print_failed")),
                    MB_ICONERROR,
                );
            }
            if preview_after {
                open_preview_image(settings, image, editor, panel, vis);
            } else {
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
    }
}

/// Poll direct-to-Draw replies while `CaptureDest::Draw` is active.
fn poll_direct_draw(
    shell_hwnd: HWND,
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    let Some(ed) = editor else {
        set_direct_draw_active(false);
        unsafe {
            KillTimer(shell_hwnd, DRAW_POLL_TIMER);
        }
        return;
    };
    for reply in ed.poll() {
        match reply {
            DrawResult::Accepted {
                pixels,
                width,
                height,
            } => {
                set_direct_draw_active(false);
                unsafe {
                    KillTimer(shell_hwnd, DRAW_POLL_TIMER);
                }
                if settings.preview_in_editor.unwrap_or(false) {
                    if let Some(img) =
                        crate::image::RgbaImage::from_raw(width as usize, height as usize, pixels)
                    {
                        open_preview_image(settings, img, editor, panel, vis);
                        return;
                    }
                }
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
            DrawResult::Cancelled => {
                set_direct_draw_active(false);
                unsafe {
                    KillTimer(shell_hwnd, DRAW_POLL_TIMER);
                }
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
            DrawResult::Saved(path) => {
                set_direct_draw_active(false);
                if let Ok(mut g) = LAST_SAVED_PATH.lock() {
                    *g = Some(path);
                }
                unsafe {
                    KillTimer(shell_hwnd, DRAW_POLL_TIMER);
                }
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
    }
}

/// Hand an `RgbaImage` to the preview window (spec 04 §4.2/§5).
fn open_preview_image(
    settings: &ProgramSettings,
    image: crate::image::RgbaImage,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    if crate::preview::is_open() {
        // A capture while the editor is open becomes a new tab (spec 04 §11).
        crate::preview::add_capture(image);
        println!("[preview] added capture as a new editor tab");
        return;
    }
    // Sync current settings/vis and release `in_dispatch` before entering the
    // blocking Preview message loop so hotkeys, panel commands, and tray clicks
    // remain responsive (e.g. taking a 2nd capture into a new tab).
    SHELL.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.settings = settings.clone();
            st.vis = *vis;
            st.in_dispatch = false;
            st.preview_run_seq = st.preview_run_seq.wrapping_add(1);
        }
    });
    let t = Instant::now();
    match crate::preview::run_preview(settings.clone(), image, editor.clone()) {
        Some(preview) => {
            println!(
                "[preview] closed after {} ms{}",
                t.elapsed().as_millis(),
                if preview.draw_requested {
                    " (D pressed)"
                } else {
                    ""
                }
            );
        }
        None => eprintln!("[preview] no preview returned (reused tab or creation failed)"),
    }
    // Re-acquire dispatch state and pick up any `vis` updates from nested
    // captures that ran while Preview was open.
    SHELL.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.in_dispatch = true;
            *vis = st.vis;
        }
    });
    // Rule 6: the preview loop has ended. Restore the panel and make sure no
    // orphan Draw page stays on screen.
    apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
}

// ---------------------------------------------------------------------------
// Auto-Save filename template expansion & format encoding
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LocalDateTime {
    pub(crate) year: u16,
    pub(crate) month: u16,
    pub(crate) day: u16,
    pub(crate) hour: u16,
    pub(crate) minute: u16,
    pub(crate) second: u16,
}

impl LocalDateTime {
    fn now() -> Self {
        unsafe {
            let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
            Self {
                year: st.wYear,
                month: st.wMonth,
                day: st.wDay,
                hour: st.wHour,
                minute: st.wMinute,
                second: st.wSecond,
            }
        }
    }
}

/// Expand FastStone Capture filename template tokens (`$Y`, `$y`, `$M`, `$D`,
/// `$H`, `$N`/`$m`, `$S`/`$s`, and `#` serial runs like `#####`).
/// Illegal Windows filename characters are replaced with `_`.
pub(crate) fn expand_filename_template(template: &str, dt: LocalDateTime, serial: u32) -> String {
    let src = if template.trim().is_empty() {
        "$Y-$M-$D_#####"
    } else {
        template.trim()
    };
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len() + 16);
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            let next = chars[i + 1];
            match next {
                'Y' => out.push_str(&format!("{:04}", dt.year)),
                'y' => out.push_str(&format!("{:02}", dt.year % 100)),
                'M' => out.push_str(&format!("{:02}", dt.month)),
                'D' => out.push_str(&format!("{:02}", dt.day)),
                'H' => out.push_str(&format!("{:02}", dt.hour)),
                'N' | 'm' => out.push_str(&format!("{:02}", dt.minute)),
                'S' | 's' => out.push_str(&format!("{:02}", dt.second)),
                '$' => out.push('$'),
                other => {
                    out.push('$');
                    out.push(sanitize_filename_char(other));
                }
            }
            i += 2;
        } else if chars[i] == '#' {
            let start = i;
            while i < chars.len() && chars[i] == '#' {
                i += 1;
            }
            let width = i - start;
            out.push_str(&format!("{serial:0width$}"));
        } else {
            out.push(sanitize_filename_char(chars[i]));
            i += 1;
        }
    }
    if out.is_empty() {
        format!("{:04}-{:02}-{:02}_{serial:05}", dt.year, dt.month, dt.day)
    } else {
        out
    }
}

fn sanitize_filename_char(c: char) -> char {
    match c {
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
        _ => c,
    }
}

/// Resolve the target directory for Auto Save / Save As.
fn auto_save_dir(settings: &ProgramSettings) -> PathBuf {
    if let Some(ref p) = settings.last_save_as_path_w {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        let pics = home.join("Pictures");
        if pics.is_dir() {
            return pics;
        }
        let desk = home.join("Desktop");
        if desk.is_dir() {
            return desk;
        }
    }
    std::env::temp_dir()
}

/// Resolve the auto-save image extension from `AutoOutputFormat` / `NewImageSaveFormat`.
pub(crate) fn auto_save_extension(settings: &ProgramSettings) -> &'static str {
    match settings.auto_output_format {
        Some(0) => "bmp",
        Some(1) => "gif",
        Some(2) => "jpg",
        Some(4) => "png",
        Some(5) => "tif",
        _ => {
            if let Some(ref fmt) = settings.new_image_save_format {
                let norm = fmt.trim().trim_start_matches('.').to_ascii_lowercase();
                match norm.as_str() {
                    "bmp" => return "bmp",
                    "gif" => return "gif",
                    "jpg" | "jpeg" => return "jpg",
                    "tif" | "tiff" => return "tif",
                    "png" => return "png",
                    _ => {}
                }
            }
            "png"
        }
    }
}

/// Save an `RgbaImage` atomically using the format indicated by `path`'s
/// extension. Encodes into a sibling temporary file and renames on success so
/// a 0-byte or half-written target file is never left behind.
fn save_rgba_to_path(
    img: &crate::image::RgbaImage,
    path: &Path,
    jpeg_quality: u8,
) -> std::io::Result<()> {
    let buf: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
        image::ImageBuffer::from_raw(img.width as u32, img.height as u32, img.data.clone())
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "zero-sized image")
            })?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "png".to_string());
    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("capture"));
    tmp_name.push(format!(".tmp.{}", std::process::id()));
    let tmp_path = path.with_file_name(tmp_name);

    let encode_res = (|| -> std::io::Result<()> {
        let file = std::fs::File::create(&tmp_path)?;
        let mut writer = std::io::BufWriter::new(file);
        match ext.as_str() {
            "jpg" | "jpeg" => {
                let rgb = image::DynamicImage::ImageRgba8(buf).to_rgb8();
                let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(
                    &mut writer,
                    jpeg_quality.clamp(1, 100),
                );
                enc.encode_image(&rgb)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            "bmp" => {
                let mut enc = image::codecs::bmp::BmpEncoder::new(&mut writer);
                enc.encode(
                    buf.as_raw(),
                    img.width as u32,
                    img.height as u32,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            "gif" => {
                // speed=30 keeps NeuQuant quantization fast even on ultra-wide
                // multi-monitor screenshots (e.g. 7680x1600) instead of stalling
                // the UI thread at default speed=1.
                let mut enc = image::codecs::gif::GifEncoder::new_with_speed(&mut writer, 30);
                enc.encode_frame(image::Frame::new(buf))
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            "tif" | "tiff" => {
                use image::ImageEncoder as _;
                let enc = image::codecs::tiff::TiffEncoder::new(&mut writer);
                enc.write_image(
                    buf.as_raw(),
                    img.width as u32,
                    img.height as u32,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            _ => {
                use image::ImageEncoder as _;
                let enc = image::codecs::png::PngEncoder::new(&mut writer);
                enc.write_image(
                    buf.as_raw(),
                    img.width as u32,
                    img.height as u32,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
        }
        use std::io::Write as _;
        writer.flush()?;
        Ok(())
    })();

    if let Err(e) = encode_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

fn auto_save_image(
    img: &crate::image::RgbaImage,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
) -> std::io::Result<PathBuf> {
    let dir = auto_save_dir(settings);
    std::fs::create_dir_all(&dir)?;
    let tpl = settings
        .filename_template_w
        .as_deref()
        .unwrap_or("$Y-$M-$D_#####")
        .to_string();
    let ext = auto_save_extension(settings);
    let dt = LocalDateTime::now();
    let start_serial = (settings.auto_serial.unwrap_or(0).max(0) as u32) + 1;
    let mut chosen_serial = start_serial;
    let mut target = dir.join(format!(
        "{}.{ext}",
        expand_filename_template(&tpl, dt, chosen_serial)
    ));
    let has_serial = tpl.contains('#');
    for bump in 0..10_000u32 {
        let candidate_serial = start_serial + bump;
        let stem = expand_filename_template(&tpl, dt, candidate_serial);
        let candidate = if bump == 0 || has_serial {
            dir.join(format!("{stem}.{ext}"))
        } else {
            dir.join(format!("{stem}_{}.{ext}", bump + 1))
        };
        if !candidate.exists() {
            chosen_serial = candidate_serial;
            target = candidate;
            break;
        }
    }
    let quality = settings
        .auto_jpeg_quality
        .or(settings.jpeg_quality)
        .unwrap_or(90)
        .clamp(1, 100) as u8;
    save_rgba_to_path(img, &target, quality)?;
    settings.auto_serial = Some((chosen_serial % 127) as i8);
    record_last_saved_path(&target, settings, db_path);
    Ok(target)
}

// ---------------------------------------------------------------------------
// Win32 Print path (`PrintDlgW` + `StartDocW` + `StretchDIBits`)
// ---------------------------------------------------------------------------

fn print_image(img: &crate::image::RgbaImage, owner: HWND) -> Result<(), String> {
    #[repr(C)]
    #[allow(non_snake_case)]
    struct DocInfoW {
        cbSize: i32,
        lpszDocName: *const u16,
        lpszOutput: *const u16,
        lpszDatatype: *const u16,
        fwType: u32,
    }
    #[link(name = "gdi32")]
    extern "system" {
        fn StartDocW(hdc: HDC, lpdi: *const DocInfoW) -> i32;
        fn EndDoc(hdc: HDC) -> i32;
        fn StartPage(hdc: HDC) -> i32;
        fn EndPage(hdc: HDC) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalFree(hmem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }

    if img.width == 0 || img.height == 0 {
        return Err("cannot print an empty image".into());
    }
    unsafe {
        let mut pd: PRINTDLGW = mem::zeroed();
        pd.lStructSize = mem::size_of::<PRINTDLGW>() as u32;
        pd.hwndOwner = owner;
        pd.Flags = PD_RETURNDC | PD_NOPAGENUMS | PD_NOSELECTION;
        pd.nCopies = 1;
        if PrintDlgW(&mut pd) == 0 {
            // User cancelled the print dialog.
            return Ok(());
        }
        let hdc = pd.hDC;
        if !pd.hDevMode.is_null() {
            GlobalFree(pd.hDevMode);
        }
        if !pd.hDevNames.is_null() {
            GlobalFree(pd.hDevNames);
        }
        if hdc.is_null() {
            return Err("printer device context was null".into());
        }

        let doc_name = crate::i18n::wide_nul(crate::i18n::t("app.title"));
        let di = DocInfoW {
            cbSize: mem::size_of::<DocInfoW>() as i32,
            lpszDocName: doc_name.as_ptr(),
            lpszOutput: std::ptr::null(),
            lpszDatatype: std::ptr::null(),
            fwType: 0,
        };

        let job = StartDocW(hdc, &di);
        if job <= 0 {
            DeleteDC(hdc);
            return Err(format!("StartDocW failed ({job})"));
        }
        if StartPage(hdc) <= 0 {
            EndDoc(hdc);
            DeleteDC(hdc);
            return Err("StartPage failed".into());
        }

        let page_w = GetDeviceCaps(hdc, HORZRES as i32).max(1);
        let page_h = GetDeviceCaps(hdc, VERTRES as i32).max(1);
        let scale = (page_w as f64 / img.width as f64).min(page_h as f64 / img.height as f64);
        let dst_w = ((img.width as f64 * scale).round() as i32).clamp(1, page_w);
        let dst_h = ((img.height as f64 * scale).round() as i32).clamp(1, page_h);
        let dst_x = (page_w - dst_w) / 2;
        let dst_y = (page_h - dst_h) / 2;

        // Top-down 32-bit BGRA for StretchDIBits.
        let mut bgra = vec![0u8; img.width * img.height * 4];
        for (src, dst) in img.data.chunks_exact(4).zip(bgra.chunks_exact_mut(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: img.width as i32,
                biHeight: -(img.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: bgra.len() as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [mem::zeroed()],
        };

        SetStretchBltMode(hdc, HALFTONE as i32);
        let lines = StretchDIBits(
            hdc,
            dst_x,
            dst_y,
            dst_w,
            dst_h,
            0,
            0,
            img.width as i32,
            img.height as i32,
            bgra.as_ptr() as *const _,
            &bmi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        EndPage(hdc);
        EndDoc(hdc);
        DeleteDC(hdc);
        if lines == 0 {
            return Err("StretchDIBits returned 0".into());
        }
        Ok(())
    }
}

/// DIB BGR -> RGBA.
fn bgr_to_rgba(r: &crate::capture::overlay::CaptureResult) -> crate::image::RgbaImage {
    let mut out = crate::image::RgbaImage::new(r.width as usize, r.height as usize);
    for (i, px) in r.pixels.chunks_exact(3).enumerate() {
        let o = i * 4;
        out.data[o] = px[2];
        out.data[o + 1] = px[1];
        out.data[o + 2] = px[0];
        out.data[o + 3] = 255;
    }
    out
}

fn save_debug_png(r: &crate::capture::overlay::CaptureResult) {
    use image::ColorType;
    // FSC_RS_OUT lets the test harness pick a distinct file per run.
    let path = std::env::var_os("FSC_RS_OUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("fsc-rs-capture.png"));
    // Pixels are BGR (DIB order); image crate expects RGB.
    let mut rgb = r.pixels.clone();
    for px in rgb.chunks_exact_mut(3) {
        px.swap(0, 2);
    }
    let img = image::RgbaImage::from_raw(r.width as u32, r.height as u32, {
        let mut out = Vec::with_capacity((r.width * r.height * 4) as usize);
        for p in rgb.chunks_exact(3) {
            out.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
        out
    });
    if let Some(img) = img {
        match img.save_with_format(&path, image::ImageFormat::Png) {
            Ok(_) => println!("[capture] saved debug PNG: {}", path.display()),
            Err(e) => eprintln!("[capture] PNG save failed: {e}"),
        }
    }
    let _ = ColorType::Rgb8;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(id: i32, mods: u32, vk: u32, mode: i32, registered: bool, last_error: u32) -> Slot {
        Slot {
            id,
            mods,
            vk,
            mode,
            registered,
            last_error,
        }
    }

    /// Test sink: records every tier it was asked to apply, so the
    /// tier-change path can be asserted without a real notification icon
    /// (issue #22 验收③).
    struct RecordingSink {
        calls: std::sync::Mutex<Vec<IconSize>>,
    }

    impl TrayIconSink for RecordingSink {
        fn set_tier(&self, tier: IconSize) {
            self.calls.lock().expect("recording sink lock").push(tier);
        }
    }

    #[test]
    fn icon_size_change_refreshes_panel_slot_and_tray_sink() {
        let sink = RecordingSink {
            calls: std::sync::Mutex::new(Vec::new()),
        };
        apply_icon_size_change(std::ptr::null_mut(), &None, &sink, IconSize::XL);
        let calls = sink.calls.lock().expect("recording sink lock").clone();
        assert_eq!(calls, vec![IconSize::XL]);
        assert_eq!(crate::main_panel::active_tier(), IconSize::XL);
    }

    #[test]
    fn tray_icon_for_maps_each_tier_to_its_logical_edge() {
        let sizes: Vec<i32> = IconSize::ALL
            .iter()
            .map(|t| tray_icon_for(*t).size)
            .collect();
        assert_eq!(sizes, [16, 20, 24, 32]);
        for w in sizes.windows(2) {
            assert!(
                w[0] < w[1],
                "tray icon edge must grow across tiers: {sizes:?}"
            );
        }
        for tier in IconSize::ALL {
            let spec = tray_icon_for(tier);
            assert_eq!(spec.size, tier.pixels());
            let bgra = render_tray_bgra(spec.size);
            assert_eq!(bgra.len(), (spec.size * spec.size * 4) as usize);
            assert!(bgra.chunks_exact(4).any(|px| px[3] == 0xFF));
        }
    }

    #[test]
    fn slot_mode_mapping_matches_spec_04() {
        assert_eq!(mode_for_slot(1), MODE_ACTIVE_WINDOW);
        assert_eq!(mode_for_slot(2), MODE_WINDOW_OBJECT);
        assert_eq!(mode_for_slot(3), MODE_RECTANGLE);
        assert_eq!(mode_for_slot(4), MODE_FREEHAND);
        assert_eq!(mode_for_slot(5), MODE_FULL_SCREEN);
        assert_eq!(mode_for_slot(6), MODE_SCROLLING);
        assert_eq!(mode_for_slot(7), MODE_MAGNIFIER);
        assert_eq!(mode_for_slot(8), MODE_PICKER);
        assert_eq!(mode_for_slot(9), MODE_RULER);
        assert_eq!(mode_for_slot(10), MODE_FIXED_REGION);
        assert_eq!(mode_for_slot(11), MODE_REPEAT);
        assert_eq!(mode_for_slot(12), MODE_PASTE_CLIPBOARD);
        assert_eq!(mode_for_slot(13), MODE_CROSSHAIR);
        assert_eq!(mode_for_slot(14), MODE_SETTINGS);
        assert_eq!(mode_for_slot(15), MODE_FOCUS);
        assert_eq!(mode_for_slot(0), 0);
        assert_eq!(mode_for_slot(16), 0);
    }

    #[test]
    fn vk_label_maps_printscreen_and_comma_correctly() {
        // VK_SNAPSHOT is 0x2C (PrintScreen); VK_OEM_COMMA is 0xBC.
        assert_eq!(vk_label(0x2C), "PrintScreen");
        assert_eq!(vk_label(0xBC), crate::i18n::t("combo.vk_comma"));
        assert_eq!(
            combo_label(0, 0x2C),
            format!("{}+PrintScreen", crate::i18n::t("combo.no_modifiers"))
        );
    }

    #[test]
    fn capture_dest_setting_and_menu_round_trip() {
        let cases = [
            (0i8, CaptureDest::Editor, 0usize),
            (9i8, CaptureDest::Draw, 1usize),
            (1i8, CaptureDest::Clipboard, 2usize),
            (2i8, CaptureDest::File, 3usize),
            (3i8, CaptureDest::AutoSave, 4usize),
            (4i8, CaptureDest::Printer, 5usize),
        ];
        for (setting, expected, menu_idx) in cases {
            let decoded = CaptureDest::from_setting(Some(setting));
            assert_eq!(decoded, expected);
            assert_eq!(decoded.as_setting(), setting);
            assert_eq!(decoded.menu_index(), menu_idx);
            assert_eq!(CaptureDest::from_menu_index(menu_idx), Some(expected));
        }
        assert_eq!(CaptureDest::from_setting(None), CaptureDest::Editor);
        assert_eq!(CaptureDest::from_setting(Some(99)), CaptureDest::Editor);
        for greyed in 6..12 {
            assert_eq!(CaptureDest::from_menu_index(greyed), None);
        }
    }

    #[test]
    fn delay_menu_mapping_avoids_off_by_one() {
        assert_eq!(delay_menu_index(0), 0);
        assert_eq!(delay_secs_from_menu_index(0), Some(0));
        // Index 1 is the separator row and must not resolve to a delay.
        assert_eq!(delay_secs_from_menu_index(1), None);
        for secs in 1..=9 {
            let idx = delay_menu_index(secs);
            assert_eq!(idx, (secs + 1) as usize);
            assert_eq!(delay_secs_from_menu_index(idx), Some(secs));
        }
    }

    #[test]
    fn expand_filename_template_expands_tokens_and_serial() {
        let dt = LocalDateTime {
            year: 2026,
            month: 4,
            day: 9,
            hour: 7,
            minute: 5,
            second: 3,
        };
        assert_eq!(
            expand_filename_template("$Y-$M-$D_#####", dt, 42),
            "2026-04-09_00042"
        );
        assert_eq!(
            expand_filename_template("cap_$y$M$D_$H$N$S_###", dt, 7),
            "cap_260409_070503_007"
        );
        // Empty template uses default.
        assert_eq!(expand_filename_template("   ", dt, 1), "2026-04-09_00001");
        // Illegal Windows filename characters are sanitized.
        assert_eq!(
            expand_filename_template("shot:$H:$N?$S*#", dt, 3),
            "shot_07_05_03_3"
        );
    }

    #[test]
    fn auto_save_extension_maps_format_settings() {
        let mut s = ProgramSettings::default();
        assert_eq!(auto_save_extension(&s), "png");
        s.auto_output_format = Some(0);
        assert_eq!(auto_save_extension(&s), "bmp");
        s.auto_output_format = Some(2);
        assert_eq!(auto_save_extension(&s), "jpg");
        s.auto_output_format = Some(4);
        assert_eq!(auto_save_extension(&s), "png");
        s.auto_output_format = None;
        s.new_image_save_format = Some(".JPEG".into());
        assert_eq!(auto_save_extension(&s), "jpg");
    }

    #[test]
    fn readiness_marker_matches_the_e2e_stderr_regex() {
        // Issue #9 NIT-4: every e2e startup loop greps `skeleton running` out
        // of the stderr log. The marker string must keep that substring and
        // report the slot count; the call site logs it via `eprintln!`.
        let marker = readiness_marker(3);
        assert!(marker.contains("skeleton running"), "marker: {marker}");
        assert!(marker.contains("3"), "marker: {marker}");
        assert_eq!(marker, "skeleton running, 3 hotkey slot(s):");
    }

    #[test]
    fn combo_labels_match_issue_combos() {
        // fsc.db decoded values: slot 2 ctrl=5 code=65; slot 6 ctrl=7 code=65;
        // slot 3 ctrl=1 code=65. Modifier/VK proper nouns are ASCII; only the
        // two fallback placeholders resolve through i18n (#31).
        assert_eq!(combo_label(5, 65), "Alt+Shift+A");
        assert_eq!(combo_label(7, 65), "Ctrl+Alt+Shift+A");
        assert_eq!(combo_label(1, 65), "Alt+A");
        assert_eq!(
            combo_label(0, 0),
            format!(
                "{}+{}",
                crate::i18n::t("combo.no_modifiers"),
                crate::i18n::t("combo.vk_unassigned")
            )
        );
    }

    #[test]
    fn conflict_report_lists_combo_mode_and_suggestion() {
        let failed = vec![
            slot(2, 5, 65, MODE_WINDOW_OBJECT, false, 1409),
            slot(6, 7, 65, MODE_SCROLLING, false, 0),
        ];
        let report = build_conflict_report(&failed);
        // Combo letters are ASCII proper nouns; mode names and suggestions
        // resolve through i18n (#31). Assert against the resolved zh-CN
        // values (the test process defaults to ZhCn) instead of hardcoded
        // Chinese literals.
        assert!(report.contains("Alt+Shift+A"), "report: {report}");
        assert!(
            report.contains(crate::i18n::tr(
                crate::i18n::Lang::ZhCn,
                "mode.window_object"
            )),
            "report: {report}"
        );
        assert!(
            report.contains(crate::i18n::tr(
                crate::i18n::Lang::ZhCn,
                "hk.suggest.window_object"
            )),
            "report: {report}"
        );
        assert!(report.contains("Ctrl+Alt+Shift+A"), "report: {report}");
        assert!(
            report.contains(crate::i18n::tr(crate::i18n::Lang::ZhCn, "mode.scrolling")),
            "report: {report}"
        );
        assert!(
            report.contains(crate::i18n::tr(
                crate::i18n::Lang::ZhCn,
                "hk.suggest.scrolling"
            )),
            "report: {report}"
        );
        assert!(
            report.contains(
                &crate::i18n::tr(crate::i18n::Lang::ZhCn, "hk.conflict_error_code")
                    .replace("{code}", "1409")
            ),
            "report: {report}"
        );
    }

    #[test]
    fn mode_label_is_nonempty_for_known_modes() {
        for mode in [
            MODE_MAGNIFIER,
            MODE_WINDOW_OBJECT,
            MODE_RECTANGLE,
            MODE_SCROLLING,
            MODE_ACTIVE_WINDOW,
            MODE_FULL_SCREEN,
        ] {
            assert!(!mode_label(mode).is_empty());
        }
        // Fallback resolves through the i18n unknown-mode key, not a literal.
        assert_eq!(mode_label(999), crate::i18n::t("mode.unknown"));
    }

    #[test]
    fn capture_failure_channel_records_then_clears() {
        // A fresh thread has no recorded failure; take returns None.
        assert!(crate::capture::take_capture_failure().is_none());
        crate::capture::note_capture_failure("overlay window failed");
        assert_eq!(
            crate::capture::take_capture_failure().as_deref(),
            Some("overlay window failed")
        );
        // take clears the value: the next capture starts clean.
        assert!(crate::capture::take_capture_failure().is_none());
    }

    /// Issue #21 项1: the active-window capture success path must advance the
    /// visibility state to Previewing (`CaptureAccepted`); the failure /
    /// no-foreground path must not produce that accepted transition.
    #[test]
    fn active_window_outcome_accepts_only_on_success() {
        let mut accepted = VisState::new();
        let _ = accepted.plan(WinEvent::CaptureStart);
        let accepted_actions = plan_capture_outcome(&mut accepted, true);
        assert!(
            has_action(&accepted_actions, Action::Show(Role::Preview)),
            "accepted path must show the preview: {accepted_actions:?}"
        );
        assert!(
            has_action(&accepted_actions, Action::Foreground(Role::Preview)),
            "accepted path must foreground the preview: {accepted_actions:?}"
        );

        let mut failed = VisState::new();
        let _ = failed.plan(WinEvent::CaptureStart);
        let failed_actions = plan_capture_outcome(&mut failed, false);
        assert!(
            !has_action(&failed_actions, Action::Foreground(Role::Preview)),
            "cancel path must not foreground the preview: {failed_actions:?}"
        );
        assert!(
            !has_action(&failed_actions, Action::Show(Role::Preview)),
            "cancel path must not show the preview: {failed_actions:?}"
        );
    }

    fn has_action(actions: &[Action], action: Action) -> bool {
        actions.contains(&action)
    }

    /// Symptom-level guard (issue #16): an overlay start failure must be
    /// distinguishable from a user cancel. On the base build both returned
    /// `None` with no reason; after the patch the failure records a reason
    /// that `handle_capture_result` surfaces as an error message, while a
    /// cancel still reads `None`.
    #[test]
    fn failure_is_distinguishable_from_cancel() {
        // No recorded reason => the dispatch layer treats this as cancel.
        assert!(crate::capture::take_capture_failure().is_none());
        // A startup failure records a concrete reason.
        crate::capture::note_capture_failure("create overlay window failed");
        let reason = crate::capture::take_capture_failure();
        assert_eq!(reason.as_deref(), Some("create overlay window failed"));
        // Consumed: a later cancel must not inherit the stale reason.
        assert!(crate::capture::take_capture_failure().is_none());
    }
}
