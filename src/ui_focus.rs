//! Shared Win32 keyboard focus traversal and GDI focus-ring rendering helper.
//!
//! Provides pure-Rust focus state machines (`FocusList`, `ZoneFocus`) so roving
//! item navigation, wrap-around, disabled-item skipping, and zone cycling can
//! be unit-tested without live Win32 windows, plus a high-contrast GDI focus
//! ring helper (`draw_focus_ring`) for custom-drawn chrome surfaces.

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, DrawFocusRect, FrameRect, GetSysColor, COLOR_HIGHLIGHT, HDC,
};

/// Roving focus index over a linear list of items with wrap-around navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FocusList {
    index: usize,
}

impl FocusList {
    pub const fn new() -> Self {
        Self { index: 0 }
    }

    pub const fn index(self) -> usize {
        self.index
    }

    pub fn set(&mut self, idx: usize, len: usize) {
        if len == 0 {
            self.index = 0;
        } else {
            self.index = idx.min(len - 1);
        }
    }

    pub fn clamp(&mut self, len: usize) {
        if len == 0 {
            self.index = 0;
        } else if self.index >= len {
            self.index = len - 1;
        }
    }

    /// Move to the next item, wrapping around to `0` from the last item.
    pub fn next(&mut self, len: usize) -> Option<usize> {
        if len == 0 {
            self.index = 0;
            return None;
        }
        self.index = (self.index + 1) % len;
        Some(self.index)
    }

    /// Move to the previous item, wrapping around to `len - 1` from `0`.
    pub fn prev(&mut self, len: usize) -> Option<usize> {
        if len == 0 {
            self.index = 0;
            return None;
        }
        self.index = if self.index == 0 || self.index >= len {
            len - 1
        } else {
            self.index - 1
        };
        Some(self.index)
    }

    /// Move to the next item satisfying `is_enabled`, wrapping around.
    /// Returns `None` if `len == 0` or no item is enabled.
    pub fn next_where(
        &mut self,
        len: usize,
        mut is_enabled: impl FnMut(usize) -> bool,
    ) -> Option<usize> {
        if len == 0 {
            self.index = 0;
            return None;
        }
        let start = self.index.min(len - 1);
        for step in 1..=len {
            let cand = (start + step) % len;
            if is_enabled(cand) {
                self.index = cand;
                return Some(cand);
            }
        }
        None
    }

    /// Move to the previous item satisfying `is_enabled`, wrapping around.
    /// Returns `None` if `len == 0` or no item is enabled.
    pub fn prev_where(
        &mut self,
        len: usize,
        mut is_enabled: impl FnMut(usize) -> bool,
    ) -> Option<usize> {
        if len == 0 {
            self.index = 0;
            return None;
        }
        let start = self.index.min(len - 1);
        for step in 1..=len {
            let cand = (start + len - (step % len)) % len;
            if is_enabled(cand) {
                self.index = cand;
                return Some(cand);
            }
        }
        None
    }

    /// Ensure the current index points to an enabled item; if not, select the
    /// first enabled item.
    pub fn ensure_enabled(
        &mut self,
        len: usize,
        mut is_enabled: impl FnMut(usize) -> bool,
    ) -> Option<usize> {
        if len == 0 {
            self.index = 0;
            return None;
        }
        if self.index < len && is_enabled(self.index) {
            return Some(self.index);
        }
        for i in 0..len {
            if is_enabled(i) {
                self.index = i;
                return Some(i);
            }
        }
        self.index = 0;
        None
    }

    /// Jump to the first enabled item.
    pub fn first_where(
        &mut self,
        len: usize,
        mut is_enabled: impl FnMut(usize) -> bool,
    ) -> Option<usize> {
        for i in 0..len {
            if is_enabled(i) {
                self.index = i;
                return Some(i);
            }
        }
        None
    }

    /// Jump to the last enabled item.
    pub fn last_where(
        &mut self,
        len: usize,
        mut is_enabled: impl FnMut(usize) -> bool,
    ) -> Option<usize> {
        for i in (0..len).rev() {
            if is_enabled(i) {
                self.index = i;
                return Some(i);
            }
        }
        None
    }
}

/// Multi-zone keyboard focus tracker with window focus state (`WM_SETFOCUS` /
/// `WM_KILLFOCUS`), active zone, and per-zone roving item indices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneFocus<Z: Copy + Eq, const N: usize> {
    pub has_focus: bool,
    zones: [Z; N],
    active_zone_idx: usize,
    lists: [FocusList; N],
}

impl<Z: Copy + Eq, const N: usize> ZoneFocus<Z, N> {
    pub const fn new(zones: [Z; N], initial_zone_idx: usize) -> Self {
        Self {
            has_focus: false,
            zones,
            active_zone_idx: initial_zone_idx,
            lists: [FocusList::new(); N],
        }
    }

    pub const fn zone(&self) -> Z {
        self.zones[self.active_zone_idx]
    }

    pub fn set_zone(&mut self, zone: Z) {
        if let Some(pos) = self.zones.iter().position(|&z| z == zone) {
            self.active_zone_idx = pos;
        }
    }

    pub fn index_for(&self, zone: Z) -> usize {
        self.zones
            .iter()
            .position(|&z| z == zone)
            .map(|i| self.lists[i].index())
            .unwrap_or(0)
    }

    pub fn list_mut(&mut self, zone: Z) -> Option<&mut FocusList> {
        self.zones
            .iter()
            .position(|&z| z == zone)
            .map(|i| &mut self.lists[i])
    }

    pub fn active_list_mut(&mut self) -> &mut FocusList {
        &mut self.lists[self.active_zone_idx]
    }

    /// Cycle to the next (`forward = true`) or previous (`forward = false`)
    /// non-empty zone (`F6` / `Shift+F6`).
    pub fn cycle_zone(&mut self, forward: bool, counts: &[usize; N]) -> Z {
        for step in 1..=N {
            let next_idx = if forward {
                (self.active_zone_idx + step) % N
            } else {
                (self.active_zone_idx + N - (step % N)) % N
            };
            if counts[next_idx] > 0 {
                self.active_zone_idx = next_idx;
                self.lists[next_idx].clamp(counts[next_idx]);
                break;
            }
        }
        self.zone()
    }

    /// Advance focus in reading order (`Tab` / `Shift+Tab`) across items in
    /// the current zone, moving into the next/previous non-empty zone when
    /// crossing a zone boundary.
    pub fn tab_step(&mut self, forward: bool, counts: &[usize; N]) -> (Z, usize) {
        let cur_count = counts[self.active_zone_idx];
        if cur_count == 0 {
            self.cycle_zone(forward, counts);
            let idx = self.active_zone_idx;
            if forward {
                self.lists[idx].set(0, counts[idx]);
            } else if counts[idx] > 0 {
                self.lists[idx].set(counts[idx] - 1, counts[idx]);
            }
            return (self.zone(), self.lists[idx].index());
        }
        let cur_item = self.lists[self.active_zone_idx].index().min(cur_count - 1);
        if forward {
            if cur_item + 1 < cur_count {
                self.lists[self.active_zone_idx].set(cur_item + 1, cur_count);
            } else {
                self.cycle_zone(true, counts);
                let idx = self.active_zone_idx;
                self.lists[idx].set(0, counts[idx]);
            }
        } else if cur_item > 0 {
            self.lists[self.active_zone_idx].set(cur_item - 1, cur_count);
        } else {
            self.cycle_zone(false, counts);
            let idx = self.active_zone_idx;
            if counts[idx] > 0 {
                self.lists[idx].set(counts[idx] - 1, counts[idx]);
            }
        }
        let idx = self.active_zone_idx;
        (self.zone(), self.lists[idx].index())
    }
}

/// Draw a visible, high-contrast keyboard focus indicator around `rect`.
///
/// Combines a 2 px system-highlight border (`COLOR_HIGHLIGHT`) with Win32's
/// `DrawFocusRect` inside it so the focus ring remains clearly visible on
/// light toolbar backgrounds (`0x00F0F0F0` / `0x00FFFFFF`), dark themes, and
/// Windows High Contrast themes (WCAG 2.2 SC 2.4.7).
pub unsafe fn draw_focus_ring(hdc: HDC, rect: &RECT) {
    if rect.right - rect.left < 4 || rect.bottom - rect.top < 4 {
        return;
    }
    let highlight = CreateSolidBrush(GetSysColor(COLOR_HIGHLIGHT));
    if !highlight.is_null() {
        FrameRect(hdc, rect, highlight);
        let inset1 = RECT {
            left: rect.left + 1,
            top: rect.top + 1,
            right: rect.right - 1,
            bottom: rect.bottom - 1,
        };
        if inset1.right > inset1.left && inset1.bottom > inset1.top {
            FrameRect(hdc, &inset1, highlight);
        }
        DeleteObject(highlight as *mut _);
    }
    let inner = RECT {
        left: rect.left + 2,
        top: rect.top + 2,
        right: rect.right - 2,
        bottom: rect.bottom - 2,
    };
    if inner.right > inner.left && inner.bottom > inner.top {
        DrawFocusRect(hdc, &inner);
    } else {
        DrawFocusRect(hdc, rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum TestZone {
        Toolbar,
        Tabs,
        Canvas,
    }

    #[test]
    fn focus_list_wraps_forward_and_backward() {
        let mut list = FocusList::new();
        assert_eq!(list.index(), 0);
        assert_eq!(list.prev(4), Some(3));
        assert_eq!(list.next(4), Some(0));
        assert_eq!(list.next(4), Some(1));
        assert_eq!(list.prev(4), Some(0));
        assert_eq!(list.next(0), None);
        assert_eq!(list.prev(0), None);
    }

    #[test]
    fn focus_list_skips_disabled_items_with_wrap_around() {
        let enabled = [true, false, true, false, true];
        let mut list = FocusList::new();
        assert_eq!(list.next_where(enabled.len(), |i| enabled[i]), Some(2));
        assert_eq!(list.next_where(enabled.len(), |i| enabled[i]), Some(4));
        assert_eq!(list.next_where(enabled.len(), |i| enabled[i]), Some(0));
        assert_eq!(list.prev_where(enabled.len(), |i| enabled[i]), Some(4));
        assert_eq!(list.prev_where(enabled.len(), |i| enabled[i]), Some(2));
        assert_eq!(list.first_where(enabled.len(), |i| enabled[i]), Some(0));
        assert_eq!(list.last_where(enabled.len(), |i| enabled[i]), Some(4));

        let none_enabled = [false, false];
        assert_eq!(
            list.next_where(none_enabled.len(), |i| none_enabled[i]),
            None
        );
        assert_eq!(
            list.ensure_enabled(none_enabled.len(), |i| none_enabled[i]),
            None
        );
    }

    #[test]
    fn zone_focus_cycles_zones_and_tabs_in_reading_order() {
        let mut zf = ZoneFocus::new([TestZone::Toolbar, TestZone::Tabs, TestZone::Canvas], 0);
        let counts = [2, 3, 1];

        // Forward Tab walks Toolbar(0)->Toolbar(1)->Tabs(0)->Tabs(1)->Tabs(2)->Canvas(0)->Toolbar(0).
        assert_eq!(zf.tab_step(true, &counts), (TestZone::Toolbar, 1));
        assert_eq!(zf.tab_step(true, &counts), (TestZone::Tabs, 0));
        assert_eq!(zf.tab_step(true, &counts), (TestZone::Tabs, 1));
        assert_eq!(zf.tab_step(true, &counts), (TestZone::Tabs, 2));
        assert_eq!(zf.tab_step(true, &counts), (TestZone::Canvas, 0));
        assert_eq!(zf.tab_step(true, &counts), (TestZone::Toolbar, 0));

        // Backward Shift+Tab walks in exact reverse.
        assert_eq!(zf.tab_step(false, &counts), (TestZone::Canvas, 0));
        assert_eq!(zf.tab_step(false, &counts), (TestZone::Tabs, 2));
        assert_eq!(zf.tab_step(false, &counts), (TestZone::Tabs, 1));

        // F6 / Shift+F6 jumps directly between zones, skipping empty zones.
        let sparse = [2, 0, 1];
        zf.set_zone(TestZone::Toolbar);
        assert_eq!(zf.cycle_zone(true, &sparse), TestZone::Canvas);
        assert_eq!(zf.cycle_zone(false, &sparse), TestZone::Toolbar);
    }
}
