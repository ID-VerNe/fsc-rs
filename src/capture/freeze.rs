//! Desktop freeze — spec 01 §2.4 (`0x776084`).
//!
//! Grabs the whole virtual desktop into one 24-bit DIB, per monitor so
//! layered windows are included (CAPTUREBLT). Multi-monitor gaps are
//! filled white first (single monitor is never pre-filled). Optionally
//! composites the live cursor at its hotspot (`0x775f18`).

use windows_sys::Win32::Foundation::{COLORREF, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DeleteDC, DeleteObject,
    EnumDisplayMonitors, FillRect, GetDC, GetMonitorInfoA, GetWindowDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITORINFO,
    RGBQUAD, SRCCOPY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetCursorInfo, GetDesktopWindow, GetIconInfo, GetSystemMetrics, CURSORINFO,
    DI_NORMAL, SM_CMONITORS, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

/// Virtual-desktop metrics in physical pixels.
#[derive(Clone, Copy)]
pub struct DesktopRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl DesktopRect {
    pub fn virtual_screen() -> DesktopRect {
        unsafe {
            DesktopRect {
                left: GetSystemMetrics(SM_XVIRTUALSCREEN),
                top: GetSystemMetrics(SM_YVIRTUALSCREEN),
                width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
                height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
            }
        }
    }
}

/// CAPTUREBLT: include layered windows in BitBlt (spec 01 §2.4).
const CAPTUREBLT: u32 = 0x40000000;

/// Inclusive axis-aligned rectangle, used for the gap computation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect0 {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

/// `a` minus `b`: the parts of `a` not covered by `b`.
///
/// Monitor rectangles never overlap, so subtracting them one at a time
/// from the virtual screen yields exactly the layout gaps. Returns up to
/// four pieces per subtraction; empty when `b` covers `a` entirely.
pub fn subtract_rect(a: Rect0, b: Rect0) -> Vec<Rect0> {
    if b.r < a.l || b.l > a.r || b.b < a.t || b.t > a.b {
        return vec![a]; // disjoint
    }
    let mut out = Vec::with_capacity(4);
    // Strip above b.
    if b.t > a.t {
        out.push(Rect0 {
            l: a.l,
            t: a.t,
            r: a.r,
            b: b.t - 1,
        });
    }
    // Strip below b.
    if b.b < a.b {
        out.push(Rect0 {
            l: a.l,
            t: b.b + 1,
            r: a.r,
            b: a.b,
        });
    }
    // Left of b, within b's vertical span.
    if b.l > a.l {
        let t = a.t.max(b.t);
        let btm = a.b.min(b.b);
        if t <= btm {
            out.push(Rect0 {
                l: a.l,
                t,
                r: b.l - 1,
                b: btm,
            });
        }
    }
    // Right of b, within b's vertical span.
    if b.r < a.r {
        let t = a.t.max(b.t);
        let btm = a.b.min(b.b);
        if t <= btm {
            out.push(Rect0 {
                l: b.r + 1,
                t,
                r: a.r,
                b: btm,
            });
        }
    }
    out.retain(|r| r.l <= r.r && r.t <= r.b);
    out
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

/// A frozen 24-bit desktop image plus its owning DIB section.
pub struct FrozenDesktop {
    pub rect: DesktopRect,
    pub hbmp: HBITMAP,
    pub bits: *mut u8,
    pub stride: usize,
}

impl FrozenDesktop {
    /// Freeze the desktop. `include_cursor` mirrors the original's
    /// `settings+0x56` flag (fsc.db `DisplayMouseCursor`, default false).
    pub fn grab(include_cursor: bool) -> Option<FrozenDesktop> {
        let t0 = std::time::Instant::now();
        let rect = DesktopRect::virtual_screen();
        if rect.width <= 0 || rect.height <= 0 {
            return None;
        }
        let t_metrics = t0.elapsed();

        unsafe {
            // 24-bit top-down DIB covering the virtual screen.
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: rect.width,
                    biHeight: -rect.height, // negative = top-down
                    biPlanes: 1,
                    biBitCount: 24,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                bmiColors: [RGBQUAD::default(); 1],
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let hdc_ref = GetDC(std::ptr::null_mut());
            if hdc_ref.is_null() {
                return None;
            }
            let hbmp = CreateDIBSection(
                hdc_ref,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            ReleaseDC(std::ptr::null_mut(), hdc_ref);
            if hbmp.is_null() || bits.is_null() {
                if !hbmp.is_null() {
                    DeleteObject(hbmp as HGDIOBJ);
                }
                return None;
            }

            let t_dib = t0.elapsed();
            let mem_dc = CreateCompatibleDC(std::ptr::null_mut());
            if mem_dc.is_null() {
                DeleteObject(hbmp as HGDIOBJ);
                return None;
            }
            let old_bmp = SelectObject(mem_dc, hbmp as HGDIOBJ);

            // Enumerate the monitors first: we need their rects both to
            // decide whether a white pre-fill is necessary and to drive the
            // per-monitor blits below.
            #[derive(Clone, Copy, Debug)]
            struct MonitorRect {
                dst_x: i32,
                dst_y: i32,
                src_x: i32,
                src_y: i32,
                w: i32,
                h: i32,
            }
            let mut mons: Vec<MonitorRect> = Vec::new();
            unsafe extern "system" fn collect_cb(
                hmon: windows_sys::Win32::Graphics::Gdi::HMONITOR,
                _dc: HDC,
                _clip: *mut RECT,
                data: LparamAlias,
            ) -> BoolAlias {
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoA(hmon, &mut mi) == 0 {
                    return 1;
                }
                let mr = mi.rcMonitor;
                let w = mr.right - mr.left;
                let h = mr.bottom - mr.top;
                if w > 0 && h > 0 {
                    let out = data as *mut Vec<MonitorRect>;
                    (*out).push(MonitorRect {
                        dst_x: mr.left,
                        dst_y: mr.top,
                        src_x: mr.left,
                        src_y: mr.top,
                        w,
                        h,
                    });
                }
                1
            }
            let monitor_count = GetSystemMetrics(SM_CMONITORS);
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(collect_cb),
                &mut mons as *mut Vec<MonitorRect> as LparamAlias,
            );
            // Destination coords are relative to the virtual-screen origin,
            // source coords are absolute screen coords.
            for m in mons.iter_mut() {
                m.dst_x -= rect.left;
                m.dst_y -= rect.top;
            }

            // Multi-monitor: pre-fill white so layout gaps are white
            // (spec 01 §11.13). Single monitor: never pre-filled.
            //
            // Only the *gaps* get filled. On this desktop the three monitors
            // are 2560x1440 / 2560x1600 / 2560x1440 inside a 7680x1600
            // virtual screen, so 819,200 px are genuine gaps and the other
            // 11.5 M px would be overwritten by the blits anyway.
            if monitor_count > 1 && !mons.is_empty() {
                let mut remaining = vec![Rect0 {
                    l: 0,
                    t: 0,
                    r: rect.width - 1,
                    b: rect.height - 1,
                }];
                for m in &mons {
                    let mr = Rect0 {
                        l: m.dst_x,
                        t: m.dst_y,
                        r: m.dst_x + m.w - 1,
                        b: m.dst_y + m.h - 1,
                    };
                    let mut next = Vec::new();
                    for cur in remaining {
                        next.extend(subtract_rect(cur, mr));
                    }
                    remaining = next;
                }
                if !remaining.is_empty() {
                    let white_brush = CreateSolidBrush(rgb(255, 255, 255));
                    for g in &remaining {
                        let rc = RECT {
                            left: g.l,
                            top: g.t,
                            right: g.r + 1,
                            bottom: g.b + 1,
                        };
                        FillRect(mem_dc, &rc, white_brush);
                    }
                    DeleteObject(white_brush as HGDIOBJ);
                }
            }

            // Source DC for the screen content.
            let desktop_hwnd = GetDesktopWindow();
            let hdc_desktop = GetWindowDC(desktop_hwnd);
            let t_pre = t0.elapsed();
            if !hdc_desktop.is_null() {
                // CAPTUREBLT makes the blit include layered windows
                // (spec 01 section 2.4). Measured: it is not the cost --
                // without it the blit is still 122-142 ms, because the
                // real work is the software rasterisation of a 12 Mpx
                // surface through the virtual display adapter.
                let rop = SRCCOPY | CAPTUREBLT;
                if monitor_count <= 1 {
                    BitBlt(
                        mem_dc,
                        0,
                        0,
                        rect.width,
                        rect.height,
                        hdc_desktop,
                        rect.left,
                        rect.top,
                        rop,
                    );
                } else {
                    // Per-monitor blits, one thread per monitor. A single
                    // 7680x1600 BitBlt through a virtual display adapter is
                    // ~130 ms of software rasterisation; splitting it across
                    // the monitors lets the driver pipeline the work.
                    if mons.len() > 1 {
                        // Each worker gets its own screen DC; the destination
                        // regions are disjoint monitor rectangles, so they
                        // never contend for the same DIB pixels.
                        let mut handles = Vec::with_capacity(mons.len());
                        for m in &mons {
                            let mem_dc = mem_dc as usize;
                            let m = *m;
                            handles.push((
                                m,
                                std::thread::spawn(move || {
                                    let mem_dc = mem_dc as HDC;
                                    let hdc = GetDC(std::ptr::null_mut());
                                    if hdc.is_null() {
                                        return false;
                                    }
                                    let ok = BitBlt(
                                        mem_dc, m.dst_x, m.dst_y, m.w, m.h, hdc, m.src_x, m.src_y,
                                        rop,
                                    ) != 0;
                                    ReleaseDC(std::ptr::null_mut(), hdc);
                                    ok
                                }),
                            ));
                        }
                        // An unchecked BitBlt failure leaves the monitor's
                        // region at the DIB's zero-initialised black: a
                        // silently all-black capture that looks like a
                        // rendering bug but is not one. Retry the failed
                        // rects once on the calling thread.
                        let mut retry: Vec<MonitorRect> = Vec::new();
                        for (m, h) in handles {
                            if !h.join().unwrap_or(false) {
                                retry.push(m);
                            }
                        }
                        for m in &retry {
                            eprintln!("[freeze] BitBlt failed for {m:?}; retrying");
                            let _ = BitBlt(
                                mem_dc,
                                m.dst_x,
                                m.dst_y,
                                m.w,
                                m.h,
                                hdc_desktop,
                                m.src_x,
                                m.src_y,
                                rop,
                            );
                        }
                    } else {
                        let m = mons[0];
                        BitBlt(
                            mem_dc,
                            m.dst_x,
                            m.dst_y,
                            m.w,
                            m.h,
                            hdc_desktop,
                            m.src_x,
                            m.src_y,
                            rop,
                        );
                    }
                }
                ReleaseDC(desktop_hwnd, hdc_desktop);
            }

            let stride = (rect.width as usize * 3 + 3) & !3;

            // Optional cursor compositing (0x775f18). The cursor is drawn
            // straight into the frozen DIB (`mem_dc`); its hotspot position is
            // not read by any consumer, so the returned value is discarded.
            if include_cursor {
                let _ = composite_cursor(mem_dc, rect);
            }

            let t_blt = t0.elapsed();
            SelectObject(mem_dc, old_bmp);
            DeleteDC(mem_dc);

            eprintln!(
                "[bench] freeze breakdown: metrics {}us  dib {}us  prefill {}us  bitblt {}us  total {}us",
                t_metrics.as_micros(),
                t_dib.as_micros() - t_metrics.as_micros(),
                t_pre.as_micros() - t_dib.as_micros(),
                t_blt.as_micros() - t_pre.as_micros(),
                t_blt.as_micros(),
            );
            Some(FrozenDesktop {
                rect,
                hbmp,
                bits: bits as *mut u8,
                stride,
            })
        }
    }

    /// Read a pixel as (b, g, r) from the frozen bitmap (DIB order).
    pub fn pixel(&self, x: i32, y: i32) -> (u8, u8, u8) {
        unsafe {
            let p = self.bits.add((y as usize) * self.stride + (x as usize) * 3);
            (*p, *p.add(1), *p.add(2))
        }
    }
}

impl Drop for FrozenDesktop {
    fn drop(&mut self) {
        unsafe {
            if !self.hbmp.is_null() {
                DeleteObject(self.hbmp as HGDIOBJ);
            }
        }
    }
}

type LparamAlias = windows_sys::Win32::Foundation::LPARAM;
type BoolAlias = windows_sys::core::BOOL;

/// Composite the live cursor into the frozen bitmap at its hotspot.
/// Returns the hotspot position in desktop coords. Best-effort: hidden
/// cursor -> None (spec 01 §11.14).
unsafe fn composite_cursor(hdc_target: HDC, rect: DesktopRect) -> Option<(i32, i32)> {
    let mut ci: CURSORINFO = std::mem::zeroed();
    ci.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
    if GetCursorInfo(&mut ci) == 0 {
        return None;
    }
    // flags == 1 means visible (spec 01 §11.14).
    if ci.flags != 1 {
        return None;
    }
    let mut ii = std::mem::zeroed();
    if GetIconInfo(ci.hCursor, &mut ii) == 0 {
        return None;
    }
    let x = ci.ptScreenPos.x - ii.xHotspot as i32;
    let y = ci.ptScreenPos.y - ii.yHotspot as i32;
    DrawIconEx(
        hdc_target,
        x - rect.left,
        y - rect.top,
        ci.hCursor,
        0,
        0,
        0,
        std::ptr::null_mut(),
        DI_NORMAL,
    );
    if !ii.hbmMask.is_null() {
        DeleteObject(ii.hbmMask as HGDIOBJ);
    }
    if !ii.hbmColor.is_null() {
        DeleteObject(ii.hbmColor as HGDIOBJ);
    }
    Some((x, y))
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Subtracting a rect from a bigger rect yields the surrounding strip.
    #[test]
    fn subtract_middle_leaves_four_strips() {
        let a = Rect0 {
            l: 0,
            t: 0,
            r: 9,
            b: 9,
        };
        let b = Rect0 {
            l: 3,
            t: 3,
            r: 6,
            b: 6,
        };
        let out = subtract_rect(a, b);
        let area: i32 = out.iter().map(|r| (r.r - r.l + 1) * (r.b - r.t + 1)).sum();
        assert_eq!(area, 100 - 16);
        // No piece may overlap b.
        for r in &out {
            let overlap = !(r.r < b.l || r.l > b.r || r.b < b.t || r.t > b.b);
            assert!(!overlap, "piece {:?} overlaps {:?}", r, b);
        }
    }

    /// Disjoint rects: the original comes back untouched.
    #[test]
    fn subtract_disjoint_is_identity() {
        let a = Rect0 {
            l: 0,
            t: 0,
            r: 9,
            b: 9,
        };
        let b = Rect0 {
            l: 20,
            t: 20,
            r: 29,
            b: 29,
        };
        assert_eq!(subtract_rect(a, b), vec![a]);
    }

    /// Containment: nothing is left.
    #[test]
    fn subtract_contained_is_empty() {
        let a = Rect0 {
            l: 0,
            t: 0,
            r: 9,
            b: 9,
        };
        let b = Rect0 {
            l: 2,
            t: 2,
            r: 4,
            b: 4,
        };
        assert!(subtract_rect(a, b)
            .iter()
            .all(|r| (r.r - r.l + 1) * (r.b - r.t + 1) > 0));
        let a2 = Rect0 {
            l: 2,
            t: 2,
            r: 4,
            b: 4,
        };
        assert!(subtract_rect(a2, a).is_empty());
    }

    /// The real desktop layout: three monitors in a 7680x1600 virtual
    /// screen leave two 2560x160 gaps under the short side monitors.
    #[test]
    fn desktop_layout_gaps() {
        let vs = Rect0 {
            l: 0,
            t: 0,
            r: 7679,
            b: 1599,
        };
        let mons = [
            Rect0 {
                l: 0,
                t: 0,
                r: 2559,
                b: 1439,
            },
            Rect0 {
                l: 2560,
                t: 0,
                r: 5119,
                b: 1599,
            },
            Rect0 {
                l: 5120,
                t: 0,
                r: 7679,
                b: 1439,
            },
        ];
        let mut remaining = vec![vs];
        for m in mons {
            let mut next = Vec::new();
            for cur in remaining {
                next.extend(subtract_rect(cur, m));
            }
            remaining = next;
        }
        let area: i64 = remaining
            .iter()
            .map(|r| (r.r - r.l + 1) as i64 * (r.b - r.t + 1) as i64)
            .sum();
        assert_eq!(
            area,
            7680 * 1600 - (2560 * 1440 + 2560 * 1600 + 2560 * 1440)
        );
        assert_eq!(area, 2560 * 160 * 2);
    }

    /// Freeze must produce a bitmap at least as large as the virtual
    /// screen, with a non-null bit pointer and a sane stride.
    ///
    /// `declare_per_monitor_v2` runs first: tests share one process, and
    /// `dpi::tests` sets awareness process-wide. Without pinning it here
    /// the metrics read before and after the grab can straddle the change
    /// (6144 virtualised vs 7680 physical) and the assertion races.
    #[test]
    fn freeze_produces_valid_bitmap() {
        crate::dpi::declare_per_monitor_v2();
        let d = DesktopRect::virtual_screen();
        let f = FrozenDesktop::grab(false).expect("freeze failed");
        assert_eq!(f.rect.width, d.width);
        assert_eq!(f.rect.height, d.height);
        assert!(!f.bits.is_null());
        // 24-bit top-down DIB: stride = (w*3 + 3) & !3
        let expected_stride = (d.width as usize * 3 + 3) & !3;
        assert_eq!(f.stride, expected_stride);
    }

    /// Pixel reads must stay inside the buffer for every corner and the
    /// centre of the virtual screen.
    #[test]
    fn pixel_reads_are_in_bounds() {
        let f = FrozenDesktop::grab(false).expect("freeze failed");
        let pts = [
            (0, 0),
            (f.rect.width - 1, 0),
            (0, f.rect.height - 1),
            (f.rect.width - 1, f.rect.height - 1),
            (f.rect.width / 2, f.rect.height / 2),
        ];
        for &(x, y) in &pts {
            let (b, g, r) = f.pixel(x, y);
            // No assertion on values (desktop content varies); the point
            // is that the read does not panic / read out of bounds.
            let _ = (b, g, r);
        }
    }

    /// Two consecutive freezes must both succeed (no resource leak that
    /// breaks the second grab).
    #[test]
    fn repeated_freeze_succeeds() {
        let a = FrozenDesktop::grab(false);
        assert!(a.is_some());
        drop(a);
        let b = FrozenDesktop::grab(false);
        assert!(b.is_some());
    }

    /// Freezing with cursor compositing enabled must succeed and target the
    /// frozen DIB without error.
    #[test]
    fn freeze_with_cursor_succeeds() {
        crate::dpi::declare_per_monitor_v2();
        let d = DesktopRect::virtual_screen();
        let f = FrozenDesktop::grab(true).expect("freeze with cursor failed");
        assert_eq!(f.rect.width, d.width);
        assert_eq!(f.rect.height, d.height);
        assert!(!f.bits.is_null());
    }
}
