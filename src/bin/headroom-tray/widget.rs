//! The taskbar widget: every tool's 5-hour and weekly use, always in sight. Two places:
//! - "위" (default): a small rounded strip just above the taskbar by the clock, on top of other windows; it steps
//!   aside while a full-screen app or a game runs.
//! - "안": a child of the taskbar (`Shell_TrayWnd`) over the right end of the task buttons' area, drawn with the
//!   taskbar showing through. Windows 10 (19045) undoes outside resizing of that area, so this suits only taskbars
//!   with room to spare; otherwise the last buttons go under it.
//!
//! It never takes focus, and a click opens the panel. Explorer may lay the taskbar out again at any time (and a
//! restart destroys a child window), so `tick` checks the place and fixes it.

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
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, FindWindowW, GWL_STYLE, GetParent, GetWindowRect,
    HWND_TOP, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IsWindow, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SW_HIDE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetCursor, SetParent, SetWindowLongW, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_SETCURSOR, WNDCLASSEXW, WS_CHILD,
    WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::draw::{self, Box2, Canvas, Font, Rgb, Theme, mix};
use crate::panel;

/// Sent after TrackMouseEvent(TME_LEAVE) when the mouse leaves (declared in the Controls headers).
const WM_MOUSELEAVE: u32 = 0x02A3;
/// How often the place in the taskbar is checked.
const CHECK_EVERY: Duration = Duration::from_millis(1000);
/// The task buttons keep at least this much room (96-DPI pixels); with less the widget stays out.
const MIN_TASKS: i32 = 200;
/// The floating strip's distance from the work area's edges (96-DPI pixels).
const FLOAT_GAP: i32 = 8;
/// How often a floating widget looks for a running game (a process list snapshot).
const GAME_CHECK: Duration = Duration::from_secs(5);

struct State {
    hwnd: HWND,
    /// The place the current window was made for.
    made_for: WidgetMode,
    groups: Vec<PanelGroup>,
    mode: WidgetMode,
    compact: bool,
    bars: BarStyle,
    dark: bool,
    scale: f64,
    layout: Layout,
    hover: bool,
    tracking: bool,
    clicked: bool,
    dirty: bool,
    checked: Option<Instant>,
    game: bool,
    game_checked: Option<Instant>,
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
                made_for: WidgetMode::Off,
                groups: Vec::new(),
                mode: WidgetMode::Off,
                compact: false,
                bars: BarStyle::default(),
                dark: true,
                scale: 1.0,
                layout: panel_layout::widget_layout(&[], 36, false, BarStyle::default()),
                hover: false,
                tracking: false,
                clicked: false,
                dirty: true,
                checked: None,
                game: false,
                game_checked: None,
            })
        });
        Widget
    }

    /// New numbers or settings. Takes effect at once.
    pub fn set(&self, view: &View, ui: &UiConfig) {
        let changed = with(|s| {
            let changed = s.groups != view.panel || s.mode != ui.widget || s.compact != ui.compact || s.bars != ui.bars;
            s.groups = view.panel.clone();
            s.mode = ui.widget;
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
        let Some((mode, due)) = with(|s| (s.mode, s.checked.is_none_or(|t| t.elapsed() >= CHECK_EVERY))) else {
            return;
        };
        if !due {
            return;
        }
        with(|s| s.checked = Some(Instant::now()));
        let placed = match mode {
            WidgetMode::Taskbar => self.place(),
            WidgetMode::Floating => self.place_floating(),
            WidgetMode::Off => false,
        };
        if !placed {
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

    /// Removes the window (on exit, when turned off, or when the taskbar has no room for it).
    pub fn remove_window(&self) {
        let Some(hwnd) = with(|s| std::mem::replace(&mut s.hwnd, null_mut())) else {
            return;
        };
        // SAFETY: destroys our own window.
        unsafe {
            if !hwnd.is_null() && IsWindow(hwnd) != 0 {
                ShowWindow(hwnd, SW_HIDE);
                DestroyWindow(hwnd);
            }
        }
        with(|s| {
            s.dirty = true;
            // a destroyed window gets no WM_MOUSELEAVE
            s.hover = false;
            s.tracking = false;
        });
    }

    /// Docks into the taskbar: makes the window when needed (also after explorer restarted), positions and
    /// draws. `false` when there is no horizontal taskbar with room for it.
    fn place(&self) -> bool {
        let cls = |s: &str| wide(s);
        // SAFETY: plain window queries; the only window changed is ours.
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
                    s.dirty = true;
                    s.layout = panel_layout::widget_layout(&s.groups, lh, s.compact, s.bars);
                }
                s.scale = scale;
                s.dark = dark;
                (s.hwnd, px(s.layout.w, scale), px(s.layout.h, scale), s.dirty)
            });
            let Some((mut hwnd, w, h, mut dirty)) = job else {
                return false;
            };
            if w <= 8 || tr.right() - tr.x - w < px(MIN_TASKS, scale) {
                return false;
            }
            let made_for = with(|s| s.made_for).unwrap_or(WidgetMode::Off);
            if hwnd.is_null() || IsWindow(hwnd) == 0 || GetParent(hwnd) != tb || made_for != WidgetMode::Taskbar {
                if !hwnd.is_null() && IsWindow(hwnd) != 0 {
                    DestroyWindow(hwnd);
                }
                hwnd = create(tb);
                if hwnd.is_null() {
                    return false;
                }
                dirty = true;
                with(|s| {
                    s.hwnd = hwnd;
                    s.made_for = WidgetMode::Taskbar;
                    s.hover = false;
                    s.tracking = false;
                });
            }
            // taskbar client coordinates: the right end of the task area, centred vertically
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

impl Widget {
    /// A strip just above the taskbar by the clock (below it for a taskbar at the top), on top of other windows,
    /// hidden while a full-screen app or a game runs. `false` when there is no screen to put it on.
    fn place_floating(&self) -> bool {
        // SAFETY: plain window and monitor queries; the only window changed is ours.
        unsafe {
            let tb = FindWindowW(wide("Shell_TrayWnd").as_ptr(), null());
            let mon = if tb.is_null() {
                MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
            } else {
                MonitorFromWindow(tb, MONITOR_DEFAULTTOPRIMARY)
            };
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(mon, &mut mi) == 0 {
                return false;
            }
            let (mut dx, mut dy) = (96u32, 96u32);
            if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) != 0 {
                dx = 96;
            }
            let scale = f64::from(dx.clamp(48, 480)) / 96.0;
            let work = mi.rcWork;
            let hwnd = with(|s| s.hwnd).unwrap_or(null_mut());
            // out of the way of games and full-screen apps (the window stays, hidden)
            if panel::fullscreen_app(hwnd) || self.game_running() {
                if !hwnd.is_null() {
                    ShowWindow(hwnd, SW_HIDE);
                }
                return true;
            }
            let dark = system_dark();
            let job = with(|s| {
                if s.dirty || s.scale != scale || s.dark != dark || s.made_for != WidgetMode::Floating {
                    s.dirty = true;
                    s.layout = panel_layout::widget_layout(&s.groups, 32, s.compact, s.bars);
                }
                s.scale = scale;
                s.dark = dark;
                (px(s.layout.w, scale), px(s.layout.h, scale), s.dirty, s.made_for)
            });
            let Some((w, h, mut dirty, made_for)) = job else {
                return false;
            };
            if w <= 8 {
                return false;
            }
            let mut hwnd = hwnd;
            if hwnd.is_null() || IsWindow(hwnd) == 0 || made_for != WidgetMode::Floating {
                if !hwnd.is_null() && IsWindow(hwnd) != 0 {
                    DestroyWindow(hwnd);
                }
                hwnd = create_floating();
                if hwnd.is_null() {
                    return false;
                }
                dirty = true;
                with(|s| {
                    s.hwnd = hwnd;
                    s.made_for = WidgetMode::Floating;
                    s.dirty = true;
                    s.hover = false;
                    s.tracking = false;
                });
            }
            let gap = px(FLOAT_GAP, scale);
            let top_bar = !tb.is_null() && {
                let r = rect(tb);
                r.w > r.h && r.y <= mi.rcMonitor.top
            };
            let x = work.right - w - gap;
            let y = if top_bar { work.top + gap } else { work.bottom - h - gap };
            let wr = rect(hwnd);
            let hidden = windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd) == 0;
            if dirty || hidden || wr.w != w || wr.h != h || wr.x != x || wr.y != y {
                if !redraw(hwnd) {
                    return false;
                }
                SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            true
        }
    }

    fn game_running(&self) -> bool {
        let due = with(|s| s.game_checked.is_none_or(|t| t.elapsed() >= GAME_CHECK)).unwrap_or(false);
        if !due {
            return with(|s| s.game).unwrap_or(false);
        }
        let game = headroom::game_guard::game_running();
        with(|s| {
            s.game = game;
            s.game_checked = Some(Instant::now());
        });
        game
    }
}

/// Makes the floating strip window.
unsafe fn create_floating() -> HWND {
    let class = wide("headroom_tray_widget");
    let title = wide("Headroom");
    // SAFETY: a layered, topmost tool window of our own class that never takes focus.
    unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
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
        )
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
        render(&s.layout, s.scale, s.dark, s.hover, s.made_for == WidgetMode::Floating)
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
pub fn render(layout: &Layout, scale: f64, dark: bool, hover: bool, floating: bool) -> Option<Canvas> {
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
    if floating {
        // over other windows: its own rounded card, so the text never sits on a busy background
        let all = b(&Rect::new(0, 0, layout.w, layout.h));
        over_round(&mut out, all, 9.0 * s, t.shell_border, 0.96);
        over_round(&mut out, all.inset(s.max(1.0)), 8.0 * s, t.shell, 1.0);
    }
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
            let mut c = render(&layout, scale, dark, false, compact).expect("a bitmap");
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
