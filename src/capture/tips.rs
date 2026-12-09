use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoA, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};

use super::overlay::{Overlay, TipsPanel};

/// Monitor info cached for tips placement.
pub struct MonitorInfo {
    pub index: i32,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Query the monitor containing (x, y).
pub unsafe fn monitor_at(x: i32, y: i32) -> MonitorInfo {
    let pt = POINT { x, y };
    let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    if hmon.is_null() {
        return MonitorInfo { index: -1, left: 0, top: 0, right: 0, bottom: 0 };
    }
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoA(hmon, &mut mi) == 0 {
        return MonitorInfo { index: -1, left: 0, top: 0, right: 0, bottom: 0 };
    }
    MonitorInfo {
        index: hmon as i32,
        left: mi.rcMonitor.left,
        top: mi.rcMonitor.top,
        right: mi.rcMonitor.right,
        bottom: mi.rcMonitor.bottom,
    }
}

/// Place the two tips panels at the monitor corners (spec 01 section 2.3).
pub unsafe fn place_tips_panels(ov: &mut Overlay, mon: &MonitorInfo) {
    if mon.index < 0 {
        return;
    }
    let dl = ov.desktop.left;
    let dt = ov.desktop.top;
    ov.tips_panel1 = TipsPanel {
        left: mon.left - dl,
        top: mon.top - dt,
        visible: ov.tips_visible,
    };
    ov.tips_panel2 = TipsPanel {
        left: (mon.right - TipsPanel::W) + mon.left - dl,
        top: (mon.bottom - TipsPanel::H) + mon.top - dt,
        visible: ov.tips_visible,
    };
}

/// Visibility algorithm (spec 01 section 6.3): the tips never sit under
/// the cursor. The bottom-right panel is the default; when the cursor
/// comes within 90 px of it, the top-left copy takes over; when the
/// cursor is near both, both hide.
pub unsafe fn update_tips_visibility(ov: &mut Overlay) {
    if !ov.tips_visible {
        ov.tips_panel1.visible = false;
        ov.tips_panel2.visible = false;
        return;
    }

    // Monitor follow: if the cursor changed monitor, re-place the panels.
    let mut pt = POINT { x: 0, y: 0 };
    windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
    let mon = monitor_at(pt.x, pt.y);
    if mon.index != ov.tips_monitor {
        ov.tips_monitor = mon.index;
        place_tips_panels(ov, &mon);
    }

    // Cursor position in client coords (== desktop coords for our overlay).
    let cx = pt.x - ov.desktop.left;
    let cy = pt.y - ov.desktop.top;

    // Inflate both panel rects by 90 px (spec 01 section 6.3).
    let r1 = inflate_panel(&ov.tips_panel1, 90);
    let r2 = inflate_panel(&ov.tips_panel2, 90);

    let cursor_in_r1 = point_in_rect(cx, cy, &r1);
    let cursor_in_r2 = point_in_rect(cx, cy, &r2);

    // Decision table (spec 01 section 6.3):
    //   cursor outside r1 AND (p1 hidden OR p2 visible) -> show p2, hide p1
    //   cursor outside r2 AND (p2 hidden OR p1 visible) -> show p1, hide p2
    //   cursor near both -> hide both
    if !cursor_in_r1 && (!ov.tips_panel1.visible || ov.tips_panel2.visible) {
        ov.tips_panel2.visible = true;
        ov.tips_panel1.visible = false;
    } else if !cursor_in_r2 && (!ov.tips_panel2.visible || ov.tips_panel1.visible) {
        ov.tips_panel1.visible = true;
        ov.tips_panel2.visible = false;
    } else {
        // Cursor near both panels: hide both.
        ov.tips_panel1.visible = false;
        ov.tips_panel2.visible = false;
    }
}

/// Inflate a panel rect by `pad` px on all sides.
fn inflate_panel(p: &TipsPanel, pad: i32) -> (i32, i32, i32, i32) {
    (
        p.left - pad,
        p.top - pad,
        p.left + TipsPanel::W + pad,
        p.top + TipsPanel::H + pad,
    )
}

/// Point-in-rect test (inclusive).
fn point_in_rect(x: i32, y: i32, r: &(i32, i32, i32, i32)) -> bool {
    x >= r.0 && x <= r.2 && y >= r.1 && y <= r.3
}
