use std::path::Path;

pub const MAX_IMAGE_BYTES: usize = 25 * 1024 * 1024;
const MAX_DIB_DIMENSION: i32 = 16_384;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub extension: String,
    pub original_name: Option<String>,
}

/// Detects supported raster image formats from magic bytes and returns `(mime_type, extension)`.
#[must_use]
pub fn detect_image_format(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return Some(("image/png", "png"));
    }
    if bytes.len() >= 3 && bytes[..3] == [0xFF, 0xD8, 0xFF] {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some(("image/gif", "gif"));
    }
    if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        return Some(("image/bmp", "bmp"));
    }
    None
}

/// Reads a local image file up to [`MAX_IMAGE_BYTES`] and validates its magic bytes.
pub fn read_image_file(path: &Path) -> Result<CapturedImage, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("failed to stat image file: {e}"))?;
    if !meta.is_file() {
        return Err("dropped path is not a regular file".to_string());
    }
    if meta.len() == 0 || meta.len() > MAX_IMAGE_BYTES as u64 {
        return Err(format!(
            "image file size {} outside allowed 1..={} bytes",
            meta.len(),
            MAX_IMAGE_BYTES
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("failed to read image file: {e}"))?;
    let (mime_type, extension) = detect_image_format(&bytes)
        .ok_or_else(|| "unsupported or unrecognized image format".to_string())?;
    let original_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(ToString::to_string);

    Ok(CapturedImage {
        bytes,
        mime_type: mime_type.to_string(),
        extension: extension.to_string(),
        original_name,
    })
}

/// Encodes 8-bit RGBA pixels into a standard PNG byte stream using stored DEFLATE blocks.
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("PNG dimensions must be non-zero".to_string());
    }
    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "image pixel buffer size overflow".to_string())?;
    if rgba.len() != expected_len {
        return Err(format!(
            "RGBA buffer length {} does not match {}x{}x4 ({})",
            rgba.len(),
            width,
            height,
            expected_len
        ));
    }

    let row_bytes = (width as usize) * 4;
    let raw_scanlines_len = (row_bytes + 1)
        .checked_mul(height as usize)
        .ok_or_else(|| "PNG scanline buffer size overflow".to_string())?;
    let mut raw_scanlines = Vec::with_capacity(raw_scanlines_len);
    for y in 0..(height as usize) {
        raw_scanlines.push(0u8); // Filter type 0 (None)
        let start = y * row_bytes;
        raw_scanlines.extend_from_slice(&rgba[start..(start + row_bytes)]);
    }

    let zlib = wrap_zlib_stored(&raw_scanlines);

    let mut out = Vec::with_capacity(64 + zlib.len());
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type RGBA
    ihdr[10] = 0; // compression
    ihdr[11] = 0; // filter
    ihdr[12] = 0; // interlace
    write_png_chunk(&mut out, *b"IHDR", &ihdr);
    write_png_chunk(&mut out, *b"IDAT", &zlib);
    write_png_chunk(&mut out, *b"IEND", &[]);
    Ok(out)
}

/// Converts a Windows `CF_DIB` or `CF_DIBV5` buffer into an encoded PNG image.
pub fn dib_to_png(dib_bytes: &[u8]) -> Result<Vec<u8>, String> {
    if dib_bytes.len() < 40 {
        return Err("DIB buffer smaller than BITMAPINFOHEADER".to_string());
    }

    let bi_size = read_u32_le(dib_bytes, 0)? as usize;
    if bi_size < 40 || bi_size > dib_bytes.len() {
        return Err(format!("invalid DIB header size {bi_size}"));
    }

    let raw_width = read_i32_le(dib_bytes, 4)?;
    let raw_height = read_i32_le(dib_bytes, 8)?;
    let planes = read_u16_le(dib_bytes, 12)?;
    let bit_count = read_u16_le(dib_bytes, 14)?;
    let compression = read_u32_le(dib_bytes, 16)?;
    let clr_used = read_u32_le(dib_bytes, 32)?;

    if planes != 1 {
        return Err(format!("unsupported DIB plane count {planes}"));
    }
    if raw_width <= 0 || raw_width > MAX_DIB_DIMENSION {
        return Err(format!("unsupported DIB width {raw_width}"));
    }
    let top_down = raw_height < 0;
    let abs_height = raw_height.checked_abs().unwrap_or(0);
    if abs_height <= 0 || abs_height > MAX_DIB_DIMENSION {
        return Err(format!("unsupported DIB height {raw_height}"));
    }

    let width = raw_width as u32;
    let height = abs_height as u32;

    const BI_RGB: u32 = 0;
    const BI_BITFIELDS: u32 = 3;

    let (pixel_offset, r_mask, g_mask, b_mask, a_mask) = match (bit_count, compression) {
        (24, BI_RGB) => {
            let extra_palette = if bi_size == 40 {
                (clr_used as usize).saturating_mul(4)
            } else {
                0
            };
            (bi_size + extra_palette, 0, 0, 0, 0)
        }
        (32, BI_RGB) => {
            let extra_palette = if bi_size == 40 {
                (clr_used as usize).saturating_mul(4)
            } else {
                0
            };
            (
                bi_size + extra_palette,
                0x00FF_0000,
                0x0000_FF00,
                0x0000_00FF,
                0xFF00_0000,
            )
        }
        (32, BI_BITFIELDS) => {
            if bi_size == 40 {
                if dib_bytes.len() < 52 {
                    return Err("DIB BI_BITFIELDS missing channel masks".to_string());
                }
                let r = read_u32_le(dib_bytes, 40)?;
                let g = read_u32_le(dib_bytes, 44)?;
                let b = read_u32_le(dib_bytes, 48)?;
                (52, r, g, b, 0)
            } else if bi_size >= 56 {
                let r = read_u32_le(dib_bytes, 40)?;
                let g = read_u32_le(dib_bytes, 44)?;
                let b = read_u32_le(dib_bytes, 48)?;
                let a = read_u32_le(dib_bytes, 52)?;
                (bi_size, r, g, b, a)
            } else {
                return Err(format!(
                    "unsupported DIB header size {bi_size} for BI_BITFIELDS"
                ));
            }
        }
        _ => {
            return Err(format!(
                "unsupported DIB format: {bit_count} bpp, compression {compression}"
            ));
        }
    };

    let bytes_per_pixel = usize::from(bit_count / 8);
    let unpadded_stride = (width as usize)
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| "DIB row stride overflow".to_string())?;
    let row_stride = (unpadded_stride + 3) & !3;
    let total_pixel_bytes = row_stride
        .checked_mul(height as usize)
        .ok_or_else(|| "DIB total pixel byte size overflow".to_string())?;

    if pixel_offset
        .checked_add(total_pixel_bytes)
        .is_none_or(|end| end > dib_bytes.len())
    {
        return Err("DIB pixel buffer truncated".to_string());
    }

    let pixel_data = &dib_bytes[pixel_offset..];
    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
    let mut any_non_zero_alpha = false;

    for y in 0..(height as usize) {
        let src_y = if top_down {
            y
        } else {
            (height as usize) - 1 - y
        };
        let src_row = &pixel_data[(src_y * row_stride)..(src_y * row_stride + unpadded_stride)];
        let dst_row = &mut rgba[(y * (width as usize) * 4)..((y + 1) * (width as usize) * 4)];

        if bit_count == 24 {
            for x in 0..(width as usize) {
                let s = x * 3;
                let d = x * 4;
                dst_row[d] = src_row[s + 2];
                dst_row[d + 1] = src_row[s + 1];
                dst_row[d + 2] = src_row[s];
                dst_row[d + 3] = 0xFF;
            }
            any_non_zero_alpha = true;
        } else {
            for x in 0..(width as usize) {
                let s = x * 4;
                let d = x * 4;
                let word = u32::from_le_bytes([
                    src_row[s],
                    src_row[s + 1],
                    src_row[s + 2],
                    src_row[s + 3],
                ]);
                let r = extract_channel(word, r_mask);
                let g = extract_channel(word, g_mask);
                let b = extract_channel(word, b_mask);
                let a = if a_mask == 0 {
                    0xFF
                } else {
                    extract_channel(word, a_mask)
                };
                if a != 0 {
                    any_non_zero_alpha = true;
                }
                dst_row[d] = r;
                dst_row[d + 1] = g;
                dst_row[d + 2] = b;
                dst_row[d + 3] = a;
            }
        }
    }

    // Windows 32-bit BI_RGB / GDI screenshots often zero the alpha byte across the whole bitmap.
    if !any_non_zero_alpha {
        for px in rgba.chunks_exact_mut(4) {
            px[3] = 0xFF;
        }
    }

    encode_png_rgba(width, height, &rgba)
}

fn extract_channel(word: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let shifted_mask = mask >> shift;
    let bits = 32 - shifted_mask.leading_zeros();
    let val = (word & mask) >> shift;
    if bits == 8 {
        u8::try_from(val).unwrap_or(0)
    } else if bits == 0 {
        0
    } else if bits < 8 {
        let max_val = (1u32 << bits) - 1;
        u8::try_from((val * 255 + max_val / 2) / max_val).unwrap_or(0)
    } else {
        u8::try_from(val >> (bits - 8)).unwrap_or(0)
    }
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| "unexpected end of DIB header".to_string())?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| "unexpected end of DIB header".to_string())?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_i32_le(bytes: &[u8], offset: usize) -> Result<i32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| "unexpected end of DIB header".to_string())?;
    Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn wrap_zlib_stored(raw: &[u8]) -> Vec<u8> {
    const MAX_BLOCK: usize = 65_535;
    let block_count = if raw.is_empty() {
        1
    } else {
        raw.len().div_ceil(MAX_BLOCK)
    };
    let mut out = Vec::with_capacity(2 + raw.len() + block_count * 5 + 4);
    out.push(0x78); // CMF: deflate, 32K window
    out.push(0x01); // FLG: no dict, fastest, FCHECK valid (0x7801 % 31 == 0)

    if raw.is_empty() {
        out.push(0x01); // BFINAL=1, BTYPE=00 (stored)
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    } else {
        let mut pos = 0;
        while pos < raw.len() {
            let end = (pos + MAX_BLOCK).min(raw.len());
            let chunk = &raw[pos..end];
            let is_final = end == raw.len();
            let len_u16 = u16::try_from(chunk.len()).unwrap_or(u16::MAX);
            out.push(u8::from(is_final));
            out.extend_from_slice(&len_u16.to_le_bytes());
            out.extend_from_slice(&(!len_u16).to_le_bytes());
            out.extend_from_slice(chunk);
            pos = end;
        }
    }

    let adler = adler32(raw);
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

fn crc32_ieee(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) {
    let len = u32::try_from(data.len()).unwrap_or(0);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_ieee(&chunk_type, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

#[cfg(windows)]
pub(crate) mod windows_clipboard {
    use std::ffi::c_void;
    use std::path::PathBuf;

    use windows::Win32::Foundation::{HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP};
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
    use windows::core::PCWSTR;

    use super::{CapturedImage, MAX_IMAGE_BYTES, detect_image_format, dib_to_png, read_image_file};

    struct ClipboardGuard;

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: Balanced `CloseClipboard` for an opened clipboard session.
            let _ = unsafe { CloseClipboard() };
        }
    }

    struct GlobalLockGuard(HGLOBAL);

    impl Drop for GlobalLockGuard {
        fn drop(&mut self) {
            // SAFETY: Unlock global clipboard memory locked via `GlobalLock`.
            let _ = unsafe { GlobalUnlock(self.0) };
        }
    }

    fn read_hglobal_bytes(hmem: HGLOBAL) -> Option<Vec<u8>> {
        if hmem.is_invalid() {
            return None;
        }
        // SAFETY: `hmem` is a valid clipboard global memory handle owned by the system while clipboard is open.
        let size = unsafe { GlobalSize(hmem) };
        if size == 0 || size > MAX_IMAGE_BYTES {
            return None;
        }
        // SAFETY: Locking `hmem` returns a readable pointer valid until `GlobalUnlock`.
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() {
            return None;
        }
        let _unlock = GlobalLockGuard(hmem);
        // SAFETY: `ptr` points to `size` initialized bytes within the locked `HGLOBAL`.
        let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size) };
        Some(slice.to_vec())
    }

    /// Reads image file paths from an `HDROP` handle.
    ///
    /// Note: callers handling `WM_DROPFILES` must call `DragFinish(hdrop)`, whereas callers
    /// reading clipboard `CF_HDROP` must NOT call `DragFinish`.
    pub(crate) fn extract_hdrop_images(hdrop: HDROP) -> Vec<CapturedImage> {
        if hdrop.is_invalid() {
            return Vec::new();
        }
        // SAFETY: Passing `u32::MAX` queries the number of dropped files in `hdrop`.
        let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
        let mut images = Vec::new();
        for idx in 0..count {
            // SAFETY: Passing `None` buffer queries required UTF-16 character length (excluding NUL).
            let len = unsafe { DragQueryFileW(hdrop, idx, None) } as usize;
            if len == 0 || len > 32_768 {
                continue;
            }
            let mut buf = vec![0u16; len + 1];
            // SAFETY: `buf` has capacity `len + 1` UTF-16 code units.
            let copied = unsafe { DragQueryFileW(hdrop, idx, Some(&mut buf)) } as usize;
            if copied == 0 {
                continue;
            }
            let path = PathBuf::from(String::from_utf16_lossy(&buf[..copied]));
            if let Ok(img) = read_image_file(&path) {
                images.push(img);
            }
        }
        images
    }

    /// Attempts to read an image (PNG, DIBV5, DIB, or dropped image files) from the Windows clipboard.
    /// Returns `None` if no supported image format is present so text pastes continue normally.
    pub(crate) fn try_read_clipboard_images(owner: HWND) -> Option<Vec<CapturedImage>> {
        // SAFETY: Opening clipboard scoped to `owner` and closed unconditionally by `ClipboardGuard`.
        if unsafe { OpenClipboard(owner) }.is_err() {
            return None;
        }
        let _guard = ClipboardGuard;

        let png_name: Vec<u16> = "PNG\0".encode_utf16().collect();
        // SAFETY: Register/lookup standard `"PNG"` clipboard format ID.
        let cf_png = unsafe { RegisterClipboardFormatW(PCWSTR::from_raw(png_name.as_ptr())) };
        if cf_png != 0
            && unsafe { IsClipboardFormatAvailable(cf_png) }.is_ok()
            && let Ok(handle) = unsafe { GetClipboardData(cf_png) }
            && let Some(bytes) = read_hglobal_bytes(HGLOBAL(handle.0))
            && detect_image_format(&bytes).is_some_and(|(mime, _)| mime == "image/png")
        {
            return Some(vec![CapturedImage {
                bytes,
                mime_type: "image/png".to_string(),
                extension: "png".to_string(),
                original_name: None,
            }]);
        }

        for fmt in [u32::from(CF_DIBV5.0), u32::from(CF_DIB.0)] {
            if unsafe { IsClipboardFormatAvailable(fmt) }.is_ok()
                && let Ok(handle) = unsafe { GetClipboardData(fmt) }
                && let Some(dib) = read_hglobal_bytes(HGLOBAL(handle.0))
                && let Ok(png) = dib_to_png(&dib)
            {
                return Some(vec![CapturedImage {
                    bytes: png,
                    mime_type: "image/png".to_string(),
                    extension: "png".to_string(),
                    original_name: None,
                }]);
            }
        }

        let cf_hdrop = u32::from(CF_HDROP.0);
        if unsafe { IsClipboardFormatAvailable(cf_hdrop) }.is_ok()
            && let Ok(handle) = unsafe { GetClipboardData(cf_hdrop) }
        {
            let hdrop = HDROP(handle.0 as *mut c_void);
            let images = extract_hdrop_images(hdrop);
            if !images.is_empty() {
                return Some(images);
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_image_format_recognizes_supported_magic_bytes_and_rejects_text() {
        assert_eq!(
            detect_image_format(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00]),
            Some(("image/png", "png"))
        );
        assert_eq!(
            detect_image_format(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(("image/jpeg", "jpg"))
        );
        assert_eq!(
            detect_image_format(b"RIFF\x00\x00\x00\x00WEBP"),
            Some(("image/webp", "webp"))
        );
        assert_eq!(
            detect_image_format(b"GIF89a..."),
            Some(("image/gif", "gif"))
        );
        assert_eq!(
            detect_image_format(b"BM\x00\x00"),
            Some(("image/bmp", "bmp"))
        );
        assert_eq!(detect_image_format(b"plain text note"), None);
    }

    fn verify_png_chunks_and_dimensions(png: &[u8], expected_w: u32, expected_h: u32) -> Vec<u8> {
        assert!(png.len() > 33);
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

        let mut offset = 8usize;
        let mut saw_ihdr = false;
        let mut saw_iend = false;
        let mut idat_zlib = Vec::new();

        while offset < png.len() {
            let len = u32::from_be_bytes([
                png[offset],
                png[offset + 1],
                png[offset + 2],
                png[offset + 3],
            ]) as usize;
            let ctype: [u8; 4] = [
                png[offset + 4],
                png[offset + 5],
                png[offset + 6],
                png[offset + 7],
            ];
            let data = &png[(offset + 8)..(offset + 8 + len)];
            let expected_crc = u32::from_be_bytes([
                png[offset + 8 + len],
                png[offset + 9 + len],
                png[offset + 10 + len],
                png[offset + 11 + len],
            ]);
            assert_eq!(crc32_ieee(&ctype, data), expected_crc, "bad chunk CRC");

            match &ctype {
                b"IHDR" => {
                    saw_ihdr = true;
                    assert_eq!(
                        u32::from_be_bytes([data[0], data[1], data[2], data[3]]),
                        expected_w
                    );
                    assert_eq!(
                        u32::from_be_bytes([data[4], data[5], data[6], data[7]]),
                        expected_h
                    );
                    assert_eq!(data[8], 8);
                    assert_eq!(data[9], 6);
                }
                b"IDAT" => idat_zlib.extend_from_slice(data),
                b"IEND" => saw_iend = true,
                _ => {}
            }
            offset += 12 + len;
        }
        assert!(saw_ihdr && saw_iend);
        assert_eq!(idat_zlib[0], 0x78);
        assert_eq!(idat_zlib[1], 0x01);

        let stored_len = u16::from_le_bytes([idat_zlib[3], idat_zlib[4]]) as usize;
        let raw = &idat_zlib[7..(7 + stored_len)];
        let expected_adler = u32::from_be_bytes([
            idat_zlib[7 + stored_len],
            idat_zlib[8 + stored_len],
            idat_zlib[9 + stored_len],
            idat_zlib[10 + stored_len],
        ]);
        assert_eq!(adler32(raw), expected_adler);
        raw.to_vec()
    }

    #[test]
    fn dib_to_png_converts_bottom_up_32bit_and_top_down_24bit_to_valid_png() {
        // 1) 2x2 bottom-up 32-bit BI_RGB with zero alpha bytes (common Win32 screenshot DIB).
        let mut dib32 = vec![0u8; 40 + 2 * 2 * 4];
        dib32[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib32[4..8].copy_from_slice(&2i32.to_le_bytes());
        dib32[8..12].copy_from_slice(&2i32.to_le_bytes()); // bottom-up
        dib32[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib32[14..16].copy_from_slice(&32u16.to_le_bytes());
        // Bottom row (y=1 in PNG): Blue=(255,0,0,0), White=(255,255,255,0)
        dib32[40..44].copy_from_slice(&[255, 0, 0, 0]);
        dib32[44..48].copy_from_slice(&[255, 255, 255, 0]);
        // Top row (y=0 in PNG): Red=(0,0,255,0), Green=(0,255,0,0)
        dib32[48..52].copy_from_slice(&[0, 0, 255, 0]);
        dib32[52..56].copy_from_slice(&[0, 255, 0, 0]);

        let png32 = dib_to_png(&dib32).expect("32-bit dib to png");
        let raw32 = verify_png_chunks_and_dimensions(&png32, 2, 2);
        // Row 0 (filter 0 + Red + Green), Row 1 (filter 0 + Blue + White), all opaque alpha 255.
        assert_eq!(
            raw32,
            vec![
                0, 255, 0, 0, 255, 0, 255, 0, 255, // row 0
                0, 0, 0, 255, 255, 255, 255, 255, 255, // row 1
            ]
        );

        // 2) 1x2 top-down 24-bit BI_RGB (row stride padded from 3 bytes -> 4 bytes).
        let mut dib24 = vec![0u8; 40 + 2 * 4];
        dib24[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib24[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib24[8..12].copy_from_slice(&(-2i32).to_le_bytes()); // top-down
        dib24[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib24[14..16].copy_from_slice(&24u16.to_le_bytes());
        // Row 0 BGR: (10, 20, 30), pad=0
        dib24[40..44].copy_from_slice(&[10, 20, 30, 0]);
        // Row 1 BGR: (40, 50, 60), pad=0
        dib24[44..48].copy_from_slice(&[40, 50, 60, 0]);

        let png24 = dib_to_png(&dib24).expect("24-bit dib to png");
        let raw24 = verify_png_chunks_and_dimensions(&png24, 1, 2);
        assert_eq!(raw24, vec![0, 30, 20, 10, 255, 0, 60, 50, 40, 255]);
    }

    #[test]
    fn read_image_file_accepts_valid_png_and_rejects_non_image() {
        let dir = tempfile::tempdir().expect("tempdir");
        let png_bytes = encode_png_rgba(1, 1, &[12, 34, 56, 255]).expect("encode 1x1 png");
        let png_path = dir.path().join("shot.png");
        std::fs::write(&png_path, &png_bytes).expect("write png");

        let img = read_image_file(&png_path).expect("read png image");
        assert_eq!(img.mime_type, "image/png");
        assert_eq!(img.extension, "png");
        assert_eq!(img.original_name.as_deref(), Some("shot.png"));
        assert_eq!(img.bytes, png_bytes);

        let txt_path = dir.path().join("notes.txt");
        std::fs::write(&txt_path, b"not an image").expect("write txt");
        assert!(read_image_file(&txt_path).is_err());
    }
}
