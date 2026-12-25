use super::*;

const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;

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
        // Tab strip sits at the top directly below the toolbar.
        let vy = (TOOLBAR_H + TAB_H) as f32;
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
        // Paint chrome AFTER the image so zoomed/panned images never bleed
        // over the toolbar, top tab strip, or bottom status bar.
        self.paint_chrome(hdc, &rc);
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

    /// Top action band, top tab strip (directly below toolbar), and bottom
    /// status strip.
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

        // Tab strip (TIMGFRAME.PageControl1) at the top directly below the
        // toolbar: every open capture has a tab, an explicit close box, and a
        // `+` for opening another file.
        let tab_top = TOOLBAR_H;
        let tabs = RECT {
            left: 0,
            top: tab_top,
            right: rc.right,
            bottom: tab_top + TAB_H,
        };
        let brush = CreateSolidBrush(TOOLBAR_BG);
        FillRect(hdc, &tabs, brush);
        DeleteObject(brush as *mut _);
        let tab_edge = RECT {
            left: 0,
            top: tab_top + TAB_H - 1,
            right: rc.right,
            bottom: tab_top + TAB_H,
        };
        let brush = CreateSolidBrush(TOOLBAR_EDGE);
        FillRect(hdc, &tab_edge, brush);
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
                bottom: tab_top + TAB_H - 1,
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
                    top: tr.top,
                    right: tr.right,
                    bottom: tr.top + 2,
                };
                FillRect(hdc, &ar, accent);
                DeleteObject(accent as *mut _);
            }
            let display_name = ops::truncate_tab_name(&tab.name, 14);
            let name = wide(&display_name);
            TextOutW(
                hdc,
                tr.left + 6,
                tab_top + 4,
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
            bottom: tab_top + TAB_H - 1,
        };
        let brush = CreateSolidBrush(0x00FFFFFF);
        FillRect(hdc, &plus, brush);
        DeleteObject(brush as *mut _);
        let brush = CreateSolidBrush(TOOLBAR_EDGE);
        windows_sys::Win32::Graphics::Gdi::FrameRect(hdc, &plus, brush);
        DeleteObject(brush as *mut _);
        let plus_w = wide("+");
        TextOutW(hdc, plus.left + 6, tab_top + 3, plus_w.as_ptr(), 1);

        // Bottom status bar with `1/N` tab counter, dimensions, zoom %, and selection W×H.
        let sb = RECT {
            left: 0,
            top: rc.bottom - STATUS_H,
            right: rc.right,
            bottom: rc.bottom,
        };
        let brush = CreateSolidBrush(TOOLBAR_BG);
        FillRect(hdc, &sb, brush);
        DeleteObject(brush as *mut _);
        let sb_edge = RECT {
            left: 0,
            top: rc.bottom - STATUS_H,
            right: rc.right,
            bottom: rc.bottom - STATUS_H + 1,
        };
        let brush = CreateSolidBrush(TOOLBAR_EDGE);
        FillRect(hdc, &sb_edge, brush);
        DeleteObject(brush as *mut _);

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
        let status = ops::format_status_bar(
            self.active_tab,
            self.tabs.len(),
            self.image_width(),
            self.image_height(),
            &zoom_label,
            sel_size,
            self.status_message.as_deref(),
        );
        let status_w = wide(&status);
        TextOutW(
            hdc,
            6,
            rc.bottom - STATUS_H + 3,
            status_w.as_ptr(),
            (status_w.len() - 1) as i32,
        );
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
            for row in 0..sh as usize {
                let sy = (y0 as usize) + (sh as usize - 1 - row);
                let dy = row * stride;
                for col in 0..sw as usize {
                    let sx = x0 as usize + col;
                    let p = match mask_sel {
                        Some(sel)
                            if !selection::point_in_selection(
                                sx as i32,
                                sy as i32,
                                sel,
                                self.sel_mode,
                                &self.freehand,
                            ) =>
                        {
                            [255, 255, 255, 255]
                        }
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
            self.sync_active_tab();
            let n = self.tabs.len() + 1;
            self.tabs.push(Tab::new(
                crate::i18n::t("prev.tab_clipboard").replace("{n}", &n.to_string()),
                img.clone(),
            ));
            self.load_tab_state(self.tabs.len() - 1);
        }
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

    /// Pure-disk helper for Save All: writes tab 0 to `base_path` and tab `i`
    /// (`i >= 1`) to `<stem>_<i+1>.<ext>` in the same directory.
    pub(super) fn save_all_to_base(
        &self,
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
        for (i, tab) in self.tabs.iter().enumerate() {
            let p = if i == 0 {
                base_path.to_path_buf()
            } else {
                parent.join(format!("{stem}_{}.{ext}", i + 1))
            };
            tab.image.save_auto(&p)?;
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
    SelectObject(mem_dc, hbmp as *mut std::ffi::c_void);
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
