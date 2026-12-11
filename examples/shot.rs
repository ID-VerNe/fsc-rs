//! Screenshot helper for the manual-verification pass.
//!
//! `cargo run --example shot -- <out.png> [hwnd]`
//! With `hwnd` omitted it grabs the whole virtual screen. Prints the window
//! rect it grabbed so a reviewer can tell where on the desktop to look.
//!
//! Lives in `examples/` rather than the binary because it is a testing
//! affordance, not product behaviour.

use image::RgbaImage;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetDC(hwnd: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    fn ReleaseDC(hwnd: *mut core::ffi::c_void, dc: *mut core::ffi::c_void) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    fn CreateCompatibleBitmap(dc: *mut core::ffi::c_void, w: i32, h: i32)
        -> *mut core::ffi::c_void;
    fn SelectObject(
        dc: *mut core::ffi::c_void,
        o: *mut core::ffi::c_void,
    ) -> *mut core::ffi::c_void;
    fn DeleteObject(o: *mut core::ffi::c_void) -> i32;
    fn DeleteDC(dc: *mut core::ffi::c_void) -> i32;
    fn GetDIBits(
        dc: *mut core::ffi::c_void,
        bmp: *mut core::ffi::c_void,
        start: u32,
        lines: u32,
        bits: *mut core::ffi::c_void,
        bmi: *mut BmiHeader,
        usage: u32,
    ) -> u32;
    fn BitBlt(
        d: *mut core::ffi::c_void,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        s: *mut core::ffi::c_void,
        sx: i32,
        sy: i32,
        r: u32,
    ) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetWindowRect(h: *mut core::ffi::c_void, r: *mut Rect) -> i32;
}

#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Default)]
struct BmiHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: i16,
    bi_bit_count: i16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

const SRCCOPY: u32 = 0x00CC_0020;

fn main() {
    // Same declaration the product makes, and it has to be first: without it
    // this process is DPI-unaware, `GetWindowRect` hands back virtualised
    // coordinates, and every screenshot of a PerMonitorV2 window is cropped
    // to the top-left fraction of it. That is exactly how a perfectly good
    // toolbar once looked "clipped" in a review screenshot.
    unsafe {
        windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }

    let args: Vec<String> = std::env::args().collect();
    let out = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "shot.png".to_string());
    let hwnd: *mut core::ffi::c_void = args
        .get(2)
        .and_then(|s| usize::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .map(|v| v as *mut core::ffi::c_void)
        .unwrap_or(std::ptr::null_mut());

    unsafe {
        let hdc = GetDC(hwnd);
        let mut r = Rect::default();
        GetWindowRect(hwnd, &mut r);
        let (w, h) = if hwnd.is_null() {
            // Whole virtual screen.
            let vx = user32_metric(76); // SM_XVIRTUALSCREEN
            let vy = user32_metric(77);
            let vw = user32_metric(78);
            let vh = user32_metric(79);
            (vw - vx, vh - vy)
        } else {
            (r.right - r.left, r.bottom - r.top)
        };
        if w <= 0 || h <= 0 {
            eprintln!("bad window rect {}x{}", w, h);
            std::process::exit(2);
        }

        let mdc = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old = SelectObject(mdc, bmp);
        // `GetDC(hwnd)` hands back a DC for the *whole screen* when the
        // window belongs to another process, so the source offset must be
        // the window's own position — blitting from (0,0) would grab the
        // top-left corner of the desktop instead.
        let (sx, sy) = if hwnd.is_null() {
            (user32_metric(76), user32_metric(77))
        } else {
            (r.left, r.top)
        };
        let ok = BitBlt(mdc, 0, 0, w, h, hdc, sx, sy, SRCCOPY);
        if ok == 0 {
            eprintln!("BitBlt failed");
            std::process::exit(2);
        }

        // Ask GDI for a bottom-up 32 bpp DIB of exactly the size we want
        // rather than trusting the compatible bitmap's internal layout.
        let mut bmi = BmiHeader {
            bi_size: std::mem::size_of::<BmiHeader>() as u32,
            bi_width: w,
            bi_height: h,
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0, // BI_RGB
            ..Default::default()
        };
        let stride = ((w * 4 + 3) & !3) as usize;
        let hz = h as usize;
        let mut buf = vec![0u8; stride * hz];
        let got = GetDIBits(
            mdc,
            bmp,
            0,
            h as u32,
            buf.as_mut_ptr() as *mut _,
            &mut bmi,
            0,
        );
        if got != h as u32 {
            eprintln!("GetDIBits returned {} of {}", got, h);
            std::process::exit(2);
        }
        let mut img = RgbaImage::new(w as u32, h as u32);
        for row in 0..h as usize {
            // A DIB is bottom-up: row 0 of the buffer is the *bottom* pixel.
            let src = (hz - 1 - row) * stride;
            for col in 0..w as usize {
                let s = src + col * 4;
                img.put_pixel(
                    col as u32,
                    row as u32,
                    image::Rgba([buf[s + 2], buf[s + 1], buf[s], 255]),
                );
            }
        }

        SelectObject(mdc, old);
        DeleteObject(bmp);
        DeleteDC(mdc);
        ReleaseDC(hwnd, hdc);

        img.save(&out).unwrap();
        println!("shot {} ({}x{}) at ({},{})", out, w, h, sx, sy);
    }
}

unsafe extern "system" {
    #[link_name = "GetSystemMetrics"]
    fn GetSystemMetrics_i(i: i32) -> i32;
}

fn user32_metric(i: i32) -> i32 {
    unsafe { GetSystemMetrics_i(i) }
}
