//! The analysis window: a card per account (its windows now, what is left, where it is headed) and one chart with
//! every account's lines in its own colour (5-hour solid, longer windows dashed), the forecasts ahead of now, and the
//! value under the pointer; drag across the chart to zoom, the wheel zooms too, the range bar below moves through the
//! kept days, a double click goes back. A normal window (title bar, taskbar button, resizable) made when opened and
//! destroyed when closed: its readings, bitmap and worker go with it. History is read on a worker thread, never on the
//! tray thread; while open it is brought up to date once a minute, not while minimized.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};

use headroom::analysis_layout::{self, Entry, Input, MIN_H, MIN_W, OPEN_H, OPEN_W, Screen, Shown, window_name};
use headroom::chart::{self, Ahead, Brush, Cache, Edge, Frame, Grab, Span, View};
use headroom::config::{self, Config};
use headroom::model::FIVE_HOUR;
use headroom::panel_layout::{Hit, Rect};
use headroom::predict::Confidence;
use headroom::store::Store;
use headroom::ui_config::{PanelStyle, UiConfig};
use headroom::{game_guard, paths, report, time};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, DT_CENTER, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, EndPaint, GdiFlush,
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, PAINTSTRUCT, SRCCOPY,
    ScreenToClient,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateIcon, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, GetClientRect, GetCursorPos,
    HICON, HTCLIENT, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_SIZEWE, IsIconic, KillTimer,
    LoadCursorW, MINMAXINFO, PostMessageW, RegisterClassExW, SIZE_MINIMIZED, SW_RESTORE, SW_SHOWNOACTIVATE,
    SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowPos,
    ShowWindow, WM_APP, WM_CAPTURECHANGED, WM_CLOSE, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR,
    WM_SETICON, WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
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
    /// Which lines, which windows, what time.
    shown: Shown,
    /// The span a double click goes back to: the last one chosen.
    preset: Span,
    /// The first card in the strip.
    card_first: usize,
    /// Wheel movement not yet a whole notch.
    wheel: i32,
    drag: Option<Drag>,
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
                // double clicks come as such: one on the chart goes back to the span
                style: CS_DBLCLKS,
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
            shown: Shown::default(),
            preset: Span::Day,
            card_first: 0,
            wheel: 0,
            drag: None,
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

/// A press being dragged.
#[derive(Clone, Copy, Debug)]
enum Drag {
    /// Across the chart, choosing a stretch to zoom to: where it started and where the pointer is (client x).
    Zoom { x0: f64, x1: f64 },
    /// On the range bar: what it took hold of, where, and the view then.
    Brush { grab: Grab, x0: f64, frame: Frame },
}

/// The range bar's handle is never narrower than this (layout pixels).
const HANDLE_MIN: f64 = 10.0;
/// MK_CONTROL / MK_SHIFT in a mouse message's wParam.
const MK_CONTROL: usize = 0x0008;
const MK_SHIFT: usize = 0x0004;

/// A point in client pixels.
type Px = (f64, f64);

/// One line drawn, for the pointer to find.
struct Drawn {
    entry: usize,
    series: usize,
    /// Pixel corners per window line, left to right.
    lines: Vec<Vec<(f64, f64)>>,
    /// How each corner of each line was reached.
    kinds: Vec<Vec<Edge>>,
    /// The forecast ahead of now and its pixel ends (the far one cut at the chart's edge).
    ahead: Option<(Ahead, Px, Px)>,
}

impl State {
    /// Client pixels → layout pixels.
    fn to_layout(&self, x: i32, y: i32) -> (i32, i32) {
        (
            (f64::from(x) / self.scale).floor() as i32,
            (f64::from(y) / self.scale).floor() as i32,
        )
    }

    fn entries(&self) -> &[Entry] {
        self.data.as_ref().map_or(&[][..], |d| &d.entries[..])
    }

    /// The chart's box in client pixels, when a chart is shown.
    fn plot(&self) -> Option<Box2> {
        self.screen.as_ref()?.plot.map(|p| Box2::of(&p, self.scale, 0))
    }

    /// The range bar's box in client pixels.
    fn brush_box(&self) -> Option<Box2> {
        self.screen.as_ref()?.brush.map(|p| Box2::of(&p, self.scale, 0))
    }

    fn brush(&self, now: i64) -> Option<Brush> {
        self.brush_box().map(|b| Brush::new(b.x0, b.w(), now))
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
        let screen = analysis_layout::layout(
            (f64::from(w) / s).floor() as i32,
            (f64::from(h) / s).floor() as i32,
            &Input {
                entries,
                shown: &self.shown,
                loading: self.data.is_none(),
                now,
                card_first: self.card_first,
            },
        );
        self.card_first = screen.card_first;
        let c = self.canvas.as_mut()?;
        c.fill(t.shell, 255);
        panel::paint(c, &screen.layout.items, s, 0, &t, self.hover);
        // SAFETY: GDI finishes the text before the chart's pixels are written.
        unsafe { GdiFlush() };
        if let (Some(plot), Some(brush), Some(f)) = (screen.plot, screen.brush, self.fonts.as_ref()) {
            let pointer = self.pointer.map(|(x, y)| (f64::from(x) + 0.5, f64::from(y) + 0.5));
            let band = match self.drag {
                Some(Drag::Zoom { x0, x1 }) => Some((x0.min(x1), x0.max(x1))),
                _ => None,
            };
            let chart = Chart {
                t: &t,
                f,
                s,
                entries,
                shown: &self.shown,
                now,
            };
            chart.draw(c, Box2::of(&plot, s, 0), pointer.filter(|_| self.drag.is_none()), band);
            chart.brush(c, Box2::of(&brush, s, 0));
        }
        self.screen = Some(screen);
        self.canvas.as_ref()
    }
}

/// What one paint of the chart needs.
struct Chart<'a> {
    t: &'a Theme,
    f: &'a ChartFonts,
    s: f64,
    entries: &'a [Entry],
    shown: &'a Shown,
    now: i64,
}

impl Chart<'_> {
    /// The chart in `b` (client pixels): grid and labels, every shown line in its account's colour (5-hour solid,
    /// longer windows dashed; unseen stretches and other lines while one is pointed at faded), ended windows marked
    /// hollow, the forecasts ahead of now, "현재", a zoom band while dragging, and what the pointer is on.
    fn draw(&self, c: &mut Canvas, b: Box2, pointer: Option<(f64, f64)>, band: Option<(f64, f64)>) {
        let (t, f, s, now) = (self.t, self.f, self.s, self.now);
        let frame = self.shown.view.frame(now);
        let off = chart::local_offset_ms(now);
        let (x0, y0, w, h) = (b.x0, b.y0, b.w(), b.h());
        let xt = |tm: i64| frame.x(tm, x0, w);
        let yv = |v: f64| chart::y(v, y0, h);
        let hair = s.max(1.0).round();
        let snap = |v: f64| v.floor() + 0.5 * hair;
        let bg = t.card;
        let mut labels: Vec<(Box2, String, bool, u32, draw::Rgb)> = Vec::new();
        let nx = xt(now);
        // ahead of now: a faint band
        if nx < b.x1 {
            c.round(Box2 { x0: nx.max(x0), ..b }, 0.0, t.tint, 0.03);
        }
        for v in (0..=100).step_by(20) {
            let y = snap(yv(f64::from(v)));
            c.line((x0, y), (b.x1, y), hair, t.rule, 1.0);
            let r = Box2 {
                x0: x0 - 40.0 * s,
                x1: x0 - 8.0 * s,
                y0: y - 8.0 * s,
                y1: y + 8.0 * s,
            };
            labels.push((r, v.to_string(), false, DT_RIGHT, t.text3));
        }
        for tick in chart::ticks(&frame, w, 64.0 * s, off) {
            let x = snap(xt(tick.t));
            c.line((x, y0), (x, b.y1), hair, t.rule, 0.55);
            let under = |dy0: f64, dy1: f64| Box2 {
                x0: x - 44.0 * s,
                x1: x + 44.0 * s,
                y0: b.y1 + dy0 * s,
                y1: b.y1 + dy1 * s,
            };
            labels.push((under(5.0, 20.0), tick.label, false, DT_CENTER, t.text3));
            if let Some(day) = tick.day {
                labels.push((under(19.0, 34.0), day, false, DT_CENTER, t.text3));
            }
        }
        // every shown line, in pixels
        let cols = w.ceil().max(1.0) as usize;
        let mut drawn: Vec<Drawn> = Vec::new();
        let mut ends: Vec<(f64, f64, usize)> = Vec::new();
        for (ei, e) in self.entries.iter().enumerate() {
            for (si, se) in e.series.iter().enumerate() {
                if !self.shown.draws(e, se) {
                    continue;
                }
                let mut lines = Vec::new();
                let mut kinds = Vec::new();
                for seg in chart::segments(&se.points, &se.window, now) {
                    let thin = chart::thin(&seg.pts, frame.t0, frame.t1, cols);
                    if thin.is_empty() {
                        continue;
                    }
                    if seg.ended
                        && let Some(&(tm, v, _)) = seg.pts.last()
                        && tm >= frame.t0
                        && tm <= frame.t1
                    {
                        ends.push((xt(tm), yv(v), drawn.len()));
                    }
                    lines.push(thin.iter().map(|(tm, v, _)| (xt(*tm), yv(*v))).collect::<Vec<_>>());
                    kinds.push(thin.iter().map(|p| p.2).collect::<Vec<_>>());
                }
                let ahead = se
                    .forecast
                    .as_ref()
                    .and_then(|fc| Ahead::of(&se.points, fc, now))
                    .and_then(|a| {
                        let (p, q) = a.clipped(frame.t1)?;
                        Some((a, (xt(p.0), yv(p.1)), (xt(q.0), yv(q.1))))
                    });
                drawn.push(Drawn {
                    entry: ei,
                    series: si,
                    lines,
                    kinds,
                    ahead,
                });
            }
        }
        // a piece of line cut to the chart's width (thinning keeps one corner beyond each edge)
        let xr = b.x1;
        let clip = |p: (f64, f64), q: (f64, f64)| {
            if (p.0 < x0 && q.0 < x0) || (p.0 > xr && q.0 > xr) {
                return None;
            }
            let at = |x: f64| {
                if (q.0 - p.0).abs() > f64::EPSILON {
                    (x, p.1 + (q.1 - p.1) * (x - p.0) / (q.0 - p.0))
                } else {
                    (x, p.1)
                }
            };
            let fit = |r: (f64, f64)| match r.0 {
                x if x < x0 => at(x0),
                x if x > xr => at(xr),
                _ => r,
            };
            Some((fit(p), fit(q)))
        };
        // what the pointer is on: the nearest line, or a forecast
        let mut all: Vec<Vec<(f64, f64)>> = Vec::new();
        let mut owner: Vec<(usize, bool)> = Vec::new();
        for (di, d) in drawn.iter().enumerate() {
            for l in &d.lines {
                all.push(l.clone());
                owner.push((di, false));
            }
            if let Some((_, p, q)) = d.ahead
                && let Some((p, q)) = clip(p, q)
            {
                all.push(vec![p, q]);
                owner.push((di, true));
            }
        }
        let inside = |(px, py): (f64, f64)| px >= x0 && px <= b.x1 && py >= y0 - 6.0 * s && py <= b.y1 + 6.0 * s;
        let hit = pointer
            .filter(|p| inside(*p))
            .and_then(|(px, py)| chart::nearest(&all, px, py, 14.0 * s).map(|(i, y)| (owner[i], px, y)));
        let focus = hit.map(|((di, _), _, _)| di);
        let faded = |di: usize| focus.is_some_and(|f| f != di);
        for (di, d) in drawn.iter().enumerate() {
            let e = &self.entries[d.entry];
            let se = &e.series[d.series];
            let full = t.series(e.colour);
            let colour = if faded(di) { draw::mix(full, bg, 0.72) } else { full };
            let dim = draw::mix(colour, bg, 0.6);
            let dashed = se.window != FIVE_HOUR;
            let width = if dashed { 1.7 } else { 2.0 } * s;
            for (line, kind) in d.lines.iter().zip(&d.kinds) {
                let mut phase = 0.0;
                for k in 1..line.len() {
                    let Some((p, q)) = clip(line[k - 1], line[k]) else {
                        continue;
                    };
                    let col = if kind[k] == Edge::Unseen { dim } else { colour };
                    if dashed {
                        c.dash(p, q, width, (6.0 * s, 4.0 * s), col, &mut phase);
                    } else {
                        c.line(p, q, width, col, 1.0);
                    }
                }
            }
            if let Some((a, p, q)) = d.ahead
                && let Some((p, q)) = clip(p, q)
            {
                let mut phase = 0.0;
                c.dash(
                    p,
                    q,
                    1.6 * s,
                    (4.0 * s, 4.0 * s),
                    draw::mix(colour, bg, 0.15),
                    &mut phase,
                );
                if a.to.0 <= frame.t1 && a.to.0 >= frame.t0 {
                    c.disc(q.0, q.1, 4.0 * s, colour);
                    c.disc(q.0, q.1, 2.2 * s, bg);
                }
            }
        }
        for (x, y, di) in ends {
            let e = &self.entries[drawn[di].entry];
            let full = t.series(e.colour);
            let colour = if faded(di) { draw::mix(full, bg, 0.72) } else { full };
            c.disc(x, y, 3.6 * s, colour);
            c.disc(x, y, 2.0 * s, bg);
        }
        // now
        if nx >= x0 && nx <= b.x1 {
            let mut phase = 0.0;
            c.dash(
                (snap(nx), y0 - 4.0 * s),
                (snap(nx), b.y1),
                hair,
                (2.0 * s, 3.0 * s),
                t.text3,
                &mut phase,
            );
            labels.push((
                Box2 {
                    x0: nx - 30.0 * s,
                    x1: nx + 30.0 * s,
                    y0: y0 - 22.0 * s,
                    y1: y0 - 5.0 * s,
                },
                "현재".to_owned(),
                false,
                DT_CENTER,
                t.text2,
            ));
        }
        if let Some((a, z)) = band {
            let r = Box2 {
                x0: a.max(x0),
                x1: z.min(b.x1),
                ..b
            };
            c.round(r, 0.0, t.accent, 0.14);
        }
        if let Some(((di, on_ahead), px, py)) = hit {
            let d = &drawn[di];
            let e = &self.entries[d.entry];
            let se = &e.series[d.series];
            let colour = t.series(e.colour);
            let x = snap(px);
            c.line((x, y0), (x, b.y1), hair, t.text3, 0.8);
            let tm = frame.t_at(px, x0, w);
            let v = (1.0 - (py - y0) / h) * 100.0;
            let what = format!("{} / {}", e.title, window_name(&se.window));
            let text = match d.ahead {
                Some((a, _, q)) if on_ahead && a.to.0 <= frame.t1 && (px - q.0).abs() <= 10.0 * s => {
                    let sure = match a.confidence {
                        Confidence::High => " · 신뢰 높음",
                        Confidence::Medium => " · 신뢰 보통",
                        Confidence::Low => " · 신뢰 낮음",
                        Confidence::None => "",
                    };
                    if a.runs_out {
                        format!("{what} · 100% 소진 예상 {}{sure}", chart::when(a.to.0, off))
                    } else {
                        format!(
                            "{what} · 초기화 때 {:.0}% 예상 {}{sure}",
                            a.to.1,
                            chart::when(a.to.0, off)
                        )
                    }
                }
                _ if on_ahead => format!("{} · {what} · 예상 {v:.0}%", chart::when(tm, off)),
                _ => {
                    // on a reading (the closest within 8 pixels) the value is exact; between readings it is the line's
                    let reach = (8.0 * s / w * (frame.t1 - frame.t0) as f64) as i64;
                    let (lo, hi) = (
                        se.points.partition_point(|p| p.t < tm - reach),
                        se.points.partition_point(|p| p.t <= tm + reach),
                    );
                    let dist = |p: &chart::Point| (xt(p.t) - px).hypot(yv(p.used) - py);
                    let on = se.points[lo..hi.max(lo)]
                        .iter()
                        .min_by(|a, b| dist(a).total_cmp(&dist(b)))
                        .filter(|p| dist(p) <= 8.0 * s);
                    match on {
                        Some(p) => format!("{} · {what} · {:.1}%", chart::when(p.t, off), p.used),
                        None => format!("{} · {what} · ≈{v:.0}%", chart::when(tm, off)),
                    }
                }
            };
            c.disc(px, py, 4.5 * s, bg);
            c.disc(px, py, 3.2 * s, colour);
            let (tw, th) = c.measure(&text, f.bold.0);
            let (bw, bh) = (tw + 18.0 * s, th + 10.0 * s);
            let bx = if px + 14.0 * s + bw <= b.x1 {
                px + 14.0 * s
            } else {
                (px - 14.0 * s - bw).max(b.x0)
            };
            let by = (py - bh - 12.0 * s).clamp(y0, (b.y1 - bh).max(y0));
            let tip = Box2 {
                x0: bx,
                y0: by,
                x1: bx + bw,
                y1: by + bh,
            };
            c.round(tip, 6.0 * s, t.card, 1.0);
            c.outline(tip, 6.0 * s, hair, t.border, None);
            c.round(
                Box2 {
                    x0: tip.x0 + 6.0 * s,
                    x1: tip.x0 + 9.0 * s,
                    y0: tip.y0 + 6.0 * s,
                    y1: tip.y1 - 6.0 * s,
                },
                1.5 * s,
                colour,
                1.0,
            );
            labels.push((
                Box2 {
                    x0: tip.x0 + 6.0 * s,
                    ..tip
                },
                text,
                true,
                DT_CENTER,
                t.text,
            ));
        }
        for (r, text, bold, align, colour) in labels {
            let font = if bold { f.bold.0 } else { f.small.0 };
            c.text(r, &text, font, colour, LINE | align);
        }
    }

    /// The range bar: the kept days and the week ahead, "now" on it, and the view as a handle.
    fn brush(&self, c: &mut Canvas, b: Box2) {
        let (t, s, now) = (self.t, self.s, self.now);
        let br = Brush::new(b.x0, b.w(), now);
        let filled = matches!(t.style, PanelStyle::Slate | PanelStyle::Rings);
        let rad = if t.style == PanelStyle::Terminal {
            3.0 * s
        } else {
            b.h() / 2.0
        };
        if filled {
            c.round(b, rad, t.seg, 1.0);
        } else {
            c.outline(b, rad, s.max(1.0), t.border, None);
        }
        let x = br.x(now).floor() + 0.5;
        c.line((x, b.y0 + 3.0 * s), (x, b.y1 - 3.0 * s), s.max(1.0), t.text3, 1.0);
        let frame = self.shown.view.frame(now);
        let (l, r) = br.handle(&frame, HANDLE_MIN * s);
        let handle = Box2 { x0: l, x1: r, ..b };
        c.round(handle, rad, if filled { t.seg_on } else { t.track }, 1.0);
        c.outline(handle, rad, s.max(1.0), t.border, None);
        let mid = ((handle.x0 + handle.x1) / 2.0).floor() + 0.5;
        c.line((mid, b.y0 + 5.0 * s), (mid, b.y1 - 5.0 * s), s.max(1.0), t.text3, 1.0);
    }
}

fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    (
        (lp & 0xFFFF) as u16 as i16 as i32,
        ((lp >> 16) & 0xFFFF) as u16 as i16 as i32,
    )
}

fn inside(b: Option<Box2>, x: i32, y: i32) -> bool {
    let (fx, fy) = (f64::from(x), f64::from(y));
    b.is_some_and(|b| fx >= b.x0 && fx <= b.x1 && fy >= b.y0 && fy <= b.y1)
}

/// A press on the chart or the range bar starts a drag (the window holds the mouse until it ends); elsewhere it
/// remembers what it was on, for the release.
fn press(hwnd: HWND, x: i32, y: i32) {
    let capture = with(|s| {
        let now = time::now_ms();
        let frame = s.shown.view.frame(now);
        if inside(s.plot(), x, y) {
            let fx = f64::from(x);
            s.drag = Some(Drag::Zoom { x0: fx, x1: fx });
            return true;
        }
        if inside(s.brush_box(), x, y)
            && let Some(br) = s.brush(now)
        {
            let fx = f64::from(x);
            let mut grab = br.grab(&frame, fx, 6.0 * s.scale, HANDLE_MIN * s.scale);
            let mut from = frame;
            if grab == Grab::Track {
                // the handle jumps under the pointer, then moves with it
                let mid = from.t0 + (from.t1 - from.t0) / 2;
                s.shown.view = chart::pan(&from, br.t(fx) - mid);
                from = s.shown.view.frame(now);
                grab = Grab::Body;
            }
            s.drag = Some(Drag::Brush {
                grab,
                x0: fx,
                frame: from,
            });
            return true;
        }
        let (lx, ly) = s.to_layout(x, y);
        s.pressed = s.screen.as_ref().and_then(|sc| sc.layout.hit(lx, ly));
        false
    });
    if capture == Some(true) {
        // SAFETY: our own window takes the mouse until the button is released.
        unsafe { SetCapture(hwnd) };
        invalidate(hwnd);
    }
}

/// The pointer moved: a drag follows it; otherwise what is under it is lit and the chart shows its value.
fn moved(hwnd: HWND, x: i32, y: i32) {
    let r = with(|s| {
        let now = time::now_ms();
        if let Some(drag) = s.drag {
            let fx = f64::from(x);
            match drag {
                Drag::Zoom { x0, .. } => {
                    let b = s.plot();
                    let x1 = b.map_or(fx, |b| fx.clamp(b.x0, b.x1));
                    s.drag = Some(Drag::Zoom { x0, x1 });
                }
                Drag::Brush { grab, x0, frame } => {
                    if let Some(br) = s.brush(now) {
                        let dt = br.t(fx) - br.t(x0);
                        s.shown.view = match grab {
                            Grab::Left => chart::fixed(
                                (frame.t0 + dt)
                                    .clamp(br.d0.min(frame.t1 - chart::MIN_VIEW_MS), frame.t1 - chart::MIN_VIEW_MS),
                                frame.t1,
                                now,
                            ),
                            Grab::Right => chart::fixed(
                                frame.t0,
                                (frame.t1 + dt)
                                    .clamp(frame.t0 + chart::MIN_VIEW_MS, br.d1.max(frame.t0 + chart::MIN_VIEW_MS)),
                                now,
                            ),
                            Grab::Body | Grab::Track => chart::pan(&frame, dt),
                        };
                    }
                }
            }
            return (true, false);
        }
        let (lx, ly) = s.to_layout(x, y);
        let hover = s.screen.as_ref().and_then(|sc| sc.layout.hit(lx, ly));
        let pointer = inside(s.plot(), x, y).then_some((x, y));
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
}

/// The button came up: a zoom drag zooms to the stretch chosen (a short one is a plain click), a bar drag ends, and a
/// click on a control acts.
fn release(hwnd: HWND, x: i32, y: i32, keys: usize) {
    let (release, changed) = with(|s| {
        let now = time::now_ms();
        if let Some(drag) = s.drag.take() {
            if let Drag::Zoom { x0, x1 } = drag
                && (x1 - x0).abs() >= 12.0 * s.scale
                && let Some(b) = s.plot()
            {
                let frame = s.shown.view.frame(now);
                let (a, z) = (frame.t_at(x0, b.x0, b.w()), frame.t_at(x1, b.x0, b.w()));
                s.shown.view = chart::fixed(a, z, now);
            }
            return (true, true);
        }
        let (lx, ly) = s.to_layout(x, y);
        let here = s.screen.as_ref().and_then(|sc| sc.layout.hit(lx, ly));
        let Some(hit) = s.pressed.take().filter(|p| Some(*p) == here) else {
            return (false, false);
        };
        let n = s.entries().len();
        match hit {
            Hit::Card(i) => {
                let entries = s.data.as_ref().map_or(&[][..], |d| &d.entries[..]);
                s.shown.toggle(entries, i, keys & MK_CONTROL != 0);
            }
            Hit::CardPage(d) => {
                s.card_first = (s.card_first as i64 + i64::from(d)).clamp(0, n.saturating_sub(1) as i64) as usize;
            }
            Hit::Windows(v) => s.shown.windows = v,
            Hit::Span(span) => {
                s.preset = span;
                s.shown.view = View::Span(span);
            }
            _ => return (false, false),
        }
        (false, true)
    })
    .unwrap_or((false, false));
    if release {
        // SAFETY: gives the mouse back; WM_CAPTURECHANGED finds the drag already over.
        unsafe { ReleaseCapture() };
    }
    if changed {
        invalidate(hwnd);
    }
}

/// The wheel: over the chart it zooms around the pointer (with Shift it moves along); over the cards it scrolls them.
fn wheel(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let delta = i32::from(((wp >> 16) & 0xFFFF) as u16 as i16);
    let (sx, sy) = lparam_xy(lp);
    let mut p = POINT { x: sx, y: sy };
    // SAFETY: converts a screen point to our client area.
    unsafe { ScreenToClient(hwnd, &mut p) };
    let changed = with(|s| {
        s.wheel += delta;
        let notches = (s.wheel / 120).clamp(-10, 10);
        s.wheel %= 120;
        if notches == 0 {
            return false;
        }
        let now = time::now_ms();
        let frame = s.shown.view.frame(now);
        if inside(s.plot(), p.x, p.y)
            && let Some(b) = s.plot()
        {
            s.shown.view = if wp & MK_SHIFT != 0 {
                chart::pan(&frame, -(i64::from(notches)) * (frame.t1 - frame.t0) / 7)
            } else {
                let at = frame.t_at(f64::from(p.x), b.x0, b.w());
                chart::zoom(&frame, at, 0.8f64.powi(notches))
            };
            return true;
        }
        let cards = s.screen.as_ref().map(|sc| Box2::of(&sc.cards, s.scale, 0));
        if inside(cards, p.x, p.y) {
            let n = s.entries().len();
            let next = (s.card_first as i64 - i64::from(notches)).clamp(0, n.saturating_sub(1) as i64) as usize;
            let changed = next != s.card_first;
            s.card_first = next;
            return changed;
        }
        false
    });
    if changed == Some(true) {
        invalidate(hwnd);
    }
}

/// A double click on the chart or the range bar goes back to the last span chosen.
fn double(hwnd: HWND, x: i32, y: i32) {
    let reset = with(|s| {
        if inside(s.plot(), x, y) || inside(s.brush_box(), x, y) {
            s.shown.view = View::Span(s.preset);
            s.drag = None;
            true
        } else {
            // a quick second click on a control is a click like the first
            let (lx, ly) = s.to_layout(x, y);
            s.pressed = s.screen.as_ref().and_then(|sc| sc.layout.hit(lx, ly));
            false
        }
    });
    if reset == Some(true) {
        invalidate(hwnd);
    }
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
                    // the cards may have moved: a press or a lit card from before means nothing now
                    s.pressed = None;
                    s.hover = None;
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
        WM_SETCURSOR if (lp & 0xFFFF) as u32 == HTCLIENT => {
            let mut p = POINT { x: 0, y: 0 };
            // SAFETY: plain queries with a valid out-pointer.
            unsafe {
                GetCursorPos(&mut p);
                ScreenToClient(hwnd, &mut p);
            }
            let cursor = with(|s| {
                let now = time::now_ms();
                if let Some(Drag::Brush { grab, .. }) = s.drag {
                    return Some(if matches!(grab, Grab::Left | Grab::Right) {
                        IDC_SIZEWE
                    } else {
                        IDC_HAND
                    });
                }
                if inside(s.brush_box(), p.x, p.y)
                    && let Some(br) = s.brush(now)
                {
                    let g = br.grab(
                        &s.shown.view.frame(now),
                        f64::from(p.x),
                        6.0 * s.scale,
                        HANDLE_MIN * s.scale,
                    );
                    return Some(if matches!(g, Grab::Left | Grab::Right) {
                        IDC_SIZEWE
                    } else {
                        IDC_HAND
                    });
                }
                if inside(s.plot(), p.x, p.y) {
                    return Some(IDC_CROSS);
                }
                s.hover.map(|_| IDC_HAND)
            })
            .flatten();
            match cursor {
                Some(c) => {
                    // SAFETY: a system cursor.
                    unsafe { SetCursor(LoadCursorW(null_mut(), c)) };
                    1
                }
                // SAFETY: the default (arrow) handling.
                None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
            }
        }
        WM_MOUSEMOVE => {
            let (x, y) = lparam_xy(lp);
            moved(hwnd, x, y);
            0
        }
        WM_MOUSELEAVE => {
            let changed = with(|s| {
                s.tracking = false;
                if s.drag.is_none() {
                    s.pressed = None;
                }
                s.hover.take().is_some() | s.pointer.take().is_some()
            });
            if changed == Some(true) {
                invalidate(hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = lparam_xy(lp);
            press(hwnd, x, y);
            0
        }
        WM_LBUTTONDBLCLK => {
            let (x, y) = lparam_xy(lp);
            double(hwnd, x, y);
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = lparam_xy(lp);
            release(hwnd, x, y, wp);
            0
        }
        // the mouse was taken away mid-drag (another window, Alt+Tab): the drag ends where it was
        WM_CAPTURECHANGED => {
            if with(|s| s.drag.take().is_some()) == Some(true) {
                invalidate(hwnd);
            }
            0
        }
        WM_MOUSEWHEEL => {
            wheel(hwnd, wp, lp);
            0
        }
        WM_KEYDOWN if wp == usize::from(VK_ESCAPE) => {
            // a drag is cancelled first; then Esc closes the window
            let dragging = with(|s| s.drag.is_some()) == Some(true);
            // SAFETY: our own window (capture given back, or the window destroyed; WM_NCDESTROY drops the state).
            unsafe {
                if dragging {
                    ReleaseCapture();
                } else {
                    DestroyWindow(hwnd);
                }
            }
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
    use headroom::predict::{Forecast, Outlook};

    use super::*;

    const HOUR: i64 = 3_600_000;
    const MIN: i64 = 60_000;

    /// Readings every 10 minutes of a 5-hour window that keeps being used: three windows over the last 15 hours,
    /// the last one still running.
    fn five_hour(now: i64, pace: f64, quiet: std::ops::Range<i64>) -> Vec<Point> {
        let mut pts = Vec::new();
        for w in 0..3 {
            let reset = now - 10 * HOUR + w * 5 * HOUR + 2 * HOUR;
            let start = reset - 5 * HOUR;
            for k in 1..30 {
                let t = start + k * 10 * MIN;
                if t > now - 5 * MIN || quiet.contains(&((t - now) / HOUR)) {
                    continue;
                }
                pts.push(Point {
                    t,
                    used: (k as f64 * pace).min(97.0),
                    resets_at: Some(reset / 1000),
                });
            }
        }
        pts
    }

    fn entries(now: i64) -> Vec<Entry> {
        let series = |window: &str, points: Vec<Point>, forecast| Series {
            window: window.into(),
            points,
            forecast,
        };
        let weekly: Vec<Point> = (0..60)
            .map(|k| Point {
                t: now - 20 * HOUR + k * 20 * MIN,
                used: 30.0 + k as f64 * 0.4,
                resets_at: Some((now + 3 * 24 * HOUR) / 1000),
            })
            .collect();
        vec![
            Entry {
                vendor: Vendor::Claude,
                id: "id:a".into(),
                group: None,
                title: "Claude · 개인".into(),
                active: true,
                colour: 0,
                series: vec![
                    series(
                        "five_hour",
                        five_hour(now, 3.4, -9..-7),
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
                        weekly.clone(),
                        Some(Forecast {
                            outlook: Outlook::ResetsFirst {
                                projected_at_reset: 71.0,
                            },
                            confidence: Confidence::High,
                            rate_per_hour: Some(0.6),
                            bins: 30,
                            span_min: 1200.0,
                        }),
                    ),
                ],
            },
            Entry {
                vendor: Vendor::Codex,
                id: "codex".into(),
                group: None,
                title: "GPT".into(),
                active: true,
                colour: 2,
                series: vec![
                    series("five_hour", five_hour(now, 1.6, -100..-100), None),
                    series(
                        "weekly",
                        weekly
                            .iter()
                            .map(|p| Point {
                                used: p.used / 2.0,
                                ..*p
                            })
                            .collect(),
                        None,
                    ),
                ],
            },
            Entry {
                vendor: Vendor::Agy,
                id: "id:g".into(),
                group: None,
                title: "Gemini".into(),
                active: true,
                colour: 4,
                series: vec![series("five_hour", five_hour(now, 0.9, -100..-100), None)],
            },
        ]
    }

    fn state(style: PanelStyle, dark: bool, scale: f64, w: i32, h: i32, now: i64) -> State {
        let (ask, _asks) = mpsc::channel();
        let (_tx, news) = mpsc::channel();
        State {
            hwnd: null_mut(),
            ui: UiConfig {
                style,
                ..UiConfig::default()
            },
            dark,
            scale,
            size: (w, h),
            data: Some(Data { entries: entries(now) }),
            shown: Shown::default(),
            preset: Span::Day,
            card_first: 0,
            wheel: 0,
            drag: None,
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
            icons: [null_mut(); 2],
        }
    }

    /// Draws the window off screen in every style and mode, with the pointer on a line. With HEADROOM_PREVIEW=<folder>
    /// it also writes the pictures there.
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
                let (w, h) = (px(OPEN_W, scale), px(OPEN_H, scale));
                let mut st = state(style, dark, scale, w, h, now);
                let name = format!("analysis-{style:?}-{mode}").to_lowercase();
                st.draw().expect("a bitmap");
                let plot = st.plot().expect("a chart");
                assert!(plot.w() > 580.0 && plot.h() > 200.0, "{name}");
                // the pointer on the running Claude 5-hour line, at its last reading
                let f = st.shown.view.frame(now);
                let last = *st.entries()[0].series[0].points.last().unwrap();
                let x = f.x(last.t, plot.x0, plot.w());
                let y = chart::y(last.used, plot.y0, plot.h());
                st.pointer = Some((x as i32, y as i32));
                let c = st.draw().expect("a bitmap");
                assert_eq!((c.w, c.h), (w, h), "{name}");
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
        // the small size, a week, zoomed in, the cards scrolled: still draws
        let mut st = state(PanelStyle::Slate, true, 1.0, MIN_W, MIN_H, now);
        st.shown.view = View::Span(Span::Week);
        st.draw().expect("a bitmap");
        st.shown.view = chart::fixed(now - 2 * HOUR, now - HOUR, now);
        st.card_first = 2;
        st.draw().expect("a bitmap");
        if let Ok(dir) = std::env::var("HEADROOM_PREVIEW") {
            let c = st.canvas.as_mut().unwrap();
            let p = c.pixels().to_vec();
            panel::tests::write_ppm(
                &std::path::Path::new(&dir).join("analysis-small.ppm"),
                MIN_W,
                MIN_H,
                &p,
                [0, 0, 0],
            );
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
