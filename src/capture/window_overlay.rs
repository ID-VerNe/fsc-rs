//! Window/object capture overlay (spec 03, `TCaptureWindows`).
//!
//! One borderless, TOPMOST window covering the whole virtual desktop,
//! showing the frozen desktop 1:1 (no dimming, no alpha — spec 03
//! §2.2). Mouse state machine (spec 03 §5):
//!   - hover: WindowFromPoint pick, red FrameRgn highlight (4 px, 5 at
//!     >=144 dpi), tips panel near the cursor
//!   - Ctrl+click: mark the hovered window, enter multi-select mode,
//!     marked areas turn photo-negative (NOTSRCCOPY)
//!   - Shift: white-page preview of what will be captured (true pixels
//!     for the hovered window / marked set); suppresses all input
//!   - left click: single accept (non-multi) / add+accept (multi)
//!   - Enter/Space: accept; Esc/right-click: cancel
//!   - multi-select repaints at 10 fps via a self-rearming timer
//!     (disable -> interval 100 -> enable, spec 03 §7)
//!
//! Pixels always come from the frozen snapshot; occlusion is baked in,
//! PrintWindow never appears (spec 03 §8.1).

use std::mem;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreatePen, CreateSolidBrush,
    DeleteDC, DeleteObject, EndPaint, FrameRgn, GetDC, OffsetRgn, ReleaseDC, SelectClipRgn,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, HRGN, NOTSRCCOPY,
    PS_SOLID, SRCCOPY,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_HOME, VK_LEFT, VK_NEXT,
    VK_OEM_4, VK_OEM_6, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetAncestor, GetCursorPos,
    GetDesktopWindow, GetMessageW, GetWindowTextW, KillTimer, LoadCursorA, RegisterClassExW,
    SetCursor, SetCursorPos, SetTimer, TranslateMessage, WindowFromPoint, GA_PARENT, GA_ROOT,
    WM_CLOSE, WM_DESTROY, WM_GETOBJECT, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_TIMER, WM_USER, WNDCLASSEXW,
    WS_EX_TOPMOST, WS_POPUP,
};

use crate::capture::a11y;
use crate::capture::freeze::{DesktopRect, FrozenDesktop};
use crate::capture::hit::{self, WindowItem};
use crate::capture::overlay::CaptureResult;
use crate::capture::overlay_win32::{clone_region_to_client, force_foreground, WindowGrid};
use crate::capture::tips::{
    compute_tip_box_layout, draw_tip_line_clipped, measure_tip_lines, monitor_at, monitor_dpi_at,
    screen_dpi, TipBoxLayout,
};
use crate::config::ProgramSettings;

const WM_FSC_REFRESH: u32 = WM_USER + 1;

/// Tips panel geometry (expanded slightly to list keyboard bindings).
const PANEL_W: i32 = 290;
const PANEL_H: i32 = 132;
/// Panel backdrop colour, DFM `Color 10184499` = $009B6733 -> RGB(51,103,155).
const PANEL_COLOR: u32 = 0x9B6733;

const TIPS_LINE_KEYS: [&str; 8] = [
    "tips.window.0",
    "tips.window.1",
    "tips.window.2",
    "tips.window.3",
    "tips.window.4",
    "tips.window.5",
    "tips.window.6",
    "tips.window.7",
];

/// Info panel placeholder (spec 03 §2.1 PaintPanel1 / appendix 2: the
/// per-window info text was never decoded — do not invent it; the panel
/// shows the window class/title only, marked [U]).
const INFO_LINES: [&str; 5] = [
    "- window info (content not decoded in the original [U])",
    "",
    "",
    "",
    "",
];

#[derive(PartialEq, Clone, Copy)]
enum Panel {
    None,
    /// Per-window info panel. The original's info text was never decoded
    /// (spec 03 §6 [U]); this state is never triggered in our build, so the
    /// variant is retained for the record rather than constructed.
    #[allow(dead_code)]
    Info,
    Tips,
}

struct Overlay {
    desktop: DesktopRect,
    /// 24-bit DIB copy of the frozen desktop (BGR), top-down.
    work_bits: *mut u8,
    work_stride: usize,
    work_hbmp: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    work_dc: windows_sys::Win32::Graphics::Gdi::HDC,
    hwnd: HWND,
    dpi: i32,
    /// Extra frame width: 1 at >=144 dpi else 0 (spec 03 §2.1 `+0x334`).
    frame_extra: i32,
    activated: bool,
    /// Hovered item (freed on change).
    hovered: Option<WindowItem>,
    /// Base child window picked by the grid under the cursor before any
    /// mouse-wheel escalation up the parent chain.
    hover_base: Option<windows_sys::Win32::Foundation::HWND>,
    /// Number of parent hops above `hover_base` (0 = base window itself).
    hover_depth: usize,
    /// Precomputed window grid (spec 03 §3.4). Built while the overlay
    /// is still hidden, because once it is shown `WindowFromPoint`
    /// returns the overlay itself at every point and hover would never
    /// highlight anything.
    grid: WindowGrid,
    /// Marked set for multi-select (spec 03 §5).
    marked: Vec<WindowItem>,
    multi: bool,
    shift_preview: bool,
    /// Which panel was visible before Shift (spec 03 §6 `+0x360`).
    panel_before_shift: Panel,
    panel: Panel,
    /// Panel geometry in client coords (left, top, layout); None = hidden.
    panel_rect: Option<(i32, i32, TipBoxLayout)>,
    tips_font: windows_sys::Win32::Graphics::Gdi::HFONT,
    result: Option<CaptureResult>,
    done: bool,
    /// Multi-select 10 fps refresh gate (spec 03 §7).
    refresh_pending: bool,
    /// Last painted cursor position for hover updates.
    cursor: (i32, i32),
    /// Backdrop colour resolved once from settings (spec 03 §8.1).
    backdrop: u32,
    /// Live status announcer for screen-reader announcements (WCAG 4.1.3).
    announcer: crate::a11y::ThrottledAnnouncer,
    /// Per-session cache of DWM/Win32 window bounds and process-ID queries.
    query_cache: hit::WindowQueryCache,
    /// Single-character shortcut policy (WCAG 2.2 SC 2.1.4).
    shortcut_mode: crate::config::SingleKeyShortcutMode,
}

thread_local! {
    static WOV: std::cell::UnsafeCell<Option<Box<Overlay>>> =
        const { std::cell::UnsafeCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Overlay) -> R) -> Option<R> {
    WOV.with(|cell| {
        let ov = unsafe { &mut *cell.get() };
        ov.as_deref_mut().map(f)
    })
}

/// Run the window/object capture. Returns the captured result or None.
pub fn run(settings: &ProgramSettings) -> Option<CaptureResult> {
    let include_cursor = settings.display_mouse_cursor.unwrap_or(false);
    let frozen = match FrozenDesktop::grab(include_cursor) {
        Some(f) => f,
        None => {
            crate::capture::note_capture_failure("freeze desktop snapshot failed");
            return None;
        }
    };
    let desktop = frozen.rect;
    let _w = desktop.width as usize;
    let _h = desktop.height as usize;

    unsafe {
        let Some(work_dib) =
            crate::win32_gdi::DibSection::new_24_top_down(desktop.width, desktop.height)
        else {
            crate::capture::note_capture_failure("create overlay DIB section failed");
            return None;
        };
        let stride = work_dib.stride();
        work_dib.copy_rows_from(frozen.bits, frozen.stride);
        let (hbmp, work_dc, work_bits) = work_dib.into_raw();

        let dpi = screen_dpi();
        let frame_extra = if dpi >= 144 { 1 } else { 0 };
        let tips_font = crate::win32_gdi::create_dpi_font(dpi, 11, 400, b"Tahoma\0");

        let mut ov = Box::new(Overlay {
            desktop,
            work_bits,
            work_stride: stride,
            work_hbmp: hbmp,
            work_dc,
            hwnd: std::ptr::null_mut(),
            dpi,
            frame_extra,
            activated: false,
            hovered: None,
            hover_base: None,
            hover_depth: 0,
            grid: WindowGrid::new(),
            marked: Vec::new(),
            multi: false,
            shift_preview: false,
            panel_before_shift: Panel::None,
            panel: Panel::None,
            panel_rect: None,
            tips_font,
            result: None,
            done: false,
            refresh_pending: false,
            cursor: (-1, -1),
            backdrop: backdrop_color(settings),
            announcer: crate::a11y::ThrottledAnnouncer::default_overlay(),
            query_cache: hit::WindowQueryCache::new(),
            shortcut_mode: settings.single_key_shortcut_mode(),
        });

        // Tips master switch: TipsOnWindows (fsc.db default true). F1
        // flips the session copy; the original mutates the persisted
        // settings (spec 03 §11.15), which we cannot do from here.
        let tips_master = settings.tips_on_windows.unwrap_or(true);
        if tips_master {
            ov.panel = Panel::Tips;
        }

        WOV.with(|cell| {
            *cell.get() = Some(ov);
        });

        let ran = create_and_run();

        let box_ = WOV.with(|cell| (*cell.get()).take());
        match box_ {
            Some(mut ov) => {
                let r = ov.result.take();
                destroy_resources(&mut ov);
                if ran {
                    r
                } else {
                    None
                }
            }
            None => None,
        }
    }
}

unsafe fn destroy_resources(ov: &mut Overlay) {
    ov.announcer.detach();
    if !ov.tips_font.is_null() {
        DeleteObject(ov.tips_font as _);
    }
    if !ov.work_dc.is_null() {
        DeleteDC(ov.work_dc);
    }
    if !ov.work_hbmp.is_null() {
        DeleteObject(ov.work_hbmp as _);
    }
    // WindowItem's Drop frees each region; clearing the Vec drops the
    // items, so deleting the handles here would double-free them.
    ov.marked.clear();
}

fn create_and_run() -> bool {
    unsafe {
        let class_name = crate::i18n::wide_nul("FSCaptureWindowOverlay");
        let title_str = crate::i18n::t("cmd.window_object");
        let title = crate::i18n::wide_nul(title_str);
        let hinstance =
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(std::ptr::null());

        let wc = WNDCLASSEXW {
            cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExW(&wc) == 0 && windows_sys::Win32::Foundation::GetLastError() != 1410 {
            crate::capture::note_capture_failure("register overlay window class failed");
            return false;
        }

        let d = with(|o| o.desktop).expect("overlay missing");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            d.left,
            d.top,
            d.width,
            d.height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            crate::capture::note_capture_failure("create overlay window failed");
            return false;
        }
        with(|o| {
            o.hwnd = hwnd;
            o.announcer.attach(hwnd);
        })
        .expect("overlay missing");
        crate::a11y::register_live_window(
            hwnd,
            title_str,
            "capture.window",
            crate::a11y::LiveSetting::Polite,
        );

        // Build the window grid while the overlay is still hidden
        // (spec 03 §3.4): once shown, WindowFromPoint returns us at
        // every point and hover would never highlight anything.
        with(|o| o.grid = WindowGrid::build(o.desktop, o.hwnd, &mut o.query_cache))
            .expect("overlay missing");

        // Hand cursor over the overlay (spec 03 §12: crHandPoint).
        let hand = LoadCursorA(
            std::ptr::null_mut(),
            windows_sys::Win32::UI::WindowsAndMessaging::OCR_HAND as *const u8,
        );
        if !hand.is_null() {
            SetCursor(hand);
        }

        windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(
            hwnd,
            windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOW,
        );
        // Event-driven foreground activation with bounded wait and message pump.
        force_foreground(hwnd, false, || with(|o| o.done).unwrap_or(false));

        with(|o| o.activated = true).expect("overlay missing");

        if std::env::var_os("FSC_RS_TRACE").is_some() {
            let fg = windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
            let corner = WindowFromPoint(POINT {
                x: d.left + 5,
                y: d.top + 5,
            });
            println!(
                "[wov] created hwnd={hwnd:?} fg={fg:?} corner={corner:?} desktop={}x{}@({},{})",
                d.width, d.height, d.left, d.top
            );
        }

        // Prime the hover at the current cursor position.
        {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            with(|ov| update_hover(ov, pt.x, pt.y));
        }

        let mut msg = mem::zeroed();
        loop {
            if with(|o| o.done).unwrap_or(false) {
                break;
            }
            let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
            if r <= 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if with(|o| o.done).unwrap_or(false) {
                break;
            }
        }
        DestroyWindow(hwnd);
        true
    }
}

// --- hover / pick ---------------------------------------------------------

/// Collect the parent chain starting at `start` up to its top-level root
/// window (`GA_ROOT`). Stops before the desktop window, our own windows, or
/// any cycle.
unsafe fn ancestor_chain(cache: &mut hit::WindowQueryCache, start: HWND) -> Vec<HWND> {
    let mut chain = vec![start];
    let root = GetAncestor(start, GA_ROOT);
    let desktop = GetDesktopWindow();
    let mut cur = start;
    for _ in 0..32 {
        if !root.is_null() && cur == root {
            break;
        }
        let parent = GetAncestor(cur, GA_PARENT);
        if parent.is_null()
            || parent == cur
            || parent == desktop
            || cache.is_own_process(parent)
            || chain.contains(&parent)
        {
            break;
        }
        let (rect, _) = cache.visible_bounds(parent);
        if rect.right > rect.left && rect.bottom > rect.top {
            chain.push(parent);
        }
        cur = parent;
    }
    chain
}

fn clamp_depth_step(current: usize, max_depth: usize, delta: i32) -> usize {
    if delta > 0 {
        current.saturating_add(1).min(max_depth)
    } else if delta < 0 {
        current.saturating_sub(1)
    } else {
        current.min(max_depth)
    }
}

/// Map parent-escalation keys (`PageUp`/`[` -> +1, `PageDown`/`]` -> -1) to the
/// same signed delta used by `WM_MOUSEWHEEL`.
#[cfg(test)]
fn depth_delta_for_key(vk: u16) -> Option<i32> {
    depth_delta_for_key_with_mode(
        vk,
        false,
        false,
        crate::config::SingleKeyShortcutMode::Enabled,
    )
}

/// Map parent-escalation keys (`PageUp`/`PageDown` always without Alt;
/// `[` and `]` gated by `SingleKeyShortcutMode`).
fn depth_delta_for_key_with_mode(
    vk: u16,
    ctrl: bool,
    alt: bool,
    mode: crate::config::SingleKeyShortcutMode,
) -> Option<i32> {
    if vk == VK_PRIOR && !alt {
        Some(1)
    } else if vk == VK_NEXT && !alt {
        Some(-1)
    } else if vk == VK_OEM_4 && a11y::single_key_shortcut_allowed(mode, ctrl, alt) {
        Some(1)
    } else if vk == VK_OEM_6 && a11y::single_key_shortcut_allowed(mode, ctrl, alt) {
        Some(-1)
    } else {
        None
    }
}

/// Deduplicate non-empty window handles in grid scan order for Tab cycling.
#[cfg(test)]
fn unique_grid_targets<T: Copy + PartialEq>(grid: &[Option<T>]) -> Vec<T> {
    let mut out = Vec::new();
    for item in grid.iter().flatten() {
        if !out.contains(item) {
            out.push(*item);
        }
    }
    out
}

/// Compute the next index when cycling through `len` targets with Tab / Shift+Tab.
fn next_cycle_index(len: usize, current: Option<usize>, backward: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match (current, backward) {
        (None, false) => 0,
        (None, true) => len - 1,
        (Some(idx), false) => (idx + 1) % len,
        (Some(idx), true) => (idx + len - 1) % len,
    })
}

/// Update the hovered item at a screen position (spec 03 §4
/// PaintBox1MouseMove). Resets the wheel-escalated parent depth only when the
/// underlying grid hit changes.
unsafe fn update_hover(ov: &mut Overlay, sx: i32, sy: i32) {
    if !ov.activated || ov.done {
        return;
    }
    // Shift preview suppresses input (spec 03 §11.12).
    if ov.shift_preview {
        return;
    }
    let base_hwnd = ov.grid.hwnd_at(ov.desktop, sx, sy);

    if base_hwnd == ov.hover_base {
        ov.cursor = (sx, sy);
        return;
    }

    let next = base_hwnd.and_then(|h| ov.query_cache.item_for(h));
    drop(ov.hovered.take());
    ov.hover_base = base_hwnd;
    ov.hover_depth = 0;
    ov.hovered = next;
    ov.cursor = (sx, sy);
    if let Some(item) = ov.hovered.as_ref() {
        let title = a11y::window_title(item.hwnd);
        ov.announcer.announce(&title);
    }
    // Panel follows the cursor's monitor, on the side opposite the
    // cursor (spec 03 §4 FUN_006b21c8).
    place_panel(ov, sx, sy);
    repaint(ov);
    announce_hovered(ov);
}

unsafe fn announce_hovered(ov: &mut Overlay) {
    let Some(item) = ov.hovered.as_ref() else {
        return;
    };
    let mut buf = [0u16; 128];
    let len = GetWindowTextW(item.hwnd, buf.as_mut_ptr(), buf.len() as i32);
    let name = if len > 0 {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        crate::i18n::t("a11y.unnamed_window").to_string()
    };
    let w = (item.rect.right - item.rect.left).max(0);
    let h = (item.rect.bottom - item.rect.top).max(0);
    let text = crate::i18n::t("a11y.window_hover")
        .replace("{name}", &name)
        .replace("{w}", &w.to_string())
        .replace("{h}", &h.to_string());
    ov.announcer
        .announce_if_ready(ov.hwnd, &text, "capture.window.hover");
}

/// Step up/down the parent window chain so users can expand a child-control
/// pick (e.g. Explorer's file list) up to the full window via mouse wheel or
/// keyboard (`PageUp`/`PageDown` or `[`/`]`).
unsafe fn step_hover_depth(ov: &mut Overlay, delta: i32, immediate_announce: bool) -> bool {
    if !ov.activated || ov.done || ov.shift_preview {
        return false;
    }
    let Some(base) = ov.hover_base else {
        return false;
    };
    let chain = ancestor_chain(&mut ov.query_cache, base);
    if chain.len() <= 1 {
        return false;
    }
    let max_depth = chain.len() - 1;
    let next_depth = clamp_depth_step(ov.hover_depth, max_depth, delta);
    if next_depth == ov.hover_depth {
        return false;
    }
    let target = chain[next_depth];
    let Some(item) = ov.query_cache.item_for(target) else {
        return false;
    };
    let title = a11y::window_title(target);
    let msg = a11y::format_window_depth_status(next_depth, chain.len(), &title);
    drop(ov.hovered.take());
    ov.hover_depth = next_depth;
    ov.hovered = Some(item);
    if immediate_announce {
        ov.announcer.announce_immediate(&msg);
    } else {
        ov.announcer.announce(&msg);
    }
    repaint(ov);
    true
}

/// Step up/down the parent window chain on mouse wheel.
unsafe fn handle_wheel(ov: &mut Overlay, delta: i32) {
    step_hover_depth(ov, delta, false);
}

/// Cycle hovered window target across unique entries in `ov.grid` (Tab / Shift+Tab).
unsafe fn cycle_hover_target(ov: &mut Overlay, backward: bool) {
    if !ov.activated || ov.done {
        return;
    }
    let targets = ov.grid.unique_targets();
    let cur = ov
        .hover_base
        .and_then(|h| targets.iter().position(|t| *t == h));
    let Some(next_idx) = next_cycle_index(targets.len(), cur, backward) else {
        return;
    };
    let target = targets[next_idx];
    let Some(item) = ov.query_cache.item_for(target) else {
        return;
    };
    let cx = (item.rect.left + item.rect.right) / 2;
    let cy = (item.rect.top + item.rect.bottom) / 2;
    let (nx, ny) = a11y::clamp_point_to_desktop(cx, cy, ov.desktop);
    let title = a11y::window_title(target);
    drop(ov.hovered.take());
    ov.hover_base = Some(target);
    ov.hover_depth = 0;
    ov.hovered = Some(item);
    ov.cursor = (nx, ny);
    SetCursorPos(nx, ny);
    ov.announcer.announce_immediate(&format!(
        "Target {} of {}: {title}",
        next_idx + 1,
        targets.len()
    ));
    place_panel(ov, nx, ny);
    repaint(ov);
}

/// Mark the currently hovered (possibly parent-escalated) window for multi-select.
unsafe fn mark_hovered_target(ov: &mut Overlay) {
    if !ov.activated || ov.done || ov.shift_preview {
        return;
    }
    let Some(hwnd) = ov.hovered.as_ref().map(|h| h.hwnd) else {
        return;
    };
    if !ov.marked.iter().any(|m| m.hwnd == hwnd) {
        if let Some(item) = ov.query_cache.item_for(hwnd) {
            ov.marked.push(item);
            ov.multi = true;
            let title = a11y::window_title(hwnd);
            ov.announcer
                .announce_immediate(&format!("Marked {title} ({} selected)", ov.marked.len()));
        }
    }
    repaint(ov);
    announce_hovered(ov);
}

/// Place the panel near the cursor, on the opposite side of the screen
/// half, avoiding the cursor rect (spec 03 §4, offset ~Scale(50)).
unsafe fn place_panel(ov: &mut Overlay, sx: i32, sy: i32) {
    let (entries, localized) = match ov.panel {
        Panel::Tips => (&TIPS_LINE_KEYS[..], true),
        Panel::Info => (&INFO_LINES[..], false),
        Panel::None => {
            ov.panel_rect = None;
            return;
        }
    };
    let mon = monitor_at(sx, sy);
    if mon.index < 0 {
        ov.panel_rect = None;
        return;
    }
    let active_dpi = monitor_dpi_at(sx, sy);
    if active_dpi != ov.dpi {
        ov.dpi = active_dpi;
        ov.frame_extra = if active_dpi >= 144 { 1 } else { 0 };
        let new_font = crate::win32_gdi::create_dpi_font(active_dpi, 11, 400, b"Tahoma\0");
        if !new_font.is_null() {
            if !ov.tips_font.is_null() {
                DeleteObject(ov.tips_font as _);
            }
            ov.tips_font = new_font;
        }
    }
    let lines: Vec<&str> = entries
        .iter()
        .map(|&entry| {
            if localized {
                crate::i18n::t(entry)
            } else {
                entry
            }
        })
        .collect();
    let (measured_w, line_h) = measure_tip_lines(ov.work_dc, ov.tips_font, &lines, ov.dpi);
    let layout = compute_tip_box_layout(
        (sx, sy),
        &mon,
        PANEL_W,
        PANEL_H,
        measured_w,
        line_h,
        lines.len(),
        ov.dpi,
    );
    ov.panel_rect = Some((
        layout.left - ov.desktop.left,
        layout.top - ov.desktop.top,
        layout,
    ));
}

// --- repaint (spec 03 §4 FUN_006b1ac4) ------------------------------------

unsafe fn repaint(ov: &mut Overlay) {
    if ov.done || ov.hwnd.is_null() {
        return;
    }
    let dc = GetDC(ov.hwnd);
    if dc.is_null() {
        return;
    }
    repaint_on_dc(ov, dc);
    ReleaseDC(ov.hwnd, dc);
}

unsafe fn repaint_on_dc(ov: &mut Overlay, dc: HDC) {
    if ov.done || ov.hwnd.is_null() || dc.is_null() {
        return;
    }

    // 1. Base layer.
    if ov.shift_preview {
        // White page (spec 03 §4 case 3): only what will be captured is
        // restored in true pixels below.
        fill_rect_client(ov, dc, 0xffffff);
    } else {
        blit_full_from_work(ov, dc);
    }

    // 2. Marked set / hovered window content.
    if ov.shift_preview {
        // Restore the hovered window (single mode) or the marked set in true pixels.
        if ov.multi {
            for item in ov.marked.iter() {
                blit_region_clipped(ov, dc, item.region, item.rect, SRCCOPY);
            }
        } else if let Some(item) = ov.hovered.as_ref() {
            blit_region_clipped(ov, dc, item.region, item.rect, SRCCOPY);
        }
    } else if ov.multi {
        // Photo-negative for the marked set (spec 03 §4 case 4).
        for item in ov.marked.iter() {
            blit_region_clipped(ov, dc, item.region, item.rect, NOTSRCCOPY);
        }
    }

    // 3. Red frame on the hovered window (spec 03 §4 step 5: only when
    //    not in shift preview and an item is hovered).
    if !ov.shift_preview {
        if let Some(item) = ov.hovered.as_ref() {
            let width = ov.frame_extra + 4;
            let brush = CreateSolidBrush(0x000000FF); // clRed COLORREF
            let client_rgn = clone_region_to_client(item.region, ov.desktop);
            FrameRgn(dc, client_rgn, brush, width, width);
            DeleteObject(client_rgn as _);
            DeleteObject(brush as _);
        }
    }

    // 4. Tips panel.
    if let Some((px, py, layout)) = ov.panel_rect {
        draw_panel(ov, dc, px, py, layout);
    }

    // Multi-select drives a self-rearming 10 fps refresh (spec 03 §7):
    // a real WM_PAINT re-arms the timer; the timer triggers WM_FSC_REFRESH
    // which repaints. The dance mirrors disable -> interval 100 -> enable.
    if ov.multi {
        arm_refresh(ov);
    }
}

unsafe fn fill_rect_client(ov: &Overlay, dc: HDC, color: u32) {
    let brush = CreateSolidBrush(color);
    let rc = RECT {
        left: 0,
        top: 0,
        right: ov.desktop.width,
        bottom: ov.desktop.height,
    };
    windows_sys::Win32::Graphics::Gdi::FillRect(dc, &rc, brush);
    DeleteObject(brush as _);
}

/// Copy the whole work DIB to the window.
unsafe fn blit_full_from_work(ov: &Overlay, dc: HDC) {
    const STRIP_ROWS: i32 = 256;
    let mut y = 0;
    while y < ov.desktop.height {
        let h = STRIP_ROWS.min(ov.desktop.height - y);
        BitBlt(dc, 0, y, ov.desktop.width, h, ov.work_dc, 0, y, SRCCOPY);
        y += h;
    }
}

/// Blit the frozen snapshot clipped to a window region (spec 03 §4/§8).
/// `rop` selects SRCCOPY (true pixels) or NOTSRCCOPY (photo-negative).
unsafe fn blit_region_clipped(ov: &Overlay, dc: HDC, region: HRGN, rect: RECT, rop: u32) {
    let client_rgn = clone_region_to_client(region, ov.desktop);
    SelectClipRgn(dc, client_rgn);
    // Snapshot coords -> window client coords: the window covers the
    // virtual desktop at its origin, so client = screen - desktop origin.
    let cx = rect.left - ov.desktop.left;
    let cy = rect.top - ov.desktop.top;
    let cw = rect.right - rect.left;
    let ch = rect.bottom - rect.top;
    if cw > 0 && ch > 0 {
        BitBlt(dc, cx, cy, cw, ch, ov.work_dc, cx, cy, rop);
    }
    SelectClipRgn(dc, std::ptr::null_mut());
    DeleteObject(client_rgn as _);
}

/// Draw the steel-blue tips/info panel (spec 03 §2.1).
unsafe fn draw_panel(ov: &Overlay, dc: HDC, px: i32, py: i32, layout: TipBoxLayout) {
    let pw = layout.width;
    let ph = layout.height;
    let brush = CreateSolidBrush(PANEL_COLOR);
    let rc = RECT {
        left: px,
        top: py,
        right: px + pw,
        bottom: py + ph,
    };
    windows_sys::Win32::Graphics::Gdi::FillRect(dc, &rc, brush);
    // Lowered bevel: dark top/left, light bottom/right (2 px, DFM bevels).
    let dark = CreatePen(PS_SOLID, 2, 0x00333333);
    let light = CreatePen(PS_SOLID, 2, 0x00FFFFFF);
    let old_pen = SelectObject(dc, dark as _);
    windows_sys::Win32::Graphics::Gdi::MoveToEx(dc, px, py + ph - 1, std::ptr::null_mut());
    windows_sys::Win32::Graphics::Gdi::LineTo(dc, px, py);
    windows_sys::Win32::Graphics::Gdi::LineTo(dc, px + pw - 1, py);
    SelectObject(dc, light as _);
    windows_sys::Win32::Graphics::Gdi::MoveToEx(dc, px + pw - 1, py, std::ptr::null_mut());
    windows_sys::Win32::Graphics::Gdi::LineTo(dc, px + pw - 1, py + ph - 1);
    windows_sys::Win32::Graphics::Gdi::LineTo(dc, px, py + ph - 1);
    SelectObject(dc, old_pen);
    DeleteObject(dark as _);
    DeleteObject(light as _);
    DeleteObject(brush as _);

    let (lines, localized) = match ov.panel {
        Panel::Tips => (&TIPS_LINE_KEYS[..], true),
        Panel::Info => (&INFO_LINES[..], false),
        Panel::None => return,
    };
    let old_font = SelectObject(dc, ov.tips_font as _);
    let old_text = windows_sys::Win32::Graphics::Gdi::SetTextColor(dc, 0x00FFFFFF); // clWhite
    let old_bk = windows_sys::Win32::Graphics::Gdi::SetBkMode(dc, 1 /* TRANSPARENT */);
    let clip_rc = RECT {
        left: px + 2,
        top: py + 2,
        right: (px + pw - 2).max(px + 2),
        bottom: (py + ph - 2).max(py + 2),
    };
    for (i, &entry) in lines.iter().enumerate() {
        let text = if localized {
            crate::i18n::t(entry)
        } else {
            entry
        };
        draw_tip_line_clipped(
            dc,
            px + layout.pad_x,
            py + layout.pad_y + i as i32 * layout.line_h,
            &clip_rc,
            text,
        );
    }
    windows_sys::Win32::Graphics::Gdi::SetBkMode(dc, old_bk);
    windows_sys::Win32::Graphics::Gdi::SetTextColor(dc, old_text);
    SelectObject(dc, old_font);
}

/// Self-rearming 10 fps refresh for multi-select (spec 03 §7): the
/// handler disables the timer, posts a repaint, and the repaint re-arms.
unsafe fn arm_refresh(ov: &mut Overlay) {
    if ov.refresh_pending {
        return;
    }
    ov.refresh_pending = true;
    SetTimer(ov.hwnd, 1, 100, None);
}

// --- accept (spec 03 §5/§8) ------------------------------------------------

/// Validated 24-bpp top-down DIB copy geometry (4-byte-aligned source stride
/// into tightly packed 3-byte-per-pixel destination buffer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DibCopyLayout {
    width: i32,
    height: i32,
    row_bytes: usize,
    dib_stride: usize,
    dst_len: usize,
    src_len: usize,
}

impl DibCopyLayout {
    fn for_24bpp(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let w = usize::try_from(width).ok()?;
        let h = usize::try_from(height).ok()?;
        let row_bytes = w.checked_mul(3)?;
        let dib_stride = row_bytes.checked_add(3)? & !3;
        let dst_len = row_bytes.checked_mul(h)?;
        let src_len = dib_stride.checked_mul(h)?;
        Some(Self {
            width,
            height,
            row_bytes,
            dib_stride,
            dst_len,
            src_len,
        })
    }
}

/// Validated, desktop-clamped 24-bpp crop geometry from the frozen virtual
/// desktop DIB into a tightly packed BGR `CaptureResult` buffer.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DesktopCrop24 {
    screen_left: i32,
    screen_top: i32,
    width: i32,
    height: i32,
    src_x_bytes: usize,
    src_y: usize,
    row_bytes: usize,
    dst_len: usize,
}

/// Clamp an inclusive screen-space rectangle `(l, t, r, b)` against the
/// virtual desktop DIB bounds and validate every offset against `src_stride`.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn clamp_desktop_crop_24bpp(
    l: i32,
    t: i32,
    r: i32,
    b: i32,
    desktop_left: i32,
    desktop_top: i32,
    desktop_w: i32,
    desktop_h: i32,
    src_stride: usize,
) -> Option<DesktopCrop24> {
    if desktop_w <= 0 || desktop_h <= 0 || r < l || b < t {
        return None;
    }
    let rel_l = l.checked_sub(desktop_left)?;
    let rel_t = t.checked_sub(desktop_top)?;
    let rel_r = r.checked_sub(desktop_left)?;
    let rel_b = b.checked_sub(desktop_top)?;
    let max_x = desktop_w - 1;
    let max_y = desktop_h - 1;
    if rel_r < 0 || rel_b < 0 || rel_l > max_x || rel_t > max_y {
        return None;
    }
    let cl = rel_l.clamp(0, max_x);
    let ct = rel_t.clamp(0, max_y);
    let cr = rel_r.clamp(0, max_x);
    let cb = rel_b.clamp(0, max_y);
    if cr < cl || cb < ct {
        return None;
    }
    let w = cr.checked_sub(cl)?.checked_add(1)?;
    let h = cb.checked_sub(ct)?.checked_add(1)?;
    let w_us = usize::try_from(w).ok()?;
    let h_us = usize::try_from(h).ok()?;
    let src_x = usize::try_from(cl).ok()?;
    let src_y = usize::try_from(ct).ok()?;
    let desk_h_us = usize::try_from(desktop_h).ok()?;
    let src_x_bytes = src_x.checked_mul(3)?;
    let row_bytes = w_us.checked_mul(3)?;
    let row_end = src_x_bytes.checked_add(row_bytes)?;
    if row_end > src_stride {
        return None;
    }
    let src_total = desk_h_us.checked_mul(src_stride)?;
    let last_row = src_y.checked_add(h_us)?.checked_sub(1)?;
    if last_row.checked_mul(src_stride)?.checked_add(row_end)? > src_total {
        return None;
    }
    let dst_len = row_bytes.checked_mul(h_us)?;
    Some(DesktopCrop24 {
        screen_left: desktop_left.checked_add(cl)?,
        screen_top: desktop_top.checked_add(ct)?,
        width: w,
        height: h,
        src_x_bytes,
        src_y,
        row_bytes,
        dst_len,
    })
}

/// Single-window accept: crop the hovered window's rect from the frozen
/// snapshot, clipped to its region; backdrop fills the clipped-away area
/// (spec 03 §8.1). The pixels always come from the snapshot — occlusion
/// is baked in, PrintWindow never appears.
unsafe fn accept_single(ov: &mut Overlay, backdrop: u32) {
    let Some(item) = ov.hovered.as_ref() else {
        return;
    };
    let (l, t, r, b) = item.inclusive();
    let Some(w) = r.checked_sub(l).and_then(|d| d.checked_add(1)) else {
        return;
    };
    let Some(h) = b.checked_sub(t).and_then(|d| d.checked_add(1)) else {
        return;
    };
    if w <= 0 || h <= 0 {
        return;
    }
    // The work DIB covers the virtual desktop; index by screen - origin.
    let (Some(dl), Some(dt), Some(dr), Some(db)) = (
        l.checked_sub(ov.desktop.left),
        t.checked_sub(ov.desktop.top),
        r.checked_sub(ov.desktop.left),
        b.checked_sub(ov.desktop.top),
    ) else {
        return;
    };
    let stride = ov.work_stride;

    // For a plain rect region the crop is a straight memcopy: skip the
    // temp DIB entirely (the common case). Clamp to the desktop DIB bounds so
    // partially off-screen windows never read out of bounds.
    if item.kind == crate::capture::hit::ShapeKind::Rect {
        if ov.work_bits.is_null() {
            return;
        }
        let Some(buf_len) = crate::capture::dib_copy::dib_byte_len(stride, ov.desktop.height)
        else {
            return;
        };
        let work_slice = std::slice::from_raw_parts(ov.work_bits as *const u8, buf_len);
        let Some((clamped, pixels)) = crate::capture::dib_copy::crop_dib_rect_24(
            work_slice,
            stride,
            ov.desktop.width,
            ov.desktop.height,
            dl,
            dt,
            dr,
            db,
        ) else {
            return;
        };
        let (Some(screen_left), Some(screen_top)) = (
            ov.desktop.left.checked_add(clamped.l),
            ov.desktop.top.checked_add(clamped.t),
        ) else {
            return;
        };
        ov.result = Some(CaptureResult {
            left: screen_left,
            top: screen_top,
            width: clamped.width(),
            height: clamped.height(),
            pixels,
            output_override: Default::default(),
        });
        return;
    }

    // Irregular region: render into a temp DIB pre-filled with the
    // backdrop, clipped to the region (spec 03 §8.1 step 7).
    let Some(layout) = DibCopyLayout::for_24bpp(w, h) else {
        return;
    };
    let mut pixels = vec![0u8; layout.dst_len];
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: layout.width,
            biHeight: -layout.height,
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB,
            ..Default::default()
        },
        bmiColors: [windows_sys::Win32::Graphics::Gdi::RGBQUAD::default(); 1],
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let hdc_ref = GetDC(std::ptr::null_mut());
    let hbmp = CreateDIBSection(
        hdc_ref,
        &bmi,
        DIB_RGB_COLORS,
        &mut bits,
        std::ptr::null_mut(),
        0,
    );
    if !hdc_ref.is_null() {
        ReleaseDC(std::ptr::null_mut(), hdc_ref);
    }
    if hbmp.is_null() || bits.is_null() {
        if !hbmp.is_null() {
            DeleteObject(hbmp as _);
        }
        return;
    }
    let tdc = CreateCompatibleDC(std::ptr::null_mut());
    if tdc.is_null() {
        DeleteObject(hbmp as _);
        return;
    }
    SelectObject(tdc, hbmp as _);
    // Fill with the backdrop first (COLORREF -> BGR bytes).
    let bbrush = CreateSolidBrush(backdrop);
    let rc = RECT {
        left: 0,
        top: 0,
        right: layout.width,
        bottom: layout.height,
    };
    windows_sys::Win32::Graphics::Gdi::FillRect(tdc, &rc, bbrush);
    DeleteObject(bbrush as _);
    // Clone the region and offset it so the window lands at the temp's
    // (0,0); OffsetRgn is destructive, so clone with CombineRgn first.
    // CombineRgn returns the region type, not a new handle: the dst
    // handle is the clone.
    let tmp = windows_sys::Win32::Graphics::Gdi::CreateRectRgn(0, 0, 0, 0);
    windows_sys::Win32::Graphics::Gdi::CombineRgn(
        tmp,
        item.region,
        std::ptr::null_mut(),
        windows_sys::Win32::Graphics::Gdi::RGN_COPY,
    );
    OffsetRgn(tmp, -l, -t);
    SelectClipRgn(tdc, tmp);
    BitBlt(
        tdc,
        0,
        0,
        layout.width,
        layout.height,
        ov.work_dc,
        dl,
        dt,
        SRCCOPY,
    );
    SelectClipRgn(tdc, std::ptr::null_mut());
    DeleteObject(tmp as _);
    debug_assert!(layout.dib_stride * layout.height as usize <= layout.src_len);
    for row in 0..layout.height as usize {
        std::ptr::copy_nonoverlapping(
            (bits as *const u8).add(row * layout.dib_stride),
            pixels.as_mut_ptr().add(row * layout.row_bytes),
            layout.row_bytes,
        );
    }
    DeleteDC(tdc);
    DeleteObject(hbmp as _);
    ov.result = Some(CaptureResult {
        left: l,
        top: t,
        width: layout.width,
        height: layout.height,
        pixels,
        output_override: Default::default(),
    });
}

/// Backdrop colour for clipped-away areas (spec 03 §8.1 step 6): white
/// unless UseEffects is on and at least one effect flag is set, in
/// which case RGB(0x11,0x4D,0xB1). The three effect flags at code
/// +0x382/+0x390/+0x39c are unnamed in the schema (spec 03 §10, C); we
/// gate on UseEffects + use_drop_shadow as the closest named analogue [U].
fn backdrop_color(settings: &ProgramSettings) -> u32 {
    let use_effects = settings.use_effects.unwrap_or(false);
    let shadow = settings.use_drop_shadow.unwrap_or(false);
    if use_effects && shadow {
        // COLORREF for RGB(0x11,0x4D,0xB1) = B<<16 | G<<8 | R.
        0x00B14D11
    } else {
        0x00FFFFFF // white
    }
}

/// Headless window capture (test hook): freeze the desktop, capture the
/// window `hwnd` (or pick the window under `pt` when hwnd is null), run
/// the same accept path the overlay uses, and return the result. No
/// overlay window, no message loop.
///
/// This exercises the pick -> crop -> pixels chain without depending on
/// cursor injection, which this machine's input stack makes unreliable.
pub fn capture_at(pt: POINT, hwnd: HWND, settings: &ProgramSettings) -> Option<CaptureResult> {
    let include_cursor = settings.display_mouse_cursor.unwrap_or(false);
    let frozen = FrozenDesktop::grab(include_cursor)?;
    let desktop = frozen.rect;

    unsafe {
        let work_dib =
            crate::win32_gdi::DibSection::new_24_top_down(desktop.width, desktop.height)?;
        let stride = work_dib.stride();
        work_dib.copy_rows_from(frozen.bits, frozen.stride);
        let (hbmp, work_dc, work_bits) = work_dib.into_raw();

        let item = if hwnd.is_null() {
            hit::pick(pt)?
        } else {
            hit::item_for(hwnd)?
        };
        if std::env::var_os("FSC_RS_TRACE").is_some() {
            println!(
                "[wov] pick hwnd={:?} rect=({},{})-({},{}) dwm={} kind={:?}",
                item.hwnd,
                item.rect.left,
                item.rect.top,
                item.rect.right,
                item.rect.bottom,
                item.dwm,
                item.kind
            );
        }
        let backdrop = backdrop_color(settings);
        let result: Option<CaptureResult>;
        {
            // Reuse accept_single's crop logic through a minimal overlay
            // stub: it only reads the fields we fill here.
            let mut stub = Overlay {
                desktop,
                work_bits,
                work_stride: stride,
                work_hbmp: hbmp,
                work_dc,
                hwnd: std::ptr::null_mut(),
                dpi: screen_dpi(),
                frame_extra: 0,
                activated: true,
                hovered: Some(item),
                hover_base: None,
                hover_depth: 0,
                grid: WindowGrid::new(),
                marked: Vec::new(),
                multi: false,
                shortcut_mode: settings.single_key_shortcut_mode(),
                shift_preview: false,
                panel_before_shift: Panel::None,
                panel: Panel::None,
                panel_rect: None,
                tips_font: std::ptr::null_mut(),
                result: None,
                done: false,
                refresh_pending: false,
                cursor: (-1, -1),
                backdrop,
                announcer: crate::a11y::ThrottledAnnouncer::default_overlay(),
                query_cache: hit::WindowQueryCache::new(),
            };
            accept_single(&mut stub, backdrop);
            result = stub.result.take();
            stub.marked.clear();
        }
        // Clean up the work resources (the stub borrowed them).
        DeleteDC(work_dc);
        DeleteObject(hbmp as _);
        result
    }
}

/// Multi-select composite accept (spec 03 §5 func_006b2ae0): one image
/// of the union rect, windows cut out by their regions at their original
/// relative positions, backdrop in the gaps.
unsafe fn accept_multi(ov: &mut Overlay) {
    if ov.marked.is_empty() {
        return;
    }
    // Union rect over the marked items (screen coords, exclusive).
    let mut ul = i32::MAX;
    let mut ut = i32::MAX;
    let mut ur = i32::MIN;
    let mut ub = i32::MIN;
    for item in ov.marked.iter() {
        ul = ul.min(item.rect.left);
        ut = ut.min(item.rect.top);
        ur = ur.max(item.rect.right);
        ub = ub.max(item.rect.bottom);
    }
    if ur <= ul || ub <= ut {
        return;
    }
    let (Some(w), Some(h)) = (ur.checked_sub(ul), ub.checked_sub(ut)) else {
        return;
    };
    let Some(layout) = DibCopyLayout::for_24bpp(w, h) else {
        return;
    };
    let mut pixels = vec![0u8; layout.dst_len];
    let backdrop = ov.backdrop;

    // Temp DIB at the union size; pre-fill with backdrop, then clip each
    // region and blit.
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: layout.width,
            biHeight: -layout.height,
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB,
            ..Default::default()
        },
        bmiColors: [windows_sys::Win32::Graphics::Gdi::RGBQUAD::default(); 1],
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let hdc_ref = GetDC(std::ptr::null_mut());
    let hbmp = CreateDIBSection(
        hdc_ref,
        &bmi,
        DIB_RGB_COLORS,
        &mut bits,
        std::ptr::null_mut(),
        0,
    );
    if !hdc_ref.is_null() {
        ReleaseDC(std::ptr::null_mut(), hdc_ref);
    }
    if hbmp.is_null() || bits.is_null() {
        if !hbmp.is_null() {
            DeleteObject(hbmp as _);
        }
        return;
    }
    let tdc = CreateCompatibleDC(std::ptr::null_mut());
    if tdc.is_null() {
        DeleteObject(hbmp as _);
        return;
    }
    SelectObject(tdc, hbmp as _);
    let bbrush = CreateSolidBrush(backdrop);
    let rc = RECT {
        left: 0,
        top: 0,
        right: layout.width,
        bottom: layout.height,
    };
    windows_sys::Win32::Graphics::Gdi::FillRect(tdc, &rc, bbrush);
    DeleteObject(bbrush as _);
    let (Some(dl), Some(dt)) = (
        ul.checked_sub(ov.desktop.left),
        ut.checked_sub(ov.desktop.top),
    ) else {
        DeleteDC(tdc);
        DeleteObject(hbmp as _);
        return;
    };
    for item in ov.marked.iter().take(50) {
        // Clone the region and offset it into the temp image. The dst
        // handle is the clone (CombineRgn returns the region type).
        let tmp = windows_sys::Win32::Graphics::Gdi::CreateRectRgn(0, 0, 0, 0);
        windows_sys::Win32::Graphics::Gdi::CombineRgn(
            tmp,
            item.region,
            std::ptr::null_mut(),
            windows_sys::Win32::Graphics::Gdi::RGN_COPY,
        );
        OffsetRgn(tmp, -ul, -ut);
        SelectClipRgn(tdc, tmp);
        BitBlt(
            tdc,
            0,
            0,
            layout.width,
            layout.height,
            ov.work_dc,
            dl,
            dt,
            SRCCOPY,
        );
        SelectClipRgn(tdc, std::ptr::null_mut());
        DeleteObject(tmp as _);
    }
    // Copy the temp DIB back.
    debug_assert!(layout.dib_stride * layout.height as usize <= layout.src_len);
    for row in 0..layout.height as usize {
        std::ptr::copy_nonoverlapping(
            (bits as *const u8).add(row * layout.dib_stride),
            pixels.as_mut_ptr().add(row * layout.row_bytes),
            layout.row_bytes,
        );
    }
    DeleteDC(tdc);
    DeleteObject(hbmp as _);

    ov.result = Some(CaptureResult {
        left: ul,
        top: ut,
        width: layout.width,
        height: layout.height,
        pixels,
        output_override: Default::default(),
    });
}

// --- window procedure ------------------------------------------------------

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    if msg == WM_GETOBJECT {
        if let Some(lr) = crate::a11y::handle_wm_getobject(hwnd, wp, lp) {
            return lr;
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let Some(()) = with(|_| ()) else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    if std::env::var_os("FSC_RS_TRACE").is_some() && msg != WM_PAINT {
        println!("[wov] msg {msg:#x} wp={wp} lp={lp}");
    }
    match msg {
        WM_PAINT => {
            let mut ps = mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            with(|ov| repaint_on_dc(ov, hdc));
            EndPaint(hwnd, &ps);
            0
        }
        WM_MOUSEMOVE => {
            let mut sp = POINT { x: 0, y: 0 };
            GetCursorPos(&mut sp);
            with(|ov| update_hover(ov, sp.x, sp.y));
            0
        }
        WM_LBUTTONUP => {
            let mut sp = POINT { x: 0, y: 0 };
            GetCursorPos(&mut sp);
            let destroy = with(|ov| handle_left_up(ov, sp.x, sp.y)).unwrap_or(false);
            if destroy {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_RBUTTONUP => {
            // Right-click cancels, no prompt (spec 03 §11.13).
            with(|ov| {
                ov.result = None;
                ov.done = true;
            });
            DestroyWindow(hwnd);
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wp as u16;
            let is_sys = msg == WM_SYSKEYDOWN;
            let alt = is_sys || a11y::alt_is_down();
            let (destroy, consumed) =
                with(|ov| handle_key_down(ov, vk, alt, is_sys)).unwrap_or((false, false));
            if destroy {
                DestroyWindow(hwnd);
            }
            if is_sys && !consumed {
                DefWindowProcW(hwnd, msg, wp, lp)
            } else {
                0
            }
        }
        WM_KEYUP => {
            let vk = wp as u16;
            with(|ov| handle_key_up(ov, vk));
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) as i16) as i32;
            with(|ov| handle_wheel(ov, delta));
            0
        }
        WM_TIMER if wp == 1 => {
            // 10 fps refresh tick (spec 03 §7): disable, repaint, and the
            // repaint re-arms.
            with(|ov| {
                KillTimer(ov.hwnd, 1);
                ov.refresh_pending = false;
                if !ov.shift_preview {
                    repaint(ov);
                }
            });
            0
        }
        WM_FSC_REFRESH => {
            with(|ov| {
                if !ov.shift_preview {
                    repaint(ov);
                }
            });
            0
        }
        WM_DESTROY => {
            crate::a11y::disconnect_window(hwnd);
            with(|ov| ov.done = true);
            0
        }
        WM_CLOSE => {
            with(|ov| {
                ov.result = None;
                ov.done = true;
            });
            DestroyWindow(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn handle_left_up(ov: &mut Overlay, sx: i32, sy: i32) -> bool {
    if ov.done || ov.shift_preview || !ov.activated {
        return false;
    }
    // Refresh the hover at the click point first (the last WM_MOUSEMOVE
    // may lag), then mark/accept. WindowItem owns its HRGN so it is not
    // Clone; re-pick instead of cloning.
    update_hover(ov, sx, sy);
    // Ctrl held: mark the hovered window (add without accepting).
    let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
    if ctrl {
        if let Some(item) = ov.grid.pick_object(ov.desktop, sx, sy, &mut ov.query_cache) {
            // Skip if already marked (toggle would need the original's
            // exact semantics; the spec says mark-only, no unmark).
            if !ov.marked.iter().any(|m| m.hwnd == item.hwnd) {
                ov.marked.push(item);
                ov.multi = true;
            }
        }
        repaint(ov);
        return false;
    }
    if !ov.multi {
        // Single accept immediately (spec 03 §5).
        accept_single(ov, ov.backdrop);
        ov.done = true;
        return true;
    }
    // Multi-select active: a plain click adds the clicked window and
    // accepts immediately (spec 03 §12).
    if let Some(item) = ov.grid.pick_object(ov.desktop, sx, sy, &mut ov.query_cache) {
        if !ov.marked.iter().any(|m| m.hwnd == item.hwnd) {
            ov.marked.push(item);
        }
    }
    accept_multi(ov);
    ov.done = true;
    true
}

unsafe fn handle_key_down(ov: &mut Overlay, vk: u16, alt: bool, is_sys: bool) -> (bool, bool) {
    if ov.done {
        return (false, false);
    }
    let (shift, ctrl) = a11y::current_modifiers();

    // Parent window escalation via PageUp/PageDown or '['/']' (gated by shortcut mode).
    if let Some(delta) = depth_delta_for_key_with_mode(vk, ctrl, alt, ov.shortcut_mode) {
        step_hover_depth(ov, delta, true);
        return (false, true);
    }

    if vk == 0x4D {
        // 'M': mark hovered target for multi-select when allowed by SingleKeyShortcutMode.
        if a11y::single_key_shortcut_allowed(ov.shortcut_mode, ctrl, alt) {
            mark_hovered_target(ov);
            return (false, true);
        }
        return (false, false);
    }

    if is_sys {
        return (false, false);
    }

    // Cancel Shift-hold preview if Shift is being used as a modifier for
    // Shift+Tab or Shift+Arrow cursor stepping.
    let is_nav = matches!(
        vk,
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_TAB
    );
    if is_nav && ov.shift_preview {
        ov.shift_preview = false;
        ov.panel = ov.panel_before_shift;
    }

    match vk {
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END => {
            if let Some((nx, ny)) = a11y::move_cursor_by_key(vk, shift, ctrl, ov.desktop) {
                update_hover(ov, nx, ny);
            }
        }
        VK_TAB => {
            cycle_hover_target(ov, shift);
        }
        VK_SPACE if ctrl => {
            // Ctrl+Space: mark hovered target for multi-select.
            mark_hovered_target(ov);
        }
        VK_RETURN | VK_SPACE => {
            if ov.shift_preview {
                return (false, true);
            }
            if !ov.multi {
                let backdrop = ov.backdrop;
                accept_single(ov, backdrop);
            } else {
                accept_multi(ov);
            }
            ov.done = true;
            return (true, true);
        }
        VK_ESCAPE => {
            ov.result = None;
            ov.done = true;
            return (true, true);
        }
        VK_F1 => {
            // Toggle the tips panel (spec 03 §6). The original mutates
            // the persisted settings; we cannot from here [U].
            ov.panel = match ov.panel {
                Panel::None | Panel::Info => Panel::Tips,
                Panel::Tips => Panel::None,
            };
            let (sx, sy) = ov.cursor;
            place_panel(ov, sx, sy);
            repaint(ov);
        }
        VK_SHIFT
            // Shift preview on (spec 03 §6): suppress input, hide panels.
            if !ov.shift_preview => {
                ov.shift_preview = true;
                ov.panel_before_shift = ov.panel;
                ov.panel = Panel::None;
                ov.panel_rect = None;
                repaint(ov);
            }
        _ => {}
    }
    (false, true)
}

unsafe fn handle_key_up(ov: &mut Overlay, vk: u16) {
    if vk == VK_SHIFT && ov.shift_preview {
        ov.shift_preview = false;
        ov.panel = ov.panel_before_shift;
        let (sx, sy) = ov.cursor;
        place_panel(ov, sx, sy);
        repaint(ov);
        // Re-highlight at the current cursor (spec 03 §6).
        update_hover(ov, sx, sy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_depth_step_matches_wheel_and_keyboard_bounds() {
        assert_eq!(clamp_depth_step(0, 3, 120), 1);
        assert_eq!(clamp_depth_step(2, 3, 1), 3);
        assert_eq!(clamp_depth_step(3, 3, 1), 3);
        assert_eq!(clamp_depth_step(3, 3, -120), 2);
        assert_eq!(clamp_depth_step(0, 3, -1), 0);
        assert_eq!(clamp_depth_step(5, 2, 0), 2);
    }

    #[test]
    fn depth_delta_for_key_maps_page_and_bracket_keys() {
        assert_eq!(depth_delta_for_key(VK_PRIOR), Some(1));
        assert_eq!(depth_delta_for_key(VK_OEM_4), Some(1));
        assert_eq!(depth_delta_for_key(VK_NEXT), Some(-1));
        assert_eq!(depth_delta_for_key(VK_OEM_6), Some(-1));
        assert_eq!(depth_delta_for_key(VK_RETURN), None);
    }

    #[test]
    fn depth_delta_for_key_with_mode_gates_brackets_by_shortcut_mode() {
        use crate::config::SingleKeyShortcutMode;
        // PageUp / PageDown stay active in all modes (without Alt).
        for mode in SingleKeyShortcutMode::ALL {
            assert_eq!(
                depth_delta_for_key_with_mode(VK_PRIOR, false, false, mode),
                Some(1)
            );
            assert_eq!(
                depth_delta_for_key_with_mode(VK_NEXT, false, false, mode),
                Some(-1)
            );
        }
        // '[' and ']' follow SingleKeyShortcutMode.
        assert_eq!(
            depth_delta_for_key_with_mode(
                VK_OEM_4,
                false,
                false,
                SingleKeyShortcutMode::RequireAlt
            ),
            None
        );
        assert_eq!(
            depth_delta_for_key_with_mode(VK_OEM_4, false, true, SingleKeyShortcutMode::RequireAlt),
            Some(1)
        );
        assert_eq!(
            depth_delta_for_key_with_mode(VK_OEM_6, false, true, SingleKeyShortcutMode::RequireAlt),
            Some(-1)
        );
        assert_eq!(
            depth_delta_for_key_with_mode(VK_OEM_4, false, false, SingleKeyShortcutMode::Disabled),
            None
        );
        assert_eq!(
            depth_delta_for_key_with_mode(VK_OEM_6, false, true, SingleKeyShortcutMode::Disabled),
            None
        );
    }

    #[test]
    fn unique_grid_targets_preserves_order_and_cycles_both_directions() {
        let grid = [None, Some(10), Some(20), Some(10), None, Some(30)];
        let targets = unique_grid_targets(&grid);
        assert_eq!(targets, vec![10, 20, 30]);
        assert_eq!(next_cycle_index(targets.len(), None, false), Some(0));
        assert_eq!(next_cycle_index(targets.len(), None, true), Some(2));
        assert_eq!(next_cycle_index(targets.len(), Some(2), false), Some(0));
        assert_eq!(next_cycle_index(targets.len(), Some(0), true), Some(2));
        assert_eq!(next_cycle_index(0, None, false), None);
    }

    #[test]
    fn dib_copy_layout_aligns_stride_and_rejects_non_positive() {
        assert!(DibCopyLayout::for_24bpp(0, 10).is_none());
        assert!(DibCopyLayout::for_24bpp(10, 0).is_none());
        assert!(DibCopyLayout::for_24bpp(-4, 10).is_none());
        assert!(DibCopyLayout::for_24bpp(10, -1).is_none());

        // 5 px * 3 = 15 bytes -> 4-byte aligned stride is 16.
        let layout = DibCopyLayout::for_24bpp(5, 4).expect("valid 5x4 layout");
        assert_eq!(layout.row_bytes, 15);
        assert_eq!(layout.dib_stride, 16);
        assert_eq!(layout.dst_len, 60);
        assert_eq!(layout.src_len, 64);
    }

    #[test]
    fn clamp_desktop_crop_clamps_partially_offscreen_window() {
        // Virtual desktop at (-1920, 0), 3840x1080; stride aligned to 4 bytes.
        let stride = (3840usize * 3 + 3) & !3;
        // Maximized window overhanging left edge by 8 px and top by 4 px.
        let crop = clamp_desktop_crop_24bpp(-1928, -4, -1821, 95, -1920, 0, 3840, 1080, stride)
            .expect("partially offscreen window should clamp cleanly");
        assert_eq!(crop.screen_left, -1920);
        assert_eq!(crop.screen_top, 0);
        assert_eq!(crop.width, 100);
        assert_eq!(crop.height, 96);
        assert_eq!(crop.src_x_bytes, 0);
        assert_eq!(crop.src_y, 0);
        assert_eq!(crop.row_bytes, 300);
        assert_eq!(crop.dst_len, 300 * 96);
    }

    #[test]
    fn clamp_desktop_crop_rejects_offscreen_invalid_and_narrow_stride() {
        let stride = 300;
        // Completely offscreen to the left.
        assert!(clamp_desktop_crop_24bpp(-20, 0, -1, 10, 0, 0, 100, 100, stride).is_none());
        // Completely offscreen to the right.
        assert!(clamp_desktop_crop_24bpp(100, 0, 120, 10, 0, 0, 100, 100, stride).is_none());
        // Non-positive desktop dimensions.
        assert!(clamp_desktop_crop_24bpp(0, 0, 10, 10, 0, 0, 0, 100, stride).is_none());
        assert!(clamp_desktop_crop_24bpp(0, 0, 10, 10, 0, 0, 100, -10, stride).is_none());
        // Stride too narrow for cropped width.
        assert!(clamp_desktop_crop_24bpp(0, 0, 99, 10, 0, 0, 100, 100, 100).is_none());
        // Signed subtraction overflow.
        assert!(clamp_desktop_crop_24bpp(i32::MIN, 0, 0, 10, 10, 0, 100, 100, stride).is_none());
    }
}
