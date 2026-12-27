use super::*;
use std::sync::Arc;

pub(super) const MAX_UNDO: usize = 20;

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

/// The 8 selection resize handles (corners + edge midpoints).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SelHandle {
    Nw,
    N,
    Ne,
    W,
    E,
    Sw,
    S,
    Se,
}

/// Active pointer drag or non-drag click-click state on the canvas.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum DragMode {
    #[default]
    None,
    NewSelection {
        origin: (i32, i32),
        press_client: (i32, i32),
        moved: bool,
    },
    ClickSelect {
        origin: (i32, i32),
    },
    ResizeHandle {
        handle: SelHandle,
        orig: SelBox,
        press_client: (i32, i32),
        moved: bool,
    },
    ClickResize {
        handle: SelHandle,
        orig: SelBox,
    },
    MoveSelection {
        start: (i32, i32),
        orig: SelBox,
        press_client: (i32, i32),
        moved: bool,
    },
    ClickMove {
        start: (i32, i32),
        orig: SelBox,
    },
    Pan {
        last_client: (i32, i32),
        press_client: (i32, i32),
        moved: bool,
    },
    ClickPan {
        last_client: (i32, i32),
    },
}

/// Minimum pointer movement in client pixels to treat a press-release as a
/// continuous drag rather than a single click.
const CLICK_DRAG_TOL: i32 = 3;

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
    pub(super) fn width(self) -> i32 {
        (self.r - self.l).max(0)
    }
    pub(super) fn height(self) -> i32 {
        (self.b - self.t).max(0)
    }
    /// Apply a handle drag to `(ix, iy)` and normalize within `(w, h)`.
    pub(super) fn resized(self, handle: SelHandle, ix: i32, iy: i32, w: i32, h: i32) -> Self {
        let (mut l, mut t, mut r, mut b) = (self.l, self.t, self.r, self.b);
        match handle {
            SelHandle::Nw => {
                l = ix;
                t = iy;
            }
            SelHandle::N => t = iy,
            SelHandle::Ne => {
                r = ix;
                t = iy;
            }
            SelHandle::W => l = ix,
            SelHandle::E => r = ix,
            SelHandle::Sw => {
                l = ix;
                b = iy;
            }
            SelHandle::S => b = iy,
            SelHandle::Se => {
                r = ix;
                b = iy;
            }
        }
        Self::normalized(l, t, r, b, w, h)
    }
    /// Translate by `(dx, dy)` while keeping dimensions constant inside `(0..w, 0..h)`.
    pub(super) fn translated(self, dx: i32, dy: i32, w: i32, h: i32) -> Self {
        let sw = self.width();
        let sh = self.height();
        let nl = (self.l + dx).clamp(0, (w - sw).max(0));
        let nt = (self.t + dy).clamp(0, (h - sh).max(0));
        Self {
            l: nl,
            t: nt,
            r: (nl + sw).min(w),
            b: (nt + sh).min(h),
        }
    }
}

/// Test whether image pixel `(x, y)` lies inside the active selection shape mask.
pub(super) fn point_in_selection(
    x: i32,
    y: i32,
    sel: SelBox,
    mode: SelMode,
    freehand: &[(i32, i32)],
) -> bool {
    if x < sel.l || x >= sel.r || y < sel.t || y >= sel.b {
        return false;
    }
    match mode {
        SelMode::Rect | SelMode::Pan => true,
        SelMode::Oval => {
            let cx = (sel.l + sel.r) as f32 * 0.5;
            let cy = (sel.t + sel.b) as f32 * 0.5;
            let rx = ((sel.r - sel.l) as f32 * 0.5).max(0.5);
            let ry = ((sel.b - sel.t) as f32 * 0.5).max(0.5);
            let nx = (x as f32 + 0.5 - cx) / rx;
            let ny = (y as f32 + 0.5 - cy) / ry;
            nx * nx + ny * ny <= 1.0
        }
        SelMode::RoundRect => {
            let w = (sel.r - sel.l) as f32;
            let h = (sel.b - sel.t) as f32;
            let rad = 14.0_f32.min(w * 0.25).min(h * 0.25).max(1.0);
            let cx = (sel.l + sel.r) as f32 * 0.5;
            let cy = (sel.t + sel.b) as f32 * 0.5;
            let qx = (w * 0.5 - rad).max(0.0);
            let qy = (h * 0.5 - rad).max(0.0);
            let dx = (x as f32 + 0.5 - cx).abs();
            let dy = (y as f32 + 0.5 - cy).abs();
            if dx <= qx || dy <= qy {
                return true;
            }
            let ux = (dx - qx) / rad;
            let uy = (dy - qy) / rad;
            ux * ux + uy * uy <= 1.0
        }
        SelMode::Freehand | SelMode::Freehand2 => {
            if freehand.len() < 3 {
                return true;
            }
            // Ray-casting point-in-polygon (exact f64 match with `SelectionMask`).
            let px = x as f64 + 0.5;
            let py = y as f64 + 0.5;
            let mut inside = false;
            let n = freehand.len();
            let mut j = n - 1;
            for i in 0..n {
                let (xi, yi) = (freehand[i].0 as f64, freehand[i].1 as f64);
                let (xj, yj) = (freehand[j].0 as f64, freehand[j].1 as f64);
                let intersects =
                    ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi);
                if intersects {
                    inside = !inside;
                }
                j = i;
            }
            inside
        }
    }
}

/// Precomputed selection mask for whole-region operations (`crop_selection`,
/// `delete_selection`, `apply_masked_effect`, `effect_spotlight`,
/// `copy_rect_to_clipboard`).
///
/// For `SelMode::Freehand | SelMode::Freehand2`, rasterizes the polygon once
/// with an Active Edge Table (scanline intersection filling) into a compact
/// 1-bit-per-pixel mask over `sel`, reducing per-pixel queries from `O(V)` to
/// `O(1)` while preserving exact parity with [`point_in_selection`].
pub(super) struct SelectionMask {
    sel: SelBox,
    mode: SelMode,
    /// Tightly packed row-major bitset for freehand polygons (`None` for
    /// analytic shapes or degenerate `< 3`-vertex freehand paths).
    bits: Option<Vec<u64>>,
    width: usize,
}

impl SelectionMask {
    pub(super) fn new(sel: SelBox, mode: SelMode, freehand: &[(i32, i32)]) -> Self {
        let w = sel.width().max(0) as usize;
        let h = sel.height().max(0) as usize;
        if !matches!(mode, SelMode::Freehand | SelMode::Freehand2)
            || freehand.len() < 3
            || w == 0
            || h == 0
        {
            return Self {
                sel,
                mode,
                bits: None,
                width: w,
            };
        }

        #[derive(Clone, Copy)]
        struct Edge {
            xi: f64,
            yi: f64,
            xj: f64,
            yj: f64,
            y_end: i32,
        }

        #[inline]
        fn col_bound(x_int: f64, min_x: i32, max_x: i32) -> i32 {
            let v = (x_int - 0.5).ceil();
            if v <= min_x as f64 {
                min_x
            } else if v >= max_x as f64 {
                max_x
            } else {
                v as i32
            }
        }

        let mut buckets: Vec<Vec<Edge>> = vec![Vec::new(); h];
        let n = freehand.len();
        let mut j = n - 1;
        for i in 0..n {
            let (p_xi, p_yi) = freehand[i];
            let (p_xj, p_yj) = freehand[j];
            j = i;
            if p_yi == p_yj {
                continue;
            }
            let y_min = p_yi.min(p_yj);
            let y_max = p_yi.max(p_yj);
            let sy_start = y_min.max(sel.t);
            let sy_end = y_max.min(sel.b);
            if sy_start >= sy_end {
                continue;
            }
            buckets[(sy_start - sel.t) as usize].push(Edge {
                xi: p_xi as f64,
                yi: p_yi as f64,
                xj: p_xj as f64,
                yj: p_yj as f64,
                y_end: sy_end,
            });
        }

        let total_bits = w.saturating_mul(h);
        let mut bits = vec![0u64; total_bits.div_ceil(64)];
        let mut active: Vec<Edge> = Vec::new();
        let mut xs: Vec<f64> = Vec::new();

        for (row, bucket) in buckets.iter().enumerate() {
            let sy = sel.t + row as i32;
            active.retain(|e| sy < e.y_end);
            if !bucket.is_empty() {
                active.extend_from_slice(bucket);
            }
            if active.len() < 2 {
                continue;
            }
            let py = sy as f64 + 0.5;
            xs.clear();
            for e in &active {
                xs.push((e.xj - e.xi) * (py - e.yi) / (e.yj - e.yi) + e.xi);
            }
            xs.sort_unstable_by(|a, b| a.total_cmp(b));

            let row_base = row * w;
            for span in xs.as_chunks::<2>().0 {
                let s = col_bound(span[0], sel.l, sel.r);
                let e = col_bound(span[1], sel.l, sel.r);
                if e <= s {
                    continue;
                }
                let start_bit = row_base + (s - sel.l) as usize;
                let end_bit = row_base + (e - sel.l) as usize;
                let first_word = start_bit >> 6;
                let last_word = (end_bit - 1) >> 6;
                let first_mask = !0u64 << (start_bit & 63);
                let last_shift = end_bit & 63;
                let last_mask = if last_shift == 0 {
                    !0u64
                } else {
                    (1u64 << last_shift) - 1
                };
                if first_word == last_word {
                    bits[first_word] |= first_mask & last_mask;
                } else {
                    bits[first_word] |= first_mask;
                    for word in &mut bits[first_word + 1..last_word] {
                        *word = !0u64;
                    }
                    bits[last_word] |= last_mask;
                }
            }
        }

        Self {
            sel,
            mode,
            bits: Some(bits),
            width: w,
        }
    }

    #[inline]
    pub(super) fn contains(&self, x: i32, y: i32) -> bool {
        if x < self.sel.l || x >= self.sel.r || y < self.sel.t || y >= self.sel.b {
            return false;
        }
        if let Some(bits) = &self.bits {
            let idx = (y - self.sel.t) as usize * self.width + (x - self.sel.l) as usize;
            return (bits[idx >> 6] & (1u64 << (idx & 63))) != 0;
        }
        point_in_selection(x, y, self.sel, self.mode, &[])
    }
}

static NEXT_TAB_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) struct Tab {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) image: Arc<RgbaImage>,
    pub(super) undo: Vec<Arc<RgbaImage>>,
    pub(super) redo: Vec<Arc<RgbaImage>>,
    pub(super) dirty: bool,
    pub(super) edit_rev: u64,
}

impl Tab {
    pub(super) fn new(name: String, image: impl Into<Arc<RgbaImage>>) -> Self {
        let id = NEXT_TAB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            id,
            name,
            image: image.into(),
            undo: Vec::new(),
            redo: Vec::new(),
            dirty: false,
            edit_rev: 0,
        }
    }

    pub(super) fn mark_dirty(&mut self) {
        self.dirty = true;
        self.edit_rev = self.edit_rev.wrapping_add(1);
    }
}

/// Pure hit-test for the 8 selection handles of client rect `(l, t, r, b)` at
/// `dpi`. Uses a tolerance of at least 12 logical px (24×24 logical px hit box)
/// scaled by `dpi`. When handles overlap on selections smaller than 48 logical
/// px on an axis, resolves deterministically to the nearest handle center.
pub(super) fn hit_test_handle_in_rect(
    x: i32,
    y: i32,
    l: i32,
    t: i32,
    r: i32,
    b: i32,
    dpi: u32,
) -> Option<SelHandle> {
    let mx = (l + r) / 2;
    let my = (t + b) / 2;
    let handles = [
        (SelHandle::Nw, l, t),
        (SelHandle::N, mx, t),
        (SelHandle::Ne, r, t),
        (SelHandle::W, l, my),
        (SelHandle::E, r, my),
        (SelHandle::Sw, l, b),
        (SelHandle::S, mx, b),
        (SelHandle::Se, r, b),
    ];
    let tol = crate::dpi::scale_i32(crate::dpi::MIN_HANDLE_TOL_PX, dpi);
    let mut best: Option<(SelHandle, i64)> = None;
    for (h, hx, hy) in handles {
        let dx = (x - hx) as i64;
        let dy = (y - hy) as i64;
        if dx.abs() <= tol as i64 && dy.abs() <= tol as i64 {
            let d2 = dx * dx + dy * dy;
            if best.is_none_or(|(_, best_d2)| d2 < best_d2) {
                best = Some((h, d2));
            }
        }
    }
    best.map(|(h, _)| h)
}

impl Preview {
    pub(super) fn mark_active_tab_dirty(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.mark_dirty();
        }
    }

    pub(super) fn clear_active_tab_dirty(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.dirty = false;
        }
    }

    pub(super) fn has_dirty_tabs(&self) -> bool {
        self.tabs.iter().any(|t| t.dirty)
    }
    pub(super) fn sync_active_tab(&mut self) {
        if let (Some(img), Some(tab)) = (&self.image, self.tabs.get_mut(self.active_tab)) {
            tab.image = Arc::clone(img);
            tab.undo = self.undo.clone();
            tab.redo = self.redo.clone();
        }
    }

    pub(super) fn load_tab_state(&mut self, i: usize) {
        self.active_tab = i;
        let img = Arc::clone(&self.tabs[i].image);
        self.undo = self.tabs[i].undo.clone();
        self.redo = self.tabs[i].redo.clone();
        self.image = Some(Arc::clone(&img));
        unsafe { self.reload_dib(&img) };
        self.sel = None;
        self.drag_mode = DragMode::None;
        self.sync_tooltips();
        self.invalidate();
    }

    pub(super) fn switch_tab(&mut self, i: usize) {
        if i >= self.tabs.len() || i == self.active_tab {
            return;
        }
        self.sync_active_tab();
        self.load_tab_state(i);
        self.notify_tab_selected();
    }

    pub(super) fn close_tab(&mut self, i: usize) -> CloseDecision {
        if i >= self.tabs.len() {
            return CloseDecision::CloseImmediately;
        }
        if self.tabs.len() == 1 {
            return self.request_close_window();
        }
        if self.tabs[i].dirty {
            let tab_id = self.tabs[i].id;
            let tab_name = self.tabs[i].name.clone();
            defer_action(DeferredAction::ConfirmCloseTab {
                hwnd: self.hwnd,
                tab_id,
                tab_name,
            });
            return CloseDecision::NeedsConfirmation;
        }
        self.force_close_tab_at(i);
        CloseDecision::CloseImmediately
    }

    pub(super) fn force_close_tab_at(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        self.sync_active_tab();
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.closed = true;
            if !self.hwnd.is_null() {
                defer_action(DeferredAction::DestroyWindow(self.hwnd));
            }
            return;
        }
        let next = if i < self.active_tab {
            self.active_tab - 1
        } else {
            self.active_tab.min(self.tabs.len() - 1)
        };
        self.load_tab_state(next);
        self.notify_tabs_removed();
    }

    pub(super) fn force_close_tab_by_id(&mut self, tab_id: u64) {
        if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) {
            self.force_close_tab_at(idx);
        }
    }

    pub(super) fn close_other_tabs(&mut self) -> CloseDecision {
        if self.tabs.len() <= 1 {
            return CloseDecision::CloseImmediately;
        }
        let dirty_count = self
            .tabs
            .iter()
            .enumerate()
            .filter(|&(idx, t)| idx != self.active_tab && t.dirty)
            .count();
        let keep_tab_id = self.tabs[self.active_tab].id;
        if dirty_count > 0 {
            defer_action(DeferredAction::ConfirmCloseOtherTabs {
                hwnd: self.hwnd,
                keep_tab_id,
                dirty_count,
            });
            return CloseDecision::NeedsConfirmation;
        }
        self.force_close_other_tabs(keep_tab_id);
        CloseDecision::CloseImmediately
    }

    pub(super) fn force_close_other_tabs(&mut self, keep_tab_id: u64) {
        if self.tabs.len() <= 1 {
            return;
        }
        self.sync_active_tab();
        let keep_idx = self
            .tabs
            .iter()
            .position(|t| t.id == keep_tab_id)
            .unwrap_or_else(|| self.active_tab.min(self.tabs.len() - 1));
        let keep = self.tabs.remove(keep_idx);
        self.tabs = vec![keep];
        self.active_tab = 0;
        self.load_tab_state(0);
        self.notify_tabs_removed();
    }

    pub(super) fn close_all_tabs(&mut self) {
        self.request_close_window();
    }

    // --- Undo / Redo ------------------------------------------------------

    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(super) fn push_undo(&mut self) {
        let Some(cur) = self.image.as_ref().map(Arc::clone) else {
            return;
        };
        if self.undo.len() >= MAX_UNDO {
            self.undo.remove(0);
        }
        self.undo.push(cur);
        self.redo.clear();
    }

    pub(super) fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        if let Some(cur) = self.image.take() {
            self.redo.push(cur);
        }
        self.image = Some(Arc::clone(&prev));
        unsafe { self.reload_dib(&prev) };
        self.sync_active_tab();
        self.mark_active_tab_dirty();
        self.sel = None;
        self.invalidate();
        true
    }

    pub(super) fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        if let Some(cur) = self.image.take() {
            self.undo.push(cur);
        }
        self.image = Some(Arc::clone(&next));
        unsafe { self.reload_dib(&next) };
        self.sync_active_tab();
        self.mark_active_tab_dirty();
        self.sel = None;
        self.invalidate();
        true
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

    /// Convert a client point to image pixels, clamping to `(0..=w, 0..=h)`
    /// even when the pointer drags outside the displayed bitmap.
    pub(super) fn point_to_image_clamped(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        let (dst, z) = self.view_rect()?;
        if z <= 0.0 {
            return None;
        }
        let (w, h) = self.image_bounds()?;
        let ix = ((x - dst.left) as f32 / z).round() as i32;
        let iy = ((y - dst.top) as f32 / z).round() as i32;
        Some((ix.clamp(0, w), iy.clamp(0, h)))
    }

    /// Hit-test the 8 selection handles in client coordinates (tolerance
    /// ±12 logical px scaled by window DPI, giving >= 24×24 logical px boxes).
    pub(super) fn hit_test_handle(&self, x: i32, y: i32) -> Option<SelHandle> {
        let sel = self.sel?;
        let (dst, z) = self.view_rect()?;
        if z <= 0.0 {
            return None;
        }
        let map = |ix: i32, iy: i32| {
            (
                dst.left + (ix as f32 * z).round() as i32,
                dst.top + (iy as f32 * z).round() as i32,
            )
        };
        let (l, t) = map(sel.l, sel.t);
        let (r, b) = map(sel.r, sel.b);
        hit_test_handle_in_rect(x, y, l, t, r, b, self.dpi())
    }

    pub(super) fn is_dragging(&self) -> bool {
        !matches!(self.drag_mode, DragMode::None)
    }

    pub(super) fn start_selection(&mut self, x: i32, y: i32) {
        // Second click of a non-drag two-click gesture commits immediately.
        if matches!(
            self.drag_mode,
            DragMode::ClickSelect { .. }
                | DragMode::ClickResize { .. }
                | DragMode::ClickMove { .. }
                | DragMode::ClickPan { .. }
        ) {
            self.update_selection(x, y);
            let was_pan = matches!(self.drag_mode, DragMode::ClickPan { .. });
            self.drag_mode = DragMode::None;
            if !was_pan {
                if let Some((w, h)) = self.image_bounds() {
                    self.sel = self.sel.map(|s| s.clamp(w, h));
                    if self.sel.map(|s| s.is_empty()).unwrap_or(true) {
                        self.sel = None;
                    }
                }
                self.invalidate();
            }
            return;
        }

        if self.sel_mode == SelMode::Pan {
            // Switch out of fit mode at current effective scale if needed so pan scrolls smoothly.
            if self.fit {
                if let Some((_, z)) = self.view_rect() {
                    self.zoom = (z * 100.0).clamp(1.0, 1600.0);
                    self.fit = false;
                }
            }
            self.drag_mode = DragMode::Pan {
                last_client: (x, y),
                press_client: (x, y),
                moved: false,
            };
            return;
        }

        // First check if dragging or clicking an existing selection's resize handle.
        if let Some(sel) = self.sel {
            if let Some(handle) = self.hit_test_handle(x, y) {
                self.drag_mode = DragMode::ResizeHandle {
                    handle,
                    orig: sel,
                    press_client: (x, y),
                    moved: false,
                };
                return;
            }
            if let Some((ix, iy)) = self.point_to_image(x, y) {
                if ix >= sel.l && ix < sel.r && iy >= sel.t && iy < sel.b {
                    self.drag_mode = DragMode::MoveSelection {
                        start: (ix, iy),
                        orig: sel,
                        press_client: (x, y),
                        moved: false,
                    };
                    return;
                }
            }
        }

        if let Some((ix, iy)) = self.point_to_image(x, y) {
            self.drag_mode = DragMode::NewSelection {
                origin: (ix, iy),
                press_client: (x, y),
                moved: false,
            };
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
        match self.drag_mode {
            DragMode::None => {}
            DragMode::Pan {
                last_client,
                press_client,
                mut moved,
            } => {
                if !moved
                    && ((x - press_client.0).abs() >= CLICK_DRAG_TOL
                        || (y - press_client.1).abs() >= CLICK_DRAG_TOL)
                {
                    moved = true;
                }
                let dx_client = x - last_client.0;
                let dy_client = y - last_client.1;
                let z = self.view_rect().map(|(_, z)| z).unwrap_or(1.0).max(0.01);
                let dx_img = (dx_client as f32 / z).round() as i32;
                let dy_img = (dy_client as f32 / z).round() as i32;
                if dx_img != 0 || dy_img != 0 {
                    self.pan_by(-dx_img, -dy_img);
                    self.drag_mode = DragMode::Pan {
                        last_client: (x, y),
                        press_client,
                        moved: true,
                    };
                } else if moved {
                    self.drag_mode = DragMode::Pan {
                        last_client,
                        press_client,
                        moved: true,
                    };
                }
            }
            DragMode::ClickPan { last_client } => {
                let dx_client = x - last_client.0;
                let dy_client = y - last_client.1;
                let z = self.view_rect().map(|(_, z)| z).unwrap_or(1.0).max(0.01);
                let dx_img = (dx_client as f32 / z).round() as i32;
                let dy_img = (dy_client as f32 / z).round() as i32;
                if dx_img != 0 || dy_img != 0 {
                    self.pan_by(-dx_img, -dy_img);
                    self.drag_mode = DragMode::ClickPan {
                        last_client: (x, y),
                    };
                }
            }
            DragMode::ResizeHandle {
                handle,
                orig,
                press_client,
                moved,
            } => {
                let now_moved = moved
                    || (x - press_client.0).abs() >= CLICK_DRAG_TOL
                    || (y - press_client.1).abs() >= CLICK_DRAG_TOL;
                if now_moved {
                    self.drag_mode = DragMode::ResizeHandle {
                        handle,
                        orig,
                        press_client,
                        moved: true,
                    };
                }
                let Some((w, h)) = self.image_bounds() else {
                    return;
                };
                let Some((ix, iy)) = self.point_to_image_clamped(x, y) else {
                    return;
                };
                self.sel = Some(orig.resized(handle, ix, iy, w, h));
                self.invalidate();
            }
            DragMode::ClickResize { handle, orig } => {
                let Some((w, h)) = self.image_bounds() else {
                    return;
                };
                let Some((ix, iy)) = self.point_to_image_clamped(x, y) else {
                    return;
                };
                self.sel = Some(orig.resized(handle, ix, iy, w, h));
                self.invalidate();
            }
            DragMode::MoveSelection {
                start,
                orig,
                press_client,
                moved,
            } => {
                let now_moved = moved
                    || (x - press_client.0).abs() >= CLICK_DRAG_TOL
                    || (y - press_client.1).abs() >= CLICK_DRAG_TOL;
                if now_moved {
                    self.drag_mode = DragMode::MoveSelection {
                        start,
                        orig,
                        press_client,
                        moved: true,
                    };
                }
                let Some((w, h)) = self.image_bounds() else {
                    return;
                };
                let Some((ix, iy)) = self.point_to_image_clamped(x, y) else {
                    return;
                };
                self.sel = Some(orig.translated(ix - start.0, iy - start.1, w, h));
                self.invalidate();
            }
            DragMode::ClickMove { start, orig } => {
                let Some((w, h)) = self.image_bounds() else {
                    return;
                };
                let Some((ix, iy)) = self.point_to_image_clamped(x, y) else {
                    return;
                };
                self.sel = Some(orig.translated(ix - start.0, iy - start.1, w, h));
                self.invalidate();
            }
            DragMode::NewSelection {
                origin: (ox, oy),
                press_client,
                moved,
            } => {
                let now_moved = moved
                    || (x - press_client.0).abs() >= CLICK_DRAG_TOL
                    || (y - press_client.1).abs() >= CLICK_DRAG_TOL;
                if now_moved {
                    self.drag_mode = DragMode::NewSelection {
                        origin: (ox, oy),
                        press_client,
                        moved: true,
                    };
                }
                let Some((w, h)) = self.image_bounds() else {
                    return;
                };
                let Some((ix, iy)) = self.point_to_image_clamped(x, y) else {
                    return;
                };
                self.freehand.push((ix, iy));
                self.sel = Some(SelBox::normalized(ox, oy, ix, iy, w, h));
                self.invalidate();
            }
            DragMode::ClickSelect { origin: (ox, oy) } => {
                let Some((w, h)) = self.image_bounds() else {
                    return;
                };
                let Some((ix, iy)) = self.point_to_image_clamped(x, y) else {
                    return;
                };
                self.sel = Some(SelBox::normalized(ox, oy, ix, iy, w, h));
                self.invalidate();
            }
        }
    }

    pub(super) fn finish_selection(&mut self) {
        // A plain click (press+release without moving) transitions into the
        // non-drag two-click equivalent so single-pointer users can select,
        // resize, move, or pan without holding the mouse button down
        // (WCAG 2.2 SC 2.5.7).
        match self.drag_mode {
            DragMode::NewSelection {
                origin,
                moved: false,
                ..
            } => {
                self.drag_mode = DragMode::ClickSelect { origin };
                return;
            }
            DragMode::ResizeHandle {
                handle,
                orig,
                moved: false,
                ..
            } => {
                self.drag_mode = DragMode::ClickResize { handle, orig };
                return;
            }
            DragMode::MoveSelection {
                start,
                orig,
                moved: false,
                ..
            } => {
                self.drag_mode = DragMode::ClickMove { start, orig };
                return;
            }
            DragMode::Pan {
                last_client,
                moved: false,
                ..
            } => {
                self.drag_mode = DragMode::ClickPan { last_client };
                return;
            }
            DragMode::ClickSelect { .. }
            | DragMode::ClickResize { .. }
            | DragMode::ClickMove { .. }
            | DragMode::ClickPan { .. } => {
                return;
            }
            _ => {}
        }

        let was_pan = matches!(self.drag_mode, DragMode::Pan { .. });
        self.drag_mode = DragMode::None;
        if was_pan {
            return;
        }
        if let Some((w, h)) = self.image_bounds() {
            self.sel = self.sel.map(|s| s.clamp(w, h));
            if self.sel.map(|s| s.is_empty()).unwrap_or(true) {
                self.sel = None;
            }
        }
        self.invalidate();
        self.notify_status_changed();
    }

    /// Cancel an active drag or two-click interaction (Esc). Returns `true`
    /// when an in-flight interaction was cancelled so the caller does not
    /// close the Preview window.
    pub(super) fn cancel_active_interaction(&mut self) -> bool {
        match self.drag_mode {
            DragMode::None => false,
            DragMode::ResizeHandle { orig, .. }
            | DragMode::ClickResize { orig, .. }
            | DragMode::MoveSelection { orig, .. }
            | DragMode::ClickMove { orig, .. } => {
                self.sel = Some(orig);
                self.drag_mode = DragMode::None;
                self.invalidate();
                true
            }
            DragMode::NewSelection { .. } | DragMode::ClickSelect { .. } => {
                self.sel = None;
                self.freehand.clear();
                self.drag_mode = DragMode::None;
                self.invalidate();
                true
            }
            DragMode::Pan { .. } | DragMode::ClickPan { .. } => {
                self.drag_mode = DragMode::None;
                true
            }
        }
    }

    /// Translate the current selection by `(dx, dy)` image pixels, clamped to
    /// the image bounds. Returns `true` when a selection was moved.
    pub(super) fn nudge_selection(&mut self, dx: i32, dy: i32) -> bool {
        let Some((w, h)) = self.image_bounds() else {
            return false;
        };
        let Some(sel) = self.sel.filter(|s| !s.is_empty()) else {
            return false;
        };
        self.sel = Some(sel.translated(dx, dy, w, h));
        self.invalidate();
        true
    }

    /// Resize the current selection's bottom-right corner by `(dw, dh)` image
    /// pixels, clamped to `[2, image_bounds]`. Returns `true` when resized.
    pub(super) fn resize_selection_by(&mut self, dw: i32, dh: i32) -> bool {
        let Some((w, h)) = self.image_bounds() else {
            return false;
        };
        let Some(sel) = self.sel.filter(|s| !s.is_empty()) else {
            return false;
        };
        let nr = (sel.r + dw).clamp((sel.l + 2).min(w), w);
        let nb = (sel.b + dh).clamp((sel.t + 2).min(h), h);
        self.sel = Some(SelBox {
            l: sel.l,
            t: sel.t,
            r: nr,
            b: nb,
        });
        self.invalidate();
        true
    }

    /// Pan scroll offset by `(dx, dy)` in image pixels, clamped so the image
    /// stays reachable inside the viewport.
    pub(super) fn pan_by(&mut self, dx: i32, dy: i32) {
        let (iw, ih) = self.image_bounds().unwrap_or((0, 0));
        self.fit = false;
        self.scroll.0 = (self.scroll.0 + dx).clamp(-iw, iw);
        self.scroll.1 = (self.scroll.1 + dy).clamp(-ih, ih);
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

    /// Zoom to fit the current selection in the viewport (`Z` key). When no
    /// selection exists, toggles between 100% and Fit-to-Window.
    pub(super) fn zoom_selection(&mut self) {
        let Some(sel) = self.sel.filter(|s| !s.is_empty()) else {
            if self.fit {
                self.actual_size();
            } else {
                self.fit_to_window();
            }
            return;
        };
        let mut rc = RECT::default();
        if !self.hwnd.is_null() {
            unsafe {
                GetClientRect(self.hwnd, &mut rc);
            }
        }
        let cw = (rc.right - rc.left).max(100) as f32;
        let ch = ((rc.bottom - rc.top) - (self.toolbar_h() + self.tab_h() + self.status_h()))
            .max(100) as f32;
        let sw = sel.width().max(1) as f32;
        let sh = sel.height().max(1) as f32;
        let z = ((cw / sw).min(ch / sh) * 100.0).clamp(10.0, 1600.0);
        let (iw, ih) = self.image_bounds().unwrap_or((1, 1));
        self.fit = false;
        self.zoom = z;
        // Center the selection in the viewport.
        let sel_cx = (sel.l + sel.r) as f32 * 0.5;
        let sel_cy = (sel.t + sel.b) as f32 * 0.5;
        self.scroll.0 = (sel_cx - iw as f32 * 0.5).round() as i32;
        self.scroll.1 = (sel_cy - ih as f32 * 0.5).round() as i32;
        self.invalidate();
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
        let mask = SelectionMask::new(sel, self.sel_mode, &self.freehand);
        let mut out = RgbaImage::new((x1 - x0) as usize, (y1 - y0) as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                let px = if mask.contains(x as i32, y as i32) {
                    img.get(x, y)
                } else {
                    [255, 255, 255, 255]
                };
                out.put(x - x0, y - y0, px);
            }
        }
        self.apply_image_edit(out);
    }

    pub(super) fn delete_selection(&mut self) {
        let Some(sel) = self.sel else {
            return;
        };
        let Some(img) = self.image.as_ref() else {
            return;
        };
        if sel.is_empty() {
            return;
        }
        let mask = SelectionMask::new(sel, self.sel_mode, &self.freehand);
        let mut out = (**img).clone();
        for y in sel.t.max(0)..sel.b.min(out.height as i32) {
            for x in sel.l.max(0)..sel.r.min(out.width as i32) {
                if mask.contains(x, y) {
                    out.put(x as u32, y as u32, [255, 255, 255, 255]);
                }
            }
        }
        self.apply_image_edit(out);
    }

    /// Push the current image onto the per-tab Undo stack and replace with `image`.
    pub(super) fn apply_image_edit(&mut self, image: RgbaImage) {
        self.push_undo();
        self.replace_image(image);
        self.mark_active_tab_dirty();
    }

    pub(super) fn replace_image(&mut self, image: RgbaImage) {
        let image = Arc::new(image);
        unsafe { self.reload_dib(&image) };
        self.image = Some(image);
        self.sync_active_tab();
        self.sel = None;
        self.invalidate();
    }

    // --- Transforms & Effects (all undoable) ------------------------------

    pub(super) fn rotate_cw(&mut self) {
        if let Some(img) = self.image.as_ref() {
            let next = ops::rotate_90_cw(img);
            self.apply_image_edit(next);
        }
    }

    pub(super) fn rotate_ccw(&mut self) {
        if let Some(img) = self.image.as_ref() {
            let next = ops::rotate_90_ccw(img);
            self.apply_image_edit(next);
        }
    }

    pub(super) fn rotate_180(&mut self) {
        if let Some(img) = self.image.as_ref() {
            let next = ops::rotate_180(img);
            self.apply_image_edit(next);
        }
    }

    pub(super) fn flip_h(&mut self) {
        if let Some(img) = self.image.as_ref() {
            let next = ops::flip_horizontal(img);
            self.apply_image_edit(next);
        }
    }

    pub(super) fn flip_v(&mut self) {
        if let Some(img) = self.image.as_ref() {
            let next = ops::flip_vertical(img);
            self.apply_image_edit(next);
        }
    }

    pub(super) fn resize_percent(&mut self, percent: u32) {
        if let Some(img) = self.image.as_ref() {
            let next = ops::scale_percent(img, percent);
            self.apply_image_edit(next);
        }
    }

    fn apply_masked_effect(
        &mut self,
        f: impl FnOnce(&RgbaImage, &dyn Fn(i32, i32) -> bool) -> RgbaImage,
    ) {
        let Some(img) = self.image.as_ref() else {
            return;
        };
        let sel = self.sel.filter(|s| !s.is_empty());
        let next = match sel {
            Some(s) => {
                let mask = SelectionMask::new(s, self.sel_mode, &self.freehand);
                f(img, &|x, y| mask.contains(x, y))
            }
            None => f(img, &|_, _| true),
        };
        self.apply_image_edit(next);
    }

    pub(super) fn effect_grayscale(&mut self) {
        self.apply_masked_effect(|img, mask| ops::grayscale(img, mask));
    }

    pub(super) fn effect_invert(&mut self) {
        self.apply_masked_effect(|img, mask| ops::invert(img, mask));
    }

    pub(super) fn effect_sepia(&mut self) {
        self.apply_masked_effect(|img, mask| ops::sepia(img, mask));
    }

    pub(super) fn effect_brightness_contrast(&mut self, brightness: i32, contrast: i32) {
        self.apply_masked_effect(|img, mask| {
            ops::brightness_contrast(img, brightness, contrast, mask)
        });
    }

    pub(super) fn effect_blur(&mut self, radius: usize) {
        self.apply_masked_effect(|img, mask| ops::blur_box(img, radius, mask));
    }

    pub(super) fn effect_spotlight(&mut self) {
        let Some(sel) = self.sel.filter(|s| !s.is_empty()) else {
            return;
        };
        let Some(img) = self.image.as_ref() else {
            return;
        };
        let mask = SelectionMask::new(sel, self.sel_mode, &self.freehand);
        let next = ops::spotlight(img, 0.35, |x, y| mask.contains(x, y));
        self.apply_image_edit(next);
    }

    pub(super) fn effect_border(&mut self, thickness: usize, color: [u8; 4]) {
        if let Some(img) = self.image.as_ref() {
            let next = ops::add_border(img, thickness, color);
            self.apply_image_edit(next);
        }
    }

    pub(super) fn effect_drop_shadow(&mut self) {
        if let Some(img) = self.image.as_ref() {
            let next = ops::add_drop_shadow(img, 10, [255, 255, 255, 255]);
            self.apply_image_edit(next);
        }
    }

    pub(super) fn effect_caption(&mut self, text: &str) {
        if let Some(img) = self.image.as_ref() {
            let next = ops::add_caption_banner(img, text, [242, 242, 242, 255], [32, 32, 32, 255]);
            self.apply_image_edit(next);
        }
    }
}
