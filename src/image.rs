//! The pixel buffer every stage of the pipeline shares.
//!
//! The capture produces a 24-bit DIB; the preview displays it; the Draw
//! page rasterises annotations onto it; save/clipboard read it. Keeping one
//! RGBA layout means no conversion happens between stages — the original
//! converts between `TIEBitmap` pixel formats at every hand-off
//! (spec 04 §4.2), which is where its 143 ms post-capture stall comes from.

use image::{ImageBuffer, Rgba};

/// Premultiplied-free 8-bit RGBA, top-left origin, row-major.
#[derive(Clone, Debug, PartialEq)]
pub struct RgbaImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl RgbaImage {
    pub fn new(width: usize, height: usize) -> Self {
        RgbaImage {
            width,
            height,
            data: vec![0; width * height * 4],
        }
    }

    /// Wrap an existing buffer. Returns `None` when the length does not
    /// match `width * height * 4`, so a bad flatten result is reported
    /// rather than producing a corrupt PNG.
    pub fn from_raw(width: usize, height: usize, data: Vec<u8>) -> Option<RgbaImage> {
        if data.len() != width * height * 4 {
            return None;
        }
        Some(RgbaImage {
            width,
            height,
            data,
        })
    }

    pub fn idx(&self, x: usize, y: usize) -> usize {
        (y * self.width + x) * 4
    }

    /// Copy one pixel out as `RGB` (alpha forced opaque — the screen never
    /// has meaningful alpha).
    pub fn get_rgb(&self, x: usize, y: usize) -> [u8; 3] {
        let i = self.idx(x, y);
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }

    /// Copy one RGBA pixel. Callers clamp coordinates to the image.
    pub fn get(&self, x: u32, y: u32) -> [u8; 4] {
        let i = self.idx(x as usize, y as usize);
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }

    /// Write one RGBA pixel. Callers clamp coordinates to the image.
    pub fn put(&mut self, x: u32, y: u32, px: [u8; 4]) {
        let i = self.idx(x as usize, y as usize);
        self.data[i..i + 4].copy_from_slice(&px);
    }

    /// Cropped copy. Out-of-range coordinates are clamped; an empty result
    /// is returned rather than panicking, so a selection that slid off the
    /// screen degrades instead of crashing (spec 04 §4.2 records the
    /// original's `EInvalidImageSize` here).
    pub fn crop(&self, x0: i64, y0: i64, w: i64, h: i64) -> RgbaImage {
        let x0 = x0.clamp(0, self.width as i64);
        let y0 = y0.clamp(0, self.height as i64);
        let w = w.clamp(0, self.width as i64 - x0);
        let h = h.clamp(0, self.height as i64 - y0);
        let mut out = RgbaImage::new(w.max(0) as usize, h.max(0) as usize);
        for row in 0..h.max(0) as usize {
            let src = ((y0 + row as i64) as usize) * self.width + x0 as usize;
            let dst = row * out.width;
            out.data[dst * 4..dst * 4 + out.width * 4]
                .copy_from_slice(&self.data[src * 4..src * 4 + out.width * 4]);
        }
        out
    }

    /// Decode any image format the Open dialog offers. Uses content-sniffing
    /// so files without an extension (or with a mismatched one) still load.
    pub fn load_image(path: &std::path::Path) -> std::io::Result<RgbaImage> {
        let img = image::ImageReader::open(path)?
            .with_guessed_format()?
            .decode()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?
            .to_rgba8();
        let (w, h) = img.dimensions();
        RgbaImage::from_raw(w as usize, h as usize, img.into_raw())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad RGBA size"))
    }

    /// Validate that dimensions are non-zero and `data.len() == width * height * 4`.
    fn validated_dims(&self) -> std::io::Result<(u32, u32)> {
        if self.width == 0 || self.height == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "zero-sized image",
            ));
        }
        let expected = self
            .width
            .checked_mul(self.height)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "image dimensions overflow",
                )
            })?;
        if self.data.len() != expected {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid RGBA buffer",
            ));
        }
        let w = u32::try_from(self.width).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "image width overflow")
        })?;
        let h = u32::try_from(self.height).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "image height overflow")
        })?;
        Ok((w, h))
    }

    /// Save as PNG explicitly using atomic temp-file replacement without
    /// cloning the RGBA pixel buffer.
    pub fn save_png(&self, path: &std::path::Path) -> std::io::Result<()> {
        let (w, h) = self.validated_dims()?;
        crate::config::atomic_write_with(path, |file| {
            use image::ImageEncoder as _;
            use std::io::Write;
            let mut writer = std::io::BufWriter::new(file);
            let enc = image::codecs::png::PngEncoder::new(&mut writer);
            enc.write_image(&self.data, w, h, image::ExtendedColorType::Rgba8)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            writer.flush()
        })
    }

    /// Save dispatching format by file extension (PNG, JPEG, BMP, GIF, TIFF)
    /// using atomic temp-file replacement and avoiding redundant pixel copies.
    /// Unknown or missing extensions default to PNG.
    #[allow(dead_code)]
    pub fn save_with_quality(
        &self,
        path: &std::path::Path,
        jpeg_quality: u8,
    ) -> std::io::Result<()> {
        save_rgba_borrowed(self, path, Some(jpeg_quality))
    }

    /// Consuming variant of [`Self::save_with_quality`]: moves `self.data`
    /// straight into the encoder when an owned buffer is required (GIF),
    /// eliminating the last remaining pixel-buffer clone.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn save_owned_with_quality(
        self,
        path: &std::path::Path,
        jpeg_quality: u8,
    ) -> std::io::Result<()> {
        let (w, h) = self.validated_dims()?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        encode_rgba_atomic(
            &[],
            Some(self.data),
            w,
            h,
            ext.as_deref(),
            path,
            Some(jpeg_quality),
        )
    }

    /// Save dispatching format by file extension (PNG, JPEG, BMP, GIF, TIFF)
    /// using borrowed pixel encoding and atomic temp-file replacement.
    /// Unknown or missing extensions default to PNG.
    pub fn save_auto(&self, path: &std::path::Path) -> std::io::Result<()> {
        save_rgba_borrowed(self, path, None)
    }
}

/// Pack RGBA bytes into tightly packed RGB bytes in one pass (avoids cloning
/// the RGBA buffer before converting to RGB for JPEG encoding).
fn rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((rgba.len() / 4) * 3);
    for &[r, g, b, _] in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&[r, g, b]);
    }
    rgb
}

/// Encode an RGBA pixel buffer atomically to `path`.
///
/// Accepts either a borrowed slice `borrowed` or an owned `owned` buffer so
/// PNG, TIFF, and BMP never copy pixels, JPEG performs a single RGBA->RGB
/// packing pass without an intermediate RGBA clone, and GIF reuses `owned`
/// directly when available.
fn encode_rgba_atomic(
    borrowed: &[u8],
    owned: Option<Vec<u8>>,
    w: u32,
    h: u32,
    ext: Option<&str>,
    path: &std::path::Path,
    jpeg_quality: Option<u8>,
) -> std::io::Result<()> {
    let mut owned = owned;
    crate::config::atomic_write_with(path, |file| {
        use image::ImageEncoder as _;
        use std::io::Write;
        let mut writer = std::io::BufWriter::new(file);
        let data: &[u8] = owned.as_deref().unwrap_or(borrowed);
        match ext {
            Some("jpg" | "jpeg") => {
                let rgb = rgba_to_rgb(data);
                let mut enc = match jpeg_quality {
                    Some(q) => image::codecs::jpeg::JpegEncoder::new_with_quality(
                        &mut writer,
                        q.clamp(1, 100),
                    ),
                    None => image::codecs::jpeg::JpegEncoder::new(&mut writer),
                };
                enc.encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            Some("bmp") => {
                let mut enc = image::codecs::bmp::BmpEncoder::new(&mut writer);
                enc.encode(data, w, h, image::ExtendedColorType::Rgba8)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            Some("gif") => {
                // speed=30 keeps NeuQuant quantization fast even on ultra-wide
                // multi-monitor screenshots (e.g. 7680x1600) instead of stalling
                // at default speed=1.
                let raw = owned.take().unwrap_or_else(|| borrowed.to_vec());
                let buf: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(w, h, raw)
                    .ok_or_else(|| {
                        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid RGBA buffer")
                    })?;
                let mut enc = image::codecs::gif::GifEncoder::new_with_speed(&mut writer, 30);
                enc.encode_frame(image::Frame::new(buf))
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            Some("tif" | "tiff") => {
                let enc = image::codecs::tiff::TiffEncoder::new(&mut writer);
                enc.write_image(data, w, h, image::ExtendedColorType::Rgba8)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            _ => {
                let enc = image::codecs::png::PngEncoder::new(&mut writer);
                enc.write_image(data, w, h, image::ExtendedColorType::Rgba8)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
        }
        writer.flush()
    })
}

/// Atomically save a borrowed `RgbaImage` using zero-copy encoders for PNG,
/// BMP, TIFF, and direct RGBA->RGB packing for JPEG. Only GIF allocates an
/// owned `Vec<u8>` (required by `image::Frame::new`).
pub fn save_rgba_borrowed(
    img: &RgbaImage,
    path: &std::path::Path,
    jpeg_quality: Option<u8>,
) -> std::io::Result<()> {
    let (w, h) = img.validated_dims()?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    encode_rgba_atomic(&img.data, None, w, h, ext.as_deref(), path, jpeg_quality)
}

/// Atomically save an `Arc<RgbaImage>` using zero-copy borrowed encoding for
/// PNG, BMP, TIFF, direct RGBA->RGB packing for JPEG, and zero-clone buffer
/// reuse via `Arc::try_unwrap` for GIF when the `Arc` is uniquely owned.
pub fn save_arc_rgba_to_path(
    img: std::sync::Arc<RgbaImage>,
    path: &std::path::Path,
    jpeg_quality: Option<u8>,
) -> std::io::Result<()> {
    let (w, h) = img.validated_dims()?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    if ext.as_deref() == Some("gif") {
        let owned_data = match std::sync::Arc::try_unwrap(img) {
            Ok(owned) => owned.data,
            Err(shared) => shared.data.clone(),
        };
        encode_rgba_atomic(
            &[],
            Some(owned_data),
            w,
            h,
            ext.as_deref(),
            path,
            jpeg_quality,
        )
    } else {
        encode_rgba_atomic(&img.data, None, w, h, ext.as_deref(), path, jpeg_quality)
    }
}

/// Convert a bottom-up 24-bit DIB (what `CreateDIBSection` with a negative
/// `biHeight` gives, and what the capture path produces) into top-down RGBA.
///
/// `stride` is the DIB's row stride in bytes, which GDI pads to a
/// 4-byte boundary — reading `width * 3` per row is the classic way to get
/// a diagonally-skewed screenshot.
///
/// # Safety
/// - `bits` must be non-null and valid for reads of at least `height * stride`
///   bytes when `height > 0` and `width > 0`.
/// - `stride` must be at least `width * 3`, and `height * stride` must not
///   overflow `isize`.
pub unsafe fn dib24_to_rgba(
    bits: *const u8,
    width: usize,
    height: usize,
    stride: usize,
) -> RgbaImage {
    let mut out = RgbaImage::new(width, height);
    for y in 0..height {
        // biHeight < 0 means bottom-up, so row 0 of the output is the last
        // row of the DIB.
        let src_row = height - 1 - y;
        let src = std::slice::from_raw_parts(bits.add(src_row * stride), width * 3);
        for x in 0..width {
            let b = src[x * 3];
            let g = src[x * 3 + 1];
            let r = src[x * 3 + 2];
            let i = out.idx(x, y);
            out.data[i] = r;
            out.data[i + 1] = g;
            out.data[i + 2] = b;
            out.data[i + 3] = 255;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_clamps_and_never_panics() {
        let img = RgbaImage::new(4, 4);
        assert_eq!(img.crop(-10, -10, 100, 100).data.len(), 4 * 4 * 4);
        assert!(img.crop(100, 100, 10, 10).data.is_empty());
        assert_eq!(img.crop(1, 1, 2, 2).data.len(), 2 * 2 * 4);
    }

    #[test]
    fn crop_is_the_right_pixels() {
        let mut img = RgbaImage::new(4, 4);
        // Mark (2,3) distinctly.
        let i = img.idx(2, 3);
        img.data[i..i + 4].copy_from_slice(&[1, 2, 3, 255]);
        let c = img.crop(2, 3, 1, 1);
        assert_eq!(c.data, vec![1, 2, 3, 255]);
    }

    /// A bottom-up DIB must come out the right way up. This is the bug that
    /// produces an upside-down screenshot, and the stride padding is the
    /// bug that produces a sheared one.
    #[test]
    fn dib24_is_unflipped_and_stride_aware() {
        let w = 3;
        let h = 2;
        let stride = 16; // 3*3 = 9 padded up to 16, as GDI does
        let mut dib = vec![0u8; stride * h];
        // DIB row 0 (bottom of the image) = pixel (0,1) red.
        dib[0] = 0; // B
        dib[1] = 0; // G
        dib[2] = 255; // R
                      // DIB row 1 (top of the image) = pixel (0,0) green.
        dib[stride] = 0;
        dib[stride + 1] = 255;
        dib[stride + 2] = 0;

        let img = unsafe { dib24_to_rgba(dib.as_ptr(), w, h, stride) };
        assert_eq!(
            img.get_rgb(0, 0),
            [0, 255, 0],
            "row 0 must be the DIB's last row"
        );
        assert_eq!(img.get_rgb(0, 1), [255, 0, 0]);
        // Padding bytes must not leak into the image.
        assert_eq!(img.get_rgb(1, 0), [0, 0, 0]);
    }

    #[test]
    fn png_round_trips_through_disk() {
        let dir = std::env::temp_dir();
        let path = dir.join("fsc_rs_image_test.png");
        let mut img = RgbaImage::new(2, 2);
        img.data[0] = 10;
        img.data[1] = 20;
        img.data[2] = 30;
        img.data[3] = 255;
        img.save_png(&path).expect("save");
        let loaded = image::open(&path).expect("load").to_rgba8();
        assert_eq!(loaded.width() as usize, 2);
        assert_eq!(loaded.get_pixel(0, 0).0, [10, 20, 30, 255]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn save_auto_dispatches_all_supported_formats() {
        let dir = std::env::temp_dir();
        let mut img = RgbaImage::new(4, 3);
        for y in 0..3 {
            for x in 0..4 {
                img.put(x, y, [200, 100, 50, 255]);
            }
        }
        let cases = [
            ("fsc_rs_auto_test.png", image::ImageFormat::Png),
            ("fsc_rs_auto_test.jpg", image::ImageFormat::Jpeg),
            ("fsc_rs_auto_test.jpeg", image::ImageFormat::Jpeg),
            ("fsc_rs_auto_test.bmp", image::ImageFormat::Bmp),
            ("fsc_rs_auto_test.gif", image::ImageFormat::Gif),
            ("fsc_rs_auto_test.tif", image::ImageFormat::Tiff),
            ("fsc_rs_auto_test.tiff", image::ImageFormat::Tiff),
            ("fsc_rs_auto_test_noext", image::ImageFormat::Png),
        ];
        for (name, expected_fmt) in cases {
            let path = dir.join(name);
            img.save_auto(&path)
                .unwrap_or_else(|e| panic!("save_auto failed for {name}: {e}"));
            let bytes = std::fs::read(&path).expect("read saved file");
            let detected = image::guess_format(&bytes).expect("guess format");
            assert_eq!(detected, expected_fmt, "format mismatch for {name}");
            let loaded = RgbaImage::load_image(&path).expect("load back");
            assert_eq!((loaded.width, loaded.height), (4, 3), "size for {name}");
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn borrowed_and_arc_encoding_preserve_pixels_and_leave_no_temp_files() {
        let dir = std::env::temp_dir().join(format!(
            "fsc_rs_borrowed_encode_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp test dir");

        let mut img = RgbaImage::new(4, 3);
        for y in 0..3 {
            for x in 0..4 {
                img.put(x, y, [40 + (x as u8) * 30, 80 + (y as u8) * 40, 180, 255]);
            }
        }

        // Lossless formats must round-trip exact RGB(A) pixels via Arc save.
        for (name, lossless) in [
            ("out.png", true),
            ("out.bmp", true),
            ("out.tif", true),
            ("out.jpg", false),
            ("out.gif", false),
        ] {
            let path = dir.join(name);
            let arc = std::sync::Arc::new(img.clone());
            save_arc_rgba_to_path(arc, &path, Some(90))
                .unwrap_or_else(|e| panic!("save_arc_rgba_to_path failed for {name}: {e}"));
            let loaded = RgbaImage::load_image(&path).expect("decode saved image");
            assert_eq!((loaded.width, loaded.height), (4, 3), "dims for {name}");
            if lossless {
                assert_eq!(loaded.get(0, 0), img.get(0, 0), "pixel (0,0) for {name}");
                assert_eq!(loaded.get(3, 2), img.get(3, 2), "pixel (3,2) for {name}");
            }
            let _ = std::fs::remove_file(&path);
        }

        // Shared Arc GIF still succeeds (clones only when shared).
        let shared = std::sync::Arc::new(img.clone());
        let shared_gif = dir.join("shared.gif");
        save_arc_rgba_to_path(std::sync::Arc::clone(&shared), &shared_gif, None)
            .expect("shared Arc GIF save");
        assert!(shared_gif.exists());
        let _ = std::fs::remove_file(&shared_gif);

        // Error case leaves no .tmp.* files behind.
        let bad = std::sync::Arc::new(RgbaImage::new(0, 0));
        assert!(save_arc_rgba_to_path(bad, &dir.join("empty.png"), None).is_err());

        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .collect();
        assert!(leftovers.is_empty(), "leftover files found: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_owned_with_quality_round_trips_all_formats() {
        let dir = std::env::temp_dir();
        let cases = [
            ("fsc_rs_owned_test.png", image::ImageFormat::Png),
            ("fsc_rs_owned_test.jpg", image::ImageFormat::Jpeg),
            ("fsc_rs_owned_test.bmp", image::ImageFormat::Bmp),
            ("fsc_rs_owned_test.gif", image::ImageFormat::Gif),
            ("fsc_rs_owned_test.tif", image::ImageFormat::Tiff),
        ];
        for (name, expected_fmt) in cases {
            let mut img = RgbaImage::new(4, 3);
            for y in 0..3 {
                for x in 0..4 {
                    img.put(x, y, [40, 120, 220, 255]);
                }
            }
            let path = dir.join(name);
            img.save_owned_with_quality(&path, 85)
                .unwrap_or_else(|e| panic!("save_owned_with_quality failed for {name}: {e}"));
            let bytes = std::fs::read(&path).expect("read saved file");
            assert_eq!(
                image::guess_format(&bytes).expect("guess format"),
                expected_fmt,
                "format mismatch for {name}"
            );
            let loaded = RgbaImage::load_image(&path).expect("load back");
            assert_eq!((loaded.width, loaded.height), (4, 3), "size for {name}");
            let _ = std::fs::remove_file(&path);
        }
    }
}
