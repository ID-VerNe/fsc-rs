use super::*;
use windows_sys::Win32::Graphics::Gdi::{HBRUSH, HPEN};

const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;

/// Persistent GDI brushes and pens reused across `WM_PAINT` frames so the
/// preview window never creates or destroys GDI objects during painting.
pub(super) struct GdiCache {
    pub(super) mat_brush: HBRUSH,
    pub(super) toolbar_bg_brush: HBRUSH,
    pub(super) toolbar_edge_brush: HBRUSH,
    pub(super) white_brush: HBRUSH,
    pub(super) inactive_tab_brush: HBRUSH,
    pub(super) active_accent_brush: HBRUSH,
    pub(super) sel_pen: HPEN,
    pub(super) black_pen: HPEN,
}

impl GdiCache {
    #[cfg(test)]
    pub(super) const fn empty() -> Self {
        Self {
            mat_brush: std::ptr::null_mut(),
            toolbar_bg_brush: std::ptr::null_mut(),
            toolbar_edge_brush: std::ptr::null_mut(),
            white_brush: std::ptr::null_mut(),
            inactive_tab_brush: std::ptr::null_mut(),
            active_accent_brush: std::ptr::null_mut(),
            sel_pen: std::ptr::null_mut(),
            black_pen: std::ptr::null_mut(),
        }
    }

    pub(super) unsafe fn create() -> Self {
        let pal = crate::theme::current();
        Self {
            mat_brush: CreateSolidBrush(pal.mat_bg.to_colorref()),
            toolbar_bg_brush: CreateSolidBrush(pal.panel_bg.to_colorref()),
            toolbar_edge_brush: CreateSolidBrush(pal.border.to_colorref()),
            white_brush: CreateSolidBrush(pal.surface_bg.to_colorref()),
            inactive_tab_brush: CreateSolidBrush(pal.inactive_tab_bg.to_colorref()),
            active_accent_brush: CreateSolidBrush(pal.accent.to_colorref()),
            sel_pen: CreatePen(PS_DOT, 1, pal.dual_stroke_accent.to_colorref()),
            black_pen: CreatePen(PS_SOLID, 1, pal.dual_stroke_base.to_colorref()),
        }
    }

    pub(super) unsafe fn destroy(&mut self) {
        let del = |h: &mut *mut std::ffi::c_void| {
            if !h.is_null() {
                DeleteObject(*h);
                *h = std::ptr::null_mut();
            }
        };
        del(&mut self.mat_brush);
        del(&mut self.toolbar_bg_brush);
        del(&mut self.toolbar_edge_brush);
        del(&mut self.white_brush);
        del(&mut self.inactive_tab_brush);
        del(&mut self.active_accent_brush);
        del(&mut self.sel_pen);
        del(&mut self.black_pen);
    }
}

impl Drop for GdiCache {
    fn drop(&mut self) {
        unsafe { self.destroy() };
    }
}

/// Source and destination rectangles for a `StretchBlt` clipped to the
/// `WM_PAINT` dirty rectangle (`PAINTSTRUCT::rcPaint`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ClippedBlit {
    pub(super) dst_x: i32,
    pub(super) dst_y: i32,
    pub(super) dst_w: i32,
    pub(super) dst_h: i32,
    pub(super) src_x: i32,
    pub(super) src_y: i32,
    pub(super) src_w: i32,
    pub(super) src_h: i32,
}

/// Intersect the image's destination rectangle `dst` with the `WM_PAINT` dirty
/// rectangle `dirty`, and map the intersection back to source-pixel-aligned
/// `StretchBlt` coordinates (with a 1-px margin for `HALFTONE` resampling).
///
/// Returns `None` when `dirty` does not overlap `dst` or the image is empty.
pub(super) fn clip_stretch_blt(
    dst: &RECT,
    dirty: &RECT,
    img_w: i32,
    img_h: i32,
) -> Option<ClippedBlit> {
    if img_w <= 0 || img_h <= 0 {
        return None;
    }
    let full_dw = dst.right - dst.left;
    let full_dh = dst.bottom - dst.top;
    if full_dw <= 0 || full_dh <= 0 {
        return None;
    }

    let clip_l = dst.left.max(dirty.left);
    let clip_t = dst.top.max(dirty.top);
    let clip_r = dst.right.min(dirty.right);
    let clip_b = dst.bottom.min(dirty.bottom);
    if clip_r <= clip_l || clip_b <= clip_t {
        return None;
    }

    // Fast path: full image is dirty, no sub-rect calculation needed.
    if clip_l <= dst.left && clip_t <= dst.top && clip_r >= dst.right && clip_b >= dst.bottom {
        return Some(ClippedBlit {
            dst_x: dst.left,
            dst_y: dst.top,
            dst_w: full_dw,
            dst_h: full_dh,
            src_x: 0,
            src_y: 0,
            src_w: img_w,
            src_h: img_h,
        });
    }

    let dw = full_dw as i64;
    let dh = full_dh as i64;
    let iw = img_w as i64;
    let ih = img_h as i64;

    // Map clipped destination range to source pixel range with a 1-px margin
    // so HALFTONE filtering matches full-image blits at dirty-rect edges.
    let src_l = ((((clip_l - dst.left) as i64) * iw) / dw)
        .saturating_sub(1)
        .clamp(0, iw - 1);
    let src_t = ((((clip_t - dst.top) as i64) * ih) / dh)
        .saturating_sub(1)
        .clamp(0, ih - 1);
    let src_r = ((((clip_r - dst.left) as i64) * iw + dw - 1) / dw + 1).clamp(src_l + 1, iw);
    let src_b = ((((clip_b - dst.top) as i64) * ih + dh - 1) / dh + 1).clamp(src_t + 1, ih);

    // Project the snapped source range back into destination coordinates so
    // the stretch ratio matches the full image (GDI clips any 1-px overhang
    // to `rcPaint` automatically).
    let out_dst_l = dst.left + ((src_l * dw) / iw) as i32;
    let out_dst_t = dst.top + ((src_t * dh) / ih) as i32;
    let out_dst_r = dst.left + ((src_r * dw + iw - 1) / iw) as i32;
    let out_dst_b = dst.top + ((src_b * dh + ih - 1) / ih) as i32;

    Some(ClippedBlit {
        dst_x: out_dst_l,
        dst_y: out_dst_t,
        dst_w: (out_dst_r - out_dst_l).max(1),
        dst_h: (out_dst_b - out_dst_t).max(1),
        src_x: src_l as i32,
        src_y: src_t as i32,
        src_w: (src_r - src_l) as i32,
        src_h: (src_b - src_t) as i32,
    })
}

/// Build the 40-byte `BITMAPINFOHEADER` for a CF_DIB. Pure so the header
/// layout can be unit-tested without a window or the clipboard (issue #52).
///
/// `stride` is the row byte count (width × 4). `biSizeImage` is the image
/// byte count as `u32`; `biHeight` stays positive for the bottom-up row
/// order CF_DIB readers expect.
pub(super) fn dib_header(width: i32, height: i32, stride: usize) -> [u8; 40] {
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
    pub(super) fn view_rect(&self) -> Option<(RECT, f32)> {
        let image = self.image.as_ref()?;
        let mut rc = RECT::default();
        unsafe {
            GetClientRect(self.hwnd, &mut rc);
        }
        let cw = (rc.right - rc.left).max(1) as f32;
        let ch = (rc.bottom - rc.top).max(1) as f32;
        let iw = image.width.max(1) as f32;
        let ih = image.height.max(1) as f32;
        let toolbar_h = self.toolbar_h();
        let tab_h = self.tab_h();
        let status_h = self.status_h();
        let band = (toolbar_h + tab_h + status_h) as f32;
        // Tab strip sits at the top directly below the toolbar.
        let vy = (toolbar_h + tab_h) as f32;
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

    /// Effective zoom percentage (accounting for Fit mode's actual scale).
    pub(super) fn effective_zoom_percent(&self) -> f32 {
        if self.fit {
            self.view_rect()
                .map(|(_, z)| (z * 100.0).clamp(1.0, 1600.0))
                .unwrap_or(self.zoom)
        } else {
            self.zoom
        }
    }

    /// Rebuild cached GDI brushes/pens after a Windows High Contrast or
    /// system colour change (`WM_SYSCOLORCHANGE`).
    pub(super) fn refresh_theme(&mut self) {
        unsafe {
            self.gdi.destroy();
            self.gdi = GdiCache::create();
        }
    }

    /// Formatted bottom status-bar text shared by GDI rendering and UIA.
    pub(super) fn status_bar_text(&self) -> String {
        let zoom_label = if self.fit {
            format!(
                "{} ({:.0}%)",
                crate::i18n::t("tb.fit"),
                self.effective_zoom_percent()
            )
        } else {
            format!("{:.0}%", self.zoom)
        };
        let sel_size = self
            .sel
            .filter(|s| !s.is_empty())
            .map(|s| (s.width(), s.height()));
        ops::format_status_bar(
            self.active_tab,
            self.tabs.len(),
            self.image_width(),
            self.image_height(),
            &zoom_label,
            sel_size,
            self.status_message.as_deref(),
        )
    }

    pub(super) unsafe fn paint(&self, hdc: HDC, dirty: &RECT) {
        if hdc.is_null() {
            return;
        }
        let mut rc = RECT::default();
        GetClientRect(self.hwnd, &mut rc);
        let paint_rc = if dirty.right > dirty.left && dirty.bottom > dirty.top {
            *dirty
        } else {
            rc
        };

        // Mat behind the image — only fill the dirty rectangle.
        FillRect(hdc, &paint_rc, self.gdi.mat_brush);

        if let Some((dst, _z)) = self.view_rect() {
            if !self.hbmp.is_null() && !self.mem_dc.is_null() {
                if let Some(blit) =
                    clip_stretch_blt(&dst, &paint_rc, self.image_width(), self.image_height())
                {
                    SetStretchBltMode(hdc, HALFTONE);
                    StretchBlt(
                        hdc,
                        blit.dst_x,
                        blit.dst_y,
                        blit.dst_w,
                        blit.dst_h,
                        self.mem_dc,
                        blit.src_x,
                        blit.src_y,
                        blit.src_w,
                        blit.src_h,
                        SRCCOPY,
                    );
                }
            }
            if paint_rc.bottom > self.toolbar_h() + self.tab_h()
                && paint_rc.top < rc.bottom - self.status_h()
            {
                self.paint_selection(hdc);
            }
        }
        // Paint chrome AFTER the image so zoomed/panned images never bleed
        // over the toolbar, top tab strip, or bottom status bar.
        self.paint_chrome(hdc, &rc, &paint_rc);
        if self.focus.has_focus
            && self.focus.zone() == PreviewZone::Canvas
            && paint_rc.bottom > TOOLBAR_H + TAB_H
            && paint_rc.top < rc.bottom - STATUS_H
        {
            let canvas_rc = RECT {
                left: 1,
                top: TOOLBAR_H + TAB_H + 1,
                right: rc.right - 1,
                bottom: rc.bottom - STATUS_H - 1,
            };
            draw_focus_ring(hdc, &canvas_rc);
        }
    }

    /// Draw the selection outline, the six modes' shapes and the eight
    /// handles (spec 04 §11). GDI has no alpha compositing here, so the
    /// outside is not dimmed; the mode outline and handles make the
    /// selection unambiguous.
    pub(super) unsafe fn paint_selection(&self, hdc: HDC) {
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
        let hollow = GetStockObject(NULL_BRUSH);
        let old_b = SelectObject(hdc, hollow as *mut _);
        let old_bk = SetBkMode(hdc, TRANSPARENT as i32);
        let free_pts: Option<Vec<_>> =
            if matches!(self.sel_mode, SelMode::Freehand | SelMode::Freehand2)
                && self.freehand.len() >= 2
            {
                Some(
                    self.freehand
                        .iter()
                        .map(|&(x, y)| {
                            let (px, py) = map(x, y);
                            windows_sys::Win32::Foundation::POINT { x: px, y: py }
                        })
                        .collect(),
                )
            } else {
                None
            };
        // Dual-tone selection outline (WCAG 1.4.11): solid dark base stroke
        // with a dashed yellow overlay, so the outline stays visible on both
        // bright and dark images (mirrors the capture overlays).
        for pen in [self.gdi.black_pen, self.gdi.sel_pen] {
            let old = SelectObject(hdc, pen as *mut _);
            match self.sel_mode {
                SelMode::Oval => {
                    Ellipse(hdc, l, t, r, b);
                }
                SelMode::RoundRect => {
                    RoundRect(hdc, l, t, r, b, 14, 14);
                }
                SelMode::Freehand | SelMode::Freehand2 if self.freehand.len() >= 2 => {
                    if let Some(pts) = &free_pts {
                        Polyline(hdc, pts.as_ptr(), pts.len() as i32);
                    }
                }
                _ => {
                    Rectangle(hdc, l, t, r, b);
                }
            }
            SelectObject(hdc, old);
        }
        SelectObject(hdc, old_b);
        SetBkMode(hdc, old_bk);

        // 8 handles: corners, edge midpoints.
        let hs = crate::dpi::scale_i32(3, self.dpi()).max(3);
        let hx = [l, (l + r) / 2, r];
        let hy = [t, (t + b) / 2, b];
        let oldp = SelectObject(hdc, self.gdi.black_pen as *mut _);
        let oldb = SelectObject(hdc, hollow as *mut _);
        for (i, &x) in hx.iter().enumerate() {
            for (j, &y) in hy.iter().enumerate() {
                if i == 1 && j == 1 {
                    continue;
                }
                let hr = RECT {
                    left: x - hs,
                    top: y - hs,
                    right: x + hs,
                    bottom: y + hs,
                };
                FillRect(hdc, &hr, self.gdi.white_brush);
                Rectangle(hdc, hr.left, hr.top, hr.right, hr.bottom);
            }
        }
        SelectObject(hdc, oldb);
        SelectObject(hdc, oldp);
    }

    /// Top action band, top tab strip (directly below toolbar), and bottom
    /// status strip. Skips bands that do not intersect `dirty`.
    pub(super) unsafe fn paint_chrome(&self, hdc: HDC, rc: &RECT, dirty: &RECT) {
        let dpi = self.dpi();
        let s = |v: i32| crate::dpi::scale_i32(v, dpi);
        let tb_h = self.toolbar_h();
        let tab_h = self.tab_h();
        let status_h = self.status_h();

        let need_toolbar = dirty.top < tb_h;
        let tab_top = tb_h;
        let need_tabs = dirty.top < tab_top + tab_h && dirty.bottom > tab_top;
        let need_status = dirty.bottom > rc.bottom - status_h;
        if !need_toolbar && !need_tabs && !need_status {
            return;
        }

        let old = SelectObject(hdc, GetStockObject(DEFAULT_GUI_FONT));
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, crate::theme::current().ink.to_colorref());

        if need_toolbar {
            let tb = RECT {
                left: 0,
                top: 0,
                right: rc.right,
                bottom: tb_h,
            };
            FillRect(hdc, &tb, self.gdi.toolbar_bg_brush);
            let edge = RECT {
                left: 0,
                top: tb_h - 1,
                right: rc.right,
                bottom: tb_h,
            };
            FillRect(hdc, &edge, self.gdi.toolbar_edge_brush);

            let tier = active_tier();
            let slots = Self::toolbar_buttons();
            let (_, _, base_inset) = toolbar_metrics(tier);
            let inset = s(base_inset);
            let tb_focused_pos = (self.focus.has_focus
                && self.focus.zone() == PreviewZone::Toolbar)
                .then(|| self.focus.index_for(PreviewZone::Toolbar));
            for (pos, r) in toolbar_layout_for_dpi(tier, rc.right, &slots, dpi)
                .into_iter()
                .enumerate()
            {
                let label = slots[r.idx].0;
                let rect = RECT {
                    left: r.left,
                    top: r.top,
                    right: r.left + r.w,
                    bottom: r.top + r.h,
                };
                FillRect(hdc, &rect, self.gdi.white_brush);
                windows_sys::Win32::Graphics::Gdi::FrameRect(
                    hdc,
                    &rect,
                    self.gdi.toolbar_edge_brush,
                );
                let text = wide(crate::i18n::t(label));
                let dy = ((r.h - s(16)) / 2).max(2);
                TextOutW(
                    hdc,
                    r.left + inset,
                    r.top + dy,
                    text.as_ptr(),
                    (text.len() - 1) as i32,
                );
                if tb_focused_pos == Some(pos) {
                    draw_focus_ring(hdc, &rect);
                }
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
            TextOutW(
                hdc,
                s(8),
                s(72 + 7),
                info_w.as_ptr(),
                (info_w.len() - 1) as i32,
            );
        }

        if need_tabs {
            // Tab strip (TIMGFRAME.PageControl1) at the top directly below the
            // toolbar: every open capture has a tab, an explicit >=24x24 logical px
            // close box, and a >=24x24 logical px `+` button for opening another file.
            let tab_layout = tab_strip_layout(self.tabs.len(), rc.right, dpi);
            FillRect(hdc, &tab_layout.strip_rect, self.gdi.toolbar_bg_brush);
            let tab_edge = RECT {
                left: 0,
                top: tab_layout.strip_rect.bottom - 1,
                right: rc.right,
                bottom: tab_layout.strip_rect.bottom,
            };
            FillRect(hdc, &tab_edge, self.gdi.toolbar_edge_brush);

            let x_half = s(4).max(3);
            let accent_h = s(2).max(2);
            for slot in &tab_layout.tabs {
                let tab = &self.tabs[slot.idx];
                let tr = slot.rect;
                let bg_brush = if slot.idx == self.active_tab {
                    self.gdi.white_brush
                } else {
                    self.gdi.inactive_tab_brush
                };
                FillRect(hdc, &tr, bg_brush);
                windows_sys::Win32::Graphics::Gdi::FrameRect(hdc, &tr, self.gdi.toolbar_edge_brush);
                if slot.idx == self.active_tab {
                    let ar = RECT {
                        left: tr.left,
                        top: tr.top,
                        right: tr.right,
                        bottom: tr.top + accent_h,
                    };
                    FillRect(hdc, &ar, self.gdi.active_accent_brush);
                }
                let display_name = ops::format_tab_label(&tab.name, tab.dirty, 14);
                let name = wide(&display_name);
                TextOutW(
                    hdc,
                    tr.left + s(6),
                    tr.top + ((tr.bottom - tr.top - s(16)) / 2).max(2),
                    name.as_ptr(),
                    (name.len() - 1) as i32,
                );
                // Close box: painted bounds match slot.close_rect (>= 24x24 logical px).
                let cr = slot.close_rect;
                let sep = RECT {
                    left: cr.left,
                    top: cr.top + s(3),
                    right: cr.left + 1,
                    bottom: cr.bottom - s(3),
                };
                FillRect(hdc, &sep, self.gdi.toolbar_edge_brush);
                let cx = (cr.left + cr.right) / 2;
                let cy = (cr.top + cr.bottom) / 2;
                MoveToEx(hdc, cx - x_half, cy - x_half, std::ptr::null_mut());
                LineTo(hdc, cx + x_half, cy + x_half);
                MoveToEx(hdc, cx + x_half, cy - x_half, std::ptr::null_mut());
                LineTo(hdc, cx - x_half, cy + x_half);
            }
            // Plus button: painted bounds match tab_layout.plus_rect (>= 24x24 logical px).
            let plus = tab_layout.plus_rect;
            FillRect(hdc, &plus, self.gdi.white_brush);
            windows_sys::Win32::Graphics::Gdi::FrameRect(hdc, &plus, self.gdi.toolbar_edge_brush);
            let plus_w = wide("+");
            TextOutW(
                hdc,
                plus.left + ((plus.right - plus.left - s(8)) / 2).max(2),
                plus.top + ((plus.bottom - plus.top - s(16)) / 2).max(2),
                plus_w.as_ptr(),
                1,
            );

            if self.focus.has_focus && self.focus.zone() == PreviewZone::Tabs {
                let items = tab_focus_items(self.tabs.len(), rc.right);
                if let Some(&(_, focus_rc)) = items.get(self.focus.index_for(PreviewZone::Tabs)) {
                    draw_focus_ring(hdc, &focus_rc);
                }
            }
        }

        if need_status {
            // Bottom status bar with `1/N` tab counter, dimensions, zoom %, and selection W×H.
            let sb = RECT {
                left: 0,
                top: rc.bottom - status_h,
                right: rc.right,
                bottom: rc.bottom,
            };
            FillRect(hdc, &sb, self.gdi.toolbar_bg_brush);
            let sb_edge = RECT {
                left: 0,
                top: rc.bottom - status_h,
                right: rc.right,
                bottom: rc.bottom - status_h + 1,
            };
            FillRect(hdc, &sb_edge, self.gdi.toolbar_edge_brush);

            let status = self.status_bar_text();
            let status_w = wide(&status);
            TextOutW(
                hdc,
                s(6),
                rc.bottom - status_h + s(3),
                status_w.as_ptr(),
                (status_w.len() - 1) as i32,
            );
        }
        SelectObject(hdc, old);
    }

    /// Copy the active selection (used by `Ctrl+X` and selection copies).
    ///
    /// Returns `false` without touching the clipboard when there is no image
    /// or the selection box is empty.
    pub(super) fn copy_selection(&mut self, cut: bool) -> bool {
        let Some(sel) = self.sel else {
            return false;
        };
        let Some(img) = self.image.as_ref() else {
            return false;
        };
        let (w, h) = (img.width as i32, img.height as i32);
        let (x0, y0) = (sel.l.max(0), sel.t.max(0));
        let (x1, y1) = (sel.r.min(w), sel.b.min(h));
        if x1 - x0 <= 0 || y1 - y0 <= 0 {
            return false;
        }
        let ok = self.copy_rect_to_clipboard(x0, y0, x1, y1, Some(sel));
        if ok && cut {
            self.delete_selection();
        }
        ok
    }

    /// Copy the selection if one is active, or the whole image if no selection
    /// exists (used by `Ctrl+C`, toolbar `Copy`, context menu `Copy`, and menu bar).
    pub(super) fn copy_image_or_selection(&mut self, cut: bool) -> bool {
        if self.sel.filter(|s| !s.is_empty()).is_some() {
            return self.copy_selection(cut);
        }
        if cut {
            return false;
        }
        let Some(img) = self.image.as_ref() else {
            return false;
        };
        let (w, h) = (img.width as i32, img.height as i32);
        if w <= 0 || h <= 0 {
            return false;
        }
        self.copy_rect_to_clipboard(0, 0, w, h, None)
    }

    fn copy_rect_to_clipboard(
        &self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        mask_sel: Option<SelBox>,
    ) -> bool {
        let Some(img) = self.image.as_ref() else {
            return false;
        };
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
                windows_sys::Win32::Foundation::GlobalFree(handle);
                return false;
            }
            std::slice::from_raw_parts_mut(base, 40).copy_from_slice(&header);
            let pixels = std::slice::from_raw_parts_mut(base.add(40), stride * sh as usize);
            let mask = mask_sel
                .map(|sel| selection::SelectionMask::new(sel, self.sel_mode, &self.freehand));
            for row in 0..sh as usize {
                let sy = (y0 as usize) + (sh as usize - 1 - row);
                let dy = row * stride;
                for col in 0..sw as usize {
                    let sx = x0 as usize + col;
                    let p = match &mask {
                        Some(m) if !m.contains(sx as i32, sy as i32) => [255, 255, 255, 255],
                        _ => img.get(sx as u32, sy as u32),
                    };
                    let o = dy + col * 4;
                    pixels[o] = p[2];
                    pixels[o + 1] = p[1];
                    pixels[o + 2] = p[0];
                    pixels[o + 3] = 255;
                }
            }
            GlobalUnlock(handle);
            if !crate::editor::clipboard::open_clipboard_with_retry(self.hwnd) {
                windows_sys::Win32::Foundation::GlobalFree(handle);
                return false;
            }
            EmptyClipboard();
            let stored = SetClipboardData(CF_DIB, handle);
            if stored.is_null() {
                windows_sys::Win32::Foundation::GlobalFree(handle);
            }
            CloseClipboard();
            !stored.is_null()
        }
    }

    /// Copy the active selection or whole image, emit visual and assistive-
    /// technology status feedback on success, or show an error on failure.
    /// Closes the active tab (or preview window if it is the last tab) only
    /// when `close_after` is `true` (`Ctrl+Shift+C` / `Copy and Close`).
    pub(super) fn copy_with_feedback(&mut self, close_after: bool) -> bool {
        let copied = self.copy_image_or_selection(false);
        self.finish_copy_with_feedback(copied, close_after);
        copied
    }

    /// Apply the post-copy state transitions for a completed copy attempt.
    /// Split from [`Self::copy_with_feedback`] so headless tests can verify
    /// success and failure paths without touching the live OS clipboard.
    pub(super) fn finish_copy_with_feedback(&mut self, copied: bool, close_after: bool) {
        if !copied {
            self.notify_copy_failed();
            return;
        }
        if close_after {
            let closing_window = self.tabs.len() <= 1;
            if closing_window {
                if !self.hwnd.is_null() {
                    unsafe { KillTimer(self.hwnd, STATUS_CLEAR_TIMER) };
                }
                self.status_message = None;
                self.request_close_after_copy(true);
            } else {
                self.request_close_after_copy(true);
                self.set_status_message(crate::i18n::t("prev.status_copied").to_string());
            }
        } else {
            self.set_status_message(crate::i18n::t("prev.status_copied").to_string());
        }
    }

    /// Set a transient bottom status bar message, restart the auto-clear
    /// timer, and raise a Win32 live-region notification for screen readers
    /// without moving keyboard focus.
    pub(super) fn set_status_message(&mut self, msg: String) {
        if !self.hwnd.is_null() {
            unsafe { KillTimer(self.hwnd, STATUS_CLEAR_TIMER) };
        }
        self.status_message = Some(msg);
        if !self.hwnd.is_null() {
            unsafe {
                SetTimer(self.hwnd, STATUS_CLEAR_TIMER, STATUS_CLEAR_MS, None);
                NotifyWinEvent(
                    EVENT_OBJECT_LIVEREGIONCHANGED,
                    self.hwnd,
                    OBJID_CLIENT,
                    CHILDID_SELF as i32,
                );
            }
            self.invalidate();
        }
    }

    /// Clear any active transient status bar message and stop its timer.
    pub(super) fn clear_status_message(&mut self) {
        if !self.hwnd.is_null() {
            unsafe { KillTimer(self.hwnd, STATUS_CLEAR_TIMER) };
        }
        if self.status_message.take().is_some() && !self.hwnd.is_null() {
            self.invalidate();
        }
    }

    /// After an explicit Copy-and-Close (`Ctrl+Shift+C`) succeeds, close the
    /// active tab (switching to an adjacent tab if others remain, or
    /// destroying the preview window when it was the last tab). A failed copy
    /// leaves the tab and window open.
    pub(super) fn request_close_after_copy(&mut self, copied: bool) {
        if !copied {
            return;
        }
        if !self.tabs.is_empty() {
            self.close_tab(self.active_tab);
            return;
        }
        self.closed = true;
        if !self.hwnd.is_null() {
            defer_action(DeferredAction::DestroyWindow(self.hwnd));
        }
    }

    /// The clipboard write could not be completed (empty selection, clipboard
    /// busy, or `SetClipboardData` rejected the handle). Show a readable
    /// status instead of closing the preview.
    pub(super) fn notify_copy_failed(&mut self) {
        defer_action(DeferredAction::MessageBoxError {
            hwnd: self.hwnd,
            text: crate::i18n::t("err.copy_failed").to_string(),
        });
    }

    /// Paste a `CF_DIB` or `CF_DIBV5` as a new tab. When the clipboard has no
    /// bitmap, the original shows a user-visible error (spec 04 §11), not a
    /// no-op.
    pub(super) fn paste_clipboard(&mut self) {
        unsafe {
            if !crate::editor::clipboard::open_clipboard_with_retry(self.hwnd) {
                return;
            }
            let handle = {
                let h = GetClipboardData(CF_DIBV5);
                if h.is_null() {
                    GetClipboardData(CF_DIB)
                } else {
                    h
                }
            };
            if handle.is_null() {
                CloseClipboard();
                defer_action(DeferredAction::MessageBoxError {
                    hwnd: self.hwnd,
                    text: crate::i18n::t("err.clipboard_empty").to_string(),
                });
                return;
            }
            let size = GlobalSize(handle);
            let base = GlobalLock(handle) as *const u8;
            if base.is_null() || size < 40 {
                if !base.is_null() {
                    GlobalUnlock(handle);
                }
                CloseClipboard();
                return;
            }
            let bytes = std::slice::from_raw_parts(base, size);
            let decoded = ops::decode_dib(bytes);
            GlobalUnlock(handle);
            CloseClipboard();

            let Some(img) = decoded else {
                defer_action(DeferredAction::MessageBoxError {
                    hwnd: self.hwnd,
                    text: crate::i18n::t("err.clipboard_format").to_string(),
                });
                return;
            };
            self.add_pasted_tab(img);
        }
    }

    /// Add a clipboard-pasted image as a new dirty tab and switch to it.
    pub(super) fn add_pasted_tab(&mut self, img: RgbaImage) {
        self.sync_active_tab();
        let n = self.tabs.len() + 1;
        let mut tab = Tab::new(
            crate::i18n::t("prev.tab_clipboard").replace("{n}", &n.to_string()),
            img,
        );
        tab.mark_dirty();
        self.tabs.push(tab);
        self.load_tab_state(self.tabs.len() - 1);
        self.notify_tabs_added();
    }

    /// Print through the registered PNG print verb (the OS print dialog owns
    /// page range/orientation). The original's full `Print_*` dialog state is
    /// recorded in spec 04 §7 but its bodies are not recovered (gap #4).
    pub(super) fn print_image(&mut self) {
        let Some(img) = self.image.as_ref() else {
            return;
        };
        cleanup_stale_print_files(&std::env::temp_dir(), std::time::Duration::from_secs(300));
        let path = unique_print_temp_path(&std::env::temp_dir());
        if img.save_png(&path).is_err() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        defer_action(DeferredAction::PrintFile {
            hwnd: self.hwnd,
            path,
        });
    }

    /// Save through `FSC_RS_OUT` or the native save-as dialog.
    pub(super) fn save_png(&mut self) {
        let env_target = std::env::var_os("FSC_RS_OUT")
            .and_then(|s| s.into_string().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from);
        if let Some(path) = env_target {
            if self.save_to(&path).is_err() {
                defer_action(DeferredAction::MessageBoxError {
                    hwnd: self.hwnd,
                    text: crate::i18n::t("err.save").to_string(),
                });
            }
        } else {
            defer_action(DeferredAction::SaveDialog {
                hwnd: self.hwnd,
                all_tabs: false,
            });
        }
    }

    /// Save all open tabs to a chosen base path (`<stem>.png`, `<stem>_2.png`, ...).
    pub(super) fn save_all_tabs(&mut self) {
        self.sync_active_tab();
        if self.tabs.len() <= 1 {
            self.save_png();
            return;
        }
        let env_target = std::env::var_os("FSC_RS_OUT")
            .and_then(|s| s.into_string().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from);
        if let Some(base_path) = env_target {
            if self.save_all_to_base(&base_path).is_err() {
                defer_action(DeferredAction::MessageBoxError {
                    hwnd: self.hwnd,
                    text: crate::i18n::t("err.save").to_string(),
                });
            }
        } else {
            defer_action(DeferredAction::SaveDialog {
                hwnd: self.hwnd,
                all_tabs: true,
            });
        }
    }

    /// Snapshot the active tab's image along with its stable `(tab_id, edit_rev)`
    /// for asynchronous single-tab Save As.
    pub(super) fn snapshot_active_tab_save(&mut self) -> Option<ActiveTabSaveSnapshot> {
        self.sync_active_tab();
        if let Some(tab) = self.tabs.get(self.active_tab) {
            return Some(ActiveTabSaveSnapshot {
                image: Arc::clone(&tab.image),
                tab_meta: Some((tab.id, tab.edit_rev)),
            });
        }
        self.image.as_ref().map(|img| ActiveTabSaveSnapshot {
            image: Arc::clone(img),
            tab_meta: None,
        })
    }

    /// Snapshot all open tabs as `(Arc<RgbaImage>, PathBuf, tab_id, edit_rev)`
    /// tuples using `<base_path>` for tab 0 and `<stem>_<i+1>.<ext>` for tab
    /// `i >= 1`. O(1) per tab (atomic refcount bump only, zero pixel clones).
    pub(super) fn snapshot_all_tab_saves_with_meta(
        &mut self,
        base_path: &std::path::Path,
    ) -> Vec<(Arc<RgbaImage>, std::path::PathBuf, u64, u64)> {
        self.sync_active_tab();
        let parent = base_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let stem = base_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Screenshot");
        let ext = base_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("png");
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let p = if i == 0 {
                    base_path.to_path_buf()
                } else {
                    parent.join(format!("{stem}_{}.{ext}", i + 1))
                };
                (Arc::clone(&tab.image), p, tab.id, tab.edit_rev)
            })
            .collect()
    }

    /// Snapshot all open tabs as `(Arc<RgbaImage>, PathBuf)` pairs using
    /// `<base_path>` for tab 0 and `<stem>_<i+1>.<ext>` for tab `i >= 1`.
    /// O(1) per tab (atomic refcount bump only, zero pixel buffer clones).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn snapshot_all_tab_saves(
        &mut self,
        base_path: &std::path::Path,
    ) -> Vec<(Arc<RgbaImage>, std::path::PathBuf)> {
        self.snapshot_all_tab_saves_with_meta(base_path)
            .into_iter()
            .map(|(img, path, _, _)| (img, path))
            .collect()
    }

    /// Pure-disk helper for Save All: writes tab 0 to `base_path` and tab `i`
    /// (`i >= 1`) to `<stem>_<i+1>.<ext>` in the same directory, clearing each
    /// saved tab's dirty flag.
    pub(super) fn save_all_to_base(
        &mut self,
        base_path: &std::path::Path,
    ) -> std::io::Result<Vec<std::path::PathBuf>> {
        let parent = base_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let stem = base_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Screenshot");
        let ext = base_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("png");
        let mut written = Vec::with_capacity(self.tabs.len());
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            let p = if i == 0 {
                base_path.to_path_buf()
            } else {
                parent.join(format!("{stem}_{}.{ext}", i + 1))
            };
            tab.image.save_auto(&p)?;
            tab.dirty = false;
            written.push(p);
        }
        Ok(written)
    }
}

/// Returns `(hbmp, bits)`; `hbmp` is null on failure.
pub(super) unsafe fn make_dib(mem_dc: HDC, w: i32, h: i32) -> (HBITMAP, *mut u8) {
    let Some((hbmp, bits)) = crate::win32_gdi::create_top_down_dib(w, h, 32) else {
        return (std::ptr::null_mut(), std::ptr::null_mut());
    };
    SelectObject(mem_dc, hbmp);
    (hbmp, bits)
}

const PRINT_TMP_PREFIX: &str = "fsc-rs-print-";
static PRINT_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Build a unique print temporary file path in `dir` containing the process ID,
/// a nanosecond UNIX timestamp, and a monotonic sequence counter.
pub(super) fn unique_print_temp_path(dir: &std::path::Path) -> std::path::PathBuf {
    let pid = std::process::id();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = PRINT_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    dir.join(format!("{PRINT_TMP_PREFIX}{pid}-{ts}-{seq}.png"))
}

/// Best-effort removal of stale `fsc-rs-print-*.png` files older than `max_age`.
pub(super) fn cleanup_stale_print_files(dir: &std::path::Path, max_age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with(PRINT_TMP_PREFIX) || !name_str.ends_with(".png") {
            continue;
        }
        let is_stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|mtime| now.duration_since(mtime).ok())
            .map(|age| age >= max_age)
            .unwrap_or(false);
        if is_stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Invoke the OS `print` verb on `path` outside `with_live`, removing `path`
/// immediately on failure or after a short grace period on success so the
/// asynchronous print handler has time to read it.
pub(super) fn execute_print_file(hwnd: HWND, path: std::path::PathBuf) {
    let op = wide("print");
    let file = wide(&path.display().to_string());
    let result = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            hwnd,
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    if result as isize <= 32 {
        let _ = std::fs::remove_file(&path);
        show_error_box(hwnd, crate::i18n::t("err.no_print_app"));
    } else {
        let cleanup_path = path;
        let _ = std::thread::Builder::new()
            .name("fsc-print-cleanup".to_string())
            .spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(60));
                let _ = std::fs::remove_file(cleanup_path);
            });
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;

    #[test]
    fn unique_print_temp_path_has_pid_prefix_and_is_distinct() {
        let dir = std::env::temp_dir();
        let p1 = unique_print_temp_path(&dir);
        let p2 = unique_print_temp_path(&dir);
        assert_ne!(p1, p2);
        let name1 = p1.file_name().unwrap().to_str().unwrap();
        let pid_prefix = format!("{PRINT_TMP_PREFIX}{}-", std::process::id());
        assert!(name1.starts_with(&pid_prefix), "unexpected name: {name1}");
        assert!(name1.ends_with(".png"));
    }

    #[test]
    fn cleanup_stale_print_files_removes_matching_files_only() {
        let dir =
            std::env::temp_dir().join(format!("fsc_rs_print_cleanup_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let stale = unique_print_temp_path(&dir);
        let unrelated = dir.join("keep-me.png");
        std::fs::write(&stale, b"png").unwrap();
        std::fs::write(&unrelated, b"keep").unwrap();

        cleanup_stale_print_files(&dir, std::time::Duration::ZERO);
        assert!(!stale.exists(), "stale print temp file should be removed");
        assert!(unrelated.exists(), "unrelated file must be preserved");

        let _ = std::fs::remove_file(&unrelated);
        let _ = std::fs::remove_dir(&dir);
    }
}
