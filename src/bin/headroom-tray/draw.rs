//! The drawing kit shared by the panel and the taskbar widget: a 32-bit bitmap GDI can draw into, anti-aliased
//! rounded shapes (signed distances), fonts, and the colour tokens of both themes.

use std::ptr::null_mut;

use headroom::model::Vendor;
use headroom::panel_layout::Rect;
use headroom::tray_view::Level;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DeleteDC, DeleteObject, DrawTextW, FF_DONTCARE, HDC, HFONT,
    HGDIOBJ, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};

pub type Rgb = [u8; 3];

/// `a` blended toward `b` by `t` (0–1).
pub fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let f = |x: u8, y: u8| (f64::from(x) * (1.0 - t) + f64::from(y) * t).round() as u8;
    [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2])]
}

const fn hex(v: u32) -> Rgb {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// Colour tokens. Surfaces stack shell → card → tile; borders are already blended onto their surface.
pub struct Theme {
    pub shell: Rgb,
    pub card: Rgb,
    pub tile: Rgb,
    pub shell_border: Rgb,
    pub card_border: Rgb,
    pub tile_border: Rgb,
    pub text: Rgb,
    pub text2: Rgb,
    pub text3: Rgb,
    pub accent: Rgb,
    /// Bar track on a tile.
    pub track: Rgb,
    /// Black or white, for hover tints.
    pub tint: Rgb,
    pub shadow: f64,
    ok: Rgb,
    warn: Rgb,
    danger: Rgb,
    unknown: Rgb,
}

impl Theme {
    pub fn new(dark: bool) -> Theme {
        if dark {
            let (shell, card, tile, white) = (hex(0x14151A), hex(0x1C1E26), hex(0x111217), hex(0xFFFFFF));
            Theme {
                shell,
                card,
                tile,
                shell_border: mix(shell, white, 0.10),
                card_border: mix(card, white, 0.07),
                tile_border: mix(tile, white, 0.05),
                text: hex(0xF3F4F6),
                text2: hex(0x9CA3AF),
                text3: hex(0x6B7280),
                accent: hex(0x60A5FA),
                track: mix(tile, white, 0.12),
                tint: white,
                shadow: 0.48,
                ok: hex(0x22C55E),
                warn: hex(0xF59E0B),
                danger: hex(0xF43F5E),
                unknown: hex(0x6B7280),
            }
        } else {
            let (shell, card, tile, ink) = (hex(0xF8F9FB), hex(0xFFFFFF), hex(0xF1F3F7), hex(0x0F172A));
            Theme {
                shell,
                card,
                tile,
                shell_border: mix(shell, ink, 0.10),
                card_border: mix(card, ink, 0.08),
                tile_border: mix(tile, ink, 0.05),
                text: hex(0x111827),
                text2: hex(0x4B5563),
                text3: hex(0x6B7280),
                accent: hex(0x2563EB),
                track: mix(tile, ink, 0.10),
                tint: hex(0x000000),
                shadow: 0.18,
                ok: hex(0x16A34A),
                warn: hex(0xD97706),
                danger: hex(0xDC2626),
                unknown: hex(0x9CA3AF),
            }
        }
    }

    pub fn level(&self, l: Level) -> Rgb {
        match l {
            Level::Unknown => self.unknown,
            Level::Ok => self.ok,
            Level::Warn => self.warn,
            Level::Danger => self.danger,
        }
    }

    /// The tool's own colour for its mark (not a logo).
    pub fn vendor(&self, v: Vendor) -> Rgb {
        match v {
            Vendor::Claude => hex(0xE07B54),
            Vendor::Codex => hex(0x818CF8),
            Vendor::Agy => hex(0x38BDF8),
        }
    }
}

/// The mark's letter.
pub fn vendor_letter(v: Vendor) -> &'static str {
    match v {
        Vendor::Claude => "C",
        Vendor::Codex => "G",
        Vendor::Agy => "A",
    }
}

/// A 32-bit top-down bitmap selected into a memory DC: GDI draws into it and its pixels (BGRA) are reachable.
pub struct Canvas {
    pub dc: HDC,
    bmp: HGDIOBJ,
    old: HGDIOBJ,
    bits: *mut u8,
    pub w: i32,
    pub h: i32,
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Option<Canvas> {
        if w <= 0 || h <= 0 {
            return None;
        }
        // SAFETY: a memory DC and a DIB section of w×h 32-bit pixels; both are released in Drop.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB;
            let mut bits = null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp);
            SetBkMode(dc, TRANSPARENT as i32);
            Some(Canvas {
                dc,
                bmp,
                old,
                bits: bits.cast(),
                w,
                h,
            })
        }
    }

    pub fn pixels(&mut self) -> &mut [u8] {
        // SAFETY: the DIB section holds exactly w×h×4 bytes for as long as the canvas lives.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) }
    }

    /// Every pixel the same opaque colour.
    pub fn clear(&mut self, rgb: Rgb) {
        for px in self.pixels().as_chunks_mut::<4>().0.iter_mut() {
            *px = [rgb[2], rgb[1], rgb[0], 255];
        }
    }

    /// Fills a rounded box, anti-aliased, `opacity` over what is there.
    pub fn round(&mut self, b: Box2, radius: f64, rgb: Rgb, opacity: f64) {
        let (w, h) = (self.w, self.h);
        let p = self.pixels();
        let (x0, x1) = ((b.x0.floor() as i32).max(0), (b.x1.ceil() as i32).min(w));
        let (y0, y1) = ((b.y0.floor() as i32).max(0), (b.y1.ceil() as i32).min(h));
        for y in y0..y1 {
            for x in x0..x1 {
                let a = (0.5 - b.distance(f64::from(x) + 0.5, f64::from(y) + 0.5, radius)).clamp(0.0, 1.0) * opacity;
                if a <= 0.0 {
                    continue;
                }
                let i = ((y * w + x) * 4) as usize;
                for k in 0..3 {
                    p[i + k] = (f64::from(p[i + k]) * (1.0 - a) + f64::from(rgb[2 - k]) * a).round() as u8;
                }
            }
        }
    }

    /// One line (or `flags` with DT_WORDBREAK for more) in `r` (physical pixels).
    pub fn text(&self, r: Box2, text: &str, font: HFONT, rgb: Rgb, flags: u32) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = r.to_rect();
        // SAFETY: draws into our own DC with a font that outlives the call.
        unsafe {
            let old = SelectObject(self.dc, font);
            SetTextColor(self.dc, colorref(rgb));
            DrawTextW(self.dc, wide.as_ptr(), wide.len() as i32, &mut rc, flags);
            SelectObject(self.dc, old);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: puts the original bitmap back before deleting ours and the DC.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

pub fn colorref(rgb: Rgb) -> u32 {
    u32::from(rgb[0]) | (u32::from(rgb[1]) << 8) | (u32::from(rgb[2]) << 16)
}

/// A rectangle in physical pixels with fractional edges.
#[derive(Clone, Copy, Debug)]
pub struct Box2 {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Box2 {
    /// A layout rectangle scaled and offset by `m` physical pixels (the shadow margin).
    pub fn of(r: &Rect, scale: f64, m: i32) -> Box2 {
        let m = f64::from(m);
        Box2 {
            x0: m + f64::from(r.x) * scale,
            y0: m + f64::from(r.y) * scale,
            x1: m + f64::from(r.right()) * scale,
            y1: m + f64::from(r.bottom()) * scale,
        }
    }

    pub fn inset(&self, d: f64) -> Box2 {
        Box2 {
            x0: self.x0 + d,
            y0: self.y0 + d,
            x1: self.x1 - d,
            y1: self.y1 - d,
        }
    }

    pub fn h(&self) -> f64 {
        self.y1 - self.y0
    }

    pub fn w(&self) -> f64 {
        self.x1 - self.x0
    }

    pub fn to_rect(self) -> windows_sys::Win32::Foundation::RECT {
        windows_sys::Win32::Foundation::RECT {
            left: self.x0.round() as i32,
            top: self.y0.round() as i32,
            right: self.x1.round() as i32,
            bottom: self.y1.round() as i32,
        }
    }

    /// Signed distance from (x, y) to this box with corners of `radius` (negative inside).
    pub fn distance(&self, x: f64, y: f64, radius: f64) -> f64 {
        let (hx, hy) = (self.w() / 2.0, self.h() / 2.0);
        let r = radius.min(hx).min(hy).max(0.0);
        let qx = (x - (self.x0 + hx)).abs() - (hx - r);
        let qy = (y - (self.y0 + hy)).abs() - (hy - r);
        (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
    }
}

/// A font that is deleted when dropped.
pub struct Font(pub HFONT);

impl Font {
    /// `px` tall (96-DPI pixels × `scale`); ClearType for opaque backgrounds, grey-scale otherwise.
    pub fn new(face: &str, px: f64, weight: i32, scale: f64, cleartype: bool) -> Font {
        let face: Vec<u16> = face.encode_utf16().chain([0]).collect();
        // SAFETY: creates a font; deleted in Drop.
        Font(unsafe {
            CreateFontW(
                -((px * scale).round() as i32),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                u32::from(DEFAULT_CHARSET),
                u32::from(OUT_DEFAULT_PRECIS),
                u32::from(CLIP_DEFAULT_PRECIS),
                if cleartype { 5 } else { 4 }, // CLEARTYPE_QUALITY / ANTIALIASED_QUALITY
                u32::from(DEFAULT_PITCH | FF_DONTCARE),
                face.as_ptr(),
            )
        })
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: our own font; callers put the DC's original font back after each use.
            unsafe { DeleteObject(self.0) };
        }
    }
}

/// Makes the outer `m` margin a soft shadow and everything outside the rounded `card` transparent, with a hairline
/// on its edge; turns the canvas into premultiplied alpha for UpdateLayeredWindow.
pub fn finish_card(c: &mut Canvas, card: Box2, radius: f64, scale: f64, m: i32, border: Rgb, shadow: f64) {
    let (w, h) = (c.w, c.h);
    let p = c.pixels();
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            let d = card.distance(fx, fy, radius);
            let cover = (0.5 - d).clamp(0.0, 1.0);
            let edge = cover - (0.5 - (d + scale.max(1.0))).clamp(0.0, 1.0);
            let ds = card.distance(fx, fy - 3.0 * scale, radius).max(0.0);
            let fall = (1.0 - ds / f64::from(m.max(1))).clamp(0.0, 1.0);
            let sh = shadow * fall * fall * fall;
            let i = ((y * w + x) * 4) as usize;
            for k in 0..3 {
                let v = f64::from(p[i + k]) * (1.0 - edge) + f64::from(border[2 - k]) * edge;
                p[i + k] = (v * cover).round() as u8;
            }
            p[i + 3] = ((cover + (1.0 - cover) * sh) * 255.0).round() as u8;
        }
    }
}
