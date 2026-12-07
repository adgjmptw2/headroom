//! The analysis window: each account window's use over the last day, week or month as a step line, where it is
//! headed (a dashed line from now), and the numbers behind it. A normal window (title bar, taskbar button, resizable)
//! made when opened and destroyed when closed: its readings, bitmap and worker go with it. History is read on a
//! worker thread, never on the tray thread; while open it is brought up to date once a minute, not while minimized.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};

use headroom::analysis_layout::{self, Entry, Input, MIN_H, MIN_W, OPEN_H, OPEN_W, Pick, Screen, Series};
use headroom::chart::{self, Ahead, Cache, Frame, Span};
use headroom::config::{self, Config};
use headroom::panel_layout::{Hit, Rect};
use headroom::store::Store;
use headroom::tray_view::{Level, level_of};
use headroom::ui_config::{PanelStyle, UiConfig};
use headroom::{game_guard, paths, report, time};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, DT_CENTER, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, EndPaint, GdiFlush,
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIcon, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, GetClientRect, GetCursorPos, HICON,
    HTCLIENT, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_HAND, IsIconic, KillTimer, LoadCursorW, MINMAXINFO, PostMessageW,
    RegisterClassExW, SIZE_MINIMIZED, SW_RESTORE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER,
    SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, WM_APP, WM_CLOSE, WM_DPICHANGED,
    WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SETICON, WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WNDCLASSEXW,
    WS_OVERLAPPEDWINDOW,
};

use crate::draw::{self, Box2, Canvas, Font, Theme};
use crate::panel;

/// Sent after TrackMouseEvent(TME_LEAVE) when the mouse leaves (declared in the Controls headers).
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The worker has fresh readings.
const WM_APP_DATA: u32 = WM_APP + 1;
const REFRESH_TIMER: usize = 1;
/// How often an open window is brought up to date.
const REFRESH_MS: u32 = 60_000;
const LINE: u32 = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;

/// What the worker sends: the accounts with their readings.
struct Data {
    entries: Vec<Entry>,
}

/// The fonts of the chart's own labels at one scale.
struct ChartFonts {
    key: (PanelStyle, i64),
    small: Font,
    bold: Font,
}

struct State {
    hwnd: HWND,
    ui: UiConfig,
    dark: bool,
    /// Pixels per layout pixel (the monitor's DPI / 96).
    scale: f64,
    /// Client size in pixels.
    size: (i32, i32),
    data: Option<Data>,
    pick: Pick,
    /// The first account the list shows (the wheel scrolls it).
    first: usize,
    /// Wheel movement not yet a whole row.
    wheel: i32,
    /// The last layout drawn: what a click or the pointer is over.
    screen: Option<Screen>,
    /// The pointer, client pixels, while it is over the window.
    pointer: Option<(i32, i32)>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    tracking: bool,
    minimized: bool,
    /// A refresh came due while minimized: one is made when it is shown again.
    behind: bool,
    /// Asks the worker for fresh readings; dropping it ends the worker.
    ask: Sender<()>,
    news: Receiver<Data>,
    /// Kept between paints while the size stays the same.
    canvas: Option<Canvas>,
    fonts: Option<ChartFonts>,
    icons: [HICON; 2],
}

impl Drop for State {
    fn drop(&mut self) {
        for i in self.icons {
            if !i.is_null() {
                // SAFETY: icons we made; the window that used them is gone.
                unsafe { DestroyIcon(i) };
            }
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` on the window's state. Win32 calls that send messages back to the window must be made outside it.
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

const CLASS: &str = "headroom_analysis";

/// Opens the window, or brings it forward when it is open already.
pub fn open(ui: &UiConfig) {
    // never take the keyboard from a game or a full-screen app
    let busy = panel::fullscreen_app(null_mut()) || game_guard::game_running();
    show(ui, !busy);
}

fn show(ui: &UiConfig, activate: bool) {
    let busy = !activate;
    if let Some(hwnd) = with(|s| s.hwnd) {
        // SAFETY: our own window.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, if busy { SW_SHOWNOACTIVATE } else { SW_RESTORE });
            }
            if !busy {
                SetForegroundWindow(hwnd);
            }
        }
        return;
    }
    let class = wide(CLASS);
    // SAFETY: registers the class once; its procedure is `wndproc`.
    unsafe {
        let inst = GetModuleHandleW(null());
        if !REGISTERED.get() {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: inst,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            if RegisterClassExW(&wc) == 0 {
                return;
            }
            REGISTERED.set(true);
        }
    }
    // the monitor under the pointer (the panel or the tray icon is there)
    let (work, dpi) = monitor_at_cursor();
    let scale = f64::from(dpi) / 96.0;
    let style = WS_OVERLAPPEDWINDOW;
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: px(OPEN_W, scale),
        bottom: px(OPEN_H, scale),
    };
    // SAFETY: plain computations on a local rectangle.
    unsafe { AdjustWindowRectExForDpi(&mut rc, style, 0, 0, dpi) };
    let (ww, wh) = ((rc.right - rc.left).min(work.w), (rc.bottom - rc.top).min(work.h));
    let (x, y) = (work.x + (work.w - ww) / 2, work.y + (work.h - wh) / 2);
    let title = wide("Headroom 분석");
    // SAFETY: creates one window of our class; its messages find no state until it is stored below.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            ww,
            wh,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    if hwnd.is_null() {
        return;
    }
    let (ask, news) = worker(hwnd);
    let dark = panel::dark_for(ui.theme);
    let icons = [app_icon(32, scale), app_icon(16, scale)];
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            hwnd,
            ui: ui.clone(),
            dark,
            scale,
            size: (0, 0),
            data: None,
            pick: Pick::default(),
            first: 0,
            wheel: 0,
            screen: None,
            pointer: None,
            hover: None,
            pressed: None,
            tracking: false,
            minimized: false,
            behind: false,
            ask,
            news,
            canvas: None,
            fonts: None,
            icons,
        })
    });
    set_title_bar(hwnd, dark);
    // SAFETY: our own window: its icons, a thread timer on it, and showing it.
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icons[0] as LPARAM);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icons[1] as LPARAM);
        SetTimer(hwnd, REFRESH_TIMER, REFRESH_MS, None);
        ShowWindow(hwnd, if busy { SW_SHOWNOACTIVATE } else { SW_SHOWNORMAL });
        if !busy {
            SetForegroundWindow(hwnd);
        }
    }
    // the size Windows gave it (WM_SIZE may have come before the state was stored)
    let mut cr = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: a query on our own window.
    unsafe { GetClientRect(hwnd, &mut cr) };
    with(|s| {
        s.size = (cr.right - cr.left, cr.bottom - cr.top);
        let _ = s.ask.send(());
    });
    invalidate(hwnd);
}

/// The settings changed (style, theme): drawn again in the new ones.
pub fn set_ui(ui: &UiConfig) {
    let Some((hwnd, dark)) = with(|s| {
        s.ui = ui.clone();
        s.dark = panel::dark_for(ui.theme);
        s.fonts = None;
        (s.hwnd, s.dark)
    }) else {
        return;
    };
    set_title_bar(hwnd, dark);
    invalidate(hwnd);
}

/// On exit: closes the window if it is open.
pub fn close() {
    if let Some(hwnd) = with(|s| s.hwnd) {
        // SAFETY: our own window; its WM_NCDESTROY drops the state.
        unsafe { DestroyWindow(hwnd) };
    }
}

/// A dark title bar with a dark theme (Windows 10 1809+; ignored where unknown).
fn set_title_bar(hwnd: HWND, dark: bool) {
    let on: i32 = dark.into();
    // SAFETY: one BOOL-sized value for our own window.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&on as *const i32).cast(),
            4,
        )
    };
}

fn invalidate(hwnd: HWND) {
    // SAFETY: our own window; the paint comes later through the message loop.
    unsafe { InvalidateRect(hwnd, null(), 0) };
}

/// Reads the history on its own thread: all kept days the first time, then only what is new, each time it is asked.
/// It ends when the window goes (its channels close).
fn worker(hwnd: HWND) -> (Sender<()>, Receiver<Data>) {
    let (ask, asks) = mpsc::channel::<()>();
    let (tx, news) = mpsc::channel::<Data>();
    let target = hwnd as usize;
    std::thread::spawn(move || {
        let store = Store::new(paths::data_dir());
        let mut cache = Cache::default();
        let mut cfg: Option<Config> = None;
        while asks.recv().is_ok() {
            // several asks while reading: one read
            while asks.try_recv().is_ok() {}
            // the window closed while the store was busy: stop waiting
            let closed = || matches!(asks.try_recv(), Err(mpsc::TryRecvError::Disconnected));
            let Some(data) = read(&store, &mut cache, &mut cfg, closed) else {
                continue;
            };
            if tx.send(data).is_err() {
                break;
            }
            // SAFETY: posting to a window that may be gone just fails.
            unsafe { PostMessageW(target as HWND, WM_APP_DATA, 0, 0) };
        }
    });
    (ask, news)
}

/// The accounts as the panel shows them, with their readings. `None` when the store cannot be read right now or the
/// window closed meanwhile (the old readings stay up). `cfg`: the last settings that loaded, kept for when the file
/// cannot be read for a moment (defaults would show hidden accounts again).
fn read(store: &Store, cache: &mut Cache, cfg: &mut Option<Config>, closed: impl Fn() -> bool) -> Option<Data> {
    let now = time::now_ms();
    // held by another program for a moment: a few tries; a file that stays unreadable gets the defaults, as in the tray
    for attempt in 0..5 {
        match Config::load() {
            Ok(c) => {
                *cfg = Some(c);
                break;
            }
            Err(_) if cfg.is_none() && attempt < 4 && !closed() => {
                std::thread::sleep(std::time::Duration::from_millis(100))
            }
            Err(_) => break,
        }
    }
    if closed() {
        return None;
    }
    let cfg = cfg.get_or_insert_with(|| Config::from_text(config::config_path(), None).expect("defaults always load"));
    // another process holds the lock only for a moment; never wait on it past the window's life
    let (latest, state) = loop {
        if let Some(l) = store.try_lock().ok()? {
            break (l.latest.clone(), l.state.clone());
        }
        if closed() {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    cache.read_new(store).ok()?;
    for s in latest.samples.values() {
        cache.add(s);
    }
    cache.prune(now);
    let views = report::build(cfg, &latest, &state, &BTreeMap::new(), now);
    Some(Data {
        entries: analysis_layout::entries(&views, cache, now),
    })
}

fn px(v: i32, scale: f64) -> i32 {
    (f64::from(v) * scale).round() as i32
}

/// The work area and DPI of the monitor under the pointer.
fn monitor_at_cursor() -> (Rect, u32) {
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: plain queries with valid out-pointers.
    unsafe {
        GetCursorPos(&mut p);
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        let work = if GetMonitorInfoW(mon, &mut mi) != 0 {
            let r = mi.rcWork;
            Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
        } else {
            Rect::new(0, 0, 1280, 720)
        };
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) != 0 {
            dx = 96;
        }
        (work, dx.clamp(48, 480))
    }
}

/// The window's icon: a small chart on a rounded tile, `size` layout pixels.
fn app_icon(size: i32, scale: f64) -> HICON {
    let n = px(size, scale).max(16);
    let Some(mut c) = Canvas::new(n, n) else {
        return null_mut();
    };
    c.fill([0, 0, 0], 0);
    let f = f64::from(n);
    let tile = Box2 {
        x0: 0.0,
        y0: 0.0,
        x1: f,
        y1: f,
    };
    c.round(tile, f * 0.22, [37, 99, 235], 1.0);
    let pts = [
        (0.2 * f, 0.72 * f),
        (0.42 * f, 0.5 * f),
        (0.58 * f, 0.62 * f),
        (0.8 * f, 0.3 * f),
    ];
    c.polyline(&pts, (f * 0.1).max(2.0), [255, 255, 255]);
    // the colour with its alpha decides; the monochrome mask (rows of whole 16-bit words) is all "draw"
    let mask = vec![0u8; ((n as usize).div_ceil(16) * 2) * n as usize];
    let bits = c.pixels().to_vec();
    // SAFETY: n×n 32-bit colour bits and a mask of the size above.
    unsafe { CreateIcon(GetModuleHandleW(null()), n, n, 1, 32, mask.as_ptr(), bits.as_ptr()) }
}

impl State {
    /// Client pixels → layout pixels.
    fn to_layout(&self, x: i32, y: i32) -> (i32, i32) {
        (
            (f64::from(x) / self.scale).floor() as i32,
            (f64::from(y) / self.scale).floor() as i32,
        )
    }

    /// The chart's box in client pixels, when a chart is shown.
    fn plot(&self) -> Option<Box2> {
        self.screen.as_ref()?.plot.map(|p| Box2::of(&p, self.scale, 0))
    }

    /// Lays the window out and draws it into the kept bitmap.
    fn draw(&mut self) -> Option<&Canvas> {
        let (w, h) = self.size;
        if self.canvas.as_ref().is_none_or(|c| c.w != w || c.h != h) {
            self.canvas = None; // the old bitmap goes before the new one is made
            self.canvas = Canvas::new(w, h);
        }
        let s = self.scale;
        let key = (self.ui.style, (s * 100.0).round() as i64);
        if self.fonts.as_ref().is_none_or(|f| f.key != key) {
            let face = draw::face(self.ui.style);
            self.fonts = Some(ChartFonts {
                key,
                small: Font::new(face, 11.0, 400, s, true),
                bold: Font::new(face, 11.0, 600, s, true),
            });
        }
        let t = Theme::new(self.ui.style, self.dark);
        let now = time::now_ms();
        let entries = self.data.as_ref().map_or(&[][..], |d| &d.entries[..]);
        let chosen = self.pick.resolve(entries);
        let screen = analysis_layout::layout(
            (f64::from(w) / s).floor() as i32,
            (f64::from(h) / s).floor() as i32,
            &Input {
                entries,
                chosen,
                loading: self.data.is_none(),
                now,
                first: self.first,
            },
        );
        let c = self.canvas.as_mut()?;
        c.fill(t.shell, 255);
        panel::paint(c, &screen.layout.items, s, 0, &t, self.hover);
        // SAFETY: GDI finishes the text before the chart's pixels are written.
        unsafe { GdiFlush() };
        if let (Some(plot), Some(ch), Some(f)) = (screen.plot, chosen, self.fonts.as_ref()) {
            let series = &entries[ch.entry].series[ch.series];
            let pointer = self.pointer.map(|(x, y)| (f64::from(x) + 0.5, f64::from(y) + 0.5));
            draw_chart(c, &t, f, Box2::of(&plot, s, 0), s, series, ch.span, now, pointer);
        }
        self.screen = Some(screen);
        self.canvas.as_ref()
    }
}

/// The chart in `b` (client pixels): the grid and labels, the use as a filled step line, resets, now, the forecast,
/// and what the pointer is over.
#[allow(clippy::too_many_arguments)]
fn draw_chart(
    c: &mut Canvas,
    t: &Theme,
    f: &ChartFonts,
    b: Box2,
    s: f64,
    series: &Series,
    span: Span,
    now: i64,
    pointer: Option<(f64, f64)>,
) {
    let frame = Frame::new(span, now);
    // the dot style's accent is its warning red: the use is drawn in the text colour there
    let ink = if t.style == PanelStyle::Dots { t.text } else { t.accent };
    let (x0, y0, w, h) = (b.x0, b.y0, b.w(), b.h());
    let xt = |tm: i64| frame.x(tm, x0, w);
    let yv = |v: f64| chart::y(v, y0, h);
    let hair = s.max(1.0).round();
    // crisp hairlines sit on pixel centres
    let snap = |v: f64| v.floor() + 0.5 * hair;
    let nx = xt(now);
    let mut labels: Vec<(Box2, String, bool, u32, draw::Rgb)> = Vec::new();
    // ahead of now: a faint band
    c.round(Box2 { x0: nx, ..b }, 0.0, t.tint, 0.035);
    for v in [0.0, 25.0, 50.0, 75.0, 100.0] {
        let y = snap(yv(v));
        c.line((x0, y), (b.x1, y), hair, t.rule, 1.0);
        if v as i64 % 50 == 0 {
            let r = Box2 {
                x0: x0 - 44.0 * s,
                x1: x0 - 8.0 * s,
                y0: y - 8.0 * s,
                y1: y + 8.0 * s,
            };
            labels.push((r, format!("{v:.0}%"), false, DT_RIGHT, t.text3));
        }
    }
    for (tm, label) in chart::ticks(&frame, span, chart::local_offset_ms(now)) {
        let x = snap(xt(tm));
        c.line((x, y0), (x, b.y1), hair, t.rule, 0.6);
        let r = Box2 {
            x0: x - 40.0 * s,
            x1: x + 40.0 * s,
            y0: b.y1 + 6.0 * s,
            y1: b.y1 + 24.0 * s,
        };
        labels.push((r, label, false, DT_CENTER, t.text3));
    }
    let (corners, resets) = chart::steps(&series.points, now);
    // the area under the line, one pixel column at a time (its middle's value)
    let (ca, cb) = (x0.floor() as i32, nx.min(b.x1).ceil() as i32);
    let tops: Vec<f64> = (ca..cb)
        .map(|x| {
            let tm = frame.t_at(f64::from(x) + 0.5, x0, w);
            if tm < frame.t0 || tm > now {
                return f64::NAN;
            }
            chart::value_at(&corners, tm).map_or(f64::NAN, yv)
        })
        .collect();
    c.fill_under(ca, &tops, b.y1, ink, 0.14);
    for r in resets.iter().filter(|r| **r > frame.t0 && **r <= now) {
        let x = snap(xt(*r));
        c.dashed((x, y0), (x, b.y1), hair, (3.0 * s, 3.0 * s), t.text3);
    }
    let thin = chart::thin(&corners, frame.t0, frame.t1, w.ceil().max(1.0) as usize);
    let line: Vec<(f64, f64)> = thin.iter().map(|(tm, v)| (xt(*tm), yv(*v))).collect();
    c.polyline(&line, 2.0 * s, ink);
    // now
    c.dashed(
        (snap(nx), y0 - 2.0 * s),
        (snap(nx), b.y1),
        hair,
        (2.0 * s, 3.0 * s),
        t.text2,
    );
    labels.push((
        Box2 {
            x0: nx - 30.0 * s,
            x1: nx + 30.0 * s,
            y0: y0 - 20.0 * s,
            y1: y0 - 3.0 * s,
        },
        "지금".to_owned(),
        false,
        DT_CENTER,
        t.text2,
    ));
    let ahead = series
        .forecast
        .as_ref()
        .and_then(|fc| Ahead::of(&series.points, fc, now));
    let ahead_colour = ahead.map(|a| {
        if a.runs_out {
            t.level(Level::Danger)
        } else {
            t.level(level_of(a.to.1))
        }
    });
    if let (Some(a), Some(colour)) = (ahead, ahead_colour) {
        let ((ta, va), (tb, vb)) = a.clipped(frame.t1);
        let (pa, pb) = ((xt(ta), yv(va)), (xt(tb), yv(vb)));
        c.dashed(pa, pb, 2.0 * s, (6.0 * s, 4.0 * s), colour);
        c.disc(pa.0, pa.1, 3.5 * s, ink);
        if tb == a.to.0 {
            c.disc(pb.0, pb.1, 3.5 * s, colour);
        }
        // where it ends, beside its end (inside the chart)
        let text = if a.runs_out {
            format!("{} 바닥", time::local_short(a.to.0 / 1000, now))
        } else {
            format!("초기화 {:.0}%", a.to.1)
        };
        let (tw, th) = c.measure(&text, f.bold.0);
        let (bw, bh) = (tw + 12.0 * s, th + 6.0 * s);
        let bx = (pb.0 - bw / 2.0).clamp(nx + 4.0 * s, (b.x1 - bw).max(nx + 4.0 * s));
        let by = if pb.1 - bh - 8.0 * s >= y0 {
            pb.1 - bh - 8.0 * s
        } else {
            pb.1 + 8.0 * s
        };
        let pill = Box2 {
            x0: bx,
            y0: by,
            x1: bx + bw,
            y1: by + bh,
        };
        c.round(pill, bh / 2.0, t.card, 1.0);
        c.round(pill, bh / 2.0, colour, 0.16);
        labels.push((pill, text, true, DT_CENTER, colour));
    }
    // the pointer: a line across, the value it reads, and when
    if let Some((px, py)) = pointer.filter(|(x, y)| *x >= x0 && *x <= b.x1 && *y >= y0 && *y <= b.y1) {
        let tm = frame.t_at(px, x0, w);
        if let Some((v, guess)) = chart::read_at(&corners, ahead.as_ref(), tm, now) {
            let x = snap(px);
            c.line((x, y0), (x, b.y1), hair, t.text3, 0.9);
            let dot = if guess { ahead_colour.unwrap_or(ink) } else { ink };
            c.disc(px, yv(v), 4.0 * s, t.card);
            c.disc(px, yv(v), 3.0 * s, dot);
            let when = time::local_short(tm / 1000, now);
            let text = if guess {
                format!("예상 {when} · {v:.0}%")
            } else {
                format!("{when} · {v:.0}%")
            };
            let (tw, th) = c.measure(&text, f.bold.0);
            let (bw, bh) = (tw + 16.0 * s, th + 10.0 * s);
            // beside the pointer, on the side with room
            let bx = if px + 12.0 * s + bw <= b.x1 {
                px + 12.0 * s
            } else {
                px - 12.0 * s - bw
            };
            let by = (py - bh - 10.0 * s).clamp(y0, b.y1 - bh);
            let tip = Box2 {
                x0: bx,
                y0: by,
                x1: bx + bw,
                y1: by + bh,
            };
            c.round(tip, 6.0 * s, t.card, 1.0);
            c.outline(tip, 6.0 * s, hair, t.border, None);
            labels.push((tip, text, true, DT_CENTER, t.text));
        }
    }
    for (r, text, bold, align, colour) in labels {
        let font = if bold { f.bold.0 } else { f.small.0 };
        c.text(r, &text, font, colour, LINE | align);
    }
}

fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    (
        (lp & 0xFFFF) as u16 as i16 as i32,
        ((lp >> 16) & 0xFFFF) as u16 as i16 as i32,
    )
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            // SAFETY: PAINTSTRUCT is plain data; Begin/EndPaint pair on our own window.
            unsafe {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                with(|s| {
                    if let Some(c) = s.draw() {
                        BitBlt(hdc, 0, 0, c.w, c.h, c.dc, 0, 0, SRCCOPY);
                    }
                });
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_SIZE => {
            let (w, h) = lparam_xy(lp);
            let ask = with(|s| {
                s.size = (w.max(0), h.max(0));
                let was = s.minimized;
                s.minimized = wp as u32 == SIZE_MINIMIZED;
                // shown again after a refresh came due: bring it up to date now
                was && !s.minimized && std::mem::take(&mut s.behind)
            });
            if ask == Some(true) {
                with(|s| {
                    let _ = s.ask.send(());
                });
            }
            invalidate(hwnd);
            0
        }
        WM_GETMINMAXINFO => {
            // SAFETY: lParam points to the MINMAXINFO Windows fills; a query on our own window.
            unsafe {
                let dpi = GetDpiForWindow(hwnd).max(96);
                let scale = f64::from(dpi) / 96.0;
                let mut rc = RECT {
                    left: 0,
                    top: 0,
                    right: px(MIN_W, scale),
                    bottom: px(MIN_H, scale),
                };
                AdjustWindowRectExForDpi(&mut rc, WS_OVERLAPPEDWINDOW, 0, 0, dpi);
                let mm = lp as *mut MINMAXINFO;
                (*mm).ptMinTrackSize = POINT {
                    x: rc.right - rc.left,
                    y: rc.bottom - rc.top,
                };
            }
            0
        }
        // dragged onto a monitor with another scale: the size Windows suggests, drawn at that scale
        WM_DPICHANGED => {
            // SAFETY: for this message lParam points to the suggested window rectangle.
            let r = unsafe { *(lp as *const RECT) };
            let dpi = ((wp & 0xFFFF) as u32).clamp(48, 480);
            with(|s| {
                s.scale = f64::from(dpi) / 96.0;
                s.fonts = None;
            });
            // SAFETY: our own window; WM_SIZE comes back with the state free.
            unsafe {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            invalidate(hwnd);
            0
        }
        WM_TIMER if wp == REFRESH_TIMER => {
            with(|s| {
                if s.minimized {
                    s.behind = true;
                } else {
                    let _ = s.ask.send(());
                }
            });
            0
        }
        WM_APP_DATA => {
            let fresh = with(|s| match s.news.try_iter().last() {
                Some(d) => {
                    s.data = Some(d);
                    true
                }
                None => false,
            });
            if fresh == Some(true) {
                invalidate(hwnd);
            }
            0
        }
        // the light/dark setting may have changed
        WM_SETTINGCHANGE => {
            if let Some(ui) = with(|s| s.ui.clone()) {
                set_ui(&ui);
            }
            // SAFETY: the default handling.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_SETCURSOR if (lp & 0xFFFF) as u32 == HTCLIENT && with(|s| s.hover.is_some()).unwrap_or(false) => {
            // SAFETY: a system cursor.
            unsafe { SetCursor(LoadCursorW(null_mut(), IDC_HAND)) };
            1
        }
        WM_MOUSEMOVE => {
            let (x, y) = lparam_xy(lp);
            let r = with(|s| {
                let (lx, ly) = s.to_layout(x, y);
                let hover = s.screen.as_ref().and_then(|sc| sc.layout.hit(lx, ly));
                let over_chart = s.plot().is_some_and(|b| {
                    let (fx, fy) = (f64::from(x), f64::from(y));
                    fx >= b.x0 && fx <= b.x1 && fy >= b.y0 && fy <= b.y1
                });
                let pointer = over_chart.then_some((x, y));
                let changed = hover != s.hover || pointer != s.pointer;
                s.hover = hover;
                s.pointer = pointer;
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
                    invalidate(hwnd);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            let changed = with(|s| {
                s.tracking = false;
                s.pressed = None;
                s.hover.take().is_some() | s.pointer.take().is_some()
            });
            if changed == Some(true) {
                invalidate(hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = lparam_xy(lp);
            with(|s| {
                let (lx, ly) = s.to_layout(x, y);
                s.pressed = s.screen.as_ref().and_then(|sc| sc.layout.hit(lx, ly));
            });
            0
        }
        // a click is a press and a release on the same target
        WM_LBUTTONUP => {
            let (x, y) = lparam_xy(lp);
            let changed = with(|s| {
                let (lx, ly) = s.to_layout(x, y);
                let here = s.screen.as_ref().and_then(|sc| sc.layout.hit(lx, ly));
                match (s.pressed.take(), here) {
                    (Some(a), Some(b)) if a == b => {
                        let entries = s.data.as_ref().map_or(&[][..], |d| &d.entries[..]);
                        s.pick.apply(b, entries)
                    }
                    _ => false,
                }
            });
            if changed == Some(true) {
                invalidate(hwnd);
            }
            0
        }
        // the wheel scrolls the account list when it is longer than the window
        WM_MOUSEWHEEL => {
            let delta = i32::from(((wp >> 16) & 0xFFFF) as u16 as i16);
            let changed = with(|s| {
                // touchpads send small steps: they add up to whole rows
                s.wheel += delta;
                let notches = s.wheel / 120;
                s.wheel %= 120;
                let (n, rows) = (
                    s.data.as_ref().map_or(0, |d| d.entries.len()),
                    s.screen.as_ref().map_or(0, |sc| sc.rows),
                );
                let most = n.saturating_sub(rows);
                let shown = s.first.min(most);
                let next = (shown as i32 - notches).clamp(0, most as i32) as usize;
                let changed = next != shown;
                s.first = next;
                if changed {
                    // another row is under the pointer now; the next move finds it
                    s.hover = None;
                }
                changed
            });
            if changed == Some(true) {
                invalidate(hwnd);
            }
            0
        }
        WM_KEYDOWN if wp == usize::from(VK_ESCAPE) => {
            // SAFETY: our own window; its WM_NCDESTROY drops the state.
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_CLOSE => {
            // SAFETY: as above.
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_NCDESTROY => {
            // SAFETY: the timer of our own window.
            unsafe { KillTimer(hwnd, REFRESH_TIMER) };
            // everything goes: readings, bitmap, fonts, icons; the worker ends when its channels close
            let gone = STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.take()));
            drop(gone);
            // SAFETY: the default handling.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        // SAFETY: the default handling for everything else.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

#[cfg(test)]
mod tests {
    use headroom::analysis_layout::Series;
    use headroom::chart::Point;
    use headroom::model::Vendor;
    use headroom::predict::{Confidence, Forecast, Outlook};

    use super::*;

    const HOUR: i64 = 3_600_000;

    fn entries(now: i64) -> Vec<Entry> {
        // a working day: rises in bursts, resets, rises again
        let mut pts = Vec::new();
        let first_reset = (now - 2 * HOUR) / 1000;
        let next_reset = (now + 3 * HOUR) / 1000;
        for i in 0..48 {
            let t = now - 8 * HOUR + i * 10 * 60_000;
            let (used, reset) = if t < first_reset * 1000 {
                ((i as f64 * 3.1).min(88.0), first_reset)
            } else {
                (4.0 + ((t - first_reset * 1000) / 600_000) as f64 * 4.0, next_reset)
            };
            pts.push(Point {
                t,
                used,
                resets_at: Some(reset),
            });
        }
        let series = |window: &str, points: Vec<Point>, forecast| Series {
            window: window.into(),
            points,
            forecast,
        };
        vec![
            Entry {
                vendor: Vendor::Claude,
                id: "id:a".into(),
                group: None,
                title: "Claude · 개인".into(),
                active: true,
                series: vec![
                    series(
                        "five_hour",
                        pts.clone(),
                        Some(Forecast {
                            outlook: Outlook::RunsOut { at_ms: now + 2 * HOUR },
                            confidence: Confidence::Medium,
                            rate_per_hour: Some(14.2),
                            bins: 10,
                            span_min: 58.0,
                        }),
                    ),
                    series(
                        "weekly",
                        pts.iter()
                            .map(|p| Point {
                                used: p.used / 3.0,
                                ..*p
                            })
                            .collect(),
                        None,
                    ),
                ],
            },
            Entry {
                vendor: Vendor::Codex,
                id: "codex".into(),
                group: None,
                title: "GPT".into(),
                active: true,
                series: vec![series("five_hour", pts[..10].to_vec(), None)],
            },
        ]
    }

    /// Draws the window off screen in every style and mode, with the pointer over the chart. With
    /// HEADROOM_PREVIEW=<folder> it also writes the pictures there.
    #[test]
    fn draws_the_window_off_screen() {
        let now = time::now_ms();
        for style in [
            PanelStyle::Slate,
            PanelStyle::Rings,
            PanelStyle::Dots,
            PanelStyle::Terminal,
        ] {
            for (mode, dark, scale) in [("dark", true, 1.0), ("light", false, 1.5)] {
                let (ask, _asks) = mpsc::channel();
                let (_tx, news) = mpsc::channel();
                let (w, h) = (px(OPEN_W, scale), px(OPEN_H, scale));
                let mut st = State {
                    hwnd: null_mut(),
                    ui: UiConfig {
                        style,
                        ..UiConfig::default()
                    },
                    dark,
                    scale,
                    size: (w, h),
                    data: Some(Data { entries: entries(now) }),
                    pick: Pick::default(),
                    first: 0,
                    wheel: 0,
                    screen: None,
                    pointer: Some((w * 2 / 3, h * 3 / 4)),
                    hover: Some(Hit::Span(Span::Week)),
                    pressed: None,
                    tracking: false,
                    minimized: false,
                    behind: false,
                    ask,
                    news,
                    canvas: None,
                    fonts: None,
                    icons: [null_mut(); 2],
                };
                let name = format!("analysis-{style:?}-{mode}").to_lowercase();
                let c = st.draw().expect("a bitmap");
                assert_eq!((c.w, c.h), (w, h), "{name}");
                let plot = st.plot().expect("a chart");
                assert!(plot.w() > 300.0 && plot.h() > 150.0, "{name}");
                let c = st.canvas.as_mut().unwrap();
                let p = c.pixels().to_vec();
                if let Ok(dir) = std::env::var("HEADROOM_PREVIEW") {
                    panel::tests::write_ppm(
                        &std::path::Path::new(&dir).join(format!("{name}.ppm")),
                        w,
                        h,
                        &p,
                        [0, 0, 0],
                    );
                }
            }
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_nonpaged: usize,
        quota_nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
        fn GetCurrentProcess() -> isize;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetGuiResources(process: isize, flags: u32) -> u32;
    }

    /// Committed private bytes and GDI objects of this process.
    fn usage() -> (usize, u32) {
        let mut c = Counters {
            cb: size_of::<Counters>() as u32,
            ..Counters::default()
        };
        // SAFETY: queries about this process with a buffer of the size given.
        unsafe {
            K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb);
            (c.pagefile, GetGuiResources(GetCurrentProcess(), 0))
        }
    }

    /// Pumps this thread's messages for up to `ms`, until `done`.
    fn pump(ms: u64, done: impl Fn() -> bool) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
        };
        let start = std::time::Instant::now();
        while start.elapsed().as_millis() < u128::from(ms) {
            // SAFETY: the standard message pump on this thread.
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if done() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        done()
    }

    /// Opens and closes the window on the real history: how long the first read takes, what it costs while open,
    /// and that closing gives it all back. Opens a real window, so it runs only on a hidden desktop:
    /// `runhidden.ps1 -Exe <test exe> -Args1 "--ignored open_and_close --nocapture --test-threads 1"`.
    #[test]
    #[ignore]
    fn open_and_close_gives_everything_back() {
        // SAFETY: as in the tray: real pixels.
        unsafe {
            windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            )
        };
        let ui = UiConfig::default();
        let loaded = || with(|s| s.data.is_some() && s.screen.is_some()).unwrap_or(false);
        // the first opens load the class, fonts and code pages once
        for _ in 0..2 {
            show(&ui, false);
            assert!(pump(10_000, loaded), "no data within 10 s");
            close();
            pump(300, || false);
        }
        let (mem0, gdi0) = usage();
        let mut peak = 0;
        for round in 0..5 {
            let t = std::time::Instant::now();
            show(&ui, false);
            assert!(pump(10_000, loaded), "round {round}: no data");
            let took = t.elapsed();
            let (m, g) = usage();
            peak = peak.max(m);
            let entries = with(|s| s.data.as_ref().map_or(0, |d| d.entries.len())).unwrap_or(0);
            println!(
                "round {round}: open→drawn {:.0} ms, {entries} accounts, +{:.1} MB, gdi +{}",
                took.as_secs_f64() * 1000.0,
                (m as f64 - mem0 as f64) / 1_048_576.0,
                i64::from(g) - i64::from(gdi0)
            );
            close();
            pump(300, || false);
            let (m, g) = usage();
            println!(
                "  closed: {:+.2} MB, gdi {}",
                (m as f64 - mem0 as f64) / 1_048_576.0,
                i64::from(g) - i64::from(gdi0)
            );
        }
        let (mem1, gdi1) = usage();
        println!(
            "baseline {:.1} MB, peak +{:.1} MB, after 5 closes {:+.2} MB, gdi {gdi0} → {gdi1}",
            mem0 as f64 / 1_048_576.0,
            (peak as f64 - mem0 as f64) / 1_048_576.0,
            (mem1 as f64 - mem0 as f64) / 1_048_576.0
        );
        assert_eq!(gdi1, gdi0, "GDI objects left behind");
        assert!(mem1 <= mem0 + 512 * 1024, "memory not given back");
    }

    #[test]
    fn the_icon_is_made_and_freed() {
        let i = app_icon(32, 1.0);
        assert!(!i.is_null());
        // SAFETY: our own icon.
        unsafe { DestroyIcon(i) };
    }
}
