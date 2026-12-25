//! Tips panels + loupe (spec 01 §6).
//!
//! Two identical 244x359 panels anchored to the top-left and bottom-right
//! corners of the monitor under the cursor. Each holds:
//!   * a 240x200 black container with a 5x nearest-neighbour loupe of a
//!     48x40 patch of the *frozen master* centred on the cursor;
//!   * a 240x155 `$9B6073` strip holding a 236x18 `$C8C8C8` readout bar
//!     and six white word-wrapped hint lines.
//!
//! Every hard-coded pixel metric is scaled by `PixelsPerInch / 96`
//! (spec 01 §2.5: `0x89b628` = `MulDiv(v, PixelsPerInch, 96)`); the DFM is
//! authored at 96 DPI with `Font.Height=-11` (Tahoma 8 pt).
//!
//! Deviation (deliberate, spec 01 §6.2): the build reads its loupe centre
//! from `+0x354/+0x358`, fields that are *never written* anywhere in the
//! decompiled corpus, so the shipped loupe always magnifies the top-left
//! corner. The spec calls this a defect and asks a rewrite to feed the
//! cursor position; that is what this does.

use std::ops::Range;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, ExtTextOutW, FillRect, FrameRect, GetDeviceCaps,
    GetMonitorInfoA, MonitorFromPoint, SelectObject, SetBkMode, SetTextColor, StretchBlt,
    ETO_CLIPPED, MONITORINFO, MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

use super::overlay::{Overlay, Rect, TipsPanel};

/// DFI vertical resolution, for the MulDiv scale factor.
const LOGPIXELSY: i32 = 90;

/// `MulDiv(v, dpi, 96)` — spec 01 §2.5.
pub fn scale(v: i32, dpi: i32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

/// The screen's vertical DPI (the original caches `Screen.PixelsPerInch`).
pub fn screen_dpi() -> i32 {
    unsafe {
        let hdc = windows_sys::Win32::Graphics::Gdi::GetDC(std::ptr::null_mut());
        if hdc.is_null() {
            return 96;
        }
        let d = GetDeviceCaps(hdc, LOGPIXELSY);
        windows_sys::Win32::Graphics::Gdi::ReleaseDC(std::ptr::null_mut(), hdc);
        if d <= 0 {
            96
        } else {
            d
        }
    }
}

/// Query the effective DPI for `hwnd` via `GetDpiForWindow`, falling back to
/// `screen_dpi()` when `hwnd` is null or the call returns 0.
pub unsafe fn window_dpi(hwnd: HWND) -> i32 {
    if !hwnd.is_null() {
        let d = GetDpiForWindow(hwnd) as i32;
        if d > 0 {
            return d;
        }
    }
    screen_dpi()
}

/// Query the effective DPI for the monitor containing screen point `(x, y)`
/// via `GetDpiForMonitor`, falling back to `screen_dpi()` on failure.
pub unsafe fn monitor_dpi_at(x: i32, y: i32) -> i32 {
    let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
    if !hmon.is_null() {
        let mut dpi_x: u32 = 0;
        let mut dpi_y: u32 = 0;
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0 && dpi_y > 0 {
            return dpi_y as i32;
        }
    }
    screen_dpi()
}

/// Computed screen-space geometry for a floating steel-blue tip panel
/// (`window_overlay.rs` and `scroll.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TipBoxLayout {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub pad_x: i32,
    pub pad_y: i32,
    pub line_h: i32,
}

/// Compute a dynamically sized tip box that fits `measured_w` and `line_count`
/// lines of height `line_h` with DPI-scaled margins, placed on the opposite
/// half of `mon` from `cursor` and clamped strictly inside `mon`.
#[allow(clippy::too_many_arguments)]
pub fn compute_tip_box_layout(
    cursor: (i32, i32),
    mon: &MonitorInfo,
    min_w_96: i32,
    min_h_96: i32,
    measured_w: i32,
    line_h: i32,
    line_count: usize,
    dpi: i32,
) -> TipBoxLayout {
    let dpi = if dpi > 0 { dpi } else { 96 };
    let pad_x = scale(10, dpi).max(4);
    let pad_y = scale(6, dpi).max(4);
    let line_h = line_h.max(scale(13, dpi)).max(1);
    let mon_w = (mon.right - mon.left).max(1);
    let mon_h = (mon.bottom - mon.top).max(1);

    let min_w = scale(min_w_96, dpi);
    let min_h = scale(min_h_96, dpi);
    let req_w = measured_w.max(0) + pad_x * 2;
    let req_h = line_count as i32 * line_h + pad_y * 2;

    let width = min_w.max(req_w).min(mon_w);
    let height = min_h.max(req_h).min(mon_h);

    let off = scale(50, dpi);
    let mid_x = (mon.left + mon.right) / 2;
    let mid_y = (mon.top + mon.bottom) / 2;
    let mut lx = if cursor.0 < mid_x {
        mon.right - width - off
    } else {
        mon.left + off
    };
    let mut ly = if cursor.1 < mid_y {
        mon.bottom - height - off
    } else {
        mon.top + off
    };
    let max_x = (mon.right - width).max(mon.left);
    let max_y = (mon.bottom - height).max(mon.top);
    lx = lx.clamp(mon.left, max_x);
    ly = ly.clamp(mon.top, max_y);

    TipBoxLayout {
        left: lx,
        top: ly,
        width,
        height,
        pad_x,
        pad_y,
        line_h,
    }
}

/// Measure `(max_line_width, line_height)` in pixels for `lines` using `font`
/// selected into `dc` via Unicode `GetTextExtentPoint32W`. Falls back to
/// DPI-scaled estimates if measurement fails.
pub unsafe fn measure_tip_lines(dc: HDC, font: HFONT, lines: &[&str], dpi: i32) -> (i32, i32) {
    let dpi = if dpi > 0 { dpi } else { 96 };
    let min_lh = scale(13, dpi);
    if dc.is_null() {
        return (0, min_lh);
    }
    let old_font = if !font.is_null() {
        SelectObject(dc, font as _)
    } else {
        std::ptr::null_mut()
    };
    let mut max_w = 0i32;
    let mut max_h = 0i32;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let sz = crate::win32_gdi::measure_text_w(dc, line);
        max_w = max_w.max(sz.cx);
        max_h = max_h.max(sz.cy);
    }
    if !old_font.is_null() {
        SelectObject(dc, old_font);
    }
    let line_h = if max_h > 0 {
        (max_h + scale(2, dpi)).max(min_lh)
    } else {
        min_lh
    };
    (max_w, line_h)
}

/// Draw a UTF-8 tip line onto `dc` at `(x, y)` clipped to `clip_rc` using
/// Unicode `ExtTextOutW(..., ETO_CLIPPED, ...)`.
pub unsafe fn draw_tip_line_clipped(dc: HDC, x: i32, y: i32, clip_rc: &RECT, text: &str) {
    if text.is_empty() {
        return;
    }
    let wide = crate::i18n::wide_nul(text);
    ExtTextOutW(
        dc,
        x,
        y,
        ETO_CLIPPED,
        clip_rc,
        wide.as_ptr(),
        (wide.len() - 1) as u32,
        std::ptr::null(),
    );
}

/// Monitor info cached for tips placement.
#[derive(Clone, Copy)]
pub struct MonitorInfo {
    pub index: i32,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Query the monitor containing (x, y).
pub unsafe fn monitor_at(x: i32, y: i32) -> MonitorInfo {
    let pt = POINT { x, y };
    let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    if hmon.is_null() {
        return MonitorInfo {
            index: -1,
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
    }
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoA(hmon, &mut mi) == 0 {
        return MonitorInfo {
            index: -1,
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
    }
    MonitorInfo {
        index: hmon as i32,
        left: mi.rcMonitor.left,
        top: mi.rcMonitor.top,
        right: mi.rcMonitor.right,
        bottom: mi.rcMonitor.bottom,
    }
}

/// Panel geometry in *unscaled* DFM units (spec 01 §6.1).
pub const PANEL_W: i32 = 244;
pub const PANEL_H: i32 = 359;
pub const LOUPE_W: i32 = 240;
pub const LOUPE_H: i32 = 200;
pub const STRIP_W: i32 = 240;
pub const STRIP_H: i32 = 155;
pub const READOUT_W: i32 = 236;
pub const READOUT_H: i32 = 18;
/// Loupe source patch, rounded up to a multiple of 10 above 96 dpi
/// (spec 01 §2.5). 48x40 -> 50x40 at 125%.
pub const LOUPE_SRC_W: i32 = 48;
pub const LOUPE_SRC_H: i32 = 40;

/// i18n keys for the six hint lines (labels 5-8,10,12).
pub const HINT_KEYS: [&str; 6] = [
    "tips.region.0",
    "tips.region.1",
    "tips.region.2",
    "tips.region.3",
    "tips.region.4",
    "tips.region.5",
];

/// Compute client-relative top-left origins for both tips panels on `mon`.
pub fn compute_panel_positions(
    mon: &MonitorInfo,
    desktop: crate::capture::freeze::DesktopRect,
    dpi: i32,
) -> ((i32, i32), (i32, i32)) {
    let pw = scale(PANEL_W, dpi);
    let ph = scale(PANEL_H, dpi);
    let max_x = (desktop.width - pw).max(0);
    let max_y = (desktop.height - ph).max(0);
    let p1x = (mon.left - desktop.left).clamp(0, max_x);
    let p1y = (mon.top - desktop.top).clamp(0, max_y);
    let p2x = (mon.right - pw - desktop.left).clamp(0, max_x);
    let p2y = (mon.bottom - ph - desktop.top).clamp(0, max_y);
    ((p1x, p1y), (p2x, p2y))
}

/// Place the two tips panels at the monitor corners (spec 01 §2.3, §6.1).
pub unsafe fn place_tips_panels(ov: &mut Overlay, mon: &MonitorInfo) {
    if mon.index < 0 {
        return;
    }
    let ((p1x, p1y), (p2x, p2y)) = compute_panel_positions(mon, ov.desktop, ov.dpi);
    ov.tips_panel1 = TipsPanel {
        left: p1x,
        top: p1y,
        visible: ov.tips_visible,
    };
    ov.tips_panel2 = TipsPanel {
        left: p2x,
        top: p2y,
        visible: ov.tips_visible,
    };
}

/// Visibility algorithm (spec 01 §6.3): the tips never sit under the
/// cursor. The bottom-right panel is the default; when the cursor comes
/// within 90 px of it the top-left copy takes over; when the cursor is
/// near both, both hide.
///
/// Returns the client rect that must be repainted (union of the panels
/// that were or became visible), or `Rect::INVALID`.
pub unsafe fn update_tips_visibility(ov: &mut Overlay) -> Rect {
    let mut dirty = Rect::INVALID;

    // Remember where the panels were so we can erase them if they move.
    let old1 = (
        ov.tips_panel1.left,
        ov.tips_panel1.top,
        ov.tips_panel1.visible,
    );
    let old2 = (
        ov.tips_panel2.left,
        ov.tips_panel2.top,
        ov.tips_panel2.visible,
    );

    if !ov.tips_visible {
        ov.tips_panel1.visible = false;
        ov.tips_panel2.visible = false;
    } else {
        // Monitor follow: if the cursor changed monitor, re-place.
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mon = monitor_at(pt.x, pt.y);
        if mon.index != ov.tips_monitor {
            ov.tips_monitor = mon.index;
            place_tips_panels(ov, &mon);
        }

        let pad = scale(90, ov.dpi);
        let cx = pt.x - ov.desktop.left;
        let cy = pt.y - ov.desktop.top;

        let r1 = inflate_panel(&ov.tips_panel1, pad, ov.dpi);
        let r2 = inflate_panel(&ov.tips_panel2, pad, ov.dpi);
        let in1 = point_in_rect(cx, cy, &r1);
        let in2 = point_in_rect(cx, cy, &r2);

        // Spec 01 §6.3 pseudocode, verbatim shape:
        //   if cursor outside r1 or (p1 hidden and p2 visible):
        //         if cursor outside r2 or (p2 hidden and p1 visible):
        //               if both hidden: p2.Visible := True
        //         else: p2.Visible := False; p1.Visible := True
        //   else: p1.Visible := False; p2.Visible := True
        if !in1 || (!ov.tips_panel1.visible && ov.tips_panel2.visible) {
            if !in2 || (!ov.tips_panel2.visible && ov.tips_panel1.visible) {
                if !ov.tips_panel1.visible && !ov.tips_panel2.visible {
                    ov.tips_panel2.visible = true;
                }
            } else {
                ov.tips_panel2.visible = false;
                ov.tips_panel1.visible = true;
            }
        } else {
            ov.tips_panel1.visible = false;
            ov.tips_panel2.visible = true;
        }
    }

    // Dirty = anything that was drawn and is not drawn now at the same
    // place, plus anything drawn now.
    for (old, now) in [(old1, ov.tips_panel1), (old2, ov.tips_panel2)] {
        if old.2 || now.visible {
            let r = panel_rect(&now, ov.dpi);
            dirty.union(r);
            // The panel moved or vanished: put the clean master back under
            // its old footprint so no stale pixels are left behind.
            if old.2 && (old.0 != now.left || old.1 != now.top || !now.visible) {
                restore_region(ov, old.0, old.1, ov.dpi);
                let old_r = Rect {
                    l: old.0,
                    t: old.1,
                    r: old.0 + scale(PANEL_W, ov.dpi) - 1,
                    b: old.1 + scale(PANEL_H, ov.dpi) - 1,
                };
                dirty.union(old_r);
            }
        }
    }
    dirty
}

fn panel_rect(p: &TipsPanel, dpi: i32) -> Rect {
    let w = scale(PANEL_W, dpi);
    let h = scale(PANEL_H, dpi);
    Rect {
        l: p.left,
        t: p.top,
        r: p.left + w - 1,
        b: p.top + h - 1,
    }
}

/// Copy the clean master back over a panel's footprint.
unsafe fn restore_region(ov: &Overlay, left: i32, top: i32, dpi: i32) {
    let w = scale(PANEL_W, dpi);
    let h = scale(PANEL_H, dpi);
    let x0 = left.max(0);
    let x1 = (left + w).min(ov.desktop.width);
    if x1 <= x0 {
        return;
    }
    let copy_bytes = ((x1 - x0) as usize) * 3;
    let limit = ov.desktop.height;
    for row in 0..h {
        let sy = top + row;
        if sy < 0 || sy >= limit {
            continue;
        }
        let src =
            (ov.master_bits as *const u8).add(sy as usize * ov.master_stride + (x0 as usize) * 3);
        let dst = ov
            .work_bits_ptr
            .add(sy as usize * ov.work_stride + (x0 as usize) * 3);
        std::ptr::copy_nonoverlapping(src, dst, copy_bytes);
    }
}

/// Inflate a panel rect by `pad` px on all sides.
fn inflate_panel(p: &TipsPanel, pad: i32, dpi: i32) -> (i32, i32, i32, i32) {
    let w = scale(PANEL_W, dpi);
    let h = scale(PANEL_H, dpi);
    (p.left - pad, p.top - pad, p.left + w + pad, p.top + h + pad)
}

/// Point-in-rect test (inclusive).
fn point_in_rect(x: i32, y: i32, r: &(i32, i32, i32, i32)) -> bool {
    x >= r.0 && x <= r.2 && y >= r.1 && y <= r.3
}

/// Draw both visible tips panels into the work bitmap. `dirty` receives
/// their rects. Returns nothing; caller flushes.
pub unsafe fn draw_tips(ov: &mut Overlay, dirty: &mut Rect) {
    if !ov.tips_visible {
        return;
    }
    if ov.tips_panel1.visible {
        let p = ov.tips_panel1;
        draw_panel(ov, p, dirty);
    }
    if ov.tips_panel2.visible {
        let p = ov.tips_panel2;
        draw_panel(ov, p, dirty);
    }
}

/// Render one panel at its anchored position.
unsafe fn draw_panel(ov: &mut Overlay, p: TipsPanel, dirty: &mut Rect) {
    let dpi = ov.dpi;
    let dc = ov.work_dc;
    let pw = scale(PANEL_W, dpi);
    let ph = scale(PANEL_H, dpi);
    let lw = scale(LOUPE_W, dpi);
    let lh = scale(LOUPE_H, dpi);
    let sw = scale(STRIP_W, dpi);
    let sh = scale(STRIP_H, dpi);
    let rw = scale(READOUT_W, dpi);
    let rh = scale(READOUT_H, dpi);

    // 1. Black container (the whole panel reads black behind the loupe).
    let black = CreateSolidBrush(0x000000);
    let rc = RECT {
        left: p.left,
        top: p.top,
        right: p.left + pw - 1,
        bottom: p.top + ph - 1,
    };
    FillRect(dc, &rc, black);
    DeleteObject(black as _);

    // 2. Loupe: 5x nearest-neighbour zoom of a 48x40 master patch
    //    centred on the cursor (spec 01 §6.2). StretchBlt with no
    //    smoothing interpolation gives the blocky zoom the DFM shows.
    let src_w = loupe_src(LOUPE_SRC_W, dpi);
    let src_h = loupe_src(LOUPE_SRC_H, dpi);
    let (cx, cy) = ov.cursor;
    let sx = (cx - src_w / 2).clamp(0, ov.desktop.width.saturating_sub(src_w));
    let sy = (cy - src_h / 2).clamp(0, ov.desktop.height.saturating_sub(src_h));
    SetBkMode(dc, 2 /* OPAQUE */);
    if !ov.master_dc.is_null() {
        StretchBlt(
            dc,
            p.left + scale(2, dpi),
            p.top + scale(2, dpi),
            lw,
            lh,
            ov.master_dc,
            sx,
            sy,
            src_w,
            src_h,
            SRCCOPY,
        );
    }

    // 3. Bottom strip $9B6073 (BGR).
    let m = scale(2, dpi);
    let strip_top = p.top + ph - sh;
    let strip = CreateSolidBrush(0x73609Bu32);
    let rc = RECT {
        left: p.left + m,
        top: strip_top,
        right: p.left + m + sw - 1,
        bottom: strip_top + sh - 1,
    };
    FillRect(dc, &rc, strip);
    DeleteObject(strip as _);

    // 4. Readout bar $C8C8C8, navy bold: live desktop (X, Y) coordinates
    //    and pixel color swatch + HEX/RGB sampled from the clean master DIB.
    let bar_left = p.left + m + scale(2, dpi);
    let bar_top = strip_top + m;
    let bar_rc = RECT {
        left: bar_left,
        top: bar_top,
        right: bar_left + rw - 1,
        bottom: bar_top + rh - 1,
    };
    let bar = CreateSolidBrush(0xC8C8C8u32);
    FillRect(dc, &bar_rc, bar);
    DeleteObject(bar as _);

    if cx >= 0 && cy >= 0 {
        let rgb = sample_master_rgb(
            ov.master_slice(),
            ov.master_stride,
            ov.desktop.width,
            ov.desktop.height,
            cx,
            cy,
        );
        let screen_x = ov.desktop.left.saturating_add(cx);
        let screen_y = ov.desktop.top.saturating_add(cy);
        let pad_x = scale(4, dpi).max(2);
        let text_x = if let Some((r, g, b)) = rgb {
            let swatch_sz = scale(12, dpi).min((rh - scale(4, dpi)).max(4)).max(4);
            let sw_left = bar_left + pad_x;
            let sw_top = bar_top + ((rh - 1 - swatch_sz) / 2).max(1);
            let sw_rc = RECT {
                left: sw_left,
                top: sw_top,
                right: sw_left + swatch_sz,
                bottom: sw_top + swatch_sz,
            };
            let swatch_color = ((b as u32) << 16) | ((g as u32) << 8) | (r as u32);
            let sw_brush = CreateSolidBrush(swatch_color);
            if !sw_brush.is_null() {
                FillRect(dc, &sw_rc, sw_brush);
                DeleteObject(sw_brush as _);
            }
            let border_brush = CreateSolidBrush(0x00000000u32);
            if !border_brush.is_null() {
                FrameRect(dc, &sw_rc, border_brush);
                DeleteObject(border_brush as _);
            }
            sw_rc.right + pad_x
        } else {
            bar_left + pad_x
        };

        let avail_w = (bar_rc.right - pad_x - text_x).max(0);
        let readout_font = if !ov.readout_font.is_null() {
            ov.readout_font
        } else {
            ov.hint_font
        };
        let old_readout_font = SelectObject(dc, readout_font);
        let old_readout_text = SetTextColor(dc, 0x00800000u32); // navy (BGR)
        let old_readout_bk = SetBkMode(dc, 1 /* TRANSPARENT */);

        let mut readout = format_readout_text(screen_x, screen_y, rgb, true);
        let mut readout_sz = crate::win32_gdi::measure_text_w(dc, &readout);
        if rgb.is_some() && readout_sz.cx > avail_w {
            readout = format_readout_text(screen_x, screen_y, rgb, false);
            readout_sz = crate::win32_gdi::measure_text_w(dc, &readout);
        }
        let text_y = bar_top + ((rh - 1 - readout_sz.cy) / 2).max(0);
        crate::win32_gdi::text_out_w(dc, text_x, text_y, &readout);

        SetBkMode(dc, old_readout_bk);
        SetTextColor(dc, old_readout_text);
        SelectObject(dc, old_readout_font);
    }

    // 5. Six white hint lines, word-wrapped, in the remaining strip area.
    let text_top = strip_top + m + rh + scale(4, dpi);
    let old_font = SelectObject(dc, ov.hint_font);
    let sz = crate::win32_gdi::measure_text_w(dc, "M");
    let line_h = sz.cy.max(1) + scale(2, dpi);
    let old_text = SetTextColor(dc, 0x00FFFFFF);
    let old_bk = SetBkMode(dc, 1 /* TRANSPARENT */);
    let max_w = sw - scale(8, dpi);
    let mut y = text_top;
    for key in HINT_KEYS {
        y = draw_wrapped(
            dc,
            ov.hint_font,
            p.left + m + scale(2, dpi),
            y,
            crate::i18n::t(key),
            max_w,
            line_h,
        );
        if y > strip_top + sh - 2 {
            break;
        }
    }
    SetTextColor(dc, old_text);
    SetBkMode(dc, old_bk);
    SelectObject(dc, old_font);

    dirty.union(Rect {
        l: p.left,
        t: p.top,
        r: p.left + pw - 1,
        b: p.top + ph - 1,
    });
}

/// Sample `(r, g, b)` at client coordinate `(x, y)` from a 24-bit top-down
/// BGR DIB slice with row stride `stride` and dimensions `width` x `height`.
pub fn sample_master_rgb(
    master: &[u8],
    stride: usize,
    width: i32,
    height: i32,
    x: i32,
    y: i32,
) -> Option<(u8, u8, u8)> {
    if width <= 0 || height <= 0 || x < 0 || y < 0 || x >= width || y >= height {
        return None;
    }
    let col = (x as usize).checked_mul(3)?;
    let col_end = col.checked_add(3)?;
    if col_end > stride {
        return None;
    }
    let idx = (y as usize).checked_mul(stride)?.checked_add(col)?;
    let b = *master.get(idx)?;
    let g = *master.get(idx + 1)?;
    let r = *master.get(idx + 2)?;
    Some((r, g, b))
}

/// Format live desktop cursor coordinates and optional pixel color for the
/// loupe readout bar. Drops the `R,G,B` suffix when `include_rgb` is `false`.
pub fn format_readout_text(
    screen_x: i32,
    screen_y: i32,
    rgb: Option<(u8, u8, u8)>,
    include_rgb: bool,
) -> String {
    match rgb {
        Some((r, g, b)) => {
            let hex = crate::capture::color_picker::format_hex(r, g, b);
            if include_rgb {
                format!("{screen_x},{screen_y} {hex} {r},{g},{b}")
            } else {
                format!("{screen_x},{screen_y} {hex}")
            }
        }
        None => format!("{screen_x},{screen_y}"),
    }
}

/// Loupe source size: rounded up to a multiple of 10 above 96 dpi
/// (spec 01 §2.5).
pub fn loupe_src(v: i32, dpi: i32) -> i32 {
    let s = scale(v, dpi);
    if dpi <= 96 {
        return s;
    }
    let r = (s / 10) * 10;
    if r < s {
        r + 10
    } else {
        r
    }
}

/// Wrap a slice of UTF-16 code units into line ranges fitting within `max_w`.
///
/// Prefers breaking at ASCII space (`0x0020`) when available on the current
/// line; otherwise breaks at a whole Unicode scalar boundary (never splitting
/// a UTF-16 surrogate pair) so CJK text without spaces wraps cleanly without
/// dropping characters.
pub fn wrap_utf16_lines(
    utf16: &[u16],
    max_w: i32,
    mut measure: impl FnMut(&[u16]) -> i32,
) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let len = utf16.len();
    let mut line_start = 0usize;
    let mut pos = 0usize;
    let mut last_space: Option<usize> = None;

    while pos < len {
        let step = if (0xD800..=0xDBFF).contains(&utf16[pos])
            && pos + 1 < len
            && (0xDC00..=0xDFFF).contains(&utf16[pos + 1])
        {
            2
        } else {
            1
        };
        let next_pos = pos + step;
        if measure(&utf16[line_start..next_pos]) > max_w {
            if utf16[pos] == 0x0020 && pos > line_start {
                lines.push(line_start..pos);
                line_start = pos + 1;
                pos = line_start;
                last_space = None;
                continue;
            } else if let Some(space_idx) = last_space.filter(|&sp| sp > line_start) {
                lines.push(line_start..space_idx);
                line_start = space_idx + 1;
                pos = line_start;
                last_space = None;
                continue;
            } else if pos > line_start {
                lines.push(line_start..pos);
                line_start = pos;
                last_space = None;
                continue;
            } else {
                // Single character wider than max_w: emit it to ensure progress.
                lines.push(line_start..next_pos);
                line_start = next_pos;
                pos = next_pos;
                last_space = None;
                continue;
            }
        }
        if utf16[pos] == 0x0020 {
            last_space = Some(pos);
        }
        pos = next_pos;
    }

    if line_start < len {
        lines.push(line_start..len);
    }
    lines
}

/// Draw `text` wrapped into `max_w` px starting at (x, y) using Unicode GDI.
/// Returns the y after the last line.
unsafe fn draw_wrapped(
    dc: HDC,
    font: HFONT,
    x: i32,
    mut y: i32,
    text: &str,
    max_w: i32,
    line_h: i32,
) -> i32 {
    let _ = SelectObject(dc, font);
    let wide = crate::i18n::wide_nul(text);
    let utf16 = &wide[..wide.len().saturating_sub(1)];
    for range in wrap_utf16_lines(utf16, max_w, |sub| {
        crate::win32_gdi::measure_utf16(dc, sub).cx
    }) {
        crate::win32_gdi::text_out_utf16(dc, x, y, &utf16[range]);
        y += line_h;
    }
    y
}

/// Build the two fonts the panels need (hint text + readout). Call once.
pub unsafe fn make_tips_fonts(dpi: i32) -> (HFONT, HFONT) {
    (
        crate::win32_gdi::create_dpi_font(dpi, 11, 400, b"Tahoma\0"),
        crate::win32_gdi::create_dpi_font(dpi, 11, 700, b"Tahoma\0"),
    )
}

// Retain Win32 GDI handle naming convention to match windows_sys signatures.
#[allow(clippy::upper_case_acronyms)]
type HDC = *mut std::ffi::c_void;
#[allow(clippy::upper_case_acronyms)]
type HFONT = *mut std::ffi::c_void;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_muldiv_96() {
        assert_eq!(scale(244, 96), 244);
        assert_eq!(scale(244, 120), 305);
        assert_eq!(scale(244, 192), 488);
        assert_eq!(scale(90, 120), 112);
    }

    #[test]
    fn loupe_src_rounds_up_to_ten_above_96() {
        assert_eq!(loupe_src(48, 96), 48);
        assert_eq!(loupe_src(48, 120), 60); // 48*1.25 = 60
        assert_eq!(loupe_src(40, 120), 50); // 40*1.25 = 50
        assert_eq!(loupe_src(48, 144), 80); // 48*1.5 = 72 -> 80
    }

    #[test]
    fn hints_are_six_lines() {
        assert_eq!(HINT_KEYS.len(), 6);
        for lang in crate::i18n::Lang::ALL {
            for key in HINT_KEYS {
                let text = crate::i18n::tr(lang, key);
                assert!(
                    text.starts_with("- "),
                    "{key} in {lang:?} must start with '- ', got {text:?}"
                );
            }
        }
    }

    #[test]
    fn wrap_utf16_lines_wraps_chinese_without_spaces_and_english_on_spaces() {
        // Fixed-width mock: ASCII = 6 px, CJK/other = 12 px.
        let measure =
            |units: &[u16]| -> i32 { units.iter().map(|&u| if u < 0x0080 { 6 } else { 12 }).sum() };

        // Chinese without spaces: must wrap on character boundaries without dropping chars.
        let zh = "或者：点击一个角，移动鼠标到对角再点击";
        let zh_u16: Vec<u16> = zh.encode_utf16().collect();
        let zh_ranges = wrap_utf16_lines(&zh_u16, 72, measure);
        assert!(zh_ranges.len() >= 3);
        let rejoined: Vec<u16> = zh_ranges
            .iter()
            .flat_map(|r| zh_u16[r.clone()].iter().copied())
            .collect();
        assert_eq!(rejoined, zh_u16, "no CJK character may be dropped");
        for r in &zh_ranges {
            assert!(measure(&zh_u16[r.clone()]) <= 72);
        }

        // English with spaces: must wrap at word boundaries.
        let en = "Click on one corner and move";
        let en_u16: Vec<u16> = en.encode_utf16().collect();
        let en_ranges = wrap_utf16_lines(&en_u16, 72, measure);
        let en_lines: Vec<String> = en_ranges
            .iter()
            .map(|r| String::from_utf16_lossy(&en_u16[r.clone()]))
            .collect();
        assert_eq!(en_lines, vec!["Click on one", "corner and", "move"]);

        // Single character wider than max_w still terminates cleanly.
        let wide: Vec<u16> = "中文".encode_utf16().collect();
        let narrow_ranges = wrap_utf16_lines(&wide, 4, measure);
        assert_eq!(narrow_ranges.len(), 2);
    }

    #[test]
    fn hints_document_adjust_right_click_and_direct_shortcuts() {
        let joined = HINT_KEYS
            .iter()
            .map(|k| crate::i18n::tr(crate::i18n::Lang::EnUs, k))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("adjust"), "missing adjust hint");
        assert!(joined.contains("Right-click"), "missing right-click hint");
        assert!(joined.contains("Ctrl+C"), "missing Ctrl+C hint");
        assert!(joined.contains("Ctrl+S"), "missing Ctrl+S hint");
        for k in HINT_KEYS {
            assert!(!crate::i18n::tr(crate::i18n::Lang::ZhCn, k).is_empty());
        }
    }

    #[test]
    fn panel_positions_stay_in_bounds_on_secondary_and_negative_monitors() {
        use crate::capture::freeze::DesktopRect;

        // Three-monitor virtual desktop with negative-origin left monitor:
        // left [-1920..0, 0..1080], primary [0..1920, 0..1080], right [1920..3840, 0..1080]
        let desktop = DesktopRect {
            left: -1920,
            top: 0,
            width: 5760,
            height: 1080,
        };

        // Left monitor (negative screen coords).
        let left_mon = MonitorInfo {
            index: 1,
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let (p1, p2) = compute_panel_positions(&left_mon, desktop, 96);
        assert_eq!(p1, (0, 0));
        assert_eq!(p2, (1920 - PANEL_W, 1080 - PANEL_H));

        // Right secondary monitor (positive non-zero origin).
        let right_mon = MonitorInfo {
            index: 3,
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1080,
        };
        let (p1, p2) = compute_panel_positions(&right_mon, desktop, 96);
        assert_eq!(p1, (3840, 0));
        assert_eq!(p2, (5760 - PANEL_W, 1080 - PANEL_H));
        assert!(p2.0 + PANEL_W <= desktop.width);
        assert!(p2.1 + PANEL_H <= desktop.height);
    }

    #[test]
    fn tip_box_layout_scales_and_fits_all_lines_across_dpis() {
        let mon = MonitorInfo {
            index: 1,
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        for dpi in [96, 144, 192] {
            let line_h = scale(15, dpi);
            let measured_w = scale(260, dpi);
            let layout =
                compute_tip_box_layout((100, 100), &mon, 252, 103, measured_w, line_h, 5, dpi);
            assert!(
                layout.width >= measured_w + layout.pad_x * 2,
                "dpi={dpi}: width {} too narrow for text {}",
                layout.width,
                measured_w
            );
            assert!(
                layout.height >= 5 * layout.line_h + layout.pad_y * 2,
                "dpi={dpi}: height {} too short for 5 lines",
                layout.height
            );
            assert!(layout.left >= mon.left);
            assert!(layout.top >= mon.top);
            assert!(layout.left + layout.width <= mon.right);
            assert!(layout.top + layout.height <= mon.bottom);
        }
    }

    #[test]
    fn tip_box_layout_clamps_long_text_inside_small_monitor() {
        let small_mon = MonitorInfo {
            index: 2,
            left: 1920,
            top: 0,
            right: 2560,
            bottom: 480,
        };
        let layout = compute_tip_box_layout((2000, 100), &small_mon, 252, 103, 1200, 40, 20, 192);
        assert_eq!(layout.width, 640);
        assert_eq!(layout.height, 480);
        assert_eq!(layout.left, small_mon.left);
        assert_eq!(layout.top, small_mon.top);
        assert!(layout.left + layout.width <= small_mon.right);
        assert!(layout.top + layout.height <= small_mon.bottom);
    }

    #[test]
    fn sample_master_rgb_reads_bgr_with_stride_padding_and_bounds_checks() {
        // 3x2 24-bit DIB: row bytes = 9, 4-byte aligned stride = 12 (3 pad bytes).
        let stride = 12;
        let mut buf = vec![0xAAu8; stride * 2];
        // Row 0, x=0: BGR = (0x33, 0x22, 0x11) -> RGB = (0x11, 0x22, 0x33)
        buf[0..3].copy_from_slice(&[0x33, 0x22, 0x11]);
        // Row 0, x=2: BGR = (0xFF, 0x80, 0x00) -> RGB = (0x00, 0x80, 0xFF)
        buf[6..9].copy_from_slice(&[0xFF, 0x80, 0x00]);
        // Row 1, x=1 (offset = 12 + 3 = 15): BGR = (0x10, 0x20, 0x30) -> RGB = (0x30, 0x20, 0x10)
        buf[15..18].copy_from_slice(&[0x10, 0x20, 0x30]);

        assert_eq!(
            sample_master_rgb(&buf, stride, 3, 2, 0, 0),
            Some((0x11, 0x22, 0x33))
        );
        assert_eq!(
            sample_master_rgb(&buf, stride, 3, 2, 2, 0),
            Some((0x00, 0x80, 0xFF))
        );
        assert_eq!(
            sample_master_rgb(&buf, stride, 3, 2, 1, 1),
            Some((0x30, 0x20, 0x10))
        );

        // Out-of-bounds and negative coordinates.
        assert_eq!(sample_master_rgb(&buf, stride, 3, 2, -1, 0), None);
        assert_eq!(sample_master_rgb(&buf, stride, 3, 2, 0, -1), None);
        assert_eq!(sample_master_rgb(&buf, stride, 3, 2, -1, -1), None);
        assert_eq!(sample_master_rgb(&buf, stride, 3, 2, 3, 0), None);
        assert_eq!(sample_master_rgb(&buf, stride, 3, 2, 0, 2), None);
        assert_eq!(sample_master_rgb(&buf, stride, 0, 2, 0, 0), None);
        assert_eq!(sample_master_rgb(&buf, stride, 3, 0, 0, 0), None);
        // Truncated buffer or insufficient stride.
        assert_eq!(sample_master_rgb(&buf[..10], stride, 3, 2, 0, 1), None);
        assert_eq!(sample_master_rgb(&buf, 2, 3, 2, 0, 0), None);
    }

    #[test]
    fn format_readout_text_handles_positive_negative_and_none_rgb() {
        assert_eq!(
            format_readout_text(640, 480, Some((255, 136, 0)), true),
            "640,480 #FF8800 255,136,0"
        );
        assert_eq!(
            format_readout_text(-1920, -1080, Some((0x0A, 0xBC, 0xDE)), true),
            "-1920,-1080 #0ABCDE 10,188,222"
        );
        assert_eq!(
            format_readout_text(-1920, -1080, Some((0x0A, 0xBC, 0xDE)), false),
            "-1920,-1080 #0ABCDE"
        );
        assert_eq!(format_readout_text(120, 340, None, true), "120,340");
        assert_eq!(format_readout_text(-50, 75, None, false), "-50,75");
    }
}
