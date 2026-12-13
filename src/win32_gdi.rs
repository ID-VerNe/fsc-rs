//! Shared Win32 GDI RAII and helper primitives (DIB sections, DPI fonts, XOR pens).

use std::mem;
use std::ptr;

use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontA, CreatePen, DeleteDC, DeleteObject, GetDC,
    ReleaseDC, SelectObject, SetBkMode, SetROP2, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DEFAULT_CHARSET, DIB_RGB_COLORS, HBITMAP, HDC, HFONT, R2_XORPEN, RGBQUAD,
};

/// Allocate a top-down (`biHeight < 0`) `CreateDIBSection` bitmap with `bpp`
/// bits per pixel (24 or 32) and return `(hbmp, bits)` on success.
pub unsafe fn create_top_down_dib(width: i32, height: i32, bpp: u16) -> Option<(HBITMAP, *mut u8)> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width.max(1),
            biHeight: -(height.max(1)),
            biPlanes: 1,
            biBitCount: bpp,
            biCompression: BI_RGB,
            ..Default::default()
        },
        bmiColors: [RGBQUAD::default(); 1],
    };
    let mut bits: *mut std::ffi::c_void = ptr::null_mut();
    let hdc_ref = GetDC(ptr::null_mut());
    let hbmp = CreateDIBSection(hdc_ref, &bmi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
    if !hdc_ref.is_null() {
        ReleaseDC(ptr::null_mut(), hdc_ref);
    }
    if hbmp.is_null() || bits.is_null() {
        if !hbmp.is_null() {
            DeleteObject(hbmp as _);
        }
        return None;
    }
    Some((hbmp, bits as *mut u8))
}

/// Owned 24-bpp top-down DIB section paired with a compatible memory DC.
/// Cleans up both GDI handles on drop unless transferred via [`Self::into_raw`].
pub struct DibSection {
    hbmp: HBITMAP,
    dc: HDC,
    bits: *mut u8,
    stride: usize,
    width: i32,
    height: i32,
}

impl DibSection {
    /// Allocate a 24-bpp top-down DIB section and select it into a new memory DC.
    pub unsafe fn new_24_top_down(width: i32, height: i32) -> Option<Self> {
        let (hbmp, bits) = create_top_down_dib(width, height, 24)?;
        let dc = CreateCompatibleDC(ptr::null_mut());
        if dc.is_null() {
            DeleteObject(hbmp as _);
            return None;
        }
        SelectObject(dc, hbmp as _);
        let w = width.max(1) as usize;
        let stride = (w * 3 + 3) & !3;
        Some(Self {
            hbmp,
            dc,
            bits,
            stride,
            width: width.max(1),
            height: height.max(1),
        })
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    pub fn bits(&self) -> *mut u8 {
        self.bits
    }

    pub fn stride(&self) -> usize {
        self.stride
    }

    /// Copy `height` rows of 24-bpp RGB/BGR pixels from `src_bits` (with `src_stride`).
    pub unsafe fn copy_rows_from(&self, src_bits: *const u8, src_stride: usize) {
        let row_bytes = self.width as usize * 3;
        for y in 0..self.height as usize {
            ptr::copy_nonoverlapping(
                src_bits.add(y * src_stride),
                self.bits.add(y * self.stride),
                row_bytes,
            );
        }
    }

    /// Transfer ownership of `(hbmp, dc, bits)` to caller-managed lifecycle.
    pub fn into_raw(self) -> (HBITMAP, HDC, *mut u8) {
        let me = mem::ManuallyDrop::new(self);
        (me.hbmp, me.dc, me.bits)
    }
}

impl Drop for DibSection {
    fn drop(&mut self) {
        unsafe {
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
            if !self.hbmp.is_null() {
                DeleteObject(self.hbmp as _);
            }
        }
    }
}

/// Create a DPI-scaled `CreateFontA` font from a 96-DPI pixel height.
pub unsafe fn create_dpi_font(dpi: i32, height_96: i32, weight: i32, face_cstr: &[u8]) -> HFONT {
    CreateFontA(
        -crate::capture::tips::scale(height_96, dpi),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        0,
        0,
        0,
        0,
        face_cstr.as_ptr(),
    )
}

/// Execute `draw` with a temporary XOR pen (`R2_XORPEN`, transparent background)
/// selected into `dc`, then restore previous GDI state and delete the pen.
pub unsafe fn with_xor_pen<F: FnOnce(HDC)>(dc: HDC, width: i32, color: u32, draw: F) {
    let pen = CreatePen(0, width, color);
    if pen.is_null() {
        return;
    }
    let old_pen = SelectObject(dc, pen as _);
    let old_rop = SetROP2(dc, R2_XORPEN);
    let old_bk = SetBkMode(dc, 1 /* TRANSPARENT */);
    draw(dc);
    SetROP2(dc, old_rop);
    SetBkMode(dc, old_bk);
    SelectObject(dc, old_pen);
    DeleteObject(pen as _);
}
