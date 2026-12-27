//! CPU rasteriser for the Draw canvas.
//!
//! Everything the editor shows — the base image and every annotation — is
//! rasterised here into one RGBA buffer, which is then uploaded to egui as
//! a texture. That gives one code path for "what is on screen" and "what
//! flatten() produces", so the two can never disagree. The original keeps
//! these separate (ImageEn draws vectors on the GPU, `0x59C840` flattens
//! them separately), which is where its flatten-blending unknown comes from
//! (spec 05 §11.14).
//!
//! Text goes through `ab_glyph` so glyph shapes come from a real font file
//! (Tahoma, the original's default per spec 04 §5.1) rather than a
//! hand-rolled bitmap face.

use ab_glyph::{point, Font, FontArc, PxScale, ScaleFont};
use egui::Vec2;

/// An RGBA canvas, top-left origin, row-major, 4 bytes per pixel.
#[derive(Clone, Debug)]
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl Canvas {
    #[cfg(test)]
    pub fn new(width: usize, height: usize) -> Self {
        Canvas {
            width,
            height,
            data: vec![0; width.saturating_mul(height).saturating_mul(4)],
        }
    }

    pub fn from_rgba(width: usize, height: usize, data: Vec<u8>) -> Self {
        debug_assert_eq!(data.len(), width * height * 4);
        Canvas {
            width,
            height,
            data,
        }
    }

    #[inline]
    fn inside(&self, x: i64, y: i64) -> bool {
        x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height
    }

    /// Source-over blend one pixel. `a` is the *coverage* (0..1) applied on
    /// top of the colour's own alpha.
    #[inline]
    pub fn blend(&mut self, x: i64, y: i64, c: [u8; 4], a: f32) {
        if !self.inside(x, y) {
            return;
        }
        let ca = (c[3] as f32 / 255.0) * a;
        if ca <= 0.0 {
            return;
        }
        let i = ((y as usize) * self.width + (x as usize)) * 4;
        if ca >= 0.999 {
            self.data[i..i + 4].copy_from_slice(&c);
            return;
        }
        let inv = 1.0 - ca;
        for k in 0..3 {
            self.data[i + k] = (c[k] as f32 * ca + self.data[i + k] as f32 * inv)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
        // Alpha accumulates so a later semi-transparent pass compounds.
        self.data[i + 3] = (c[3] as f32 * ca + self.data[i + 3] as f32)
            .round()
            .clamp(0.0, 255.0) as u8;
    }

    // --- shapes ------------------------------------------------------------

    pub fn fill_rect(
        &mut self,
        (x0, y0, x1, y1): (i64, i64, i64, i64),
        c: [u8; 4],
        a: f32,
        corner_radius: f32,
        oval: bool,
    ) {
        let (l, t) = (x0.min(x1), y0.min(y1));
        let (r, b) = (x0.max(x1), y0.max(y1));
        if r < l || b < t {
            return;
        }
        let cx = (l + r) as f32 / 2.0;
        let cy = (t + b) as f32 / 2.0;
        let rx = (((r - l) as f32 + 1.0) / 2.0).max(0.5);
        let ry = (((b - t) as f32 + 1.0) / 2.0).max(0.5);
        let rad = corner_radius.max(0.0);
        for y in t..=b {
            for x in l..=r {
                if oval {
                    let nx = (x as f32 + 0.5 - cx) / rx;
                    let ny = (y as f32 + 0.5 - cy) / ry;
                    if nx * nx + ny * ny > 1.0 {
                        continue;
                    }
                } else if rad > 0.0 {
                    // Quarter-ellipse corner cuts.
                    let qx = (rx - rad).max(0.0);
                    let qy = (ry - rad).max(0.0);
                    let dx = (x as f32 + 0.5 - cx).abs();
                    let dy = (y as f32 + 0.5 - cy).abs();
                    if dx > qx && dy > qy {
                        let ux = (dx - qx) / rad.max(1.0);
                        let uy = (dy - qy) / rad.max(1.0);
                        if ux * ux + uy * uy > 1.0 {
                            continue;
                        }
                    }
                }
                self.blend(x, y, c, a);
            }
        }
    }

    pub fn stroke_rect(
        &mut self,
        (x0, y0, x1, y1): (i64, i64, i64, i64),
        c: [u8; 4],
        a: f32,
        (width, dash): (f32, &[f32]),
        corner_radius: f32,
        oval: bool,
    ) {
        if oval {
            let cx = (x0 + x1) as f32 / 2.0;
            let cy = (y0 + y1) as f32 / 2.0;
            let rx = ((x1 - x0) as f32 / 2.0).max(0.5);
            let ry = ((y1 - y0) as f32 / 2.0).max(0.5);
            let mut prev = (cx + rx, cy);
            for i in 1..=ELLIPSE_SEGMENTS {
                let th = i as f32 / ELLIPSE_SEGMENTS as f32 * std::f32::consts::TAU;
                let p = (cx + rx * th.cos(), cy + ry * th.sin());
                self.stroke_line(prev, p, c, a, width, dash);
                prev = p;
            }
            return;
        }
        if corner_radius > 0.5 {
            let l = x0.min(x1) as f32;
            let t = y0.min(y1) as f32;
            let r = x0.max(x1) as f32;
            let b = y0.max(y1) as f32;
            let rad = corner_radius.min((r - l) / 2.0).min((b - t) / 2.0);
            if rad > 0.5 {
                const CORNER_SEGS: usize = 8;
                let mut pts = Vec::with_capacity((CORNER_SEGS + 1) * 4);
                let corners = [
                    (r - rad, t + rad, -std::f32::consts::FRAC_PI_2, 0.0),
                    (r - rad, b - rad, 0.0, std::f32::consts::FRAC_PI_2),
                    (
                        l + rad,
                        b - rad,
                        std::f32::consts::FRAC_PI_2,
                        std::f32::consts::PI,
                    ),
                    (
                        l + rad,
                        t + rad,
                        std::f32::consts::PI,
                        std::f32::consts::PI + std::f32::consts::FRAC_PI_2,
                    ),
                ];
                for (cx, cy, a0, a1) in corners {
                    for s in 0..=CORNER_SEGS {
                        let th = a0 + (a1 - a0) * (s as f32 / CORNER_SEGS as f32);
                        pts.push((cx + rad * th.cos(), cy + rad * th.sin()));
                    }
                }
                self.stroke_polyline(&pts, true, c, a, width, dash);
                return;
            }
        }
        let pts = [
            (x0 as f32, y0 as f32),
            (x1 as f32, y0 as f32),
            (x1 as f32, y1 as f32),
            (x0 as f32, y1 as f32),
        ];
        for i in 0..4 {
            let a_pt = pts[i];
            let b_pt = pts[(i + 1) % 4];
            self.stroke_line(a_pt, b_pt, c, a, width, dash);
        }
    }

    /// Bresenham line stamped as a `width`-wide square, with an optional
    /// dash pattern expressed in units of the pen width.
    pub fn stroke_line(
        &mut self,
        (ax, ay): (f32, f32),
        (bx, by): (f32, f32),
        c: [u8; 4],
        a: f32,
        width: f32,
        dash: &[f32],
    ) {
        let mut x = ax.round() as i64;
        let mut y = ay.round() as i64;
        let x2 = bx.round() as i64;
        let y2 = by.round() as i64;
        let dx = (x2 - x).abs();
        let dy = (y2 - y).abs();
        let sx = if x < x2 { 1 } else { -1 };
        let sy = if y < y2 { 1 } else { -1 };
        let mut err = dx - dy;
        let half = ((width.max(1.0) - 1.0) / 2.0) as i64;
        let period: f32 = dash.iter().sum();
        let mut step = 0i64;
        loop {
            let on = if period <= 0.0 {
                true
            } else {
                let mut pos = (step as f32).rem_euclid(period);
                let mut lit = true;
                for (i, seg) in dash.iter().enumerate() {
                    if pos < *seg {
                        lit = i % 2 == 0;
                        break;
                    }
                    pos -= *seg;
                }
                lit
            };
            if on {
                for yy in y - half..=y + half {
                    for xx in x - half..=x + half {
                        self.blend(xx, yy, c, a);
                    }
                }
            }
            if x == x2 && y == y2 {
                break;
            }
            let e2 = 2 * err;
            if e2 > -dy {
                err -= dy;
                x += sx;
            }
            if e2 < dx {
                err += dx;
                y += sy;
            }
            step += 1;
        }
    }

    pub fn stroke_polyline(
        &mut self,
        pts: &[(f32, f32)],
        closed: bool,
        c: [u8; 4],
        a: f32,
        width: f32,
        dash: &[f32],
    ) {
        if pts.len() < 2 {
            return;
        }
        let n = if closed { pts.len() } else { pts.len() - 1 };
        for i in 0..n {
            let a_pt = pts[i];
            let b_pt = pts[(i + 1) % pts.len()];
            self.stroke_line(a_pt, b_pt, c, a, width, dash);
        }
    }

    /// Filled polygon by even-odd scanline.
    pub fn fill_polygon(&mut self, pts: &[(f32, f32)], c: [u8; 4], a: f32) {
        if pts.len() < 3 {
            return;
        }
        let min_y = pts.iter().map(|p| p.1).fold(f32::MAX, f32::min).floor() as i64;
        let max_y = pts.iter().map(|p| p.1).fold(f32::MIN, f32::max).ceil() as i64;
        for y in min_y..=max_y {
            let fy = y as f32 + 0.5;
            let mut xs: Vec<f32> = Vec::new();
            for i in 0..pts.len() {
                let (x1, y1) = pts[i];
                let (x2, y2) = pts[(i + 1) % pts.len()];
                if (y1 <= fy && y2 > fy) || (y2 <= fy && y1 > fy) {
                    let t = (fy - y1) / (y2 - y1);
                    xs.push(x1 + t * (x2 - x1));
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            for pair in xs.as_chunks::<2>().0 {
                let l = pair[0].ceil() as i64;
                let r = pair[1].floor() as i64;
                for x in l..=r {
                    self.blend(x, y, c, a);
                }
            }
        }
    }

    /// Draw one end-cap glyph.
    ///
    /// The original draws these from ImageEnVect's `TPen` wrapper with the
    /// glyph geometry produced inside `FUN_0059f3c4/0059f3f0` (spec 06 §3.1),
    /// which was not decoded: the three cap shapes are **[U]**. Placeholder
    /// geometry is used here and flagged for human verification:
    ///
    /// * cap 0 — nothing (flat end)
    /// * cap 1 — a square of side `2*width` centred on the endpoint
    /// * cap 2 — a disc of radius `width` (round end)
    pub fn stroke_cap(&mut self, kind: u8, x: f32, y: f32, width: f32, c: [u8; 4], a: f32) {
        let w = width.max(1.0);
        match kind {
            1 => {
                let half = w;
                let xi = x.round() as i64;
                let yi = y.round() as i64;
                for dy in -half as i64..=half as i64 {
                    for dx in -half as i64..=half as i64 {
                        self.blend(xi + dx, yi + dy, c, a);
                    }
                }
            }
            2 => {
                let r = w.max(1.0);
                let cx = x.round();
                let cy = y.round();
                let lo = (cx - r).floor() as i64;
                let hi = (cx + r).ceil() as i64;
                let to = (cy - r).floor() as i64;
                let bo = (cy + r).ceil() as i64;
                for yy in to..=bo {
                    for xx in lo..=hi {
                        let dx = xx as f32 + 0.5 - cx;
                        let dy = yy as f32 + 0.5 - cy;
                        if dx * dx + dy * dy <= r * r {
                            self.blend(xx, yy, c, a);
                        }
                    }
                }
            }
            _ => {} // cap 0: flat end, nothing to draw
        }
    }

    pub fn stroke_arrow(
        &mut self,
        from: (f32, f32),
        to: (f32, f32),
        c: [u8; 4],
        a: f32,
        width: f32,
    ) {
        let dx = to.0 - from.0;
        let dy = to.1 - from.1;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1.0 {
            return;
        }
        let head = (len * 0.25).clamp(6.0, 24.0);
        let ux = dx / len;
        let uy = dy / len;
        let nx = -uy;
        let ny = ux;
        let p1 = (
            to.0 - ux * head + nx * head * 0.4,
            to.1 - uy * head + ny * head * 0.4,
        );
        let p2 = (
            to.0 - ux * head - nx * head * 0.4,
            to.1 - uy * head - ny * head * 0.4,
        );
        self.stroke_line(to, p1, c, a, width, &[]);
        self.stroke_line(to, p2, c, a, width, &[]);
    }

    // --- text --------------------------------------------------------------

    /// Draw `text` with its **baseline** at `baseline_y` and its left edge
    /// at `pos.x`. Returns the advance width in pixels.
    ///
    /// `letter_spacing` is added after every glyph (spec 05 §4.2).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        font: &FontArc,
        x: f32,
        baseline_y: f32,
        text: &str,
        size: f32,
        c: [u8; 4],
        a: f32,
        letter_spacing: f32,
        outline_width: f32,
        outline_color: [u8; 4],
    ) -> f32 {
        self.draw_text_styled(
            font,
            x,
            baseline_y,
            text,
            size,
            c,
            a,
            letter_spacing,
            outline_width,
            outline_color,
            false,
            false,
            false,
        )
    }

    /// Draw `text` with optional faux-bold, italic shear, and underline.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_styled(
        &mut self,
        font: &FontArc,
        x: f32,
        baseline_y: f32,
        text: &str,
        size: f32,
        c: [u8; 4],
        a: f32,
        letter_spacing: f32,
        outline_width: f32,
        outline_color: [u8; 4],
        bold: bool,
        italic: bool,
        underline: bool,
    ) -> f32 {
        if text.is_empty() || size <= 0.0 {
            return 0.0;
        }
        let scale = PxScale::from(size);
        let sf = font.as_scaled(scale);
        let mut pen = x;
        let mut prev = ab_glyph::GlyphId(0);
        for ch in text.chars() {
            let id = font.glyph_id(ch);
            let advance = sf.h_advance(id);
            if prev.0 != 0 {
                pen += sf.kern(prev, id);
            }
            if ch != ' ' {
                let glyph = id.with_scale_and_position(scale, point(pen, baseline_y));
                self.blit_glyph_styled(
                    font,
                    glyph,
                    c,
                    a,
                    outline_width,
                    outline_color,
                    baseline_y,
                    bold,
                    italic,
                );
            }
            pen += advance + letter_spacing;
            prev = id;
        }
        let adv = (pen - x - letter_spacing.max(0.0)).max(0.0);
        if underline && adv > 0.5 {
            let uy = baseline_y + (size * 0.12).max(1.5);
            let uw = (size * 0.07).max(1.0);
            self.stroke_line((x, uy), (x + adv, uy), c, a, uw, &[]);
        }
        adv
    }

    /// Draw a multi-line text block. Lines are split on `\n`; each line is
    /// drawn with `draw_text`. `line_spacing` is the extra px between
    /// baselines on top of the font's own line height (spec 07 §2.4
    /// `TextSpace`). `align` positions each line inside `box_w`.
    ///
    /// Returns the total block height in px.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_block(
        &mut self,
        font: &FontArc,
        x: f32,
        top_y: f32,
        text: &str,
        size: f32,
        c: [u8; 4],
        a: f32,
        letter_spacing: f32,
        line_spacing: f32,
        outline_width: f32,
        outline_color: [u8; 4],
        align: crate::editor::model::Align,
        box_w: f32,
    ) -> f32 {
        self.draw_text_block_styled(
            font,
            x,
            top_y,
            text,
            size,
            c,
            a,
            letter_spacing,
            line_spacing,
            outline_width,
            outline_color,
            align,
            box_w,
            false,
            false,
            false,
        )
    }

    /// Draw a multi-line text block with optional bold, italic, and underline.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_block_styled(
        &mut self,
        font: &FontArc,
        x: f32,
        top_y: f32,
        text: &str,
        size: f32,
        c: [u8; 4],
        a: f32,
        letter_spacing: f32,
        line_spacing: f32,
        outline_width: f32,
        outline_color: [u8; 4],
        align: crate::editor::model::Align,
        box_w: f32,
        bold: bool,
        italic: bool,
        underline: bool,
    ) -> f32 {
        if text.is_empty() || size <= 0.0 {
            return 0.0;
        }
        let scale = PxScale::from(size);
        let sf = font.as_scaled(scale);
        let line_h = sf.height() + line_spacing.max(0.0);
        let lines: Vec<&str> = text.split('\n').collect();
        let mut y = top_y + sf.ascent();
        for line in &lines {
            // Measure this line for alignment.
            let mut w = 0.0f32;
            let mut prev = ab_glyph::GlyphId(0);
            for ch in line.chars() {
                let id = font.glyph_id(ch);
                if prev.0 != 0 {
                    w += sf.kern(prev, id);
                }
                w += sf.h_advance(id) + letter_spacing;
                prev = id;
            }
            let w = (w - letter_spacing).max(0.0);
            let lx = match align {
                crate::editor::model::Align::Left => x,
                crate::editor::model::Align::Center => x + (box_w - w) / 2.0,
                crate::editor::model::Align::Right => x + box_w - w,
            };
            self.draw_text_styled(
                font,
                lx,
                y,
                line,
                size,
                c,
                a,
                letter_spacing,
                outline_width,
                outline_color,
                bold,
                italic,
                underline,
            );
            y += line_h;
        }
        y - top_y - line_spacing.max(0.0)
    }

    /// Draw a step badge: an optional shadow offset copy, the badge face
    /// (circle or square, `round`), its border stroke, and the centred
    /// glyph. Spec 07 §3.1's renderer contract is three colours
    /// (border / background / glyph) plus the shadow record; the exact
    /// glyph geometry is placeholder (spec 07 §3.7 [U]), flagged for
    /// human verification.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_badge(
        &mut self,
        font: &FontArc,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        glyph: &str,
        font_size: f32,
        round: bool,
        border: [u8; 4],
        bg: [u8; 4],
        font_color: [u8; 4],
        border_width: f32,
        shadow: Option<([u8; 4], f32, f32)>,
        a: f32,
    ) {
        let (l, t) = (x0.min(x1), y0.min(y1));
        let (r, b) = (x0.max(x1), y0.max(y1));
        if r < l || b < t {
            return;
        }
        // Shadow: an offset copy of the face, drawn first.
        if let Some((sc, dx, dy)) = shadow {
            self.fill_rect(
                (
                    (l + dx) as i64,
                    (t + dy) as i64,
                    (r + dx) as i64,
                    (b + dy) as i64,
                ),
                sc,
                a * 0.5,
                0.0,
                round,
            );
        }
        // Face.
        self.fill_rect((l as i64, t as i64, r as i64, b as i64), bg, a, 0.0, round);
        // Border.
        if border_width > 0.0 {
            self.stroke_rect(
                (l as i64, t as i64, r as i64, b as i64),
                border,
                a,
                (border_width, &[]),
                0.0,
                round,
            );
        }
        // Centred glyph.
        if glyph.is_empty() || font_size <= 0.0 {
            return;
        }
        let w = r - l;
        let h = b - t;
        let scale = PxScale::from(font_size);
        let sf = font.as_scaled(scale);
        let gw = measure(font, glyph, font_size, 0.0).x;
        let gh = sf.height();
        let gx = l + (w - gw) / 2.0;
        let gy = t + (h - gh) / 2.0 + sf.ascent();
        self.draw_text(
            font,
            gx,
            gy,
            glyph,
            font_size,
            font_color,
            a,
            0.0,
            0.0,
            [0, 0, 0, 0],
        );
    }

    /// Blit a top-down RGBA bitmap into the canvas, scaling it to the
    /// box `l..r` × `t..b`. Source-over blend; the bitmap's own alpha is
    /// scaled by the object's coverage `a`. Used by picture objects
    /// (spec 07 §11.1).
    ///
    /// Scaling is nearest-neighbour: the Draw canvas rasterises at image
    /// resolution, and the original's ImageEn picture objects do the same
    /// (their bitmap is a TIEBitmap, not a GPU texture), so a placeholder
    /// resampler is the honest choice. A better resampler is listed for
    /// human verification, not silently upgraded.
    #[allow(clippy::too_many_arguments)]
    pub fn blit(
        &mut self,
        l: i64,
        t: i64,
        r: i64,
        b: i64,
        rgba: &[u8],
        src_w: usize,
        src_h: usize,
        a: f32,
    ) {
        if src_w == 0 || src_h == 0 || r < l || b < t || a <= 0.0 {
            return;
        }
        let dw = (r - l + 1) as f32;
        let dh = (b - t + 1) as f32;
        let sx = src_w as f32 / dw;
        let sy = src_h as f32 / dh;
        for y in t..=b {
            let src_y = ((y - t) as f32 * sy).min(src_h as f32 - 1.0) as usize;
            for x in l..=r {
                let src_x = ((x - l) as f32 * sx).min(src_w as f32 - 1.0) as usize;
                let i = (src_y * src_w + src_x) * 4;
                self.blend(x, y, [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]], a);
            }
        }
    }

    /// Blit a sub-rectangle of `rgba` into the destination box, scaling
    /// nearest-neighbour. Used by the Draw magnifier, which samples the
    /// pixels under its lens and enlarges them.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_region(
        &mut self,
        l: i64,
        t: i64,
        r: i64,
        b: i64,
        rgba: &[u8],
        src_w: usize,
        src_h: usize,
        sx0: f32,
        sy0: f32,
        sx1: f32,
        sy1: f32,
        a: f32,
    ) {
        self.blit_region_shaped(
            l, t, r, b, rgba, src_w, src_h, sx0, sy0, sx1, sy1, a, 0.0, false,
        );
    }

    /// Blit a sub-rectangle of `rgba` into the destination box, clipped to an
    /// optional rounded rectangle or oval.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_region_shaped(
        &mut self,
        l: i64,
        t: i64,
        r: i64,
        b: i64,
        rgba: &[u8],
        src_w: usize,
        src_h: usize,
        sx0: f32,
        sy0: f32,
        sx1: f32,
        sy1: f32,
        a: f32,
        corner_radius: f32,
        oval: bool,
    ) {
        if src_w == 0 || src_h == 0 || r < l || b < t || a <= 0.0 {
            return;
        }
        let sw = (sx1 - sx0).max(1.0);
        let sh = (sy1 - sy0).max(1.0);
        let dw = (r - l + 1) as f32;
        let dh = (b - t + 1) as f32;
        let cx = (l + r) as f32 / 2.0;
        let cy = (t + b) as f32 / 2.0;
        let rx = (dw / 2.0).max(0.5);
        let ry = (dh / 2.0).max(0.5);
        let rad = corner_radius.max(0.0);
        for y in t..=b {
            let src_y = (sy0 + (y - t) as f32 / dh * sh).clamp(0.0, src_h as f32 - 1.0);
            for x in l..=r {
                if oval {
                    let nx = (x as f32 + 0.5 - cx) / rx;
                    let ny = (y as f32 + 0.5 - cy) / ry;
                    if nx * nx + ny * ny > 1.0 {
                        continue;
                    }
                } else if rad > 0.0 {
                    let qx = (rx - rad).max(0.0);
                    let qy = (ry - rad).max(0.0);
                    let dx = (x as f32 + 0.5 - cx).abs();
                    let dy = (y as f32 + 0.5 - cy).abs();
                    if dx > qx && dy > qy {
                        let ux = (dx - qx) / rad.max(1.0);
                        let uy = (dy - qy) / rad.max(1.0);
                        if ux * ux + uy * uy > 1.0 {
                            continue;
                        }
                    }
                }
                let src_x = (sx0 + (x - l) as f32 / dw * sw).clamp(0.0, src_w as f32 - 1.0);
                let i = (src_y as usize * src_w + src_x as usize) * 4;
                self.blend(x, y, [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]], a);
            }
        }
    }

    /// Eraser effect over a disc of `radius` centred on `(cx, cy)`.
    ///
    /// `blur` = box blur of the disc region (radius = brush size / 2);
    /// `pixelate` = block average with block size = brush size. The
    /// original's kernel maths lives in the closed-source ImageEn DLL, so
    /// these are behavioural reimplementations (spec 07 §6.1), flagged for
    /// human verification.
    pub fn erase_disc(&mut self, cx: i64, cy: i64, radius: i64, blur: bool) {
        let l = (cx - radius).max(0);
        let t = (cy - radius).max(0);
        let r = (cx + radius).min(self.width as i64 - 1);
        let b = (cy + radius).min(self.height as i64 - 1);
        if r < l || b < t {
            return;
        }
        let w = (r - l + 1) as usize;
        let h = (b - t + 1) as usize;
        let mut mask = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let dx = x as i64 - radius;
                let dy = y as i64 - radius;
                mask[y * w + x] = dx * dx + dy * dy <= radius * radius;
            }
        }
        // Box-blur radius = brush size / 2 (at least 1); pixelate block
        // size = brush size.
        let k = if blur {
            (radius / 2).max(1)
        } else {
            radius.max(1)
        };
        // The eraser is always the rectangle shape; the disc mask does the
        // shaping.
        self.blur_region((l, t, r, b), k, blur, 0, Some(&mask));
    }

    /// Blur (smooth) or pixelate (pixelated) a region, per spec 07 §8.
    ///
    /// `k` is the kernel width: smooth averages a k-wide window around
    /// each pixel, pixelated snaps to k-aligned blocks. `shape` cuts the
    /// rectangle (0), the rounded rectangle (1) or the oval (2); outside
    /// the shape the pixels are untouched. `mask` optionally restricts the
    /// effect to a subset of the region (the eraser's disc, or a canvas
    /// selection); `None` blurs the whole region.
    ///
    /// The original's kernel maths is ImageEn's closed-source code
    /// (spec 07 §8.5); this is a behavioural reimplementation, flagged
    /// for human verification.
    pub fn blur_region(
        &mut self,
        (l, t, r, b): (i64, i64, i64, i64),
        k: i64,
        smooth: bool,
        shape: u8,
        mask: Option<&[bool]>,
    ) {
        if k <= 0 || r < l || b < t || self.width == 0 || self.height == 0 {
            return;
        }
        let l = l.max(0);
        let t = t.max(0);
        let r = r.min(self.width as i64 - 1);
        let b = b.min(self.height as i64 - 1);
        if r < l || b < t {
            return;
        }
        let lu = l as usize;
        let tu = t as usize;
        let w = (r - l + 1) as usize;
        let h = (b - t + 1) as usize;
        let k = k as usize;
        let stride = self.width;

        if !smooth {
            // Mosaic / pixelate: iterate over K x K blocks in the outer loop,
            // compute each disjoint block's average color once, then fill.
            let mut by = 0usize;
            while by < h {
                let ey = (by + k).min(h);
                let mut bx = 0usize;
                while bx < w {
                    let ex = (bx + k).min(w);
                    let mut sr = 0u32;
                    let mut sg = 0u32;
                    let mut sb = 0u32;
                    let mut n = 0u32;
                    for yy in by..ey {
                        let row_base = ((tu + yy) * stride + lu) * 4;
                        for xx in bx..ex {
                            let i = row_base + xx * 4;
                            sr += self.data[i] as u32;
                            sg += self.data[i + 1] as u32;
                            sb += self.data[i + 2] as u32;
                            n += 1;
                        }
                    }
                    if let Some(ar) = sr.checked_div(n) {
                        let ar = ar as u8;
                        let ag = (sg / n) as u8;
                        let ab = (sb / n) as u8;
                        for yy in by..ey {
                            let row_base = ((tu + yy) * stride + lu) * 4;
                            let mask_row = yy * w;
                            for xx in bx..ex {
                                if shape != 0 && !shape_inside(shape, xx as f32, yy as f32, w, h) {
                                    continue;
                                }
                                if let Some(m) = mask {
                                    if !m[mask_row + xx] {
                                        continue;
                                    }
                                }
                                let di = row_base + xx * 4;
                                self.data[di] = ar;
                                self.data[di + 1] = ag;
                                self.data[di + 2] = ab;
                            }
                        }
                    }
                    bx += k;
                }
                by += k;
            }
            return;
        }

        // Smooth box blur: two-pass separable sliding-window O(W * H).
        // Pass 1 (horizontal) runs on demand into planar R/G/B ring buffers of
        // `(k + 1).min(h)` rows as Pass 2 (vertical) advances `cur_ey`, avoiding
        // a full `w * h * 3` allocation and replacing per-pixel runtime divisions
        // with exact fixed-point reciprocal multiplies for `cnt <= 255`.
        let half = k / 2;
        let ring_rows = (k + 1).min(h);
        let mut ring_r = vec![0u8; ring_rows * w];
        let mut ring_g = vec![0u8; ring_rows * w];
        let mut ring_b = vec![0u8; ring_rows * w];

        // Pass 2 (vertical): row-by-row sliding window using column accumulators
        // for sequential cache-friendly memory access.
        let mut col_r = vec![0u32; w];
        let mut col_g = vec![0u32; w];
        let mut col_b = vec![0u32; w];
        let mut cur_by = 0usize;
        let mut cur_ey = 0usize;
        for y in 0..h {
            let target_by = y.saturating_sub(half);
            let target_ey = (target_by + k).min(h);
            while cur_ey < target_ey {
                let src_off = ((tu + cur_ey) * stride + lu) * 4;
                let slot = (cur_ey % ring_rows) * w;
                blur_horiz_row(
                    &self.data[src_off..src_off + w * 4],
                    w,
                    k,
                    half,
                    &mut ring_r[slot..slot + w],
                    &mut ring_g[slot..slot + w],
                    &mut ring_b[slot..slot + w],
                );
                let rr = &ring_r[slot..slot + w];
                let rg = &ring_g[slot..slot + w];
                let rb = &ring_b[slot..slot + w];
                for x in 0..w {
                    col_r[x] += rr[x] as u32;
                    col_g[x] += rg[x] as u32;
                    col_b[x] += rb[x] as u32;
                }
                cur_ey += 1;
            }
            while cur_by < target_by {
                let slot = (cur_by % ring_rows) * w;
                let rr = &ring_r[slot..slot + w];
                let rg = &ring_g[slot..slot + w];
                let rb = &ring_b[slot..slot + w];
                for x in 0..w {
                    col_r[x] -= rr[x] as u32;
                    col_g[x] -= rg[x] as u32;
                    col_b[x] -= rb[x] as u32;
                }
                cur_by += 1;
            }
            let cnt = (cur_ey - cur_by) as u32;
            let dst_row = ((tu + y) * stride + lu) * 4;
            let mask_row = y * w;
            if let Some(rcp) = blur_rcp_opt(cnt) {
                if shape == 0 && mask.is_none() {
                    for x in 0..w {
                        let di = dst_row + x * 4;
                        self.data[di] = blur_div_rcp(col_r[x], rcp);
                        self.data[di + 1] = blur_div_rcp(col_g[x], rcp);
                        self.data[di + 2] = blur_div_rcp(col_b[x], rcp);
                    }
                } else {
                    for x in 0..w {
                        if shape != 0 && !shape_inside(shape, x as f32, y as f32, w, h) {
                            continue;
                        }
                        if let Some(m) = mask {
                            if !m[mask_row + x] {
                                continue;
                            }
                        }
                        let di = dst_row + x * 4;
                        self.data[di] = blur_div_rcp(col_r[x], rcp);
                        self.data[di + 1] = blur_div_rcp(col_g[x], rcp);
                        self.data[di + 2] = blur_div_rcp(col_b[x], rcp);
                    }
                }
            } else if shape == 0 && mask.is_none() {
                for x in 0..w {
                    let di = dst_row + x * 4;
                    self.data[di] = (col_r[x] / cnt) as u8;
                    self.data[di + 1] = (col_g[x] / cnt) as u8;
                    self.data[di + 2] = (col_b[x] / cnt) as u8;
                }
            } else {
                for x in 0..w {
                    if shape != 0 && !shape_inside(shape, x as f32, y as f32, w, h) {
                        continue;
                    }
                    if let Some(m) = mask {
                        if !m[mask_row + x] {
                            continue;
                        }
                    }
                    let di = dst_row + x * 4;
                    self.data[di] = (col_r[x] / cnt) as u8;
                    self.data[di + 1] = (col_g[x] / cnt) as u8;
                    self.data[di + 2] = (col_b[x] / cnt) as u8;
                }
            }
        }
    }

    /// Paint the pixels inside a region to transparent. `mask` restricts
    /// the edit to a subset of the region (the canvas selection shapes).
    pub fn clear_region(&mut self, l: i64, t: i64, r: i64, b: i64, mask: Option<&[bool]>) {
        let l = l.max(0);
        let t = t.max(0);
        let r = r.min(self.width as i64 - 1);
        let b = b.min(self.height as i64 - 1);
        if r < l || b < t {
            return;
        }
        for y in t..=b {
            for x in l..=r {
                if let Some(m) = mask {
                    let mi = ((y - t) as usize) * ((r - l + 1) as usize) + (x - l) as usize;
                    if !m[mi] {
                        continue;
                    }
                }
                let i = ((y as usize) * self.width + (x as usize)) * 4;
                self.data[i] = 0;
                self.data[i + 1] = 0;
                self.data[i + 2] = 0;
                self.data[i + 3] = 0;
            }
        }
    }

    /// Rasterise one glyph's outline and blend it in, with optional faux-bold
    /// horizontal thickening and italic horizontal shear.
    #[allow(clippy::too_many_arguments)]
    fn blit_glyph_styled(
        &mut self,
        font: &FontArc,
        glyph: ab_glyph::Glyph,
        c: [u8; 4],
        a: f32,
        outline_width: f32,
        outline_color: [u8; 4],
        baseline_y: f32,
        bold: bool,
        italic: bool,
    ) {
        let Some(outlined) = font.outline_glyph(glyph) else {
            return;
        };
        let bounds = outlined.px_bounds();
        let min_x = bounds.min.x.floor() as i64;
        let min_y = bounds.min.y.floor() as i64;
        let base_w = (bounds.max.x.ceil() - bounds.min.x.floor()).ceil() as i64;
        let h = (bounds.max.y.ceil() - bounds.min.y.floor()).ceil() as i64;
        if base_w <= 0 || h <= 0 {
            return;
        }
        let w = if bold { base_w + 1 } else { base_w };
        // Collect coverage per pixel. `draw` hands us coordinates relative
        // to `px_bounds.min`, so the mask index is exactly (x, y).
        let mut mask = vec![0u8; (w as usize) * (h as usize)];
        outlined.draw(|x, y, coverage| {
            let cov = (coverage.clamp(0.0, 1.0) * 255.0).round() as u8;
            if cov == 0 {
                return;
            }
            let i = y as usize * w as usize + x as usize;
            if i < mask.len() && cov > mask[i] {
                mask[i] = cov;
            }
            if bold {
                let i2 = y as usize * w as usize + (x as usize + 1);
                if i2 < mask.len() && cov > mask[i2] {
                    mask[i2] = cov;
                }
            }
        });

        let shear = |gy: i64| -> i64 {
            if italic {
                ((baseline_y - (min_y + gy) as f32) * 0.22).round() as i64
            } else {
                0
            }
        };

        if outline_width > 0.0 {
            // Dilate the mask by the outline width and paint that first, so
            // the fill lands on top.
            let r = outline_width.ceil() as i64;
            let mut ring = mask.clone();
            for gy in 0..h {
                for gx in 0..w {
                    if mask[gy as usize * w as usize + gx as usize] == 0 {
                        continue;
                    }
                    for dy in -r..=r {
                        for dx in -r..=r {
                            let nx = gx + dx;
                            let ny = gy + dy;
                            if nx < 0 || ny < 0 || nx >= w || ny >= h {
                                continue;
                            }
                            let i = ny as usize * w as usize + nx as usize;
                            ring[i] = 255;
                        }
                    }
                }
            }
            for gy in 0..h {
                let sx = shear(gy);
                for gx in 0..w {
                    if ring[gy as usize * w as usize + gx as usize] == 0 {
                        continue;
                    }
                    // Skip pixels that the fill covers; they get the fill
                    // colour anyway.
                    if mask[gy as usize * w as usize + gx as usize] > 0 {
                        continue;
                    }
                    self.blend(min_x + gx + sx, min_y + gy, outline_color, a);
                }
            }
        }

        for gy in 0..h {
            let sx = shear(gy);
            for gx in 0..w {
                let cov = mask[gy as usize * w as usize + gx as usize];
                if cov == 0 {
                    continue;
                }
                self.blend(min_x + gx + sx, min_y + gy, c, a * (cov as f32 / 255.0));
            }
        }
    }
}

/// Fixed-point reciprocal `ceil(2^24 / cnt)` for exact `u8` box-blur division
/// when `cnt` is in `1..=255` (`sum <= 255 * cnt`, so `sum * rcp` never
/// overflows `u32` and `(sum * rcp) >> 24 == sum / cnt` for every input).
#[inline(always)]
fn blur_rcp(cnt: u32) -> u32 {
    (1u32 << 24).div_ceil(cnt)
}

#[inline(always)]
fn blur_rcp_opt(cnt: u32) -> Option<u32> {
    if (1..=255).contains(&cnt) {
        Some(blur_rcp(cnt))
    } else {
        None
    }
}

#[inline(always)]
fn blur_div_rcp(sum: u32, rcp: u32) -> u8 {
    ((sum * rcp) >> 24) as u8
}

/// Horizontal box-blur pass for a single RGBA row slice (`src_row.len() == w * 4`)
/// writing planar R/G/B outputs into `dst_r`, `dst_g`, `dst_b` (each of length `w`).
#[inline]
fn blur_horiz_row(
    src_row: &[u8],
    w: usize,
    k: usize,
    half: usize,
    dst_r: &mut [u8],
    dst_g: &mut [u8],
    dst_b: &mut [u8],
) {
    if w > k {
        let mut sr = 0u32;
        let mut sg = 0u32;
        let mut sb = 0u32;
        for i in 0..k {
            let si = i * 4;
            sr += src_row[si] as u32;
            sg += src_row[si + 1] as u32;
            sb += src_row[si + 2] as u32;
        }
        let interior_end = w - k + half + 1;
        let k_u32 = k as u32;
        if let Some(rcp_k) = blur_rcp_opt(k_u32) {
            // Left border: x in 0..=half all share window [0, k).
            let r0 = blur_div_rcp(sr, rcp_k);
            let g0 = blur_div_rcp(sg, rcp_k);
            let b0 = blur_div_rcp(sb, rcp_k);
            dst_r[..=half].fill(r0);
            dst_g[..=half].fill(g0);
            dst_b[..=half].fill(b0);

            // Interior: fixed width k, sliding 1 pixel right per step.
            for x in (half + 1)..interior_end {
                let sub_idx = x - half - 1;
                let ai = (sub_idx + k) * 4;
                let si = sub_idx * 4;
                sr = sr + src_row[ai] as u32 - src_row[si] as u32;
                sg = sg + src_row[ai + 1] as u32 - src_row[si + 1] as u32;
                sb = sb + src_row[ai + 2] as u32 - src_row[si + 2] as u32;
                dst_r[x] = blur_div_rcp(sr, rcp_k);
                dst_g[x] = blur_div_rcp(sg, rcp_k);
                dst_b[x] = blur_div_rcp(sb, rcp_k);
            }

            // Right border: window [x - half, w) shrinks by 1 pixel per step.
            for x in interior_end..w {
                let si = (x - half - 1) * 4;
                sr -= src_row[si] as u32;
                sg -= src_row[si + 1] as u32;
                sb -= src_row[si + 2] as u32;
                let cnt = (w - (x - half)) as u32;
                let rcp = blur_rcp(cnt);
                dst_r[x] = blur_div_rcp(sr, rcp);
                dst_g[x] = blur_div_rcp(sg, rcp);
                dst_b[x] = blur_div_rcp(sb, rcp);
            }
        } else {
            // Exact u32 division fallback when k > 255.
            let r0 = (sr / k_u32) as u8;
            let g0 = (sg / k_u32) as u8;
            let b0 = (sb / k_u32) as u8;
            dst_r[..=half].fill(r0);
            dst_g[..=half].fill(g0);
            dst_b[..=half].fill(b0);

            for x in (half + 1)..interior_end {
                let sub_idx = x - half - 1;
                let ai = (sub_idx + k) * 4;
                let si = sub_idx * 4;
                sr = sr + src_row[ai] as u32 - src_row[si] as u32;
                sg = sg + src_row[ai + 1] as u32 - src_row[si + 1] as u32;
                sb = sb + src_row[ai + 2] as u32 - src_row[si + 2] as u32;
                dst_r[x] = (sr / k_u32) as u8;
                dst_g[x] = (sg / k_u32) as u8;
                dst_b[x] = (sb / k_u32) as u8;
            }

            for x in interior_end..w {
                let si = (x - half - 1) * 4;
                sr -= src_row[si] as u32;
                sg -= src_row[si + 1] as u32;
                sb -= src_row[si + 2] as u32;
                let cnt = (w - (x - half)) as u32;
                if let Some(rcp) = blur_rcp_opt(cnt) {
                    dst_r[x] = blur_div_rcp(sr, rcp);
                    dst_g[x] = blur_div_rcp(sg, rcp);
                    dst_b[x] = blur_div_rcp(sb, rcp);
                } else {
                    dst_r[x] = (sr / cnt) as u8;
                    dst_g[x] = (sg / cnt) as u8;
                    dst_b[x] = (sb / cnt) as u8;
                }
            }
        }
        return;
    }

    // Narrow region (w <= k): general sliding-window loop.
    let mut sr = 0u32;
    let mut sg = 0u32;
    let mut sb = 0u32;
    let mut cur_bx = 0usize;
    let mut cur_ex = 0usize;
    for x in 0..w {
        let target_bx = x.saturating_sub(half);
        let target_ex = (target_bx + k).min(w);
        while cur_ex < target_ex {
            let si = cur_ex * 4;
            sr += src_row[si] as u32;
            sg += src_row[si + 1] as u32;
            sb += src_row[si + 2] as u32;
            cur_ex += 1;
        }
        while cur_bx < target_bx {
            let si = cur_bx * 4;
            sr -= src_row[si] as u32;
            sg -= src_row[si + 1] as u32;
            sb -= src_row[si + 2] as u32;
            cur_bx += 1;
        }
        let cnt = (cur_ex - cur_bx) as u32;
        if let Some(rcp) = blur_rcp_opt(cnt) {
            dst_r[x] = blur_div_rcp(sr, rcp);
            dst_g[x] = blur_div_rcp(sg, rcp);
            dst_b[x] = blur_div_rcp(sb, rcp);
        } else {
            dst_r[x] = (sr / cnt) as u8;
            dst_g[x] = (sg / cnt) as u8;
            dst_b[x] = (sb / cnt) as u8;
        }
    }
}

/// Shape mask for one pixel of a `w`x`h` region: 0 = rectangle (always
/// true), 1 = rounded rectangle (quarter-ellipse corner cuts, radius =
/// a quarter of the short side), 2 = oval.
pub fn shape_inside(shape: u8, x: f32, y: f32, w: usize, h: usize) -> bool {
    match shape {
        1 => {
            let rad = ((w.min(h) as f32) / 4.0).floor().max(1.0);
            let cx = (w as f32 - 1.0) / 2.0;
            let cy = (h as f32 - 1.0) / 2.0;
            let rx = (cx + 0.5).max(0.5);
            let ry = (cy + 0.5).max(0.5);
            let dx = (x + 0.5 - cx).abs();
            let dy = (y + 0.5 - cy).abs();
            let qx = rx - rad;
            let qy = ry - rad;
            if dx <= qx.max(0.0) || dy <= qy.max(0.0) {
                true
            } else {
                let ux = (dx - qx) / rad;
                let uy = (dy - qy) / rad;
                ux * ux + uy * uy <= 1.0
            }
        }
        2 => {
            let cx = (w as f32 - 1.0) / 2.0;
            let cy = (h as f32 - 1.0) / 2.0;
            let rx = (cx + 0.5).max(0.5);
            let ry = (cy + 0.5).max(0.5);
            let nx = (x + 0.5 - cx) / rx;
            let ny = (y + 0.5 - cy) / ry;
            nx * nx + ny * ny <= 1.0
        }
        _ => true,
    }
}

/// Rasterise one canvas-selection shape into a `w`x`h` boolean mask.
/// `pts` are pixel coords inside the region; `Ellipse` / `RoundRect`
/// ignore them and use the whole region.
pub fn selection_mask(shape: u8, pts: &[(f32, f32)], w: usize, h: usize) -> Vec<bool> {
    let mut mask = vec![true; w * h];
    match shape {
        2 => {
            // Oval: normalised ellipse test.
            let cx = (w as f32 - 1.0) / 2.0;
            let cy = (h as f32 - 1.0) / 2.0;
            let rx = (cx + 0.5).max(0.5);
            let ry = (cy + 0.5).max(0.5);
            for y in 0..h {
                for x in 0..w {
                    let nx = (x as f32 + 0.5 - cx) / rx;
                    let ny = (y as f32 + 0.5 - cy) / ry;
                    mask[y * w + x] = nx * nx + ny * ny <= 1.0;
                }
            }
        }
        3 => {
            // Freehand / polygon: even-odd scanline fill over `pts`.
            mask = vec![false; w * h];
            for y in 0..h {
                let fy = y as f32 + 0.5;
                let mut xs: Vec<f32> = Vec::new();
                for i in 0..pts.len() {
                    let (x1, y1) = pts[i];
                    let (x2, y2) = pts[(i + 1) % pts.len()];
                    if (y1 <= fy && y2 > fy) || (y2 <= fy && y1 > fy) {
                        let t = (fy - y1) / (y2 - y1);
                        xs.push(x1 + t * (x2 - x1));
                    }
                }
                xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                for pair in xs.as_chunks::<2>().0 {
                    let l = pair[0].ceil() as i64;
                    let r = pair[1].floor() as i64;
                    for x in l..=r {
                        if x >= 0 && (x as usize) < w {
                            mask[y * w + x as usize] = true;
                        }
                    }
                }
            }
        }
        _ => {}
    }
    mask
}

const ELLIPSE_SEGMENTS: i32 = 64;

/// Load a font from a `.ttf`/`.otf` file.
pub fn load_font(path: &std::path::Path) -> Option<FontArc> {
    let bytes = std::fs::read(path).ok()?;
    FontArc::try_from_vec(bytes).ok()
}

/// Enumerate the installed font *faces* (GDI typeface names, e.g. "Tahoma",
/// "Arial Unicode MS"), sorted, for the editor's font-name dropdown
/// (spec 07 §13.5 `FontNameList`).
///
/// `EnumFontFamiliesExA` with a zeroed LOGFONT and the default charset is
/// the standard way; the callback receives one entry per face.
pub fn font_families() -> Vec<String> {
    use windows_sys::Win32::Foundation::LPARAM;
    use windows_sys::Win32::Graphics::Gdi::{
        EnumFontFamiliesExA, GetDC, ReleaseDC, LOGFONTA, TEXTMETRICA,
    };

    unsafe extern "system" fn cb(
        logfont: *const LOGFONTA,
        metrics: *const TEXTMETRICA,
        _type_: u32,
        param: LPARAM,
    ) -> i32 {
        unsafe {
            let out = &mut *(param as *mut Vec<String>);
            // GDI raster fonts (System, Terminal, ...) report tmHeight <= 0
            // and cannot be loaded as face files; the dropdown only wants
            // loadable families.
            if (*metrics).tmHeight > 0 {
                // Offset of lfFaceName within LOGFONTA, taken from the
                // field itself so it cannot drift from the binding.
                let face = std::ptr::addr_of!((*logfont).lfFaceName);
                let name: Vec<u8> = std::slice::from_raw_parts(face.cast::<u8>(), 32)
                    .iter()
                    .take_while(|b| **b != 0)
                    .copied()
                    .collect();
                if let Ok(s) = String::from_utf8(name) {
                    // "@..." names are the vertical-writing variants of
                    // the preceding face; not useful as editor fonts.
                    if !s.is_empty() && !s.starts_with('@') {
                        out.push(s);
                    }
                }
            }
            1 // keep enumerating
        }
    }

    let mut out: Vec<String> = Vec::new();
    unsafe {
        // CreateDCA with all-null arguments fails on current Windows; the
        // screen DC is the enumeration source the docs intend anyway.
        let hdc = GetDC(std::ptr::null_mut());
        if hdc.is_null() {
            return out;
        }
        let mut lf: LOGFONTA = std::mem::zeroed();
        lf.lfCharSet = windows_sys::Win32::Graphics::Gdi::DEFAULT_CHARSET;
        EnumFontFamiliesExA(
            hdc,
            &lf,
            Some(cb),
            &mut out as *mut Vec<String> as LPARAM,
            0,
        );
        ReleaseDC(std::ptr::null_mut(), hdc);
    }
    out.sort();
    out.dedup();
    out
}

/// The DFM `RCMOUSECURSORS` sprite sheet: 20 cells in one row at 100 %
/// (the same resource packs 150 % and 200 % rows below it; the Draw canvas
/// rasterises at image resolution, so the largest row is the right source).
pub fn cursor_sheet() -> Option<&'static image::RgbaImage> {
    static SHEET: std::sync::OnceLock<Option<image::RgbaImage>> = std::sync::OnceLock::new();
    SHEET
        .get_or_init(|| {
            image::load_from_memory(include_bytes!("../../assets/cursor-sprites.png"))
                .ok()
                .map(|i| i.to_rgba8())
        })
        .as_ref()
}

/// Load the system colour-emoji face. Windows ships it as
/// `seguiemj.ttf`; the generic family resolver does not map the GDI name
/// "Segoe UI Emoji" to that file, so try the known names explicitly.
pub fn emoji_font() -> Option<FontArc> {
    static EMOJI: std::sync::OnceLock<Option<FontArc>> = std::sync::OnceLock::new();
    if let Some(cached) = EMOJI.get() {
        return cached.clone();
    }
    let loaded = load_emoji_font();
    let _ = EMOJI.set(loaded.clone());
    loaded
}

fn load_emoji_font() -> Option<FontArc> {
    let dir = std::env::var("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from(r"C:\Windows"))
        .join("Fonts");
    for name in ["seguiemj.ttf", "seguisym.ttf", "arialuni.ttf"] {
        if let Some(f) = load_font(&dir.join(name)) {
            return Some(f);
        }
    }
    None
}

/// Resolve a font *family name* (as the dropdown lists it) to a loadable
/// `FontArc`. Tries the name as a file stem under `%SystemRoot%\Fonts`, then
/// the common file-name forms the Windows fonts directory actually uses.
/// Returns `None` when the family is not installed under a loadable name;
/// callers fall back to the default face.
pub fn font_by_name(name: &str) -> Option<FontArc> {
    let dir = std::env::var("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from(r"C:\Windows"));
    let fonts = dir.join("Fonts");
    let lower = name.to_lowercase();
    let stem = lower.replace(' ', "");
    for candidate in [
        format!("{lower}.ttf"),
        format!("{stem}.ttf"),
        format!("{lower}.ttc"),
        format!("{lower}.otf"),
    ] {
        if let Some(f) = load_font(&fonts.join(&candidate)) {
            return Some(f);
        }
    }
    // A few families ship under names that match neither form (e.g.
    // "Microsoft YaHei" -> msyh.ttc). Scan the directory for a case- and
    // space-insensitive stem match instead of hardcoding a table.
    if let Ok(entries) = std::fs::read_dir(&fonts) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if file_stem.to_lowercase().replace(' ', "") == stem {
                if let Some(f) = load_font(&path) {
                    return Some(f);
                }
            }
        }
    }
    None
}

/// The original's default UI/editor face is Tahoma (spec 04 §5.1:
/// "Font: Tahoma, height -11"). Fall back through the usual Windows names
/// so the editor still has *a* font on machines without Tahoma.
pub fn default_font() -> Option<FontArc> {
    const CANDIDATES: [&str; 6] = [
        "tahomabd.ttf",
        "tahomai.ttf",
        "tahomau.ttf",
        "tahomauz.ttf",
        "tahoma.ttf",
        "arial.ttf",
    ];
    let dir = std::env::var("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from(r"C:\Windows"));
    let fonts = dir.join("Fonts");
    for name in CANDIDATES {
        if let Some(f) = load_font(&fonts.join(name)) {
            return Some(f);
        }
    }
    None
}

/// Text metrics for `text` at `size`, used for layout and hit-testing.
pub fn measure(font: &FontArc, text: &str, size: f32, letter_spacing: f32) -> Vec2 {
    use ab_glyph::ScaleFont;
    if text.is_empty() {
        return Vec2::ZERO;
    }
    let scale = PxScale::from(size);
    let sf = font.as_scaled(scale);
    let mut w = 0.0;
    let mut prev = ab_glyph::GlyphId(0);
    for ch in text.chars() {
        let id = font.glyph_id(ch);
        if prev.0 != 0 {
            w += sf.kern(prev, id);
        }
        w += sf.h_advance(id) + letter_spacing;
        prev = id;
    }
    Vec2::new((w - letter_spacing).max(0.0), sf.height())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_is_opaque_then_translucent() {
        let mut c = Canvas::new(4, 4);
        c.blend(1, 1, [255, 0, 0, 255], 1.0);
        let i = (4 + 1) * 4;
        assert_eq!(&c.data[i..i + 4], &[255, 0, 0, 255]);

        // A 50 % white pass over red lands near the midpoint.
        let mut d = Canvas::new(2, 2);
        d.data
            .copy_from_slice(&[255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        d.blend(0, 0, [255, 255, 255, 255], 0.5);
        // White over red: red stays 255, green and blue land near 127.
        assert_eq!(d.data[0], 255, "red channel: {}", d.data[0]);
        assert!(
            (120..=135).contains(&d.data[1]),
            "green channel: {}",
            d.data[1]
        );
        assert!(
            (120..=135).contains(&d.data[2]),
            "blue channel: {}",
            d.data[2]
        );
    }

    #[test]
    fn fill_rect_respects_bounds() {
        let mut c = Canvas::new(4, 4);
        c.fill_rect((-5, -5, 1, 1), [255, 255, 255, 255], 1.0, 0.0, false);
        // Only the in-bounds corner is painted.
        assert_eq!(c.data[0], 255);
        assert_eq!(c.data[(3 * 4 + 3) * 4], 0);
    }

    #[test]
    fn oval_fill_leaves_corners_empty() {
        let mut c = Canvas::new(9, 9);
        c.fill_rect((0, 0, 8, 8), [255, 255, 255, 255], 1.0, 0.0, true);
        // Centre painted, corner not.
        assert_eq!(c.data[(4 * 9 + 4) * 4], 255);
        assert_eq!(c.data[0], 0);
    }

    #[test]
    fn stroke_line_hits_both_endpoints() {
        let mut c = Canvas::new(16, 16);
        c.stroke_line((0.0, 0.0), (15.0, 0.0), [255, 255, 255, 255], 1.0, 1.0, &[]);
        assert_eq!(c.data[0], 255);
        assert_eq!(c.data[15 * 4], 255);
        // Midpoint too.
        assert_eq!(c.data[7 * 4], 255);
    }

    #[test]
    fn dash_pattern_leaves_gaps() {
        let mut c = Canvas::new(32, 4);
        c.stroke_line(
            (0.0, 1.0),
            (31.0, 1.0),
            [255, 255, 255, 255],
            1.0,
            1.0,
            &[2.0, 2.0],
        );
        let row = 1;
        let mut painted = 0;
        let mut blank = 0;
        for x in 0..32 {
            if c.data[(row * 32 + x) * 4] > 128 {
                painted += 1;
            } else {
                blank += 1;
            }
        }
        assert!(
            painted > 0 && blank > 0,
            "dash produced neither lit nor dark pixels"
        );
    }

    #[test]
    fn polygon_fill_is_scanline_correct() {
        let mut c = Canvas::new(10, 10);
        let tri = [(0.0, 0.0), (9.0, 0.0), (4.5, 9.0)];
        c.fill_polygon(&tri, [255, 255, 255, 255], 1.0);
        // Row 4 spans x = 3..6, so (4, 4) is inside.
        assert_eq!(c.data[(4 * 10 + 4) * 4], 255);
        // Row 0 spans x = 1..8, so (0, 0) is outside.
        assert_eq!(c.data[0], 0);
        // Below the apex there is nothing at all.
        assert_eq!(c.data[(9 * 10 + 5) * 4], 0);
    }

    #[test]
    fn measure_is_zero_for_empty_and_grows_with_text() {
        let Some(f) = default_font() else { return };
        assert_eq!(measure(&f, "", 16.0, 0.0), Vec2::ZERO);
        let a = measure(&f, "i", 16.0, 0.0);
        let b = measure(&f, "iiii", 16.0, 0.0);
        assert!(b.x > a.x);
    }

    #[test]
    fn font_families_lists_installed_faces_sorted() {
        let families = font_families();
        assert!(!families.is_empty(), "no font families enumerated");
        // The default editor face must be among them on any Windows box.
        assert!(
            families.iter().any(|f| f.eq_ignore_ascii_case("tahoma")),
            "Tahoma missing from {families:?}"
        );
        let mut sorted = families.clone();
        sorted.sort();
        assert_eq!(families, sorted, "families must come back sorted");
    }

    #[test]
    fn font_by_name_resolves_tahoma_and_rejects_garbage() {
        let f = font_by_name("Tahoma");
        assert!(f.is_some(), "Tahoma should resolve on Windows");
        assert!(font_by_name("NoSuchFontFace12345").is_none());
    }

    /// Naive O(W*H*K^2) reference implementation used to verify separable blur
    /// and block-based mosaic against exact baseline behavior.
    fn naive_blur_region(
        src_data: &[u8],
        width: usize,
        (l, t, r, b): (usize, usize, usize, usize),
        k: usize,
        smooth: bool,
    ) -> Vec<u8> {
        let mut out = src_data.to_vec();
        let w = r - l + 1;
        let h = b - t + 1;
        for y in 0..h {
            for x in 0..w {
                let (bx, by) = if smooth {
                    (x.saturating_sub(k / 2), y.saturating_sub(k / 2))
                } else {
                    ((x / k) * k, (y / k) * k)
                };
                let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
                for yy in by..(by + k).min(h) {
                    for xx in bx..(bx + k).min(w) {
                        let i = ((t + yy) * width + (l + xx)) * 4;
                        sr += src_data[i] as u32;
                        sg += src_data[i + 1] as u32;
                        sb += src_data[i + 2] as u32;
                        n += 1;
                    }
                }
                let di = ((t + y) * width + (l + x)) * 4;
                out[di] = (sr / n) as u8;
                out[di + 1] = (sg / n) as u8;
                out[di + 2] = (sb / n) as u8;
            }
        }
        out
    }

    fn patterned_canvas(w: usize, h: usize) -> Canvas {
        let mut data = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                data[i] = ((x * 13 + y * 7) % 256) as u8;
                data[i + 1] = ((x * 5 + y * 17) % 256) as u8;
                data[i + 2] = ((x * 29 + y * 3) % 256) as u8;
                data[i + 3] = 255;
            }
        }
        Canvas::from_rgba(w, h, data)
    }

    #[test]
    fn blur_region_smooth_matches_naive_within_1_lsb_across_edge_cases() {
        for &(w, h, l, t, r, b, k) in &[
            (1, 1, 0, 0, 0, 0, 1),
            (1, 1, 0, 0, 0, 0, 5),
            (5, 5, 0, 0, 4, 4, 1),
            (12, 10, 0, 0, 11, 9, 4),
            (12, 10, 2, 1, 9, 8, 5),
            (8, 6, 0, 0, 7, 5, 20), // k > w and k > h
        ] {
            let mut c = patterned_canvas(w, h);
            let expected = naive_blur_region(&c.data, w, (l, t, r, b), k, true);
            c.blur_region(
                (l as i64, t as i64, r as i64, b as i64),
                k as i64,
                true,
                0,
                None,
            );
            for (idx, (&got, &exp)) in c.data.iter().zip(expected.iter()).enumerate() {
                assert!(
                    got.abs_diff(exp) <= 1,
                    "smooth mismatch at byte {idx} for ({w}x{h}, k={k}): got {got}, expected {exp}"
                );
            }
        }
    }

    #[test]
    fn blur_region_mosaic_matches_naive_exact_across_edge_cases() {
        for &(w, h, l, t, r, b, k) in &[
            (1, 1, 0, 0, 0, 0, 1),
            (7, 5, 0, 0, 6, 4, 3),
            (16, 12, 3, 2, 13, 10, 4),
            (8, 6, 0, 0, 7, 5, 20),
        ] {
            let mut c = patterned_canvas(w, h);
            let expected = naive_blur_region(&c.data, w, (l, t, r, b), k, false);
            c.blur_region(
                (l as i64, t as i64, r as i64, b as i64),
                k as i64,
                false,
                0,
                None,
            );
            assert_eq!(
                c.data, expected,
                "mosaic exact mismatch for ({w}x{h}, k={k})"
            );
        }
    }

    #[test]
    fn blur_region_k_zero_is_noop_and_mask_restricts_writes() {
        let mut c = patterned_canvas(8, 8);
        let orig = c.data.clone();
        c.blur_region((0, 0, 7, 7), 0, true, 0, None);
        assert_eq!(c.data, orig);

        let mut mask = vec![false; 16];
        mask[0] = true; // only (2, 2)
        c.blur_region((2, 2, 5, 5), 3, false, 0, Some(&mask));
        // Unmasked pixel inside region stays untouched.
        assert_eq!(
            &c.data[(3 * 8 + 3) * 4..(3 * 8 + 3) * 4 + 4],
            &orig[(3 * 8 + 3) * 4..(3 * 8 + 3) * 4 + 4]
        );
    }

    #[test]
    #[ignore = "4K micro-benchmark; run with cargo test --release -- --ignored --nocapture"]
    fn bench_4k_blur_and_mosaic() {
        let (w, h) = (3840usize, 2160usize);
        let base = patterned_canvas(w, h);

        let mut c_blur = Canvas::from_rgba(w, h, base.data.clone());
        let t0 = std::time::Instant::now();
        c_blur.blur_region((0, 0, w as i64 - 1, h as i64 - 1), 12, true, 0, None);
        let dt_blur = t0.elapsed();

        let mut c_mosaic = Canvas::from_rgba(w, h, base.data);
        let t1 = std::time::Instant::now();
        c_mosaic.blur_region((0, 0, w as i64 - 1, h as i64 - 1), 12, false, 0, None);
        let dt_mosaic = t1.elapsed();

        println!("4K (3840x2160) k=12: separable blur={dt_blur:?}, block mosaic={dt_mosaic:?}");
    }

    #[test]
    fn blur_reciprocal_is_exact_for_all_counts_up_to_255() {
        for cnt in 1u32..=255 {
            let rcp = blur_rcp(cnt);
            for sum in 0u32..=(255 * cnt) {
                assert_eq!(
                    blur_div_rcp(sum, rcp),
                    (sum / cnt) as u8,
                    "mismatch for sum={sum}, cnt={cnt}, rcp={rcp}"
                );
            }
        }
        assert!(blur_rcp_opt(0).is_none());
        assert!(blur_rcp_opt(256).is_none());
    }

    /// Reference baseline two-pass smooth box blur using exact `u32` division
    /// and a full `w * h * 3` intermediate buffer for bit-for-bit parity checks.
    fn baseline_smooth_blur_region(
        canvas: &mut Canvas,
        (l, t, r, b): (i64, i64, i64, i64),
        k: i64,
        shape: u8,
        mask: Option<&[bool]>,
    ) {
        if k <= 0 || r < l || b < t || canvas.width == 0 || canvas.height == 0 {
            return;
        }
        let l = l.max(0);
        let t = t.max(0);
        let r = r.min(canvas.width as i64 - 1);
        let b = b.min(canvas.height as i64 - 1);
        if r < l || b < t {
            return;
        }
        let lu = l as usize;
        let tu = t as usize;
        let w = (r - l + 1) as usize;
        let h = (b - t + 1) as usize;
        let k = k as usize;
        let stride = canvas.width;
        let half = k / 2;
        let mut horiz = vec![0u8; w * h * 3];
        for y in 0..h {
            let src_row = ((tu + y) * stride + lu) * 4;
            let dst_row = y * w * 3;
            let mut sr = 0u32;
            let mut sg = 0u32;
            let mut sb = 0u32;
            let mut cur_bx = 0usize;
            let mut cur_ex = 0usize;
            for x in 0..w {
                let target_bx = x.saturating_sub(half);
                let target_ex = (target_bx + k).min(w);
                while cur_ex < target_ex {
                    let si = src_row + cur_ex * 4;
                    sr += canvas.data[si] as u32;
                    sg += canvas.data[si + 1] as u32;
                    sb += canvas.data[si + 2] as u32;
                    cur_ex += 1;
                }
                while cur_bx < target_bx {
                    let si = src_row + cur_bx * 4;
                    sr -= canvas.data[si] as u32;
                    sg -= canvas.data[si + 1] as u32;
                    sb -= canvas.data[si + 2] as u32;
                    cur_bx += 1;
                }
                let cnt = (cur_ex - cur_bx) as u32;
                let di = dst_row + x * 3;
                horiz[di] = (sr / cnt) as u8;
                horiz[di + 1] = (sg / cnt) as u8;
                horiz[di + 2] = (sb / cnt) as u8;
            }
        }
        let mut col_r = vec![0u32; w];
        let mut col_g = vec![0u32; w];
        let mut col_b = vec![0u32; w];
        let mut cur_by = 0usize;
        let mut cur_ey = 0usize;
        for y in 0..h {
            let target_by = y.saturating_sub(half);
            let target_ey = (target_by + k).min(h);
            while cur_ey < target_ey {
                let h_row = cur_ey * w * 3;
                for x in 0..w {
                    let hi = h_row + x * 3;
                    col_r[x] += horiz[hi] as u32;
                    col_g[x] += horiz[hi + 1] as u32;
                    col_b[x] += horiz[hi + 2] as u32;
                }
                cur_ey += 1;
            }
            while cur_by < target_by {
                let h_row = cur_by * w * 3;
                for x in 0..w {
                    let hi = h_row + x * 3;
                    col_r[x] -= horiz[hi] as u32;
                    col_g[x] -= horiz[hi + 1] as u32;
                    col_b[x] -= horiz[hi + 2] as u32;
                }
                cur_by += 1;
            }
            let cnt = (cur_ey - cur_by) as u32;
            let dst_row = ((tu + y) * stride + lu) * 4;
            let mask_row = y * w;
            for x in 0..w {
                if shape != 0 && !shape_inside(shape, x as f32, y as f32, w, h) {
                    continue;
                }
                if let Some(m) = mask {
                    if !m[mask_row + x] {
                        continue;
                    }
                }
                let di = dst_row + x * 4;
                canvas.data[di] = (col_r[x] / cnt) as u8;
                canvas.data[di + 1] = (col_g[x] / cnt) as u8;
                canvas.data[di + 2] = (col_b[x] / cnt) as u8;
            }
        }
    }

    #[test]
    fn smooth_blur_matches_baseline_bit_for_bit() {
        let base = patterned_canvas(64, 48);
        // Odd and even k, k=1, k=2, k=12, narrow w <= k, sub-regions, shapes, masks.
        let cases = [
            ((0, 0, 63, 47), 1, 0, false),
            ((0, 0, 63, 47), 2, 0, false),
            ((0, 0, 63, 47), 3, 0, false),
            ((0, 0, 63, 47), 7, 0, false),
            ((0, 0, 63, 47), 12, 0, false),
            ((5, 3, 50, 40), 11, 0, false),
            ((10, 10, 14, 14), 12, 0, false), // w <= k and h <= k
            ((10, 10, 14, 40), 5, 0, false),  // w == k
            ((4, 6, 55, 42), 9, 1, false),    // ellipse shape
            ((4, 6, 55, 42), 8, 2, false),    // rounded rect shape
            ((3, 5, 50, 38), 6, 0, true),     // custom mask
            ((3, 5, 50, 38), 13, 1, true),    // shape + mask
        ];
        for (rect, k, shape, use_mask) in cases {
            let mut opt = Canvas::from_rgba(64, 48, base.data.clone());
            let mut ref_c = Canvas::from_rgba(64, 48, base.data.clone());
            let w = (rect.2 - rect.0 + 1) as usize;
            let h = (rect.3 - rect.1 + 1) as usize;
            let mask_vec: Option<Vec<bool>> = if use_mask {
                Some((0..w * h).map(|i| (i * 7 + 3) % 5 < 3).collect())
            } else {
                None
            };
            opt.blur_region(rect, k, true, shape, mask_vec.as_deref());
            baseline_smooth_blur_region(&mut ref_c, rect, k, shape, mask_vec.as_deref());
            assert_eq!(
                opt.data, ref_c.data,
                "parity mismatch for rect={rect:?}, k={k}, shape={shape}, use_mask={use_mask}"
            );
        }

        // Large kernel k > 255 exercises exact u32 division fallback.
        let wide = patterned_canvas(300, 16);
        let mut opt_wide = Canvas::from_rgba(300, 16, wide.data.clone());
        let mut ref_wide = Canvas::from_rgba(300, 16, wide.data);
        opt_wide.blur_region((0, 0, 299, 15), 260, true, 0, None);
        baseline_smooth_blur_region(&mut ref_wide, (0, 0, 299, 15), 260, 0, None);
        assert_eq!(opt_wide.data, ref_wide.data, "parity mismatch for k=260");
    }
}
