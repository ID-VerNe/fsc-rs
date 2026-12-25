//! Checked rectangle clamping and bounded slice-based row copies for 24-bpp
//! top-down DIB buffers.

/// An inclusive rectangle `(l, t, r, b)` guaranteed to lie within
/// `[0, desktop_width - 1]` x `[0, desktop_height - 1]` with `l <= r` and `t <= b`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClampedRect {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl ClampedRect {
    pub fn width(self) -> i32 {
        self.r - self.l + 1
    }

    pub fn height(self) -> i32 {
        self.b - self.t + 1
    }

    pub fn as_ltrb(self) -> (i32, i32, i32, i32) {
        (self.l, self.t, self.r, self.b)
    }
}

/// Clamp an inclusive `(l, t, r, b)` rectangle against desktop dimensions
/// `(width, height)`.
///
/// Returns `None` when the desktop dimensions are non-positive, the input
/// rectangle is inverted (`r < l` or `b < t`), or the rectangle does not
/// intersect `[0, width - 1]` x `[0, height - 1]`.
pub fn clamp_inclusive_rect(
    l: i32,
    t: i32,
    r: i32,
    b: i32,
    width: i32,
    height: i32,
) -> Option<ClampedRect> {
    if width <= 0 || height <= 0 || r < l || b < t {
        return None;
    }
    let max_x = width - 1;
    let max_y = height - 1;
    if r < 0 || b < 0 || l > max_x || t > max_y {
        return None;
    }
    let cl = l.max(0);
    let ct = t.max(0);
    let cr = r.min(max_x);
    let cb = b.min(max_y);
    if cr < cl || cb < ct {
        return None;
    }
    Some(ClampedRect {
        l: cl,
        t: ct,
        r: cr,
        b: cb,
    })
}

/// Compute the total byte length of a top-down DIB buffer with `stride` bytes
/// per row and `height` rows, returning `None` on non-positive height or
/// arithmetic overflow.
pub fn dib_byte_len(stride: usize, height: i32) -> Option<usize> {
    if height <= 0 {
        return None;
    }
    stride.checked_mul(height as usize)
}

/// Clamp an inclusive `(l, t, r, b)` rectangle to `(desktop_width, desktop_height)`
/// and copy the 24-bpp BGR pixels out of `src` into a tightly packed top-down
/// `Vec<u8>` (`clamped.width() * clamped.height() * 3` bytes).
///
/// Returns `None` if the clamped intersection is empty, arithmetic overflows,
/// or `src` is too small for the requested slice.
#[allow(clippy::too_many_arguments)]
pub fn crop_dib_rect_24(
    src: &[u8],
    src_stride: usize,
    desktop_width: i32,
    desktop_height: i32,
    l: i32,
    t: i32,
    r: i32,
    b: i32,
) -> Option<(ClampedRect, Vec<u8>)> {
    let rect = clamp_inclusive_rect(l, t, r, b, desktop_width, desktop_height)?;
    let expected_len = dib_byte_len(src_stride, desktop_height)?;
    if src.len() < expected_len {
        return None;
    }

    let w = rect.width() as usize;
    let h = rect.height() as usize;
    let x_bytes = (rect.l as usize).checked_mul(3)?;
    let row_bytes = w.checked_mul(3)?;
    if x_bytes.checked_add(row_bytes)? > src_stride {
        return None;
    }
    let total_bytes = h.checked_mul(row_bytes)?;

    let mut pixels = vec![0u8; total_bytes];
    for row in 0..h {
        let src_y = (rect.t as usize).checked_add(row)?;
        let src_start = src_y.checked_mul(src_stride)?.checked_add(x_bytes)?;
        let src_end = src_start.checked_add(row_bytes)?;
        let src_row = src.get(src_start..src_end)?;
        let dst_start = row * row_bytes;
        pixels[dst_start..dst_start + row_bytes].copy_from_slice(src_row);
    }
    Some((rect, pixels))
}

/// Clamp an inclusive `(l, t, r, b)` rectangle to `(desktop_width, desktop_height)`
/// and copy 24-bpp rows from `src` (master DIB) into `dst` (work DIB) at the
/// same coordinates.
///
/// Returns `Some(clamped)` on success, or `None` if the intersection is empty,
/// arithmetic overflows, or either buffer is too small.
#[allow(clippy::too_many_arguments)]
pub fn restore_dib_rect_24(
    src: &[u8],
    src_stride: usize,
    dst: &mut [u8],
    dst_stride: usize,
    desktop_width: i32,
    desktop_height: i32,
    l: i32,
    t: i32,
    r: i32,
    b: i32,
) -> Option<ClampedRect> {
    let rect = clamp_inclusive_rect(l, t, r, b, desktop_width, desktop_height)?;
    let expected_src = dib_byte_len(src_stride, desktop_height)?;
    let expected_dst = dib_byte_len(dst_stride, desktop_height)?;
    if src.len() < expected_src || dst.len() < expected_dst {
        return None;
    }

    let w = rect.width() as usize;
    let h = rect.height() as usize;
    let x_bytes = (rect.l as usize).checked_mul(3)?;
    let row_bytes = w.checked_mul(3)?;
    let row_end = x_bytes.checked_add(row_bytes)?;
    if row_end > src_stride || row_end > dst_stride {
        return None;
    }

    for row in 0..h {
        let y = (rect.t as usize).checked_add(row)?;
        let src_start = y.checked_mul(src_stride)?.checked_add(x_bytes)?;
        let src_end = src_start.checked_add(row_bytes)?;
        let dst_start = y.checked_mul(dst_stride)?.checked_add(x_bytes)?;
        let dst_end = dst_start.checked_add(row_bytes)?;
        let src_row = src.get(src_start..src_end)?;
        let dst_row = dst.get_mut(dst_start..dst_end)?;
        dst_row.copy_from_slice(src_row);
    }
    Some(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stride_24(width: i32) -> usize {
        (width as usize * 3 + 3) & !3
    }

    fn make_pattern_dib(width: i32, height: i32) -> (Vec<u8>, usize) {
        let stride = stride_24(width);
        let mut buf = vec![0u8; stride * height as usize];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let i = y * stride + x * 3;
                buf[i] = (x & 0xFF) as u8;
                buf[i + 1] = (y & 0xFF) as u8;
                buf[i + 2] = ((x + y) & 0xFF) as u8;
            }
        }
        (buf, stride)
    }

    #[test]
    fn clamp_negative_offsets() {
        let rect = clamp_inclusive_rect(-8, -8, 108, 108, 100, 100).expect("must intersect");
        assert_eq!(
            rect,
            ClampedRect {
                l: 0,
                t: 0,
                r: 99,
                b: 99
            }
        );
        assert_eq!((rect.width(), rect.height()), (100, 100));

        let partial = clamp_inclusive_rect(-8, -8, 108, 108, 200, 150).expect("must intersect");
        assert_eq!(
            partial,
            ClampedRect {
                l: 0,
                t: 0,
                r: 108,
                b: 108
            }
        );
        assert_eq!((partial.width(), partial.height()), (109, 109));
    }

    #[test]
    fn clamp_right_and_bottom_overflow() {
        let rect = clamp_inclusive_rect(50, 50, 120, 120, 100, 80).expect("must intersect");
        assert_eq!(
            rect,
            ClampedRect {
                l: 50,
                t: 50,
                r: 99,
                b: 79
            }
        );
        assert_eq!((rect.width(), rect.height()), (50, 30));
    }

    #[test]
    fn clamp_fully_offscreen_returns_none() {
        // Completely to the left
        assert_eq!(clamp_inclusive_rect(-50, 10, -1, 40, 100, 100), None);
        // Completely above
        assert_eq!(clamp_inclusive_rect(10, -50, 40, -1, 100, 100), None);
        // Completely to the right
        assert_eq!(clamp_inclusive_rect(100, 10, 150, 40, 100, 100), None);
        // Completely below
        assert_eq!(clamp_inclusive_rect(10, 100, 40, 150, 100, 100), None);
        // Inverted rect
        assert_eq!(clamp_inclusive_rect(20, 10, 10, 20, 100, 100), None);
        // Zero/negative desktop
        assert_eq!(clamp_inclusive_rect(0, 0, 10, 10, 0, 100), None);
        assert_eq!(clamp_inclusive_rect(0, 0, 10, 10, 100, -1), None);
    }

    #[test]
    fn clamp_edge_label_rects() {
        let width = 100;
        let height = 80;
        let tw = 40;
        let th = 16;

        // Top-left edge: lx = 0, ly = 0 with +-2 padding -> (-2, -2, 42, 18)
        let top_left =
            clamp_inclusive_rect(-2, -2, tw + 2, th + 2, width, height).expect("must intersect");
        assert_eq!(top_left.as_ltrb(), (0, 0, 42, 18));

        // Bottom edge: ly = height - th - 1 with +-2 padding -> y spans [61, 81]
        let lx = 20;
        let ly = height - th - 1;
        let bottom_edge =
            clamp_inclusive_rect(lx - 2, ly - 2, lx + tw + 2, ly + th + 2, width, height)
                .expect("must intersect");
        assert_eq!(bottom_edge.as_ltrb(), (18, 61, 62, 79));
    }

    #[test]
    fn dib_byte_len_checks_bounds_and_overflow() {
        assert_eq!(dib_byte_len(12, 0), None);
        assert_eq!(dib_byte_len(12, -5), None);
        assert_eq!(dib_byte_len(usize::MAX, 2), None);
        assert_eq!(dib_byte_len(16, 10), Some(160));
    }

    #[test]
    fn crop_clamps_negative_and_overflow_and_preserves_pixels() {
        // Width 11 -> 33 bytes/row -> 36-byte 4-byte-aligned stride.
        let (dib, stride) = make_pattern_dib(11, 9);
        assert_eq!(stride, 36);

        // Negative top-left offset: (-8, -8, 2, 1) -> clamped to (0, 0, 2, 1) (3x2)
        let (rect, pixels) = crop_dib_rect_24(&dib, stride, 11, 9, -8, -8, 2, 1).unwrap();
        assert_eq!(rect.as_ltrb(), (0, 0, 2, 1));
        assert_eq!(pixels.len(), 3 * 2 * 3);
        // Pixel (0, 0) -> [0, 0, 0], pixel (2, 1) -> [2, 1, 3]
        assert_eq!(&pixels[0..3], &[0, 0, 0]);
        assert_eq!(&pixels[(3 + 2) * 3..(3 + 2) * 3 + 3], &[2, 1, 3]);

        // Right/bottom overflow: (9, 7, 20, 20) -> clamped to (9, 7, 10, 8) (2x2)
        let (rect2, pixels2) = crop_dib_rect_24(&dib, stride, 11, 9, 9, 7, 20, 20).unwrap();
        assert_eq!(rect2.as_ltrb(), (9, 7, 10, 8));
        assert_eq!(pixels2.len(), 2 * 2 * 3);
        // Top-left of crop is (9, 7) -> [9, 7, 16]; bottom-right is (10, 8) -> [10, 8, 18]
        assert_eq!(&pixels2[0..3], &[9, 7, 16]);
        assert_eq!(&pixels2[3 * 3..4 * 3], &[10, 8, 18]);

        // Fully off-screen returns None
        assert!(crop_dib_rect_24(&dib, stride, 11, 9, -20, -20, -1, -1).is_none());
        assert!(crop_dib_rect_24(&dib, stride, 11, 9, 11, 0, 20, 5).is_none());

        // Truncated buffer returns None safely
        assert!(crop_dib_rect_24(&dib[..stride], stride, 11, 9, 0, 0, 2, 2).is_none());
    }

    #[test]
    fn restore_clamps_edge_labels_and_only_touches_clamped_area() {
        let width = 20;
        let height = 16;
        let (master, stride) = make_pattern_dib(width, height);
        let mut work = vec![0xEEu8; master.len()];

        // Top-left edge label: lx = 0, ly = 0, tw = 5, th = 3 -> (-2, -2, 7, 5)
        let restored = restore_dib_rect_24(
            &master,
            stride,
            &mut work,
            stride,
            width,
            height,
            -2,
            -2,
            5 + 2,
            3 + 2,
        )
        .expect("top-left restore must succeed");
        assert_eq!(restored.as_ltrb(), (0, 0, 7, 5));

        for y in 0..height as usize {
            for x in 0..width as usize {
                let i = y * stride + x * 3;
                if x <= 7 && y <= 5 {
                    assert_eq!(&work[i..i + 3], &master[i..i + 3]);
                } else {
                    assert_eq!(&work[i..i + 3], &[0xEE, 0xEE, 0xEE]);
                }
            }
        }

        // Bottom-edge label: ly = height - th - 1 = 12, th = 3 -> y spans [10, 17] -> clamped to [10, 15]
        let mut work2 = vec![0xDDu8; master.len()];
        let lx = 10;
        let ly = height - 3 - 1;
        let restored2 = restore_dib_rect_24(
            &master,
            stride,
            &mut work2,
            stride,
            width,
            height,
            lx - 2,
            ly - 2,
            lx + 5 + 2,
            ly + 3 + 2,
        )
        .expect("bottom-edge restore must succeed");
        assert_eq!(restored2.as_ltrb(), (8, 10, 17, 15));

        for y in 0..height as usize {
            for x in 0..width as usize {
                let i = y * stride + x * 3;
                if (8..=17).contains(&x) && (10..=15).contains(&y) {
                    assert_eq!(&work2[i..i + 3], &master[i..i + 3]);
                } else {
                    assert_eq!(&work2[i..i + 3], &[0xDD, 0xDD, 0xDD]);
                }
            }
        }
    }

    #[test]
    fn interior_crop_and_restore_preserve_exact_pixels_and_dimensions() {
        let width = 16;
        let height = 12;
        let (master, stride) = make_pattern_dib(width, height);

        let (rect, pixels) = crop_dib_rect_24(&master, stride, width, height, 3, 2, 8, 6).unwrap();
        assert_eq!(rect.as_ltrb(), (3, 2, 8, 6));
        assert_eq!((rect.width(), rect.height()), (6, 5));
        assert_eq!(pixels.len(), 6 * 5 * 3);
        for row in 0..5usize {
            let expected = &master[(2 + row) * stride + 3 * 3..(2 + row) * stride + 9 * 3];
            assert_eq!(&pixels[row * 18..(row + 1) * 18], expected);
        }

        let mut work = vec![0xAAu8; master.len()];
        let restored = restore_dib_rect_24(
            &master, stride, &mut work, stride, width, height, 4, 3, 9, 7,
        )
        .unwrap();
        assert_eq!(restored.as_ltrb(), (4, 3, 9, 7));
        for y in 0..height as usize {
            for x in 0..width as usize {
                let i = y * stride + x * 3;
                if (4..=9).contains(&x) && (3..=7).contains(&y) {
                    assert_eq!(&work[i..i + 3], &master[i..i + 3]);
                } else {
                    assert_eq!(&work[i..i + 3], &[0xAA, 0xAA, 0xAA]);
                }
            }
        }
    }
}
