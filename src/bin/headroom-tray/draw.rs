//! The drawing kit shared by the panel and the taskbar widget: a 32-bit premultiplied bitmap GDI can draw into,
//! anti-aliased shapes (signed distances: rounded boxes, rings, dots), logos, the 5×7 dot font, fonts, and the colour
//! tokens of every style in dark and light.

use std::f64::consts::TAU;
use std::ptr::null_mut;

use headroom::model::Vendor;
use headroom::panel_layout::{Align, Item, Rect};
use headroom::tray_view::Level;
use headroom::ui_config::{BarStyle, PanelStyle};
use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DeleteDC, DeleteObject, DrawTextW, FF_DONTCARE,
    GetTextExtentPoint32W, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};

use crate::logo;

pub type Rgb = [u8; 3];

/// `a` blended toward `b` by `t` (0–1).
pub fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let f = |x: u8, y: u8| (f64::from(x) * (1.0 - t) + f64::from(y) * t).round() as u8;
    [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2])]
}

const fn hex(v: u32) -> Rgb {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// Colour and shape tokens of one style in one mode. Surfaces stack shell → card/tile; `seg` is the track behind
/// segmented tabs and `seg_on` its selected part.
pub struct Theme {
    pub style: PanelStyle,
    pub shell: Rgb,
    pub card: Rgb,
    pub tile: Rgb,
    pub seg: Rgb,
    pub seg_on: Rgb,
    pub border: Rgb,
    pub rule: Rgb,
    pub text: Rgb,
    pub text2: Rgb,
    pub text3: Rgb,
    pub accent: Rgb,
    /// Empty part of bars, rings, dots and blocks.
    pub track: Rgb,
    /// Black or white, for hover tints.
    pub tint: Rgb,
    pub shadow: f64,
    /// Corner radius of cards and tiles.
    pub card_radius: f64,
    /// Corner radius of the floating strip.
    pub strip_radius: f64,
    ok: Rgb,
    warn: Rgb,
    danger: Rgb,
    unknown: Rgb,
    /// Rings: a dim track per level, as on a watch.
    ring_tracks: Option<[Rgb; 3]>,
}

impl Theme {
    pub fn new(style: PanelStyle, dark: bool) -> Theme {
        let (white, black) = (hex(0xFFFFFF), hex(0x000000));
        let base = |shell: Rgb, card: Rgb, ink: Rgb| Theme {
            style,
            shell,
            card,
            tile: card,
            seg: card,
            seg_on: card,
            border: mix(shell, ink, if dark { 0.10 } else { 0.12 }),
            rule: mix(card, ink, if dark { 0.08 } else { 0.10 }),
            text: ink,
            text2: ink,
            text3: ink,
            accent: ink,
            track: mix(card, ink, 0.12),
            tint: if dark { white } else { black },
            shadow: if dark { 0.48 } else { 0.18 },
            card_radius: 12.0,
            strip_radius: 10.0,
            ok: ink,
            warn: ink,
            danger: ink,
            unknown: mix(card, ink, 0.4),
            ring_tracks: None,
        };
        match (style, dark) {
            (PanelStyle::Slate, true) => Theme {
                seg: hex(0x0E0F12),
                seg_on: hex(0x2A2C33),
                text2: hex(0xA9AEB8),
                text3: hex(0x8B919C),
                accent: hex(0x60A5FA),
                track: hex(0x31333B),
                ok: hex(0x3DD68C),
                warn: hex(0xF5A524),
                danger: hex(0xF2555A),
                ..base(hex(0x17181C), hex(0x202227), hex(0xF2F3F5))
            },
            (PanelStyle::Slate, false) => Theme {
                seg: hex(0xE8EAEE),
                seg_on: white,
                text2: hex(0x4E5562),
                text3: hex(0x6E7582),
                accent: hex(0x2563EB),
                track: hex(0xE3E6EB),
                ok: hex(0x16A34A),
                warn: hex(0xD97706),
                danger: hex(0xDC2626),
                ..base(hex(0xF4F5F7), white, hex(0x14161A))
            },
            (PanelStyle::Rings, true) => Theme {
                // lighter than the cards, so a choice's track shows on them too
                seg: hex(0x3A3A3C),
                seg_on: hex(0x636366),
                text2: hex(0xEBEBF0),
                text3: hex(0x98989F),
                accent: hex(0x0A84FF),
                track: hex(0x3A3A3C),
                card_radius: 16.0,
                strip_radius: 12.0,
                ok: hex(0x30D158),
                warn: hex(0xFF9F0A),
                danger: hex(0xFF453A),
                ring_tracks: Some([hex(0x0F3D1E), hex(0x4A3008), hex(0x4A1A18)]),
                ..base(hex(0x1C1C1E), hex(0x2C2C2E), white)
            },
            (PanelStyle::Rings, false) => Theme {
                seg: hex(0xE3E3E8),
                seg_on: white,
                text2: hex(0x3C3C43),
                text3: hex(0x6E6E73),
                accent: hex(0x007AFF),
                track: hex(0xE5E5EA),
                card_radius: 16.0,
                strip_radius: 12.0,
                ok: hex(0x28CD41),
                warn: hex(0xFF9500),
                danger: hex(0xFF3B30),
                ring_tracks: Some([hex(0xD4F4DB), hex(0xFDE7C5), hex(0xFDD8D6)]),
                ..base(hex(0xF2F2F7), white, black)
            },
            (PanelStyle::Dots, true) => Theme {
                border: hex(0x2A2A2A),
                rule: hex(0x1F1F1F),
                text2: hex(0xBDBDBD),
                text3: hex(0x8C8C8C),
                accent: hex(0xE8352B),
                track: hex(0x2A2A2A),
                card_radius: 12.0,
                strip_radius: 12.0,
                warn: hex(0xE8352B),
                danger: hex(0xE8352B),
                ..base(black, black, white)
            },
            (PanelStyle::Dots, false) => Theme {
                border: hex(0xD6D6D2),
                rule: hex(0xE2E2DE),
                text2: hex(0x3A3A3A),
                text3: hex(0x6E6E6E),
                accent: hex(0xD92B22),
                track: hex(0xD6D6D2),
                card_radius: 12.0,
                strip_radius: 12.0,
                warn: hex(0xD92B22),
                danger: hex(0xD92B22),
                ..base(hex(0xF5F5F3), hex(0xF5F5F3), hex(0x111111))
            },
            (PanelStyle::Terminal, true) => Theme {
                border: hex(0x3A3A3A),
                text3: hex(0x8A8A8A),
                accent: hex(0x61D6D6),
                track: hex(0x303030),
                card_radius: 4.0,
                strip_radius: 6.0,
                ok: hex(0x16C60C),
                warn: hex(0xF9F1A5),
                danger: hex(0xE74856),
                ..base(hex(0x0C0C0C), hex(0x0C0C0C), hex(0xCCCCCC))
            },
            (PanelStyle::Terminal, false) => Theme {
                border: hex(0xBDB9B0),
                text3: hex(0x66645E),
                accent: hex(0x007A87),
                track: hex(0xDDDAD2),
                card_radius: 4.0,
                strip_radius: 6.0,
                ok: hex(0x0E8A08),
                warn: hex(0xB37400),
                danger: hex(0xC92A37),
                ..base(hex(0xFAF9F5), hex(0xFAF9F5), hex(0x1F1F1F))
            },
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

    /// A chart line's colour: each tool its own hue (Claude orange, GPT green, Gemini blue, agy's other models
    /// violet, OpenCode pink), a second account of it a second shade; deeper in light mode.
    pub fn series(&self, i: u8) -> Rgb {
        let dark = self.tint == [255, 255, 255];
        const DARK: [u32; 10] = [
            0xE8875B, 0xF2C66D, 0x4FD1A5, 0x9BE3C4, 0x6C9EF8, 0xA9C2FA, 0xB88CF2, 0xE47FC0, 0xF0A8D6, 0x9FA8B3,
        ];
        const LIGHT: [u32; 10] = [
            0xC8602F, 0xA87710, 0x168F6A, 0x3BA585, 0x2F6FE0, 0x5A86E6, 0x8A55D6, 0xC04A9A, 0xD17BB4, 0x6B7684,
        ];
        hex(if dark { DARK } else { LIGHT }[usize::from(i) % 10])
    }

    /// The empty part of a ring of this level.
    pub fn ring_track(&self, l: Level) -> Rgb {
        match (self.ring_tracks, l) {
            (Some(t), Level::Ok) => t[0],
            (Some(t), Level::Warn) => t[1],
            (Some(t), Level::Danger) => t[2],
            _ => self.track,
        }
    }
}

/// A 32-bit top-down bitmap selected into a memory DC: GDI draws into it and its pixels (premultiplied BGRA) are
/// reachable.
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

    /// Every pixel the same colour at `alpha` (premultiplied).
    pub fn fill(&mut self, rgb: Rgb, alpha: u8) {
        let a = f64::from(alpha) / 255.0;
        let px = [rgb[2], rgb[1], rgb[0]].map(|v| (f64::from(v) * a).round() as u8);
        for p in self.pixels().as_chunks_mut::<4>().0.iter_mut() {
            *p = [px[0], px[1], px[2], alpha];
        }
    }

    /// Paints every pixel of the box around `b` with the coverage `cover(x, y)` returns (pixel centres), in `rgb`.
    fn paint(&mut self, b: Box2, rgb: Rgb, cover: impl Fn(f64, f64) -> f64) {
        let (w, h) = (self.w, self.h);
        let p = self.pixels();
        for y in (b.y0.floor() as i32).max(0)..(b.y1.ceil() as i32).min(h) {
            for x in (b.x0.floor() as i32).max(0)..(b.x1.ceil() as i32).min(w) {
                let a = cover(f64::from(x) + 0.5, f64::from(y) + 0.5);
                over(p, ((y * w + x) * 4) as usize, rgb, a);
            }
        }
    }

    /// A rounded box, anti-aliased, `opacity` over what is there.
    pub fn round(&mut self, b: Box2, radius: f64, rgb: Rgb, opacity: f64) {
        self.paint(b, rgb, |x, y| {
            (0.5 - b.distance(x, y, radius)).clamp(0.0, 1.0) * opacity
        });
    }

    /// The edge of a rounded box, `width` wide, inside it; pixels above `gap.2` between `gap.0` and `gap.1` are left
    /// out (a label sits there).
    pub fn outline(&mut self, b: Box2, radius: f64, width: f64, rgb: Rgb, gap: Option<(f64, f64, f64)>) {
        self.paint(b, rgb, |x, y| {
            if gap.is_some_and(|(x0, x1, y1)| x >= x0 && x <= x1 && y <= y1) {
                return 0.0;
            }
            let d = b.distance(x, y, radius);
            (0.5 - d).clamp(0.0, 1.0) - (0.5 - (d + width)).clamp(0.0, 1.0)
        });
    }

    /// A filled circle.
    pub fn disc(&mut self, cx: f64, cy: f64, r: f64, rgb: Rgb) {
        let b = Box2 {
            x0: cx - r - 1.0,
            y0: cy - r - 1.0,
            x1: cx + r + 1.0,
            y1: cy + r + 1.0,
        };
        self.paint(b, rgb, |x, y| (0.5 - ((x - cx).hypot(y - cy) - r)).clamp(0.0, 1.0));
    }

    /// A ring of radius `r` (its centre line) and `stroke` wide: the whole track, then `frac` of it from 12 o'clock
    /// clockwise with round ends.
    pub fn ring(&mut self, (cx, cy): (f64, f64), r: f64, stroke: f64, frac: Option<f64>, rgb: Rgb, track: Rgb) {
        let half = stroke / 2.0;
        let b = Box2 {
            x0: cx - r - half - 1.0,
            y0: cy - r - half - 1.0,
            x1: cx + r + half + 1.0,
            y1: cy + r + half + 1.0,
        };
        let band = move |x: f64, y: f64| ((x - cx).hypot(y - cy) - r).abs() - half;
        self.paint(b, track, |x, y| (0.5 - band(x, y)).clamp(0.0, 1.0));
        let Some(f) = frac.filter(|f| *f > 0.0) else {
            return;
        };
        let phi = f.min(1.0) * TAU;
        let ends = [(cx, cy - r), (cx + r * phi.sin(), cy - r * phi.cos())];
        self.paint(b, rgb, |x, y| {
            let theta = (x - cx).atan2(cy - y).rem_euclid(TAU);
            let d = if f >= 1.0 || theta <= phi {
                band(x, y)
            } else {
                ends.iter()
                    .map(|(ex, ey)| (x - ex).hypot(y - ey))
                    .fold(f64::MAX, f64::min)
                    - half
            };
            (0.5 - d).clamp(0.0, 1.0)
        });
    }

    /// A straight line from `a` to `b`, `width` wide with round ends, at `opacity`.
    pub fn line(&mut self, a: (f64, f64), b: (f64, f64), width: f64, rgb: Rgb, opacity: f64) {
        let half = width / 2.0;
        let bb = Box2 {
            x0: a.0.min(b.0) - half - 1.0,
            y0: a.1.min(b.1) - half - 1.0,
            x1: a.0.max(b.0) + half + 1.0,
            y1: a.1.max(b.1) + half + 1.0,
        };
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dy * dy;
        self.paint(bb, rgb, |x, y| {
            let t = if len2 > 0.0 {
                (((x - a.0) * dx + (y - a.1) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (x - (a.0 + t * dx)).hypot(y - (a.1 + t * dy)) - half;
            (0.5 - d).clamp(0.0, 1.0) * opacity
        });
    }

    /// Connected lines through `pts`.
    pub fn polyline(&mut self, pts: &[(f64, f64)], width: f64, rgb: Rgb) {
        for w in pts.windows(2) {
            self.line(w[0], w[1], width, rgb, 1.0);
        }
    }

    /// A dashed line: `dash` drawn, `gap` left out, from `a`.
    pub fn dashed(&mut self, a: (f64, f64), b: (f64, f64), width: f64, (dash, gap): (f64, f64), rgb: Rgb) {
        let len = (b.0 - a.0).hypot(b.1 - a.1);
        if len <= 0.0 || dash <= 0.0 {
            return;
        }
        let at = |d: f64| (a.0 + (b.0 - a.0) * d / len, a.1 + (b.1 - a.1) * d / len);
        let mut d = 0.0;
        while d < len {
            self.line(at(d), at((d + dash).min(len)), width, rgb, 1.0);
            d += dash + gap;
        }
    }

    /// One piece of a dashed path from `a` to `b`: `phase` is how far into the dash pattern the path is, carried from
    /// piece to piece so many short pieces still read as one dashed line.
    pub fn dash(&mut self, a: (f64, f64), b: (f64, f64), width: f64, (on, off): (f64, f64), rgb: Rgb, phase: &mut f64) {
        let len = (b.0 - a.0).hypot(b.1 - a.1);
        let period = on + off;
        if period <= 0.0 || !len.is_finite() {
            return;
        }
        let at = |d: f64| {
            let k = if len > 0.0 { d / len } else { 0.0 };
            (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k)
        };
        let mut d = 0.0;
        while d < len {
            let p = phase.rem_euclid(period);
            let step = if p < on { on - p } else { period - p };
            let end = (d + step.max(1e-6)).min(len);
            if p < on {
                self.line(at(d), at(end), width, rgb, 1.0);
            }
            *phase += end - d;
            d = end;
        }
    }

    /// A logo in `b` (square); `tint` replaces its colours (keeping its shape).
    pub fn logo(&mut self, b: Box2, v: Vendor, tint: Option<Rgb>) {
        let n = b.w().round().max(1.0) as usize;
        let bmp = logo::bitmap(v, n);
        let (x0, y0) = (b.x0.round() as i32, b.y0.round() as i32);
        let (w, h) = (self.w, self.h);
        let p = self.pixels();
        for ly in 0..n as i32 {
            for lx in 0..n as i32 {
                let (x, y) = (x0 + lx, y0 + ly);
                if x < 0 || y < 0 || x >= w || y >= h {
                    continue;
                }
                let s = bmp[(ly as usize) * n + lx as usize];
                if s[3] <= 0.0 {
                    continue;
                }
                let a = f64::from(s[3]);
                let i = ((y * w + x) * 4) as usize;
                // straight colour of the logo pixel (premultiplied in the bitmap)
                let rgb =
                    tint.unwrap_or_else(|| [0, 1, 2].map(|k| (f64::from(s[k]) / a * 255.0).round().min(255.0) as u8));
                over(p, i, rgb, a);
            }
        }
    }

    /// `text` in the 5×7 dot font, `b` tall.
    pub fn dot_text(&mut self, b: Box2, text: &str, align: Align, rgb: Rgb) {
        let cell = b.h() / 7.0;
        let n = text.chars().count() as f64;
        let width = cell * (6.0 * n - 1.0);
        let mut x = match align {
            Align::Left => b.x0,
            Align::Right => b.x1 - width,
            Align::Center => (b.x0 + b.x1 - width) / 2.0,
        };
        let r = cell * 0.4;
        for ch in text.chars() {
            for (row, bits) in glyph(ch).iter().enumerate() {
                for col in 0..5 {
                    if bits & (0b10000 >> col) != 0 {
                        let cx = x + (f64::from(col) + 0.5) * cell;
                        let cy = b.y0 + (row as f64 + 0.5) * cell;
                        self.disc(cx, cy, r, rgb);
                    }
                }
            }
            x += 6.0 * cell;
        }
    }

    /// Width and height of one line of `text` in `font`, pixels.
    pub fn measure(&self, text: &str, font: HFONT) -> (f64, f64) {
        if text.is_empty() {
            return (0.0, 0.0);
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut sz = SIZE { cx: 0, cy: 0 };
        // SAFETY: measures in our own DC with a font that outlives the call.
        unsafe {
            let old = SelectObject(self.dc, font);
            GetTextExtentPoint32W(self.dc, wide.as_ptr(), wide.len() as i32, &mut sz);
            SelectObject(self.dc, old);
        }
        (f64::from(sz.cx), f64::from(sz.cy))
    }

    /// One line (or `flags` with DT_WORDBREAK for more) in `r` (physical pixels).
    pub fn text(&self, r: Box2, text: &str, font: HFONT, rgb: Rgb, flags: u32) {
        // an empty Vec's pointer is dangling, and DrawTextW reads it even for zero characters
        if text.is_empty() {
            return;
        }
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

/// Premultiplied "over": `rgb` at coverage `a` on top of pixel `i`.
pub fn over(p: &mut [u8], i: usize, rgb: Rgb, a: f64) {
    if a <= 0.0 {
        return;
    }
    let a = a.min(1.0);
    for k in 0..3 {
        p[i + k] = (f64::from(rgb[2 - k]) * a + f64::from(p[i + k]) * (1.0 - a)).round() as u8;
    }
    p[i + 3] = (255.0 * a + f64::from(p[i + 3]) * (1.0 - a)).round() as u8;
}

/// Rows of a 5×7 glyph, the leftmost dot in bit 4. Digits, `%` and the capitals of "HEADROOM".
fn glyph(c: char) -> [u8; 7] {
    match c {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        _ => [0; 7],
    }
}

/// How many of `count` cells a use of `used` % lights: 1 % already lights one.
fn lit(used: Option<f64>, count: usize) -> usize {
    used.map_or(0, |u| {
        ((u.clamp(0.0, 100.0) / 100.0 * count as f64).ceil() as usize).min(count)
    })
}

/// Draws the items both the panel and the strip have: bars, logos, rings, dots, blocks and hairlines. `ink` is the
/// colour logos without their own colours take.
pub fn shape(c: &mut Canvas, item: &Item, t: &Theme, bx: impl Fn(&Rect) -> Box2, s: f64, ink: Rgb) {
    match item {
        Item::Bar { r, used, level, style } => {
            let bb = bx(r);
            let colour = t.level(*level);
            match style {
                BarStyle::Solid => {
                    c.round(bb, bb.h() / 2.0, t.track, 1.0);
                    if let Some(u) = used.filter(|u| *u > 0.0) {
                        let fw = (bb.w() * u.min(100.0) / 100.0).max(bb.h());
                        c.round(Box2 { x1: bb.x0 + fw, ..bb }, bb.h() / 2.0, colour, 1.0);
                    }
                }
                BarStyle::Segments => {
                    let gap = (if bb.h() < 4.0 * s { 1.0 } else { 2.0 }) * s;
                    let sw = (bb.w() - gap * 9.0) / 10.0;
                    let on = lit(*used, 10);
                    for i in 0..10 {
                        let x0 = bb.x0 + i as f64 * (sw + gap);
                        let seg = Box2 { x0, x1: x0 + sw, ..bb };
                        c.round(
                            seg,
                            (1.5 * s).min(bb.h() / 2.0),
                            if i < on { colour } else { t.track },
                            1.0,
                        );
                    }
                }
            }
        }
        Item::Logo { r, vendor, mono } => {
            let tint = (*mono || logo::is_mono(*vendor)).then_some(ink);
            c.logo(bx(r), *vendor, tint);
        }
        Item::Ring { r, stroke, used, level } => {
            let b = bx(r);
            let sw = f64::from(*stroke) * s;
            // half a pixel in from the box: room for the edge's smoothing, and the most room inside for the number
            let rad = b.w() / 2.0 - sw / 2.0 - 0.5 * s;
            let track = t.ring_track(if used.is_some() { *level } else { Level::Unknown });
            c.ring(
                ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0),
                rad,
                sw,
                used.map(|u| u / 100.0),
                t.level(*level),
                track,
            );
        }
        Item::DotBar { r, used, level, count } => {
            let b = bx(r);
            let n = usize::from(*count).max(1);
            let d = b.h();
            let step = if n > 1 { (b.w() - d) / (n - 1) as f64 } else { 0.0 };
            let on = lit(*used, n);
            for i in 0..n {
                let colour = if i < on { t.level(*level) } else { t.track };
                c.disc(b.x0 + d / 2.0 + i as f64 * step, (b.y0 + b.y1) / 2.0, d / 2.0, colour);
            }
        }
        Item::DotText { r, text, ink: i, align } => {
            let colour = match i {
                headroom::panel_layout::Ink::Level(l) => t.level(*l),
                headroom::panel_layout::Ink::Accent => t.accent,
                _ => ink,
            };
            c.dot_text(bx(r), text, *align, colour);
        }
        Item::BlockBar { r, used, level } => {
            let b = bx(r);
            let gap = s.max(1.0);
            let cw = (b.w() - 9.0 * gap) / 10.0;
            let on = lit(*used, 10);
            for i in 0..10 {
                let x0 = b.x0 + i as f64 * (cw + gap);
                c.round(
                    Box2 { x0, x1: x0 + cw, ..b },
                    0.0,
                    if i < on { t.level(*level) } else { t.track },
                    1.0,
                );
            }
        }
        Item::Dot { r, ink: i } => {
            let b = bx(r);
            let colour = match i {
                headroom::panel_layout::Ink::Level(l) => t.level(*l),
                headroom::panel_layout::Ink::Accent => t.accent,
                _ => ink,
            };
            c.disc((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0, b.w().min(b.h()) / 2.0, colour);
        }
        Item::Rule { r } => c.round(bx(r), 0.0, t.rule, 1.0),
        Item::Clock { r, elapsed } => {
            let b = bx(r);
            let sw = 2.5 * s;
            let rad = b.w() / 2.0 - sw / 2.0 - 0.5 * s;
            c.ring(
                ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0),
                rad,
                sw,
                Some(elapsed.clamp(0.0, 1.0)),
                t.accent,
                t.track,
            );
        }
        _ => {}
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

/// The text face of a style: fixed-width for dots and terminal.
pub fn face(style: PanelStyle) -> &'static str {
    match style {
        PanelStyle::Slate | PanelStyle::Rings => "Segoe UI",
        PanelStyle::Dots | PanelStyle::Terminal => "Consolas",
    }
}

/// Makes the outer `m` margin a soft shadow and everything outside the rounded `card` transparent, with a hairline
/// on its edge. Expects an opaque canvas; leaves premultiplied alpha for UpdateLayeredWindow.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_has_both_modes_and_readable_levels() {
        for style in [
            PanelStyle::Slate,
            PanelStyle::Rings,
            PanelStyle::Dots,
            PanelStyle::Terminal,
        ] {
            for dark in [true, false] {
                let t = Theme::new(style, dark);
                assert_ne!(t.text, t.shell, "{style:?} {dark}");
                assert_ne!(t.level(Level::Danger), t.track, "{style:?} {dark}");
                assert_ne!(t.ring_track(Level::Ok), t.level(Level::Ok));
            }
        }
        // dots: one accent, used for warn and danger
        let d = Theme::new(PanelStyle::Dots, true);
        assert_eq!((d.level(Level::Warn), d.level(Level::Ok)), (d.accent, d.text));
    }

    #[test]
    fn rings_draw_the_track_and_the_arc_from_twelve_oclock() {
        let mut c = Canvas::new(40, 40).unwrap();
        c.fill([0, 0, 0], 255);
        c.ring((20.0, 20.0), 15.0, 4.0, Some(0.25), [255, 0, 0], [0, 0, 255]);
        let px = c.pixels().to_vec();
        let at = |x: i32, y: i32| &px[((y * 40 + x) * 4) as usize..][..3];
        assert!(
            at(27, 6)[2] > 200,
            "past 12 o'clock toward 3: lit (red in BGRA's third byte)"
        );
        assert!(at(6, 20)[0] > 200, "9 o'clock: track only (blue)");
        assert!(at(20, 20).iter().all(|v| *v == 0), "the middle stays empty");
    }

    #[test]
    fn the_dot_font_has_every_digit() {
        for c in "0123456789%HEADROM".chars() {
            assert!(glyph(c).iter().any(|r| *r != 0), "{c}");
        }
        assert_eq!(lit(Some(0.0), 10), 0);
        assert_eq!(lit(Some(1.0), 10), 1);
        assert_eq!(lit(Some(78.0), 10), 8);
        assert_eq!(lit(None, 10), 0);
    }
}
