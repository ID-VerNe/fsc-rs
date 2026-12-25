//! Win32 Modal Settings Dialog (WP-CAP-5).
//!
//! Allows viewing and editing:
//! - Capture options: delay seconds, include mouse cursor, auto-copy to
//!   clipboard, preview in editor, minimize at startup, start to tray.
//! - Output options: destination (`Editor`, `Clipboard`, `File`, `Auto Save`,
//!   `Printer`, `Draw`), auto-save directory, filename template, output format.
//! - General UI options: language (`System`, `English`, `中文`) and icon size
//!   tier (`Small`, `Medium`, `Large`, `XL`).
//! - Hotkeys: all 15 hotkey slots (Alt/Ctrl/Shift/Win modifiers + virtual key).
//!
//! Entry point: `pub fn show(settings: &mut ProgramSettings) -> bool`.
//! Returns `true` if the user clicked OK (having mutated `settings`), or
//! `false` on Cancel / close.

use std::cell::UnsafeCell;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HFONT, PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, PostMessageW, RegisterClassExW, SendMessageW,
    SetForegroundWindow, SetWindowTextW, ShowWindow, TranslateMessage, SW_HIDE, SW_SHOW, WM_CLOSE,
    WM_COMMAND, WM_DESTROY, WM_KEYDOWN, WM_NULL, WM_PAINT, WM_SETFONT, WNDCLASSEXW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

use crate::config::{IconSize, ProgramSettings};

// Standard Win32 control style & message constants.
const BS_PUSHBUTTON: u32 = 0x0000_0000;
const BS_DEFPUSHBUTTON: u32 = 0x0000_0001;
const BS_AUTOCHECKBOX: u32 = 0x0000_0003;
const CBS_DROPDOWNLIST: u32 = 0x0000_0003;
const ES_AUTOHSCROLL: u32 = 0x0000_0080;
const ES_NUMBER: u32 = 0x0000_2000;
const LBS_NOTIFY: u32 = 0x0000_0001;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_CHECKED: usize = 1;
const BST_UNCHECKED: usize = 0;
const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETCURSEL: u32 = 0x014E;
const LB_ADDSTRING: u32 = 0x0180;
const LB_DELETESTRING: u32 = 0x0182;
const LB_INSERTSTRING: u32 = 0x0181;
const LB_SETCURSEL: u32 = 0x0186;
const LB_GETCURSEL: u32 = 0x0188;
const LBN_SELCHANGE: u16 = 1;

// Control IDs
const ID_TAB_CAPTURE: usize = 1001;
const ID_TAB_OUTPUT: usize = 1002;
const ID_TAB_GENERAL: usize = 1003;
const ID_TAB_HOTKEYS: usize = 1004;
const ID_OK: usize = 1010;
const ID_CANCEL: usize = 1011;

const ID_HK_LIST: usize = 2001;
const ID_HK_APPLY: usize = 2002;
const ID_HK_CLEAR: usize = 2003;

/// Destination codes matching `fsc.db` `CaptureDestination` (spec 04 §4.1).
pub const DESTINATIONS: &[(i8, &str)] = &[
    (0, "To Editor"),
    (1, "To Clipboard"),
    (2, "To File (Save As)"),
    (3, "To File (Auto Save)"),
    (4, "To Printer"),
    (9, "To Draw"),
];

/// Output image formats matching `AutoOutputFormat` in `fsc.db`
/// (`0=BMP, 1=GIF, 2=JPEG, 4=PNG, 5=TIFF`, see `shell::auto_save_extension`).
pub const FORMATS: &[(i8, &str)] = &[(4, "PNG"), (2, "JPEG"), (0, "BMP"), (1, "GIF"), (5, "TIFF")];

/// Languages matching `LanguageNo` (`0=System`, `1=English`, `2=中文`).
pub const LANGUAGES: &[(i8, &str)] = &[
    (0, "System Default"),
    (1, "English"),
    (2, "中文 (Simplified)"),
];

/// Names of the 15 hotkey slots (spec 04 §1.4).
pub const HOTKEY_SLOT_NAMES: [&str; 15] = [
    "1. Active Window",
    "2. Window / Object",
    "3. Rectangular Region",
    "4. Freehand Region",
    "5. Full Screen",
    "6. Scrolling Window",
    "7. Screen Magnifier",
    "8. Screen Color Picker",
    "9. Screen Ruler",
    "10. Fixed-Size Region",
    "11. Repeat Last Capture",
    "12. Paste from Clipboard",
    "13. Screen Crosshair",
    "14. Settings",
    "15. Screen Focus",
];

/// Selectable virtual keys in the hotkey editor dropdown.
pub const VK_CHOICES: &[(u8, &str)] = &[
    (0x00, "(None)"),
    (0x2C, "PrintScreen"),
    (0x41, "A"),
    (0x42, "B"),
    (0x43, "C"),
    (0x44, "D"),
    (0x45, "E"),
    (0x46, "F"),
    (0x47, "G"),
    (0x48, "H"),
    (0x49, "I"),
    (0x4A, "J"),
    (0x4B, "K"),
    (0x4C, "L"),
    (0x4D, "M"),
    (0x4E, "N"),
    (0x4F, "O"),
    (0x50, "P"),
    (0x51, "Q"),
    (0x52, "R"),
    (0x53, "S"),
    (0x54, "T"),
    (0x55, "U"),
    (0x56, "V"),
    (0x57, "W"),
    (0x58, "X"),
    (0x59, "Y"),
    (0x5A, "Z"),
    (0x30, "0"),
    (0x31, "1"),
    (0x32, "2"),
    (0x33, "3"),
    (0x34, "4"),
    (0x35, "5"),
    (0x36, "6"),
    (0x37, "7"),
    (0x38, "8"),
    (0x39, "9"),
    (0x70, "F1"),
    (0x71, "F2"),
    (0x72, "F3"),
    (0x73, "F4"),
    (0x74, "F5"),
    (0x75, "F6"),
    (0x76, "F7"),
    (0x77, "F8"),
    (0x78, "F9"),
    (0x79, "F10"),
    (0x7A, "F11"),
    (0x7B, "F12"),
    (0x2D, "Insert"),
    (0x2E, "Delete"),
    (0x24, "Home"),
    (0x23, "End"),
    (0x21, "PageUp"),
    (0x22, "PageDown"),
];

/// Pure, Win32-independent state model for the Settings Dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsDialogState {
    pub delay_seconds: i8,
    pub include_cursor: bool,
    pub auto_copy_to_clipboard: bool,
    pub preview_in_editor: bool,
    pub minimize_at_start_up: bool,
    pub start_to_tray: bool,
    pub destination: i8,
    pub auto_save_dir: String,
    pub filename_template: String,
    pub output_format: i8,
    pub language_no: i8,
    pub icon_size: IconSize,
    /// `(ctrl_mask, vk_code)` for hotkey slots 1..=15.
    /// `ctrl_mask` bits: 1=Alt, 2=Ctrl, 4=Shift, 8=Win.
    pub hotkeys: [(u8, u8); 15],
}

impl SettingsDialogState {
    pub fn from_settings(s: &ProgramSettings) -> Self {
        let mut hotkeys = [(0u8, 0u8); 15];
        for i in 0..15 {
            hotkeys[i] = read_hotkey_slot(s, i + 1);
        }
        let lang = match s.language_no {
            Some(1) => 1,
            Some(2 | 3) => 2,
            _ => 0,
        };
        let fmt = s
            .auto_output_format
            .filter(|v| FORMATS.iter().any(|&(code, _)| code == *v))
            .or_else(|| {
                s.new_image_save_format.as_deref().map(|name| {
                    match name
                        .trim()
                        .trim_start_matches('.')
                        .to_ascii_uppercase()
                        .as_str()
                    {
                        "BMP" => 0,
                        "GIF" => 1,
                        "JPG" | "JPEG" => 2,
                        "TIF" | "TIFF" => 5,
                        _ => 4,
                    }
                })
            })
            .unwrap_or(4);

        Self {
            delay_seconds: s.delay_before_capture.unwrap_or(0).clamp(0, 30),
            include_cursor: s.display_mouse_cursor.unwrap_or(false),
            auto_copy_to_clipboard: s.auto_copy_to_clipboard.unwrap_or(false),
            preview_in_editor: s.preview_in_editor.unwrap_or(true),
            minimize_at_start_up: s.minimize_at_start_up.unwrap_or(false),
            start_to_tray: s.start_to_tray.unwrap_or(false),
            destination: s.capture_destination.unwrap_or(0),
            auto_save_dir: s.last_save_as_path_w.clone().unwrap_or_default(),
            filename_template: s
                .filename_template_w
                .clone()
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "$Y-$M-$D_$H$N$S".to_string()),
            output_format: fmt,
            language_no: lang,
            icon_size: s.icon_size(),
            hotkeys,
        }
    }

    pub fn apply_to(&self, s: &mut ProgramSettings) {
        s.delay_before_capture = Some(self.delay_seconds.clamp(0, 30));
        s.display_mouse_cursor = Some(self.include_cursor);
        s.auto_copy_to_clipboard = Some(self.auto_copy_to_clipboard);
        s.preview_in_editor = Some(self.preview_in_editor);
        s.minimize_at_start_up = Some(self.minimize_at_start_up);
        s.start_to_tray = Some(self.start_to_tray);
        s.capture_destination = Some(self.destination);
        s.last_save_as_path_w = Some(self.auto_save_dir.clone());
        s.filename_template_w = Some(self.filename_template.clone());
        let fmt_code = if FORMATS.iter().any(|&(code, _)| code == self.output_format) {
            self.output_format
        } else {
            4
        };
        s.auto_output_format = Some(fmt_code);
        s.new_image_save_format = Some(format_name(fmt_code).to_string());
        s.language_no = Some(self.language_no);
        s.icon_size = Some(self.icon_size.as_i8());
        for i in 0..15 {
            write_hotkey_slot(s, i + 1, self.hotkeys[i].0, self.hotkeys[i].1);
        }
    }
}

pub fn destination_index(dest: i8) -> usize {
    DESTINATIONS
        .iter()
        .position(|&(code, _)| code == dest)
        .unwrap_or(0)
}

pub fn destination_from_index(idx: usize) -> i8 {
    DESTINATIONS.get(idx).map(|&(code, _)| code).unwrap_or(0)
}

pub fn format_index(fmt: i8) -> usize {
    FORMATS
        .iter()
        .position(|&(code, _)| code == fmt)
        .unwrap_or(0)
}

pub fn format_from_index(idx: usize) -> i8 {
    FORMATS.get(idx).map(|&(code, _)| code).unwrap_or(4)
}

pub fn format_name(fmt: i8) -> &'static str {
    FORMATS
        .iter()
        .find(|&&(code, _)| code == fmt)
        .map(|&(_, name)| name)
        .unwrap_or("PNG")
}

pub fn language_index(lang_no: i8) -> usize {
    LANGUAGES
        .iter()
        .position(|&(code, _)| code == lang_no)
        .unwrap_or(0)
}

pub fn language_from_index(idx: usize) -> i8 {
    LANGUAGES.get(idx).map(|&(code, _)| code).unwrap_or(0)
}

pub fn vk_label(vk: u8) -> String {
    if let Some(&(_, name)) = VK_CHOICES.iter().find(|&&(code, _)| code == vk) {
        return name.to_string();
    }
    if vk == 0 {
        "(None)".to_string()
    } else {
        format!("VK_0x{:02X}", vk)
    }
}

pub fn format_hotkey(ctrl_mask: u8, vk: u8) -> String {
    if vk == 0 {
        return "(None)".to_string();
    }
    let mut parts = Vec::new();
    if ctrl_mask & 2 != 0 {
        parts.push("Ctrl".to_string());
    }
    if ctrl_mask & 1 != 0 {
        parts.push("Alt".to_string());
    }
    if ctrl_mask & 4 != 0 {
        parts.push("Shift".to_string());
    }
    if ctrl_mask & 8 != 0 {
        parts.push("Win".to_string());
    }
    parts.push(vk_label(vk));
    parts.join("+")
}

fn read_hotkey_slot(s: &ProgramSettings, slot: usize) -> (u8, u8) {
    let (c, k) = match slot {
        1 => (s.hotkey_ctrl1, s.hotkey_code1),
        2 => (s.hotkey_ctrl2, s.hotkey_code2),
        3 => (s.hotkey_ctrl3, s.hotkey_code3),
        4 => (s.hotkey_ctrl4, s.hotkey_code4),
        5 => (s.hotkey_ctrl5, s.hotkey_code5),
        6 => (s.hotkey_ctrl6, s.hotkey_code6),
        7 => (s.hotkey_ctrl7, s.hotkey_code7),
        8 => (s.hotkey_ctrl8, s.hotkey_code8),
        9 => (s.hotkey_ctrl9, s.hotkey_code9),
        10 => (s.hotkey_ctrl10, s.hotkey_code10),
        11 => (s.hotkey_ctrl11, s.hotkey_code11),
        12 => (s.hotkey_ctrl12, s.hotkey_code12),
        13 => (s.hotkey_ctrl13, s.hotkey_code13),
        14 => (s.hotkey_ctrl14, s.hotkey_code14),
        15 => (s.hotkey_ctrl15, s.hotkey_code15),
        _ => (None, None),
    };
    (c.unwrap_or(0) as u8, k.unwrap_or(0) as u8)
}

fn write_hotkey_slot(s: &mut ProgramSettings, slot: usize, ctrl: u8, vk: u8) {
    let c = Some(ctrl as i8);
    let k = Some(vk as i8);
    match slot {
        1 => {
            s.hotkey_ctrl1 = c;
            s.hotkey_code1 = k;
        }
        2 => {
            s.hotkey_ctrl2 = c;
            s.hotkey_code2 = k;
        }
        3 => {
            s.hotkey_ctrl3 = c;
            s.hotkey_code3 = k;
        }
        4 => {
            s.hotkey_ctrl4 = c;
            s.hotkey_code4 = k;
        }
        5 => {
            s.hotkey_ctrl5 = c;
            s.hotkey_code5 = k;
        }
        6 => {
            s.hotkey_ctrl6 = c;
            s.hotkey_code6 = k;
        }
        7 => {
            s.hotkey_ctrl7 = c;
            s.hotkey_code7 = k;
        }
        8 => {
            s.hotkey_ctrl8 = c;
            s.hotkey_code8 = k;
        }
        9 => {
            s.hotkey_ctrl9 = c;
            s.hotkey_code9 = k;
        }
        10 => {
            s.hotkey_ctrl10 = c;
            s.hotkey_code10 = k;
        }
        11 => {
            s.hotkey_ctrl11 = c;
            s.hotkey_code11 = k;
        }
        12 => {
            s.hotkey_ctrl12 = c;
            s.hotkey_code12 = k;
        }
        13 => {
            s.hotkey_ctrl13 = c;
            s.hotkey_code13 = k;
        }
        14 => {
            s.hotkey_ctrl14 = c;
            s.hotkey_code14 = k;
        }
        15 => {
            s.hotkey_ctrl15 = c;
            s.hotkey_code15 = k;
        }
        _ => {}
    }
}

// --- Win32 modal dialog runtime ---

struct DialogRuntime {
    hwnd: HWND,
    state: SettingsDialogState,
    active_tab: usize,
    tab_pages: [Vec<HWND>; 4],
    // Tab 0 (Capture) controls
    edit_delay: HWND,
    chk_cursor: HWND,
    chk_autocopy: HWND,
    chk_preview: HWND,
    chk_minimize: HWND,
    chk_tray: HWND,
    // Tab 1 (Output) controls
    cmb_dest: HWND,
    edit_dir: HWND,
    edit_template: HWND,
    cmb_format: HWND,
    // Tab 2 (General) controls
    cmb_lang: HWND,
    cmb_icon: HWND,
    // Tab 3 (Hotkeys) controls
    lb_hotkeys: HWND,
    chk_hk_ctrl: HWND,
    chk_hk_alt: HWND,
    chk_hk_shift: HWND,
    chk_hk_win: HWND,
    cmb_hk_key: HWND,
    accepted: bool,
    done: bool,
}

thread_local! {
    static DLG: UnsafeCell<Option<Box<DialogRuntime>>> = const { UnsafeCell::new(None) };
}

fn with_dlg<R>(f: impl FnOnce(&mut DialogRuntime) -> R) -> Option<R> {
    DLG.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.as_mut().map(|d| f(d))
    })
}

unsafe fn create_ctrl(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    font: HFONT,
) -> HWND {
    let wclass = crate::i18n::wide_nul(class);
    let wtext = crate::i18n::wide_nul(text);
    let hinstance = GetModuleHandleA(ptr::null());
    let hwnd = CreateWindowExW(
        0,
        wclass.as_ptr(),
        wtext.as_ptr(),
        WS_CHILD | style,
        x,
        y,
        w,
        h,
        parent,
        id as _,
        hinstance,
        ptr::null(),
    );
    if !hwnd.is_null() && !font.is_null() {
        SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
    }
    hwnd
}

unsafe fn set_checked(hwnd: HWND, checked: bool) {
    SendMessageW(
        hwnd,
        BM_SETCHECK,
        if checked { BST_CHECKED } else { BST_UNCHECKED },
        0,
    );
}

unsafe fn is_checked(hwnd: HWND) -> bool {
    SendMessageW(hwnd, BM_GETCHECK, 0, 0) as usize == BST_CHECKED
}

unsafe fn get_window_string(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..copied.max(0) as usize])
}

unsafe fn add_combo_items(hwnd: HWND, items: &[&str], selected: usize) {
    for &item in items {
        let w = crate::i18n::wide_nul(item);
        SendMessageW(hwnd, CB_ADDSTRING, 0, w.as_ptr() as LPARAM);
    }
    SendMessageW(hwnd, CB_SETCURSEL, selected, 0);
}

/// Open the modal Settings dialog. Returns `true` if the user clicked OK
/// (mutating `settings`), or `false` on Cancel / close.
pub fn show(settings: &mut ProgramSettings) -> bool {
    let dpi = crate::capture::tips::screen_dpi();
    let s = |v: i32| crate::capture::tips::scale(v, dpi);
    let win_w = s(540);
    let win_h = s(420);

    let mut cur = POINT { x: 200, y: 200 };
    unsafe {
        GetCursorPos(&mut cur);
    }
    let mon = unsafe { crate::capture::tips::monitor_at(cur.x, cur.y) };
    let wx = mon.left + ((mon.right - mon.left - win_w) / 2).max(0);
    let wy = mon.top + ((mon.bottom - mon.top - win_h) / 2).max(0);

    let class_name = crate::i18n::wide_nul("FSCaptureSettingsDialog");
    let hinstance = unsafe { GetModuleHandleA(ptr::null()) };
    let wc = WNDCLASSEXW {
        cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: ptr::null_mut(),
        hCursor: ptr::null_mut(),
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: ptr::null_mut(),
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let title = crate::i18n::wide_nul(crate::i18n::t("cmd.settings"));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            wx,
            wy,
            win_w,
            win_h,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        eprintln!("[settings_dialog] CreateWindowExW failed");
        return false;
    }

    let font = unsafe { crate::win32_gdi::create_dpi_font(dpi, 13, 400, b"Segoe UI\0") };
    let init = SettingsDialogState::from_settings(settings);

    // Build all child controls.
    let mut tab_pages: [Vec<HWND>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let (
        edit_delay,
        chk_cursor,
        chk_autocopy,
        chk_preview,
        chk_minimize,
        chk_tray,
        cmb_dest,
        edit_dir,
        edit_template,
        cmb_format,
        cmb_lang,
        cmb_icon,
        lb_hotkeys,
        chk_hk_ctrl,
        chk_hk_alt,
        chk_hk_shift,
        chk_hk_win,
        cmb_hk_key,
    ) = unsafe {
        // Top tab bar buttons
        let tab_labels = ["Capture", "Output", "General", "Hotkeys"];
        let tab_ids = [
            ID_TAB_CAPTURE,
            ID_TAB_OUTPUT,
            ID_TAB_GENERAL,
            ID_TAB_HOTKEYS,
        ];
        for i in 0..4 {
            create_ctrl(
                hwnd,
                "BUTTON",
                tab_labels[i],
                WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
                s(14 + i as i32 * 124),
                s(12),
                s(118),
                s(28),
                tab_ids[i],
                font,
            );
        }

        // --- Tab 0: Capture ---
        let lbl_delay = create_ctrl(
            hwnd,
            "STATIC",
            "Delay before capture (0-30 sec):",
            0,
            s(20),
            s(62),
            s(210),
            s(22),
            0,
            font,
        );
        let edit_delay = create_ctrl(
            hwnd,
            "EDIT",
            &init.delay_seconds.to_string(),
            WS_BORDER | WS_TABSTOP | ES_NUMBER,
            s(235),
            s(58),
            s(70),
            s(24),
            0,
            font,
        );
        let chk_cursor = create_ctrl(
            hwnd,
            "BUTTON",
            "Include mouse cursor in capture",
            WS_TABSTOP | BS_AUTOCHECKBOX,
            s(20),
            s(96),
            s(360),
            s(24),
            0,
            font,
        );
        set_checked(chk_cursor, init.include_cursor);
        let chk_autocopy = create_ctrl(
            hwnd,
            "BUTTON",
            "Auto-copy capture to clipboard",
            WS_TABSTOP | BS_AUTOCHECKBOX,
            s(20),
            s(128),
            s(360),
            s(24),
            0,
            font,
        );
        set_checked(chk_autocopy, init.auto_copy_to_clipboard);
        let chk_preview = create_ctrl(
            hwnd,
            "BUTTON",
            "Preview in editor",
            WS_TABSTOP | BS_AUTOCHECKBOX,
            s(20),
            s(160),
            s(360),
            s(24),
            0,
            font,
        );
        set_checked(chk_preview, init.preview_in_editor);
        let chk_minimize = create_ctrl(
            hwnd,
            "BUTTON",
            "Minimize at startup",
            WS_TABSTOP | BS_AUTOCHECKBOX,
            s(20),
            s(192),
            s(360),
            s(24),
            0,
            font,
        );
        set_checked(chk_minimize, init.minimize_at_start_up);
        let chk_tray = create_ctrl(
            hwnd,
            "BUTTON",
            "Start to system tray",
            WS_TABSTOP | BS_AUTOCHECKBOX,
            s(20),
            s(224),
            s(360),
            s(24),
            0,
            font,
        );
        set_checked(chk_tray, init.start_to_tray);
        tab_pages[0].extend([
            lbl_delay,
            edit_delay,
            chk_cursor,
            chk_autocopy,
            chk_preview,
            chk_minimize,
            chk_tray,
        ]);

        // --- Tab 1: Output ---
        let lbl_dest = create_ctrl(
            hwnd,
            "STATIC",
            "Output destination:",
            0,
            s(20),
            s(62),
            s(140),
            s(22),
            0,
            font,
        );
        let cmb_dest = create_ctrl(
            hwnd,
            "COMBOBOX",
            "",
            WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
            s(170),
            s(58),
            s(240),
            s(180),
            0,
            font,
        );
        let dest_labels: Vec<&str> = DESTINATIONS.iter().map(|&(_, l)| l).collect();
        add_combo_items(cmb_dest, &dest_labels, destination_index(init.destination));

        let lbl_dir = create_ctrl(
            hwnd,
            "STATIC",
            "Auto-save directory:",
            0,
            s(20),
            s(104),
            s(140),
            s(22),
            0,
            font,
        );
        let edit_dir = create_ctrl(
            hwnd,
            "EDIT",
            &init.auto_save_dir,
            WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL,
            s(170),
            s(100),
            s(330),
            s(24),
            0,
            font,
        );

        let lbl_tpl = create_ctrl(
            hwnd,
            "STATIC",
            "Filename template:",
            0,
            s(20),
            s(146),
            s(140),
            s(22),
            0,
            font,
        );
        let edit_template = create_ctrl(
            hwnd,
            "EDIT",
            &init.filename_template,
            WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL,
            s(170),
            s(142),
            s(330),
            s(24),
            0,
            font,
        );

        let lbl_fmt = create_ctrl(
            hwnd,
            "STATIC",
            "Output format:",
            0,
            s(20),
            s(188),
            s(140),
            s(22),
            0,
            font,
        );
        let cmb_format = create_ctrl(
            hwnd,
            "COMBOBOX",
            "",
            WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
            s(170),
            s(184),
            s(160),
            s(160),
            0,
            font,
        );
        let fmt_labels: Vec<&str> = FORMATS.iter().map(|&(_, l)| l).collect();
        add_combo_items(cmb_format, &fmt_labels, format_index(init.output_format));

        tab_pages[1].extend([
            lbl_dest,
            cmb_dest,
            lbl_dir,
            edit_dir,
            lbl_tpl,
            edit_template,
            lbl_fmt,
            cmb_format,
        ]);

        // --- Tab 2: General ---
        let lbl_lang = create_ctrl(
            hwnd,
            "STATIC",
            "UI Language:",
            0,
            s(20),
            s(62),
            s(140),
            s(22),
            0,
            font,
        );
        let cmb_lang = create_ctrl(
            hwnd,
            "COMBOBOX",
            "",
            WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
            s(170),
            s(58),
            s(200),
            s(140),
            0,
            font,
        );
        let lang_labels: Vec<&str> = LANGUAGES.iter().map(|&(_, l)| l).collect();
        add_combo_items(cmb_lang, &lang_labels, language_index(init.language_no));

        let lbl_icon = create_ctrl(
            hwnd,
            "STATIC",
            "Toolbar icon size:",
            0,
            s(20),
            s(104),
            s(140),
            s(22),
            0,
            font,
        );
        let cmb_icon = create_ctrl(
            hwnd,
            "COMBOBOX",
            "",
            WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
            s(170),
            s(100),
            s(200),
            s(140),
            0,
            font,
        );
        add_combo_items(
            cmb_icon,
            &["Small (16px)", "Medium (20px)", "Large (24px)", "XL (32px)"],
            init.icon_size.as_i8() as usize,
        );
        tab_pages[2].extend([lbl_lang, cmb_lang, lbl_icon, cmb_icon]);

        // --- Tab 3: Hotkeys ---
        let lb_hotkeys = create_ctrl(
            hwnd,
            "LISTBOX",
            "",
            WS_BORDER | WS_VSCROLL | WS_TABSTOP | LBS_NOTIFY,
            s(20),
            s(56),
            s(480),
            s(190),
            ID_HK_LIST,
            font,
        );
        for i in 0..15 {
            let line = format!(
                "{}  ->  {}",
                HOTKEY_SLOT_NAMES[i],
                format_hotkey(init.hotkeys[i].0, init.hotkeys[i].1)
            );
            let w = crate::i18n::wide_nul(&line);
            SendMessageW(lb_hotkeys, LB_ADDSTRING, 0, w.as_ptr() as LPARAM);
        }
        SendMessageW(lb_hotkeys, LB_SETCURSEL, 0, 0);

        let chk_hk_ctrl = create_ctrl(
            hwnd,
            "BUTTON",
            "Ctrl",
            WS_TABSTOP | BS_AUTOCHECKBOX,
            s(20),
            s(258),
            s(60),
            s(24),
            0,
            font,
        );
        let chk_hk_alt = create_ctrl(
            hwnd,
            "BUTTON",
            "Alt",
            WS_TABSTOP | BS_AUTOCHECKBOX,
            s(85),
            s(258),
            s(55),
            s(24),
            0,
            font,
        );
        let chk_hk_shift = create_ctrl(
            hwnd,
            "BUTTON",
            "Shift",
            WS_TABSTOP | BS_AUTOCHECKBOX,
            s(145),
            s(258),
            s(65),
            s(24),
            0,
            font,
        );
        let chk_hk_win = create_ctrl(
            hwnd,
            "BUTTON",
            "Win",
            WS_TABSTOP | BS_AUTOCHECKBOX,
            s(215),
            s(258),
            s(55),
            s(24),
            0,
            font,
        );
        let cmb_hk_key = create_ctrl(
            hwnd,
            "COMBOBOX",
            "",
            WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
            s(275),
            s(256),
            s(120),
            s(220),
            0,
            font,
        );
        let vk_labels: Vec<&str> = VK_CHOICES.iter().map(|&(_, l)| l).collect();
        add_combo_items(cmb_hk_key, &vk_labels, 0);
        let btn_hk_apply = create_ctrl(
            hwnd,
            "BUTTON",
            "Set",
            WS_TABSTOP | BS_PUSHBUTTON,
            s(402),
            s(256),
            s(46),
            s(24),
            ID_HK_APPLY,
            font,
        );
        let btn_hk_clear = create_ctrl(
            hwnd,
            "BUTTON",
            "Clear",
            WS_TABSTOP | BS_PUSHBUTTON,
            s(452),
            s(256),
            s(48),
            s(24),
            ID_HK_CLEAR,
            font,
        );
        tab_pages[3].extend([
            lb_hotkeys,
            chk_hk_ctrl,
            chk_hk_alt,
            chk_hk_shift,
            chk_hk_win,
            cmb_hk_key,
            btn_hk_apply,
            btn_hk_clear,
        ]);

        // Bottom OK / Cancel buttons (always visible)
        create_ctrl(
            hwnd,
            "BUTTON",
            "OK",
            WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON,
            s(320),
            s(340),
            s(85),
            s(28),
            ID_OK,
            font,
        );
        create_ctrl(
            hwnd,
            "BUTTON",
            "Cancel",
            WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
            s(415),
            s(340),
            s(85),
            s(28),
            ID_CANCEL,
            font,
        );

        (
            edit_delay,
            chk_cursor,
            chk_autocopy,
            chk_preview,
            chk_minimize,
            chk_tray,
            cmb_dest,
            edit_dir,
            edit_template,
            cmb_format,
            cmb_lang,
            cmb_icon,
            lb_hotkeys,
            chk_hk_ctrl,
            chk_hk_alt,
            chk_hk_shift,
            chk_hk_win,
            cmb_hk_key,
        )
    };

    let mut rt = Box::new(DialogRuntime {
        hwnd,
        state: init,
        active_tab: 0,
        tab_pages,
        edit_delay,
        chk_cursor,
        chk_autocopy,
        chk_preview,
        chk_minimize,
        chk_tray,
        cmb_dest,
        edit_dir,
        edit_template,
        cmb_format,
        cmb_lang,
        cmb_icon,
        lb_hotkeys,
        chk_hk_ctrl,
        chk_hk_alt,
        chk_hk_shift,
        chk_hk_win,
        cmb_hk_key,
        accepted: false,
        done: false,
    });
    sync_hotkey_editor_from_selection(&rt);
    switch_tab(&mut rt, 0);

    DLG.with(|cell| unsafe { *cell.get() = Some(rt) });

    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }

    let mut msg = unsafe { mem::zeroed() };
    loop {
        if with_dlg(|d| d.done).unwrap_or(true) {
            break;
        }
        let r = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if with_dlg(|d| d.done).unwrap_or(true) {
            break;
        }
    }

    let result = DLG.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.take()
    });

    unsafe {
        DestroyWindow(hwnd);
        if !font.is_null() {
            DeleteObject(font as _);
        }
    }

    if let Some(rt) = result {
        if rt.accepted {
            rt.state.apply_to(settings);
            return true;
        }
    }
    false
}

fn switch_tab(d: &mut DialogRuntime, tab: usize) {
    d.active_tab = tab.min(3);
    unsafe {
        for (idx, ctrls) in d.tab_pages.iter().enumerate() {
            let cmd = if idx == d.active_tab {
                SW_SHOW
            } else {
                SW_HIDE
            };
            for &h in ctrls {
                ShowWindow(h, cmd);
            }
        }
    }
}

fn sync_hotkey_editor_from_selection(d: &DialogRuntime) {
    unsafe {
        let sel = SendMessageW(d.lb_hotkeys, LB_GETCURSEL, 0, 0);
        if !(0..15).contains(&sel) {
            return;
        }
        let (ctrl, vk) = d.state.hotkeys[sel as usize];
        set_checked(d.chk_hk_alt, ctrl & 1 != 0);
        set_checked(d.chk_hk_ctrl, ctrl & 2 != 0);
        set_checked(d.chk_hk_shift, ctrl & 4 != 0);
        set_checked(d.chk_hk_win, ctrl & 8 != 0);
        let key_idx = VK_CHOICES
            .iter()
            .position(|&(code, _)| code == vk)
            .unwrap_or(0);
        SendMessageW(d.cmb_hk_key, CB_SETCURSEL, key_idx, 0);
    }
}

fn apply_hotkey_slot_edit(d: &mut DialogRuntime, clear: bool) {
    unsafe {
        let sel = SendMessageW(d.lb_hotkeys, LB_GETCURSEL, 0, 0);
        if !(0..15).contains(&sel) {
            return;
        }
        let idx = sel as usize;
        if clear {
            d.state.hotkeys[idx] = (0, 0);
            sync_hotkey_editor_from_selection(d);
        } else {
            let mut mask = 0u8;
            if is_checked(d.chk_hk_alt) {
                mask |= 1;
            }
            if is_checked(d.chk_hk_ctrl) {
                mask |= 2;
            }
            if is_checked(d.chk_hk_shift) {
                mask |= 4;
            }
            if is_checked(d.chk_hk_win) {
                mask |= 8;
            }
            let key_sel = SendMessageW(d.cmb_hk_key, CB_GETCURSEL, 0, 0);
            let vk = VK_CHOICES
                .get(key_sel.max(0) as usize)
                .map(|&(code, _)| code)
                .unwrap_or(0);
            d.state.hotkeys[idx] = if vk == 0 { (0, 0) } else { (mask, vk) };
        }
        let line = format!(
            "{}  ->  {}",
            HOTKEY_SLOT_NAMES[idx],
            format_hotkey(d.state.hotkeys[idx].0, d.state.hotkeys[idx].1)
        );
        let w = crate::i18n::wide_nul(&line);
        SendMessageW(d.lb_hotkeys, LB_DELETESTRING, idx, 0);
        SendMessageW(d.lb_hotkeys, LB_INSERTSTRING, idx, w.as_ptr() as LPARAM);
        SendMessageW(d.lb_hotkeys, LB_SETCURSEL, idx, 0);
    }
}

fn read_controls_into_state(d: &mut DialogRuntime) {
    unsafe {
        let delay_str = get_window_string(d.edit_delay);
        d.state.delay_seconds = delay_str.trim().parse::<i8>().unwrap_or(0).clamp(0, 30);
        d.state.include_cursor = is_checked(d.chk_cursor);
        d.state.auto_copy_to_clipboard = is_checked(d.chk_autocopy);
        d.state.preview_in_editor = is_checked(d.chk_preview);
        d.state.minimize_at_start_up = is_checked(d.chk_minimize);
        d.state.start_to_tray = is_checked(d.chk_tray);

        let dest_idx = SendMessageW(d.cmb_dest, CB_GETCURSEL, 0, 0).max(0) as usize;
        d.state.destination = destination_from_index(dest_idx);
        d.state.auto_save_dir = get_window_string(d.edit_dir).trim().to_string();
        let tpl = get_window_string(d.edit_template).trim().to_string();
        if !tpl.is_empty() {
            d.state.filename_template = tpl;
        }
        let fmt_idx = SendMessageW(d.cmb_format, CB_GETCURSEL, 0, 0).max(0) as usize;
        d.state.output_format = format_from_index(fmt_idx);

        let lang_idx = SendMessageW(d.cmb_lang, CB_GETCURSEL, 0, 0).max(0) as usize;
        d.state.language_no = language_from_index(lang_idx);
        let icon_idx = SendMessageW(d.cmb_icon, CB_GETCURSEL, 0, 0).clamp(0, 3) as i8;
        d.state.icon_size = IconSize::from_i8(icon_idx).unwrap_or_default();
        let _ = SetWindowTextW(
            d.edit_delay,
            crate::i18n::wide_nul(&d.state.delay_seconds.to_string()).as_ptr(),
        );
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                let bg = CreateSolidBrush(0x00F0F0F0);
                if !bg.is_null() {
                    FillRect(hdc, &ps.rcPaint, bg);
                    DeleteObject(bg as _);
                }
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_COMMAND => {
            let id = wp & 0xFFFF;
            let notify = ((wp >> 16) & 0xFFFF) as u16;
            match id {
                ID_TAB_CAPTURE => {
                    with_dlg(|d| switch_tab(d, 0));
                }
                ID_TAB_OUTPUT => {
                    with_dlg(|d| switch_tab(d, 1));
                }
                ID_TAB_GENERAL => {
                    with_dlg(|d| switch_tab(d, 2));
                }
                ID_TAB_HOTKEYS => {
                    with_dlg(|d| switch_tab(d, 3));
                }
                ID_HK_LIST if notify == LBN_SELCHANGE => {
                    with_dlg(|d| sync_hotkey_editor_from_selection(d));
                }
                ID_HK_APPLY => {
                    with_dlg(|d| apply_hotkey_slot_edit(d, false));
                }
                ID_HK_CLEAR => {
                    with_dlg(|d| apply_hotkey_slot_edit(d, true));
                }
                ID_OK => {
                    with_dlg(|d| {
                        read_controls_into_state(d);
                        d.accepted = true;
                        d.done = true;
                        PostMessageW(d.hwnd, WM_NULL, 0, 0);
                    });
                }
                ID_CANCEL => {
                    with_dlg(|d| {
                        d.accepted = false;
                        d.done = true;
                        PostMessageW(d.hwnd, WM_NULL, 0, 0);
                    });
                }
                _ => {}
            }
            0
        }
        WM_KEYDOWN => {
            if wp as u16 == VK_ESCAPE {
                with_dlg(|d| {
                    d.accepted = false;
                    d.done = true;
                    PostMessageW(d.hwnd, WM_NULL, 0, 0);
                });
            }
            0
        }
        WM_CLOSE => {
            with_dlg(|d| {
                d.accepted = false;
                d.done = true;
                PostMessageW(d.hwnd, WM_NULL, 0, 0);
            });
            0
        }
        WM_DESTROY => {
            with_dlg(|d| d.done = true);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_dialog_state_round_trips_all_fields() {
        let mut s = ProgramSettings::default();
        s.delay_before_capture = Some(5);
        s.display_mouse_cursor = Some(true);
        s.auto_copy_to_clipboard = Some(true);
        s.preview_in_editor = Some(false);
        s.minimize_at_start_up = Some(true);
        s.start_to_tray = Some(true);
        s.capture_destination = Some(9); // Draw
        s.last_save_as_path_w = Some(r"C:\Shots".to_string());
        s.filename_template_w = Some("$Y-$M-$D_#####".to_string());
        s.auto_output_format = Some(2); // JPEG
        s.language_no = Some(2); // ZhCn
        s.icon_size = Some(IconSize::Large.as_i8());
        s.hotkey_ctrl3 = Some(1); // Alt
        s.hotkey_code3 = Some(0x41); // 'A'

        let mut st = SettingsDialogState::from_settings(&s);
        assert_eq!(st.delay_seconds, 5);
        assert!(st.include_cursor);
        assert!(st.auto_copy_to_clipboard);
        assert!(!st.preview_in_editor);
        assert!(st.minimize_at_start_up);
        assert!(st.start_to_tray);
        assert_eq!(st.destination, 9);
        assert_eq!(st.auto_save_dir, r"C:\Shots");
        assert_eq!(st.filename_template, "$Y-$M-$D_#####");
        assert_eq!(st.output_format, 2);
        assert_eq!(st.language_no, 2);
        assert_eq!(st.icon_size, IconSize::Large);
        assert_eq!(st.hotkeys[2], (1, 0x41));

        // Mutate and apply back to a fresh ProgramSettings.
        st.delay_seconds = 10;
        st.destination = 3; // AutoSave
        st.output_format = 4; // PNG
        st.language_no = 1; // English
        st.icon_size = IconSize::XL;
        st.hotkeys[4] = (2 | 4, 0x2C); // Ctrl+Shift+PrintScreen

        let mut out = ProgramSettings::default();
        st.apply_to(&mut out);
        assert_eq!(out.delay_before_capture, Some(10));
        assert_eq!(out.capture_destination, Some(3));
        assert_eq!(out.auto_output_format, Some(4));
        assert_eq!(out.new_image_save_format.as_deref(), Some("PNG"));
        assert_eq!(out.language_no, Some(1));
        assert_eq!(out.icon_size, Some(IconSize::XL.as_i8()));
        assert_eq!(out.hotkey_ctrl5, Some(6));
        assert_eq!(out.hotkey_code5, Some(0x2C));
    }

    #[test]
    fn hotkey_and_destination_formatters() {
        assert_eq!(format_hotkey(0, 0), "(None)");
        assert_eq!(format_hotkey(1, 0x41), "Alt+A");
        assert_eq!(format_hotkey(1 | 2 | 4, 0x2C), "Ctrl+Alt+Shift+PrintScreen");
        assert_eq!(destination_from_index(destination_index(9)), 9);
        assert_eq!(destination_from_index(destination_index(3)), 3);
        assert_eq!(format_name(2), "JPEG");
        for &(code, name) in FORMATS {
            assert_eq!(format_from_index(format_index(code)), code);
            let mut s = ProgramSettings::default();
            let mut st = SettingsDialogState::from_settings(&s);
            st.output_format = code;
            st.apply_to(&mut s);
            let expected_ext = match name {
                "PNG" => "png",
                "JPEG" => "jpg",
                "BMP" => "bmp",
                "GIF" => "gif",
                "TIFF" => "tif",
                _ => unreachable!(),
            };
            assert_eq!(crate::shell::auto_save_extension(&s), expected_ext);
        }
    }
}
