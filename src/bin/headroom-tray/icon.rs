//! The tray icon's picture: the badge number drawn with the system's fonts at the taskbar's own small-icon size, so
//! Explorer never rescales it (a scaled 32-pixel icon makes the digits soft).

use std::ffi::c_void;
use std::ptr::null_mut;

use headroom::tray_view::{self, View};
use tray_icon::Icon;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DeleteDC, DeleteObject, FF_DONTCARE,
    GdiFlush, GetTextFaceW, HDC, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint, OUT_DEFAULT_PRECIS, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::SM_CXSMICON;

/// The number's font: bold, with digits wide enough to read at 16 pixels.
const FACE: &str = "Segoe UI";
const WEIGHT: u32 = 700;

/// Small-icon size on the primary monitor, where the notification area normally is: 16 at 100 %, 24 at 150 %.
pub fn size() -> i32 {
    // SAFETY: plain queries with valid out-pointers.
    unsafe {
        let m = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) != 0 {
            dx = 96;
        }
        GetSystemMetricsForDpi(SM_CXSMICON, dx).clamp(16, 64)
    }
}

pub fn icon(view: &View, size: i32) -> Icon {
    let n = size.max(1) as usize;
    let rgba = tray_view::icon_rgba(view.level, n, &text_mask(&view.badge(), size));
    Icon::from_rgba(rgba, n as u32, n as u32).expect("size×size RGBA is always a valid icon")
}

/// Coverage (0–255 per pixel) of `text`, as large as fits with a pixel's margin, centred by its drawn pixels.
pub fn text_mask(text: &str, size: i32) -> Vec<u8> {
    mask_with(text, size, FACE, WEIGHT).0
}

/// [`text_mask`] in a given font; also returns the face Windows actually used.
pub fn mask_with(text: &str, size: i32, face: &str, weight: u32) -> (Vec<u8>, String) {
    let n = size.max(1) as usize;
    let mut out = vec![0u8; n * n];
    let mut used = String::new();
    let canvas = size.max(1) * 2; // room to draw at any offset, then measure the ink
    let wide: Vec<u16> = text.encode_utf16().collect();
    let face: Vec<u16> = face.encode_utf16().chain([0]).collect();
    // SAFETY: a memory DC with a DIB section of `canvas`² 32-bit pixels; every object selected into it is put back
    // and deleted before the DC is.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return (out, used);
        }
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = canvas;
        bi.bmiHeader.biHeight = -canvas; // top-down rows
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(dc);
            return (out, used);
        }
        let old_bmp = SelectObject(dc, bmp);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x00FF_FFFF);
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), (canvas * canvas * 4) as usize);
        for h in (6..=size.max(6)).rev() {
            pixels.fill(0);
            let font = CreateFontW(
                -h,
                0,
                0,
                0,
                weight as i32,
                0,
                0,
                0,
                u32::from(DEFAULT_CHARSET),
                u32::from(OUT_DEFAULT_PRECIS),
                u32::from(CLIP_DEFAULT_PRECIS),
                // grey-scale smoothing: ClearType's colour fringes would show on the tile
                u32::from(ANTIALIASED_QUALITY),
                u32::from(DEFAULT_PITCH | FF_DONTCARE),
                face.as_ptr(),
            );
            if font.is_null() {
                continue;
            }
            let old_font = SelectObject(dc, font);
            if used.is_empty() {
                used = face_of(dc);
            }
            TextOutW(dc, size / 4, size / 4, wide.as_ptr(), wide.len() as i32);
            GdiFlush();
            SelectObject(dc, old_font);
            DeleteObject(font);
            let Some((x0, y0, x1, y1)) = ink_box(pixels, canvas) else {
                continue;
            };
            let (w, hh) = (x1 - x0 + 1, y1 - y0 + 1);
            if (w <= size - 2 && hh <= size - 4) || h == 6 {
                let (ox, oy) = ((size - w) / 2 - x0, (size - hh) / 2 - y0);
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        let (tx, ty) = (x + ox, y + oy);
                        if (0..size).contains(&tx) && (0..size).contains(&ty) {
                            let p = ((y * canvas + x) * 4) as usize;
                            out[(ty * size + tx) as usize] = pixels[p].max(pixels[p + 1]).max(pixels[p + 2]);
                        }
                    }
                }
                break;
            }
        }
        SelectObject(dc, old_bmp);
        DeleteObject(bmp);
        DeleteDC(dc);
    }
    (out, used)
}

/// Bounding box `(x0, y0, x1, y1)` of the drawn pixels in a BGRA canvas.
fn ink_box(pixels: &[u8], canvas: i32) -> Option<(i32, i32, i32, i32)> {
    let mut b: Option<(i32, i32, i32, i32)> = None;
    for y in 0..canvas {
        for x in 0..canvas {
            let p = ((y * canvas + x) * 4) as usize;
            if pixels[p] | pixels[p + 1] | pixels[p + 2] != 0 {
                b = Some(match b {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
    }
    b
}

/// The face name selected in `dc` (Windows substitutes a fallback for a missing font).
unsafe fn face_of(dc: HDC) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: the buffer length is passed.
    let n = unsafe { GetTextFaceW(dc, buf.len() as i32, buf.as_mut_ptr()) };
    String::from_utf16_lossy(&buf[..(n.max(1) as usize - 1).min(buf.len())])
}

#[cfg(test)]
mod tests {
    use headroom::tray_view::{self, Level};

    use super::*;

    #[test]
    fn numbers_fit_and_are_centred() {
        for size in [16, 20, 24, 32] {
            for text in ["7", "44", "100"] {
                let m = text_mask(text, size);
                let n = size as usize;
                let cols: Vec<usize> = (0..n).filter(|&x| (0..n).any(|y| m[y * n + x] > 64)).collect();
                let rows: Vec<usize> = (0..n).filter(|&y| (0..n).any(|x| m[y * n + x] > 64)).collect();
                assert!(!cols.is_empty(), "{text} at {size} drew nothing");
                let (l, r) = (cols[0], n - 1 - cols[cols.len() - 1]);
                let (t, b) = (rows[0], n - 1 - rows[rows.len() - 1]);
                assert!(
                    l.abs_diff(r) <= 1 && t.abs_diff(b) <= 1,
                    "{text} at {size}: margins {l} {r} {t} {b}"
                );
                // three digits (only at 100 %) are bound by the width and come out smaller
                let min = if text.len() >= 3 { n * 2 / 5 } else { n / 2 };
                assert!(rows.len() >= min, "{text} at {size} is too small: {} rows", rows.len());
            }
        }
    }

    /// With HEADROOM_PREVIEW=<folder>: a sheet of icons (actual size, then 8× larger) in a few fonts.
    #[test]
    fn preview_sheet() {
        let Ok(dir) = std::env::var("HEADROOM_PREVIEW") else {
            return;
        };
        let faces = [
            ("Segoe UI", 700),
            ("Bahnschrift", 700),
            ("Bahnschrift SemiBold SemiConden", 400),
            ("Arial", 700),
        ];
        let cases = [
            ("7", Level::Ok),
            ("44", Level::Ok),
            ("82", Level::Warn),
            ("100", Level::Danger),
            ("–", Level::Unknown),
        ];
        let (zoom, size) = (8usize, 16i32);
        let cell = size as usize * zoom + 16;
        let (w, h) = (cell * cases.len() + 40, (cell + 40) * faces.len());
        let mut sheet = vec![0u8; w * h * 4];
        for px in sheet.as_chunks_mut::<4>().0.iter_mut() {
            px.copy_from_slice(&[16, 16, 16, 255]);
        }
        for (fi, (face, weight)) in faces.iter().enumerate() {
            for (ci, (text, level)) in cases.iter().enumerate() {
                let (mask, used) = mask_with(text, size, face, *weight);
                if ci == 0 {
                    println!("{face} → {used}");
                }
                let rgba = tray_view::icon_rgba(*level, size as usize, &mask);
                let n = size as usize;
                let (ox, oy) = (ci * cell + 8, fi * (cell + 40) + 8);
                for y in 0..n {
                    for x in 0..n {
                        let s = &rgba[(y * n + x) * 4..(y * n + x) * 4 + 4];
                        let a = f64::from(s[3]) / 255.0;
                        let blend = |c: u8| (f64::from(c) * a + 16.0 * (1.0 - a)).round() as u8;
                        let px = [blend(s[2]), blend(s[1]), blend(s[0]), 255];
                        // actual size above, zoomed below
                        let i = ((oy + y) * w + ox + x) * 4;
                        sheet[i..i + 4].copy_from_slice(&px);
                        for zy in 0..zoom {
                            for zx in 0..zoom {
                                let i = ((oy + 24 + y * zoom + zy) * w + ox + x * zoom + zx) * 4;
                                sheet[i..i + 4].copy_from_slice(&px);
                            }
                        }
                    }
                }
            }
        }
        crate::panel::tests::write_ppm(
            &std::path::Path::new(&dir).join("icons.ppm"),
            w as i32,
            h as i32,
            &sheet,
            [16, 16, 16],
        );
    }
}
