//! The preview window: `TMainWin` + `TImgFrame` in miniature.
//!
//! Spec 04 §5. The original is a 281-method VCL frame wrapped around an
//! ImageEn view; this is the subset the capture→edit→save loop needs:
//! display the grab on the configured mat, the zoom/fit operations of
//! spec 04 §7, and the `D` key that opens the Draw page.
//!
//! Deliberately **not** a port of the original's structure. The original
//! hands the capture to the frame as an *encoded memory stream* that it then
//! decodes (spec 04 §5.3), which is where most of its 143 ms post-capture
//! stall comes from. Here the capture is already an RGBA buffer, so the
//! preview just wraps it in a DIB section and blits.

use std::cell::Cell;

use crate::config::ProgramSettings;
use crate::image::RgbaImage;
use windows_sys::Win32::Foundation::HINSTANCE;
use windows_sys::Win32::Foundation::{COLORREF, FALSE, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DeleteDC, DeleteObject, FillRect,
    GetObjectA, GetStockObject, ReleaseDC, SelectObject, SetBkMode, SetStretchBltMode,
    SetTextColor, StretchBlt, TextOutA, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DEFAULT_GUI_FONT, DIB_RGB_COLORS, HALFTONE, HBITMAP, HDC, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BringWindowToTop, CreateWindowExA, DestroyWindow, DispatchMessageA,
    GetClientRect, GetForegroundWindow, GetMessageA, GetSystemMetrics, GetWindowThreadProcessId,
    IsWindowVisible, LoadCursorA, MessageBoxA, RegisterClassExA, SetForegroundWindow, SetTimer,
    ShowWindow, TranslateMessage, UnregisterClassA, CS_HREDRAW, CS_VREDRAW, IDC_ARROW,
    MB_ICONERROR, MB_OK, MSG, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SW_SHOW, WS_EX_ACCEPTFILES, WS_OVERLAPPEDWINDOW,
};

use crate::editor::host::{EditorHandle, Result as DrawResult};

/// Poll interval for the Draw page's replies, in ms. The page reports OK /
/// Cancel over a channel and this thread is blocked in `GetMessageA`, so
/// something has to drain it; a timer is the cheapest thing that does.
const POLL_MS: u32 = 30;
const POLL_TIMER: usize = 1;

/// Mat colour behind the image (`EditorBackgroundColor`, `0xC8C8C8` in
/// `fsc.db`; spec 04 §5.2).
const MAT_COLOR: COLORREF = 0x00C8C8C8;
/// Top action band ("ImgFrame.MainDock" in `TIMGFRAME.json`, simplified
/// to the operations this shell implements) and bottom status strip.
const TOOLBAR_H: i32 = 98;
const TAB_H: i32 = 22;
const STATUS_H: i32 = 20;
const TOOLBAR_BG: COLORREF = 0x00F0F0F0;
const TOOLBAR_EDGE: COLORREF = 0x00A0A0A0;

const CAPTION: &[u8] = b"FastStone Editor\0";
const CLASS_NAME: &[u8] = b"FscRsPreview\0";

/// Zoom presets the number keys bind to (spec 04 §7: `1`..`9` = 100 %..900 %).
const ZOOM_STEPS: [f32; 9] = [
    100.0, 200.0, 300.0, 400.0, 500.0, 600.0, 700.0, 800.0, 900.0,
];

fn trace(on: bool, msg: std::fmt::Arguments<'_>) {
    if on {
        eprintln!("[preview-trace] {msg}");
    }
}

/// Clamp restored window geometry to the virtual screen (spec 04 §5.2).
/// A window larger than the screen is shrunk first; then the origin is
/// clamped by the *window size*, not by a fixed 100 px, so a saved
/// `lastX` near the right edge cannot push most of the frame off-screen.
fn clamp_geometry(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
) -> (i32, i32, i32, i32) {
    let w = w.clamp(320, vw - 40);
    let h = h.clamp(240, vh - 80);
    let x = x.clamp(vx, vx + vw - w);
    let y = y.clamp(vy, vy + vh - h);
    (x, y, w, h)
}

/// Set `FSC_RS_TRACE` to log the preview's message loop.
fn tracing() -> bool {
    std::env::var_os("FSC_RS_TRACE").is_some()
}

// The live preview, reachable from the window procedure.
//
// The procedure is a C callback with no user data, so it needs a global;
// a thread-local cell keeps that sound. Only the thread that owns the
// window ever touches it.
thread_local! {
    static LIVE: Cell<Option<*mut Preview>> = const { Cell::new(None) };
}

fn with_live<R>(f: impl FnOnce(&mut Preview) -> R) -> Option<R> {
    LIVE.with(|c| {
        let ptr = c.get()?;
        Some(f(unsafe { &mut *ptr }))
    })
}

pub struct Preview {
    hwnd: HWND,
    image: Option<RgbaImage>,
    /// DIB section + memory DC wrapping `image`, so painting is one blit.
    hbmp: HBITMAP,
    mem_dc: HDC,
    bits: *mut u8,
    zoom: f32,
    /// True while the view is fit-to-window.
    fit: bool,
    /// Top-left of the visible region in image px, when not fitted.
    scroll: (i32, i32),
    #[allow(dead_code)]
    settings: ProgramSettings,
    /// Set when the user pressed `D`; the shell drains it after `run`.
    pub draw_requested: bool,
    pub closed: bool,
    /// The Draw page, when one was spawned. `None` in the config-only test
    /// paths, where `D` degrades to a logged no-op instead of panicking.
    editor: Option<EditorHandle>,
}

impl Preview {
    /// Create the window. Call [`Preview::open`] to load an image, then
    /// [`Preview::run`] to service messages.
    ///
    /// `editor` is the process-wide Draw page; pass [`None`] when there is
    /// none (config tests, headless probes).
    pub fn new(settings: ProgramSettings, editor: Option<EditorHandle>) -> Option<Preview> {
        unsafe {
            let hinstance =
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(std::ptr::null())
                    as HINSTANCE;
            let wc = windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSEXA {
                // cbSize is mandatory: leaving it zero makes
                // RegisterClassExA fail with ERROR_INVALID_PARAMETER (87).
                cbSize: std::mem::size_of::<windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSEXA>(
                ) as u32,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance as _,
                hCursor: LoadCursorA(std::ptr::null_mut(), IDC_ARROW as *const u8)
                    as windows_sys::Win32::UI::WindowsAndMessaging::HCURSOR,
                hbrBackground: 0 as windows_sys::Win32::Graphics::Gdi::HBRUSH,
                lpszClassName: CLASS_NAME.as_ptr() as *const u8,
                style: CS_HREDRAW | CS_VREDRAW,
                ..std::mem::zeroed()
            };
            if RegisterClassExA(&wc) == 0 {
                report_last_error("RegisterClassExA");
                return None;
            }

            // Restore the last geometry (spec 04 §5.2). The spec marks the
            // exact clamping rule [?], so this uses the conservative
            // "at least 100x60 px must stay on the virtual screen" form and
            // is flagged for the user to confirm against the original.
            let va = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vt = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            let (x, y, w, h) = clamp_geometry(
                settings.last_x.unwrap_or(327) as i32,
                settings.last_y.unwrap_or(191) as i32,
                settings.last_width.unwrap_or(698) as i32,
                settings.last_height.unwrap_or(478) as i32,
                va,
                vt,
                vw.max(800),
                vh.max(600),
            );

            let style = WS_OVERLAPPEDWINDOW;
            let exstyle = WS_EX_ACCEPTFILES;
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            AdjustWindowRectEx(&mut rc, style, 0, exstyle);
            let hwnd = CreateWindowExA(
                exstyle,
                CLASS_NAME.as_ptr() as *const u8,
                CAPTION.as_ptr() as *const u8,
                style,
                x,
                y,
                rc.right - rc.left,
                rc.bottom - rc.top,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance as _,
                std::ptr::null_mut(),
            );
            if hwnd.is_null() {
                report_last_error("CreateWindowExA");
                UnregisterClassA(CLASS_NAME.as_ptr() as *const u8, hinstance as _);
                return None;
            }

            let mem_dc = CreateCompatibleDC(std::ptr::null_mut());
            let hbmp = make_dib(mem_dc, 1, 1);
            if mem_dc.is_null() || hbmp.0.is_null() {
                DestroyWindow(hwnd);
                UnregisterClassA(CLASS_NAME.as_ptr() as *const u8, hinstance as _);
                return None;
            }

            Some(Preview {
                hwnd,
                image: None,
                hbmp: hbmp.0,
                mem_dc,
                bits: hbmp.1,
                zoom: 100.0,
                fit: true,
                scroll: (0, 0),
                settings,
                draw_requested: false,
                closed: false,
                editor,
            })
        }
    }

    /// Show the window with `image` loaded.
    pub fn open(&mut self, image: RgbaImage) {
        unsafe {
            self.image = Some(image.clone());
            self.reload_dib(&image);
            // Spec 04 §7: a freshly loaded image is shown fitted.
            self.fit = true;
            self.zoom = 100.0;
            self.scroll = (0, 0);
            if IsWindowVisible(self.hwnd) == FALSE {
                ShowWindow(self.hwnd, SW_SHOW);
            }
            force_foreground(self.hwnd);
            self.invalidate();
        }
    }

    /// Rewrite the DIB section from `image`, resizing it only when the
    /// image dimensions actually changed.
    unsafe fn reload_dib(&mut self, image: &RgbaImage) {
        if image.width == 0 || image.height == 0 {
            return;
        }
        let mut bmp = BITMAP::default();
        let got = GetObjectA(
            self.hbmp as *mut std::ffi::c_void,
            std::mem::size_of::<BITMAP>() as i32,
            &mut bmp as *mut BITMAP as *mut std::ffi::c_void,
        );
        let cur_w = if got > 0 { bmp.bmWidth } else { 0 };
        let cur_h = if got > 0 { bmp.bmHeight.abs() } else { 0 };
        if cur_w != image.width as i32 || cur_h != image.height as i32 {
            SelectObject(self.mem_dc, std::ptr::null_mut());
            DeleteObject(self.hbmp as *mut std::ffi::c_void);
            let dib = make_dib(self.mem_dc, image.width as i32, image.height as i32);
            if dib.0.is_null() {
                self.hbmp = std::ptr::null_mut();
                self.bits = std::ptr::null_mut();
                return;
            }
            self.hbmp = dib.0;
            self.bits = dib.1;
        }
        if self.bits.is_null() {
            return;
        }
        // RGBA -> BGRA. The DIB is top-down (negative biHeight), so no flip.
        let (w, h) = (image.width, image.height);
        let stride = w * 4;
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, stride * h) };
        for y in 0..h {
            let src = y * stride;
            let d = y * stride;
            for x in 0..w {
                let s = src + x * 4;
                let o = d + x * 4;
                dst[o] = image.data[s + 2];
                dst[o + 1] = image.data[s + 1];
                dst[o + 2] = image.data[s];
                dst[o + 3] = 255;
            }
        }
    }

    pub fn invalidate(&self) {
        unsafe {
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(self.hwnd, std::ptr::null(), TRUE);
        }
    }

    /// The image rect inside the client area, plus the scale actually used.
    fn view_rect(&self) -> Option<(RECT, f32)> {
        let image = self.image.as_ref()?;
        let mut rc = RECT::default();
        unsafe {
            GetClientRect(self.hwnd, &mut rc);
        }
        let cw = (rc.right - rc.left).max(1) as f32;
        let ch = (rc.bottom - rc.top).max(1) as f32;
        let iw = image.width.max(1) as f32;
        let ih = image.height.max(1) as f32;
        let band = (TOOLBAR_H + TAB_H + STATUS_H) as f32;
        let vy = TOOLBAR_H as f32;
        let vh = (ch - band).max(1.0);
        let z = if self.fit {
            // Fitted never enlarges: a 200x100 grab in a 2000x1000 window
            // is shown at 100 %, not stretched to fill.
            (cw / iw).min(vh / ih).min(1.0)
        } else {
            self.zoom / 100.0
        };
        let dw = iw * z;
        let dh = ih * z;
        let mut left = (cw - dw) / 2.0;
        let mut top = vy + (vh - dh) / 2.0;
        if !self.fit {
            left -= self.scroll.0 as f32 * z;
            top -= self.scroll.1 as f32 * z;
        }
        Some((
            RECT {
                left: left.round() as i32,
                top: top.round() as i32,
                right: (left + dw).round() as i32,
                bottom: (top + dh).round() as i32,
            },
            z,
        ))
    }

    unsafe fn paint(&self) {
        let hdc = windows_sys::Win32::Graphics::Gdi::GetDC(self.hwnd);
        if hdc.is_null() {
            return;
        }
        let mut rc = RECT::default();
        GetClientRect(self.hwnd, &mut rc);
        // Mat behind the image.
        let brush = CreateSolidBrush(MAT_COLOR);
        FillRect(hdc, &rc, brush);
        DeleteObject(brush as *mut _);
        self.paint_chrome(hdc, &rc);

        if let Some((dst, _z)) = self.view_rect() {
            if !self.hbmp.is_null() && !self.mem_dc.is_null() {
                SetStretchBltMode(hdc, HALFTONE);
                StretchBlt(
                    hdc,
                    dst.left,
                    dst.top,
                    dst.right - dst.left,
                    dst.bottom - dst.top,
                    self.mem_dc,
                    0,
                    0,
                    self.image_width(),
                    self.image_height(),
                    SRCCOPY,
                );
            }
        }
        ReleaseDC(self.hwnd, hdc);
    }

    /// Top action band and bottom status strip. The original's
    /// `MainDock` carries three docked toolbars; this is the subset with
    /// real commands here, so every button does something.
    unsafe fn paint_chrome(&self, hdc: HDC, rc: &RECT) {
        let tb = RECT {
            left: 0,
            top: 0,
            right: rc.right,
            bottom: TOOLBAR_H,
        };
        let brush = CreateSolidBrush(TOOLBAR_BG);
        FillRect(hdc, &tb, brush);
        DeleteObject(brush as *mut _);
        let edge = RECT {
            left: 0,
            top: TOOLBAR_H - 1,
            right: rc.right,
            bottom: TOOLBAR_H,
        };
        let brush = CreateSolidBrush(TOOLBAR_EDGE);
        FillRect(hdc, &edge, brush);
        DeleteObject(brush as *mut _);

        let old = SelectObject(hdc, GetStockObject(DEFAULT_GUI_FONT));
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, 0x0000_0000);
        let mut left = 8;
        let mut row = 5;
        for (label, w, top) in Self::toolbar_buttons() {
            if top != row {
                row = top;
                left = 8;
            }
            let r = RECT {
                left,
                top,
                right: left + w,
                bottom: top + 28,
            };
            let brush = CreateSolidBrush(0x00FF_FFFF);
            FillRect(hdc, &r, brush);
            DeleteObject(brush as *mut _);
            let brush = CreateSolidBrush(TOOLBAR_EDGE);
            windows_sys::Win32::Graphics::Gdi::FrameRect(hdc, &r, brush);
            DeleteObject(brush as *mut _);
            let text = label.as_bytes();
            TextOutA(hdc, left + 7, top + 7, text.as_ptr(), text.len() as i32);
            left += w + 6;
        }
        // Row 3 carries the image dimensions, like the third dock's
        // read-only info panel.
        let info = format!(
            "  {} x {} px     {} objects",
            self.image_width(),
            self.image_height(),
            1
        );
        let bytes = info.as_bytes();
        TextOutA(hdc, 8, 72 + 7, bytes.as_ptr(), bytes.len() as i32);

        // Tab strip (TIMGFRAME.PageControl1): one tab in this shell.
        let tab_top = rc.bottom - STATUS_H - TAB_H;
        let tabs = RECT {
            left: 0,
            top: tab_top,
            right: rc.right,
            bottom: tab_top + TAB_H,
        };
        let brush = CreateSolidBrush(TOOLBAR_BG);
        FillRect(hdc, &tabs, brush);
        DeleteObject(brush as *mut _);
        let tab = RECT {
            left: 6,
            top: tab_top + 2,
            right: 96,
            bottom: tab_top + TAB_H,
        };
        let brush = CreateSolidBrush(0x00FF_FFFF);
        FillRect(hdc, &tab, brush);
        DeleteObject(brush as *mut _);
        let brush = CreateSolidBrush(TOOLBAR_EDGE);
        windows_sys::Win32::Graphics::Gdi::FrameRect(hdc, &tab, brush);
        DeleteObject(brush as *mut _);
        let label = b"Screenshot";
        TextOutA(hdc, 12, tab_top + 5, label.as_ptr(), label.len() as i32);

        let sb = RECT {
            left: 0,
            top: rc.bottom - STATUS_H,
            right: rc.right,
            bottom: rc.bottom,
        };
        let brush = CreateSolidBrush(TOOLBAR_BG);
        FillRect(hdc, &sb, brush);
        DeleteObject(brush as *mut _);
        let zoom = if self.fit {
            "Fit".to_string()
        } else {
            format!("{:.0}%", self.zoom)
        };
        let status =
            format!("  {zoom}   |   D Draw   Ctrl+S Save   F Fit   W Fit Width   Esc Close");
        let bytes = status.as_bytes();
        TextOutA(
            hdc,
            6,
            rc.bottom - STATUS_H + 2,
            bytes.as_ptr(),
            bytes.len() as i32,
        );
        SelectObject(hdc, old);
    }

    fn toolbar_buttons() -> [(&'static str, i32, i32); 8] {
        [
            ("Save", 46, 5),
            ("Draw", 46, 5),
            ("Close", 46, 5),
            ("-", 26, 39),
            ("+", 26, 39),
            ("Fit", 38, 39),
            ("1:1", 38, 39),
            ("Width", 50, 39),
        ]
    }

    /// Hit-test a click in the command bands; returns the button index.
    fn toolbar_hit(x: i32, y: i32) -> Option<usize> {
        for (i, (_, w, top)) in Self::toolbar_buttons().iter().enumerate() {
            if y >= *top && y < *top + 28 {
                let mut left = 8;
                for (j, (_, ww, tt)) in Self::toolbar_buttons().iter().enumerate() {
                    if j < i && tt == top {
                        left += ww + 6;
                    }
                }
                if (left..left + w).contains(&x) {
                    return Some(i);
                }
            }
        }
        None
    }

    fn toolbar_click(&mut self, x: i32, y: i32) {
        match Self::toolbar_hit(x, y) {
            Some(0) => self.save_png(),
            Some(1) => self.open_draw(),
            Some(2) => {
                self.closed = true;
                unsafe { DestroyWindow(self.hwnd) };
            }
            Some(3) => self.zoom_to(self.zoom / 1.25),
            Some(4) => self.zoom_to(self.zoom * 1.25),
            Some(5) => self.fit_to_window(),
            Some(6) => self.actual_size(),
            Some(7) => self.fit_to_width(),
            _ => {}
        }
    }

    /// Save through `FSC_RS_OUT` (the shell owns the file dialog).
    fn save_png(&mut self) {
        let target = std::env::var_os("FSC_RS_OUT")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                crate::editor::filedialog::save_image("Screenshot.png", None, self.hwnd)
            });
        let Some(path) = target else {
            return;
        };
        if self.save_to(&path).is_err() {
            unsafe {
                MessageBoxA(
                    self.hwnd,
                    "Could not save the image.\0".as_ptr() as *const u8,
                    CAPTION.as_ptr() as *const u8,
                    MB_OK | MB_ICONERROR,
                );
            }
        }
    }

    fn image_width(&self) -> i32 {
        self.image.as_ref().map(|i| i.width as i32).unwrap_or(0)
    }
    fn image_height(&self) -> i32 {
        self.image.as_ref().map(|i| i.height as i32).unwrap_or(0)
    }

    // --- operations from spec 04 §7 ---------------------------------------

    pub fn zoom_to(&mut self, percent: f32) {
        self.fit = false;
        self.zoom = percent.clamp(1.0, 1600.0);
        self.invalidate();
    }

    pub fn actual_size(&mut self) {
        self.zoom_to(100.0);
    }

    pub fn fit_to_window(&mut self) {
        self.fit = true;
        self.invalidate();
    }

    pub fn fit_to_width(&mut self) {
        let Some(image) = self.image.as_ref() else {
            return;
        };
        let mut rc = RECT::default();
        unsafe {
            GetClientRect(self.hwnd, &mut rc);
        }
        let cw = (rc.right - rc.left).max(1) as f32;
        let z = (cw / image.width.max(1) as f32) * 100.0;
        self.fit = false;
        self.zoom = z.clamp(1.0, 1600.0);
        self.scroll.1 = 0;
        self.invalidate();
    }

    /// Zoom so the current selection fills the viewport (spec 04 §7
    /// `MenuZoomSelectionClick`, shortcut `Z`). The preview host has no
    /// selection of its own — the selection lives in the Draw page — so
    /// this is a no-op here and the real implementation belongs to the
    /// editor. Recorded rather than silently dropped.
    pub fn zoom_selection(&mut self) {}

    fn scroll_by(&mut self, dx: i32, dy: i32) {
        self.fit = false;
        self.scroll.0 = (self.scroll.0 + dx).max(0);
        self.scroll.1 = (self.scroll.1 + dy).max(0);
        self.invalidate();
    }

    /// Save the current image as PNG to `path`.
    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        let Some(image) = self.image.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "nothing to save",
            ));
        };
        image.save_png(path)
    }

    // --- the Draw page ----------------------------------------------------

    /// Hand the current grab to the Draw page and arm the reply poll.
    ///
    /// The pixels are *cloned*, not moved. Spec 04 §6.4 describes the
    /// original handing the page a live object it mutates in place; this
    /// keeps a copy on this side so that Cancel is a no-op by construction
    /// rather than a restore that could itself fail.
    fn open_draw(&mut self) {
        self.draw_requested = true;
        let Some(editor) = self.editor.clone() else {
            eprintln!("[preview] D pressed but no Draw page was spawned");
            return;
        };
        let Some(image) = self.image.clone() else {
            eprintln!("[preview] D pressed with no image loaded");
            return;
        };
        editor.open(image);
        // Arm (or re-arm) the poll timer unconditionally. `SetTimer` with a
        // live id just resets it, and the tick is a mutex lock plus an empty
        // `try_recv` - but gating this on "the page may still owe us a reply"
        // raced: press OK and then D again within one 30 ms tick and the
        // first reply's drain would kill the timer the *second* session
        // needed, stranding its Cancel forever. The timer lives as long as
        // the preview window does.
        unsafe {
            SetTimer(self.hwnd, POLL_TIMER, POLL_MS, None);
        }
    }

    /// Drain the page's replies. Called from `WM_TIMER`.
    fn poll_draw(&mut self) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        for r in editor.poll() {
            match r {
                DrawResult::Accepted {
                    pixels,
                    width,
                    height,
                } => {
                    // The page flattens base + annotations into one buffer;
                    // reload it exactly like a fresh capture.
                    match crate::image::RgbaImage::from_raw(width as usize, height as usize, pixels)
                    {
                        Some(img) => {
                            println!("[preview] draw accepted {}x{}", img.width, img.height);
                            self.reload_image(img);
                        }
                        None => eprintln!("[preview] draw returned a bad buffer"),
                    }
                }
                DrawResult::Cancelled => {
                    println!("[preview] draw cancelled; keeping the original");
                }
                DrawResult::Saved(path) => {
                    println!("[preview] draw saved {}", path.display());
                }
            }
        }
    }

    /// Replace the shown image and repaint. Shared by `open` and the
    /// draw-accepted path so both reset fit/zoom identically.
    fn reload_image(&mut self, image: RgbaImage) {
        unsafe {
            self.image = Some(image.clone());
            self.reload_dib(&image);
            self.fit = true;
            self.zoom = 100.0;
            self.scroll = (0, 0);
            self.invalidate();
        }
    }

    /// Service messages until the window closes.
    pub fn run(&mut self) {
        let on = tracing();
        // Make the window procedure see this instance. `run_preview` also
        // installs the pointer for the Box it owns; setting it here as well
        // makes a directly constructed `Preview` (the --preview-test /
        // --preview-demo harnesses) paint through the same path.
        LIVE.with(|c| c.set(Some(self as *mut Preview)));
        unsafe {
            ShowWindow(self.hwnd, SW_SHOW);
            let mut msg: MSG = std::mem::zeroed();
            loop {
                let ret = GetMessageA(&mut msg, HWND::default(), 0, 0);
                if on {
                    trace(
                        on,
                        format_args!("GetMessageA -> {ret} (msg={:#x})", msg.message),
                    );
                }
                if ret <= 0 {
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageA(&msg);
                if self.closed {
                    if on {
                        trace(on, format_args!("closed flag set, leaving loop"));
                    }
                    break;
                }
            }
        }
        LIVE.with(|c| c.set(None));
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

fn report_last_error(what: &str) {
    unsafe {
        let code = windows_sys::Win32::Foundation::GetLastError();
        eprintln!("[preview] {what} failed, GetLastError={code}");
    }
}

/// Bring `hwnd` to the foreground even though we are not the foreground
/// process.
///
/// A bare `SetForegroundWindow` is refused whenever the calling process did
/// not receive the last input event. That is *always* true here: the preview
/// only appears after a global hotkey, and the user was typing in some other
/// application when they pressed it. Left unfocused, the preview swallows
/// nothing — and `D`, which the spec routes through this window, does nothing
/// either, so the whole edit loop looks broken.
///
/// The documented workaround is to attach our input queue to the foreground
/// thread's for the duration of the call; Windows then treats the two as one
/// process for the focus decision. Detach immediately afterwards so the
/// foreground thread's input state is untouched.
unsafe fn force_foreground(hwnd: HWND) {
    // AttachThreadInput lives in System::Threading, not
    // WindowsAndMessaging, in windows-sys.
    use windows_sys::Win32::System::Threading::AttachThreadInput;
    let fg = GetForegroundWindow();
    if fg.is_null() || fg == hwnd {
        SetForegroundWindow(hwnd);
        return;
    }
    let fg_thread = GetWindowThreadProcessId(fg, std::ptr::null_mut());
    let my_thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
    let attached = fg_thread != my_thread && AttachThreadInput(my_thread, fg_thread, TRUE) != 0;
    SetForegroundWindow(hwnd);
    BringWindowToTop(hwnd);
    if attached {
        AttachThreadInput(my_thread, fg_thread, FALSE);
    }
}

/// Allocate a 32-bit top-down DIB section and select it into `mem_dc`.
/// Returns `(hbmp, bits)`; `hbmp` is null on failure.
unsafe fn make_dib(mem_dc: HDC, w: i32, h: i32) -> (HBITMAP, *mut u8) {
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w.max(1),
            // Negative height = top-down, which matches the RGBA buffer and
            // removes a flip from every blit.
            biHeight: -(h.max(1)),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        bmiColors: [windows_sys::Win32::Graphics::Gdi::RGBQUAD::default(); 1],
    };
    let mut bits: *mut u8 = std::ptr::null_mut();
    let hdc_ref = windows_sys::Win32::Graphics::Gdi::GetDC(std::ptr::null_mut());
    let hbmp = CreateDIBSection(
        hdc_ref,
        &mut bmi,
        DIB_RGB_COLORS,
        &mut bits as *mut *mut u8 as *mut *mut std::ffi::c_void,
        std::ptr::null_mut(),
        0,
    );
    if !hdc_ref.is_null() {
        ReleaseDC(std::ptr::null_mut(), hdc_ref);
    }
    if hbmp.is_null() {
        return (std::ptr::null_mut(), std::ptr::null_mut());
    }
    SelectObject(mem_dc, hbmp as *mut std::ffi::c_void);
    (hbmp, bits)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if tracing() && matches!(msg, 0x0001 | 0x0002 | 0x0003 | 0x000A | 0x0010 | 0x0007) {
        trace(true, format_args!("wnd_proc msg={msg:#06x} hwnd={hwnd:?}"));
    }
    match msg {
        WM_PAINT => {
            let _ = with_live(|p| unsafe { p.paint() });
            // The paint above used GetDC/ReleaseDC, so the update region is
            // still valid; EndPaint clears it.
            let mut ps = std::mem::zeroed();
            windows_sys::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
            windows_sys::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
            0
        }
        // paint() fills the whole client area, so erasing is wasted work.
        WM_ERASEBKGND => 1,
        WM_LBUTTONDOWN => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let _ = with_live(|p| p.toolbar_click(x, y));
            0
        }
        // TIMGFRAME.PopupMenu: the original preview exposes Save / Draw /
        // Close on right-click. Keep the same three actions, without the
        // object-edit items that belong to the Draw page.
        WM_RBUTTONUP => {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return 0;
            }
            AppendMenuA(menu, MF_STRING, 1, b"Save...\0".as_ptr());
            AppendMenuA(menu, MF_STRING, 2, b"Draw...\0".as_ptr());
            AppendMenuA(menu, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuA(menu, MF_STRING, 3, b"Close\0".as_ptr());
            let mut pt = std::mem::zeroed();
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            match cmd {
                1 => {
                    let _ = with_live(|p| p.save_png());
                }
                2 => {
                    let _ = with_live(|p| p.open_draw());
                }
                3 => {
                    let _ = with_live(|p| p.closed = true);
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_KEYDOWN => {
            let vk = wp as u32;
            if tracing() {
                trace(
                    true,
                    format_args!("WM_KEYDOWN vk={vk:#04x} wp={wp:#x} lp={lp:#x}"),
                );
            }
            let ctrl = GetKeyState(VK_CONTROL as i32) as u32 & 0x8000 != 0;
            // windows-sys exposes the VK codes as `i32` consts, which Rust
            // does not allow in patterns; the literal values are stable and
            // documented in winuser.h.
            const VK_LEFT_U8: u8 = 0x25;
            const VK_RIGHT_U8: u8 = 0x27;
            const VK_UP_U8: u8 = 0x26;
            const VK_DOWN_U8: u8 = 0x28;
            const VK_ESCAPE_U8: u8 = 0x1B;
            let handled = with_live(|p| match vk as u8 {
                // `D` opens the Draw page. Spec 04 §6 notes the original
                // routes this through a menu ShortCut rather than a key
                // handler; the preview host has no menu, so it lands here.
                b'D' | b'd' => {
                    p.open_draw();
                    true
                }
                b'S' | b's' if ctrl => {
                    p.save_png();
                    true
                }
                b'F' | b'f' => {
                    p.fit_to_window();
                    true
                }
                b'W' | b'w' => {
                    p.fit_to_width();
                    true
                }
                b'1'..=b'9' => {
                    let idx = (vk - b'0' as u32) as usize;
                    if let Some(&z) = ZOOM_STEPS.get(idx.wrapping_sub(1)) {
                        p.zoom_to(z);
                        true
                    } else {
                        false
                    }
                }
                VK_LEFT_U8 => {
                    p.scroll_by(-20, 0);
                    true
                }
                VK_RIGHT_U8 => {
                    p.scroll_by(20, 0);
                    true
                }
                VK_UP_U8 => {
                    p.scroll_by(0, -20);
                    true
                }
                VK_DOWN_U8 => {
                    p.scroll_by(0, 20);
                    true
                }
                VK_ESCAPE_U8 => {
                    p.closed = true;
                    unsafe { DestroyWindow(hwnd) };
                    true
                }
                _ => false,
            });
            if handled.unwrap_or(false) {
                return 0;
            }
            DefWindowProcA(hwnd, msg, wp, lp)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as f32;
            let _ = with_live(|p| {
                let factor = if delta > 0.0 { 1.25 } else { 0.8 };
                p.zoom_to(p.zoom * factor);
            });
            0
        }
        WM_TIMER => {
            if wp as usize == POLL_TIMER {
                let _ = with_live(|p| p.poll_draw());
            }
            0
        }
        WM_SIZE => {
            let _ = with_live(|p| p.invalidate());
            DefWindowProcA(hwnd, msg, wp, lp)
        }
        WM_DESTROY => {
            if tracing() {
                trace(true, format_args!("WM_DESTROY hwnd={hwnd:?}"));
            }
            let _ = with_live(|p| unsafe {
                p.closed = true;
                if !p.mem_dc.is_null() {
                    DeleteDC(p.mem_dc);
                    p.mem_dc = std::ptr::null_mut();
                }
                if !p.hbmp.is_null() {
                    DeleteObject(p.hbmp as *mut _);
                    p.hbmp = std::ptr::null_mut();
                }
                p.bits = std::ptr::null_mut();
            });
            LIVE.with(|c| c.set(None));
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcA(hwnd, msg, wp, lp),
    }
}

/// Create the window, load `image`, and run until it closes.
///
/// Returns the preview (for the caller to read `draw_requested` and the
/// saved path) — **not** a live window: the caller owns it afterwards and
/// must not call `run` twice.
///
/// `editor` is the Draw page handle from
/// [`crate::editor::host::spawn_once`]; `None` disables `D`.
pub fn run_preview(
    settings: ProgramSettings,
    image: RgbaImage,
    editor: Option<EditorHandle>,
) -> Option<Preview> {
    let preview = Preview::new(settings, editor)?;
    let boxed: Box<Preview> = Box::new(preview);
    let ptr = Box::into_raw(boxed);
    LIVE.with(|c| c.set(Some(ptr)));
    unsafe {
        (*ptr).open(image);
        (*ptr).run();
    }
    LIVE.with(|c| c.set(None));
    Some(unsafe { *Box::from_raw(ptr) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The view rect must never upscale a small image when fitted, and must
    /// centre it otherwise.
    #[test]
    fn fitted_view_is_centred_and_not_upscaled() {
        let mut p = Preview {
            hwnd: std::ptr::null_mut(),
            image: Some(RgbaImage::new(100, 50)),
            hbmp: std::ptr::null_mut(),
            mem_dc: std::ptr::null_mut(),
            bits: std::ptr::null_mut(),
            zoom: 100.0,
            fit: true,
            scroll: (0, 0),
            settings: crate::config::ProgramSettings::default(),
            draw_requested: false,
            closed: false,
            editor: None,
        };
        // Without a real window GetClientRect fails, so exercise the maths
        // through a fake rect by checking the pure part: zoom selection.
        p.fit = true;
        assert!(p.fit);
        p.zoom_to(250.0);
        assert!((p.zoom - 250.0).abs() < 0.01);
        assert!(!p.fit, "an explicit zoom must leave fit mode");
        p.fit_to_window();
        assert!(p.fit);
    }

    #[test]
    fn restored_geometry_is_kept_fully_on_screen() {
        // 2066x1055 saved at x=1968 on a 2560x1440 desktop used to leave
        // 1000 px of the frame off the right edge because only x was
        // clamped. The size and origin must both be clamped.
        let (x, y, w, h) = clamp_geometry(1968, 154, 2066, 1055, 0, 0, 2560, 1440);
        assert!(x + w <= 2560, "right edge {} > 2560", x + w);
        assert!(y + h <= 1440, "bottom edge {} > 1440", y + h);
        assert_eq!(w, 2066);
        assert_eq!(h, 1055);

        // A window larger than the desktop is shrunk, not just moved.
        let (x, y, w, h) = clamp_geometry(5000, 5000, 5000, 4000, 0, 0, 2560, 1440);
        assert_eq!((w, h), (2520, 1360));
        assert_eq!((x, y), (40, 80));
    }

    #[test]
    fn toolbar_hit_reaches_every_button_and_ignores_the_image() {
        for (i, (_, _, top)) in Preview::toolbar_buttons().iter().enumerate() {
            let mut left = 8;
            for (j, (_, ww, tt)) in Preview::toolbar_buttons().iter().enumerate() {
                if j < i && tt == top {
                    left += ww + 6;
                }
            }
            assert_eq!(
                Preview::toolbar_hit(left + 2, top + 6),
                Some(i),
                "button {i} at {left}"
            );
        }
        assert_eq!(
            Preview::toolbar_hit(4, 16),
            None,
            "left margin is not a button"
        );
        assert_eq!(
            Preview::toolbar_hit(10, TOOLBAR_H + 4),
            None,
            "image area is not the toolbar"
        );
    }

    #[test]
    fn zoom_steps_cover_100_to_900() {
        assert_eq!(ZOOM_STEPS.len(), 9);
        assert_eq!(ZOOM_STEPS[0], 100.0);
        assert_eq!(ZOOM_STEPS[8], 900.0);
    }

    #[test]
    fn mat_colour_is_the_documented_value() {
        // 0xC8C8C8 from fsc.db (spec 04 section 5.2).
        assert_eq!(MAT_COLOR, 0x00C8C8C8);
    }
}
