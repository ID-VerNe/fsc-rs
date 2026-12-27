use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::Graphics::Gdi::HFONT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetWindowTextLengthW, GetWindowTextW, SendMessageW, WM_SETFONT, WS_CHILD,
};

// Standard Win32 control style & message constants.
pub(super) const BS_PUSHBUTTON: u32 = 0x0000_0000;
pub(super) const BS_DEFPUSHBUTTON: u32 = 0x0000_0001;
pub(super) const BS_AUTOCHECKBOX: u32 = 0x0000_0003;
pub(super) const BS_GROUPBOX: u32 = 0x0000_0007;
pub(super) const CBS_DROPDOWNLIST: u32 = 0x0000_0003;
pub(super) const ES_AUTOHSCROLL: u32 = 0x0000_0080;
pub(super) const ES_NUMBER: u32 = 0x0000_2000;
pub(super) const LBS_NOTIFY: u32 = 0x0000_0001;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_CHECKED: usize = 1;
const BST_UNCHECKED: usize = 0;
const CB_ADDSTRING: u32 = 0x0143;
pub(super) const CB_GETCURSEL: u32 = 0x0147;
pub(super) const CB_SETCURSEL: u32 = 0x014E;
pub(super) const LB_ADDSTRING: u32 = 0x0180;
pub(super) const LB_DELETESTRING: u32 = 0x0182;
pub(super) const LB_INSERTSTRING: u32 = 0x0181;
pub(super) const LB_SETCURSEL: u32 = 0x0186;
pub(super) const LB_GETCURSEL: u32 = 0x0188;
pub(super) const LBN_SELCHANGE: u16 = 1;
pub(super) const BN_CLICKED: u16 = 0;
pub(super) const CBN_SELCHANGE: u16 = 1;

// Control IDs
pub(super) const ID_TAB_CTRL: usize = 1000;
pub(super) const ID_OK: usize = 1010;
pub(super) const ID_CANCEL: usize = 1011;
pub(super) const ID_ERROR_LABEL: usize = 1012;

pub(super) const ID_OUT_BROWSE: usize = 1020;

pub(super) const ID_HK_LIST: usize = 2001;
pub(super) const ID_HK_APPLY: usize = 2002;
pub(super) const ID_HK_CLEAR: usize = 2003;
pub(super) const ID_HK_CTRL: usize = 2004;
pub(super) const ID_HK_ALT: usize = 2005;
pub(super) const ID_HK_SHIFT: usize = 2006;
pub(super) const ID_HK_WIN: usize = 2007;
pub(super) const ID_HK_KEY: usize = 2008;
pub(super) const ID_HK_WARN_CONFLICT: usize = 2009;

/// Unscaled 96-DPI geometry for a child control so `WM_DPICHANGED` can
/// re-layout every control cleanly without rounding drift.
#[derive(Clone, Copy)]
pub(super) struct ControlLayout {
    pub(super) hwnd: HWND,
    pub(super) x96: i32,
    pub(super) y96: i32,
    pub(super) w96: i32,
    pub(super) h96: i32,
}

/// Scale a 96-DPI control rectangle `(x, y, w, h)` to `dpi`.
pub(super) fn scaled_control_rect(
    x96: i32,
    y96: i32,
    w96: i32,
    h96: i32,
    dpi: i32,
) -> (i32, i32, i32, i32) {
    let dpi = if dpi > 0 { dpi } else { 96 };
    (
        crate::capture::tips::scale(x96, dpi),
        crate::capture::tips::scale(y96, dpi),
        crate::capture::tips::scale(w96, dpi),
        crate::capture::tips::scale(h96, dpi),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn create_ctrl_tracked(
    parent: HWND,
    layouts: &mut Vec<ControlLayout>,
    class: &str,
    text: &str,
    style: u32,
    x96: i32,
    y96: i32,
    w96: i32,
    h96: i32,
    dpi: i32,
    id: usize,
    font: HFONT,
) -> HWND {
    let (x, y, w, h) = scaled_control_rect(x96, y96, w96, h96, dpi);
    let hwnd = create_ctrl(parent, class, text, style, (x, y, w, h), id, font);
    if !hwnd.is_null() {
        layouts.push(ControlLayout {
            hwnd,
            x96,
            y96,
            w96,
            h96,
        });
    }
    hwnd
}

pub(super) unsafe fn create_ctrl(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    (x, y, w, h): (i32, i32, i32, i32),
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

pub(super) unsafe fn set_checked(hwnd: HWND, checked: bool) {
    SendMessageW(
        hwnd,
        BM_SETCHECK,
        if checked { BST_CHECKED } else { BST_UNCHECKED },
        0,
    );
}

pub(super) unsafe fn is_checked(hwnd: HWND) -> bool {
    SendMessageW(hwnd, BM_GETCHECK, 0, 0) as usize == BST_CHECKED
}

pub(super) unsafe fn get_window_string(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..copied.max(0) as usize])
}

pub(super) unsafe fn add_combo_items(hwnd: HWND, items: &[&str], selected: usize) {
    for &item in items {
        let w = crate::i18n::wide_nul(item);
        SendMessageW(hwnd, CB_ADDSTRING, 0, w.as_ptr() as LPARAM);
    }
    SendMessageW(hwnd, CB_SETCURSEL, selected, 0);
}
