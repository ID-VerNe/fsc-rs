use super::*;

/// SPEC 04 §11: pan / rectangle / oval / freehand / freehand2 / rounded.
/// The two freehand modes differ only in whether the sampled points are
/// smoothed; both are exposed because the original menu exposes both.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SelMode {
    Pan,
    Rect,
    Oval,
    Freehand,
    Freehand2,
    RoundRect,
}

impl SelMode {
    /// Display label resolved through the i18n table at menu-build time.
    pub(super) fn label(self) -> &'static str {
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
pub(super) struct SelBox {
    pub(super) l: i32,
    pub(super) t: i32,
    pub(super) r: i32,
    pub(super) b: i32,
}

impl SelBox {
    pub(super) fn normalized(l: i32, t: i32, r: i32, b: i32, w: i32, h: i32) -> Self {
        let (l, r) = (l.min(r).clamp(0, w), l.max(r).clamp(0, w));
        let (t, b) = (t.min(b).clamp(0, h), t.max(b).clamp(0, h));
        Self { l, t, r, b }
    }
    pub(super) fn is_empty(self) -> bool {
        self.r - self.l < 2 || self.b - self.t < 2
    }
    pub(super) fn clamp(self, w: i32, h: i32) -> Self {
        Self {
            l: self.l.clamp(0, w),
            t: self.t.clamp(0, h),
            r: self.r.clamp(0, w),
            b: self.b.clamp(0, h),
        }
    }
}

pub(super) struct Tab {
    pub(super) name: String,
    pub(super) image: RgbaImage,
}

impl Preview {
    pub(super) fn sync_active_tab(&mut self) {
        if let (Some(img), Some(tab)) = (&self.image, self.tabs.get_mut(self.active_tab)) {
            tab.image = img.clone();
        }
    }

    pub(super) fn switch_tab(&mut self, i: usize) {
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

    pub(super) fn close_tab(&mut self, i: usize) {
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

    pub(super) fn close_other_tabs(&mut self) {
        self.sync_active_tab();
        let keep = self.tabs.remove(self.active_tab);
        self.tabs = vec![keep];
        self.active_tab = 0;
        self.invalidate();
    }

    pub(super) fn close_all_tabs(&mut self) {
        self.closed = true;
        unsafe { DestroyWindow(self.hwnd) };
    }

    pub(super) fn image_bounds(&self) -> Option<(i32, i32)> {
        self.image
            .as_ref()
            .map(|i| (i.width as i32, i.height as i32))
    }

    /// Convert a client point to image pixels using the same fitted rect
    /// the painter uses. `None` outside the displayed bitmap.
    pub(super) fn point_to_image(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        let (dst, z) = self.view_rect()?;
        if z <= 0.0 || !(dst.left..dst.right).contains(&x) || !(dst.top..dst.bottom).contains(&y) {
            return None;
        }
        let (w, h) = self.image_bounds()?;
        let ix = ((x - dst.left) as f32 / z).floor() as i32;
        let iy = ((y - dst.top) as f32 / z).floor() as i32;
        Some((ix.clamp(0, w - 1), iy.clamp(0, h - 1)))
    }

    pub(super) fn start_selection(&mut self, x: i32, y: i32) {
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

    pub(super) fn update_selection(&mut self, x: i32, y: i32) {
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

    pub(super) fn finish_selection(&mut self) {
        self.drag_origin = None;
        if let Some((w, h)) = self.image_bounds() {
            self.sel = self.sel.map(|s| s.clamp(w, h));
            if self.sel.map(|s| s.is_empty()).unwrap_or(true) {
                self.sel = None;
            }
        }
        self.invalidate();
    }

    pub(super) fn select_all(&mut self) {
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

    pub(super) fn crop_selection(&mut self) {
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

    pub(super) fn delete_selection(&mut self) {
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

    pub(super) fn replace_image(&mut self, image: RgbaImage) {
        self.image = Some(image.clone());
        unsafe { self.reload_dib(&image) };
        self.sync_active_tab();
        self.sel = None;
        self.invalidate();
    }
}
