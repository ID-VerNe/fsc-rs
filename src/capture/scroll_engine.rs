//! Scrolling capture engine — spec 02 §6-§10.
//!
//! Pure geometry/maths behind the scroll loop, unit-testable without a
//! display: batch sizing (§6.1), the sticky-header margin tables (§9.1,
//! §10.2), the delay table (§7.1), stall accounting (§9.2) and the
//! document-coordinate stitch (§9.1).
//!
//! The delta detector (§8) is *simplified* here: the original runs two
//! scan-line probe families (12 + 10) plus two profile families (5 + 5)
//! with a majority vote. We run a single scan-line family over four
//! horizontal bands and take the best-match offset, majority-voted over
//! the band candidates. The observable behaviour (1 px resolution,
//! noise tolerance, "closest to previous" fallback) is the same shape;
//! the exact probe counts are not. Marked [S] in TASK.md.

/// `DelayBeforeScroll` (Int8 0..12) -> per-iteration wait in ms.
/// Spec 02 §7.1, default 50.
pub fn delay_ms(setting: Option<i8>) -> u32 {
    match setting {
        Some(0) => 25,
        Some(1) => 50,
        Some(2) => 100,
        Some(3) => 150,
        Some(4) => 200,
        Some(5) => 250,
        Some(6) => 300,
        Some(7) => 500,
        Some(8) => 1000,
        Some(9) => 1500,
        Some(10) => 2000,
        Some(11) => 3000,
        Some(12) => 5000,
        _ => 50,
    }
}

/// Batch size for one iteration (spec 02 §6.1, `FUN_006d82bc`).
///
/// The first two *successful* steps are single clicks with mode 0; the
/// batch value `k` is latched at the third successful step from `maxD`
/// as it stands at that moment and never recomputed. `h` is the capture
/// region height; when `h <= 50` or `maxD <= 0` the latch keeps 1.
///
/// Returns `(count, mode, latched)`: mode is 0 for the priming single
/// clicks, 1 for batches. `k_latched` is the caller's running latch.
pub fn click_batch(step_count: u32, k_latched: u32, h: i32, max_d: i32) -> (u32, u32, bool) {
    if step_count < 2 {
        return (1, 0, false); // single click, mode 0
    }
    // Latch happens once, at the third successful step; after that the
    // latched value is used unchanged.
    let k = if k_latched == 0 {
        let mut k = 1;
        if h > 50 && max_d > 0 {
            // k ~= H / (4 * maxD), capped at 15, from the spec's table
            // (thresholds maxD*60 .. maxD*6 descending).
            k = if max_d * 60 < h {
                15
            } else if max_d * 56 < h {
                14
            } else if max_d * 52 < h {
                13
            } else if max_d * 48 < h {
                12
            } else if max_d * 44 < h {
                11
            } else if max_d * 40 < h {
                10
            } else if max_d * 36 < h {
                9
            } else if max_d * 32 < h {
                8
            } else if max_d * 28 < h {
                7
            } else if max_d * 24 < h {
                6
            } else if max_d * 20 < h {
                5
            } else if max_d * 16 < h {
                4
            } else if max_d * 12 < h {
                3
            } else if max_d * 6 < h {
                2
            } else {
                1
            };
        }
        k as u32
    } else {
        k_latched
    };
    (k, 1, true)
}

/// Sticky-header margin and copy-height bonus by region height (spec 02
/// §9.1). Returns (src_y margin, bonus added to 2*maxD).
pub fn margin_and_bonus(h: i32) -> (i32, i32) {
    if h < 150 {
        (30, 20)
    } else if h < 300 {
        (50, 30)
    } else if h < 500 {
        (150, 50)
    } else if h < 600 {
        (250, 50)
    } else if h < 700 {
        (300, 50)
    } else if h < 800 {
        (350, 50)
    } else if h < 1000 {
        (400, 50)
    } else if h < 1200 {
        (450, 50)
    } else if h < 1400 {
        (500, 50)
    } else {
        (600, 50)
    }
}

/// Tail-patch margin for the ESC/SPACE stop path (spec 02 §10.2).
/// The <150 tier folds into the <300 one (50).
pub fn margin2(h: i32) -> i32 {
    if h < 300 {
        50
    } else if h < 500 {
        150
    } else if h < 600 {
        250
    } else if h < 700 {
        300
    } else if h < 800 {
        350
    } else if h < 1000 {
        400
    } else if h < 1200 {
        450
    } else if h < 1400 {
        500
    } else {
        600
    }
}

/// The 3x3 pointer-clip rect around the arrow click point (spec 02
/// §5.3: `Rect(x-1, y-1, x+1, y+1)`).
pub fn clip_rect(x: i32, y: i32) -> (i32, i32, i32, i32) {
    (x - 1, y - 1, x + 1, y + 1)
}

/// Clamp the arrow point into the desktop (spec 02 §5.3: the second
/// click is clamped to `[left+1, right-1] x [top+1, bottom-1]`).
pub fn clamp_arrow(x: i32, y: i32, d: (i32, i32, i32, i32)) -> (i32, i32) {
    let (l, t, r, b) = d;
    (x.clamp(l + 1, r - 1), y.clamp(t + 1, b - 1))
}

/// Second stall rule (spec 02 §9.2): even when the page still moves by
/// 1 px (rubber-banding), the content is over once
/// `stepCnt > 3 && delta <= dpi(1) && maxD > dpi(2)`. DPI(1)/DPI(2) are
/// PPI-scaled thresholds; at 96 DPI they are 1 and 2.
pub fn micro_stall(step_cnt: u32, delta: i32, max_d: i32, dpi_one: i32, dpi_two: i32) -> bool {
    step_cnt > 3 && delta <= dpi_one && max_d > dpi_two
}

/// One stitched frame in the accumulator's document coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StitchBlock {
    /// Destination row in the accumulator (`d8 + margin`).
    pub dest_y: i32,
    /// Source row in the grabbed frame (`margin`).
    pub src_y: i32,
    /// Rows to copy (`2*maxD + bonus`, clipped by GDI at the frame's
    /// bottom; the accumulator side is clipped by us).
    pub height: i32,
}

/// The per-iteration block for the normal stitch path (spec 02 §9.1).
/// Returns None when there is nothing to copy (degenerate).
pub fn stitch_block(h: i32, d8: i32, max_d: i32) -> Option<StitchBlock> {
    let (margin, bonus) = margin_and_bonus(h);
    let copy_h = 2 * max_d + bonus;
    if copy_h <= 0 {
        return None;
    }
    Some(StitchBlock {
        dest_y: d8 + margin,
        src_y: margin,
        height: copy_h,
    })
}

/// The tail patch for the ESC/SPACE stop path (spec 02 §10.2): copy the
/// whole remaining region below the sticky header from the last frame.
pub fn tail_block(frame_h: i32, d8: i32, h: i32) -> Option<StitchBlock> {
    let m2 = margin2(h);
    let copy_h = frame_h - m2;
    if copy_h <= 0 {
        return None;
    }
    Some(StitchBlock {
        dest_y: d8 + m2,
        src_y: m2,
        height: copy_h,
    })
}

/// Hard height limit for scrolling capture (32,768 px) to prevent OOM.
pub const MAX_ACC_HEIGHT: i32 = 32_768;
/// Hard pixel-data memory budget for scrolling capture (256 MiB).
pub const MAX_ACC_BYTES: usize = 256 * 1024 * 1024;
/// Rows per chunk in `ChunkedAccumulator`, avoiding repeated full-buffer
/// reallocations and copies as the stitched document grows.
pub const ACC_CHUNK_ROWS: usize = 512;

/// Chunked 24-bit BGR scroll accumulator backed by `Vec<Vec<u8>>`.
///
/// Grows by appending fixed-size row chunks instead of reallocating and copying
/// one giant contiguous buffer on every scroll step, and enforces both height
/// and byte caps so long captures stop gracefully instead of OOMing.
pub struct ChunkedAccumulator {
    width: i32,
    stride: usize,
    height: i32,
    max_height: i32,
    chunks: Vec<Vec<u8>>,
}

impl ChunkedAccumulator {
    pub fn new(width: i32, stride: usize, initial_h: i32) -> Self {
        Self::with_limits(width, stride, initial_h, MAX_ACC_HEIGHT, MAX_ACC_BYTES)
    }

    pub fn with_limits(
        width: i32,
        stride: usize,
        initial_h: i32,
        max_height: i32,
        max_bytes: usize,
    ) -> Self {
        let row_bytes = stride.max(1);
        let max_by_mem = (max_bytes / row_bytes).min(i32::MAX as usize) as i32;
        let effective_max = max_height.min(max_by_mem).max(initial_h.max(1));
        let init_h = initial_h.clamp(1, effective_max);
        let mut acc = Self {
            width,
            stride,
            height: 0,
            max_height: effective_max,
            chunks: Vec::new(),
        };
        acc.ensure_rows(init_h);
        acc
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    #[allow(dead_code)]
    pub fn max_height(&self) -> i32 {
        self.max_height
    }

    pub fn is_at_cap(&self) -> bool {
        self.height >= self.max_height
    }

    #[allow(dead_code)]
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    fn ensure_rows(&mut self, new_h: i32) {
        let clamped = new_h.min(self.max_height);
        if clamped <= self.height {
            return;
        }
        let needed_chunks = (clamped as usize).div_ceil(ACC_CHUNK_ROWS);
        while self.chunks.len() < needed_chunks {
            self.chunks.push(vec![0u8; ACC_CHUNK_ROWS * self.stride]);
        }
        self.height = clamped;
    }

    /// Grow the accumulator by `delta` rows, clamping to `max_height`.
    /// Returns `true` when the cap has been reached (caller should stop gracefully).
    pub fn grow_by(&mut self, delta: i32) -> bool {
        if delta > 0 {
            let target = self.height.saturating_add(delta);
            self.ensure_rows(target);
        }
        self.is_at_cap()
    }

    /// Copy the initial frame into rows `0..h`.
    pub fn write_initial_frame(&mut self, frame: &[u8], frame_stride: usize, h: i32) {
        let copy_rows = h.min(self.height).max(0) as usize;
        let row_bytes = (self.width.max(0) as usize * 3)
            .min(self.stride)
            .min(frame_stride);
        for y in 0..copy_rows {
            let src = &frame[y * frame_stride..y * frame_stride + row_bytes];
            let dst = self.row_mut(y);
            dst[..row_bytes].copy_from_slice(src);
        }
    }

    /// Copy one `StitchBlock` from a 24-bit frame into the chunked accumulator,
    /// clipping safely at both frame and accumulator bounds.
    pub fn copy_block(
        &mut self,
        frame: &[u8],
        frame_stride: usize,
        frame_h: i32,
        blk: StitchBlock,
    ) {
        let row_bytes = (self.width.max(0) as usize * 3)
            .min(self.stride)
            .min(frame_stride);
        let mut rows = 0i32;
        while rows < blk.height {
            let sy = blk.src_y + rows;
            let dy = blk.dest_y + rows;
            if sy >= 0 && sy < frame_h && dy >= 0 && dy < self.height {
                let s_off = sy as usize * frame_stride;
                if s_off + row_bytes <= frame.len() {
                    let src = &frame[s_off..s_off + row_bytes];
                    let dst = self.row_mut(dy as usize);
                    dst[..row_bytes].copy_from_slice(src);
                }
            }
            rows += 1;
        }
    }

    fn row_mut(&mut self, y: usize) -> &mut [u8] {
        let chunk_idx = y / ACC_CHUNK_ROWS;
        let local_y = y % ACC_CHUNK_ROWS;
        let off = local_y * self.stride;
        &mut self.chunks[chunk_idx][off..off + self.stride]
    }

    /// Pack all accumulated rows into a contiguous `width * height * 3` BGR buffer.
    pub fn into_packed_bgr(self) -> Vec<u8> {
        let row_bytes = self.width.max(0) as usize * 3;
        let total_rows = self.height.max(0) as usize;
        let mut pixels = vec![0u8; row_bytes * total_rows];
        for row in 0..total_rows {
            let chunk_idx = row / ACC_CHUNK_ROWS;
            let local_y = row % ACC_CHUNK_ROWS;
            let src_off = local_y * self.stride;
            let dst_off = row * row_bytes;
            pixels[dst_off..dst_off + row_bytes]
                .copy_from_slice(&self.chunks[chunk_idx][src_off..src_off + row_bytes]);
        }
        pixels
    }
}

/// Copy one stitch block out of a 24-bit frame into the accumulator,
/// clipping at both ends (the GDI side clips at the source bottom; we
/// clip at the accumulator bottom, which never grows past `d8 + delta`
/// rows beyond its start during a run).
///
/// # Safety
/// `frame` must be `frame_h` rows of `frame_stride` bytes (24-bit);
/// `acc` must have `acc_stride` bytes per row and at least `acc_rows`
/// rows allocated. Each row copy is `acc_stride` bytes.
#[cfg(test)]
pub unsafe fn copy_block(
    frame: *const u8,
    frame_stride: usize,
    frame_h: i32,
    acc: *mut u8,
    acc_stride: usize,
    acc_rows: i32,
    blk: StitchBlock,
) {
    let mut rows = 0i32;
    while rows < blk.height {
        let sy = blk.src_y + rows;
        let dy = blk.dest_y + rows;
        if sy >= 0 && sy < frame_h && dy >= 0 && dy < acc_rows {
            std::ptr::copy_nonoverlapping(
                frame.add(sy as usize * frame_stride),
                acc.add(dy as usize * acc_stride),
                acc_stride,
            );
        }
        rows += 1;
    }
}

// --- delta detection (spec 02 §8, simplified [S]) ------------------------

/// A 24-bit frame: `w x h` pixels, `stride` bytes per row, BGR order.
pub struct Frame<'a> {
    pub bits: &'a [u8],
    pub w: i32,
    pub h: i32,
    pub stride: usize,
}

impl<'a> Frame<'a> {
    pub fn px(&self, x: i32, y: i32) -> (u8, u8, u8) {
        let i = y as usize * self.stride + x as usize * 3;
        (self.bits[i], self.bits[i + 1], self.bits[i + 2])
    }
}

/// Fraction of horizontal colour changes along one row, sampled at most
/// every `step` px. The original's "structured line" test
/// (`0x6c861c` vs `_DAT_006c8a68`); the exact threshold constant is not
/// decoded, we use 1/8 as a reasonable structure gate [S].
fn structure_fraction(f: &Frame, y: i32, step: i32) -> f32 {
    let mut changes = 0u32;
    let mut samples = 0u32;
    let mut prev = f.px(0, y);
    let mut x = step;
    while x < f.w {
        let cur = f.px(x, y);
        if cur != prev {
            changes += 1;
        }
        prev = cur;
        samples += 1;
        x += step;
    }
    if samples == 0 {
        0.0
    } else {
        changes as f32 / samples as f32
    }
}

/// Precompute lightweight per-row RGB sums across the coarse x samples
/// (`0, 4, 8, ...`). Because each differing pixel can change a row's channel
/// sum by at most `3 * 255 = 765`, `|prev_sum[y+d] - cur_sum[y]|` provides an
/// exact, zero-false-negative lower bound on row pixel mismatches.
fn compute_row_sums(f: &Frame) -> Vec<u32> {
    let h = f.h.max(0) as usize;
    let w = f.w.max(0) as usize;
    let mut sums = Vec::with_capacity(h);
    for y in 0..h {
        let row_base = y * f.stride;
        let mut sum = 0u32;
        let mut x = 0usize;
        while x < w {
            let i = row_base + x * 3;
            sum += f.bits[i] as u32 + f.bits[i + 1] as u32 + f.bits[i + 2] as u32;
            x += 4;
        }
        sums.push(sum);
    }
    sums
}

/// Best vertical offset `d` (content moved up by `d` px) such that the
/// current frame's rows `[y0, y1)` match the previous frame's rows
/// `[y0 + d, y1 + d)`. Searches `d` in `1..=max_search`, sampling every
/// `row_step` rows within the band. Returns -1 when nothing matches.
///
/// Uses zero per-band heap allocations, row-feature lower-bound pre-filtering,
/// adaptive early-exit pruning against `best_mismatches`, and immediate exit
/// upon finding a 0-mismatch match.
fn match_offset(
    prev: &Frame,
    cur: &Frame,
    prev_sums: &[u32],
    cur_sums: &[u32],
    (y0, y1): (i32, i32),
    max_search: i32,
    row_step: i32,
) -> i32 {
    if y1 <= y0 || max_search <= 0 {
        return -1;
    }
    let step = row_step.max(1);
    let row_count = ((y1 - y0 - 1) / step + 1) as usize;
    if row_count == 0 {
        return -1;
    }
    // Mismatch budget: a band of `row_count` rows tolerates up to 20%
    // differing samples (antialiasing, caret blink) [S].
    let budget = ((row_count / 5).max(1)) as i32;
    let max_d = max_search.min(prev.h - 1 - (y0 + (row_count as i32 - 1) * step));
    if max_d < 1 {
        return -1;
    }
    let mut best = -1i32;
    let mut best_mismatches = i32::MAX;
    let w = cur.w.max(0) as usize;

    for d in 1..=max_d {
        // Only offsets strictly better than `best_mismatches` and within `budget`
        // can beat the current best.
        let limit = if best_mismatches <= budget {
            best_mismatches - 1
        } else {
            budget
        };
        if limit < 0 {
            break;
        }

        // Row-feature pre-filter: each differing pixel shifts the RGB sum by at
        // most 765, so ceil(|diff| / 765) is a guaranteed lower bound on pixel
        // mismatches for that row.
        let mut lb_mismatches = 0i32;
        let mut y = y0;
        let mut pruned = false;
        while y < y1 {
            let py = (y + d) as usize;
            let diff = prev_sums[py].abs_diff(cur_sums[y as usize]);
            if diff > 0 {
                lb_mismatches += diff.div_ceil(765) as i32;
                if lb_mismatches > limit {
                    pruned = true;
                    break;
                }
            }
            y += step;
        }
        if pruned {
            continue;
        }

        // Exact coarse-x pixel verification with adaptive early-exit.
        let mut mismatches = 0i32;
        let mut y = y0;
        while y < y1 {
            let py = (y + d) as usize;
            let p_row = py * prev.stride;
            let c_row = (y as usize) * cur.stride;
            let mut x = 0usize;
            while x < w {
                let pi = p_row + x * 3;
                let ci = c_row + x * 3;
                if prev.bits[pi] != cur.bits[ci]
                    || prev.bits[pi + 1] != cur.bits[ci + 1]
                    || prev.bits[pi + 2] != cur.bits[ci + 2]
                {
                    mismatches += 1;
                    if mismatches > limit {
                        break;
                    }
                }
                x += 4;
            }
            if mismatches > limit {
                break;
            }
            y += step;
        }
        if mismatches <= limit {
            best_mismatches = mismatches;
            best = d;
            if best_mismatches == 0 {
                // Strict `<` tie-breaking means the first 0-mismatch offset
                // always wins; no need to scan further.
                break;
            }
        }
    }
    if best_mismatches <= budget {
        best
    } else {
        -1
    }
}

/// Detect the vertical scroll delta between two frames (spec 02 §8).
///
/// Returns the content's upward movement in px (>= 0), or 0 when no
/// alignment was found. `max_search` bounds the search (the caller uses
/// the running `maxD` plus a margin, so a big jump is still found).
#[cfg(test)]
pub fn detect_delta(prev: &Frame, cur: &Frame, max_search: i32) -> i32 {
    detect_delta_with_hint(prev, cur, max_search, 0)
}

/// Detect the vertical scroll delta between two frames, propagating
/// `prev_delta` to the vote tie-breaker (spec 02 §8.1 step 5).
#[cfg(test)]
pub fn detect_delta_with_hint(prev: &Frame, cur: &Frame, max_search: i32, prev_delta: i32) -> i32 {
    detect_delta_and_blank(prev, cur, max_search, prev_delta).0
}

/// Detect the vertical scroll delta AND whether `cur` is a blank/unstructured
/// frame in a single pass, avoiding redundant `structure_fraction` scans.
pub fn detect_delta_and_blank(
    prev: &Frame,
    cur: &Frame,
    max_search: i32,
    prev_delta: i32,
) -> (i32, bool) {
    // Four bands down the frame (spec 02 §8.1 family 1: bands 0..3).
    let band_h = cur.h / 4;
    if band_h < 8 {
        return (0, true);
    }
    let mut band_active = [false; 4];
    let mut any_structured = false;
    for (b, active) in band_active.iter_mut().enumerate() {
        let y0 = b as i32 * band_h;
        let y1 = if b == 3 { cur.h } else { y0 + band_h };
        let mid = (y0 + y1) / 2;
        if structure_fraction(cur, mid, 4) >= 0.125 {
            *active = true;
            any_structured = true;
        }
    }
    if !any_structured {
        return (0, true);
    }
    let prev_sums = compute_row_sums(prev);
    let cur_sums = compute_row_sums(cur);
    let mut candidates = [0i32; 4];
    let mut cand_len = 0usize;
    for (b, &active) in band_active.iter().enumerate() {
        if !active {
            continue;
        }
        let y0 = b as i32 * band_h;
        let y1 = if b == 3 { cur.h } else { y0 + band_h };
        let c = match_offset(
            prev,
            cur,
            &prev_sums,
            &cur_sums,
            (y0 + 2, y1 - 2),
            max_search,
            3,
        );
        if c > 0 {
            candidates[cand_len] = c;
            cand_len += 1;
        }
    }
    (resolve_vote(&candidates[..cand_len], prev_delta), false)
}

/// Returns true when the frame has no horizontal texture in any of the
/// four probe bands (e.g. blank or loading page).
#[cfg(test)]
pub fn is_blank_frame(f: &Frame) -> bool {
    let band_h = f.h / 4;
    if band_h < 8 {
        return true;
    }
    for b in 0..4 {
        let y0 = b * band_h;
        let y1 = if b == 3 { f.h } else { y0 + band_h };
        let mid = (y0 + y1) / 2;
        if structure_fraction(f, mid, 4) >= 0.125 {
            return false;
        }
    }
    true
}

/// Stall limit for the current frame (spec 02 §9.2): 5 on normal content,
/// relaxed to 20 on blank/loading pages so transient blank sections do not
/// prematurely terminate scrolling.
#[cfg(test)]
pub fn stall_limit_for_frame(cur: &Frame) -> u32 {
    if is_blank_frame(cur) {
        20
    } else {
        5
    }
}

/// Majority vote over candidates (spec 02 §8.1 step 5): the value with
/// at least 2 votes wins; without a majority, the candidate closest to
/// `prev_delta`; otherwise the largest.
pub fn resolve_vote(candidates: &[i32], prev_delta: i32) -> i32 {
    if candidates.is_empty() {
        return 0;
    }
    // Count votes; ties go to the first value reaching the count.
    let mut best_val = candidates[0];
    let mut best_votes = 0usize;
    for &c in candidates {
        let votes = candidates.iter().filter(|&&x| x == c).count();
        if votes > best_votes {
            best_votes = votes;
            best_val = c;
        }
    }
    if best_votes >= 2 {
        return best_val;
    }
    // No majority: closest to the previous delta. The spec does not say
    // which candidate wins a distance tie; we take the largest, which
    // matches the "else the largest" fallback for prev_delta = 0 and is
    // the conservative choice (a bigger delta means more new content).
    let mut best = candidates[0];
    let mut best_dist = (best - prev_delta).abs();
    for &c in candidates {
        let dist = (c - prev_delta).abs();
        if dist < best_dist || (dist == best_dist && c > best) {
            best_dist = dist;
            best = c;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a frame of `h` rows, each row filled with a distinct
    /// greyscale byte derived from its row index.
    fn striped_frame(w: i32, h: i32) -> Frame<'static> {
        let stride = (w as usize * 3 + 3) & !3;
        let mut bits = vec![0u8; stride * h as usize];
        for y in 0..h {
            for x in 0..w {
                let v = (y as u32 * 7 + x as u32) as u8;
                let i = y as usize * stride + x as usize * 3;
                bits[i] = v;
                bits[i + 1] = v.wrapping_mul(3);
                bits[i + 2] = v.wrapping_mul(5);
            }
        }
        // Leak: the frame outlives the test through a raw slice. Safe
        // for a unit test; the memory is tiny and the process exits.
        let bits: &'static [u8] = Box::leak(bits.into_boxed_slice());
        Frame { bits, w, h, stride }
    }

    #[test]
    fn detect_delta_finds_shift() {
        // prev has rows 0..100; cur is the same content shifted up by
        // 12 px: cur row y == prev row y+12.
        let prev = striped_frame(64, 112);
        let mut cur_bits = vec![0u8; prev.stride * 100];
        for y in 0..100 {
            for x in 0..64 {
                let src = (y + 12) as usize * prev.stride + x as usize * 3;
                let dst = y as usize * prev.stride + x as usize * 3;
                cur_bits[dst] = prev.bits[src];
                cur_bits[dst + 1] = prev.bits[src + 1];
                cur_bits[dst + 2] = prev.bits[src + 2];
            }
        }
        let cur_bits: &'static [u8] = Box::leak(cur_bits.into_boxed_slice());
        let cur = Frame {
            bits: cur_bits,
            w: 64,
            h: 100,
            stride: prev.stride,
        };
        let d = detect_delta(&prev, &cur, 40);
        assert_eq!(d, 12, "expected a 12 px shift");
    }

    #[test]
    fn detect_delta_zero_on_identical_frames() {
        let f = striped_frame(64, 100);
        let d = detect_delta(&f, &f, 40);
        assert_eq!(d, 0);
    }

    #[test]
    fn vote_majority_wins() {
        assert_eq!(resolve_vote(&[5, 5, 7], 0), 5); // majority
                                                    // No majority: closest to the previous delta; ties go to the
                                                    // larger. prev=8 -> |5-8|=3, |7-8|=1, |9-8|=1 -> 7 and 9 tie,
                                                    // 9 wins.
        assert_eq!(resolve_vote(&[5, 7, 9], 8), 9);
        // prev=0 -> |5-0|=5, |7-0|=7, |9-0|=9 -> 5 is closest.
        assert_eq!(resolve_vote(&[5, 7, 9], 0), 5);
        assert_eq!(resolve_vote(&[], 0), 0);
    }

    #[test]
    fn delay_table() {
        assert_eq!(delay_ms(None), 50);
        assert_eq!(delay_ms(Some(0)), 25);
        assert_eq!(delay_ms(Some(1)), 50);
        assert_eq!(delay_ms(Some(7)), 500);
        assert_eq!(delay_ms(Some(12)), 5000);
        assert_eq!(delay_ms(Some(13)), 50); // out of range -> default
    }

    #[test]
    fn first_two_steps_are_single_clicks() {
        assert_eq!(click_batch(0, 0, 800, 40), (1, 0, false));
        assert_eq!(click_batch(1, 0, 800, 40), (1, 0, false));
    }

    #[test]
    fn batch_latches_on_third_step() {
        // H=800, maxD=40: 40*60=2400 no, ..., 40*20=800 no (not <),
        // 40*16=640 < 800 -> k=4.
        let (k, mode, latched) = click_batch(2, 0, 800, 40);
        assert_eq!(k, 4);
        assert_eq!(mode, 1);
        assert!(latched);
    }

    #[test]
    fn batch_common_case_is_15() {
        // Tall region, small first delta: H=1000, maxD=10 -> 10*60=600
        // < 1000 -> 15.
        let (k, _, _) = click_batch(2, 0, 1000, 10);
        assert_eq!(k, 15);
    }

    #[test]
    fn batch_keeps_one_for_tiny_regions() {
        let (k, _, latched) = click_batch(2, 0, 50, 10);
        assert_eq!(k, 1);
        assert!(latched);
        let (k, _, _) = click_batch(2, 0, 800, 0);
        assert_eq!(k, 1);
    }

    #[test]
    fn latched_batch_is_frozen() {
        // Once latched (k_latched != 0), later calls reuse it even if
        // maxD grows: spec 02 §17.6 "the batch value is frozen".
        let (k, _, _) = click_batch(5, 4, 800, 200);
        assert_eq!(k, 4);
    }

    #[test]
    fn margin_table_matches_spec() {
        assert_eq!(margin_and_bonus(100), (30, 20));
        assert_eq!(margin_and_bonus(149), (30, 20));
        assert_eq!(margin_and_bonus(150), (50, 30));
        assert_eq!(margin_and_bonus(299), (50, 30));
        assert_eq!(margin_and_bonus(300), (150, 50));
        assert_eq!(margin_and_bonus(499), (150, 50));
        assert_eq!(margin_and_bonus(500), (250, 50));
        assert_eq!(margin_and_bonus(599), (250, 50));
        assert_eq!(margin_and_bonus(600), (300, 50));
        assert_eq!(margin_and_bonus(699), (300, 50));
        assert_eq!(margin_and_bonus(700), (350, 50));
        assert_eq!(margin_and_bonus(799), (350, 50));
        assert_eq!(margin_and_bonus(800), (400, 50));
        assert_eq!(margin_and_bonus(999), (400, 50));
        assert_eq!(margin_and_bonus(1000), (450, 50));
        assert_eq!(margin_and_bonus(1199), (450, 50));
        assert_eq!(margin_and_bonus(1200), (500, 50));
        assert_eq!(margin_and_bonus(1399), (500, 50));
        assert_eq!(margin_and_bonus(1400), (600, 50));
        assert_eq!(margin_and_bonus(5000), (600, 50));
    }

    #[test]
    fn margin2_folds_low_tier() {
        assert_eq!(margin2(100), 50); // <150 folded into <300
        assert_eq!(margin2(299), 50);
        assert_eq!(margin2(300), 150);
        assert_eq!(margin2(500), 250);
        assert_eq!(margin2(600), 300);
        assert_eq!(margin2(700), 350);
        assert_eq!(margin2(800), 400);
        assert_eq!(margin2(1000), 450);
        assert_eq!(margin2(1200), 500);
        assert_eq!(margin2(1400), 600);
        assert_eq!(margin2(9999), 600);
    }

    #[test]
    fn clip_and_clamp() {
        assert_eq!(clip_rect(100, 200), (99, 199, 101, 201));
        // Clamp into a 0..1000 desktop: a click on the edge lands one px in.
        assert_eq!(clamp_arrow(-5, 2000, (0, 0, 1000, 1000)), (1, 999));
        assert_eq!(clamp_arrow(500, 500, (0, 0, 1000, 1000)), (500, 500));
    }

    #[test]
    fn micro_stall_rule() {
        assert!(micro_stall(4, 1, 40, 1, 2));
        assert!(!micro_stall(3, 1, 40, 1, 2)); // stepCnt must be > 3
        assert!(!micro_stall(4, 2, 40, 1, 2)); // delta must be <= dpi(1)
        assert!(!micro_stall(4, 1, 2, 1, 2)); // maxD must be > dpi(2)
    }

    #[test]
    fn stitch_block_geometry() {
        // H=800 -> margin 400 (<800 tier is 350, <1000 tier is 400);
        // maxD=40 -> copy height 2*40+50 = 130.
        let b = stitch_block(800, 0, 40).expect("block");
        assert_eq!(
            b,
            StitchBlock {
                dest_y: 400,
                src_y: 400,
                height: 130
            }
        );
        // Second frame at d8=40: dest_y = 440.
        let b2 = stitch_block(800, 40, 40).expect("block");
        assert_eq!(b2.dest_y, 440);
        assert_eq!(b2.src_y, 400);
    }

    #[test]
    fn tail_block_geometry() {
        // Frame height 800, margin2 400 -> copy 400 rows from row 400.
        let b = tail_block(800, 1000, 800).expect("tail");
        assert_eq!(
            b,
            StitchBlock {
                dest_y: 1400,
                src_y: 400,
                height: 400
            }
        );
        // Degenerate: frame shorter than the margin.
        assert!(tail_block(100, 0, 800).is_none());
    }

    #[test]
    fn copy_block_lands_rows_in_document_order() {
        // 1-px-wide frame (stride 3 = 1*3), rows tagged 0xA0 / 0xB0;
        // accumulator 6 rows at the same stride.
        let frame: Vec<u8> = vec![0xA0, 0xA1, 0xA2, 0xB0, 0xB1, 0xB2];
        let mut acc = vec![0u8; 6 * 3];
        let blk = StitchBlock {
            dest_y: 1,
            src_y: 0,
            height: 2,
        };
        unsafe {
            copy_block(frame.as_ptr(), 3, 2, acc.as_mut_ptr(), 3, 6, blk);
        }
        // dest_y=1: frame row 0 lands at acc row 1 (bytes 3..6), row 1
        // at acc row 2 (bytes 6..9); rows 0 and 3..5 stay zero.
        assert_eq!(&acc[0..3], &[0, 0, 0]);
        assert_eq!(&acc[3..6], &[0xA0, 0xA1, 0xA2]);
        assert_eq!(&acc[6..9], &[0xB0, 0xB1, 0xB2]);
        assert_eq!(&acc[9..18], &[0; 9]);
    }

    #[test]
    fn copy_block_clips_at_both_ends() {
        let frame: Vec<u8> = vec![0; 3 * 9];
        let mut acc = vec![0u8; 4 * 12];
        // Source clipped: rows -1..1 of a 3-row frame -> only row 0,1.
        // Dest clipped: acc has 4 rows; dest 2..4 -> rows 2,3 written,
        // row 4 dropped. The point is no panic and no overflow.
        let blk = StitchBlock {
            dest_y: 2,
            src_y: -1,
            height: 3,
        };
        unsafe {
            copy_block(frame.as_ptr(), 9, 3, acc.as_mut_ptr(), 12, 4, blk);
        }
        assert_eq!(acc.len(), 48);
    }

    #[test]
    fn blank_frame_relaxes_stall_limit_to_20() {
        let stride = (64 * 3 + 3) & !3;
        let blank_bits = vec![0xFFu8; stride * 100];
        let blank = Frame {
            bits: &blank_bits,
            w: 64,
            h: 100,
            stride,
        };
        assert!(is_blank_frame(&blank));
        assert_eq!(stall_limit_for_frame(&blank), 20);

        let textured = striped_frame(64, 100);
        assert!(!is_blank_frame(&textured));
        assert_eq!(stall_limit_for_frame(&textured), 5);
    }

    #[test]
    fn detect_delta_with_hint_matches_shift() {
        let prev = striped_frame(64, 120);
        let mut cur_bits = vec![0u8; prev.stride * 100];
        for y in 0..100 {
            for x in 0..64 {
                let src = (y + 18) as usize * prev.stride + x as usize * 3;
                let dst = y as usize * prev.stride + x as usize * 3;
                cur_bits[dst] = prev.bits[src];
                cur_bits[dst + 1] = prev.bits[src + 1];
                cur_bits[dst + 2] = prev.bits[src + 2];
            }
        }
        let cur = Frame {
            bits: &cur_bits,
            w: 64,
            h: 100,
            stride: prev.stride,
        };
        assert_eq!(detect_delta_with_hint(&prev, &cur, 40, 18), 18);
    }

    #[test]
    fn detect_delta_and_blank_reports_blank_without_rescan() {
        let stride = (64 * 3 + 3) & !3;
        let blank_bits = vec![0xFFu8; stride * 100];
        let blank = Frame {
            bits: &blank_bits,
            w: 64,
            h: 100,
            stride,
        };
        assert_eq!(detect_delta_and_blank(&blank, &blank, 40, 0), (0, true));

        let prev = striped_frame(64, 120);
        let mut cur_bits = vec![0u8; prev.stride * 100];
        for y in 0..100 {
            cur_bits[y * prev.stride..(y + 1) * prev.stride]
                .copy_from_slice(&prev.bits[(y + 15) * prev.stride..(y + 16) * prev.stride]);
        }
        // Inject 1 differing pixel (caret blink) to verify row-feature pre-filter
        // never rejects a valid noisy offset within budget.
        cur_bits[10 * prev.stride] ^= 0xFF;
        let cur = Frame {
            bits: &cur_bits,
            w: 64,
            h: 100,
            stride: prev.stride,
        };
        assert_eq!(detect_delta_and_blank(&prev, &cur, 40, 0), (15, false));
    }

    #[test]
    fn chunked_accumulator_spans_chunks_and_caps_gracefully() {
        let w = 4i32;
        let stride = (w as usize * 3 + 3) & !3;
        // Use a height cap spanning > 1 chunk (ACC_CHUNK_ROWS = 512).
        let mut acc = ChunkedAccumulator::with_limits(w, stride, 200, 700, 1024 * 1024);
        assert_eq!(acc.height(), 200);
        assert_eq!(acc.chunk_count(), 1);

        let mut frame0 = vec![0u8; stride * 200];
        for y in 0..200 {
            frame0[y * stride] = (y % 251) as u8;
        }
        acc.write_initial_frame(&frame0, stride, 200);

        // Grow into chunk 2 (row 512..600).
        assert!(!acc.grow_by(400));
        assert_eq!(acc.height(), 600);
        assert_eq!(acc.chunk_count(), 2);

        let mut frame1 = vec![0u8; stride * 200];
        for y in 0..200 {
            frame1[y * stride] = ((y + 100) % 251) as u8;
        }
        acc.copy_block(
            &frame1,
            stride,
            200,
            StitchBlock {
                dest_y: 500,
                src_y: 0,
                height: 100,
            },
        );

        // Next grow exceeds max_height (700) -> caps cleanly and returns true.
        assert!(acc.grow_by(300));
        assert_eq!(acc.height(), 700);
        assert!(acc.is_at_cap());

        let packed = acc.into_packed_bgr();
        assert_eq!(packed.len(), w as usize * 700 * 3);
        // Verify row 50 (chunk 0) and row 520 (chunk 1) survived intact.
        assert_eq!(packed[50 * w as usize * 3], 50);
        assert_eq!(packed[520 * w as usize * 3], 120);
    }

    #[test]
    fn chunked_accumulator_enforces_memory_byte_cap() {
        let w = 100i32;
        let stride = (w as usize * 3 + 3) & !3; // 300 bytes/row
                                                // 30,000 bytes -> max 100 rows.
        let mut acc = ChunkedAccumulator::with_limits(w, stride, 40, MAX_ACC_HEIGHT, 30_000);
        assert_eq!(acc.max_height(), 100);
        assert!(!acc.grow_by(30));
        assert_eq!(acc.height(), 70);
        assert!(acc.grow_by(100));
        assert_eq!(acc.height(), 100);
        assert!(acc.is_at_cap());
    }

    #[test]
    #[ignore = "1080p scroll_engine micro-benchmark; run with cargo test --release -- --ignored --nocapture"]
    fn bench_1080p_detect_delta() {
        let (w, h) = (1920i32, 1080i32);
        let prev = striped_frame(w, h + 120);
        let mut cur_bits = vec![0u8; prev.stride * h as usize];
        for y in 0..h as usize {
            cur_bits[y * prev.stride..(y + 1) * prev.stride]
                .copy_from_slice(&prev.bits[(y + 96) * prev.stride..(y + 97) * prev.stride]);
        }
        let cur = Frame {
            bits: &cur_bits,
            w,
            h,
            stride: prev.stride,
        };
        let t0 = std::time::Instant::now();
        let mut found = 0;
        for _ in 0..20 {
            let (d, blank) = detect_delta_and_blank(&prev, &cur, 256, 96);
            assert!(!blank);
            found = d;
        }
        let dt = t0.elapsed();
        assert_eq!(found, 96);
        println!(
            "1080p detect_delta_and_blank x20 (search=256): {dt:?} ({:?}/frame)",
            dt / 20
        );
    }
}
