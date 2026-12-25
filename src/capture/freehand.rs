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
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, LoadCursorW,
    PostMessageW, RegisterClassExW, SetCursor, SetForegroundWindow, ShowWindow, TranslateMessage,
    IDC_CROSS, SW_SHOW, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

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
/// Backdrop colour outside the polygon in BGR order (white).
const BACKDROP_BGR: [u8; 3] = [255, 255, 255];

struct FreehandState {
    hwnd: HWND,
    desktop: DesktopRect,
    master: DibSection,
    work: DibSection,
    dpi: i32,
    dragging: bool,
    points: Vec<(i32, i32)>,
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
#[cfg_attr(not(test), allow(dead_code))]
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

/// Non-horizontal polygon edge stored in original vertex order `(i, j)` so the
/// scanline crossing calculation matches `point_in_polygon` bit-for-bit.
#[derive(Clone, Copy)]
struct ScanEdge {
    xi: f64,
    yi: f64,
    xj: f64,
    yj: f64,
    y_max: i32,
}

/// Find the smallest integer `sx` in `[x_min, x_max]` whose pixel centre
/// `sx as f64 + 0.5` is `>= threshold`.
#[inline]
fn scanline_pixel_ceil(threshold: f64, x_min: i32, x_max: i32) -> i32 {
    let mut sx = (threshold - 0.5).ceil().clamp(x_min as f64, x_max as f64) as i32;
    while sx > x_min && ((sx - 1) as f64 + 0.5) >= threshold {
        sx -= 1;
    }
    while sx < x_max && (sx as f64 + 0.5) < threshold {
        sx += 1;
    }
    sx
}

/// Crop the bounding box of `poly` from a 24-bit BGR `master` image and mask
/// every pixel whose centre lies outside `poly` to `backdrop_bgr`.
///
/// Uses an Active Edge Table (scanline intersection filling) over `[y0, y0 + h)`
/// so complexity is `O(W * H + H * K + V)` instead of `O(W * H * V)` while
/// preserving exact pixel-centre parity with [`point_in_polygon`].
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

    let out_len = (w as usize) * (h as usize) * 3;
    let mut out = if backdrop_bgr[0] == backdrop_bgr[1] && backdrop_bgr[1] == backdrop_bgr[2] {
        vec![backdrop_bgr[0]; out_len]
    } else {
        let mut buf = vec![0u8; out_len];
        for px in buf.as_chunks_mut::<3>().0 {
            *px = backdrop_bgr;
        }
        buf
    };

    let y_end = y0 + h;
    let x_end = x0 + w;
    let mut buckets: Vec<Vec<ScanEdge>> = vec![Vec::new(); h as usize];
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (p_ix, p_iy) = poly[i];
        let (p_jx, p_jy) = poly[j];
        if p_iy != p_jy {
            let y_min = p_iy.min(p_jy);
            let y_max = p_iy.max(p_jy);
            let start_sy = y_min.max(y0);
            let end_sy = y_max.min(y_end);
            if start_sy < end_sy {
                buckets[(start_sy - y0) as usize].push(ScanEdge {
                    xi: p_ix as f64,
                    yi: p_iy as f64,
                    xj: p_jx as f64,
                    yj: p_jy as f64,
                    y_max,
                });
            }
        }
        j = i;
    }

    let mut active: Vec<ScanEdge> = Vec::new();
    let mut crossings: Vec<f64> = Vec::new();
    let dst_stride = w as usize * 3;

    for row in 0..h {
        let sy = y0 + row;
        active.retain(|e| sy < e.y_max);
        let bucket = &buckets[row as usize];
        if !bucket.is_empty() {
            active.extend_from_slice(bucket);
        }
        if active.len() < 2 {
            continue;
        }

        let py = sy as f64 + 0.5;
        crossings.clear();
        for e in &active {
            crossings.push((e.xj - e.xi) * (py - e.yi) / (e.yj - e.yi) + e.xi);
        }
        crossings.sort_unstable_by(f64::total_cmp);

        let src_row = sy as usize * stride;
        let dst_row = row as usize * dst_stride;
        for &[x_left, x_right] in crossings.as_chunks::<2>().0 {
            let sx_start = scanline_pixel_ceil(x_left, x0, x_end);
            let sx_end = scanline_pixel_ceil(x_right, x0, x_end);
            if sx_start < sx_end {
                let len_bytes = (sx_end - sx_start) as usize * 3;
                let src = src_row + sx_start as usize * 3;
                let dst = dst_row + (sx_start - x0) as usize * 3;
                out[dst..dst + len_bytes].copy_from_slice(&master[src..src + len_bytes]);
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
        style: 0,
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

    let state = Box::new(FreehandState {
        hwnd,
        desktop,
        master,
        work,
        dpi,
        dragging: false,
        points: Vec::with_capacity(256),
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
        &st.points,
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
        if st.points.len() >= 2 {
            let pen_w = if st.dpi >= 192 { 3 } else { 2 };
            let pen = CreatePen(PS_SOLID, pen_w, OUTLINE_COLOR);
            if !pen.is_null() {
                let old_pen = SelectObject(st.work.dc(), pen as _);
                let gdi_pts: Vec<POINT> = st.points.iter().map(|&(x, y)| POINT { x, y }).collect();
                Polyline(st.work.dc(), gdi_pts.as_ptr(), gdi_pts.len() as i32);
                SelectObject(st.work.dc(), old_pen);
                DeleteObject(pen as _);
            }
            // Faint closing segment from last point back to first.
            if st.points.len() >= 3 {
                let pen = CreatePen(PS_SOLID, 1, CLOSE_LINE_COLOR);
                if !pen.is_null() {
                    let old_pen = SelectObject(st.work.dc(), pen as _);
                    let close_pts = [
                        POINT {
                            x: st.points[st.points.len() - 1].0,
                            y: st.points[st.points.len() - 1].1,
                        },
                        POINT {
                            x: st.points[0].0,
                            y: st.points[0].1,
                        },
                    ];
                    Polyline(st.work.dc(), close_pts.as_ptr(), 2);
                    SelectObject(st.work.dc(), old_pen);
                    DeleteObject(pen as _);
                }
            }
        }

        // Draw compact hint banner at top-left of primary monitor area.
        let banner_h = crate::capture::tips::scale(24, st.dpi);
        let banner_w = crate::capture::tips::scale(340, st.dpi);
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
        let hint =
            crate::i18n::wide_nul("Freehand: Drag to outline region | Esc / Right-click: Cancel");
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
                st.dragging = true;
                st.points.clear();
                st.points.push((x, y));
                SetCapture(st.hwnd);
                InvalidateRect(st.hwnd, ptr::null(), 0);
            });
            0
        }
        WM_MOUSEMOVE => {
            let x = loword_i16(lp);
            let y = hiword_i16(lp);
            with_state(|st| {
                if st.dragging {
                    let push = match st.points.last() {
                        Some(&(lx, ly)) => {
                            let dx = x - lx;
                            let dy = y - ly;
                            dx * dx + dy * dy >= MIN_STEP_SQ
                        }
                        None => true,
                    };
                    if push {
                        st.points.push((x, y));
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    }
                }
            });
            0
        }
        WM_LBUTTONUP => {
            let x = loword_i16(lp);
            let y = hiword_i16(lp);
            with_state(|st| {
                if st.dragging {
                    st.dragging = false;
                    ReleaseCapture();
                    if st.points.last() != Some(&(x, y)) {
                        st.points.push((x, y));
                    }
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
            if wp as u16 == VK_ESCAPE {
                with_state(finish_cancel);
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

    /// Reference per-pixel ray-casting implementation for bit-exact equivalence checks.
    fn crop_polygon_bgr_reference(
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
                    out[dst..dst + 3].copy_from_slice(&master[src..src + 3]);
                } else {
                    out[dst..dst + 3].copy_from_slice(&backdrop_bgr);
                }
            }
        }
        Some((x0, y0, w, h, out))
    }

    fn synthetic_bgr_master(w: i32, h: i32) -> (usize, Vec<u8>) {
        let stride = ((w as usize * 3) + 3) & !3;
        let mut master = vec![0u8; stride * h as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = y * stride + x * 3;
                master[i] = ((x * 7 + y * 3) & 0xFF) as u8;
                master[i + 1] = ((x * 5 + y * 11) & 0xFF) as u8;
                master[i + 2] = ((x * 13 + y * 2) & 0xFF) as u8;
            }
        }
        (stride, master)
    }

    #[test]
    fn crop_polygon_bgr_matches_point_in_polygon_pixel_for_pixel() {
        let (w, h) = (80, 60);
        let (stride, master) = synthetic_bgr_master(w, h);

        // Concave U-shape with horizontal edges.
        let concave = [
            (10, 10),
            (70, 10),
            (70, 50),
            (55, 50),
            (55, 25),
            (25, 25),
            (25, 50),
            (10, 50),
        ];
        // Self-intersecting bowtie / figure-8 (even-odd parity).
        let self_intersecting = [(5, 5), (75, 55), (75, 5), (5, 55)];
        // Partially out-of-bounds polygon extending beyond all four edges.
        let out_of_bounds = [(-20, -10), (40, 15), (95, -5), (60, 75), (-15, 45)];
        // Polygon with repeated horizontal and collinear segments.
        let horizontal_heavy = [
            (12, 12),
            (30, 12),
            (50, 12),
            (50, 20),
            (30, 20),
            (30, 35),
            (60, 35),
            (60, 48),
            (12, 48),
        ];

        let backdrops = [BACKDROP_BGR, [12, 34, 56]];
        for backdrop in backdrops {
            for poly in [
                concave.as_slice(),
                self_intersecting.as_slice(),
                out_of_bounds.as_slice(),
                horizontal_heavy.as_slice(),
            ] {
                let actual = crop_polygon_bgr(&master, stride, w, h, poly, backdrop);
                let expected = crop_polygon_bgr_reference(&master, stride, w, h, poly, backdrop);
                assert_eq!(actual, expected);
            }
        }

        // Edge cases: < 3 vertices and zero clamped area return None.
        assert_eq!(
            crop_polygon_bgr(&master, stride, w, h, &[(1, 1), (5, 5)], BACKDROP_BGR),
            None
        );
        assert_eq!(
            crop_polygon_bgr(
                &master,
                stride,
                w,
                h,
                &[(-10, -10), (-5, -10), (-5, -5)],
                BACKDROP_BGR
            ),
            None
        );
    }

    #[test]
    fn crop_polygon_bgr_handles_large_1080p_polygons_quickly() {
        let (w, h) = (1920, 1080);
        let stride = ((w as usize * 3) + 3) & !3;
        let master = vec![42u8; stride * h as usize];

        for vertices in [500usize, 1000, 2000] {
            let poly: Vec<(i32, i32)> = (0..vertices)
                .map(|i| {
                    let theta = (i as f64 / vertices as f64) * std::f64::consts::TAU;
                    let r_mod = 1.0 + 0.15 * (theta * 7.0).sin();
                    let x = (960.0 + 900.0 * r_mod * theta.cos()).round() as i32;
                    let y = (540.0 + 500.0 * r_mod * theta.sin()).round() as i32;
                    (x, y)
                })
                .collect();
            let res = crop_polygon_bgr(&master, stride, w, h, &poly, BACKDROP_BGR)
                .expect("1080p freehand crop");
            assert!(res.2 > 1800 && res.3 > 900);
            assert_eq!(res.4.len(), (res.2 as usize) * (res.3 as usize) * 3);
        }
    }

    #[test]
    fn crop_polygon_bgr_matches_point_in_polygon_bit_for_bit() {
        let w = 64i32;
        let h = 48i32;
        let stride = ((w as usize * 3) + 3) & !3;
        let mut master = vec![0u8; stride * h as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = y * stride + x * 3;
                master[i] = ((x * 7 + y * 13) % 251) as u8;
                master[i + 1] = ((x * 11 + y * 5) % 251) as u8;
                master[i + 2] = ((x * 17 + y * 3) % 251) as u8;
            }
        }

        // Concave C-shape, self-intersecting hourglass, and out-of-bounds clipped star.
        let cases: &[&[(i32, i32)]] = &[
            &[
                (5, 5),
                (55, 5),
                (55, 14),
                (18, 14),
                (18, 34),
                (55, 34),
                (55, 43),
                (5, 43),
            ],
            &[(8, 4), (54, 42), (54, 4), (8, 42)],
            &[(-10, 10), (30, -8), (72, 24), (40, 56), (12, 28)],
        ];

        for poly in cases {
            let (x0, y0, cw, ch, actual) =
                crop_polygon_bgr(&master, stride, w, h, poly, BACKDROP_BGR).expect("crop");
            let mut expected = vec![0u8; (cw as usize) * (ch as usize) * 3];
            for row in 0..ch {
                let sy = y0 + row;
                let py = sy as f64 + 0.5;
                let src_row = sy as usize * stride;
                let dst_row = row as usize * (cw as usize) * 3;
                for col in 0..cw {
                    let sx = x0 + col;
                    let px = sx as f64 + 0.5;
                    let dst = dst_row + col as usize * 3;
                    if point_in_polygon(px, py, poly) {
                        let src = src_row + sx as usize * 3;
                        expected[dst..dst + 3].copy_from_slice(&master[src..src + 3]);
                    } else {
                        expected[dst..dst + 3].copy_from_slice(&BACKDROP_BGR);
                    }
                }
            }
            assert_eq!(actual, expected, "scanline crop diverged from ray-casting");
        }
    }

    #[test]
    fn crop_polygon_bgr_handles_1000_vertex_polygon_quickly() {
        let w = 640i32;
        let h = 480i32;
        let stride = ((w as usize * 3) + 3) & !3;
        let master = vec![42u8; stride * h as usize];
        let n = 1000usize;
        let mut poly = Vec::with_capacity(n);
        for i in 0..n {
            let theta = (i as f64) * std::f64::consts::TAU / (n as f64);
            let r = 180.0 + 30.0 * (theta * 7.0).sin();
            let x = (320.0 + r * theta.cos()).round() as i32;
            let y = (240.0 + r * theta.sin()).round() as i32;
            poly.push((x, y));
        }
        let t0 = std::time::Instant::now();
        let (_, _, cw, ch, px) =
            crop_polygon_bgr(&master, stride, w, h, &poly, BACKDROP_BGR).expect("crop");
        let elapsed = t0.elapsed();
        assert!(cw > 300 && ch > 300);
        assert_eq!(px.len(), (cw as usize) * (ch as usize) * 3);
        // Centre pixel is inside the star; corner pixel is outside.
        let center_idx = ((ch / 2) as usize * cw as usize + (cw / 2) as usize) * 3;
        assert_eq!(&px[center_idx..center_idx + 3], &[42, 42, 42]);
        assert_eq!(&px[0..3], &BACKDROP_BGR);
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "scanline 1000-vertex crop took unexpectedly long: {elapsed:?}"
        );
    }
}
