//! The click panel: a rounded card with a soft shadow beside the tray icon. It is drawn into a 32-bit bitmap and
//! shown as a layered window, because Windows 10 has no rounded windows of its own. It closes when it loses focus,
//! on Esc, or when the icon is clicked again. Everything here runs on the tray thread; the bitmap exists only while
//! drawing (Windows keeps its own copy).

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use headroom::panel_layout::{self, Font, Item, Layout, Rect};
use headroom::tray_view::{self, PanelGroup, Tone, View};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, DT_CENTER, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, FF_DONTCARE, GdiFlush, GetMonitorInfoW, HDC, HFONT,
    HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, GetForegroundWindow, HWND_TOPMOST, IDC_ARROW, IsWindowVisible,
    LoadCursorW, RegisterClassExW, SW_HIDE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
    ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_DPICHANGED, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// Sent after TrackMouseEvent(TME_LEAVE) when the mouse leaves (declared in the Controls headers).
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Room around the card for its shadow, in 96-DPI pixels.
const SHADOW: i32 = 16;
/// A click on the icon this soon after the panel lost focus is the click that closed it (focus moved to the taskbar
/// before the click reached us): it must not open the panel again.
const REOPEN_GUARD: Duration = Duration::from_millis(400);

/// The screen the panel opens on.
#[derive(Clone, Copy)]
struct Screen {
    monitor: Rect,
    work: Rect,
    scale: f64,
}

struct State {
    groups: Vec<PanelGroup>,
    made_at: String,
    reading: bool,
    dark: bool,
    layout: Layout,
    screen: Screen,
    anchor: Rect,
    /// Pixels per layout pixel: the monitor's scale, smaller when the card would not fit on the screen.
    scale: f64,
    /// Window top-left, screen pixels.
    pos: (i32, i32),
    hover: bool,
    tracking: bool,
    /// The left button went down on the refresh button.
    pressed: bool,
    /// The refresh button was clicked; the loop picks it up.
    refresh: bool,
    /// When it last closed because focus moved away.
    closed_at: Option<Instant>,
    /// Being hidden right now (hiding sends WM_ACTIVATE back).
    hiding: bool,
    /// Activated since it was opened (then losing focus closes it).
    active: bool,
    /// The foreground window right after opening, for when Windows refused to activate the panel.
    foreground_at_open: HWND,
}

impl State {
    fn margin(&self) -> i32 {
        px(SHADOW, self.scale)
    }

    fn window_size(&self) -> (i32, i32) {
        let m = self.margin();
        (
            px(self.layout.w, self.scale) + 2 * m,
            px(self.layout.h, self.scale) + 2 * m,
        )
    }

    /// Lays the card out again and shrinks it when it would be taller or wider than the work area (many accounts
    /// on a small screen), so the refresh button stays reachable.
    fn relayout(&mut self) {
        self.layout = panel_layout::layout(&self.groups, &self.made_at, self.reading);
        let need = |len: i32| f64::from(len + 2 * SHADOW);
        let (work, s) = (self.screen.work, self.screen.scale);
        let fit = if work.w > 0 && work.h > 0 {
            (f64::from(work.h) / need(self.layout.h)).min(f64::from(work.w) / need(self.layout.w))
        } else {
            s
        };
        self.scale = s.min(fit).max(0.5);
    }

    /// Mouse position in the window → layout coordinates.
    fn to_layout(&self, lp: LPARAM) -> (i32, i32) {
        let (x, y) = (
            (lp & 0xFFFF) as u16 as i16 as i32,
            ((lp >> 16) & 0xFFFF) as u16 as i16 as i32,
        );
        let m = self.margin();
        let s = self.scale;
        (
            (f64::from(x - m) / s).floor() as i32,
            (f64::from(y - m) / s).floor() as i32,
        )
    }

    fn draw(&self) -> Option<Canvas> {
        render(&self.layout, self.scale, &Theme::new(self.dark), self.hover)
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Runs `f` on the panel state. Win32 calls that send messages back to the window must be made outside it.
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

pub struct Panel {
    hwnd: HWND,
}

impl Panel {
    /// Creates the (hidden) panel window. `None` if Windows refuses; the tray then works without it.
    pub fn create(view: &View) -> Option<Panel> {
        let class: Vec<u16> = "headroom_tray_panel\0".encode_utf16().collect();
        let title: Vec<u16> = "Headroom\0".encode_utf16().collect();
        // SAFETY: registers a window class whose procedure is `wndproc`, then creates one hidden popup of it.
        let hwnd = unsafe {
            let inst = GetModuleHandleW(null());
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: inst,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            if RegisterClassExW(&wc) == 0 {
                return None;
            }
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                inst,
                null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        let screen = Screen {
            monitor: Rect::default(),
            work: Rect::default(),
            scale: 1.0,
        };
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                groups: view.panel.clone(),
                made_at: view.made_at.clone(),
                reading: false,
                dark: true,
                layout: panel_layout::layout(&view.panel, &view.made_at, false),
                screen,
                anchor: Rect::default(),
                scale: 1.0,
                pos: (0, 0),
                hover: false,
                tracking: false,
                pressed: false,
                refresh: false,
                closed_at: None,
                hiding: false,
                active: false,
                foreground_at_open: null_mut(),
            })
        });
        Some(Panel { hwnd })
    }

    pub fn is_open(&self) -> bool {
        // SAFETY: a query on our own window.
        unsafe { IsWindowVisible(self.hwnd) != 0 }
    }

    pub fn closed_recently(&self) -> bool {
        with(|s| s.closed_at.is_some_and(|t| t.elapsed() < REOPEN_GUARD)).unwrap_or(false)
    }

    /// Opens beside the tray icon at `icon` (screen pixels), or at the mouse when the icon's place is unknown.
    pub fn open(&self, icon: Option<Rect>) {
        let anchor = icon.filter(|r| r.w > 0 && r.h > 0).unwrap_or_else(cursor_rect);
        let Some(screen) = screen_at(anchor) else {
            return;
        };
        let dark = system_dark();
        let job = with(|s| {
            s.screen = screen;
            s.dark = dark;
            s.anchor = anchor;
            s.hover = false;
            s.pressed = false;
            s.active = false;
            s.relayout();
            s.pos = panel_layout::place(anchor, s.window_size(), screen.monitor, screen.work, 0);
            (s.draw(), s.pos)
        });
        let Some((Some(canvas), pos)) = job else {
            return;
        };
        if !present(self.hwnd, &canvas, pos) {
            return;
        }
        drop(canvas);
        // SAFETY: shows and activates our own window; a tray click lets this process take the foreground.
        let fg = unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            SetForegroundWindow(self.hwnd);
            GetForegroundWindow()
        };
        with(|s| s.foreground_at_open = fg);
    }

    pub fn close(&self) {
        hide(self.hwnd, false);
    }

    /// New numbers or a read starting/ending. Redraws only when something changed and the panel is open.
    pub fn update(&self, view: &View, reading: bool) {
        let changed = with(|s| {
            if s.groups == view.panel && s.made_at == view.made_at && s.reading == reading {
                return false;
            }
            s.groups = view.panel.clone();
            s.made_at = view.made_at.clone();
            s.reading = reading;
            s.relayout();
            true
        })
        .unwrap_or(false);
        if changed && self.is_open() {
            redraw(self.hwnd, true);
        }
    }

    /// Whether the refresh button was clicked since the last call.
    pub fn take_refresh(&self) -> bool {
        with(|s| std::mem::take(&mut s.refresh)).unwrap_or(false)
    }

    /// When Windows refused to activate the panel it gets no "lost focus" message: close it once something else
    /// takes the foreground instead.
    pub fn check_focus(&self) {
        if !self.is_open() {
            return;
        }
        // SAFETY: a plain query.
        let fg = unsafe { GetForegroundWindow() };
        if with(|s| !s.active && fg != s.foreground_at_open).unwrap_or(false) {
            hide(self.hwnd, true);
        }
    }
}

/// Hides the panel. `by_focus`: focus moved away, perhaps to the tray icon whose click is still on its way, so that
/// click must not reopen it. Esc, Alt+F4 and the icon's own toggle are not.
fn hide(hwnd: HWND, by_focus: bool) {
    // SAFETY: a query on our own window.
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        if !by_focus {
            // already closed by focus moving to the icon or menu: this was that click, the next one is new
            with(|s| s.closed_at = None);
        }
        return;
    }
    let first = with(|s| {
        if s.hiding {
            return false;
        }
        s.hiding = true;
        s.closed_at = by_focus.then(Instant::now);
        s.hover = false;
        s.tracking = false;
        s.pressed = false;
        true
    })
    .unwrap_or(true);
    if !first {
        return;
    }
    // SAFETY: hides our own window; the WM_ACTIVATE this sends back finds `hiding` set.
    unsafe { ShowWindow(hwnd, SW_HIDE) };
    with(|s| s.hiding = false);
}

/// Draws the state again; `replace` also re-places the window (its height may have changed).
fn redraw(hwnd: HWND, replace: bool) {
    let job = with(|s| {
        if replace {
            s.pos = panel_layout::place(s.anchor, s.window_size(), s.screen.monitor, s.screen.work, 0);
        }
        (s.draw(), s.pos)
    });
    if let Some((Some(canvas), pos)) = job {
        present(hwnd, &canvas, pos);
    }
}

fn present(hwnd: HWND, c: &Canvas, pos: (i32, i32)) -> bool {
    let size = SIZE { cx: c.w, cy: c.h };
    let src = POINT { x: 0, y: 0 };
    let dst = POINT { x: pos.0, y: pos.1 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    // SAFETY: the canvas holds premultiplied 32-bit pixels of `size`, selected into its DC.
    unsafe { UpdateLayeredWindow(hwnd, null_mut(), &dst, &size, c.dc, &src, 0, &blend, ULW_ALPHA) != 0 }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if (wp & 0xFFFF) as u32 == WA_INACTIVE {
                hide(hwnd, true);
            } else {
                with(|s| s.active = true);
            }
            0
        }
        WM_KEYDOWN if wp == usize::from(VK_ESCAPE) => {
            hide(hwnd, false);
            0
        }
        // Alt+F4: the default would destroy the window, and it is made only once
        WM_CLOSE => {
            hide(hwnd, false);
            0
        }
        // the scale changed under an open panel: close it; the next open measures the monitor again
        WM_DPICHANGED => {
            hide(hwnd, false);
            0
        }
        WM_MOUSEMOVE => {
            let r = with(|s| {
                let (x, y) = s.to_layout(lp);
                let hover = !s.reading && s.layout.button.contains(x, y);
                let changed = hover != s.hover;
                s.hover = hover;
                let track = !s.tracking;
                s.tracking = true;
                (changed, track)
            });
            if let Some((changed, track)) = r {
                if track {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: asks for WM_MOUSELEAVE on our own window.
                    unsafe { TrackMouseEvent(&mut t) };
                }
                if changed {
                    redraw(hwnd, false);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            let changed = with(|s| {
                s.tracking = false;
                // a press dragged out of the panel is cancelled
                s.pressed = false;
                std::mem::replace(&mut s.hover, false)
            });
            if changed == Some(true) {
                redraw(hwnd, false);
            }
            0
        }
        WM_LBUTTONDOWN => {
            with(|s| {
                let (x, y) = s.to_layout(lp);
                s.pressed = !s.reading && s.layout.button.contains(x, y);
            });
            0
        }
        // a click is a press and a release both on the button
        WM_LBUTTONUP => {
            let hit = with(|s| {
                let (x, y) = s.to_layout(lp);
                let hit = std::mem::take(&mut s.pressed) && !s.reading && s.layout.button.contains(x, y);
                if hit {
                    s.refresh = true;
                    s.reading = true;
                    s.hover = false;
                    s.relayout();
                }
                hit
            });
            if hit == Some(true) {
                redraw(hwnd, false);
            }
            0
        }
        // SAFETY: the default handling for everything else.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn px(v: i32, scale: f64) -> i32 {
    (f64::from(v) * scale).round() as i32
}

fn cursor_rect() -> Rect {
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: a valid out-pointer.
    unsafe { GetCursorPos(&mut p) };
    Rect::new(p.x, p.y, 1, 1)
}

fn screen_at(r: Rect) -> Option<Screen> {
    let centre = POINT {
        x: r.x + r.w / 2,
        y: r.y + r.h / 2,
    };
    // SAFETY: plain queries with valid out-pointers.
    unsafe {
        let mon = MonitorFromPoint(centre, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return None;
        }
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) != 0 {
            dx = 96;
        }
        let rect =
            |r: windows_sys::Win32::Foundation::RECT| Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
        Some(Screen {
            monitor: rect(mi.rcMonitor),
            work: rect(mi.rcWork),
            scale: f64::from(dx.clamp(48, 480)) / 96.0,
        })
    }
}

/// Dark unless the taskbar theme is set to light (the panel sits next to the taskbar).
fn system_dark() -> bool {
    let key: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
        .encode_utf16()
        .collect();
    let value: Vec<u16> = "SystemUsesLightTheme\0".encode_utf16().collect();
    let (mut data, mut len) = (0u32, 4u32);
    // SAFETY: reads one DWORD into `data`, whose size is passed.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut data as *mut u32).cast(),
            &mut len,
        ) == 0
    };
    !(ok && data != 0)
}

/// Colours of the card, macOS-like.
pub struct Theme {
    bg: [u8; 3],
    text: [u8; 3],
    muted: [u8; 3],
    track: [u8; 3],
    /// Hairline just inside the card's edge: colour and opacity.
    stroke: ([u8; 3], f64),
    button: [u8; 3],
    button_hover: [u8; 3],
    /// Shadow opacity at the card's edge.
    shadow: f64,
}

impl Theme {
    pub fn new(dark: bool) -> Theme {
        if dark {
            Theme {
                bg: [40, 40, 42],
                text: [236, 236, 238],
                muted: [152, 152, 157],
                track: [72, 72, 76],
                stroke: ([255, 255, 255], 0.10),
                button: [62, 62, 66],
                button_hover: [80, 80, 85],
                shadow: 0.45,
            }
        } else {
            Theme {
                bg: [246, 246, 246],
                text: [29, 29, 31],
                muted: [110, 110, 115],
                track: [224, 224, 228],
                stroke: ([0, 0, 0], 0.10),
                button: [229, 229, 233],
                button_hover: [214, 214, 219],
                shadow: 0.22,
            }
        }
    }
}

/// A 32-bit top-down bitmap selected into a memory DC: GDI draws into it and its pixels (BGRA) are reachable.
pub struct Canvas {
    dc: HDC,
    bmp: HGDIOBJ,
    old: HGDIOBJ,
    bits: *mut u8,
    pub w: i32,
    pub h: i32,
}

impl Canvas {
    fn new(w: i32, h: i32) -> Option<Canvas> {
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

/// A rectangle in physical pixels with fractional edges.
#[derive(Clone, Copy)]
struct Box2 {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl Box2 {
    fn of(r: &Rect, scale: f64, m: i32) -> Box2 {
        let m = f64::from(m);
        Box2 {
            x0: m + f64::from(r.x) * scale,
            y0: m + f64::from(r.y) * scale,
            x1: m + f64::from(r.right()) * scale,
            y1: m + f64::from(r.bottom()) * scale,
        }
    }

    fn h(&self) -> f64 {
        self.y1 - self.y0
    }

    fn w(&self) -> f64 {
        self.x1 - self.x0
    }

    /// Signed distance from (x, y) to this box with corners of `radius` (negative inside).
    fn distance(&self, x: f64, y: f64, radius: f64) -> f64 {
        let (hx, hy) = (self.w() / 2.0, self.h() / 2.0);
        let r = radius.min(hx).min(hy).max(0.0);
        let qx = (x - (self.x0 + hx)).abs() - (hx - r);
        let qy = (y - (self.y0 + hy)).abs() - (hy - r);
        (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
    }
}

/// The card: shadow, background, bars, button, text. `None` if Windows refuses a bitmap.
pub fn render(layout: &Layout, scale: f64, t: &Theme, hover: bool) -> Option<Canvas> {
    let m = px(SHADOW, scale);
    let (cw, ch) = (px(layout.w, scale), px(layout.h, scale));
    let mut c = Canvas::new(cw + 2 * m, ch + 2 * m)?;
    let w = c.w;
    let card = Box2 {
        x0: f64::from(m),
        y0: f64::from(m),
        x1: f64::from(m + cw),
        y1: f64::from(m + ch),
    };
    let radius = f64::from(panel_layout::RADIUS) * scale;
    {
        let p = c.pixels();
        // the card's colour everywhere first, so smoothed text blends against it
        for px in p.as_chunks_mut::<4>().0.iter_mut() {
            px.copy_from_slice(&[t.bg[2], t.bg[1], t.bg[0], 255]);
        }
        for item in &layout.items {
            match item {
                Item::Bar { r, used, level } => {
                    let b = Box2::of(r, scale, m);
                    fill_round(p, w, b, b.h() / 2.0, t.track);
                    if let Some(u) = used.filter(|u| *u > 0.0) {
                        // at least a dot, so a little use still shows
                        let fw = (b.w() * u.min(100.0) / 100.0).max(b.h());
                        fill_round(
                            p,
                            w,
                            Box2 { x1: b.x0 + fw, ..b },
                            b.h() / 2.0,
                            tray_view::colour(*level),
                        );
                    }
                }
                Item::Button { r, enabled, .. } => {
                    let b = Box2::of(r, scale, m);
                    let colour = if *enabled && hover { t.button_hover } else { t.button };
                    fill_round(p, w, b, b.h() / 2.0, colour);
                }
                Item::Text { .. } | Item::Wrapped { .. } => {}
            }
        }
    }
    draw_text(&c, layout, scale, m, t);
    // SAFETY: makes GDI finish drawing before the pixels are read.
    unsafe { GdiFlush() };
    let hh = c.h;
    let p = c.pixels();
    for y in 0..hh {
        for x in 0..w {
            let (fx, fy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            let d = card.distance(fx, fy, radius);
            let cover = (0.5 - d).clamp(0.0, 1.0);
            // hairline just inside the edge
            let edge = cover - (0.5 - (d + scale.max(1.0))).clamp(0.0, 1.0);
            // soft shadow, a little lower than the card
            let ds = card.distance(fx, fy - 2.0 * scale, radius).max(0.0);
            let fall = (1.0 - ds / f64::from(m.max(1))).clamp(0.0, 1.0);
            let shadow = t.shadow * fall * fall * fall;
            let i = ((y * w + x) * 4) as usize;
            for k in 0..3 {
                let mut v = f64::from(p[i + k]);
                if edge > 0.0 {
                    let a = edge * t.stroke.1;
                    v = v * (1.0 - a) + f64::from(t.stroke.0[2 - k]) * a;
                }
                // premultiplied: the shadow is black, so only the card adds colour
                p[i + k] = (v * cover).round() as u8;
            }
            p[i + 3] = ((cover + (1.0 - cover) * shadow) * 255.0).round() as u8;
        }
    }
    Some(c)
}

/// Fills a rounded box, anti-aliased, over what is there (BGRA, opaque).
fn fill_round(p: &mut [u8], w: i32, b: Box2, radius: f64, rgb: [u8; 3]) {
    let h = (p.len() / 4) as i32 / w.max(1);
    let (x0, x1) = ((b.x0.floor() as i32).max(0), (b.x1.ceil() as i32).min(w));
    let (y0, y1) = ((b.y0.floor() as i32).max(0), (b.y1.ceil() as i32).min(h));
    for y in y0..y1 {
        for x in x0..x1 {
            let a = (0.5 - b.distance(f64::from(x) + 0.5, f64::from(y) + 0.5, radius)).clamp(0.0, 1.0);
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

struct Fonts([HFONT; 4]);

impl Fonts {
    fn new(scale: f64) -> Fonts {
        let face: Vec<u16> = "Malgun Gothic\0".encode_utf16().collect();
        let make = |size: f64, weight: i32| {
            // SAFETY: creates a font; deleted in Drop.
            unsafe {
                CreateFontW(
                    -((size * scale).round() as i32),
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
                    u32::from(CLEARTYPE_QUALITY),
                    u32::from(DEFAULT_PITCH | FF_DONTCARE),
                    face.as_ptr(),
                )
            }
        };
        Fonts([make(15.0, 700), make(13.0, 700), make(13.0, 400), make(12.0, 400)])
    }

    fn get(&self, f: Font) -> HFONT {
        self.0[match f {
            Font::Title => 0,
            Font::Heading => 1,
            Font::Body => 2,
            Font::Small => 3,
        }]
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for f in self.0 {
            if !f.is_null() {
                // SAFETY: our own font, no longer selected anywhere.
                unsafe { DeleteObject(f) };
            }
        }
    }
}

fn colorref(rgb: [u8; 3]) -> u32 {
    u32::from(rgb[0]) | (u32::from(rgb[1]) << 8) | (u32::from(rgb[2]) << 16)
}

fn draw_text(c: &Canvas, layout: &Layout, scale: f64, m: i32, t: &Theme) {
    let fonts = Fonts::new(scale);
    // SAFETY: draws into the canvas DC; the original font is put back before `fonts` deletes ours.
    unsafe {
        SetBkMode(c.dc, TRANSPARENT as i32);
        let old = SelectObject(c.dc, fonts.get(Font::Body));
        for item in &layout.items {
            let (r, text, colour, font, flags) = match item {
                Item::Text {
                    r,
                    text,
                    tone,
                    font,
                    right,
                } => (
                    r,
                    text,
                    if *tone == Tone::Muted { t.muted } else { t.text },
                    *font,
                    DT_SINGLELINE
                        | DT_VCENTER
                        | DT_END_ELLIPSIS
                        | DT_NOPREFIX
                        | if *right { DT_RIGHT } else { DT_LEFT },
                ),
                Item::Wrapped { r, text } => (
                    r,
                    text,
                    t.muted,
                    Font::Small,
                    DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS | DT_NOPREFIX,
                ),
                Item::Button { r, text, enabled } => (
                    r,
                    text,
                    if *enabled { t.text } else { t.muted },
                    Font::Body,
                    DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX,
                ),
                Item::Bar { .. } => continue,
            };
            SelectObject(c.dc, fonts.get(font));
            SetTextColor(c.dc, colorref(colour));
            let b = Box2::of(r, scale, m);
            let mut rc = windows_sys::Win32::Foundation::RECT {
                left: b.x0.round() as i32,
                top: b.y0.round() as i32,
                right: b.x1.round() as i32,
                bottom: b.y1.round() as i32,
            };
            let wide: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(c.dc, wide.as_ptr(), wide.len() as i32, &mut rc, flags);
        }
        SelectObject(c.dc, old);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use headroom::tray_view::{Level, PanelRow};

    use super::*;

    fn row(label: &'static str, used: Option<f64>, note: &str) -> PanelRow {
        PanelRow {
            label,
            used,
            level: match used {
                None => Level::Unknown,
                Some(u) if u >= 90.0 => Level::Danger,
                Some(u) if u >= 70.0 => Level::Warn,
                Some(_) => Level::Ok,
            },
            note: note.into(),
        }
    }

    fn sample() -> Vec<PanelGroup> {
        let g = |title: &str, age: &str, rows| PanelGroup {
            title: title.into(),
            age: age.into(),
            rows,
            note: None,
        };
        vec![
            g(
                "Claude",
                "방금",
                vec![
                    row("5시간", Some(82.0), "15:10 초기화"),
                    row("주간", Some(39.0), "12/13 04:00 초기화"),
                ],
            ),
            g(
                "GPT",
                "1시간 전",
                vec![
                    row("5시간", Some(44.0), "17:48 초기화"),
                    row("주간", Some(93.0), "12/10 16:42 초기화"),
                ],
            ),
            g(
                "Gemini",
                "5분 전",
                vec![row("5시간", Some(1.0), "17:06 초기화"), row("주간", None, "초기화됨")],
            ),
        ]
    }

    /// Writes premultiplied BGRA over a flat background as a PPM picture.
    pub(crate) fn write_ppm(path: &std::path::Path, w: i32, h: i32, bgra: &[u8], bg: [u8; 3]) {
        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in bgra.as_chunks::<4>().0.iter() {
            let a = f64::from(p[3]) / 255.0;
            for (k, c) in [p[2], p[1], p[0]].into_iter().enumerate() {
                out.push((f64::from(c) + f64::from(bg[k]) * (1.0 - a)).round().min(255.0) as u8);
            }
        }
        std::fs::write(path, out).unwrap();
    }

    /// Draws the panel off screen (no window). With HEADROOM_PREVIEW=<folder> it also writes the pictures there.
    #[test]
    fn draws_the_card_off_screen() {
        for dark in [true, false] {
            for scale in [1.0, 1.5] {
                let layout = panel_layout::layout(&sample(), "16:10", dark);
                let mut c = render(&layout, scale, &Theme::new(dark), true).expect("a bitmap");
                let (w, h, m) = (c.w, c.h, px(SHADOW, scale));
                let p = c.pixels().to_vec();
                let at = |x: i32, y: i32| p[((y * w + x) * 4 + 3) as usize];
                assert_eq!(at(0, 0), 0, "clear beyond the shadow");
                assert_eq!(at(m + px(6, scale), m + px(60, scale)), 255, "the card is opaque");
                assert!(at(w / 2, h - m / 2) > 0, "shadow under the card");
                let bg = Theme::new(dark).bg;
                let inked = p
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|q| q[3] == 255 && [q[2], q[1], q[0]] != bg)
                    .count();
                assert!(inked > 2000, "text and bars were drawn ({inked} pixels)");
                if let Ok(dir) = std::env::var("HEADROOM_PREVIEW") {
                    let name = format!("panel-{}-{}.ppm", if dark { "dark" } else { "light" }, scale * 100.0);
                    let desk = if dark { [24, 52, 84] } else { [150, 175, 205] };
                    write_ppm(&std::path::Path::new(&dir).join(name), w, h, &p, desk);
                }
            }
        }
    }
}
