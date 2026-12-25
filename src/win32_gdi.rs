//! Shared Win32 GDI RAII and helper primitives (DIB sections, DPI fonts, XOR pens).

use std::ffi::CStr;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontA, CreatePen, DeleteDC, DeleteObject, GetDC,
    GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode, SetROP2, TextOutW, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DEFAULT_CHARSET, DIB_RGB_COLORS, HBITMAP, HDC, HFONT, HGDIOBJ, HPEN,
    R2_XORPEN, RGBQUAD,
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
    old_bmp: HGDIOBJ,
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
        let old_bmp = SelectObject(dc, hbmp as _);
        let w = width.max(1) as usize;
        let stride = (w * 3 + 3) & !3;
        Some(Self {
            hbmp,
            dc,
            old_bmp,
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
                if !self.old_bmp.is_null() {
                    SelectObject(self.dc, self.old_bmp);
                }
                DeleteDC(self.dc);
            }
            if !self.hbmp.is_null() {
                DeleteObject(self.hbmp as _);
            }
        }
    }
}

/// Create a DPI-scaled `CreateFontA` font from a 96-DPI pixel height and a
/// NUL-terminated `&CStr` face name.
pub unsafe fn create_dpi_font_cstr(dpi: i32, height_96: i32, weight: i32, face: &CStr) -> HFONT {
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
        face.as_ptr() as *const u8,
    )
}

/// Copy `face` into a NUL-terminated stack buffer (up to 63 bytes + `\0`)
/// when the caller did not include a trailing NUL byte.
fn nul_terminated_face_buf(face: &[u8]) -> [u8; 64] {
    let mut buf = [0u8; 64];
    let n = face.len().min(buf.len() - 1);
    buf[..n].copy_from_slice(&face[..n]);
    buf[n] = 0;
    buf
}

/// Create a DPI-scaled `CreateFontA` font from a 96-DPI pixel height.
/// Guarantees NUL-termination even if `face_cstr` omits a trailing `\0`.
pub unsafe fn create_dpi_font(dpi: i32, height_96: i32, weight: i32, face_cstr: &[u8]) -> HFONT {
    if let Ok(cstr) = CStr::from_bytes_until_nul(face_cstr) {
        return create_dpi_font_cstr(dpi, height_96, weight, cstr);
    }
    let buf = nul_terminated_face_buf(face_cstr);
    let cstr = CStr::from_bytes_until_nul(&buf).expect("stack buffer is NUL-terminated");
    create_dpi_font_cstr(dpi, height_96, weight, cstr)
}

/// RAII guard restoring pen, ROP2, and BkMode on `dc` and deleting `pen` even
/// if the drawing closure unwinds.
struct XorPenGuard {
    dc: HDC,
    pen: HPEN,
    old_pen: HGDIOBJ,
    old_rop: i32,
    old_bk: i32,
}

impl Drop for XorPenGuard {
    fn drop(&mut self) {
        unsafe {
            SetROP2(self.dc, self.old_rop);
            SetBkMode(self.dc, self.old_bk);
            SelectObject(self.dc, self.old_pen);
            DeleteObject(self.pen as _);
        }
    }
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
    let _guard = XorPenGuard {
        dc,
        pen,
        old_pen,
        old_rop,
        old_bk,
    };
    draw(dc);
}

/// Draw a UTF-8 string onto `dc` at `(x, y)` using Unicode `TextOutW`.
pub unsafe fn text_out_w(dc: HDC, x: i32, y: i32, text: &str) -> i32 {
    if text.is_empty() {
        return 1;
    }
    let wide = crate::i18n::wide_nul(text);
    // Exclude trailing NUL from the UTF-16 code-unit count passed to TextOutW.
    TextOutW(dc, x, y, wide.as_ptr(), (wide.len() - 1) as i32)
}

/// Measure a UTF-8 string on `dc` using Unicode `GetTextExtentPoint32W`.
pub unsafe fn measure_text_w(dc: HDC, text: &str) -> SIZE {
    let mut sz = SIZE { cx: 0, cy: 0 };
    if text.is_empty() {
        return sz;
    }
    let wide = crate::i18n::wide_nul(text);
    GetTextExtentPoint32W(dc, wide.as_ptr(), (wide.len() - 1) as i32, &mut sz);
    sz
}

/// Draw a slice of UTF-16 code units onto `dc` at `(x, y)` using `TextOutW`.
pub unsafe fn text_out_utf16(dc: HDC, x: i32, y: i32, utf16: &[u16]) -> i32 {
    if utf16.is_empty() {
        return 1;
    }
    TextOutW(dc, x, y, utf16.as_ptr(), utf16.len() as i32)
}

/// Measure a slice of UTF-16 code units on `dc` using `GetTextExtentPoint32W`.
pub unsafe fn measure_utf16(dc: HDC, utf16: &[u16]) -> SIZE {
    let mut sz = SIZE { cx: 0, cy: 0 };
    if utf16.is_empty() {
        return sz;
    }
    GetTextExtentPoint32W(dc, utf16.as_ptr(), utf16.len() as i32, &mut sz);
    sz
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nul_terminated_face_buf_always_terminates() {
        let buf = nul_terminated_face_buf(b"Segoe UI");
        let cstr = CStr::from_bytes_until_nul(&buf).expect("must be NUL-terminated");
        assert_eq!(cstr.to_bytes(), b"Segoe UI");

        let long = [b'A'; 100];
        let buf_long = nul_terminated_face_buf(&long);
        let cstr_long = CStr::from_bytes_until_nul(&buf_long).expect("must be NUL-terminated");
        assert_eq!(cstr_long.to_bytes().len(), 63);
    }
}
