//! The panel: a rounded card beside the tray icon with each tool's 5-hour and weekly use, and the settings. It is
//! drawn into a bitmap and shown as a layered window (Windows 10 has no rounded windows). Pinned (the default) it
//! stays open and on top and can be dragged by its header; unpinned it closes when something else is clicked. A
//! pinned panel steps aside while a full-screen app or a game runs. Everything here runs on the tray thread; the
//! bitmap exists only while drawing (Windows keeps its own copy).

use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use headroom::game_guard;
use headroom::panel_layout::{self, Align, Font as Role, Hit, Ink, Input, Item, Layout, Rect, Surface, Tab};
use headroom::tray_view::{PanelGroup, View};
use headroom::ui_config::{self, BarStyle, ThemeChoice, UiConfig};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, DT_CENTER, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, GdiFlush, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE};
use windows_sys::Win32::UI::Shell::{
    QUERY_USER_NOTIFICATION_STATE, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GWL_STYLE, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowLongW,
    GetWindowRect, HTCAPTION, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IsIconic, IsWindow, IsWindowVisible,
    LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetCursor, SetForegroundWindow, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WA_INACTIVE, WM_ACTIVATE,
    WM_CLOSE, WM_DPICHANGED, WM_EXITSIZEMOVE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NCHITTEST, WM_SETCURSOR, WNDCLASSEXW, WS_CAPTION, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::draw::{self, Box2, Canvas, Font, Theme};

/// Sent after TrackMouseEvent(TME_LEAVE) when the mouse leaves (declared in the Controls headers).
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Room around the card for its shadow, in 96-DPI pixels.
const SHADOW: i32 = 18;
/// A click on the icon this soon after the panel lost focus is the click that closed it (focus moved to the taskbar
/// before the click reached us): it must not open the panel again.
const REOPEN_GUARD: Duration = Duration::from_millis(400);
/// How often a pinned panel looks for a running game (a process list snapshot).
const GAME_CHECK: Duration = Duration::from_secs(5);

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
    tab: Tab,
    ui: UiConfig,
    dark: bool,
    layout: Layout,
    screen: Screen,
    anchor: Rect,
    /// Pixels per layout pixel: the monitor's scale, smaller when the card would not fit on the screen.
    scale: f64,
    /// Window top-left, screen pixels.
    pos: (i32, i32),
    hover: Option<Hit>,
    tracking: bool,
    /// What the left button went down on.
    pressed: Option<Hit>,
    /// The refresh button was clicked; the loop picks it up.
    refresh: bool,
    /// When it last closed because focus moved away.
    closed_at: Option<Instant>,
    /// Being hidden right now (hiding sends WM_ACTIVATE back).
    hiding: bool,
    /// Activated since it was opened.
    active: bool,
    /// The foreground window right after opening, for when Windows refused to activate the panel.
    foreground_at_open: HWND,
    /// Hidden for a full-screen app or a game; shown again when it ends.
    suppressed: bool,
    game: bool,
    game_checked: Option<Instant>,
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

    /// Lays the card out again and shrinks it when it would not fit the work area, so every button stays reachable.
    fn relayout(&mut self) {
        self.layout = panel_layout::layout(&Input {
            groups: &self.groups,
            made_at: &self.made_at,
            reading: self.reading,
            tab: self.tab,
            ui: &self.ui,
        });
        let need = |len: i32| f64::from(len + 2 * SHADOW);
        let (work, s) = (self.screen.work, self.screen.scale);
        let fit = if work.w > 0 && work.h > 0 {
            (f64::from(work.h) / need(self.layout.h)).min(f64::from(work.w) / need(self.layout.w))
        } else {
            s
        };
        self.scale = s.min(fit).max(0.5);
    }

    /// Where the window goes: where the user dragged a pinned panel, else beside the tray icon.
    fn target_pos(&self) -> (i32, i32) {
        let size = self.window_size();
        match self.ui.panel_pos.filter(|_| self.ui.pinned) {
            Some(p) => panel_layout::clamp_into(p, size, self.screen.work, 0),
            None => panel_layout::place(self.anchor, size, self.screen.monitor, self.screen.work, 0),
        }
    }

    /// Client pixels → layout coordinates.
    fn to_layout(&self, x: i32, y: i32) -> (i32, i32) {
        let m = self.margin();
        (
            (f64::from(x - m) / self.scale).floor() as i32,
            (f64::from(y - m) / self.scale).floor() as i32,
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
        let ui = UiConfig::load_from(&ui_config::path());
        let screen = Screen {
            monitor: Rect::default(),
            work: Rect::default(),
            scale: 1.0,
        };
        STATE.with(|s| {
            let mut st = State {
                groups: view.panel.clone(),
                made_at: view.made_at.clone(),
                reading: false,
                tab: Tab::Usage,
                dark: dark_for(ui.theme),
                ui,
                layout: Layout {
                    w: 0,
                    h: 0,
                    items: Vec::new(),
                    hits: Vec::new(),
                    drag: Rect::default(),
                },
                screen,
                anchor: Rect::default(),
                scale: 1.0,
                pos: (0, 0),
                hover: None,
                tracking: false,
                pressed: None,
                refresh: false,
                closed_at: None,
                hiding: false,
                active: false,
                foreground_at_open: null_mut(),
                suppressed: false,
                game: false,
                game_checked: None,
            };
            st.relayout();
            *s.borrow_mut() = Some(st);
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

    /// Opens beside the tray icon at `icon` (screen pixels; the mouse when unknown), or where a pinned panel was
    /// dragged to.
    pub fn open(&self, icon: Option<Rect>) {
        let anchor = icon.filter(|r| r.w > 0 && r.h > 0).unwrap_or_else(cursor_rect);
        let saved = with(|s| s.ui.panel_pos.filter(|_| s.ui.pinned)).flatten();
        // the monitor under the card's middle, not under the shadow's corner
        let (w, h) = with(|s| s.window_size()).unwrap_or((0, 0));
        let Some(screen) = screen_at(saved.map_or(anchor, |p| Rect::new(p.0 + w / 2, p.1 + h / 2, 1, 1))) else {
            return;
        };
        let job = with(|s| {
            s.screen = screen;
            s.dark = dark_for(s.ui.theme);
            s.anchor = anchor;
            s.hover = None;
            s.pressed = None;
            s.active = false;
            s.suppressed = false;
            s.relayout();
            s.pos = s.target_pos();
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
        dismiss(self.hwnd);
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

    /// The settings as they are now (the widget follows them).
    pub fn ui(&self) -> Option<UiConfig> {
        with(|s| s.ui.clone())
    }

    /// Whether the refresh button was clicked since the last call.
    pub fn take_refresh(&self) -> bool {
        with(|s| std::mem::take(&mut s.refresh)).unwrap_or(false)
    }

    /// Once a second: close an unpinned panel Windows refused to activate once something else takes the foreground,
    /// and keep a pinned one out of the way of full-screen apps and games.
    pub fn tick(&self) {
        let open = self.is_open();
        let Some((pinned, active, fg_at_open, suppressed)) =
            with(|s| (s.ui.pinned, s.active, s.foreground_at_open, s.suppressed))
        else {
            return;
        };
        if !pinned {
            // SAFETY: a plain query.
            if open && !active && unsafe { GetForegroundWindow() } != fg_at_open {
                hide(self.hwnd, true);
            }
            return;
        }
        if !open && !suppressed {
            return;
        }
        let busy = fullscreen_app(self.hwnd) || self.game_running();
        if open && busy {
            hide(self.hwnd, false);
            with(|s| s.suppressed = true);
        } else if suppressed && !busy {
            with(|s| s.suppressed = false);
            redraw(self.hwnd, true);
            // SAFETY: shows our own window again without taking focus from what the user is doing.
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE,
                )
            };
        }
    }

    fn game_running(&self) -> bool {
        let due = with(|s| s.game_checked.is_none_or(|t| t.elapsed() >= GAME_CHECK)).unwrap_or(false);
        if !due {
            return with(|s| s.game).unwrap_or(false);
        }
        let game = game_guard::game_running();
        with(|s| {
            s.game = game;
            s.game_checked = Some(Instant::now());
        });
        game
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
        s.hover = None;
        s.tracking = false;
        s.pressed = None;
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

/// The user closed it: it stays closed until opened again, games or not.
fn dismiss(hwnd: HWND) {
    hide(hwnd, false);
    with(|s| s.suppressed = false);
}

/// Draws the state again; `replace` also moves the window (its height may have changed).
fn redraw(hwnd: HWND, replace: bool) {
    let job = with(|s| {
        if replace {
            s.pos = s.target_pos();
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

/// Saves the settings off the tray thread; saves run one at a time and the newest wins.
fn save_ui(ui: UiConfig) {
    // the tray thread only ever holds NEWEST for a moment; the file is written under WRITING
    if let Ok(mut n) = NEWEST.lock() {
        *n = Some(ui);
    }
    std::thread::spawn(write_newest);
}

/// The newest settings not yet written.
static NEWEST: Mutex<Option<UiConfig>> = Mutex::new(None);
/// Held while writing, so writes happen one at a time and the newest is written last.
static WRITING: Mutex<()> = Mutex::new(());

fn write_newest() {
    let Ok(_w) = WRITING.lock() else {
        return;
    };
    let ui = NEWEST.lock().ok().and_then(|mut n| n.take());
    if let Some(ui) = ui {
        let _ = ui.save_to(&ui_config::path());
    }
}

/// On exit: writes a settings change that has not been written yet (waits for a write in progress).
pub fn flush_settings() {
    write_newest();
}

/// What a click on `hit` does.
fn act(hwnd: HWND, hit: Hit) {
    if hit == Hit::Close {
        dismiss(hwnd);
        return;
    }
    let job = with(|s| {
        let mut save = false;
        let mut replace = false;
        let mut activate = false;
        match hit {
            Hit::Pin | Hit::Pinned => {
                s.ui.pinned = !s.ui.pinned;
                save = true;
                // unpinned it closes when focus leaves, so it has to have the focus now
                activate = !s.ui.pinned;
            }
            Hit::Refresh => {
                if !s.reading {
                    s.refresh = true;
                    s.reading = true;
                }
            }
            Hit::Tab(t) => {
                replace = s.tab != t;
                s.tab = t;
            }
            Hit::Theme(t) => {
                s.ui.theme = t;
                s.dark = dark_for(t);
                save = true;
            }
            Hit::Bars(b) => {
                s.ui.bars = b;
                save = true;
            }
            Hit::Widget(mode) => {
                s.ui.widget = mode;
                save = true;
            }
            Hit::Compact(compact) => {
                s.ui.compact = compact;
                save = true;
            }
            Hit::Close => {}
        }
        s.relayout();
        (save.then(|| s.ui.clone()), replace, activate)
    });
    let Some((save, replace, activate)) = job else {
        return;
    };
    if let Some(ui) = save {
        save_ui(ui);
    }
    redraw(hwnd, replace);
    if activate {
        // SAFETY: our own window; the click that got here lets this process take the foreground.
        let fg = unsafe {
            SetForegroundWindow(hwnd);
            GetForegroundWindow()
        };
        with(|s| s.foreground_at_open = fg);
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
        WM_ACTIVATE => {
            if (wp & 0xFFFF) as u32 == WA_INACTIVE {
                // a pinned panel stays; an unpinned one closes like a flyout
                if with(|s| {
                    s.active = false;
                    !s.ui.pinned
                })
                .unwrap_or(true)
                {
                    hide(hwnd, true);
                }
            } else {
                with(|s| s.active = true);
            }
            0
        }
        WM_KEYDOWN if wp == usize::from(VK_ESCAPE) => {
            dismiss(hwnd);
            0
        }
        // Alt+F4: the default would destroy the window, and it is made only once
        WM_CLOSE => {
            dismiss(hwnd);
            0
        }
        // the scale changed under an open panel: close it; the next open measures the monitor again
        // dragged onto a monitor with another scale: draw it again at that scale where it is now
        WM_DPICHANGED => {
            // SAFETY: for this message lParam points to the window rectangle Windows suggests for the new scale.
            let r = unsafe { *(lp as *const RECT) };
            let dpi = ((wp & 0xFFFF) as u32).clamp(48, 480);
            let screen = screen_at(rect_of(r)).map(|sc| Screen {
                scale: f64::from(dpi) / 96.0,
                ..sc
            });
            with(|s| {
                if let Some(sc) = screen {
                    s.screen = sc;
                }
                s.relayout();
                s.pos = (r.left, r.top);
            });
            redraw(hwnd, false);
            0
        }
        // a pinned panel is used beside other work: clicking it must not take the keyboard from it
        WM_MOUSEACTIVATE if with(|s| s.ui.pinned).unwrap_or(false) => MA_NOACTIVATE as LRESULT,
        // the header (without its buttons) drags the window
        WM_NCHITTEST => {
            let (sx, sy) = lparam_xy(lp);
            let mut wr = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: a query on our own window.
            unsafe { GetWindowRect(hwnd, &mut wr) };
            let drag = with(|s| {
                let (x, y) = s.to_layout(sx - wr.left, sy - wr.top);
                s.layout.drag.contains(x, y)
            })
            .unwrap_or(false);
            (if drag { HTCAPTION } else { HTCLIENT }) as LRESULT
        }
        WM_EXITSIZEMOVE => {
            let mut wr = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: a query on our own window.
            unsafe { GetWindowRect(hwnd, &mut wr) };
            // the panel may now be on another monitor: later layouts must use that one's work area
            let screen = screen_at(rect_of(wr));
            let job = with(|s| {
                let mut rescaled = false;
                if let Some(sc) = screen {
                    rescaled = (sc.scale - s.screen.scale).abs() > 1e-6;
                    s.screen = sc;
                }
                if rescaled {
                    s.relayout();
                }
                s.pos = (wr.left, wr.top);
                s.ui.panel_pos = Some(s.pos);
                (s.ui.clone(), rescaled)
            });
            if let Some((ui, rescaled)) = job {
                save_ui(ui);
                if rescaled {
                    redraw(hwnd, false);
                }
            }
            0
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
                let hover = s.layout.hit(lx, ly);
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
                s.pressed = None;
                s.hover.take().is_some()
            });
            if changed == Some(true) {
                redraw(hwnd, false);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = lparam_xy(lp);
            with(|s| {
                let (lx, ly) = s.to_layout(x, y);
                s.pressed = s.layout.hit(lx, ly);
            });
            0
        }
        // a click is a press and a release on the same target
        WM_LBUTTONUP => {
            let (x, y) = lparam_xy(lp);
            let hit = with(|s| {
                let (lx, ly) = s.to_layout(x, y);
                let here = s.layout.hit(lx, ly);
                (s.pressed.take() == here).then_some(here).flatten()
            })
            .flatten();
            if let Some(hit) = hit {
                act(hwnd, hit);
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

fn rect_of(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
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
        Some(Screen {
            monitor: rect_of(mi.rcMonitor),
            work: rect_of(mi.rcWork),
            scale: f64::from(dx.clamp(48, 480)) / 96.0,
        })
    }
}

thread_local! {
    /// The last full-screen window seen in the foreground: overlays stay hidden while it is still full screen, even
    /// when focus moves to another monitor.
    static BLOCKER: Cell<HWND> = const { Cell::new(null_mut()) };
}

/// A full-screen app (a game, a video, a slide show) is showing: overlays stay out of its way.
pub(crate) fn fullscreen_app(own: HWND) -> bool {
    // what Windows itself uses to hold notifications back: exclusive full-screen games, presentations
    let mut state: QUERY_USER_NOTIFICATION_STATE = 0;
    // SAFETY: one out-value.
    if unsafe { SHQueryUserNotificationState(&mut state) } == 0
        && matches!(state, QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
    {
        return true;
    }
    // SAFETY: plain queries on other windows.
    let fg = unsafe { GetForegroundWindow() };
    if !fg.is_null() && fg != own && covers_monitor(fg) {
        BLOCKER.set(fg);
        return true;
    }
    let b = BLOCKER.get();
    // a full-screen window left behind keeps overlays away only while focus is on another monitor (it is still
    // in sight there); focus on its own monitor means something now covers it
    // SAFETY: plain queries; a stale handle just fails them.
    let still = !b.is_null()
        && !fg.is_null()
        && unsafe {
            IsWindow(b) != 0
                && IsWindowVisible(b) != 0
                && IsIconic(b) == 0
                && MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) != MonitorFromWindow(b, MONITOR_DEFAULTTONEAREST)
        }
        && covers_monitor(b);
    if still {
        return true;
    }
    BLOCKER.set(null_mut());
    false
}

/// A borderless window (no title bar) covering its whole monitor. Maximized windows keep their title bar, so they
/// do not count even with an auto-hidden taskbar.
fn covers_monitor(w: HWND) -> bool {
    // SAFETY: plain queries with valid out-pointers.
    unsafe {
        let mut cls = [0u16; 64];
        let n = GetClassNameW(w, cls.as_mut_ptr(), cls.len() as i32).max(0) as usize;
        let name = String::from_utf16_lossy(&cls[..n]);
        if matches!(
            name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return false;
        }
        if GetWindowLongW(w, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION {
            return false;
        }
        // hidden by Windows itself (lock screen, another virtual desktop): not on screen
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(w, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), 4) == 0 && cloaked != 0 {
            return false;
        }
        let mut wr: RECT = std::mem::zeroed();
        if GetWindowRect(w, &mut wr) == 0 {
            return false;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 {
            return false;
        }
        let m = mi.rcMonitor;
        wr.left <= m.left && wr.top <= m.top && wr.right >= m.right && wr.bottom >= m.bottom
    }
}

fn dark_for(theme: ThemeChoice) -> bool {
    match theme {
        ThemeChoice::System => system_dark(),
        ThemeChoice::Dark => true,
        ThemeChoice::Light => false,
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

/// The panel's fonts at one scale.
struct Fonts {
    title: Font,
    heading: Font,
    body: Font,
    small: Font,
    hero: Font,
    icon: Font,
    mark: Font,
}

impl Fonts {
    fn new(s: f64) -> Fonts {
        Fonts {
            title: Font::new("Segoe UI", 15.0, 700, s, true),
            heading: Font::new("Segoe UI", 13.0, 600, s, true),
            body: Font::new("Segoe UI", 12.0, 400, s, true),
            small: Font::new("Segoe UI", 11.0, 400, s, true),
            hero: Font::new("Bahnschrift SemiBold", 22.0, 400, s, true),
            icon: Font::new("Segoe MDL2 Assets", 12.0, 400, s, true),
            mark: Font::new("Segoe UI", 12.5, 700, s, true),
        }
    }

    fn role(&self, r: Role) -> &Font {
        match r {
            Role::Title => &self.title,
            Role::Heading => &self.heading,
            Role::Body => &self.body,
            Role::Small => &self.small,
            Role::Hero => &self.hero,
            Role::Number | Role::Tiny => &self.small,
        }
    }
}

fn ink(t: &Theme, i: Ink) -> draw::Rgb {
    match i {
        Ink::Primary => t.text,
        Ink::Secondary => t.text2,
        Ink::Tertiary => t.text3,
        Ink::Accent => t.accent,
        Ink::Level(l) => t.level(l),
    }
}

const LINE: u32 = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX;

/// The whole panel: surfaces and shapes first, then text, then the rounded edge and shadow.
pub fn render(layout: &Layout, scale: f64, t: &Theme, hover: Option<Hit>) -> Option<Canvas> {
    let s = scale;
    let m = px(SHADOW, s);
    let (cw, ch) = (px(layout.w, s), px(layout.h, s));
    let mut c = Canvas::new(cw + 2 * m, ch + 2 * m)?;
    c.clear(t.shell);
    let b = |r: &Rect| Box2::of(r, s, m);
    let hairline = s.max(1.0);
    for item in &layout.items {
        match item {
            Item::Panel { r, surface } => {
                let (bg, border, rad) = match surface {
                    Surface::Card => (t.card, t.card_border, 10.0),
                    Surface::Tile => (t.tile, t.tile_border, 8.0),
                };
                c.round(b(r), rad * s, border, 1.0);
                c.round(b(r).inset(hairline), (rad - 1.0) * s, bg, 1.0);
            }
            Item::Bar { r, used, level, style } => bar(&mut c, b(r), *used, t.level(*level), t.track, *style, s),
            Item::Mark { r, vendor } => {
                let v = t.vendor(*vendor);
                c.round(b(r), 6.0 * s, v, 0.40);
                c.round(b(r).inset(hairline), 5.0 * s, t.card, 1.0);
                c.round(b(r).inset(hairline), 5.0 * s, v, 0.16);
            }
            Item::Pill { r, ink: i, .. } => c.round(b(r), b(r).h() / 2.0, ink(t, *i), 0.15),
            Item::Button { r, on, hit, .. } => {
                if hover == Some(*hit) {
                    c.round(b(r), 7.0 * s, t.tint, 0.08);
                } else if *on {
                    c.round(b(r), 7.0 * s, t.accent, 0.12);
                }
            }
            Item::Tab { r, active, .. } => {
                if *active {
                    let u = b(r);
                    let under = Box2 {
                        x0: u.x0 + 4.0 * s,
                        x1: u.x1 - 4.0 * s,
                        y0: u.y1 - 2.0 * s,
                        y1: u.y1,
                    };
                    c.round(under, s, t.accent, 1.0);
                }
            }
            Item::Choice { r, options, selected } => {
                c.round(b(r), 7.0 * s, t.tile_border, 1.0);
                c.round(b(r).inset(hairline), 6.0 * s, t.tile, 1.0);
                let ow = r.w / options.len().max(1) as i32;
                for (i, (_, hit)) in options.iter().enumerate() {
                    let o = b(&Rect::new(r.x + ow * i as i32, r.y, ow, r.h)).inset(3.0 * s);
                    if i == *selected {
                        c.round(o, 5.0 * s, t.card_border, 1.0);
                        c.round(o.inset(hairline), 4.0 * s, t.card, 1.0);
                    } else if hover == Some(*hit) {
                        c.round(o, 5.0 * s, t.tint, 0.06);
                    }
                }
            }
            Item::Switch { r, on, .. } => {
                let sw = b(r);
                c.round(sw, sw.h() / 2.0, if *on { t.accent } else { t.track }, 1.0);
                let d = sw.h() - 4.0 * s;
                let x0 = if *on { sw.x1 - 2.0 * s - d } else { sw.x0 + 2.0 * s };
                let knob = Box2 {
                    x0,
                    x1: x0 + d,
                    y0: sw.y0 + 2.0 * s,
                    y1: sw.y0 + 2.0 * s + d,
                };
                c.round(knob, d / 2.0, [255, 255, 255], 1.0);
            }
            Item::Rule { r } => c.round(b(r), 0.0, t.card_border, 1.0),
            Item::Text { .. } | Item::Wrapped { .. } => {}
        }
    }
    let f = Fonts::new(s);
    for item in &layout.items {
        match item {
            Item::Text {
                r,
                text,
                ink: i,
                font,
                align,
            } => {
                let a = match align {
                    Align::Left => DT_LEFT,
                    Align::Right => DT_RIGHT,
                    Align::Center => DT_CENTER,
                };
                c.text(b(r), text, f.role(*font).0, ink(t, *i), LINE | a);
            }
            Item::Wrapped { r, text } => c.text(
                b(r),
                text,
                f.small.0,
                t.text2,
                DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS | DT_NOPREFIX,
            ),
            Item::Mark { r, vendor } => c.text(
                b(r),
                draw::vendor_letter(*vendor),
                f.mark.0,
                t.vendor(*vendor),
                LINE | DT_CENTER,
            ),
            Item::Pill { r, text, ink: i } => c.text(b(r), text, f.small.0, ink(t, *i), LINE | DT_CENTER),
            Item::Button { r, glyph, on, hit } => {
                let colour = if *on {
                    t.accent
                } else if hover == Some(*hit) {
                    t.text
                } else {
                    t.text2
                };
                c.text(b(r), &glyph.to_string(), f.icon.0, colour, LINE | DT_CENTER);
            }
            Item::Tab { r, text, active, hit } => {
                let colour = if *active || hover == Some(*hit) {
                    t.text
                } else {
                    t.text3
                };
                let font = if *active { &f.heading } else { &f.body };
                c.text(b(r), text, font.0, colour, LINE | DT_CENTER);
            }
            Item::Choice { r, options, selected } => {
                let ow = r.w / options.len().max(1) as i32;
                for (i, (label, _)) in options.iter().enumerate() {
                    let o = b(&Rect::new(r.x + ow * i as i32, r.y, ow, r.h));
                    let colour = if i == *selected { t.text } else { t.text2 };
                    c.text(o, label, f.small.0, colour, LINE | DT_CENTER);
                }
            }
            _ => {}
        }
    }
    // SAFETY: makes GDI finish drawing before the pixels are read.
    unsafe { GdiFlush() };
    let card = Box2::of(&Rect::new(0, 0, layout.w, layout.h), s, m);
    draw::finish_card(
        &mut c,
        card,
        f64::from(panel_layout::RADIUS) * s,
        s,
        m,
        t.shell_border,
        t.shadow,
    );
    Some(c)
}

/// A usage bar: ten segments (1 % already lights one) or one rounded line.
fn bar(c: &mut Canvas, bb: Box2, used: Option<f64>, colour: draw::Rgb, track: draw::Rgb, style: BarStyle, s: f64) {
    match style {
        BarStyle::Solid => {
            c.round(bb, bb.h() / 2.0, track, 1.0);
            if let Some(u) = used.filter(|u| *u > 0.0) {
                let fw = (bb.w() * u.min(100.0) / 100.0).max(bb.h());
                c.round(Box2 { x1: bb.x0 + fw, ..bb }, bb.h() / 2.0, colour, 1.0);
            }
        }
        BarStyle::Segments => {
            let gap = 2.0 * s;
            let sw = (bb.w() - gap * 9.0) / 10.0;
            let lit = used.map_or(0, |u| ((u.clamp(0.0, 100.0) / 10.0).ceil() as usize).min(10));
            for i in 0..10 {
                let x0 = bb.x0 + i as f64 * (sw + gap);
                let seg = Box2 { x0, x1: x0 + sw, ..bb };
                c.round(seg, 1.5 * s, if i < lit { colour } else { track }, 1.0);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use headroom::model::Vendor;
    use headroom::tray_view::{Level, PanelRow};

    use super::*;

    fn row(label: &'static str, used: Option<f64>, note: &str, countdown: &str) -> PanelRow {
        PanelRow {
            label,
            used,
            level: match used {
                None => Level::Unknown,
                Some(u) if u >= 85.0 => Level::Danger,
                Some(u) if u >= 60.0 => Level::Warn,
                Some(_) => Level::Ok,
            },
            note: note.into(),
            countdown: countdown.into(),
        }
    }

    pub(crate) fn sample() -> Vec<PanelGroup> {
        let g = |vendor, title: &str, age: &str, live, rows| PanelGroup {
            vendor,
            title: title.into(),
            live,
            age: age.into(),
            rows,
            note: None,
        };
        vec![
            g(
                Vendor::Claude,
                "Claude",
                "방금",
                true,
                vec![
                    row("5시간", Some(68.0), "20:50 초기화", "2h 41m"),
                    row("주간", Some(42.0), "12/13 04:00 초기화", "4d 13h"),
                ],
            ),
            g(
                Vendor::Codex,
                "GPT",
                "1시간 전",
                false,
                vec![
                    row("5시간", Some(6.0), "17:48 초기화", "20m"),
                    row("주간", Some(91.0), "12/10 16:42 초기화", "2d 23h"),
                ],
            ),
            g(
                Vendor::Agy,
                "Gemini",
                "5분 전",
                true,
                vec![
                    row("5시간", None, "초기화됨", "–"),
                    row("주간", Some(38.0), "12/13 17:22 초기화", "6d 0h"),
                ],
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
        let groups = sample();
        for (name, dark, scale, tab, hover) in [
            ("usage-dark-100", true, 1.0, Tab::Usage, Some(Hit::Pin)),
            ("usage-light-150", false, 1.5, Tab::Usage, None),
            (
                "settings-dark-100",
                true,
                1.0,
                Tab::Settings,
                Some(Hit::Theme(ThemeChoice::Light)),
            ),
        ] {
            let ui = UiConfig {
                bars: if dark { BarStyle::Segments } else { BarStyle::Solid },
                ..UiConfig::default()
            };
            let layout = panel_layout::layout(&Input {
                groups: &groups,
                made_at: "16:10",
                reading: false,
                tab,
                ui: &ui,
            });
            let mut c = render(&layout, scale, &Theme::new(dark), hover).expect("a bitmap");
            let (w, h, m) = (c.w, c.h, px(SHADOW, scale));
            let p = c.pixels().to_vec();
            let alpha = |x: i32, y: i32| p[((y * w + x) * 4 + 3) as usize];
            assert_eq!(alpha(0, 0), 0, "{name}: clear beyond the shadow");
            assert_eq!(alpha(w / 2, m + px(30, scale)), 255, "{name}: the card is opaque");
            assert!(alpha(w / 2, h - m / 2) > 0, "{name}: shadow under the card");
            if let Ok(dir) = std::env::var("HEADROOM_PREVIEW") {
                let desk = if dark { [24, 52, 84] } else { [150, 175, 205] };
                write_ppm(&std::path::Path::new(&dir).join(format!("{name}.ppm")), w, h, &p, desk);
            }
        }
    }
}
