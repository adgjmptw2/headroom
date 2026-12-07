//! The taskbar widget: every tool's 5-hour and weekly use, always in sight, inside the Windows 10 taskbar. Its window
//! becomes a child of the taskbar (`Shell_TrayWnd`) and the task buttons' area is narrowed by its width, so nothing
//! is covered; the full width comes back when it goes away. It is drawn with per-pixel alpha so the taskbar shows
//! through, never takes focus, and a click opens the panel. Explorer may lay the taskbar out again at any time (and
//! a restart destroys the window), so `tick` checks the place and fixes it.

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use headroom::panel_layout::{self, Align, Font as Role, Ink, Item, Layout, Rect};
use headroom::tray_view::{PanelGroup, View};
use headroom::ui_config::{BarStyle, UiConfig, WidgetMode};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, GdiFlush,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, FindWindowW, GWL_STYLE, GetParent, GetWindowRect,
    HWND_TOP, IDC_ARROW, IDC_HAND, IsWindow, LoadCursorW, MA_NOACTIVATE, MoveWindow, RegisterClassExW, SW_HIDE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetCursor, SetParent, SetWindowLongW, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_SETCURSOR, WNDCLASSEXW, WS_CHILD,
    WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::draw::{self, Box2, Canvas, Font, Rgb, Theme, mix};

/// Sent after TrackMouseEvent(TME_LEAVE) when the mouse leaves (declared in the Controls headers).
const WM_MOUSELEAVE: u32 = 0x02A3;
/// How often the place in the taskbar is checked.
const CHECK_EVERY: Duration = Duration::from_millis(1000);
/// The task buttons keep at least this much room (96-DPI pixels); with less the widget stays out.
const MIN_TASKS: i32 = 200;

/// Where the widget sits: the task button area it narrowed, to give the width back.
#[derive(Clone, Copy)]
struct Dock {
    task: HWND,
    /// The task area's position inside its parent (the rebar) and its full width there.
    x: i32,
    y: i32,
    full_w: i32,
    h: i32,
}

struct State {
    hwnd: HWND,
    groups: Vec<PanelGroup>,
    enabled: bool,
    compact: bool,
    bars: BarStyle,
    dark: bool,
    scale: f64,
    layout: Layout,
    hover: bool,
    tracking: bool,
    clicked: bool,
    dirty: bool,
    dock: Option<Dock>,
    checked: Option<Instant>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub struct Widget;

impl Widget {
    pub fn new() -> Widget {
        let class = wide("headroom_tray_widget");
        // SAFETY: registers the widget's window class once; the window is made when the taskbar is found.
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
        }
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd: null_mut(),
                groups: Vec::new(),
                enabled: false,
                compact: false,
                bars: BarStyle::default(),
                dark: true,
                scale: 1.0,
                layout: panel_layout::widget_layout(&[], 36, false, BarStyle::default()),
                hover: false,
                tracking: false,
                clicked: false,
                dirty: true,
                dock: None,
                checked: None,
            })
        });
        Widget
    }

    /// New numbers or settings. Takes effect at once.
    pub fn set(&self, view: &View, ui: &UiConfig) {
        let enabled = ui.widget != WidgetMode::Off;
        let changed = with(|s| {
            let changed =
                s.groups != view.panel || s.enabled != enabled || s.compact != ui.compact || s.bars != ui.bars;
            s.groups = view.panel.clone();
            s.enabled = enabled;
            s.compact = ui.compact;
            s.bars = ui.bars;
            if changed {
                s.dirty = true;
                s.checked = None;
            }
            changed
        })
        .unwrap_or(false);
        if changed {
            self.tick();
        }
    }

    /// Keeps the widget in its place (at most once a second, or at once after a change).
    pub fn tick(&self) {
        let Some((enabled, due)) = with(|s| (s.enabled, s.checked.is_none_or(|t| t.elapsed() >= CHECK_EVERY))) else {
            return;
        };
        if !due {
            return;
        }
        with(|s| s.checked = Some(Instant::now()));
        if enabled {
            if !self.place() {
                self.remove_window();
            }
        } else {
            self.remove_window();
        }
    }

    /// The widget was clicked: its place on the screen, to open the panel beside it.
    pub fn take_click(&self) -> Option<Rect> {
        let hwnd = with(|s| std::mem::take(&mut s.clicked).then_some(s.hwnd)).flatten()?;
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: a query on our own window.
        (unsafe { GetWindowRect(hwnd, &mut r) } != 0)
            .then(|| Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top))
    }

    /// Gives the task buttons their width back and removes the window (on exit or when turned off).
    pub fn remove_window(&self) {
        let Some((hwnd, dock)) = with(|s| (std::mem::replace(&mut s.hwnd, null_mut()), s.dock.take())) else {
            return;
        };
        // SAFETY: restores explorer's task area to the width it had, then destroys our own window.
        unsafe {
            if let Some(d) = dock
                && IsWindow(d.task) != 0
            {
                MoveWindow(d.task, d.x, d.y, d.full_w, d.h, 1);
            }
            if !hwnd.is_null() && IsWindow(hwnd) != 0 {
                ShowWindow(hwnd, SW_HIDE);
                DestroyWindow(hwnd);
            }
        }
        with(|s| s.dirty = true);
    }

    /// Docks into the taskbar: makes the window when needed (also after explorer restarted), narrows the task
    /// buttons, positions and draws. `false` when there is no horizontal taskbar with room for it.
    fn place(&self) -> bool {
        let cls = |s: &str| wide(s);
        // SAFETY: plain window queries; the only windows changed are ours and explorer's task area, whose width is
        // given back in `remove_window`.
        unsafe {
            let tb = FindWindowW(cls("Shell_TrayWnd").as_ptr(), null());
            let rebar = FindWindowExW(tb, null_mut(), cls("ReBarWindow32").as_ptr(), null());
            let task = FindWindowExW(rebar, null_mut(), cls("MSTaskSwWClass").as_ptr(), null());
            if tb.is_null() || rebar.is_null() || task.is_null() {
                return false;
            }
            let (tbr, rr, tr) = (rect(tb), rect(rebar), rect(task));
            if tbr.w <= tbr.h {
                return false; // a taskbar on the left or right edge: not yet
            }
            let scale = f64::from(GetDpiForWindow(tb).clamp(48, 480)) / 96.0;
            let dark = system_dark();
            let job = with(|s| {
                let lh = panel_layout::widget_height((f64::from(tbr.h) / scale).round() as i32);
                if s.dirty || s.scale != scale || s.dark != dark || s.layout.h != lh {
                    s.layout = panel_layout::widget_layout(&s.groups, lh, s.compact, s.bars);
                }
                s.scale = scale;
                s.dark = dark;
                (s.hwnd, px(s.layout.w, scale), px(s.layout.h, scale), s.dirty)
            });
            let Some((mut hwnd, w, h, mut dirty)) = job else {
                return false;
            };
            let (x_in_rebar, y_in_rebar) = (tr.x - rr.x, tr.y - rr.y);
            let full_w = rr.w - x_in_rebar;
            let want = full_w - w;
            if w <= 8 || want < px(MIN_TASKS, scale) {
                return false;
            }
            if hwnd.is_null() || IsWindow(hwnd) == 0 || GetParent(hwnd) != tb {
                if !hwnd.is_null() && IsWindow(hwnd) != 0 {
                    DestroyWindow(hwnd);
                }
                hwnd = create(tb);
                if hwnd.is_null() {
                    return false;
                }
                dirty = true;
                with(|s| s.hwnd = hwnd);
            }
            if tr.w != want {
                MoveWindow(task, x_in_rebar, y_in_rebar, want, tr.h, 1);
            }
            with(|s| {
                s.dock = Some(Dock {
                    task,
                    x: x_in_rebar,
                    y: y_in_rebar,
                    full_w,
                    h: tr.h,
                })
            });
            // taskbar client coordinates: the right end of the rebar, centred vertically
            let (x, y) = (rr.right() - w - tbr.x, (tbr.h - h) / 2);
            let wr = rect(hwnd);
            if dirty || wr.w != w || wr.h != h || wr.x - tbr.x != x || wr.y - tbr.y != y {
                if !redraw(hwnd) {
                    return false;
                }
                SetWindowPos(hwnd, HWND_TOP, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            true
        }
    }
}

/// Makes the widget window and puts it inside the taskbar.
unsafe fn create(tb: HWND) -> HWND {
    let class = wide("headroom_tray_widget");
    let title = wide("Headroom");
    // SAFETY: a layered tool window of our own class, turned into a child of the taskbar (Windows 8+ allows
    // layered child windows; the manifest says this program supports them).
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if hwnd.is_null() {
            return hwnd;
        }
        SetWindowLongW(hwnd, GWL_STYLE, (WS_CHILD | WS_CLIPSIBLINGS) as i32);
        if SetParent(hwnd, tb).is_null() {
            DestroyWindow(hwnd);
            return null_mut();
        }
        hwnd
    }
}

fn rect(hwnd: HWND) -> Rect {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: a query with a valid out-pointer.
    unsafe { GetWindowRect(hwnd, &mut r) };
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

fn px(v: i32, scale: f64) -> i32 {
    (f64::from(v) * scale).round() as i32
}

/// Draws the current state into the window (its size; the position is set separately).
fn redraw(hwnd: HWND) -> bool {
    let Some(canvas) = with(|s| {
        s.dirty = false;
        render(&s.layout, s.scale, s.dark, s.hover)
    })
    .flatten() else {
        return false;
    };
    let size = SIZE {
        cx: canvas.w,
        cy: canvas.h,
    };
    let src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    // SAFETY: premultiplied pixels of `size` selected into the canvas DC; the position stays where it is.
    unsafe { UpdateLayeredWindow(hwnd, null_mut(), null(), &size, canvas.dc, &src, 0, &blend, ULW_ALPHA) != 0 }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // never take focus from what the user is doing
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_SETCURSOR => {
            // SAFETY: a system cursor.
            unsafe { SetCursor(LoadCursorW(null_mut(), IDC_HAND)) };
            1
        }
        WM_MOUSEMOVE => {
            let r = with(|s| {
                let changed = !s.hover;
                s.hover = true;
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
                    redraw(hwnd);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            let changed = with(|s| {
                s.tracking = false;
                std::mem::replace(&mut s.hover, false)
            });
            if changed == Some(true) {
                redraw(hwnd);
            }
            0
        }
        WM_LBUTTONUP => {
            with(|s| s.clicked = true);
            0
        }
        // SAFETY: the default handling for everything else.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Dark unless the taskbar theme is set to light.
fn system_dark() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let value = wide("SystemUsesLightTheme");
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

/// Premultiplied "over": `rgb` at `a` on top of pixel `i`.
fn over(p: &mut [u8], i: usize, rgb: Rgb, a: f64) {
    if a <= 0.0 {
        return;
    }
    for k in 0..3 {
        p[i + k] = (f64::from(rgb[2 - k]) * a + f64::from(p[i + k]) * (1.0 - a)).round() as u8;
    }
    p[i + 3] = (255.0 * a + f64::from(p[i + 3]) * (1.0 - a)).round() as u8;
}

fn over_round(c: &mut Canvas, b: Box2, radius: f64, rgb: Rgb, opacity: f64) {
    let (w, h) = (c.w, c.h);
    let p = c.pixels();
    for y in (b.y0.floor() as i32).max(0)..(b.y1.ceil() as i32).min(h) {
        for x in (b.x0.floor() as i32).max(0)..(b.x1.ceil() as i32).min(w) {
            let a = (0.5 - b.distance(f64::from(x) + 0.5, f64::from(y) + 0.5, radius)).clamp(0.0, 1.0) * opacity;
            over(p, ((y * w + x) * 4) as usize, rgb, a);
        }
    }
}

/// The widget on a transparent background: shapes composited directly, text through a grey-scale coverage mask
/// (ClearType's colour fringes would show where the taskbar shows through).
pub fn render(layout: &Layout, scale: f64, dark: bool, hover: bool) -> Option<Canvas> {
    let s = scale;
    let (w, h) = (px(layout.w, s), px(layout.h, s));
    let mut out = Canvas::new(w, h)?;
    let mut mask = Canvas::new(w, h)?;
    // alpha 1 everywhere: clicks land on the widget instead of falling through to the taskbar
    for px in out.pixels().as_chunks_mut::<4>().0.iter_mut() {
        *px = [0, 0, 0, 1];
    }
    mask.clear([0, 0, 0]);
    let t = Theme::new(dark);
    let (tint, text, text2): (Rgb, Rgb, Rgb) = if dark {
        ([255, 255, 255], [242, 242, 242], [175, 175, 180])
    } else {
        ([0, 0, 0], [20, 20, 20], [80, 80, 86])
    };
    let b = |r: &Rect| Box2::of(r, s, 0);
    if hover {
        over_round(&mut out, b(&Rect::new(0, 0, layout.w, layout.h)), 5.0 * s, tint, 0.10);
    }
    for item in &layout.items {
        match item {
            Item::Mark { r, vendor } => {
                let v = t.vendor(*vendor);
                over_round(&mut out, b(r), 4.0 * s, v, 0.28);
            }
            Item::Bar { r, used, level, style } => {
                let bb = b(r);
                let colour = t.level(*level);
                let track = mix(if dark { [40, 40, 44] } else { [235, 235, 238] }, tint, 0.18);
                match style {
                    BarStyle::Solid => {
                        over_round(&mut out, bb, bb.h() / 2.0, track, 0.9);
                        if let Some(u) = used.filter(|u| *u > 0.0) {
                            let fw = (bb.w() * u.min(100.0) / 100.0).max(bb.h());
                            over_round(&mut out, Box2 { x1: bb.x0 + fw, ..bb }, bb.h() / 2.0, colour, 1.0);
                        }
                    }
                    BarStyle::Segments => {
                        let gap = 1.0 * s;
                        let sw = (bb.w() - gap * 9.0) / 10.0;
                        let lit = used.map_or(0, |u| ((u.clamp(0.0, 100.0) / 10.0).ceil() as usize).min(10));
                        for i in 0..10 {
                            let x0 = bb.x0 + i as f64 * (sw + gap);
                            let seg = Box2 { x0, x1: x0 + sw, ..bb };
                            if i < lit {
                                over_round(&mut out, seg, s, colour, 1.0);
                            } else {
                                over_round(&mut out, seg, s, track, 0.9);
                            }
                        }
                    }
                }
            }
            Item::Rule { r } => over_round(&mut out, b(r), 0.0, tint, 0.22),
            _ => {}
        }
    }
    // text: white on black into the mask, then each piece composited in its own colour
    let number = Font::new("Consolas", 11.5, 700, s, false);
    let tiny = Font::new("Consolas", 10.0, 400, s, false);
    let letter = Font::new("Segoe UI", 9.5, 700, s, false);
    let mut pieces: Vec<(Box2, Rgb)> = Vec::new();
    for item in &layout.items {
        match item {
            Item::Text {
                r,
                text: s_text,
                ink,
                font,
                align,
            } => {
                let f = if *font == Role::Tiny { &tiny } else { &number };
                let a = match align {
                    Align::Left => DT_LEFT,
                    Align::Right => DT_RIGHT,
                    Align::Center => DT_CENTER,
                };
                let flags = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | a;
                mask.text(b(r), s_text, f.0, [255, 255, 255], flags);
                let colour = match ink {
                    Ink::Level(l) => t.level(*l),
                    Ink::Secondary | Ink::Tertiary => text2,
                    Ink::Primary | Ink::Accent => text,
                };
                pieces.push((b(r), colour));
            }
            Item::Mark { r, vendor } => {
                let flags = DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX;
                mask.text(b(r), draw::vendor_letter(*vendor), letter.0, [255, 255, 255], flags);
                pieces.push((b(r), mix(t.vendor(*vendor), text, 0.25)));
            }
            _ => {}
        }
    }
    // SAFETY: makes GDI finish drawing before the mask is read.
    unsafe { GdiFlush() };
    let m = mask.pixels().to_vec();
    let p = out.pixels();
    for (bx, colour) in pieces {
        let r = bx.to_rect();
        for y in r.top.max(0)..r.bottom.min(h) {
            for x in r.left.max(0)..r.right.min(w) {
                let i = ((y * w + x) * 4) as usize;
                let cov = f64::from(m[i].max(m[i + 1]).max(m[i + 2])) / 255.0;
                over(p, i, colour, cov);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use headroom::ui_config::BarStyle;

    use super::*;
    use crate::panel::tests::{sample, write_ppm};

    /// Draws the widget off screen over a dark and a light taskbar colour; HEADROOM_PREVIEW=<folder> writes them.
    #[test]
    fn draws_the_widget_off_screen() {
        let groups = sample();
        for (name, dark, compact, bars, scale) in [
            ("widget-dark", true, false, BarStyle::Segments, 1.0),
            ("widget-dark-compact-solid", true, true, BarStyle::Solid, 1.0),
            ("widget-light-150", false, false, BarStyle::Segments, 1.5),
        ] {
            let layout = panel_layout::widget_layout(&groups, 36, compact, bars);
            let mut c = render(&layout, scale, dark, false).expect("a bitmap");
            let (w, h) = (c.w, c.h);
            let p = c.pixels().to_vec();
            assert!(
                p.as_chunks::<4>().0.iter().all(|q| q[3] >= 1),
                "{name}: clickable everywhere"
            );
            let inked = p.as_chunks::<4>().0.iter().filter(|q| q[3] > 128).count();
            assert!(inked > 300, "{name}: drawn ({inked})");
            if let Ok(dir) = std::env::var("HEADROOM_PREVIEW") {
                let bar = if dark { [16, 16, 18] } else { [230, 232, 236] };
                write_ppm(&std::path::Path::new(&dir).join(format!("{name}.ppm")), w, h, &p, bar);
            }
        }
    }
}
