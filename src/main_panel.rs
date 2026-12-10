//! The floating capture panel (`TMainPanel` in the DFM).
//!
//! The original is a 309x192 borderless toolbar with a tray icon and twenty
//! capture commands. The prototype had only the tray icon and hotkeys, so a
//! user whose hotkeys conflict had no visible way to start a window,
//! scrolling or magnifier capture. This module adds the smallest honest
//! surface for the commands this build implements: a borderless panel with
//! six large buttons, always-on-top, draggable by its header.
//!
//! Commands are posted to the shell, which owns the capture dispatch and the
//! preview loop; the panel never calls capture code on its own thread.

use std::mem;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, FillRect, ReleaseDC, SetBkMode, SetTextColor, TextOutA,
    TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExA, DefWindowProcA, GetClientRect, GetWindowLongPtrA, LoadCursorA, PostMessageA,
    RegisterClassExA, SetWindowLongPtrA, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA,
    HTCLIENT, IDC_ARROW, SW_SHOW, WM_LBUTTONUP, WM_NCHITTEST, WM_PAINT, WNDCLASSEXA,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::shell::WM_USER_FSC_PANEL;

pub const PANEL_W: i32 = 309;
pub const PANEL_H: i32 = 192;
const HEADER_H: i32 = 30;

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

pub struct Item {
    pub label: &'static str,
    pub cmd: i32,
    pub enabled: bool,
}

/// The 23 top-level commands of `TMainPanel.TBXToolbar2`, in DFM order.
/// Commands whose backend is not in this build stay visible but disabled:
/// the panel must not invent a shorter toolbar than the original.
pub const ITEMS: &[Item] = &[
    Item { label: "Open", cmd: CMD_OPEN_FILE, enabled: false },
    Item { label: "Active", cmd: CMD_ACTIVE_WINDOW, enabled: true },
    Item { label: "Win", cmd: CMD_WINDOW_OBJECT, enabled: true },
    Item { label: "Rect", cmd: CMD_RECTANGLE, enabled: true },
    Item { label: "Free", cmd: CMD_FREEHAND, enabled: false },
    Item { label: "Full", cmd: CMD_FULL_SCREEN, enabled: true },
    Item { label: "Scroll", cmd: CMD_SCROLLING, enabled: true },
    Item { label: "Fixed", cmd: CMD_FIXED_REGION, enabled: false },
    Item { label: "Auto", cmd: CMD_INTERVAL, enabled: false },
    Item { label: "Rec", cmd: CMD_RECORDER, enabled: false },
    Item { label: "Focus", cmd: CMD_FOCUS, enabled: false },
    Item { label: "Magni", cmd: CMD_MAGNIFIER, enabled: true },
    Item { label: "Picker", cmd: CMD_PICKER, enabled: false },
    Item { label: "Cross", cmd: CMD_CROSSHAIR, enabled: false },
    Item { label: "Ruler", cmd: CMD_RULER, enabled: false },
    Item { label: "Rep", cmd: CMD_REPEAT, enabled: true },
    Item { label: "Scan", cmd: CMD_SCAN, enabled: false },
    Item { label: "PDF", cmd: CMD_PDF, enabled: false },
    Item { label: "Join", cmd: CMD_JOIN, enabled: false },
    Item { label: "Delay", cmd: CMD_DELAY, enabled: false },
    Item { label: "Out", cmd: CMD_OUTPUT, enabled: false },
    Item { label: "Setup", cmd: CMD_SETTINGS, enabled: false },
    Item { label: "Exit", cmd: CMD_EXIT, enabled: true },
];

fn rects() -> Vec<(RECT, &'static Item)> {
    let margin = 6;
    let gap = 4;
    let btn_w = (PANEL_W - margin * 2 - gap * 4) / 5;
    let btn_h = (PANEL_H - HEADER_H - margin * 2 - gap * 4) / 5;
    let mut out = Vec::with_capacity(ITEMS.len());
    for (i, item) in ITEMS.iter().enumerate() {
        let col = i as i32 % 5;
        let row = i as i32 / 5;
        let left = margin + col * (btn_w + gap);
        let top = HEADER_H + margin + row * (btn_h + gap);
        out.push((
            RECT {
                left,
                top,
                right: left + btn_w,
                bottom: top + btn_h,
            },
            item,
        ));
    }
    out
}

fn hit(x: i32, y: i32) -> Option<i32> {
    rects()
        .into_iter()
        .find(|(r, item)| {
            item.enabled && (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
        })
        .map(|(_, item)| item.cmd)
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc);
        let hdc = windows_sys::Win32::Graphics::Gdi::GetDC(hwnd);
        if hdc.is_null() {
            return;
        }
        let bg = CreateSolidBrush(0x00F0_F0F0);
        FillRect(hdc, &rc, bg);
        DeleteObject(bg as *mut _);
        let header = RECT {
            left: 0,
            top: 0,
            right: rc.right,
            bottom: HEADER_H,
        };
        let accent = CreateSolidBrush(0x00D7_7800);
        FillRect(hdc, &header, accent);
        DeleteObject(accent as *mut _);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, 0x00FF_FFFF);
        let title = b"FastStone Capture";
        TextOutA(hdc, 12, 8, title.as_ptr(), title.len() as i32);

        for (r, item) in rects() {
            let bg = if item.enabled { 0x00FF_FFFF } else { 0x00E8_E8E8 };
            let white = CreateSolidBrush(bg);
            FillRect(hdc, &r, white);
            DeleteObject(white as *mut _);
            let edge = CreateSolidBrush(0x00C8_C8C8);
            windows_sys::Win32::Graphics::Gdi::FrameRect(hdc, &r, edge);
            DeleteObject(edge as *mut _);
            SetTextColor(hdc, if item.enabled { 0x0020_2020 } else { 0x0090_9090 });
            let label = item.label.as_bytes();
            let tw = label.len() as i32 * 6;
            TextOutA(
                hdc,
                r.left + ((r.right - r.left) - tw) / 2,
                r.top + (r.bottom - r.top - 16) / 2,
                label.as_ptr(),
                label.len() as i32,
            );
        }
        ReleaseDC(hwnd, hdc);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            let mut ps = mem::zeroed();
            windows_sys::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
            windows_sys::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
            0
        }
        WM_LBUTTONUP => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            if let Some(cmd) = hit(x, y) {
                let parent = GetWindowLongPtrA(hwnd, GWLP_USERDATA) as HWND;
                if !parent.is_null() {
                    PostMessageA(parent, WM_USER_FSC_PANEL, cmd as usize, hwnd as isize);
                }
            }
            0
        }
        WM_NCHITTEST => {
            // lParam is screen coords; the header is the top 30 px of the
            // window rect, so no ScreenToClient call is needed.
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let mut wr = RECT::default();
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut wr);
            if y < wr.top + HEADER_H {
                windows_sys::Win32::UI::WindowsAndMessaging::HTCAPTION as LRESULT
            } else {
                HTCLIENT as LRESULT
            }
        }
        _ => DefWindowProcA(hwnd, msg, wp, lp),
    }
}

/// Create the panel and show it at the upper-right of the primary work area.
pub fn create(parent: HWND) -> HWND {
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
    let sw = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(0) };
    let x = (sw - PANEL_W - 24).max(0);
    let hwnd = unsafe {
        CreateWindowExA(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr() as *const u8,
            b"FastStone Capture\0".as_ptr() as *const u8,
            WS_POPUP,
            x,
            24,
            PANEL_W,
            PANEL_H,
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
        SetWindowLongPtrA(hwnd, GWLP_USERDATA, parent as isize);
        ShowWindow(hwnd, SW_SHOW);
    }
    hwnd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_dfm_buttons_have_distinct_rects() {
        assert_eq!(ITEMS.len(), 23, "TMainPanel top-level command count");
        let rs = rects();
        for (i, (a, _)) in rs.iter().enumerate() {
            assert!(a.right > a.left && a.bottom > a.top);
            for (j, (b, _)) in rs.iter().enumerate().skip(i + 1) {
                let overlap = a.left < b.right
                    && b.left < a.right
                    && a.top < b.bottom
                    && b.top < a.bottom;
                assert!(!overlap, "buttons {i} and {j} overlap");
            }
        }
    }

    #[test]
    fn hit_test_finds_each_enabled_button_and_rejects_disabled() {
        for (r, item) in rects() {
            let x = (r.left + r.right) / 2;
            let y = (r.top + r.bottom) / 2;
            assert_eq!(hit(x, y), item.enabled.then_some(item.cmd));
        }
        assert_eq!(hit(2, 2), None, "header is not a button");
    }
}
