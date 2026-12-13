use super::*;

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

    pub(super) unsafe fn paint(&self) {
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
    pub(super) unsafe fn paint_chrome(&self, hdc: HDC, rc: &RECT) {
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

    pub(super) fn copy_selection(&mut self, cut: bool) -> bool {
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
    pub(super) fn request_close_after_copy(&mut self, copied: bool) {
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
    pub(super) fn notify_copy_failed(&mut self) {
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
    pub(super) fn paste_clipboard(&mut self) {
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
    pub(super) fn print_image(&mut self) {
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
    pub(super) fn save_png(&mut self) {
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
}

/// Returns `(hbmp, bits)`; `hbmp` is null on failure.
pub(super) unsafe fn make_dib(mem_dc: HDC, w: i32, h: i32) -> (HBITMAP, *mut u8) {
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
