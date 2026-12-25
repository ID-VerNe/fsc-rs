//! Rectangular region capture (spec 01, Alt+A).
//!
//! Flow: freeze the virtual desktop into a DIB -> show a borderless
//! overlay covering the whole desktop -> run the mouse/keyboard state
//! machine -> on accept crop the selection out of the frozen bitmap.

pub mod a11y;
pub mod color_picker;
pub mod crosshair;
pub mod dib_copy;
pub mod fixed_region;
pub mod focus;
pub mod freehand;
pub mod freeze;
pub mod hit;
pub mod magnifier;
pub mod overlay;
mod overlay_win32;
pub mod ruler;
pub mod scroll;
pub mod scroll_engine;
pub mod tips;
pub mod window_overlay;

use crate::config::ProgramSettings;

// Per-thread capture failure channel.
//
// The overlay entry points return `Option<CaptureResult>`: `None` means
// either the user cancelled (Esc / right-click) or overlay creation /
// foreground failed. The overlay records the *creation/foreground*
// failure here before returning `None`; the shell reads it back to show
// a visible error instead of silently treating the failure as a cancel.
// `take` clears the value, so the next capture starts clean.
thread_local! {
    static CAPTURE_FAILURE: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// Record why the current capture could not start (overlay create /
/// foreground / freeze failure). Cancels must not call this.
pub fn note_capture_failure(msg: impl Into<String>) {
    CAPTURE_FAILURE.with(|c| *c.borrow_mut() = Some(msg.into()));
}

/// Take the recorded capture failure, if any. Returns `None` when the last
/// `None` result was a user cancel rather than a startup failure.
pub fn take_capture_failure() -> Option<String> {
    CAPTURE_FAILURE.with(|c| c.borrow_mut().take())
}

/// Entry point called by the shell when hotkey slot 3 fires.
/// Returns Some(cropped 24-bit RGB pixels) on accept, None on cancel.
pub fn run(settings: &ProgramSettings) -> Option<overlay::CaptureResult> {
    overlay::run(settings)
}

/// Full-screen capture (`BntFullScreen`): freeze the virtual desktop and
/// hand the whole bitmap to the same accept path. No overlay is needed, so
/// this also gives the floating panel a one-click command that works without
/// cursor injection.
pub fn run_full_screen(settings: &ProgramSettings) -> Option<overlay::CaptureResult> {
    let include_cursor = settings.display_mouse_cursor.unwrap_or(false);
    let frozen = match freeze::FrozenDesktop::grab(include_cursor) {
        Some(f) => f,
        None => {
            note_capture_failure("freeze desktop snapshot failed");
            return None;
        }
    };
    let d = frozen.rect;
    if d.width <= 0 || d.height <= 0 {
        return None;
    }
    let mut pixels = vec![0u8; (d.width as usize) * (d.height as usize) * 3];
    for row in 0..d.height as usize {
        let src = row * frozen.stride;
        let dst = row * d.width as usize * 3;
        unsafe {
            std::ptr::copy_nonoverlapping(
                frozen.bits.add(src),
                pixels.as_mut_ptr().add(dst),
                d.width as usize * 3,
            );
        }
    }
    Some(overlay::CaptureResult {
        left: d.left,
        top: d.top,
        width: d.width,
        height: d.height,
        pixels,
        output_override: overlay::CaptureOutputOverride::Default,
    })
}

/// Entry point called by the shell when hotkey slot 2 fires (spec 03).
/// Returns Some(captured 24-bit BGR pixels) on accept, None on cancel.
pub fn run_window(settings: &ProgramSettings) -> Option<overlay::CaptureResult> {
    window_overlay::run(settings)
}

/// Headless window capture for the e2e harness: capture `hwnd` (or pick
/// the window under `pt` when hwnd is null) without the overlay UI.
/// See window_overlay::capture_at.
pub fn run_window_headless(
    settings: &ProgramSettings,
    pt: windows_sys::Win32::Foundation::POINT,
    hwnd: windows_sys::Win32::Foundation::HWND,
) -> Option<overlay::CaptureResult> {
    window_overlay::capture_at(pt, hwnd, settings)
}

/// Entry point called by the shell when hotkey slot 6 fires (spec 02).
/// Returns Some(stitched tall image, 24-bit BGR) on accept, None on cancel.
pub fn run_scrolling(settings: &ProgramSettings) -> Option<overlay::CaptureResult> {
    scroll::run(settings)
}

/// Print the process's view of DPI awareness and the virtual screen.
pub fn probe_environment() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    unsafe {
        let l = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let t = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        println!("virtual screen: {l},{t} {w}x{h}");
        let hdc = windows_sys::Win32::Graphics::Gdi::GetDC(std::ptr::null_mut());
        if !hdc.is_null() {
            let dx = windows_sys::Win32::Graphics::Gdi::GetDeviceCaps(hdc, 88);
            let dy = windows_sys::Win32::Graphics::Gdi::GetDeviceCaps(hdc, 90);
            println!("GetDeviceCaps LOGPIXELSX/Y: {dx}x{dy}");
            windows_sys::Win32::Graphics::Gdi::ReleaseDC(std::ptr::null_mut(), hdc);
        }
    }
    // Process DPI-awareness context (Windows 10 1703+).
    use windows_sys::Win32::UI::HiDpi::{
        GetAwarenessFromDpiAwarenessContext, GetDpiAwarenessContextForProcess,
    };
    unsafe {
        let ctx = GetDpiAwarenessContextForProcess(std::ptr::null_mut());
        let a = GetAwarenessFromDpiAwarenessContext(ctx);
        let d = windows_sys::Win32::UI::HiDpi::GetDpiFromDpiAwarenessContext(ctx);
        println!("awareness={a} dpi={d}");
    }
}

/// Headless end-to-end test path (no GUI, no hotkey): freeze the
/// desktop, crop a fixed rectangle out of it, and write a PNG. Used by
/// the automated test script to verify the freeze + crop + encode chain
/// without driving the mouse/keyboard state machine.
///
/// Returns the crop rect and the PNG path on success.
pub fn run_headless_test(out_png: &std::path::Path) -> Result<(i32, i32, i32, i32), String> {
    use freeze::FrozenDesktop;

    let frozen = FrozenDesktop::grab(false).ok_or("freeze failed")?;
    let d = frozen.rect;

    // Crop from the *centre* of the virtual screen. The old top-left crop
    // landed on a black patch of wallpaper and every run "passed" while
    // proving nothing about the pixels; the centre is where content lives.
    let w = 200.min(d.width);
    let h = 150.min(d.height);
    if w <= 0 || h <= 0 {
        return Err("desktop too small".into());
    }
    let cx = (d.width / 2).saturating_sub(w / 2);
    let cy = (d.height / 2).saturating_sub(h / 2);

    // Copy the region out of the frozen DIB.
    let mut pixels = vec![0u8; (w as usize) * (h as usize) * 3];
    let row_bytes = (d.width * 3) as usize;
    for row in 0..h as usize {
        let start = (cy + row as i32) as usize * frozen.stride + cx as usize * 3;
        unsafe {
            std::ptr::copy_nonoverlapping(
                frozen.bits.add(start),
                pixels.as_mut_ptr().add(row * (w as usize) * 3),
                (w as usize) * 3,
            );
        }
    }
    let _ = row_bytes;

    // Diagnostic: is the master DIB actually filled? Sample it across the
    // whole virtual screen, not just the crop, and report how much of it
    // is non-zero. A black result here means the blits never landed.
    if std::env::var_os("FSC_RS_FREEZE_DIAG").is_some() {
        let mut nonzero = 0usize;
        let mut total = 0usize;
        let mut first_nonzero = None;
        unsafe {
            for row in (0..d.height).step_by(16) {
                for col in (0..d.width).step_by(16) {
                    let p = frozen
                        .bits
                        .add(row as usize * frozen.stride + col as usize * 3);
                    total += 1;
                    if *p != 0 || *p.add(1) != 0 || *p.add(2) != 0 {
                        nonzero += 1;
                        if first_nonzero.is_none() {
                            first_nonzero = Some((col, row, [*p, *p.add(1), *p.add(2)]));
                        }
                    }
                }
            }
        }
        eprintln!(
            "[freeze-diag] virtual={}x{}@({},{}) stride={} nonzero={}/{} first={:?}",
            d.width, d.height, d.left, d.top, frozen.stride, nonzero, total, first_nonzero
        );
        // What does the OS think the monitors are?
        unsafe {
            let mut mons: Vec<(i32, i32, i32, i32)> = Vec::new();
            unsafe extern "system" fn cb(
                hmon: windows_sys::Win32::Graphics::Gdi::HMONITOR,
                _dc: windows_sys::Win32::Graphics::Gdi::HDC,
                _clip: *mut windows_sys::Win32::Foundation::RECT,
                data: windows_sys::Win32::Foundation::LPARAM,
            ) -> i32 {
                let mut mi: windows_sys::Win32::Graphics::Gdi::MONITORINFO = std::mem::zeroed();
                mi.cbSize =
                    std::mem::size_of::<windows_sys::Win32::Graphics::Gdi::MONITORINFO>() as u32;
                if windows_sys::Win32::Graphics::Gdi::GetMonitorInfoA(hmon, &mut mi) != 0 {
                    let r = mi.rcMonitor;
                    let out = data as *mut Vec<(i32, i32, i32, i32)>;
                    (*out).push((r.left, r.top, r.right - r.left, r.bottom - r.top));
                }
                1
            }
            windows_sys::Win32::Graphics::Gdi::EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(cb),
                &mut mons as *mut Vec<(i32, i32, i32, i32)>
                    as windows_sys::Win32::Foundation::LPARAM,
            );
            eprintln!(
                "[freeze-diag] SM_CMONITORS={} monitors={:?}",
                windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                    windows_sys::Win32::UI::WindowsAndMessaging::SM_CMONITORS
                ),
                mons
            );
        }
    }

    // Encode to PNG (BGR -> RGB).
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for p in pixels.as_chunks::<3>().0 {
        rgb.extend_from_slice(&[p[2], p[1], p[0]]);
    }
    let rgb_mean = rgb.iter().map(|b| *b as f32).sum::<f32>() / rgb.len().max(1) as f32;
    let img = image::RgbaImage::from_raw(
        w as u32,
        h as u32,
        rgb.into_iter()
            .flat_map(|b| [b, b, b, 255])
            .collect::<Vec<u8>>(),
    )
    .ok_or("image build failed")?;
    img.save_with_format(out_png, image::ImageFormat::Png)
        .map_err(|e| format!("png save failed: {e}"))?;

    let mean = rgb_mean;
    eprintln!(
        "[capture-test] crop {}x{} at ({},{}) mean brightness {:.1}/255",
        w, h, cx, cy, mean
    );
    if mean < 1.0 {
        return Err(format!(
            "crop is black (mean {:.2}): the freeze produced no pixels",
            mean
        ));
    }
    Ok((d.left + cx, d.top + cy, w, h))
}

/// Pixel-consistency test: freeze twice in a row and compare the same
/// crop region. The desktop is static between the two grabs (nothing
/// animates in a headless test), so the pixels must match exactly.
/// Returns (width, height, differing_pixel_count).
pub fn run_pixel_consistency_test() -> Result<(i32, i32, usize), String> {
    use freeze::{DesktopRect, FrozenDesktop};

    let a = FrozenDesktop::grab(false).ok_or("freeze A failed")?;
    let b = FrozenDesktop::grab(false).ok_or("freeze B failed")?;
    let d = DesktopRect::virtual_screen();

    let w = 200.min(d.width);
    let h = 150.min(d.height);
    if w <= 0 || h <= 0 {
        return Err("desktop too small".into());
    }

    let mut diff = 0usize;
    for row in 0..h as usize {
        for col in 0..w as usize {
            let ia = row * a.stride + col * 3;
            let ib = row * b.stride + col * 3;
            for k in 0..3 {
                if unsafe { *a.bits.add(ia + k) } != unsafe { *b.bits.add(ib + k) } {
                    diff += 1;
                    break;
                }
            }
        }
    }
    Ok((w, h, diff))
}
