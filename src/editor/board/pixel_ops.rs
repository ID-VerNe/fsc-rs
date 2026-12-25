use super::*;

pub(super) type SelectionBboxRgba = ((i64, i64, i64, i64), Vec<u8>);

impl Board {
    // --- canvas selection (spec 07 §10) ------------------------------------

    /// Build the region for the drag that just ended, from `sel_draw_start`
    /// / `sel_draw_pts` / the release point, in the current `sel_shape`.
    pub(super) fn build_sel_region(&self, up: Pos2) -> SelRegion {
        let start = self.sel_draw_start;
        let end = self.to_image(up);
        match self.sel_shape {
            SelShape::Rectangle | SelShape::Oval | SelShape::RoundRect => {
                let mut region = SelRegion::new_rect(Rect::from_two_pos(start, end));
                region.shape = self.sel_shape;
                region
            }
            SelShape::Freehand | SelShape::Polygon => {
                let mut pts = self.sel_draw_pts.clone();
                pts.push(end);
                let mut rect = Rect::from_two_pos(pts[0], pts[0]);
                for &p in &pts {
                    let mn = egui::pos2(rect.min.x.min(p.x), rect.min.y.min(p.y));
                    let mx = egui::pos2(rect.max.x.max(p.x), rect.max.y.max(p.y));
                    rect = Rect::from_two_pos(mn, mx);
                }
                SelRegion::new_lasso(self.sel_shape, pts, rect)
            }
        }
    }

    /// Rasterise the whole canvas selection into one pixel-layer-wide mask
    /// (`true` = inside the selection). Shape-specific math lives in
    /// `raster::selection_mask`; the rectangle is the identity.
    pub fn selection_mask(&self) -> Vec<bool> {
        let w = self.pixel_w;
        let h = self.pixel_h;
        let mut mask = vec![false; w * h];
        let Some(regions) = self.canvas_selection.as_ref() else {
            return mask;
        };
        for region in regions {
            let l = (region.rect.min.x.floor() as i64).max(0) as usize;
            let t = (region.rect.min.y.floor() as i64).max(0) as usize;
            let r = (region.rect.max.x.ceil() as i64).min(w as i64 - 1) as usize;
            let b = (region.rect.max.y.ceil() as i64).min(h as i64 - 1) as usize;
            if r < l || b < t {
                continue;
            }
            let rw = r - l + 1;
            let rh = b - t + 1;
            let shape = match region.shape {
                SelShape::Oval => 2,
                SelShape::Freehand | SelShape::Polygon => 3,
                SelShape::RoundRect => 1,
                SelShape::Rectangle => 0,
            };
            let pts: Vec<(f32, f32)> = region
                .pts
                .iter()
                .map(|p| (p.x - l as f32, p.y - t as f32))
                .collect();
            let sub = raster::selection_mask(shape, &pts, rw, rh);
            for y in 0..rh {
                for x in 0..rw {
                    if sub[y * rw + x] {
                        mask[(t + y) * w + (l + x)] = true;
                    }
                }
            }
        }
        mask
    }

    /// Per-pixel distance from the nearest unmasked pixel, for the
    /// spotlight edge feather. Only masked pixels are read back; the
    /// propagation itself runs over the whole region bbox so a 0 seed
    /// travelling in from the bottom-right (or any diagonal) is not lost.
    fn feather_dist(&self, region: &SelRegion, mask: &[bool], dist: &mut [u16]) {
        let w = self.pixel_w;
        let h = self.pixel_h;
        let l = (region.rect.min.x.floor() as i64).max(0) as usize;
        let t = (region.rect.min.y.floor() as i64).max(0) as usize;
        let r = (region.rect.max.x.ceil() as i64).min(w as i64 - 1) as usize;
        let b = (region.rect.max.y.ceil() as i64).min(h as i64 - 1) as usize;
        if r < l || b < t {
            return;
        }
        // Two-pass chamfer distance over the region bbox using u16 (saturating
        // at u16::MAX for arbitrarily large images, 4x smaller than i64).
        const BIG: u16 = u16::MAX;
        for y in t..=b {
            for x in l..=r {
                let i = y * w + x;
                let edge = x == 0
                    || y == 0
                    || x + 1 >= w
                    || y + 1 >= h
                    || !mask[i]
                    || (x > 0 && !mask[i - 1])
                    || (x + 1 < w && !mask[i + 1])
                    || (y > 0 && !mask[i - w])
                    || (y + 1 < h && !mask[i + w]);
                dist[i] = if edge { 0 } else { BIG };
            }
        }
        for y in t..=b {
            for x in l..=r {
                let i = y * w + x;
                let mut d = dist[i];
                if x > l {
                    d = d.min(dist[i - 1].saturating_add(1));
                }
                if y > t {
                    d = d.min(dist[i - w].saturating_add(1));
                }
                dist[i] = d;
            }
        }
        for y in (t..=b).rev() {
            for x in (l..=r).rev() {
                let i = y * w + x;
                let mut d = dist[i];
                if x < r {
                    d = d.min(dist[i + 1].saturating_add(1));
                }
                if y < b {
                    d = d.min(dist[i + w].saturating_add(1));
                }
                dist[i] = d;
            }
        }
    }

    /// Clipped pixel-layer bounding box `(x, y, w, h)` of the current canvas
    /// selection, or `None` when empty or out of bounds.
    fn selection_bbox(&self) -> Option<(usize, usize, usize, usize)> {
        let regions = self.canvas_selection.as_ref()?;
        if regions.is_empty() || self.pixel_w == 0 || self.pixel_h == 0 {
            return None;
        }
        let (w, h) = (self.pixel_w as i64, self.pixel_h as i64);
        let mut l = i64::MAX;
        let mut t = i64::MAX;
        let mut r = i64::MIN;
        let mut b = i64::MIN;
        for reg in regions {
            l = l.min((reg.rect.min.x.floor() as i64).max(0));
            t = t.min((reg.rect.min.y.floor() as i64).max(0));
            r = r.max((reg.rect.max.x.ceil() as i64).min(w - 1));
            b = b.max((reg.rect.max.y.ceil() as i64).min(h - 1));
        }
        if r < l || b < t {
            return None;
        }
        Some((
            l as usize,
            t as usize,
            (r - l + 1) as usize,
            (b - t + 1) as usize,
        ))
    }

    /// Clear (erase to transparent) the canvas selection. One undo
    /// checkpoint. No-op without a selection or pixel layer.
    pub fn clear_selection(&mut self) -> bool {
        let Some((bx, by, bw, bh)) = self.selection_bbox() else {
            return false;
        };
        if self.pixels.is_none() {
            return false;
        }
        let mask = self.selection_mask();
        let patch =
            PixelPatch::capture(self.pixels.as_ref().unwrap(), self.pixel_w, bx, by, bw, bh);
        self.push_undo(UndoSnapshot::PixelPatch(patch));
        let pixels = self.pixels.as_mut().unwrap();
        let mut c = raster::Canvas::from_rgba(self.pixel_w, self.pixel_h, std::mem::take(pixels));
        c.clear_region(
            0,
            0,
            self.pixel_w as i64 - 1,
            self.pixel_h as i64 - 1,
            Some(&mask),
        );
        *pixels = c.data;
        self.bump_pixel_version();
        self.modified = true;
        true
    }

    /// Fill the canvas selection with `fill_color` (spec 07 §7.1
    /// `FillSelColor`). One undo checkpoint. No-op without a selection or
    /// pixel layer.
    pub fn fill_selection(&mut self, color: Color32) -> bool {
        let Some((bx, by, bw, bh)) = self.selection_bbox() else {
            return false;
        };
        if self.pixels.is_none() {
            return false;
        }
        let mask = self.selection_mask();
        let patch =
            PixelPatch::capture(self.pixels.as_ref().unwrap(), self.pixel_w, bx, by, bw, bh);
        self.push_undo(UndoSnapshot::PixelPatch(patch));
        let pixels = self.pixels.as_mut().unwrap();
        let fill = [color.r(), color.g(), color.b(), color.a()];
        for (i, &inside) in mask.iter().enumerate() {
            if inside {
                let di = i * 4;
                pixels[di..di + 4].copy_from_slice(&fill);
            }
        }
        self.bump_pixel_version();
        self.modified = true;
        true
    }

    /// Crop the canvas to the selection (spec 07 §10.2 `Crop1Click`, and
    /// double-click = crop). The selected regions survive; everything else
    /// is cut away. One undo checkpoint (objects + pixels). No-op without
    /// a selection or pixel layer.
    pub fn crop_selection(&mut self) -> bool {
        let Some(regions) = self.canvas_selection.as_ref() else {
            return false;
        };
        if regions.is_empty() {
            return false;
        }
        // The original refuses the crop for the polygon shape.
        if regions.iter().any(|r| r.shape == SelShape::Polygon) {
            return false;
        }
        let (w, h) = (self.pixel_w, self.pixel_h);
        if w == 0 || h == 0 {
            return false;
        }
        // New canvas bounds = the union of the region rects, clipped to
        // the pixel layer.
        let mut cl = i64::MAX;
        let mut ct = i64::MAX;
        let mut cr = i64::MIN;
        let mut cb = i64::MIN;
        for r in regions {
            cl = cl.min((r.rect.min.x.floor() as i64).max(0));
            ct = ct.min((r.rect.min.y.floor() as i64).max(0));
            cr = cr.max((r.rect.max.x.ceil() as i64).min(w as i64 - 1));
            cb = cb.max((r.rect.max.y.ceil() as i64).min(h as i64 - 1));
        }
        if cr < cl || cb < ct {
            return false;
        }
        let nw = (cr - cl + 1) as usize;
        let nh = (cb - ct + 1) as usize;
        // `regions` borrow ends here; the rest only touches self.pixels.
        let before = self.pixels.clone().unwrap_or_default();
        let before_objects = self.objects.clone();
        self.push_undo(UndoSnapshot::Crop {
            pixels: before,
            w: self.pixel_w,
            h: self.pixel_h,
            objects: before_objects,
        });
        let pixels = self.pixels.as_mut().unwrap();
        let mut out = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                let si = ((ct + y as i64) as usize * w + (cl + x as i64) as usize) * 4;
                let di = (y * nw + x) * 4;
                out[di..di + 4].copy_from_slice(&pixels[si..si + 4]);
            }
        }
        *pixels = out;
        // Objects move with the canvas so annotations stay on their pixels.
        let (dx, dy) = (cl as f32, ct as f32);
        for o in self.objects.iter_mut() {
            o.geom.translate(Vec2::new(-dx, -dy));
        }
        self.pixel_w = nw;
        self.pixel_h = nh;
        self.canvas_selection = None;
        self.bump_pixel_version();
        self.modified = true;
        true
    }

    /// Expand (or shrink) the canvas by `(dw, dh)` px (spec 07 §12
    /// `BntExpandCanvas`): the old image is pasted at the anchored
    /// position and the new area is filled with `color`. One undo
    /// checkpoint (Crop restores pixels + dimensions + objects).
    ///
    /// `anchor` is one of the nine grid positions, row-major:
    /// 0 = top-left, 1 = top-centre, 2 = top-right, 3 = middle-left,
    /// 4 = centre, 5 = middle-right, 6 = bottom-left, 7 = bottom-centre,
    /// 8 = bottom-right. It decides which edge/corner stays fixed while
    /// the canvas grows.
    ///
    /// The edge-effect frame (UseDropShadow) is not implemented; the
    /// contract's observable behaviour is the re-alloc + anchored paste +
    /// fill, which is what this does.
    pub fn expand_canvas(&mut self, dw: i64, dh: i64, anchor: usize, color: Color32) -> bool {
        let (w, h) = (self.pixel_w as i64, self.pixel_h as i64);
        if w == 0 || h == 0 {
            return false;
        }
        let nw = w + dw;
        let nh = h + dh;
        if nw <= 0 || nh <= 0 {
            return false;
        }
        if self.pixels.is_none() {
            return false;
        }
        // Anchor position of the old image inside the new canvas.
        // Row-major grid: row 0 = top, row 2 = bottom; column 0 = left.
        let (ax, ay) = match anchor.min(8) {
            0 => (0, 0),
            1 => ((nw - w) / 2, 0),
            2 => (nw - w, 0),
            3 => (0, (nh - h) / 2),
            4 => ((nw - w) / 2, (nh - h) / 2),
            5 => (nw - w, (nh - h) / 2),
            6 => (0, nh - h),
            7 => ((nw - w) / 2, nh - h),
            _ => (nw - w, nh - h),
        };
        let before = self.pixels.clone().unwrap_or_default();
        let before_objects = self.objects.clone();
        self.push_undo(UndoSnapshot::Crop {
            pixels: before,
            w: self.pixel_w,
            h: self.pixel_h,
            objects: before_objects,
        });
        let fill = [color.r(), color.g(), color.b(), color.a()];
        let pixels = self.pixels.as_mut().unwrap();
        let mut out = vec![0u8; (nw * nh * 4) as usize];
        // Fill the whole new canvas with the background colour.
        for p in out.as_chunks_mut::<4>().0 {
            p.copy_from_slice(&fill);
        }
        // Paste the old image at the anchored position, clipped to the new
        // canvas (a shrink crops the part that falls outside).
        for y in 0..h {
            let dy = ay + y;
            if dy < 0 || dy >= nh {
                continue;
            }
            let src = ((y as usize) * w as usize) * 4;
            let dst = ((dy as usize) * nw as usize) * 4;
            // Clip the row horizontally too.
            let mut x = 0i64;
            while x < w {
                let dx = ax + x;
                if dx < 0 {
                    x += 1;
                    continue;
                }
                if dx >= nw {
                    break;
                }
                let si = src + (x as usize) * 4;
                let di = dst + (dx as usize) * 4;
                out[di..di + 4].copy_from_slice(&pixels[si..si + 4]);
                x += 1;
            }
        }
        *pixels = out;
        // Objects move with the canvas so annotations stay on their pixels.
        let d = Vec2::new(ax as f32, ay as f32);
        for o in self.objects.iter_mut() {
            o.geom.translate(d);
        }
        self.pixel_w = nw as usize;
        self.pixel_h = nh as usize;
        self.bump_pixel_version();
        self.modified = true;
        true
    }

    /// Copy the canvas selection to the clipboard (spec 07 §10.2
    /// `Copy1Click`). The selection's bounding box is copied with its
    /// transparency preserved; pixels outside the selection inside the box
    /// are copied as-is (the original copies the selection bitmap, which
    /// for non-rectangular shapes keeps the box).
    pub fn copy_selection(&self) -> bool {
        let Some(regions) = self.canvas_selection.as_ref() else {
            return false;
        };
        if regions.is_empty() {
            return false;
        }
        if self.pixels.is_none() {
            return false;
        }
        let Some(((l, t, r, b), rgba)) = self.selection_bbox_rgba() else {
            return false;
        };
        crate::editor::clipboard::set_image(&rgba, (r - l + 1) as usize, (b - t + 1) as usize)
    }

    /// Cut the canvas selection: copy it to the clipboard and clear it
    /// (spec 07 §10.2 `Cut1Click`). One undo checkpoint for the clear.
    pub fn cut_selection(&mut self) -> bool {
        if !self.copy_selection() {
            return false;
        }
        self.clear_selection()
    }

    /// Overlay a clipboard bitmap onto the pixel layer at `(x, y)`
    /// (spec 07 §10.2 `Paste1Click`). Source-over blend. One undo
    /// checkpoint. The canvas grows only if the paste would extend past
    /// the current edge — in that case it is clipped, matching the
    /// original's "overlay at the current position" contract.
    pub fn paste_at(&mut self, img: &crate::editor::clipboard::ClipImage, x: i64, y: i64) -> bool {
        if self.pixels.is_none() || img.width == 0 || img.height == 0 {
            return false;
        }
        let (w, h) = (self.pixel_w as i64, self.pixel_h as i64);
        let dl = x.max(0);
        let dt = y.max(0);
        let dr = (x + img.width as i64 - 1).min(w - 1);
        let db = (y + img.height as i64 - 1).min(h - 1);
        if dr < dl || db < dt {
            return false;
        }
        let patch = PixelPatch::capture(
            self.pixels.as_ref().unwrap(),
            self.pixel_w,
            dl as usize,
            dt as usize,
            (dr - dl + 1) as usize,
            (db - dt + 1) as usize,
        );
        self.push_undo(UndoSnapshot::PixelPatch(patch));
        let pixels = self.pixels.as_mut().unwrap();
        for py in 0..img.height as i64 {
            for px in 0..img.width as i64 {
                let dx = x + px;
                let dy = y + py;
                if dx < 0 || dy < 0 || dx >= w || dy >= h {
                    continue;
                }
                let si = ((py as usize) * img.width + (px as usize)) * 4;
                let di = ((dy as usize) * self.pixel_w + (dx as usize)) * 4;
                let a = img.rgba[si + 3] as f32 / 255.0;
                if a >= 0.999 {
                    pixels[di..di + 4].copy_from_slice(&img.rgba[si..si + 4]);
                } else if a > 0.0 {
                    let inv = 1.0 - a;
                    for ch in 0..3 {
                        pixels[di + ch] = (img.rgba[si + ch] as f32 * a
                            + pixels[di + ch] as f32 * inv)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    }
                    pixels[di + 3] = (img.rgba[si + 3] as f32 * a + pixels[di + 3] as f32)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
        }
        self.bump_pixel_version();
        self.modified = true;
        true
    }

    /// Rasterise the vector objects into the pixel layer (spec 07 §10.2
    /// Flatten). `index` selects which object to flatten: `None` = all
    /// objects (Flatten1), `Some(i)` = object `i` (Flatten2). The objects
    /// are removed afterwards; the pixel layer keeps their rasterised
    /// result. One undo checkpoint (Composite).
    pub fn flatten_objects(&mut self, font: &FontArc, index: Option<usize>) -> bool {
        if self.pixels.is_none() {
            return false;
        }
        let targets: Vec<usize> = match index {
            None => (0..self.objects.len()).collect(),
            Some(i) if i < self.objects.len() => vec![i],
            _ => return false,
        };
        if targets.is_empty() {
            return false;
        }
        let before = self.pixels.clone().unwrap_or_default();
        let before_objects = self.objects.clone();
        self.push_undo(UndoSnapshot::Composite {
            objects: before_objects.clone(),
            pixels: before,
        });
        // Rasterise the target objects onto the pixel layer.
        let pixels = self.pixels.as_mut().unwrap();
        let mut canvas = Canvas::from_rgba(self.pixel_w, self.pixel_h, std::mem::take(pixels));
        for &i in &targets {
            let face = resolve_object_font(font, &before_objects[i].text.font);
            paint_object(&mut canvas, &face, &before_objects[i], None, None);
        }
        *pixels = canvas.data;
        // Remove the flattened objects, highest index first.
        let mut sorted = targets.clone();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        for i in sorted {
            self.objects.remove(i);
        }
        self.selected.clear();
        self.bump_pixel_version();
        self.modified = true;
        true
    }

    /// The selection's bounding box and its pixels, top-down RGBA, or
    /// `None` when there is no selection / pixel layer.
    pub(super) fn selection_bbox_rgba(&self) -> Option<SelectionBboxRgba> {
        let regions = self.canvas_selection.as_ref()?;
        let pixels = self.pixels.as_ref()?;
        let (w, h) = (self.pixel_w as i64, self.pixel_h as i64);
        let mut l = i64::MAX;
        let mut t = i64::MAX;
        let mut r = i64::MIN;
        let mut b = i64::MIN;
        for reg in regions {
            l = l.min((reg.rect.min.x.floor() as i64).max(0));
            t = t.min((reg.rect.min.y.floor() as i64).max(0));
            r = r.max((reg.rect.max.x.ceil() as i64).min(w - 1));
            b = b.max((reg.rect.max.y.ceil() as i64).min(h - 1));
        }
        if r < l || b < t {
            return None;
        }
        let nw = (r - l + 1) as usize;
        let nh = (b - t + 1) as usize;
        let mut out = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                let si = (((t + y as i64) as usize) * self.pixel_w + ((l + x as i64) as usize)) * 4;
                let di = (y * nw + x) * 4;
                out[di..di + 4].copy_from_slice(&pixels[si..si + 4]);
            }
        }
        Some(((l, t, r, b), out))
    }

    /// Destructive spotlight of the canvas selection (spec 07 §9): the
    /// area inside the selection stays lit while the rest is darkened
    /// (and optionally blurred / greyscaled) per the parameters. One undo
    /// checkpoint for the whole edit.
    ///
    /// The original's filter (`func_0x005f4088`, both args -85) is
    /// ImageEn's closed-source kernel; the darkening / blur / greyscale
    /// maths here is a behavioural reimplementation, flagged [U].
    pub fn spotlight(&mut self) -> bool {
        let Some(regions) = self.canvas_selection.as_ref() else {
            return false;
        };
        // The original refuses the spotlight for the polygon shape
        // (spec 07 §10.2).
        if regions.iter().any(|r| r.shape == SelShape::Polygon) {
            return false;
        }
        let (w, h) = (self.pixel_w, self.pixel_h);
        if w == 0 || h == 0 {
            return false;
        }
        if self.pixels.is_none() {
            return false;
        }
        let mask = self.selection_mask();
        // Edge feather: pixels near the selection edge blend toward the
        // darkened background over this many px [U].
        let feather = (self.spotlight_edge.min(100) as u16) * 12 / 100;
        // Distance from each masked pixel to the nearest unmasked pixel,
        // for the feather blend. Stored as u16 (4x smaller than i64) and
        // skipped entirely when feather == 0.
        let dist = if feather > 0 {
            let mut d = vec![u16::MAX; mask.len()];
            for region in regions {
                self.feather_dist(region, &mask, &mut d);
            }
            Some(d)
        } else {
            None
        };
        // `regions` borrow ends here; the rest only touches self.pixels.
        let before = self.pixels.clone().unwrap_or_default();
        self.push_undo(UndoSnapshot::Pixels(before));
        let Some(pixels) = self.pixels.as_mut() else {
            return false;
        };
        // Dark factor: 0 % dark = unchanged, 100 % dark = black. The
        // original's constant -85 maps to roughly half brightness [U].
        let dark = self.spotlight_dark.min(100) as f32 / 100.0;
        let keep = 1.0 - dark;
        // Background blur kernel: 0..100 maps to 0..12 px [U].
        let k = (self.spotlight_blur.min(100) as i64 * 12 / 100).max(0);
        // Track bounding box of unmasked (background) pixels so optional
        // background blur only processes the necessary region.
        let mut bg_l = w;
        let mut bg_t = h;
        let mut bg_r = 0usize;
        let mut bg_b = 0usize;
        let mut any_bg = false;
        for y in 0..h {
            for x in 0..w {
                let mi = y * w + x;
                let i = mi * 4;
                if mask[mi] {
                    // Inside the selection: unchanged (lit). With feather,
                    // blend toward dark near the edge.
                    if let Some(ref d_buf) = dist {
                        let raw_d = d_buf[mi];
                        if raw_d < feather {
                            let f = raw_d as f32 / feather as f32;
                            for ch in 0..3 {
                                let v = pixels[i + ch] as f32;
                                pixels[i + ch] = (v * (keep + (1.0 - keep) * f)) as u8;
                            }
                        }
                    }
                    continue;
                }
                any_bg = true;
                bg_l = bg_l.min(x);
                bg_t = bg_t.min(y);
                bg_r = bg_r.max(x);
                bg_b = bg_b.max(y);
                // Outside: darken (and optionally greyscale).
                let (mut rr, mut gg, mut bb) =
                    (pixels[i] as f32, pixels[i + 1] as f32, pixels[i + 2] as f32);
                if self.spotlight_gray {
                    let g = 0.299 * rr + 0.587 * gg + 0.114 * bb;
                    rr = g;
                    gg = g;
                    bb = g;
                }
                pixels[i] = (rr * keep) as u8;
                pixels[i + 1] = (gg * keep) as u8;
                pixels[i + 2] = (bb * keep) as u8;
            }
        }
        // Optional background blur: only blur the unmasked bounding box and
        // restrict writes to background pixels (`!mask`) so the spotlighted
        // selection stays sharp and no unnecessary full-canvas blur occurs.
        if k > 0 && any_bg {
            let bw = bg_r - bg_l + 1;
            let bh = bg_b - bg_t + 1;
            let mut bg_mask = vec![false; bw * bh];
            for y in 0..bh {
                let src_row = (bg_t + y) * w + bg_l;
                let dst_row = y * bw;
                for x in 0..bw {
                    bg_mask[dst_row + x] = !mask[src_row + x];
                }
            }
            let mut c = raster::Canvas::from_rgba(w, h, std::mem::take(pixels));
            c.blur_region(
                (bg_l as i64, bg_t as i64, bg_r as i64, bg_b as i64),
                k,
                true,
                0,
                Some(&bg_mask),
            );
            *pixels = c.data;
        }
        self.bump_pixel_version();
        self.modified = true;
        true
    }

    /// Arm a tool. Arming the Number tool re-seeds the step counter to
    /// `count + 1` (spec 07 §3.3 step 7): `count` is the total object
    /// count, which is the reading the spec records as definite for the
    /// clamp `0..99` but leaves the *semantic* (all objects vs stamp
    /// objects only) open — flagged for human verification.
    pub fn set_tool(&mut self, t: Tool) {
        if self.multipoint_active && self.tool != t {
            self.finish_multipoint();
        }
        if self.tool != t {
            self.two_click_origin = None;
            if self.handle_grab_active {
                self.handle_grab_active = false;
                self.handle_grab_undo_pushed = false;
                self.resize_start_bbox = None;
                self.state = State::Idle;
            }
        }
        if t == Tool::Number {
            self.number_seed = (self.objects.len() as u32 + 1).min(99);
        }
        self.tool = t;
    }

    /// Spec 07 §3.4 `NumberValueChange`, literal behaviour: typing a value
    /// renumbers **every** stamp in the document to that same value (the
    /// loop does not filter by selection), writes the template for the
    /// next stamp, and re-renders. One undo checkpoint for the whole edit.
    ///
    /// Non-Number objects are untouched — the original's loop also resets
    /// their flags (number=1, letter=0), which in this model are simply
    /// absent, so the observable behaviour is identical.
    #[cfg(test)]
    pub fn renumber_all(&mut self, value: u32) {
        let value = value.min(99);
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        for o in self.objects.iter_mut() {
            if o.kind == Kind::Number {
                o.badge.value = value;
                o.number = value;
            }
        }
        // Template for the next stamp (spec 07 §3.4 tail).
        self.badge_templates[Tool::Number as usize].value = value;
        self.modified = true;
    }

    /// The badge spec the option panel should show and edit: the single
    /// selected Number object's badge when there is exactly one, otherwise
    /// the Number tool's badge template.
    pub fn option_badge(&self) -> BadgeSpec {
        if self.selected.len() == 1 {
            if let Some(o) = self.objects.get(self.selected[0]) {
                if o.kind == Kind::Number {
                    return o.badge.clone();
                }
            }
        }
        self.badge_template(Tool::Number)
    }

    /// Spec 07 §1.3 pattern for badge options: write the selected Number
    /// objects (one undo checkpoint, only when something differs) **and**
    /// the Number tool's badge template.
    pub fn apply_badge_option(&mut self, s: &BadgeSpec) {
        if !self.option_badge_dirty(s) {
            return;
        }
        if !self.selected.is_empty() {
            self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
            for i in &self.selected {
                if let Some(o) = self.objects.get_mut(*i) {
                    if o.kind == Kind::Number {
                        o.badge = s.clone();
                        o.number = s.value;
                    }
                }
            }
        }
        self.set_badge_template(Tool::Number, s);
        self.modified = true;
    }

    /// Does a badge-option change actually alter anything?
    pub fn option_badge_dirty(&self, s: &BadgeSpec) -> bool {
        if self.selected.is_empty() {
            return &self.badge_template(Tool::Number) != s;
        }
        self.selected.iter().any(|i| {
            self.objects
                .get(*i)
                .map(|o| o.kind == Kind::Number && &o.badge != s)
                .unwrap_or(false)
        }) || &self.badge_template(Tool::Number) != s
    }

    // --- mutation ---------------------------------------------------------

    pub fn add_object(&mut self, mut o: DrawObject) -> usize {
        o.id = self.next_id;
        self.next_id += 1;
        self.objects.push(o);
        self.objects.len() - 1
    }

    /// Insert a picture object at the canvas centre (spec 07 §11.1
    /// `BntWatermarkClick`): the loaded bitmap becomes a vector object
    /// (icon family with a custom image index), freely movable / resizable
    /// like any other object, with the object's style supplying the matte
    /// (background), transparency and shadow. One undo checkpoint.
    ///
    /// `x, y` is the centre in image px; the object is placed so its
    /// centre lands there. The geom box is the bitmap's natural size, so
    /// the first paint is 1:1.
    pub fn insert_picture(&mut self, pic: Picture, x: f32, y: f32) -> usize {
        let l = x - pic.width as f32 / 2.0;
        let t = y - pic.height as f32 / 2.0;
        let mut o = DrawObject::new(
            0,
            Kind::Picture,
            Geom::Box {
                l,
                t,
                r: l + pic.width as f32,
                b: t + pic.height as f32,
                round: 0.0,
                oval: false,
            },
        );
        o.picture = Some(pic);
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        self.add_object(o)
    }

    /// Insert an emoji object centred on `(x, y)` image px (DFM
    /// `BntEmoji`). `Style::pen_width` is the point size, `pen_color` the
    /// tint, `transparency` the opacity.
    pub fn insert_emoji(&mut self, ch: char, x: f32, y: f32) -> usize {
        let mut st = self.template(Tool::Marker);
        if st.pen_width < 8.0 {
            st.pen_width = 64.0;
        }
        let half = st.pen_width / 2.0;
        let mut o = DrawObject::new(
            0,
            Kind::Emoji,
            Geom::Box {
                l: x - half,
                t: y - half,
                r: x + half,
                b: y + half,
                round: 0.0,
                oval: false,
            },
        );
        o.style = st;
        o.text.text = ch.to_string();
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        let idx = self.add_object(o);
        self.selected = vec![idx];
        self.modified = true;
        idx
    }

    /// Insert one of the 19 cursor glyphs centred on `(x, y)` image px
    /// (DFM `CursorPopupMenu`). `id` is the menu tag 1..19.
    pub fn insert_cursor(&mut self, id: u8, x: f32, y: f32) -> usize {
        let mut st = self.template(Tool::Select);
        if st.pen_width < 8.0 {
            st.pen_width = 48.0;
        }
        let half = st.pen_width / 2.0;
        let mut o = DrawObject::new(
            0,
            Kind::Cursor,
            Geom::Box {
                l: x - half,
                t: y - half,
                r: x + half,
                b: y + half,
                round: 0.0,
                oval: false,
            },
        );
        st.style_index = id.saturating_sub(1) as u32;
        o.style = st;
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        let idx = self.add_object(o);
        self.selected = vec![idx];
        self.modified = true;
        idx
    }

    /// Delete the current selection (spec 05 §3.2, `Del`).
    ///
    /// Indices are removed back to front so the ones still to come stay
    /// valid.
    pub fn delete_selected(&mut self) {
        if self.selected.is_empty() {
            return;
        }
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        let mut idx = self.selected.clone();
        idx.sort_unstable();
        for i in idx.iter().rev() {
            if *i < self.objects.len() {
                self.objects.remove(*i);
            }
        }
        self.selected.clear();
        self.modified = true;
    }

    /// Bring all selected objects to the front (end of `objects`, preserving
    /// their relative order; spec 05 §2.2). One undo checkpoint.
    pub fn bring_to_front(&mut self) -> bool {
        if self.selected.is_empty() {
            return false;
        }
        let n = self.objects.len();
        let k = self.selected.len();
        if k >= n
            || self
                .selected
                .iter()
                .enumerate()
                .all(|(j, &idx)| idx == n - k + j)
        {
            return false;
        }
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        let mut moved = Vec::with_capacity(k);
        let mut kept = Vec::with_capacity(n - k);
        let sel = &self.selected;
        for (i, obj) in self.objects.drain(..).enumerate() {
            if sel.binary_search(&i).is_ok() {
                moved.push(obj);
            } else {
                kept.push(obj);
            }
        }
        let start = kept.len();
        kept.extend(moved);
        self.objects = kept;
        self.selected = (start..self.objects.len()).collect();
        self.modified = true;
        true
    }

    /// Send all selected objects to the back (start of `objects`, preserving
    /// their relative order; spec 05 §2.2). One undo checkpoint.
    pub fn send_to_back(&mut self) -> bool {
        if self.selected.is_empty() {
            return false;
        }
        let n = self.objects.len();
        let k = self.selected.len();
        if k >= n || self.selected.iter().enumerate().all(|(j, &idx)| idx == j) {
            return false;
        }
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        let mut moved = Vec::with_capacity(k);
        let mut kept = Vec::with_capacity(n - k);
        let sel = &self.selected;
        for (i, obj) in self.objects.drain(..).enumerate() {
            if sel.binary_search(&i).is_ok() {
                moved.push(obj);
            } else {
                kept.push(obj);
            }
        }
        moved.extend(kept);
        self.objects = moved;
        self.selected = (0..k).collect();
        self.modified = true;
        true
    }

    pub fn move_selection(&mut self, d: Vec2) {
        let idx = self.selected.clone();
        for i in idx {
            if let Some(o) = self.objects.get_mut(i) {
                o.geom.translate(d);
            }
        }
    }

    /// Resize through handle `h` by a *screen* delta. The 100/zoom
    /// correction lives here (spec 05 §3.2). If the dragged edge crosses
    /// the opposite edge, `self.resize_handle` is mirrored so continued
    /// dragging follows the cursor without reversing.
    pub fn resize_selection(&mut self, h: usize, screen_delta: Vec2) {
        let z = self.zoom / 100.0;
        let d = Vec2::new(screen_delta.x / z, screen_delta.y / z);
        let idx = self.selected.clone();
        let mut flipped_x = false;
        let mut flipped_y = false;
        for (pos, i) in idx.iter().enumerate() {
            if let Some(o) = self.objects.get_mut(*i) {
                let (fx, fy) = o.geom.resize_with_flip(h, d);
                if pos == 0 {
                    flipped_x = fx;
                    flipped_y = fy;
                }
            }
        }
        if self.state == State::Resizing && self.resize_handle == h {
            if flipped_x {
                self.resize_handle = flip_handle_x(self.resize_handle);
            }
            if flipped_y {
                self.resize_handle = flip_handle_y(self.resize_handle);
            }
        }
    }
}
