//! Freehand polygon region capture (spec 01 / WP-CAP-3).
//!
//! Flow: freeze the virtual desktop into a 24-bit DIB -> show a fullscreen
//! borderless topmost overlay -> user drags a freehand polygon path (live red
//! outline; Esc or right-click cancels) -> on mouse-up crop the polygon's
//! bounding box from the clean frozen master DIB and mask pixels outside the
//! polygon to white (`[255, 255, 255]` BGR).

use std::cell::UnsafeCell;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreatePen, CreateSolidBrush, DeleteObject, EndPaint, FillRect,
    InvalidateRect, Polyline, SelectObject, SetBkMode, SetTextColor, TextOutW, PAINTSTRUCT,
    PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN,
    VK_RIGHT, VK_SPACE, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    LoadCursorW, PostMessageW, RegisterClassExW, SetCursor, SetForegroundWindow, ShowWindow,
    TranslateMessage, CS_DBLCLKS, IDC_CROSS, SW_SHOW, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL, WM_PAINT,
    WM_RBUTTONDOWN, WM_SETCURSOR, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::capture::a11y::{self, StatusAnnouncer};
use crate::capture::freeze::{DesktopRect, FrozenDesktop};
use crate::capture::overlay::CaptureResult;
use crate::config::ProgramSettings;
use crate::win32_gdi::DibSection;

/// Outline pen colour: bright red (`BGR = 0x000000FF` -> `RGB(255, 0, 0)`).
const OUTLINE_COLOR: u32 = 0x000000FF;
/// Closing segment preview colour: darker red.
const CLOSE_LINE_COLOR: u32 = 0x000080FF;
/// Minimum squared pixel distance between consecutive recorded polygon vertices.
const MIN_STEP_SQ: i32 = 4;
/// Squared radius for closing a click-placed polygon by clicking near the first vertex.
const CLOSE_SNAP_SQ: i32 = 64;
/// Backdrop colour outside the polygon in BGR order (white).
const BACKDROP_BGR: [u8; 3] = [255, 255, 255];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PolygonAction {
    None,
    Repaint,
    VertexAdded(usize),
    VertexRemoved(usize),
    Accept,
}

/// Pure polygon input state machine supporting both continuous drag and
/// single-click / keyboard vertex placement (WCAG 2.2 SC 2.1.1 / SC 2.5.1 / SC 2.5.7).
#[derive(Debug, Default)]
struct PolygonBuilder {
    dragging: bool,
    drag_moved: bool,
    click_mode: bool,
    press_pos: (i32, i32),
    cursor: (i32, i32),
    points: Vec<(i32, i32)>,
}

impl PolygonBuilder {
    fn new(cursor: (i32, i32)) -> Self {
        Self {
            dragging: false,
            drag_moved: false,
            click_mode: false,
            press_pos: cursor,
            cursor,
            points: Vec::with_capacity(256),
        }
    }

    fn pointer_down(&mut self, x: i32, y: i32) {
        self.cursor = (x, y);
        self.press_pos = (x, y);
        self.dragging = true;
        self.drag_moved = false;
        if !self.click_mode {
            self.points.clear();
            self.points.push((x, y));
        }
    }

    fn pointer_move(&mut self, x: i32, y: i32) -> PolygonAction {
        self.cursor = (x, y);
        if self.dragging {
            let pdx = x - self.press_pos.0;
            let pdy = y - self.press_pos.1;
            if !self.drag_moved && pdx * pdx + pdy * pdy >= MIN_STEP_SQ {
                self.drag_moved = true;
                if self.click_mode {
                    // Transitioning from click-place to continuous drag starts a fresh path.
                    self.click_mode = false;
                    self.points.clear();
                    self.points.push(self.press_pos);
                }
            }
            if self.drag_moved {
                let push = match self.points.last() {
                    Some(&(lx, ly)) => {
                        let dx = x - lx;
                        let dy = y - ly;
                        dx * dx + dy * dy >= MIN_STEP_SQ
                    }
                    None => true,
                };
                if push {
                    self.points.push((x, y));
                    return PolygonAction::Repaint;
                }
            }
            PolygonAction::None
        } else if self.click_mode && !self.points.is_empty() {
            PolygonAction::Repaint
        } else {
            PolygonAction::None
        }
    }

    fn pointer_up(&mut self, x: i32, y: i32) -> PolygonAction {
        self.cursor = (x, y);
        if !self.dragging {
            return PolygonAction::None;
        }
        self.dragging = false;
        if self.drag_moved {
            self.drag_moved = false;
            if self.points.last() != Some(&(x, y)) {
                self.points.push((x, y));
            }
            return PolygonAction::Accept;
        }
        // Single-pointer click without drag: close if clicking near the first
        // vertex with >= 3 vertices, otherwise place a new vertex.
        if self.click_mode && self.points.len() >= 3 {
            let (fx, fy) = self.points[0];
            let dx = x - fx;
            let dy = y - fy;
            if dx * dx + dy * dy <= CLOSE_SNAP_SQ {
                return PolygonAction::Accept;
            }
        }
        self.click_mode = true;
        if self.points.last() != Some(&(x, y)) {
            self.points.push((x, y));
        }
        PolygonAction::VertexAdded(self.points.len())
    }

    fn double_click(&mut self) -> PolygonAction {
        if self.points.len() >= 3 {
            self.dragging = false;
            PolygonAction::Accept
        } else {
            PolygonAction::None
        }
    }

    fn place_vertex_at_cursor(&mut self) -> PolygonAction {
        self.click_mode = true;
        let pt = self.cursor;
        if self.points.last() != Some(&pt) {
            self.points.push(pt);
            PolygonAction::VertexAdded(self.points.len())
        } else {
            PolygonAction::None
        }
    }

    fn undo_vertex(&mut self) -> PolygonAction {
        if self.points.pop().is_some() {
            if self.points.is_empty() {
                self.click_mode = false;
            }
            PolygonAction::VertexRemoved(self.points.len())
        } else {
            PolygonAction::None
        }
    }

    fn confirm(&mut self) -> PolygonAction {
        if self.points.len() >= 3 {
            PolygonAction::Accept
        } else {
            PolygonAction::None
        }
    }
}

struct FreehandState {
    hwnd: HWND,
    desktop: DesktopRect,
    master: DibSection,
    work: DibSection,
    dpi: i32,
    builder: PolygonBuilder,
    announcer: StatusAnnouncer,
    result: Option<CaptureResult>,
    done: bool,
}

thread_local! {
    static FREEHAND: UnsafeCell<Option<Box<FreehandState>>> = const { UnsafeCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut FreehandState) -> R) -> Option<R> {
    FREEHAND.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.as_mut().map(|st| f(st))
    })
}

/// Compute the clamped integer bounding box `(min_x, min_y, width, height)` of
/// `points` inside `[0, max_w) x [0, max_h)`. Returns `None` if fewer than 3
/// points are provided or the clamped box has zero area.
pub fn polygon_bbox(points: &[(i32, i32)], max_w: i32, max_h: i32) -> Option<(i32, i32, i32, i32)> {
    if points.len() < 3 || max_w <= 0 || max_h <= 0 {
        return None;
    }
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for &(x, y) in points {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    let x0 = min_x.clamp(0, max_w - 1);
    let y0 = min_y.clamp(0, max_h - 1);
    let x1 = max_x.clamp(0, max_w - 1);
    let y1 = max_y.clamp(0, max_h - 1);
    let w = x1 - x0 + 1;
    let h = y1 - y0 + 1;
    if w <= 1 || h <= 1 {
        return None;
    }
    Some((x0, y0, w, h))
}

/// Even-odd ray-casting test for whether `(px, py)` lies inside `poly`.
pub fn point_in_polygon(px: f64, py: f64, poly: &[(i32, i32)]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let xi = poly[i].0 as f64;
        let yi = poly[i].1 as f64;
        let xj = poly[j].0 as f64;
        let yj = poly[j].1 as f64;
        let intersects = ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Crop the bounding box of `poly` from a 24-bit BGR `master` image and mask
/// every pixel whose centre lies outside `poly` to `backdrop_bgr`.
///
/// Returns `(min_x, min_y, width, height, pixels_bgr)` in image coordinates.
pub fn crop_polygon_bgr(
    master: &[u8],
    stride: usize,
    img_w: i32,
    img_h: i32,
    poly: &[(i32, i32)],
    backdrop_bgr: [u8; 3],
) -> Option<(i32, i32, i32, i32, Vec<u8>)> {
    let (x0, y0, w, h) = polygon_bbox(poly, img_w, img_h)?;
    let required_bytes = (y0 + h - 1) as usize * stride + (x0 + w) as usize * 3;
    if master.len() < required_bytes {
        return None;
    }

    let mut out = vec![0u8; (w as usize) * (h as usize) * 3];
    for row in 0..h {
        let sy = y0 + row;
        let py = sy as f64 + 0.5;
        let src_row = sy as usize * stride;
        let dst_row = row as usize * (w as usize) * 3;
        for col in 0..w {
            let sx = x0 + col;
            let px = sx as f64 + 0.5;
            let dst = dst_row + col as usize * 3;
            if point_in_polygon(px, py, poly) {
                let src = src_row + sx as usize * 3;
                out[dst] = master[src];
                out[dst + 1] = master[src + 1];
                out[dst + 2] = master[src + 2];
            } else {
                out[dst] = backdrop_bgr[0];
                out[dst + 1] = backdrop_bgr[1];
                out[dst + 2] = backdrop_bgr[2];
            }
        }
    }
    Some((x0, y0, w, h, out))
}

fn loword_i16(lp: LPARAM) -> i32 {
    (lp as usize & 0xFFFF) as u16 as i16 as i32
}

fn hiword_i16(lp: LPARAM) -> i32 {
    ((lp as usize >> 16) & 0xFFFF) as u16 as i16 as i32
}

/// Entry point for Freehand Region capture.
/// Returns `Some(CaptureResult)` on accept, `None` on cancel or startup failure.
pub fn run(settings: &ProgramSettings) -> Option<CaptureResult> {
    let include_cursor = settings.display_mouse_cursor.unwrap_or(false);
    let frozen = match FrozenDesktop::grab(include_cursor) {
        Some(f) => f,
        None => {
            crate::capture::note_capture_failure("freehand: freeze desktop snapshot failed");
            return None;
        }
    };
    let desktop = frozen.rect;
    if desktop.width <= 0 || desktop.height <= 0 {
        crate::capture::note_capture_failure("freehand: desktop has zero dimensions");
        return None;
    }

    let (master, work) = unsafe {
        let Some(master) = DibSection::new_24_top_down(desktop.width, desktop.height) else {
            crate::capture::note_capture_failure("freehand: create master DIB failed");
            return None;
        };
        master.copy_rows_from(frozen.bits, frozen.stride);
        let Some(work) = DibSection::new_24_top_down(desktop.width, desktop.height) else {
            crate::capture::note_capture_failure("freehand: create work DIB failed");
            return None;
        };
        work.copy_rows_from(frozen.bits, frozen.stride);
        (master, work)
    };
    drop(frozen);

    let dpi = crate::capture::tips::screen_dpi();
    let class_name = crate::i18n::wide_nul("FSCaptureFreehandOverlay");
    let hinstance = unsafe { GetModuleHandleA(ptr::null()) };
    let wc = WNDCLASSEXW {
        cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_CROSS) },
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: ptr::null_mut(),
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let title = crate::i18n::wide_nul(crate::i18n::t("cmd.freehand_region"));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            desktop.left,
            desktop.top,
            desktop.width,
            desktop.height,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        crate::capture::note_capture_failure("freehand: CreateWindowExW failed");
        return None;
    }

    let mut init_cur = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut init_cur);
    }
    let init_local = (
        (init_cur.x - desktop.left).clamp(0, desktop.width.saturating_sub(1).max(0)),
        (init_cur.y - desktop.top).clamp(0, desktop.height.saturating_sub(1).max(0)),
    );
    let mut announcer = StatusAnnouncer::empty();
    unsafe {
        announcer.attach(hwnd);
    }

    let state = Box::new(FreehandState {
        hwnd,
        desktop,
        master,
        work,
        dpi,
        builder: PolygonBuilder::new(init_local),
        announcer,
        result: None,
        done: false,
    });
    FREEHAND.with(|cell| unsafe { *cell.get() = Some(state) });

    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        InvalidateRect(hwnd, ptr::null(), 0);
    }

    let mut msg = unsafe { mem::zeroed() };
    loop {
        if with_state(|st| st.done).unwrap_or(true) {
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
        if with_state(|st| st.done).unwrap_or(true) {
            break;
        }
    }

    unsafe {
        with_state(|st| st.announcer.detach());
        ReleaseCapture();
        DestroyWindow(hwnd);
    }

    FREEHAND.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.take().and_then(|st| st.result)
    })
}

fn finish_cancel(st: &mut FreehandState) {
    st.result = None;
    st.done = true;
    unsafe {
        PostMessageW(st.hwnd, WM_NULL, 0, 0);
    }
}

fn finish_accept(st: &mut FreehandState) {
    let master_slice = unsafe {
        std::slice::from_raw_parts(
            st.master.bits() as *const u8,
            st.master.stride() * st.desktop.height as usize,
        )
    };
    if let Some((x0, y0, w, h, pixels)) = crop_polygon_bgr(
        master_slice,
        st.master.stride(),
        st.desktop.width,
        st.desktop.height,
        &st.builder.points,
        BACKDROP_BGR,
    ) {
        st.result = Some(CaptureResult {
            left: st.desktop.left + x0,
            top: st.desktop.top + y0,
            width: w,
            height: h,
            pixels,
        });
    } else {
        st.result = None;
    }
    st.done = true;
    unsafe {
        PostMessageW(st.hwnd, WM_NULL, 0, 0);
    }
}

fn paint_overlay(st: &FreehandState) {
    unsafe {
        let mut ps: PAINTSTRUCT = mem::zeroed();
        let hdc = BeginPaint(st.hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }

        // Start from the clean frozen master in the off-screen work DC.
        BitBlt(
            st.work.dc(),
            0,
            0,
            st.desktop.width,
            st.desktop.height,
            st.master.dc(),
            0,
            0,
            SRCCOPY,
        );

        // Draw live freehand outline.
        let pts = &st.builder.points;
        if pts.len() >= 2 {
            let pen_w = if st.dpi >= 192 { 3 } else { 2 };
            let pen = CreatePen(PS_SOLID as i32, pen_w, OUTLINE_COLOR);
            if !pen.is_null() {
                let old_pen = SelectObject(st.work.dc(), pen as _);
                let gdi_pts: Vec<POINT> = pts.iter().map(|&(x, y)| POINT { x, y }).collect();
                Polyline(st.work.dc(), gdi_pts.as_ptr(), gdi_pts.len() as i32);
                SelectObject(st.work.dc(), old_pen);
                DeleteObject(pen as _);
            }
            // Faint closing segment from last point back to first.
            if pts.len() >= 3 {
                let pen = CreatePen(PS_SOLID as i32, 1, CLOSE_LINE_COLOR);
                if !pen.is_null() {
                    let old_pen = SelectObject(st.work.dc(), pen as _);
                    let close_pts = [
                        POINT {
                            x: pts[pts.len() - 1].0,
                            y: pts[pts.len() - 1].1,
                        },
                        POINT {
                            x: pts[0].0,
                            y: pts[0].1,
                        },
                    ];
                    Polyline(st.work.dc(), close_pts.as_ptr(), 2);
                    SelectObject(st.work.dc(), old_pen);
                    DeleteObject(pen as _);
                }
            }
        }
        // In click-place / keyboard mode, draw a live rubber-band segment from
        // the last placed vertex to the current cursor.
        if st.builder.click_mode {
            if let Some(&(lx, ly)) = pts.last() {
                let pen = CreatePen(PS_SOLID as i32, 1, CLOSE_LINE_COLOR);
                if !pen.is_null() {
                    let old_pen = SelectObject(st.work.dc(), pen as _);
                    let seg = [
                        POINT { x: lx, y: ly },
                        POINT {
                            x: st.builder.cursor.0,
                            y: st.builder.cursor.1,
                        },
                    ];
                    Polyline(st.work.dc(), seg.as_ptr(), 2);
                    SelectObject(st.work.dc(), old_pen);
                    DeleteObject(pen as _);
                }
            }
        }

        // Draw compact hint banner at top-left of primary monitor area.
        let banner_h = crate::capture::tips::scale(24, st.dpi);
        let banner_w = crate::capture::tips::scale(520, st.dpi);
        let bg = CreateSolidBrush(0x00242424);
        if !bg.is_null() {
            let r = RECT {
                left: 12,
                top: 12,
                right: 12 + banner_w,
                bottom: 12 + banner_h,
            };
            FillRect(st.work.dc(), &r, bg);
            DeleteObject(bg as _);
        }
        let font = crate::win32_gdi::create_dpi_font(st.dpi, 13, 400, b"Segoe UI\0");
        let old_font = if !font.is_null() {
            SelectObject(st.work.dc(), font as _)
        } else {
            ptr::null_mut()
        };
        SetBkMode(st.work.dc(), TRANSPARENT as i32);
        SetTextColor(st.work.dc(), 0x00FFFFFF);
        let hint = crate::i18n::wide_nul(
            "Freehand: Drag or Click/Space vertices | Backspace: Undo | Enter/DblClick: Capture | Esc: Cancel",
        );
        TextOutW(
            st.work.dc(),
            20,
            12 + crate::capture::tips::scale(4, st.dpi),
            hint.as_ptr(),
            (hint.len() - 1) as i32,
        );
        if !old_font.is_null() {
            SelectObject(st.work.dc(), old_font);
        }
        if !font.is_null() {
            DeleteObject(font as _);
        }

        BitBlt(
            hdc,
            0,
            0,
            st.desktop.width,
            st.desktop.height,
            st.work.dc(),
            0,
            0,
            SRCCOPY,
        );
        EndPaint(st.hwnd, &ps);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(ptr::null_mut(), IDC_CROSS));
            1
        }
        WM_PAINT => {
            with_state(|st| paint_overlay(st));
            0
        }
        WM_LBUTTONDOWN => {
            let x = loword_i16(lp);
            let y = hiword_i16(lp);
            with_state(|st| {
                st.builder.pointer_down(x, y);
                SetCapture(st.hwnd);
                InvalidateRect(st.hwnd, ptr::null(), 0);
            });
            0
        }
        WM_MOUSEMOVE => {
            let x = loword_i16(lp);
            let y = hiword_i16(lp);
            with_state(|st| {
                if st.builder.pointer_move(x, y) == PolygonAction::Repaint {
                    InvalidateRect(st.hwnd, ptr::null(), 0);
                }
            });
            0
        }
        WM_LBUTTONUP => {
            let x = loword_i16(lp);
            let y = hiword_i16(lp);
            with_state(|st| {
                if st.builder.dragging {
                    ReleaseCapture();
                }
                match st.builder.pointer_up(x, y) {
                    PolygonAction::Accept => finish_accept(st),
                    PolygonAction::VertexAdded(n) => {
                        st.announcer
                            .announce_immediate(&format!("Vertex {n} placed"));
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    }
                    PolygonAction::Repaint => {
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    }
                    _ => {}
                }
            });
            0
        }
        WM_LBUTTONDBLCLK => {
            with_state(|st| {
                if st.builder.double_click() == PolygonAction::Accept {
                    finish_accept(st);
                }
            });
            0
        }
        WM_RBUTTONDOWN => {
            with_state(finish_cancel);
            0
        }
        WM_KEYDOWN => {
            let vk = wp as u16;
            let (shift, ctrl) = a11y::current_modifiers();
            match vk {
                VK_ESCAPE => {
                    with_state(finish_cancel);
                }
                VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END => {
                    with_state(|st| {
                        if let Some((nx, ny)) =
                            a11y::move_cursor_by_key(vk, shift, ctrl, st.desktop)
                        {
                            st.builder.cursor = (nx - st.desktop.left, ny - st.desktop.top);
                            InvalidateRect(st.hwnd, ptr::null(), 0);
                        }
                    });
                }
                VK_SPACE => {
                    with_state(|st| {
                        if let PolygonAction::VertexAdded(n) = st.builder.place_vertex_at_cursor() {
                            st.announcer
                                .announce_immediate(&format!("Vertex {n} placed"));
                            InvalidateRect(st.hwnd, ptr::null(), 0);
                        }
                    });
                }
                VK_BACK => {
                    with_state(|st| {
                        if let PolygonAction::VertexRemoved(n) = st.builder.undo_vertex() {
                            st.announcer
                                .announce_immediate(&format!("Vertex removed ({n} remaining)"));
                            InvalidateRect(st.hwnd, ptr::null(), 0);
                        }
                    });
                }
                VK_RETURN => {
                    with_state(|st| {
                        if st.builder.confirm() == PolygonAction::Accept {
                            finish_accept(st);
                        }
                    });
                }
                _ => {}
            }
            0
        }
        WM_CLOSE | WM_DESTROY => {
            with_state(|st| st.done = true);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polygon_bbox_clamps_and_rejects_degenerate() {
        assert_eq!(polygon_bbox(&[(0, 0), (10, 10)], 100, 100), None);
        assert_eq!(
            polygon_bbox(&[(-5, 10), (50, 20), (30, 120)], 100, 100),
            Some((0, 10, 51, 90))
        );
    }

    #[test]
    fn point_in_polygon_triangle_and_square() {
        let sq = [(10, 10), (30, 10), (30, 30), (10, 30)];
        assert!(point_in_polygon(20.0, 20.0, &sq));
        assert!(!point_in_polygon(5.0, 20.0, &sq));
        assert!(!point_in_polygon(35.0, 20.0, &sq));

        let tri = [(0, 0), (20, 0), (10, 20)];
        assert!(point_in_polygon(10.0, 5.0, &tri));
        assert!(!point_in_polygon(1.0, 19.0, &tri));
    }

    #[test]
    fn crop_polygon_bgr_masks_outside_to_backdrop() {
        // 10x10 solid blue image (BGR = [255, 0, 0]), stride = 32 (aligned to 4).
        let w = 10i32;
        let h = 10i32;
        let stride = ((w as usize * 3) + 3) & !3;
        let mut master = vec![0u8; stride * h as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = y * stride + x * 3;
                master[i] = 200; // B
                master[i + 1] = 100; // G
                master[i + 2] = 50; // R
            }
        }
        // Right triangle covering top-left of bbox [2..=6, 2..=6].
        let poly = [(2, 2), (6, 2), (2, 6)];
        let (x0, y0, cw, ch, px) =
            crop_polygon_bgr(&master, stride, w, h, &poly, BACKDROP_BGR).expect("crop");
        assert_eq!((x0, y0, cw, ch), (2, 2, 5, 5));
        assert_eq!(px.len(), 5 * 5 * 3);
        // Pixel (2, 2) -> centre (2.5, 2.5) is inside triangle -> original pixel.
        assert_eq!(&px[0..3], &[200, 100, 50]);
        // Pixel (6, 6) -> local (4, 4), centre (6.5, 6.5) is outside -> backdrop white.
        let br = (4 * 5 + 4) * 3;
        assert_eq!(&px[br..br + 3], &BACKDROP_BGR);
    }

    #[test]
    fn polygon_builder_single_clicks_build_and_close_polygon() {
        let mut b = PolygonBuilder::new((0, 0));
        b.pointer_down(10, 10);
        assert_eq!(b.pointer_up(10, 10), PolygonAction::VertexAdded(1));
        assert!(b.click_mode);

        b.pointer_down(50, 10);
        assert_eq!(b.pointer_up(50, 10), PolygonAction::VertexAdded(2));

        b.pointer_down(30, 50);
        assert_eq!(b.pointer_up(30, 50), PolygonAction::VertexAdded(3));

        // Clicking near the first vertex closes and accepts.
        b.pointer_down(11, 11);
        assert_eq!(b.pointer_up(11, 11), PolygonAction::Accept);
        assert_eq!(b.points, vec![(10, 10), (50, 10), (30, 50)]);
    }

    #[test]
    fn polygon_builder_keyboard_places_undoes_and_confirms() {
        let mut b = PolygonBuilder::new((10, 10));
        assert_eq!(b.place_vertex_at_cursor(), PolygonAction::VertexAdded(1));
        b.cursor = (60, 10);
        assert_eq!(b.place_vertex_at_cursor(), PolygonAction::VertexAdded(2));
        assert_eq!(b.confirm(), PolygonAction::None); // < 3 vertices

        b.cursor = (60, 60);
        assert_eq!(b.place_vertex_at_cursor(), PolygonAction::VertexAdded(3));
        assert_eq!(b.undo_vertex(), PolygonAction::VertexRemoved(2));

        b.cursor = (30, 50);
        assert_eq!(b.place_vertex_at_cursor(), PolygonAction::VertexAdded(3));
        assert_eq!(b.confirm(), PolygonAction::Accept);
        assert_eq!(b.points, vec![(10, 10), (60, 10), (30, 50)]);
    }

    #[test]
    fn polygon_builder_continuous_drag_still_accepts_on_release() {
        let mut b = PolygonBuilder::new((0, 0));
        b.pointer_down(10, 10);
        assert_eq!(b.pointer_move(30, 10), PolygonAction::Repaint);
        assert_eq!(b.pointer_move(30, 30), PolygonAction::Repaint);
        assert_eq!(b.pointer_up(10, 30), PolygonAction::Accept);
        assert!(b.points.len() >= 4);
    }
}
