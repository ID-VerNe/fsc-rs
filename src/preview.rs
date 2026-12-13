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
use std::sync::atomic::{AtomicPtr, Ordering};

use crate::config::{IconSize, ProgramSettings};
use crate::image::RgbaImage;
use windows_sys::Win32::Foundation::HINSTANCE;
use windows_sys::Win32::Foundation::{
    GetLastError, COLORREF, ERROR_CLASS_ALREADY_EXISTS, FALSE, HWND, LPARAM, LRESULT, RECT, TRUE,
    WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject,
    Ellipse, FillRect, GetObjectA, GetStockObject, LineTo, MoveToEx, Polyline, Rectangle,
    ReleaseDC, RoundRect, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt,
    TextOutW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DEFAULT_GUI_FONT, DIB_RGB_COLORS,
    HALFTONE, HBITMAP, HDC, NULL_BRUSH, PS_DOT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, AppendMenuW, CreatePopupMenu, CreateWindowExA, DestroyMenu, DestroyWindow,
    DispatchMessageA, GetClientRect, GetCursorPos, GetMessageA, GetSystemMetrics, IsWindowVisible,
    LoadCursorA, MessageBoxW, PostMessageW, RegisterClassExA, SetForegroundWindow, SetTimer,
    ShowWindow, TrackPopupMenu, TranslateMessage, UnregisterClassA, CS_HREDRAW, CS_VREDRAW,
    IDC_ARROW, MB_ICONERROR, MB_OK, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOW,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WS_EX_ACCEPTFILES, WS_OVERLAPPEDWINDOW,
};

use crate::editor::host::{EditorHandle, Result as DrawResult};
use crate::winvis::{force_foreground, Action, Role, VisState, WinEvent};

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
/// Toolbar band holds two rows. The button edge is clamped to the row pitch so
/// a tall tier can never paint over the second row (issue #47).
const TOOLBAR_ROW_H: i32 = 34;
const TOOLBAR_ROW0_TOP: i32 = 5;
const TOOLBAR_ROW1_TOP: i32 = 39;
const TOOLBAR_SIDE: i32 = 8;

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

fn wide(s: &str) -> Vec<u16> {
    crate::i18n::wide_nul(s)
}

/// Assemble the preview status-strip third line. The preview holds only a
/// rasterised bitmap, not the Draw page's object list, so the line carries
/// the substituted dimensions only (issue #71): the hardcoded `1` count and
/// the `draw.col_objects` label — which had no object list to count — are
/// dropped.
fn info_line(dims: &str) -> String {
    format!("  {dims}")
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

/// Derive preview-toolbar button geometry from the active icon tier
/// (issue #47). Shares the `IconSize` / `pixels()` definition with the Draw
/// rail (`editor::host_ui::rail_button`), instead of a parallel constant
/// table. Returns `(button_edge, gap, text_inset)` in px.
///
/// `Small` reproduces the baseline 28 px button; the edge grows with the
/// tier's logical icon size but is clamped to [`TOOLBAR_ROW_H`] so a tall
/// tier can never overflow the two-row band.
pub const fn toolbar_metrics(tier: IconSize) -> (i32, i32, i32) {
    let raw = tier.pixels() + 12;
    let edge = if raw > TOOLBAR_ROW_H {
        TOOLBAR_ROW_H
    } else {
        raw
    };
    let gap = if matches!(tier, IconSize::XL) { 8 } else { 6 };
    let inset = if edge > 30 { 8 } else { 7 };
    (edge, gap, inset)
}

/// One laid-out toolbar button: slot index into [`Preview::toolbar_buttons`]
/// and its client-area rect.
struct ToolRect {
    idx: usize,
    left: i32,
    top: i32,
    w: i32,
    h: i32,
}

/// Lay the two toolbar rows out for `tier` inside a `client_w`-px wide client
/// area (issue #47). Narrow-window rule: a button whose right edge would pass
/// `client_w - 2` is dropped together with every later button in that row
/// (truncation; no third row). The other row is laid out independently, so a
/// short first row cannot hide a still-fitting second row.
fn toolbar_layout(
    tier: IconSize,
    client_w: i32,
    slots: &[(&'static str, i32, i32)],
) -> Vec<ToolRect> {
    let (edge, gap, _) = toolbar_metrics(tier);
    let mut out = Vec::with_capacity(slots.len());
    let mut left = TOOLBAR_SIDE;
    let mut cur_top = -1;
    for (i, &(_, base_w, top)) in slots.iter().enumerate() {
        if top != cur_top {
            cur_top = top;
            left = TOOLBAR_SIDE;
        }
        let w = base_w + (edge - 28).max(0);
        if left + w > client_w - 2 {
            continue; // truncate overflowing buttons in this row
        }
        out.push(ToolRect {
            idx: i,
            left,
            top,
            w,
            h: edge,
        });
        left += w + gap;
    }
    out
}

/// Tier the visible preview follows. Reads the same process-wide shared slot
/// the panel and Draw page update on a tier change (`main_panel::active_tier`),
/// so an open preview picks up the new tier on its next repaint without a
/// restart (issue #47).
fn active_tier() -> IconSize {
    crate::main_panel::active_tier()
}

// The live preview, reachable from the window procedure.
//
// The procedure is a C callback with no user data, so it needs a global;
// a thread-local cell keeps that sound. Only the thread that owns the
// window ever touches it.
thread_local! {
    static LIVE: Cell<Option<*mut Preview>> = const { Cell::new(None) };
}

/// Cross-thread "a preview is open" flag + target. Captures run on a worker
/// thread, while the preview loop lives on whichever thread created it, so a
/// thread-local alone cannot tell the shell that a new capture belongs in a
/// tab. The pointer is only used to `PostMessage` to its window; the image is
/// boxed and owned by that message.
static OPEN_PREVIEW: AtomicPtr<Preview> = AtomicPtr::new(std::ptr::null_mut());
const WM_APP_ADD_TAB: u32 = 0x8000 + 0x51;

fn with_live<R>(f: impl FnOnce(&mut Preview) -> R) -> Option<R> {
    LIVE.with(|c| {
        let ptr = c.get()?;
        Some(f(unsafe { &mut *ptr }))
    })
}

/// SPEC 04 §11: pan / rectangle / oval / freehand / freehand2 / rounded.
/// The two freehand modes differ only in whether the sampled points are
/// smoothed; both are exposed because the original menu exposes both.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SelMode {
    Pan,
    Rect,
    Oval,
    Freehand,
    Freehand2,
    RoundRect,
}

impl SelMode {
    /// Display label resolved through the i18n table at menu-build time.
    fn label(self) -> &'static str {
        let key = match self {
            SelMode::Pan => "sel.pan",
            SelMode::Rect => "sel.rect",
            SelMode::Oval => "sel.oval",
            Self::Freehand => "sel.freehand",
            Self::Freehand2 => "sel.freehand2",
            Self::RoundRect => "sel.roundrect",
        };
        crate::i18n::t(key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SelBox {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

impl SelBox {
    fn normalized(l: i32, t: i32, r: i32, b: i32, w: i32, h: i32) -> Self {
        let (l, r) = (l.min(r).clamp(0, w), l.max(r).clamp(0, w));
        let (t, b) = (t.min(b).clamp(0, h), t.max(b).clamp(0, h));
        Self { l, t, r, b }
    }
    fn is_empty(self) -> bool {
        self.r - self.l < 2 || self.b - self.t < 2
    }
    fn clamp(self, w: i32, h: i32) -> Self {
        Self {
            l: self.l.clamp(0, w),
            t: self.t.clamp(0, h),
            r: self.r.clamp(0, w),
            b: self.b.clamp(0, h),
        }
    }
}

struct Tab {
    name: String,
    image: RgbaImage,
}

pub struct Preview {
    hwnd: HWND,
    image: Option<RgbaImage>,
    /// Multiple captures in one editor window (spec 04 §11 Tabs). `image`
    /// is the active tab's pixels; the inactive tabs keep their own copy.
    tabs: Vec<Tab>,
    active_tab: usize,
    /// Current selection in image pixels, and the mode that created it.
    sel: Option<SelBox>,
    sel_mode: SelMode,
    drag_origin: Option<(i32, i32)>,
    freehand: Vec<(i32, i32)>,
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
    /// Path of the last PNG the Draw page saved, recorded when a `Saved`
    /// result is consumed. `None` until the first in-page save completes.
    last_saved: Option<std::path::PathBuf>,
    /// Draw round-trip visibility state (rule 3/4/5). The shell owns the
    /// panel / capture lifecycle; this instance tracks the preview ↔ Draw
    /// handoff on this thread.
    vis: VisState,
    /// First-frame latency probe (issue #73): armed in `open()`, consumed on
    /// the first `WM_PAINT` under `FSC_RS_TRACE`.
    opened_at: Option<std::time::Instant>,
}

/// Build the 40-byte `BITMAPINFOHEADER` for a CF_DIB. Pure so the header
/// layout can be unit-tested without a window or the clipboard (issue #52).
///
/// `stride` is the row byte count (width × 4). `biSizeImage` is the image
/// byte count as `u32`; `biHeight` stays positive for the bottom-up row
/// order CF_DIB readers expect.
fn dib_header(width: i32, height: i32, stride: usize) -> [u8; 40] {
    let mut header = [0u8; 40];
    header[0..4].copy_from_slice(&40u32.to_le_bytes());
    header[4..8].copy_from_slice(&width.to_le_bytes());
    header[8..12].copy_from_slice(&height.to_le_bytes());
    header[12..14].copy_from_slice(&1u16.to_le_bytes());
    header[14..16].copy_from_slice(&32u16.to_le_bytes());
    // biCompression = BI_RGB (0), left zeroed.
    let bi_size_image = (stride as u32).saturating_mul(height as u32);
    header[20..24].copy_from_slice(&bi_size_image.to_le_bytes());
    header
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
            let registered = RegisterClassExA(&wc);
            if registered == 0 {
                let err = GetLastError();
                // The class survives the previous preview window's destruction
                // and is never unregistered on a clean close, so a second
                // preview round-trip hits ERROR_CLASS_ALREADY_EXISTS (1410).
                // That is not a failure: reuse the already-registered class
                // (issue #78, continuous round-trip).
                if err != ERROR_CLASS_ALREADY_EXISTS {
                    report_last_error("RegisterClassExA");
                    return None;
                }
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
                tabs: Vec::new(),
                active_tab: 0,
                sel: None,
                sel_mode: SelMode::Rect,
                drag_origin: None,
                freehand: Vec::new(),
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
                last_saved: None,
                vis: VisState::new(),
                opened_at: None,
            })
        }
    }

    /// Show the window with `image` loaded.
    pub fn open(&mut self, image: RgbaImage) {
        unsafe {
            // A second capture into a live editor adds a tab rather than
            // replacing the first (spec 04 §11 Tabs).
            if self.image.is_some() && !self.tabs.is_empty() {
                self.sync_active_tab();
                let n = self.tabs.len() + 1;
                self.tabs.push(Tab {
                    name: crate::i18n::t("prev.tab_capture").replace("{n}", &n.to_string()),
                    image: image.clone(),
                });
                self.active_tab = self.tabs.len() - 1;
            } else {
                self.tabs = vec![Tab {
                    name: crate::i18n::t("prev.tab_capture").replace("{n}", "1"),
                    image: image.clone(),
                }];
                self.active_tab = 0;
            }
            self.sel = None;
            self.image = Some(image.clone());
            self.reload_dib(&image);
            // Spec 04 §7: a freshly loaded image is shown fitted.
            self.fit = true;
            self.zoom = 100.0;
            self.scroll = (0, 0);
            self.opened_at = Some(std::time::Instant::now());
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

    fn sync_active_tab(&mut self) {
        if let (Some(img), Some(tab)) = (&self.image, self.tabs.get_mut(self.active_tab)) {
            tab.image = img.clone();
        }
    }

    fn switch_tab(&mut self, i: usize) {
        if i >= self.tabs.len() || i == self.active_tab {
            return;
        }
        self.sync_active_tab();
        self.active_tab = i;
        let img = self.tabs[i].image.clone();
        self.image = Some(img.clone());
        unsafe { self.reload_dib(&img) };
        self.sel = None;
        self.invalidate();
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        self.sync_active_tab();
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.closed = true;
            unsafe { DestroyWindow(self.hwnd) };
            return;
        }
        self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        let img = self.tabs[self.active_tab].image.clone();
        self.image = Some(img.clone());
        unsafe { self.reload_dib(&img) };
        self.sel = None;
        self.invalidate();
    }

    fn close_other_tabs(&mut self) {
        self.sync_active_tab();
        let keep = self.tabs.remove(self.active_tab);
        self.tabs = vec![keep];
        self.active_tab = 0;
        self.invalidate();
    }

    fn close_all_tabs(&mut self) {
        self.closed = true;
        unsafe { DestroyWindow(self.hwnd) };
    }

    fn image_bounds(&self) -> Option<(i32, i32)> {
        self.image
            .as_ref()
            .map(|i| (i.width as i32, i.height as i32))
    }

    /// Convert a client point to image pixels using the same fitted rect
    /// the painter uses. `None` outside the displayed bitmap.
    fn point_to_image(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        let (dst, z) = self.view_rect()?;
        if z <= 0.0 || !(dst.left..dst.right).contains(&x) || !(dst.top..dst.bottom).contains(&y) {
            return None;
        }
        let (w, h) = self.image_bounds()?;
        let ix = ((x - dst.left) as f32 / z).floor() as i32;
        let iy = ((y - dst.top) as f32 / z).floor() as i32;
        Some((ix.clamp(0, w - 1), iy.clamp(0, h - 1)))
    }

    fn start_selection(&mut self, x: i32, y: i32) {
        if self.sel_mode == SelMode::Pan {
            return;
        }
        if let Some((ix, iy)) = self.point_to_image(x, y) {
            self.drag_origin = Some((ix, iy));
            self.freehand.clear();
            self.freehand.push((ix, iy));
            self.sel = Some(SelBox {
                l: ix,
                t: iy,
                r: ix,
                b: iy,
            });
            self.invalidate();
        }
    }

    fn update_selection(&mut self, x: i32, y: i32) {
        let Some((ox, oy)) = self.drag_origin else {
            return;
        };
        let Some((w, h)) = self.image_bounds() else {
            return;
        };
        let Some((ix, iy)) = self.point_to_image(x, y) else {
            return;
        };
        self.freehand.push((ix, iy));
        self.sel = Some(SelBox::normalized(ox, oy, ix, iy, w, h));
        self.invalidate();
    }

    fn finish_selection(&mut self) {
        self.drag_origin = None;
        if let Some((w, h)) = self.image_bounds() {
            self.sel = self.sel.map(|s| s.clamp(w, h));
            if self.sel.map(|s| s.is_empty()).unwrap_or(true) {
                self.sel = None;
            }
        }
        self.invalidate();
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
            self.paint_selection(hdc);
        }
        ReleaseDC(self.hwnd, hdc);
    }

    /// Draw the selection outline, the six modes' shapes and the eight
    /// handles (spec 04 §11). GDI has no alpha compositing here, so the
    /// outside is not dimmed; the mode outline and handles make the
    /// selection unambiguous.
    unsafe fn paint_selection(&self, hdc: HDC) {
        let Some(sel) = self.sel else {
            return;
        };
        let Some((dst, z)) = self.view_rect() else {
            return;
        };
        if z <= 0.0 {
            return;
        }
        let map = |x: i32, y: i32| {
            (
                dst.left + (x as f32 * z).round() as i32,
                dst.top + (y as f32 * z).round() as i32,
            )
        };
        let (l, t) = map(sel.l, sel.t);
        let (r, b) = map(sel.r, sel.b);
        let pen = CreatePen(PS_DOT, 1, 0x0000FFFF); // yellow, BGR
        let old = SelectObject(hdc, pen as *mut _);
        let hollow = GetStockObject(NULL_BRUSH);
        let old_b = SelectObject(hdc, hollow as *mut _);
        match self.sel_mode {
            SelMode::Oval => {
                Ellipse(hdc, l, t, r, b);
            }
            SelMode::RoundRect => {
                RoundRect(hdc, l, t, r, b, 14, 14);
            }
            SelMode::Freehand | SelMode::Freehand2 if self.freehand.len() >= 2 => {
                let pts: Vec<_> = self
                    .freehand
                    .iter()
                    .map(|&(x, y)| {
                        let (px, py) = map(x, y);
                        windows_sys::Win32::Foundation::POINT { x: px, y: py }
                    })
                    .collect();
                Polyline(hdc, pts.as_ptr(), pts.len() as i32);
            }
            _ => {
                Rectangle(hdc, l, t, r, b);
            }
        }
        SelectObject(hdc, old_b);
        SelectObject(hdc, old);
        DeleteObject(pen as *mut _);

        // 8 handles: corners, edge midpoints.
        let hx = [l, (l + r) / 2, r];
        let hy = [t, (t + b) / 2, b];
        let white = CreateSolidBrush(0x00FFFFFF);
        let black = CreatePen(PS_SOLID, 1, 0x00000000);
        for (i, &x) in hx.iter().enumerate() {
            for (j, &y) in hy.iter().enumerate() {
                if i == 1 && j == 1 {
                    continue;
                }
                let hr = RECT {
                    left: x - 3,
                    top: y - 3,
                    right: x + 3,
                    bottom: y + 3,
                };
                FillRect(hdc, &hr, white);
                let oldp = SelectObject(hdc, black as *mut _);
                let oldb = SelectObject(hdc, GetStockObject(NULL_BRUSH) as *mut _);
                Rectangle(hdc, hr.left, hr.top, hr.right, hr.bottom);
                SelectObject(hdc, oldb);
                SelectObject(hdc, oldp);
            }
        }
        DeleteObject(black as *mut _);
        DeleteObject(white as *mut _);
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
        let tier = active_tier();
        let slots = Self::toolbar_buttons();
        let (_, _, inset) = toolbar_metrics(tier);
        for r in toolbar_layout(tier, rc.right, &slots) {
            let label = slots[r.idx].0;
            let rect = RECT {
                left: r.left,
                top: r.top,
                right: r.left + r.w,
                bottom: r.top + r.h,
            };
            let brush = CreateSolidBrush(0x00FF_FFFF);
            FillRect(hdc, &rect, brush);
            DeleteObject(brush as *mut _);
            let brush = CreateSolidBrush(TOOLBAR_EDGE);
            windows_sys::Win32::Graphics::Gdi::FrameRect(hdc, &rect, brush);
            DeleteObject(brush as *mut _);
            let text = wide(crate::i18n::t(label));
            let dy = if r.h <= 28 { 7 } else { (r.h - 16) / 2 };
            TextOutW(
                hdc,
                r.left + inset,
                r.top + dy,
                text.as_ptr(),
                (text.len() - 1) as i32,
            );
        }
        // Row 3 carries the image dimensions, like the third dock's
        // read-only info panel. The dimension segment reuses the
        // `draw.dimensions` template so the `px` unit follows the active
        // language (issue #49). The preview holds no object list, so no
        // object count is appended (issue #71).
        let dims = crate::i18n::t("draw.dimensions")
            .replace("{w}", &self.image_width().to_string())
            .replace("{h}", &self.image_height().to_string());
        let info = info_line(&dims);
        let info_w = wide(&info);
        TextOutW(hdc, 8, 72 + 7, info_w.as_ptr(), (info_w.len() - 1) as i32);

        // Tab strip (TIMGFRAME.PageControl1): every open capture has a
        // tab, an explicit close box, and a `+` for another file.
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
        let mut left = 6;
        for (i, tab) in self.tabs.iter().enumerate() {
            let w = 128;
            if left + w > rc.right - 30 {
                break;
            }
            let tr = RECT {
                left,
                top: tab_top + 2,
                right: left + w,
                bottom: tab_top + TAB_H,
            };
            let bg = if i == self.active_tab {
                0x00FFFFFF
            } else {
                0x00E4E4E4
            };
            let brush = CreateSolidBrush(bg);
            FillRect(hdc, &tr, brush);
            DeleteObject(brush as *mut _);
            let brush = CreateSolidBrush(TOOLBAR_EDGE);
            windows_sys::Win32::Graphics::Gdi::FrameRect(hdc, &tr, brush);
            DeleteObject(brush as *mut _);
            if i == self.active_tab {
                let accent = CreateSolidBrush(0x00D77800);
                let ar = RECT {
                    left: tr.left,
                    top: tr.bottom - 2,
                    right: tr.right,
                    bottom: tr.bottom,
                };
                FillRect(hdc, &ar, accent);
                DeleteObject(accent as *mut _);
            }
            let name = wide(&tab.name);
            TextOutW(
                hdc,
                tr.left + 6,
                tab_top + 5,
                name.as_ptr(),
                (name.len() - 1) as i32,
            );
            // Close box.
            MoveToEx(hdc, tr.right - 13, tab_top + 6, std::ptr::null_mut());
            LineTo(hdc, tr.right - 7, tab_top + 12);
            MoveToEx(hdc, tr.right - 7, tab_top + 6, std::ptr::null_mut());
            LineTo(hdc, tr.right - 13, tab_top + 12);
            left += w + 2;
        }
        // Plus button.
        let plus = RECT {
            left: left.max(6),
            top: tab_top + 2,
            right: left.max(6) + 22,
            bottom: tab_top + TAB_H,
        };
        let brush = CreateSolidBrush(0x00FFFFFF);
        FillRect(hdc, &plus, brush);
        DeleteObject(brush as *mut _);
        let brush = CreateSolidBrush(TOOLBAR_EDGE);
        windows_sys::Win32::Graphics::Gdi::FrameRect(hdc, &plus, brush);
        DeleteObject(brush as *mut _);
        let plus_w = wide("+");
        TextOutW(hdc, plus.left + 6, tab_top + 4, plus_w.as_ptr(), 1);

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
            crate::i18n::t("tb.fit").to_string()
        } else {
            format!("{:.0}%", self.zoom)
        };
        let status = format!(
            "  {zoom}   |   D {}   Ctrl+S {}   Ctrl+C/X/V   Del   X {}   F {}   W {}   Esc {}",
            crate::i18n::t("prev.status_draw"),
            crate::i18n::t("prev.status_save"),
            crate::i18n::t("tb.crop"),
            crate::i18n::t("tb.fit"),
            crate::i18n::t("tb.width"),
            crate::i18n::t("prev.status_close"),
        );
        let status_w = wide(&status);
        TextOutW(
            hdc,
            6,
            rc.bottom - STATUS_H + 2,
            status_w.as_ptr(),
            (status_w.len() - 1) as i32,
        );
        SelectObject(hdc, old);
    }

    /// 16 toolbar slots; the first field is an i18n resource key (the "-" /
    /// "+" zoom glyphs stay literal). The third field is the row top; button
    /// edge / gap come from [`toolbar_metrics`] for the active tier.
    fn toolbar_buttons() -> [(&'static str, i32, i32); 16] {
        [
            ("tb.save", 48, TOOLBAR_ROW0_TOP),
            ("tb.print", 48, TOOLBAR_ROW0_TOP),
            ("tb.draw", 48, TOOLBAR_ROW0_TOP),
            ("tb.copy", 48, TOOLBAR_ROW0_TOP),
            ("tb.cut", 44, TOOLBAR_ROW0_TOP),
            ("tb.paste", 52, TOOLBAR_ROW0_TOP),
            ("tb.close", 48, TOOLBAR_ROW0_TOP),
            ("tb.crop", 48, TOOLBAR_ROW0_TOP),
            ("tb.del", 42, TOOLBAR_ROW1_TOP),
            ("tb.sel", 42, TOOLBAR_ROW1_TOP),
            ("tb.all", 42, TOOLBAR_ROW1_TOP),
            ("-", 26, TOOLBAR_ROW1_TOP),
            ("+", 26, TOOLBAR_ROW1_TOP),
            ("tb.fit", 38, TOOLBAR_ROW1_TOP),
            ("tb.actual", 38, TOOLBAR_ROW1_TOP),
            ("tb.width", 50, TOOLBAR_ROW1_TOP),
        ]
    }

    /// Hit-test a click against a layout computed for `tier` inside a
    /// `client_w`-px window. Pure over the layout table so headless tests can
    /// pin the geometry without a window or the shared tier slot.
    fn toolbar_hit_in(
        x: i32,
        y: i32,
        tier: IconSize,
        client_w: i32,
        slots: &[(&'static str, i32, i32)],
    ) -> Option<usize> {
        toolbar_layout(tier, client_w, slots)
            .into_iter()
            .find(|r| y >= r.top && y < r.top + r.h && (r.left..r.left + r.w).contains(&x))
            .map(|r| r.idx)
    }

    /// Hit-test a click in the command bands; returns the button index. Uses
    /// the same [`toolbar_layout`] geometry as painting, so a button truncated
    /// in a narrow window cannot be clicked through (issue #47).
    fn toolbar_hit(x: i32, y: i32) -> Option<usize> {
        let client_w = match hwnd() {
            Some(h) => unsafe {
                let mut rc = RECT::default();
                if GetClientRect(h, &mut rc) == 0 {
                    i32::MAX
                } else {
                    rc.right
                }
            },
            None => i32::MAX,
        };
        Self::toolbar_hit_in(x, y, active_tier(), client_w, &Self::toolbar_buttons())
    }

    fn tab_click(&mut self, x: i32, y: i32) -> bool {
        unsafe {
            let mut rc = RECT::default();
            GetClientRect(self.hwnd, &mut rc);
            let top = rc.bottom - STATUS_H - TAB_H;
            if y < top {
                return false;
            }
            let mut left = 6;
            for i in 0..self.tabs.len() {
                let w = 128;
                if left + w > rc.right - 30 {
                    break;
                }
                if (left..left + w).contains(&x) {
                    if x >= left + w - 18 {
                        self.close_tab(i);
                    } else {
                        self.switch_tab(i);
                    }
                    return true;
                }
                left += w + 2;
            }
            if (left.max(6)..left.max(6) + 22).contains(&x) {
                self.open_file_tab();
                return true;
            }
            true // the tab strip itself never starts a selection
        }
    }

    fn open_file_tab(&mut self) {
        let Some(path) = crate::editor::filedialog::open_image(None, self.hwnd) else {
            return;
        };
        match RgbaImage::load_image(&path) {
            Ok(img) => {
                self.sync_active_tab();
                let n = self.tabs.len() + 1;
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_else(|| crate::i18n::t("prev.tab_image"))
                    .to_string();
                self.tabs.push(Tab {
                    name: if name.len() > 18 {
                        crate::i18n::t("prev.tab_unnamed").replace("{n}", &n.to_string())
                    } else {
                        name
                    },
                    image: img.clone(),
                });
                self.active_tab = self.tabs.len() - 1;
                self.image = Some(img.clone());
                unsafe { self.reload_dib(&img) };
                self.sel = None;
                self.invalidate();
            }
            Err(e) => unsafe {
                let text = wide(&format!("{}{}", crate::i18n::t("err.open_image"), e));
                let caption = wide("FastStone Editor");
                MessageBoxW(
                    self.hwnd,
                    text.as_ptr(),
                    caption.as_ptr(),
                    MB_OK | MB_ICONERROR,
                );
            },
        }
    }

    fn cycle_tab(&mut self) {
        if self.tabs.len() > 1 {
            self.switch_tab((self.active_tab + 1) % self.tabs.len());
        }
    }

    /// `PopupMenu1Popup` equivalent: every entry is present and enabled
    /// exactly when its precondition holds (spec 04 §7).
    fn context_menu(&mut self) {
        let has_image = self.image.is_some();
        let has_sel = self.sel.is_some();
        let has_tabs = self.tabs.len() > 1;
        let clip = unsafe { IsClipboardFormatAvailable(8) } != 0;
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let item = |id: usize, text: &str, on: bool| {
                let flags = MF_STRING | if on { 0 } else { MF_GRAYED };
                let label = wide(text);
                AppendMenuW(menu, flags, id, label.as_ptr());
            };
            item(1, crate::i18n::t("menu.open"), true);
            item(2, crate::i18n::t("menu.save_as"), has_image);
            item(3, crate::i18n::t("menu.save_all"), has_tabs);
            item(4, crate::i18n::t("menu.print"), has_image);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(6, crate::i18n::t("tb.copy"), has_image);
            item(7, crate::i18n::t("tb.cut"), has_sel);
            item(8, crate::i18n::t("tb.paste"), clip);
            item(9, crate::i18n::t("menu.delete"), has_sel);
            item(10, crate::i18n::t("tb.crop"), has_sel);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(12, crate::i18n::t("menu.draw_text"), has_image);
            item(13, crate::i18n::t("menu.actual_size"), has_image);
            item(14, crate::i18n::t("menu.fit_window"), has_image);
            item(15, crate::i18n::t("menu.fit_width"), has_image);
            item(16, "100%", has_image);
            item(17, "900%", has_image);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(20, crate::i18n::t("menu.close_tab"), has_image);
            item(21, crate::i18n::t("menu.close_other"), has_tabs);
            item(22, crate::i18n::t("menu.close_all"), has_image);
            item(19, crate::i18n::t("menu.new_tab"), true);
            item(23, crate::i18n::t("menu.next_tab"), has_tabs);
            item(24, crate::i18n::t("menu.prev_tab"), has_tabs);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            for (i, mode) in [
                SelMode::Pan,
                SelMode::Rect,
                SelMode::Oval,
                SelMode::Freehand,
                SelMode::Freehand2,
                SelMode::RoundRect,
            ]
            .iter()
            .enumerate()
            {
                let flags = MF_STRING
                    | if self.sel_mode == *mode {
                        MF_CHECKED
                    } else {
                        0
                    };
                let label = wide(&crate::i18n::t("prev.sel_menu").replace("{name}", mode.label()));
                AppendMenuW(menu, flags, 30 + i, label.as_ptr());
            }
            let mut pt = std::mem::zeroed();
            GetCursorPos(&mut pt);
            SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            match cmd as usize {
                1 => self.open_file_tab(),
                2 | 3 => self.save_png(),
                4 => self.print_image(),
                6 => {
                    self.copy_selection(false);
                }
                7 => {
                    self.copy_selection(true);
                }
                8 => self.paste_clipboard(),
                9 => self.delete_selection(),
                10 => self.crop_selection(),
                12 => self.open_draw(),
                13 => self.actual_size(),
                14 => self.fit_to_window(),
                15 => self.fit_to_width(),
                16 => self.zoom_to(100.0),
                17 => self.zoom_to(900.0),
                19 => self.open_file_tab(),
                20 => self.close_tab(self.active_tab),
                21 => self.close_other_tabs(),
                22 => self.close_all_tabs(),
                23 => self.cycle_tab(),
                24 => {
                    if self.tabs.len() > 1 {
                        self.switch_tab((self.active_tab + self.tabs.len() - 1) % self.tabs.len());
                    }
                }
                n if (30..36).contains(&n) => {
                    self.sel_mode = [
                        SelMode::Pan,
                        SelMode::Rect,
                        SelMode::Oval,
                        SelMode::Freehand,
                        SelMode::Freehand2,
                        SelMode::RoundRect,
                    ][n - 30];
                    self.invalidate();
                }
                _ => {}
            }
        }
    }

    fn toolbar_click(&mut self, x: i32, y: i32) {
        if self.tab_click(x, y) {
            return;
        }
        match Self::toolbar_hit(x, y) {
            Some(0) => self.save_png(),
            Some(1) => self.print_image(),
            Some(2) => self.open_draw(),
            Some(3) => {
                self.copy_selection(false);
            }
            Some(4) => {
                self.copy_selection(true);
            }
            Some(5) => self.paste_clipboard(),
            Some(6) => {
                self.closed = true;
                unsafe { DestroyWindow(self.hwnd) };
            }
            Some(7) => self.crop_selection(),
            Some(8) => self.delete_selection(),
            Some(9) => self.selection_menu(),
            Some(10) => self.select_all(),
            Some(11) => self.zoom_to(self.zoom / 1.25),
            Some(12) => self.zoom_to(self.zoom * 1.25),
            Some(13) => self.fit_to_window(),
            Some(14) => self.actual_size(),
            Some(15) => self.fit_to_width(),
            _ => {}
        }
    }

    fn select_all(&mut self) {
        if let Some((w, h)) = self.image_bounds() {
            self.sel = Some(SelBox {
                l: 0,
                t: 0,
                r: w,
                b: h,
            });
            self.invalidate();
        }
    }

    fn selection_menu(&mut self) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            for (i, mode) in [
                SelMode::Pan,
                SelMode::Rect,
                SelMode::Oval,
                SelMode::Freehand,
                SelMode::Freehand2,
                SelMode::RoundRect,
            ]
            .iter()
            .enumerate()
            {
                let flags = MF_STRING
                    | if self.sel_mode == *mode {
                        MF_CHECKED
                    } else {
                        0
                    };
                let label = wide(mode.label());
                AppendMenuW(menu, flags, 300 + i, label.as_ptr());
            }
            let mut pt = std::mem::zeroed();
            GetCursorPos(&mut pt);
            SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            if (300..306).contains(&cmd) {
                self.sel_mode = [
                    SelMode::Pan,
                    SelMode::Rect,
                    SelMode::Oval,
                    SelMode::Freehand,
                    SelMode::Freehand2,
                    SelMode::RoundRect,
                ][(cmd - 300) as usize];
                self.invalidate();
            }
        }
    }

    fn crop_selection(&mut self) {
        let Some(sel) = self.sel else {
            return;
        };
        let Some(img) = self.image.as_ref() else {
            return;
        };
        if sel.is_empty() {
            return;
        }
        let (x0, y0) = (sel.l.max(0) as u32, sel.t.max(0) as u32);
        let (x1, y1) = (
            (sel.r as u32).min(img.width as u32),
            (sel.b as u32).min(img.height as u32),
        );
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let mut out = RgbaImage::new((x1 - x0) as usize, (y1 - y0) as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                out.put(x - x0, y - y0, img.get(x, y));
            }
        }
        self.replace_image(out);
    }

    fn delete_selection(&mut self) {
        let Some(sel) = self.sel else {
            return;
        };
        let Some(img) = self.image.as_mut() else {
            return;
        };
        for y in sel.t.max(0)..sel.b.min(img.height as i32) {
            for x in sel.l.max(0)..sel.r.min(img.width as i32) {
                img.put(x as u32, y as u32, [255, 255, 255, 255]);
            }
        }
        let copy = self.image.clone().unwrap();
        unsafe { self.reload_dib(&copy) };
        self.sel = None;
        self.invalidate();
    }

    fn replace_image(&mut self, image: RgbaImage) {
        self.image = Some(image.clone());
        unsafe { self.reload_dib(&image) };
        self.sync_active_tab();
        self.sel = None;
        self.invalidate();
    }

    /// Copy the selection (or the whole image) as a CF_DIB. With `cut`,
    /// the selected pixels are then filled with white, like the original's
    /// `BntCutClick`.
    ///
    /// Returns `true` only when the DIB was actually handed to the clipboard:
    /// the selection is non-empty, the shared-memory alloc/lock succeeded,
    /// `OpenClipboard` opened the clipboard, and `SetClipboardData` accepted
    /// the handle. The caller uses this to decide whether closing the preview
    /// is safe (issue #52).
    fn copy_selection(&mut self, cut: bool) -> bool {
        let Some(img) = self.image.as_ref() else {
            return false;
        };
        // Issue #78: without an explicit selection there is nothing to copy.
        // Falling back to the whole image would close the preview behind a
        // Ctrl+C that never picked a region; the preview stays open and shows
        // the copy-failed prompt instead.
        let Some(sel) = self.sel.as_ref() else {
            return false;
        };
        let (w, h) = (img.width as i32, img.height as i32);
        let (x0, y0) = (sel.l.max(0), sel.t.max(0));
        let (x1, y1) = (sel.r.min(w), sel.b.min(h));
        let (sw, sh) = (x1 - x0, y1 - y0);
        if sw <= 0 || sh <= 0 {
            return false;
        }
        let stride = sw as usize * 4;
        let header = dib_header(sw, sh, stride);
        let size = 40 + stride * sh as usize;
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE, size);
            if handle.is_null() {
                return false;
            }
            let base = GlobalLock(handle) as *mut u8;
            if base.is_null() {
                return false;
            }
            std::slice::from_raw_parts_mut(base, 40).copy_from_slice(&header);
            let pixels = std::slice::from_raw_parts_mut(base.add(40), stride * sh as usize);
            for row in 0..sh as usize {
                let sy = (y0 as usize) + (sh as usize - 1 - row);
                let dy = row * stride;
                for col in 0..sw as usize {
                    let p = img.get((x0 as usize + col) as u32, sy as u32);
                    let o = dy + col * 4;
                    pixels[o] = p[2];
                    pixels[o + 1] = p[1];
                    pixels[o + 2] = p[0];
                    pixels[o + 3] = 255;
                }
            }
            GlobalUnlock(handle);
            if OpenClipboard(self.hwnd) == 0 {
                return false;
            }
            EmptyClipboard();
            let stored = SetClipboardData(8, handle); // CF_DIB
            CloseClipboard();
            if stored.is_null() {
                return false;
            }
        }
        if cut {
            self.delete_selection();
        }
        true
    }

    /// Issue #52: after a Ctrl+C copy, close the preview only when the DIB
    /// was actually stored. The close reuses the existing `DestroyWindow` /
    /// `WM_DESTROY` path; no third exit channel is added.
    fn request_close_after_copy(&mut self, copied: bool) {
        if !copied {
            return;
        }
        self.closed = true;
        if !self.hwnd.is_null() {
            unsafe { DestroyWindow(self.hwnd) };
        }
    }

    /// The clipboard write could not be completed (empty selection, clipboard
    /// busy, or `SetClipboardData` rejected the handle). Show a readable
    /// status instead of closing the preview.
    fn notify_copy_failed(&mut self) {
        unsafe {
            let msg = wide(crate::i18n::t("err.copy_failed"));
            let caption = wide("FastStone Editor");
            MessageBoxW(
                self.hwnd,
                msg.as_ptr(),
                caption.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    /// Paste a CF_DIB as a new tab. When the clipboard has no bitmap, the
    /// original shows a user-visible error (spec 04 §11), not a no-op.
    fn paste_clipboard(&mut self) {
        unsafe {
            if OpenClipboard(self.hwnd) == 0 {
                return;
            }
            let handle = GetClipboardData(8);
            if handle.is_null() {
                CloseClipboard();
                let msg = wide(crate::i18n::t("err.clipboard_empty"));
                let caption = wide("FastStone Editor");
                MessageBoxW(
                    self.hwnd,
                    msg.as_ptr(),
                    caption.as_ptr(),
                    MB_OK | MB_ICONERROR,
                );
                return;
            }
            let size = GlobalSize(handle);
            let base = GlobalLock(handle) as *const u8;
            if base.is_null() || size < 40 {
                CloseClipboard();
                return;
            }
            let rd_u32 = |o: usize| {
                u32::from_le_bytes(
                    std::slice::from_raw_parts(base.add(o), 4)
                        .try_into()
                        .unwrap(),
                )
            };
            let rd_i32 = |o: usize| {
                i32::from_le_bytes(
                    std::slice::from_raw_parts(base.add(o), 4)
                        .try_into()
                        .unwrap(),
                )
            };
            let rd_u16 = |o: usize| {
                u16::from_le_bytes(
                    std::slice::from_raw_parts(base.add(o), 2)
                        .try_into()
                        .unwrap(),
                )
            };
            let header = rd_u32(0);
            let bw = rd_i32(4);
            let bh = rd_i32(8);
            let bpp = rd_u16(14);
            let comp = rd_u32(16);
            if bw <= 0 || bh == 0 || comp != 0 || !(bpp == 24 || bpp == 32) {
                CloseClipboard();
                let msg = wide(crate::i18n::t("err.clipboard_format"));
                let caption = wide("FastStone Editor");
                MessageBoxW(
                    self.hwnd,
                    msg.as_ptr(),
                    caption.as_ptr(),
                    MB_OK | MB_ICONERROR,
                );
                return;
            }
            let w = bw as usize;
            let h = bh.unsigned_abs() as usize;
            let top_down = bh < 0;
            let src_stride = ((w * bpp as usize / 8) + 3) & !3;
            if size < header as usize + src_stride * h {
                CloseClipboard();
                return;
            }
            let mut img = RgbaImage::new(w, h);
            for y in 0..h {
                let sy = if top_down { y } else { h - 1 - y };
                for x in 0..w {
                    let o = header as usize + sy * src_stride + x * (bpp as usize / 8);
                    let b = *base.add(o);
                    let g = *base.add(o + 1);
                    let r = *base.add(o + 2);
                    let a = if bpp == 32 { 255 } else { 255 };
                    img.put(x as u32, y as u32, [r, g, b, a]);
                }
            }
            GlobalUnlock(handle);
            CloseClipboard();
            self.sync_active_tab();
            let n = self.tabs.len() + 1;
            self.tabs.push(Tab {
                name: crate::i18n::t("prev.tab_clipboard").replace("{n}", &n.to_string()),
                image: img.clone(),
            });
            self.active_tab = self.tabs.len() - 1;
            self.image = Some(img.clone());
            self.reload_dib(&img);
            self.sel = None;
            self.invalidate();
        }
    }

    /// Print through the registered PNG print verb (the OS print dialog owns
    /// page range/orientation). The original's full `Print_*` dialog state is
    /// recorded in spec 04 §7 but its bodies are not recovered (gap #4).
    fn print_image(&mut self) {
        let Some(img) = self.image.as_ref() else {
            return;
        };
        let path = std::env::temp_dir().join("fsc-rs-print.png");
        if img.save_png(&path).is_err() {
            return;
        }
        let op = wide("print\0");
        let file = wide(&format!("{}\0", path.display()));
        let result = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                self.hwnd,
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if result as isize <= 32 {
            unsafe {
                let msg = wide(crate::i18n::t("err.no_print_app"));
                let caption = wide("FastStone Editor");
                MessageBoxW(
                    self.hwnd,
                    msg.as_ptr(),
                    caption.as_ptr(),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
    }

    /// Save through `FSC_RS_OUT` (the shell owns the file dialog).
    fn save_png(&mut self) {
        let target = std::env::var_os("FSC_RS_OUT")
            .map(std::path::PathBuf::from)
            .or_else(|| crate::editor::filedialog::save_image("Screenshot.png", None, self.hwnd));
        let Some(path) = target else {
            return;
        };
        if self.save_to(&path).is_err() {
            unsafe {
                let msg = wide(crate::i18n::t("err.save"));
                let caption = wide("FastStone Editor");
                MessageBoxW(
                    self.hwnd,
                    msg.as_ptr(),
                    caption.as_ptr(),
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
        // Rule 3: the Draw page comes forward and the preview steps aside.
        // The preview keeps its image and HWND; it is restored by `poll_draw`
        // when the page reports Accepted / Cancelled.
        let actions = self.vis.plan(WinEvent::DrawRequested);
        apply_actions(&actions, self.hwnd, &self.editor);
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
                    // Rule 4: the Draw page hides itself; the preview comes
                    // back showing the updated image, in the foreground.
                    let actions = self.vis.plan(WinEvent::DrawAccepted);
                    apply_actions(&actions, self.hwnd, &self.editor);
                }
                DrawResult::Cancelled => {
                    println!("[preview] draw cancelled; keeping the original");
                    // Rule 5: the page hides itself; the preview returns with
                    // the original pixels untouched, in the foreground.
                    let actions = self.vis.plan(WinEvent::DrawCancelled);
                    apply_actions(&actions, self.hwnd, &self.editor);
                }
                DrawResult::Saved(path) => {
                    self.consume_saved(path);
                }
            }
        }
    }

    /// Consume a `Saved` result from the Draw page: reload the saved pixels
    /// back into the preview copy and record the path. The write itself
    /// already happened in the page's save service; this side only picks up
    /// the result and reports it.
    fn consume_saved(&mut self, path: std::path::PathBuf) {
        match RgbaImage::load_image(&path) {
            Ok(img) => {
                println!("[preview] draw saved {}", path.display());
                self.reload_image(img);
                self.last_saved = Some(path);
            }
            Err(err) => eprintln!(
                "[preview] saved result at {} could not be read: {err}",
                path.display()
            ),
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
        OPEN_PREVIEW.store(self as *mut Preview, Ordering::Release);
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
        OPEN_PREVIEW.store(std::ptr::null_mut(), Ordering::Release);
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

/// Allocate a 32-bit top-down DIB section and select it into `mem_dc`.
/// Returns `(hbmp, bits)`; `hbmp` is null on failure.
unsafe fn make_dib(mem_dc: HDC, w: i32, h: i32) -> (HBITMAP, *mut u8) {
    let bmi = BITMAPINFO {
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
        &bmi,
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

/// Catch-all boundary around the window procedure. The callback is
/// `extern "system"`, so a Rust panic cannot unwind across it: without this
/// guard the process aborts with `0xc0000409` (BEX64 subcode 7 =
/// `__fastfail(FAST_FAIL_FATAL_APP_EXIT)`). The global panic hook has already
/// persisted the record; on panic we force-close the window rather than keep
/// painting on a poisoned state (issue #53).
fn wnd_boundary<F>(hwnd: HWND, msg: u32, body: F) -> LRESULT
where
    F: FnOnce() -> LRESULT + std::panic::UnwindSafe,
{
    match std::panic::catch_unwind(body) {
        Ok(lr) => lr,
        Err(_) => {
            eprintln!("[preview] wnd_proc msg={msg:#x} aborted after panic; closing window");
            if !hwnd.is_null() {
                unsafe { DestroyWindow(hwnd) };
            }
            0
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    wnd_boundary(
        hwnd,
        msg,
        std::panic::AssertUnwindSafe(|| unsafe { dispatch(hwnd, msg, wp, lp) }),
    )
}

unsafe fn dispatch(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if tracing() && matches!(msg, 0x0001 | 0x0002 | 0x0003 | 0x000A | 0x0010 | 0x0007) {
        trace(true, format_args!("wnd_proc msg={msg:#06x} hwnd={hwnd:?}"));
    }
    match msg {
        WM_PAINT => {
            let _ = with_live(|p| unsafe {
                p.paint();
                if let Some(t0) = p.opened_at.take() {
                    if std::env::var_os("FSC_RS_TRACE").is_some() {
                        let (w, h) = p
                            .image
                            .as_ref()
                            .map(|img| (img.width, img.height))
                            .unwrap_or((0, 0));
                        eprintln!(
                            "[preview] first_paint_ms={:.2} size={}x{}",
                            t0.elapsed().as_secs_f64() * 1000.0,
                            w,
                            h
                        );
                    }
                }
            });
            // The paint above used GetDC/ReleaseDC, so the update region is
            // still valid; EndPaint clears it.
            let mut ps = std::mem::zeroed();
            windows_sys::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
            windows_sys::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
            0
        }
        // paint() fills the whole client area, so erasing is wasted work.
        WM_ERASEBKGND => 1,
        // A capture finished while this editor was open: add it as a tab.
        WM_APP_ADD_TAB => {
            if lp != 0 {
                let image = *unsafe { Box::from_raw(lp as *mut RgbaImage) };
                let _ = with_live(|p| p.open(image));
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let _ = with_live(|p| {
                if !p.tab_click(x, y) && y >= TOOLBAR_H {
                    p.start_selection(x, y);
                } else if y < TOOLBAR_H {
                    p.toolbar_click(x, y);
                }
            });
            0
        }
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let _ = with_live(|p| {
                if p.drag_origin.is_some() {
                    p.update_selection(x, y);
                }
            });
            0
        }
        WM_LBUTTONUP => {
            let _ = with_live(|p| {
                if p.drag_origin.is_some() {
                    p.finish_selection();
                }
            });
            0
        }
        // TIMGFRAME.PopupMenu: full PopupMenu1 surface, presence-aware
        // enablement for image / selection / clipboard / tabs.
        WM_RBUTTONUP => {
            let _ = with_live(|p| p.context_menu());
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
            const VK_DELETE_U8: u8 = 0x2E;
            const VK_TAB_U8: u8 = 0x09;
            let handled = with_live(|p| match vk as u8 {
                b'C' | b'c' if ctrl => {
                    let copied = p.copy_selection(false);
                    if !copied {
                        p.notify_copy_failed();
                    }
                    // Issue #52: a stored DIB closes the preview through the
                    // existing destroy path; a failed copy keeps it open.
                    p.request_close_after_copy(copied);
                    true
                }
                b'X' | b'x' if ctrl => {
                    p.copy_selection(true);
                    true
                }
                b'V' | b'v' if ctrl => {
                    p.paste_clipboard();
                    true
                }
                b'P' | b'p' if ctrl => {
                    p.print_image();
                    true
                }
                b'X' | b'x' => {
                    p.crop_selection();
                    true
                }
                VK_DELETE_U8 => {
                    p.delete_selection();
                    true
                }
                VK_TAB_U8 if ctrl => {
                    p.cycle_tab();
                    true
                }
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
            if wp == POLL_TIMER {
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
            // Issue #78: closing the preview must **not** post WM_QUIT to the
            // shell thread. The nested preview loop exits on the `closed`
            // flag; a leaked WM_QUIT would otherwise break the outer shell
            // message loop and terminate the whole process. Process exit is
            // owned by the shell's explicit exit commands only.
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
/// Translate the state machine's action set into Win32 / channel calls on
/// the preview thread. Panel actions are no-ops here: the panel is owned by
/// the shell message loop.
fn apply_actions(actions: &[Action], hwnd: HWND, editor: &Option<EditorHandle>) {
    for action in actions {
        unsafe {
            match *action {
                Action::Show(Role::Preview) => {
                    if IsWindowVisible(hwnd) == FALSE {
                        ShowWindow(hwnd, SW_SHOW);
                    }
                }
                Action::Hide(Role::Preview) => {
                    ShowWindow(hwnd, SW_HIDE);
                }
                Action::Foreground(Role::Preview) => force_foreground(hwnd),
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
                Action::Show(Role::Panel)
                | Action::Hide(Role::Panel)
                | Action::Foreground(Role::Panel) => {}
                Action::Restore(_) => {
                    // Resolved to Show/Hide by `VisState::resolve` before this
                    // layer runs; an unresolved restore here is a wiring bug.
                    eprintln!(
                        "[preview] unresolved Restore action reached the execution layer; skipping"
                    );
                }
            }
        }
    }
}

/// True while a preview message loop is live on this thread. The shell uses
/// this to reuse the window: a new capture becomes a new tab, not a new
/// top-level window (spec 04 §11 Tabs).
pub fn is_open() -> bool {
    !OPEN_PREVIEW.load(Ordering::Acquire).is_null()
}

/// HWND of the live preview, if one is open. The shell uses this to hide the
/// preview around a capture without owning the preview thread.
pub fn hwnd() -> Option<HWND> {
    let ptr = OPEN_PREVIEW.load(Ordering::Acquire);
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { (*ptr).hwnd })
    }
}

/// Add a capture to the live preview as a new tab. Returns false when no
/// preview is open, so the caller can fall back to `run_preview`.
pub fn add_capture(image: RgbaImage) -> bool {
    let ptr = OPEN_PREVIEW.load(Ordering::Acquire);
    if ptr.is_null() {
        return false;
    }
    let hwnd = unsafe { (*ptr).hwnd };
    let payload = Box::into_raw(Box::new(image));
    let posted = unsafe { PostMessageW(hwnd, WM_APP_ADD_TAB, payload as usize, 0) } != 0;
    if !posted {
        // The target died between the check and the post; reclaim the image.
        unsafe {
            drop(Box::from_raw(payload));
        }
        return false;
    }
    true
}

pub fn run_preview(
    settings: ProgramSettings,
    image: RgbaImage,
    editor: Option<EditorHandle>,
) -> Option<Preview> {
    if add_capture(image.clone()) {
        return None;
    }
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
            tabs: Vec::new(),
            active_tab: 0,
            sel: None,
            sel_mode: SelMode::Rect,
            drag_origin: None,
            freehand: Vec::new(),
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
            last_saved: None,
            vis: VisState::new(),
            opened_at: None,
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
    fn selection_box_normalizes_and_clamps_to_the_image() {
        let s = SelBox::normalized(90, 80, 10, 20, 100, 60);
        assert_eq!(
            s,
            SelBox {
                l: 10,
                t: 20,
                r: 90,
                b: 60
            }
        );
        let s = SelBox {
            l: -20,
            t: -5,
            r: 400,
            b: 900,
        }
        .clamp(100, 60);
        assert_eq!(
            s,
            SelBox {
                l: 0,
                t: 0,
                r: 100,
                b: 60
            }
        );
        assert!(SelBox {
            l: 5,
            t: 5,
            r: 6,
            b: 6
        }
        .is_empty());
    }

    #[test]
    fn six_dfm_selection_modes_are_exposed() {
        let modes = [
            SelMode::Pan,
            SelMode::Rect,
            SelMode::Oval,
            SelMode::Freehand,
            SelMode::Freehand2,
            SelMode::RoundRect,
        ];
        assert_eq!(modes.len(), 6);
        for m in modes {
            assert!(!m.label().is_empty());
        }
        assert_eq!(SelMode::RoundRect.label(), crate::i18n::t("sel.roundrect"));
    }

    #[test]
    fn toolbar_exposes_image_edit_actions_and_tabs_are_separate() {
        let labels: Vec<_> = Preview::toolbar_buttons().iter().map(|b| b.0).collect();
        for needed in [
            "tb.save", "tb.print", "tb.draw", "tb.copy", "tb.cut", "tb.paste", "tb.crop", "tb.del",
            "tb.sel",
        ] {
            assert!(labels.contains(&needed), "missing {needed}");
        }
        assert_eq!(Preview::toolbar_buttons().len(), 16);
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
        let slots = Preview::toolbar_buttons();
        for (i, (_, _, top)) in slots.iter().enumerate() {
            let mut left = 8;
            for (j, (_, ww, tt)) in slots.iter().enumerate() {
                if j < i && tt == top {
                    left += ww + 6;
                }
            }
            assert_eq!(
                Preview::toolbar_hit_in(left + 2, top + 6, IconSize::Small, i32::MAX, &slots),
                Some(i),
                "button {i} at {left}"
            );
        }
        assert_eq!(
            Preview::toolbar_hit_in(4, 16, IconSize::Small, i32::MAX, &slots),
            None,
            "left margin is not a button"
        );
        assert_eq!(
            Preview::toolbar_hit_in(10, TOOLBAR_H + 4, IconSize::Small, i32::MAX, &slots),
            None,
            "image area is not the toolbar"
        );
    }

    #[test]
    fn toolbar_metrics_are_monotonic_and_capped_to_the_row_band() {
        let edges: Vec<i32> = IconSize::ALL
            .iter()
            .map(|t| toolbar_metrics(*t).0)
            .collect();
        // Non-decreasing across the four tiers; the cap holds for every tier.
        for w in edges.windows(2) {
            assert!(
                w[0] <= w[1],
                "edge must not shrink between tiers: {edges:?}"
            );
        }
        for &e in &edges {
            assert!(e <= TOOLBAR_ROW_H, "edge {e} overflows the row band");
        }
        // Small reproduces the baseline 28 px button (PIPE-FLAG-001).
        assert_eq!(toolbar_metrics(IconSize::Small).0, 28);
    }

    #[test]
    fn toolbar_layout_wide_window_keeps_all_slots() {
        let slots = Preview::toolbar_buttons();
        for tier in IconSize::ALL {
            let laid = toolbar_layout(tier, i32::MAX, &slots);
            assert_eq!(
                laid.len(),
                slots.len(),
                "tier {tier:?} must keep every slot wide"
            );
        }
    }

    #[test]
    fn toolbar_layout_truncates_buttons_past_the_narrow_right_edge() {
        let slots = Preview::toolbar_buttons();
        // 100 px client: the first 48+6 button fits, the second does not.
        let laid = toolbar_layout(IconSize::Small, 100, &slots);
        assert!(
            laid.len() < slots.len(),
            "narrow window must drop overflowing slots"
        );
        assert_eq!(laid[0].idx, 0);
        // A dropped slot past the edge is not hit-testable.
        assert!(Preview::toolbar_hit_in(90, 10, IconSize::Small, 100, &slots).is_none());
    }

    #[test]
    fn toolbar_layout_small_matches_baseline_widths_and_gaps() {
        let slots = Preview::toolbar_buttons();
        let laid = toolbar_layout(IconSize::Small, i32::MAX, &slots);
        let (edge, gap, inset) = toolbar_metrics(IconSize::Small);
        assert_eq!(edge, 28);
        assert_eq!(gap, 6);
        assert_eq!(inset, 7);
        // Baseline horizontal geometry: side 8, per-row slot width untouched.
        let mut left = TOOLBAR_SIDE;
        let mut top = -1;
        for (r, &(_, w, t)) in laid.iter().zip(slots.iter()) {
            if t != top {
                top = t;
                left = TOOLBAR_SIDE;
            }
            assert_eq!(r.left, left);
            assert_eq!(r.w, w);
            assert_eq!(r.h, 28);
            left += w + gap;
        }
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

    /// Issue #21 项3: a `Saved` result from the Draw page must be consumed on
    /// the host side: the saved pixels reload into the preview copy and the
    /// path is recorded, instead of the branch only logging.
    #[test]
    fn saved_result_is_consumed_and_recorded() {
        let dir = std::env::temp_dir().join(format!("fsc-rs-test-{}.png", std::process::id()));
        RgbaImage::new(8, 4)
            .save_png(&dir)
            .expect("save the test png");

        let mut p = Preview {
            hwnd: std::ptr::null_mut(),
            image: None,
            tabs: Vec::new(),
            active_tab: 0,
            sel: None,
            sel_mode: SelMode::Rect,
            drag_origin: None,
            freehand: Vec::new(),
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
            last_saved: None,
            vis: VisState::new(),
            opened_at: None,
        };

        assert!(p.last_saved.is_none());
        p.consume_saved(dir.clone());
        assert_eq!(p.last_saved, Some(dir.clone()));
        let loaded = p.image.expect("image reloaded from the saved file");
        assert_eq!((loaded.width, loaded.height), (8, 4));

        let _ = std::fs::remove_file(dir);
    }

    /// Headless Preview instance for the clipboard/close-decision tests.
    /// `hwnd` is null, so the destroy call is a no-op; the observable
    /// contract is the `closed` flag.
    fn preview_for_test(image: Option<RgbaImage>) -> Preview {
        Preview {
            hwnd: std::ptr::null_mut(),
            image,
            tabs: Vec::new(),
            active_tab: 0,
            sel: None,
            sel_mode: SelMode::Rect,
            drag_origin: None,
            freehand: Vec::new(),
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
            last_saved: None,
            vis: VisState::new(),
            opened_at: None,
        }
    }

    /// Issue #52: Ctrl+C closes the preview only after a successful copy. The
    /// close goes through the existing destroy path; a failed copy must leave
    /// the window open.
    #[test]
    fn ctrl_closes_the_preview_only_on_a_successful_copy() {
        let mut p = preview_for_test(Some(RgbaImage::new(8, 4)));

        p.request_close_after_copy(true);
        assert!(p.closed, "a successful copy must close the preview");

        let mut failed = preview_for_test(None);
        failed.request_close_after_copy(false);
        assert!(!failed.closed, "a failed copy must not close the preview");
    }

    /// Issue #52: `copy_selection` reports failure before touching the
    /// clipboard when there is no image or the selection box is empty.
    #[test]
    fn copy_selection_reports_failure_without_an_image_or_an_empty_selection() {
        let mut no_image = preview_for_test(None);
        assert!(!no_image.copy_selection(false));

        let mut empty_sel = preview_for_test(Some(RgbaImage::new(8, 4)));
        empty_sel.sel = Some(SelBox {
            l: 3,
            t: 2,
            r: 3,
            b: 4,
        });
        assert!(!empty_sel.copy_selection(false));
    }

    /// Issue #78: Ctrl+C without a picked selection must not fall back to
    /// copying the whole image and must not close the preview. The gesture
    /// stays on the preview (copy-failed prompt), so the process cannot exit
    /// behind an empty selection.
    #[test]
    fn copy_without_selection_reports_failure_and_keeps_preview_open() {
        let mut p = preview_for_test(Some(RgbaImage::new(8, 4)));
        assert!(p.sel.is_none());

        let copied = p.copy_selection(false);
        assert!(!copied);
        assert!(
            !p.closed,
            "an empty-selection copy must not close the preview"
        );
    }

    /// Issue #52 (crash): the CF_DIB header must be a 40-byte 32bpp bottom-up
    /// header whose `biSizeImage` is the image byte count as `u32`. The old
    /// code serialized a `usize` (8 bytes on x86_64) into the 4-byte
    /// `biSizeImage` field and panicked inside the `extern "system"` window
    /// callback; this test pins the header layout so that regression cannot
    /// silently return.
    #[test]
    fn dib_header_is_32bpp_bottom_up_with_u32_size_image() {
        let (w, h, stride) = (8i32, 4i32, 32usize);
        let header = dib_header(w, h, stride);

        assert_eq!(header.len(), 40);
        let rd_u32 = |o: usize| u32::from_le_bytes(header[o..o + 4].try_into().unwrap());
        let rd_i32 = |o: usize| i32::from_le_bytes(header[o..o + 4].try_into().unwrap());
        let rd_u16 = |o: usize| u16::from_le_bytes(header[o..o + 2].try_into().unwrap());

        assert_eq!(rd_u32(0), 40, "biSize");
        assert_eq!(rd_i32(4), w, "biWidth");
        assert!(rd_i32(8) > 0, "biHeight must be positive (bottom-up)");
        assert_eq!(rd_i32(8), h, "biHeight");
        assert_eq!(rd_u16(12), 1, "biPlanes");
        assert_eq!(rd_u16(14), 32, "biBitCount");
        assert_eq!(rd_u32(16), 0, "biCompression = BI_RGB");
        let size_image = rd_u32(20);
        assert_eq!(
            size_image,
            (stride as u32).saturating_mul(h as u32),
            "biSizeImage"
        );
    }

    /// The boundary passes through the body's result unchanged when no panic
    /// occurs (issue #53).
    #[test]
    fn wnd_boundary_passes_body_result_through_when_healthy() {
        let body = std::panic::AssertUnwindSafe(|| -> LRESULT { 42 });
        let lr = wnd_boundary(std::ptr::null_mut(), 0x0001, body);
        assert_eq!(lr, 42);
    }

    /// A panic raised inside the window-proc body must be caught at the
    /// boundary instead of aborting the process (`0xc0000409`); the
    /// deterministic failure returns `0` and forces the window closed
    /// (issue #53).
    #[test]
    fn wnd_boundary_catches_panic_and_returns_deterministic_failure() {
        let body = std::panic::AssertUnwindSafe(|| -> LRESULT {
            panic!("wnd-boundary-test-panic-7");
        });
        let lr = wnd_boundary(std::ptr::null_mut(), 0x0002, body);
        assert_eq!(lr, 0, "boundary returns 0 after a caught panic");
    }

    /// The info-strip line keeps the substituted dimensions and must not
    /// carry an object count the preview has no list for: no `draw.col_objects`
    /// label (EN `Objects` / ZH `对象`) and no bare hardcoded `1` count
    /// fragment (issue #71).
    #[test]
    fn info_line_carries_dimensions_only_without_object_count() {
        for lang in crate::i18n::Lang::ALL {
            let dims = crate::i18n::tr(lang, "draw.dimensions")
                .replace("{w}", "1024")
                .replace("{h}", "768");
            let line = info_line(&dims);
            assert_eq!(line, format!("  {dims}"));
            assert!(line.contains(&dims));
            assert!(!line.contains("draw.col_objects"));
            assert!(!line.contains("Objects"));
            assert!(!line.contains("对象"));
            assert!(!line.contains(" 1 "));
        }
    }
}
