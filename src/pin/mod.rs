//! Modeless native Win32 pinned screenshot windows (`WS_POPUP`,
//! `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED`).
//!
//! All pinned windows live on the shell thread and are pumped automatically by
//! the shell's `GetMessageA` / `DispatchMessageA` loop (and nested Preview
//! message loops), so multiple pinned captures remain interactive without
//! blocking hotkeys, Preview, or the Draw editor.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem;
use std::ptr;
use std::sync::Arc;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateSolidBrush, DeleteObject, EndPaint, FrameRect, InvalidateRect,
    SetBrushOrgEx, SetStretchBltMode, StretchBlt, UpdateWindow, HALFTONE, HBRUSH, PAINTSTRUCT,
    SRCCOPY,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_ESCAPE, VK_NUMPAD0,
    VK_NUMPAD9,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetClientRect, GetCursorPos, LoadCursorW, MessageBoxW, RegisterClassExW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, TrackPopupMenu, CS_DBLCLKS, CS_HREDRAW,
    CS_VREDRAW, HWND_TOPMOST, IDC_SIZEALL, LWA_ALPHA, MB_ICONERROR, MB_OK, MF_CHECKED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, SWP_NOACTIVATE, SWP_NOSIZE, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_CAPTURECHANGED, WM_CONTEXTMENU, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::image::RgbaImage;
use crate::win32_gdi::DibSection;

/// Minimum and maximum proportional zoom scale for a pinned window.
pub const MIN_SCALE: f64 = 0.10;
pub const MAX_SCALE: f64 = 8.0;

/// Minimum and maximum physical pixel dimensions of a pinned window.
pub const MIN_WINDOW_DIM: i32 = 24;
pub const MAX_WINDOW_DIM: i32 = 8192;

/// Multiplicative scale factor applied per standard 120-unit mouse wheel notch.
const WHEEL_ZOOM_STEP: f64 = 1.1;

/// Opacity range in percent (`10%..=100%`) so a pinned window never vanishes.
pub const MIN_OPACITY_PCT: u8 = 10;
pub const MAX_OPACITY_PCT: u8 = 100;

/// Preset opacity levels exposed in the right-click context menu.
pub const OPACITY_PRESETS: [u8; 6] = [100, 90, 75, 50, 25, 10];

/// Subtle 1 px border color (`RGB(128, 128, 128)`) so light captures remain
/// distinguishable on light backgrounds.
const BORDER_COLORREF: u32 = 0x0080_8080;

// Context menu command IDs for pinned windows.
const CMD_PIN_COPY: usize = 2001;
const CMD_PIN_SAVE_PNG: usize = 2002;
const CMD_PIN_RESET_SIZE: usize = 2003;
const CMD_PIN_OPEN_PREVIEW: usize = 2004;
const CMD_PIN_CLOSE: usize = 2005;
const CMD_PIN_CLOSE_ALL: usize = 2006;
const CMD_PIN_OPACITY_BASE: usize = 2100;

/// Compute the next zoom scale from a Win32 `WM_MOUSEWHEEL` delta, clamped to
/// `[MIN_SCALE, MAX_SCALE]`.
pub fn apply_wheel_zoom(current_scale: f64, wheel_delta: i16) -> f64 {
    if wheel_delta == 0 {
        return current_scale.clamp(MIN_SCALE, MAX_SCALE);
    }
    let notches = f64::from(wheel_delta) / 120.0;
    (current_scale * WHEEL_ZOOM_STEP.powf(notches)).clamp(MIN_SCALE, MAX_SCALE)
}

/// Compute proportional physical window dimensions for `image` at `scale`,
/// preserving aspect ratio while staying within `[MIN_WINDOW_DIM, MAX_WINDOW_DIM]`.
pub fn scaled_dimensions(img_w: usize, img_h: usize, scale: f64) -> (i32, i32) {
    let iw = (img_w.max(1)) as f64;
    let ih = (img_h.max(1)) as f64;
    let s = scale.clamp(MIN_SCALE, MAX_SCALE);
    let mut w = (iw * s).round();
    let mut h = (ih * s).round();

    let min_dim = MIN_WINDOW_DIM as f64;
    let max_dim = MAX_WINDOW_DIM as f64;

    if w < min_dim || h < min_dim {
        let up = (min_dim / w.max(1.0)).max(min_dim / h.max(1.0));
        w = (w * up).round();
        h = (h * up).round();
    }
    if w > max_dim || h > max_dim {
        let down = (max_dim / w).min(max_dim / h);
        w = (w * down).round();
        h = (h * down).round();
    }

    (
        (w as i32).clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM),
        (h as i32).clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM),
    )
}

/// Adjust window origin `(x, y)` during wheel scaling so the screen point
/// `anchor` stays fixed relative to the image.
pub fn anchor_scaled_origin(
    orig: (i32, i32),
    old_size: (i32, i32),
    new_size: (i32, i32),
    anchor: (i32, i32),
) -> (i32, i32) {
    let (orig_x, orig_y) = orig;
    let (old_w, old_h) = old_size;
    let (new_w, new_h) = new_size;
    let (anchor_x, anchor_y) = anchor;
    if old_w <= 0 || old_h <= 0 {
        return (orig_x, orig_y);
    }
    let rx = f64::from(anchor_x - orig_x) / f64::from(old_w);
    let ry = f64::from(anchor_y - orig_y) / f64::from(old_h);
    let new_x = (f64::from(anchor_x) - rx * f64::from(new_w)).round() as i32;
    let new_y = (f64::from(anchor_y) - ry * f64::from(new_h)).round() as i32;
    (new_x, new_y)
}

/// Map digit virtual keys (`'1'..='9'`, `'0'`, and numpad `0..=9`) to opacity
/// percentages (`10..=100`). `'0'` maps to `100%`; `'1'..='9'` map to `10%..=90%`.
pub fn opacity_for_digit_vk(vk: u16) -> Option<u8> {
    if vk == b'0' as u16 || vk == VK_NUMPAD0 {
        return Some(100);
    }
    if (b'1' as u16..=b'9' as u16).contains(&vk) {
        return Some(((vk - b'0' as u16) as u8) * 10);
    }
    let numpad1 = VK_NUMPAD0 + 1;
    if (numpad1..=VK_NUMPAD9).contains(&vk) {
        return Some(((vk - VK_NUMPAD0) as u8) * 10);
    }
    None
}

/// Step opacity in 10% increments on `Ctrl+Wheel`, clamped to `[10, 100]`.
pub fn step_opacity(current_pct: u8, wheel_delta: i16) -> u8 {
    if wheel_delta == 0 {
        return current_pct.clamp(MIN_OPACITY_PCT, MAX_OPACITY_PCT);
    }
    let steps = (f64::from(wheel_delta) / 120.0).round() as i32;
    let steps = if steps == 0 {
        if wheel_delta > 0 {
            1
        } else {
            -1
        }
    } else {
        steps
    };
    let next = i32::from(current_pct) + steps * 10;
    next.clamp(i32::from(MIN_OPACITY_PCT), i32::from(MAX_OPACITY_PCT)) as u8
}

/// Convert an opacity percentage (`10..=100`) to a Win32 layered window alpha
/// byte (`26..=255`).
pub fn opacity_percent_to_alpha(pct: u8) -> u8 {
    let clamped = u32::from(pct.clamp(MIN_OPACITY_PCT, MAX_OPACITY_PCT));
    ((clamped * 255 + 50) / 100).clamp(1, 255) as u8
}

/// Per-window GDI resources (DIB section + subtle 1 px border brush).
/// Automatically releases all GDI handles on drop.
struct PinGdiResources {
    dib: Option<DibSection>,
    border_brush: HBRUSH,
}

impl PinGdiResources {
    unsafe fn from_image(img: &RgbaImage) -> Option<Self> {
        let dib = DibSection::new_24_top_down(img.width as i32, img.height as i32)?;
        upload_rgba_to_bgr24(img, dib.bits(), dib.stride());
        let border_brush = CreateSolidBrush(BORDER_COLORREF);
        Some(Self {
            dib: Some(dib),
            border_brush,
        })
    }

    #[cfg(test)]
    fn empty() -> Self {
        Self {
            dib: None,
            border_brush: ptr::null_mut(),
        }
    }

    fn release(&mut self) {
        self.dib = None;
        if !self.border_brush.is_null() {
            unsafe {
                DeleteObject(self.border_brush as _);
            }
            self.border_brush = ptr::null_mut();
        }
    }
}

impl Drop for PinGdiResources {
    fn drop(&mut self) {
        self.release();
    }
}

/// Copy RGBA pixels into a 24-bpp top-down BGR DIB buffer, blending any
/// partial alpha over white.
unsafe fn upload_rgba_to_bgr24(img: &RgbaImage, dst: *mut u8, stride: usize) {
    let w = img.width;
    let h = img.height;
    for y in 0..h {
        let src_row = &img.data[y * w * 4..(y + 1) * w * 4];
        let dst_row = std::slice::from_raw_parts_mut(dst.add(y * stride), w * 3);
        for x in 0..w {
            let si = x * 4;
            let di = x * 3;
            let (r, g, b, a) = (
                src_row[si],
                src_row[si + 1],
                src_row[si + 2],
                src_row[si + 3],
            );
            if a == 255 {
                dst_row[di] = b;
                dst_row[di + 1] = g;
                dst_row[di + 2] = r;
            } else {
                let alpha = u16::from(a);
                let inv = 255 - alpha;
                dst_row[di] = ((u16::from(b) * alpha + 255 * inv) / 255) as u8;
                dst_row[di + 1] = ((u16::from(g) * alpha + 255 * inv) / 255) as u8;
                dst_row[di + 2] = ((u16::from(r) * alpha + 255 * inv) / 255) as u8;
            }
        }
    }
}

struct PinWindow {
    hwnd: HWND,
    image: Arc<RgbaImage>,
    gdi: PinGdiResources,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    scale: f64,
    opacity_pct: u8,
    dpi: u32,
    dragging: bool,
    drag_start_cursor: POINT,
    drag_orig_pos: (i32, i32),
}

impl PinWindow {
    fn reset_size(&mut self) -> (i32, i32, i32, i32) {
        self.scale = 1.0;
        let (nw, nh) = scaled_dimensions(self.image.width, self.image.height, self.scale);
        self.w = nw;
        self.h = nh;
        (self.x, self.y, self.w, self.h)
    }
}

/// Thread-local manager owning all active modeless pinned windows on the shell
/// thread.
struct PinManager {
    windows: HashMap<usize, PinWindow>,
    next_cascade: i32,
}

impl PinManager {
    fn new() -> Self {
        Self {
            windows: HashMap::new(),
            next_cascade: 0,
        }
    }

    fn insert(&mut self, win: PinWindow) {
        self.windows.insert(win.hwnd as usize, win);
    }

    fn remove(&mut self, key: usize) -> Option<PinWindow> {
        self.windows.remove(&key)
    }

    fn len(&self) -> usize {
        self.windows.len()
    }

    fn next_cascade_offset(&mut self) -> i32 {
        let offset = (self.next_cascade % 8) * 24;
        self.next_cascade = self.next_cascade.wrapping_add(1);
        offset
    }

    fn drain_hwnds(&mut self) -> Vec<HWND> {
        self.windows.values().map(|w| w.hwnd).collect()
    }

    fn clear_all(&mut self) -> usize {
        let count = self.windows.len();
        for (_, mut win) in self.windows.drain() {
            win.gdi.release();
        }
        self.next_cascade = 0;
        count
    }
}

thread_local! {
    static PINS: RefCell<PinManager> = RefCell::new(PinManager::new());
}

static CLASS_REGISTERED: OnceLock<bool> = OnceLock::new();

fn pin_class_name() -> Vec<u16> {
    crate::i18n::wide_nul("FSCapturePinnedWindow")
}

fn ensure_class_registered() -> bool {
    *CLASS_REGISTERED.get_or_init(|| unsafe {
        let class_name = pin_class_name();
        let hinstance = GetModuleHandleA(ptr::null());
        let wc = WNDCLASSEXW {
            cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_SIZEALL),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: ptr::null_mut(),
        };
        RegisterClassExW(&wc) != 0 || GetLastError() == 1410
    })
}

/// Spawn a new modeless always-on-top pinned window displaying `image`.
///
/// When `pos` is `Some((x, y))`, the window opens at `(x, y)` (for example,
/// the exact captured screen bounds). When `pos` is `None`, it centers on the
/// monitor under the cursor with a small cascade offset for multiple pins.
pub fn spawn_pinned(image: Arc<RgbaImage>, pos: Option<(i32, i32)>) -> bool {
    if image.width == 0 || image.height == 0 {
        return false;
    }
    if !ensure_class_registered() {
        eprintln!("[pin] RegisterClassExW failed");
        return false;
    }

    let (w, h) = scaled_dimensions(image.width, image.height, 1.0);
    let (x, y) = match pos {
        Some((px, py)) => (px, py),
        None => {
            let mut cur = POINT { x: 200, y: 200 };
            unsafe {
                GetCursorPos(&mut cur);
            }
            let mon = unsafe { crate::capture::tips::monitor_at(cur.x, cur.y) };
            let cascade = PINS.with(|m| m.borrow_mut().next_cascade_offset());
            let cx = mon.left + ((mon.right - mon.left) - w) / 2 + cascade;
            let cy = mon.top + ((mon.bottom - mon.top) - h) / 2 + cascade;
            (
                cx.clamp(mon.left, (mon.right - w).max(mon.left)),
                cy.clamp(mon.top, (mon.bottom - h).max(mon.top)),
            )
        }
    };

    let Some(gdi) = (unsafe { PinGdiResources::from_image(&image) }) else {
        eprintln!("[pin] failed to allocate GDI DIB section");
        return false;
    };

    let class_name = pin_class_name();
    let title = crate::i18n::wide_nul(crate::i18n::t("pin.title"));
    let hinstance = unsafe { GetModuleHandleA(ptr::null()) };
    let ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED;

    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            w,
            h,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        eprintln!("[pin] CreateWindowExW failed");
        return false;
    }

    let opacity_pct = MAX_OPACITY_PCT;
    let alpha = opacity_percent_to_alpha(opacity_pct);
    let dpi = crate::dpi::window_dpi(hwnd);

    PINS.with(|m| {
        m.borrow_mut().insert(PinWindow {
            hwnd,
            image,
            gdi,
            x,
            y,
            w,
            h,
            scale: 1.0,
            opacity_pct,
            dpi,
            dragging: false,
            drag_start_cursor: POINT { x: 0, y: 0 },
            drag_orig_pos: (x, y),
        });
    });

    unsafe {
        SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
    }

    true
}

/// Destroy all active pinned windows and release their GDI bitmaps and DCs.
pub fn close_all() {
    let hwnds = PINS.with(|m| m.borrow_mut().drain_hwnds());
    for hwnd in hwnds {
        if !hwnd.is_null() {
            unsafe {
                DestroyWindow(hwnd);
            }
        }
    }
    PINS.with(|m| {
        m.borrow_mut().clear_all();
    });
}

/// Number of currently active pinned windows on the shell thread.
#[cfg_attr(not(test), allow(dead_code))]
pub fn active_count() -> usize {
    PINS.with(|m| m.borrow().len())
}

fn copy_pinned_image(hwnd: HWND) {
    let img = PINS.with(|m| {
        m.borrow()
            .windows
            .get(&(hwnd as usize))
            .map(|w| Arc::clone(&w.image))
    });
    let Some(img) = img else {
        return;
    };
    if !crate::editor::clipboard::set_image_with_owner(hwnd, &img.data, img.width, img.height) {
        let caption = crate::i18n::wide_nul(crate::i18n::t("app.title"));
        let body = crate::i18n::wide_nul(crate::i18n::t("err.copy_failed"));
        unsafe {
            MessageBoxW(hwnd, body.as_ptr(), caption.as_ptr(), MB_OK | MB_ICONERROR);
        }
    }
}

fn save_pinned_png(hwnd: HWND) {
    let img = PINS.with(|m| {
        m.borrow()
            .windows
            .get(&(hwnd as usize))
            .map(|w| Arc::clone(&w.image))
    });
    let Some(img) = img else {
        return;
    };
    if let Some(path) = crate::editor::filedialog::save_png("pinned.png", None, hwnd) {
        if let Err(e) = img.save_png(&path) {
            let caption = crate::i18n::wide_nul(crate::i18n::t("app.title"));
            let body = crate::i18n::wide_nul(&format!("{}\n{e}", crate::i18n::t("err.save")));
            unsafe {
                MessageBoxW(hwnd, body.as_ptr(), caption.as_ptr(), MB_OK | MB_ICONERROR);
            }
        }
    }
}

fn set_pinned_opacity(hwnd: HWND, pct: u8) {
    let clamped = pct.clamp(MIN_OPACITY_PCT, MAX_OPACITY_PCT);
    PINS.with(|m| {
        if let Some(w) = m.borrow_mut().windows.get_mut(&(hwnd as usize)) {
            w.opacity_pct = clamped;
        }
    });
    let alpha = opacity_percent_to_alpha(clamped);
    unsafe {
        SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
    }
}

fn reset_pinned_size(hwnd: HWND) {
    let rect = PINS.with(|m| {
        m.borrow_mut()
            .windows
            .get_mut(&(hwnd as usize))
            .map(|w| w.reset_size())
    });
    if let Some((x, y, w, h)) = rect {
        unsafe {
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
            InvalidateRect(hwnd, ptr::null(), 0);
        }
    }
}

fn open_pinned_in_preview(hwnd: HWND) {
    let img = PINS.with(|m| {
        m.borrow()
            .windows
            .get(&(hwnd as usize))
            .map(|w| Arc::clone(&w.image))
    });
    if let Some(img) = img {
        crate::shell::request_open_in_preview((*img).clone());
    }
}

unsafe fn show_context_menu(hwnd: HWND, anchor: POINT) {
    let current_opacity = PINS.with(|m| {
        m.borrow()
            .windows
            .get(&(hwnd as usize))
            .map(|w| w.opacity_pct)
            .unwrap_or(MAX_OPACITY_PCT)
    });

    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }

    let add_item = |target: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
                    flags: u32,
                    id: usize,
                    text: &str| {
        let wide = crate::i18n::wide_nul(text);
        AppendMenuW(target, flags, id, wide.as_ptr());
    };

    add_item(menu, MF_STRING, CMD_PIN_COPY, crate::i18n::t("pin.copy"));
    add_item(
        menu,
        MF_STRING,
        CMD_PIN_SAVE_PNG,
        crate::i18n::t("pin.save_png"),
    );
    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
    add_item(
        menu,
        MF_STRING,
        CMD_PIN_RESET_SIZE,
        crate::i18n::t("pin.reset_size"),
    );

    let opacity_menu = CreatePopupMenu();
    if !opacity_menu.is_null() {
        for pct in OPACITY_PRESETS {
            let flags = MF_STRING
                | if current_opacity == pct {
                    MF_CHECKED
                } else {
                    0
                };
            add_item(
                opacity_menu,
                flags,
                CMD_PIN_OPACITY_BASE + usize::from(pct),
                &format!("{pct}%"),
            );
        }
        let label = crate::i18n::wide_nul(crate::i18n::t("pin.opacity"));
        AppendMenuW(menu, MF_POPUP, opacity_menu as usize, label.as_ptr());
    }

    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
    add_item(
        menu,
        MF_STRING,
        CMD_PIN_OPEN_PREVIEW,
        crate::i18n::t("pin.open_preview"),
    );
    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
    add_item(menu, MF_STRING, CMD_PIN_CLOSE, crate::i18n::t("pin.close"));
    add_item(
        menu,
        MF_STRING,
        CMD_PIN_CLOSE_ALL,
        crate::i18n::t("pin.close_all"),
    );

    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        anchor.x,
        anchor.y,
        0,
        hwnd,
        ptr::null(),
    );
    DestroyMenu(menu);

    match cmd as usize {
        0 => {}
        CMD_PIN_COPY => copy_pinned_image(hwnd),
        CMD_PIN_SAVE_PNG => save_pinned_png(hwnd),
        CMD_PIN_RESET_SIZE => reset_pinned_size(hwnd),
        CMD_PIN_OPEN_PREVIEW => open_pinned_in_preview(hwnd),
        CMD_PIN_CLOSE => {
            DestroyWindow(hwnd);
        }
        CMD_PIN_CLOSE_ALL => close_all(),
        n if (CMD_PIN_OPACITY_BASE + usize::from(MIN_OPACITY_PCT)
            ..=CMD_PIN_OPACITY_BASE + usize::from(MAX_OPACITY_PCT))
            .contains(&n) =>
        {
            let pct = (n - CMD_PIN_OPACITY_BASE) as u8;
            set_pinned_opacity(hwnd, pct);
        }
        _ => {}
    }
}

unsafe fn paint_window(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    if hdc.is_null() {
        return;
    }

    let mut rc = RECT::default();
    GetClientRect(hwnd, &mut rc);
    let cw = (rc.right - rc.left).max(1);
    let ch = (rc.bottom - rc.top).max(1);

    PINS.with(|m| {
        let borrow = m.borrow();
        if let Some(win) = borrow.windows.get(&(hwnd as usize)) {
            if let Some(ref dib) = win.gdi.dib {
                let iw = win.image.width as i32;
                let ih = win.image.height as i32;
                if cw == iw && ch == ih {
                    BitBlt(hdc, 0, 0, cw, ch, dib.dc(), 0, 0, SRCCOPY);
                } else {
                    SetStretchBltMode(hdc, HALFTONE);
                    SetBrushOrgEx(hdc, 0, 0, ptr::null_mut());
                    StretchBlt(hdc, 0, 0, cw, ch, dib.dc(), 0, 0, iw, ih, SRCCOPY);
                }
            }
            if !win.gdi.border_brush.is_null() {
                FrameRect(hdc, &rc, win.gdi.border_brush);
            }
        }
    });

    EndPaint(hwnd, &ps);
}

unsafe fn is_ctrl_down() -> bool {
    (GetKeyState(i32::from(VK_CONTROL)) as u16 & 0x8000) != 0
}

unsafe fn handle_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_window(hwnd);
            0
        }
        WM_LBUTTONDOWN => {
            SetFocus(hwnd);
            SetCapture(hwnd);
            let mut cur = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cur);
            PINS.with(|m| {
                if let Some(w) = m.borrow_mut().windows.get_mut(&(hwnd as usize)) {
                    w.dragging = true;
                    w.drag_start_cursor = cur;
                    w.drag_orig_pos = (w.x, w.y);
                }
            });
            0
        }
        WM_MOUSEMOVE => {
            let mut cur = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cur);
            let next_pos = PINS.with(|m| {
                let mut borrow = m.borrow_mut();
                let w = borrow.windows.get_mut(&(hwnd as usize))?;
                if !w.dragging {
                    return None;
                }
                let nx = w.drag_orig_pos.0 + (cur.x - w.drag_start_cursor.x);
                let ny = w.drag_orig_pos.1 + (cur.y - w.drag_start_cursor.y);
                w.x = nx;
                w.y = ny;
                Some((nx, ny))
            });
            if let Some((nx, ny)) = next_pos {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    nx,
                    ny,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            0
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            let was_dragging = PINS.with(|m| {
                if let Some(w) = m.borrow_mut().windows.get_mut(&(hwnd as usize)) {
                    let prev = w.dragging;
                    w.dragging = false;
                    prev
                } else {
                    false
                }
            });
            if was_dragging && msg == WM_LBUTTONUP {
                ReleaseCapture();
            }
            0
        }
        WM_LBUTTONDBLCLK => {
            DestroyWindow(hwnd);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16;
            if is_ctrl_down() {
                let next_pct = PINS.with(|m| {
                    let borrow = m.borrow();
                    let cur = borrow
                        .windows
                        .get(&(hwnd as usize))
                        .map(|w| w.opacity_pct)
                        .unwrap_or(MAX_OPACITY_PCT);
                    step_opacity(cur, delta)
                });
                set_pinned_opacity(hwnd, next_pct);
            } else {
                let mut cur = POINT { x: 0, y: 0 };
                GetCursorPos(&mut cur);
                let next_rect = PINS.with(|m| {
                    let mut borrow = m.borrow_mut();
                    let w = borrow.windows.get_mut(&(hwnd as usize))?;
                    let next_scale = apply_wheel_zoom(w.scale, delta);
                    let (nw, nh) = scaled_dimensions(w.image.width, w.image.height, next_scale);
                    let (nx, ny) =
                        anchor_scaled_origin((w.x, w.y), (w.w, w.h), (nw, nh), (cur.x, cur.y));
                    w.scale = next_scale;
                    w.x = nx;
                    w.y = ny;
                    w.w = nw;
                    w.h = nh;
                    Some((nx, ny, nw, nh))
                });
                if let Some((nx, ny, nw, nh)) = next_rect {
                    SetWindowPos(hwnd, HWND_TOPMOST, nx, ny, nw, nh, SWP_NOACTIVATE);
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
            }
            0
        }
        WM_KEYDOWN => {
            let vk = (wp & 0xFFFF) as u16;
            let ctrl = is_ctrl_down();
            if vk == VK_ESCAPE {
                DestroyWindow(hwnd);
                return 0;
            }
            if ctrl && vk == b'C' as u16 {
                copy_pinned_image(hwnd);
                return 0;
            }
            if ctrl && vk == b'S' as u16 {
                save_pinned_png(hwnd);
                return 0;
            }
            if ctrl && (vk == b'0' as u16 || vk == VK_NUMPAD0) {
                reset_pinned_size(hwnd);
                return 0;
            }
            if !ctrl {
                if let Some(pct) = opacity_for_digit_vk(vk) {
                    set_pinned_opacity(hwnd, pct);
                    return 0;
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CONTEXTMENU => {
            let raw_x = (lp & 0xFFFF) as i16 as i32;
            let raw_y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let anchor = if raw_x == -1 && raw_y == -1 {
                PINS.with(|m| {
                    m.borrow()
                        .windows
                        .get(&(hwnd as usize))
                        .map(|w| POINT {
                            x: w.x + w.w / 2,
                            y: w.y + w.h / 2,
                        })
                        .unwrap_or(POINT { x: 100, y: 100 })
                })
            } else {
                POINT { x: raw_x, y: raw_y }
            };
            show_context_menu(hwnd, anchor);
            0
        }
        WM_DPICHANGED => {
            let new_dpi = (wp & 0xFFFF) as u32;
            let suggested = lp as *const RECT;
            if !suggested.is_null() {
                let rc = *suggested;
                let nw = (rc.right - rc.left).max(MIN_WINDOW_DIM);
                let nh = (rc.bottom - rc.top).max(MIN_WINDOW_DIM);
                PINS.with(|m| {
                    if let Some(w) = m.borrow_mut().windows.get_mut(&(hwnd as usize)) {
                        w.dpi = new_dpi;
                        w.x = rc.left;
                        w.y = rc.top;
                        w.w = nw;
                        w.h = nh;
                    }
                });
                SetWindowPos(hwnd, HWND_TOPMOST, rc.left, rc.top, nw, nh, SWP_NOACTIVATE);
                InvalidateRect(hwnd, ptr::null(), 0);
            }
            0
        }
        WM_NCDESTROY => {
            PINS.with(|m| {
                m.borrow_mut().remove(hwnd as usize);
            });
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        handle_message(hwnd, msg, wp, lp)
    })) {
        Ok(lr) => lr,
        Err(_) => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_pin(id: usize, w: usize, h: usize) -> PinWindow {
        let img = Arc::new(RgbaImage::new(w, h));
        PinWindow {
            hwnd: id as HWND,
            image: img,
            gdi: PinGdiResources::empty(),
            x: 100,
            y: 100,
            w: w as i32,
            h: h as i32,
            scale: 1.0,
            opacity_pct: MAX_OPACITY_PCT,
            dpi: crate::dpi::BASE_DPI,
            dragging: false,
            drag_start_cursor: POINT { x: 0, y: 0 },
            drag_orig_pos: (100, 100),
        }
    }

    #[test]
    fn wheel_zoom_scales_proportionally_and_clamps_bounds() {
        let up = apply_wheel_zoom(1.0, 120);
        assert!((up - 1.1).abs() < 1e-6);

        let down = apply_wheel_zoom(1.0, -120);
        assert!((down - (1.0 / 1.1)).abs() < 1e-6);

        // Extreme zoom-in clamps to MAX_SCALE.
        let mut s = 1.0;
        for _ in 0..100 {
            s = apply_wheel_zoom(s, 120);
        }
        assert_eq!(s, MAX_SCALE);

        // Extreme zoom-out clamps to MIN_SCALE.
        for _ in 0..200 {
            s = apply_wheel_zoom(s, -120);
        }
        assert_eq!(s, MIN_SCALE);
    }

    #[test]
    fn scaled_dimensions_preserve_aspect_and_clamp_min_max() {
        assert_eq!(scaled_dimensions(400, 200, 1.0), (400, 200));
        assert_eq!(scaled_dimensions(400, 200, 0.5), (200, 100));
        assert_eq!(scaled_dimensions(400, 200, 2.0), (800, 400));

        // Very small scale respects MIN_WINDOW_DIM.
        let (sw, sh) = scaled_dimensions(100, 50, MIN_SCALE);
        assert!(sw >= MIN_WINDOW_DIM && sh >= MIN_WINDOW_DIM);

        // Very large scale respects MAX_WINDOW_DIM.
        let (lw, lh) = scaled_dimensions(2000, 1000, MAX_SCALE);
        assert!(lw <= MAX_WINDOW_DIM && lh <= MAX_WINDOW_DIM);
        assert!((f64::from(lw) / f64::from(lh) - 2.0).abs() < 0.05);
    }

    #[test]
    fn anchor_scaled_origin_keeps_cursor_point_stationary() {
        // Cursor at exact center of a 200x100 window at (100, 50) -> center (200, 100).
        // Doubling to 400x200 should move origin to (0, 0) so center stays (200, 100).
        let (nx, ny) = anchor_scaled_origin((100, 50), (200, 100), (400, 200), (200, 100));
        assert_eq!((nx, ny), (0, 0));
    }

    #[test]
    fn opacity_digit_keys_and_ctrl_wheel_step_mapping() {
        assert_eq!(opacity_for_digit_vk(b'0' as u16), Some(100));
        assert_eq!(opacity_for_digit_vk(VK_NUMPAD0), Some(100));
        for d in 1u8..=9 {
            assert_eq!(opacity_for_digit_vk((b'0' + d) as u16), Some(d * 10));
            assert_eq!(
                opacity_for_digit_vk(VK_NUMPAD0 + u16::from(d)),
                Some(d * 10)
            );
        }
        assert_eq!(opacity_for_digit_vk(b'A' as u16), None);

        assert_eq!(step_opacity(100, -120), 90);
        assert_eq!(step_opacity(10, -120), 10);
        assert_eq!(step_opacity(90, 120), 100);
        assert_eq!(step_opacity(100, 120), 100);

        assert_eq!(opacity_percent_to_alpha(100), 255);
        assert_eq!(opacity_percent_to_alpha(50), 128);
        assert_eq!(opacity_percent_to_alpha(10), 26);
        assert_eq!(opacity_percent_to_alpha(0), 26);
    }

    #[test]
    fn manager_tracks_multiple_pins_and_releases_gdi_on_clear() {
        let mut mgr = PinManager::new();
        // Verify at least 3 concurrent pinned windows can be managed independently.
        mgr.insert(dummy_pin(1, 320, 240));
        mgr.insert(dummy_pin(2, 640, 480));
        mgr.insert(dummy_pin(3, 128, 96));
        assert_eq!(mgr.len(), 3);

        // Removing one leaves the others intact.
        assert!(mgr.remove(2).is_some());
        assert_eq!(mgr.len(), 2);

        // Shell exit cleanup clears all remaining pins and releases GDI resources.
        let cleared = mgr.clear_all();
        assert_eq!(cleared, 2);
        assert_eq!(mgr.len(), 0);

        close_all();
        assert_eq!(active_count(), 0);
    }

    #[test]
    fn gdi_resources_allocate_and_release_cleanly_on_shell_exit() {
        let img = Arc::new(RgbaImage::new(64, 48));
        let mut gdi =
            unsafe { PinGdiResources::from_image(&img) }.expect("GDI DIB section should allocate");
        assert!(gdi.dib.is_some());
        assert!(!gdi.border_brush.is_null());

        gdi.release();
        assert!(gdi.dib.is_none());
        assert!(gdi.border_brush.is_null());
    }
}
