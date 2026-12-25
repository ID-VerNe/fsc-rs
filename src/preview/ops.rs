//! Pure image transforms, color/effect pixel operations, DIB decoding,
//! and status/tab formatting helpers for the Preview window.
//!
//! Kept free of Win32 handles so every operation is fast, deterministic,
//! and thoroughly unit-testable headlessly.

use crate::image::RgbaImage;

/// Rotate 90 degrees clockwise: `(x, y) -> (h - 1 - y, x)`.
pub(super) fn rotate_90_cw(img: &RgbaImage) -> RgbaImage {
    let (w, h) = (img.width, img.height);
    if w == 0 || h == 0 {
        return img.clone();
    }
    let mut out = RgbaImage::new(h, w);
    for y in 0..h {
        for x in 0..w {
            out.put((h - 1 - y) as u32, x as u32, img.get(x as u32, y as u32));
        }
    }
    out
}

/// Rotate 90 degrees counter-clockwise: `(x, y) -> (y, w - 1 - x)`.
pub(super) fn rotate_90_ccw(img: &RgbaImage) -> RgbaImage {
    let (w, h) = (img.width, img.height);
    if w == 0 || h == 0 {
        return img.clone();
    }
    let mut out = RgbaImage::new(h, w);
    for y in 0..h {
        for x in 0..w {
            out.put(y as u32, (w - 1 - x) as u32, img.get(x as u32, y as u32));
        }
    }
    out
}

/// Rotate 180 degrees: `(x, y) -> (w - 1 - x, h - 1 - y)`.
pub(super) fn rotate_180(img: &RgbaImage) -> RgbaImage {
    let (w, h) = (img.width, img.height);
    if w == 0 || h == 0 {
        return img.clone();
    }
    let mut out = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            out.put(
                (w - 1 - x) as u32,
                (h - 1 - y) as u32,
                img.get(x as u32, y as u32),
            );
        }
    }
    out
}

/// Flip horizontally (mirror left ↔ right).
pub(super) fn flip_horizontal(img: &RgbaImage) -> RgbaImage {
    let (w, h) = (img.width, img.height);
    if w == 0 || h == 0 {
        return img.clone();
    }
    let mut out = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            out.put((w - 1 - x) as u32, y as u32, img.get(x as u32, y as u32));
        }
    }
    out
}

/// Flip vertically (mirror top ↔ bottom).
pub(super) fn flip_vertical(img: &RgbaImage) -> RgbaImage {
    let (w, h) = (img.width, img.height);
    if w == 0 || h == 0 {
        return img.clone();
    }
    let mut out = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            out.put(x as u32, (h - 1 - y) as u32, img.get(x as u32, y as u32));
        }
    }
    out
}

/// Bilinear resize to `(new_w, new_h)` (clamped to at least 1×1).
pub(super) fn resize_bilinear(img: &RgbaImage, new_w: usize, new_h: usize) -> RgbaImage {
    let (sw, sh) = (img.width, img.height);
    if sw == 0 || sh == 0 {
        return img.clone();
    }
    let dw = new_w.max(1);
    let dh = new_h.max(1);
    if dw == sw && dh == sh {
        return img.clone();
    }
    let mut out = RgbaImage::new(dw, dh);
    let x_scale = sw as f32 / dw as f32;
    let y_scale = sh as f32 / dh as f32;
    for dy in 0..dh {
        let sy_f = ((dy as f32 + 0.5) * y_scale - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy_f.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy_f - y0 as f32;
        for dx in 0..dw {
            let sx_f = ((dx as f32 + 0.5) * x_scale - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx_f.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx_f - x0 as f32;

            let p00 = img.get(x0 as u32, y0 as u32);
            let p10 = img.get(x1 as u32, y0 as u32);
            let p01 = img.get(x0 as u32, y1 as u32);
            let p11 = img.get(x1 as u32, y1 as u32);
            let mut px = [0u8; 4];
            for c in 0..4 {
                let top = p00[c] as f32 * (1.0 - fx) + p10[c] as f32 * fx;
                let bot = p01[c] as f32 * (1.0 - fx) + p11[c] as f32 * fx;
                px[c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
            out.put(dx as u32, dy as u32, px);
        }
    }
    out
}

/// Scale image proportionally by `percent` (e.g. 50, 75, 125, 150, 200).
pub(super) fn scale_percent(img: &RgbaImage, percent: u32) -> RgbaImage {
    let pct = percent.clamp(5, 800) as f32 / 100.0;
    let nw = ((img.width as f32) * pct).round().max(1.0) as usize;
    let nh = ((img.height as f32) * pct).round().max(1.0) as usize;
    resize_bilinear(img, nw, nh)
}

// --- Color & Pixel Effects ------------------------------------------------

/// Convert masked pixels to luminance grayscale (Rec. 601).
pub(super) fn grayscale(img: &RgbaImage, mask: impl Fn(i32, i32) -> bool) -> RgbaImage {
    let mut out = img.clone();
    for y in 0..out.height {
        for x in 0..out.width {
            if !mask(x as i32, y as i32) {
                continue;
            }
            let p = out.get(x as u32, y as u32);
            let g = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32)
                .round()
                .clamp(0.0, 255.0) as u8;
            out.put(x as u32, y as u32, [g, g, g, p[3]]);
        }
    }
    out
}

/// Invert RGB channels (negative) on masked pixels.
pub(super) fn invert(img: &RgbaImage, mask: impl Fn(i32, i32) -> bool) -> RgbaImage {
    let mut out = img.clone();
    for y in 0..out.height {
        for x in 0..out.width {
            if !mask(x as i32, y as i32) {
                continue;
            }
            let p = out.get(x as u32, y as u32);
            out.put(
                x as u32,
                y as u32,
                [255 - p[0], 255 - p[1], 255 - p[2], p[3]],
            );
        }
    }
    out
}

/// Apply warm sepia tone to masked pixels.
pub(super) fn sepia(img: &RgbaImage, mask: impl Fn(i32, i32) -> bool) -> RgbaImage {
    let mut out = img.clone();
    for y in 0..out.height {
        for x in 0..out.width {
            if !mask(x as i32, y as i32) {
                continue;
            }
            let p = out.get(x as u32, y as u32);
            let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
            let nr = (0.393 * r + 0.769 * g + 0.189 * b)
                .round()
                .clamp(0.0, 255.0) as u8;
            let ng = (0.349 * r + 0.686 * g + 0.168 * b)
                .round()
                .clamp(0.0, 255.0) as u8;
            let nb = (0.272 * r + 0.534 * g + 0.131 * b)
                .round()
                .clamp(0.0, 255.0) as u8;
            out.put(x as u32, y as u32, [nr, ng, nb, p[3]]);
        }
    }
    out
}

/// Adjust brightness (`-100..=100`) and contrast (`-100..=100`) on masked pixels.
pub(super) fn brightness_contrast(
    img: &RgbaImage,
    brightness: i32,
    contrast: i32,
    mask: impl Fn(i32, i32) -> bool,
) -> RgbaImage {
    let b_shift = (brightness.clamp(-100, 100) as f32) * 2.55;
    let c = contrast.clamp(-100, 100) as f32 * 2.55;
    let factor = (259.0 * (c + 255.0)) / (255.0 * (259.0 - c)).max(1.0);
    let mut out = img.clone();
    for y in 0..out.height {
        for x in 0..out.width {
            if !mask(x as i32, y as i32) {
                continue;
            }
            let p = out.get(x as u32, y as u32);
            let adj = |v: u8| -> u8 {
                let v = v as f32 + b_shift;
                (factor * (v - 128.0) + 128.0).round().clamp(0.0, 255.0) as u8
            };
            out.put(x as u32, y as u32, [adj(p[0]), adj(p[1]), adj(p[2]), p[3]]);
        }
    }
    out
}

/// Box blur on masked pixels with kernel half-width `radius`.
///
/// Uses a two-pass separable sliding-window box blur running in O(W * H) time
/// regardless of `radius`.
pub(super) fn blur_box(
    img: &RgbaImage,
    radius: usize,
    mask: impl Fn(i32, i32) -> bool,
) -> RgbaImage {
    let (w, h) = (img.width, img.height);
    if w == 0 || h == 0 || radius == 0 {
        return img.clone();
    }
    let r = radius.min(12);
    // Pass 1 (horizontal): sliding window [x.saturating_sub(r) ..= (x + r).min(w - 1)].
    let mut horiz = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = y * w * 4;
        let mut sr = 0u32;
        let mut sg = 0u32;
        let mut sb = 0u32;
        let mut sa = 0u32;
        let mut cur_x0 = 0usize;
        let mut cur_x1 = 0usize; // exclusive
        for x in 0..w {
            let target_x0 = x.saturating_sub(r);
            let target_x1 = (x + r + 1).min(w);
            while cur_x1 < target_x1 {
                let si = src_row + cur_x1 * 4;
                sr += img.data[si] as u32;
                sg += img.data[si + 1] as u32;
                sb += img.data[si + 2] as u32;
                sa += img.data[si + 3] as u32;
                cur_x1 += 1;
            }
            while cur_x0 < target_x0 {
                let si = src_row + cur_x0 * 4;
                sr -= img.data[si] as u32;
                sg -= img.data[si + 1] as u32;
                sb -= img.data[si + 2] as u32;
                sa -= img.data[si + 3] as u32;
                cur_x0 += 1;
            }
            let cnt = (cur_x1 - cur_x0) as u32;
            let di = src_row + x * 4;
            horiz[di] = (sr / cnt) as u8;
            horiz[di + 1] = (sg / cnt) as u8;
            horiz[di + 2] = (sb / cnt) as u8;
            horiz[di + 3] = (sa / cnt) as u8;
        }
    }

    // Pass 2 (vertical): row-by-row sliding window using column sums,
    // writing only where `mask(x, y)` holds.
    let mut out = img.clone();
    let mut col_r = vec![0u32; w];
    let mut col_g = vec![0u32; w];
    let mut col_b = vec![0u32; w];
    let mut col_a = vec![0u32; w];
    let mut cur_y0 = 0usize;
    let mut cur_y1 = 0usize; // exclusive
    for y in 0..h {
        let target_y0 = y.saturating_sub(r);
        let target_y1 = (y + r + 1).min(h);
        while cur_y1 < target_y1 {
            let h_row = cur_y1 * w * 4;
            for x in 0..w {
                let hi = h_row + x * 4;
                col_r[x] += horiz[hi] as u32;
                col_g[x] += horiz[hi + 1] as u32;
                col_b[x] += horiz[hi + 2] as u32;
                col_a[x] += horiz[hi + 3] as u32;
            }
            cur_y1 += 1;
        }
        while cur_y0 < target_y0 {
            let h_row = cur_y0 * w * 4;
            for x in 0..w {
                let hi = h_row + x * 4;
                col_r[x] -= horiz[hi] as u32;
                col_g[x] -= horiz[hi + 1] as u32;
                col_b[x] -= horiz[hi + 2] as u32;
                col_a[x] -= horiz[hi + 3] as u32;
            }
            cur_y0 += 1;
        }
        let cnt = (cur_y1 - cur_y0) as u32;
        let dst_row = y * w * 4;
        for x in 0..w {
            if !mask(x as i32, y as i32) {
                continue;
            }
            let di = dst_row + x * 4;
            out.data[di] = (col_r[x] / cnt) as u8;
            out.data[di + 1] = (col_g[x] / cnt) as u8;
            out.data[di + 2] = (col_b[x] / cnt) as u8;
            out.data[di + 3] = (col_a[x] / cnt) as u8;
        }
    }
    out
}

/// Spotlight effect: keep masked (selected) pixels untouched and dim everything
/// outside by `dim_factor` (e.g. `0.35`).
pub(super) fn spotlight(
    img: &RgbaImage,
    dim_factor: f32,
    mask: impl Fn(i32, i32) -> bool,
) -> RgbaImage {
    let k = dim_factor.clamp(0.0, 1.0);
    let mut out = img.clone();
    for y in 0..out.height {
        for x in 0..out.width {
            if mask(x as i32, y as i32) {
                continue;
            }
            let p = out.get(x as u32, y as u32);
            out.put(
                x as u32,
                y as u32,
                [
                    (p[0] as f32 * k).round() as u8,
                    (p[1] as f32 * k).round() as u8,
                    (p[2] as f32 * k).round() as u8,
                    p[3],
                ],
            );
        }
    }
    out
}

/// Add a solid border of `thickness` px around all 4 edges.
pub(super) fn add_border(img: &RgbaImage, thickness: usize, color: [u8; 4]) -> RgbaImage {
    let t = thickness.max(1);
    let nw = img.width + t * 2;
    let nh = img.height + t * 2;
    let mut out = RgbaImage::new(nw, nh);
    for y in 0..nh {
        for x in 0..nw {
            out.put(x as u32, y as u32, color);
        }
    }
    for y in 0..img.height {
        for x in 0..img.width {
            out.put((x + t) as u32, (y + t) as u32, img.get(x as u32, y as u32));
        }
    }
    out
}

/// Add a clean 1px edge + soft drop shadow on the right and bottom edges.
pub(super) fn add_drop_shadow(img: &RgbaImage, shadow_size: usize, bg: [u8; 4]) -> RgbaImage {
    let s = shadow_size.clamp(2, 32);
    let pad = 4usize;
    let nw = img.width + pad + s + pad;
    let nh = img.height + pad + s + pad;
    let mut out = RgbaImage::new(nw, nh);
    for y in 0..nh {
        for x in 0..nw {
            out.put(x as u32, y as u32, bg);
        }
    }
    // Soft shadow falloff behind bottom-right offset `(pad + s/2, pad + s/2)`.
    // Skip the interior `[pad .. pad + img.width) x [pad .. pad + img.height)`
    // because the opaque original image overwrites it completely below.
    let ox = pad + s / 2;
    let oy = pad + s / 2;
    let img_x1 = pad + img.width;
    let img_y1 = pad + img.height;
    let shade_px = |out: &mut RgbaImage, x: usize, y: usize| {
        let dx = if x < ox {
            ox - x
        } else if x >= ox + img.width {
            x - (ox + img.width) + 1
        } else {
            0
        };
        let dy = if y < oy {
            oy - y
        } else if y >= oy + img.height {
            y - (oy + img.height) + 1
        } else {
            0
        };
        let dist = ((dx * dx + dy * dy) as f32).sqrt();
        if dist <= s as f32 {
            let alpha = (1.0 - dist / (s as f32 + 1.0)).powf(1.6) * 0.45;
            let inv = 1.0 - alpha;
            out.put(
                x as u32,
                y as u32,
                [
                    (bg[0] as f32 * inv).round() as u8,
                    (bg[1] as f32 * inv).round() as u8,
                    (bg[2] as f32 * inv).round() as u8,
                    255,
                ],
            );
        }
    };
    for y in 0..nh {
        if y >= pad && y < img_y1 {
            for x in 0..pad {
                shade_px(&mut out, x, y);
            }
            for x in img_x1..nw {
                shade_px(&mut out, x, y);
            }
        } else {
            for x in 0..nw {
                shade_px(&mut out, x, y);
            }
        }
    }
    // Blit original image at `(pad, pad)` with a subtle 1px dark hairline frame.
    for y in 0..img.height {
        for x in 0..img.width {
            out.put(
                (x + pad) as u32,
                (y + pad) as u32,
                img.get(x as u32, y as u32),
            );
        }
    }
    let frame = [140, 140, 140, 255];
    for x in pad.saturating_sub(1)..=(pad + img.width).min(nw - 1) {
        if pad > 0 {
            out.put(x as u32, (pad - 1) as u32, frame);
        }
        if pad + img.height < nh {
            out.put(x as u32, (pad + img.height) as u32, frame);
        }
    }
    for y in pad.saturating_sub(1)..=(pad + img.height).min(nh - 1) {
        if pad > 0 {
            out.put((pad - 1) as u32, y as u32, frame);
        }
        if pad + img.width < nw {
            out.put((pad + img.width) as u32, y as u32, frame);
        }
    }
    out
}

/// Append a caption banner strip at the bottom of the image using a built-in
/// 5×7 bitmap font (2× scale) so it works identically in headless tests and
/// live windows without external font files.
pub(super) fn add_caption_banner(
    img: &RgbaImage,
    text: &str,
    bg: [u8; 4],
    fg: [u8; 4],
) -> RgbaImage {
    let banner_h = 32usize;
    let nw = img.width.max(1);
    let nh = img.height + banner_h;
    let mut out = RgbaImage::new(nw, nh);
    // Copy original image
    for y in 0..img.height {
        for x in 0..img.width {
            out.put(x as u32, y as u32, img.get(x as u32, y as u32));
        }
    }
    // Fill banner background + 1px divider
    let divider = [
        bg[0].saturating_sub(40),
        bg[1].saturating_sub(40),
        bg[2].saturating_sub(40),
        255,
    ];
    for x in 0..nw {
        out.put(x as u32, img.height as u32, divider);
    }
    for y in (img.height + 1)..nh {
        for x in 0..nw {
            out.put(x as u32, y as u32, bg);
        }
    }
    // Draw centered text at 2x scale (each glyph 5x7 -> 10x14, advance 12px)
    let scale = 2usize;
    let char_adv = 6 * scale;
    let chars: Vec<char> = text.chars().collect();
    let total_w = chars.len() * char_adv;
    let start_x = if total_w < nw { (nw - total_w) / 2 } else { 6 };
    let start_y = img.height + (banner_h.saturating_sub(7 * scale)) / 2;
    for (idx, ch) in chars.into_iter().enumerate() {
        let gx = start_x + idx * char_adv;
        if gx + 5 * scale > nw {
            break;
        }
        let glyph = glyph_5x7(ch);
        for (row, &bits) in glyph.iter().enumerate() {
            for col in 0..5usize {
                if (bits & (1 << (4 - col))) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = gx + col * scale + sx;
                            let py = start_y + row * scale + sy;
                            if px < nw && py < nh {
                                out.put(px as u32, py as u32, fg);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// Compact 5×7 monochrome bitmap font for caption banners.
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        ' ' => [0x00; 7],
        _ => [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F],
    }
}

// --- Tab / Status / Clipboard Pure Helpers --------------------------------

/// Truncate a tab title by Unicode scalar count (not UTF-8 byte length) so
/// CJK filenames are never miscounted or split mid-character.
pub(super) fn truncate_tab_name(name: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = name.chars().count();
    if count <= max_chars {
        return name.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = name.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Format the preview bottom status bar with `1/N` tab counter, dimensions,
/// zoom percentage, optional selection `W×H`, and optional transient status
/// text (no hardcoded object count).
pub(super) fn format_status_bar(
    tab_idx: usize,
    tab_count: usize,
    img_w: i32,
    img_h: i32,
    zoom_label: &str,
    sel_size: Option<(i32, i32)>,
    status_message: Option<&str>,
) -> String {
    let tab_part = if tab_count > 0 {
        format!("{}/{}", (tab_idx + 1).min(tab_count), tab_count)
    } else {
        "0/0".to_string()
    };
    let sel_part = match sel_size {
        Some((sw, sh)) if sw > 0 && sh > 0 => format!("  |  Sel: {sw}×{sh}"),
        _ => String::new(),
    };
    let msg_part = match status_message {
        Some(msg) if !msg.is_empty() => format!("  |  {msg}"),
        _ => String::new(),
    };
    format!(
        "  [{tab_part}]  |  {img_w}×{img_h}  |  {zoom_label}{sel_part}{msg_part}  |  Ctrl+Z/Y  D  Ctrl+S  Esc"
    )
}

/// Decode a `CF_DIB` or `CF_DIBV5` buffer (`BI_RGB` or `BI_BITFIELDS`, 24/32bpp,
/// bottom-up or top-down) into an `RgbaImage`.
pub(super) fn decode_dib(bytes: &[u8]) -> Option<RgbaImage> {
    if bytes.len() < 40 {
        return None;
    }
    let rd_u32 = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    let rd_i32 = |o: usize| i32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    let rd_u16 = |o: usize| u16::from_le_bytes(bytes[o..o + 2].try_into().unwrap());

    let header = rd_u32(0) as usize;
    if header < 40 || header > bytes.len() {
        return None;
    }
    let bw = rd_i32(4);
    let bh = rd_i32(8);
    let bpp = rd_u16(14);
    let comp = rd_u32(16);
    // Accept BI_RGB (0) and BI_BITFIELDS (3) for 24/32bpp.
    if bw <= 0 || bh == 0 || !(comp == 0 || comp == 3) || !(bpp == 24 || bpp == 32) {
        return None;
    }
    // For BITMAPINFOHEADER (40 bytes) with BI_BITFIELDS (3), 3 DWORD colour masks
    // immediately follow the 40-byte header. BITMAPV4/V5 (>= 108 bytes) embed
    // those masks inside the header itself.
    let pixel_offset = if header == 40 && comp == 3 {
        header + 12
    } else {
        header
    };
    let w = bw as usize;
    let h = bh.unsigned_abs() as usize;
    let top_down = bh < 0;
    let bytes_per_px = (bpp / 8) as usize;
    let src_stride = ((w * bytes_per_px) + 3) & !3;
    if bytes.len() < pixel_offset.checked_add(src_stride.checked_mul(h)?)? {
        return None;
    }
    let mut img = RgbaImage::new(w, h);
    for y in 0..h {
        let sy = if top_down { y } else { h - 1 - y };
        let row_base = pixel_offset + sy * src_stride;
        for x in 0..w {
            let o = row_base + x * bytes_per_px;
            let b = bytes[o];
            let g = bytes[o + 1];
            let r = bytes[o + 2];
            img.put(x as u32, y as u32, [r, g, b, 255]);
        }
    }
    Some(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_img(w: usize, h: usize) -> RgbaImage {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put(
                    x as u32,
                    y as u32,
                    [
                        ((x * 19 + y * 11) % 256) as u8,
                        ((x * 7 + y * 23) % 256) as u8,
                        ((x * 31 + y * 5) % 256) as u8,
                        255,
                    ],
                );
            }
        }
        img
    }

    #[test]
    fn blur_box_edge_cases_and_mask_preservation() {
        let mut img = sample_img(10, 8);
        // Place a high-contrast impulse at (4, 3) so box blur clearly changes it.
        img.put(4, 3, [255, 0, 255, 255]);
        // radius 0 returns identical copy
        assert_eq!(blur_box(&img, 0, |_, _| true).data, img.data);

        // radius 1, 3, and large radius (> dims)
        for radius in [1usize, 3, 20] {
            let out = blur_box(&img, radius, |x, y| {
                (2..=7).contains(&x) && (2..=5).contains(&y)
            });
            // Unmasked border pixels are untouched
            assert_eq!(out.get(0, 0), img.get(0, 0));
            assert_eq!(out.get(9, 7), img.get(9, 7));
            // Masked impulse is smoothed toward its neighborhood
            assert_ne!(out.get(4, 3), img.get(4, 3));
        }

        // 1x1 image
        let tiny = sample_img(1, 1);
        assert_eq!(blur_box(&tiny, 5, |_, _| true).data, tiny.data);
    }

    #[test]
    fn add_drop_shadow_skips_interior_and_preserves_visible_shadow() {
        let img = sample_img(24, 18);
        let bg = [240, 240, 240, 255];
        let s = 8usize;
        let out = add_drop_shadow(&img, s, bg);
        let pad = 4usize;
        assert_eq!(out.width, img.width + pad + s + pad);
        assert_eq!(out.height, img.height + pad + s + pad);

        // Original image interior is intact at (pad, pad)
        for y in 0..img.height {
            for x in 0..img.width {
                assert_eq!(
                    out.get((x + pad) as u32, (y + pad) as u32),
                    img.get(x as u32, y as u32)
                );
            }
        }

        // Visible drop shadow on the right and bottom margins is darker than bg
        let right_shadow = out.get((pad + img.width + 2) as u32, (pad + img.height / 2) as u32);
        assert!(
            right_shadow[0] < bg[0],
            "right shadow must darken bg, got {right_shadow:?}"
        );
        let bottom_shadow = out.get((pad + img.width / 2) as u32, (pad + img.height + 2) as u32);
        assert!(
            bottom_shadow[0] < bg[0],
            "bottom shadow must darken bg, got {bottom_shadow:?}"
        );
        // Far top-left corner (0, 0) is outside shadow offset, stays close to or equal to bg
        let tl = out.get(0, 0);
        assert!(tl[0] > right_shadow[0]);
    }
}
