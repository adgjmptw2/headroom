//! Headroom in the notification area: an icon showing the most-used live 5-hour percent, a panel with every tool's
//! 5-hour and weekly use on a left click, and a menu on a right click. No console window, ever.
//!
//! The message loop only applies finished views: reading the tools and computing a view (which takes the store lock)
//! happen on worker threads, so a slow disk or a stuck lock holder never freezes the icon.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
mod analysis;
#[cfg(windows)]
mod dialog;
#[cfg(windows)]
mod draw;
#[cfg(windows)]
mod icon;
#[cfg(windows)]
mod logo;
#[cfg(windows)]
mod panel;
#[cfg(windows)]
mod widget;

#[cfg(not(windows))]
fn main() {
    eprintln!("headroom-tray runs on Windows only; use `headroom status`.");
}

#[cfg(windows)]
fn main() {
    app::run();
}

#[cfg(windows)]
mod app {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::time::{Duration, Instant};

    use headroom::accounts::Directory;
    use headroom::collectors::{self, AgyMode};
    use headroom::config::{self, Config};
    use headroom::panel_layout::Rect;
    use headroom::store::Store;
    use headroom::tray_view::{self, View};
    use headroom::{line, paths, report, time};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, PostQuitMessage, SetTimer, TranslateMessage,
    };

    use crate::icon;
    use crate::panel::Panel;
    use crate::widget::Widget;

    /// Redraw from the store this often (cheap: no tool is asked).
    const SHOW_EVERY: Duration = Duration::from_secs(60);
    /// Read the tools this often (Codex logs; agy only when its own 5-minute cooldown allows, never during a game).
    const READ_EVERY: Duration = Duration::from_secs(120);
    const REFRESH: &str = "refresh";
    const ANALYSIS: &str = "analysis";
    const QUIT: &str = "quit";

    /// A tray mouse event the loop acts on.
    enum Press {
        Down(MouseButton),
        /// With the icon's place, in screen pixels.
        Up(MouseButton, Rect),
        Double(MouseButton),
    }

    /// Shared between the loop and the workers.
    struct Work {
        store: Store,
        /// A read is running.
        reading: AtomicBool,
        /// "Read now" was clicked while a read was running: do one more, forced, when it ends.
        forced_pending: AtomicBool,
        /// The view worker: [`IDLE`], [`RUNNING`], or [`AGAIN`] (asked for while running: an account was renamed or
        /// hidden after it read the files — make one more).
        showing: AtomicU8,
        views: Sender<View>,
    }

    pub fn run() {
        // Real pixels everywhere: crisp text at 125/150 %, and the same units as the tray icon's position.
        // SAFETY: called before any window exists; failure (an older Windows) only means bitmap scaling.
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if !first_instance() {
            return;
        }
        // Clicks open and close the panel; other mouse events are dropped (without a handler they queue up forever).
        let (click_tx, clicks) = mpsc::channel::<Press>();
        TrayIconEvent::set_event_handler(Some(move |e| {
            let press = match e {
                TrayIconEvent::Click {
                    button,
                    button_state: MouseButtonState::Down,
                    ..
                } => Press::Down(button),
                TrayIconEvent::Click {
                    rect,
                    button,
                    button_state: MouseButtonState::Up,
                    ..
                } => Press::Up(
                    button,
                    Rect::new(
                        rect.position.x.round() as i32,
                        rect.position.y.round() as i32,
                        rect.size.width as i32,
                        rect.size.height as i32,
                    ),
                ),
                TrayIconEvent::DoubleClick { button, .. } => Press::Double(button),
                _ => return,
            };
            let _ = click_tx.send(press);
        }));
        let (tx, rx) = mpsc::channel();
        let work = Arc::new(Work {
            store: Store::new(paths::data_dir()),
            reading: AtomicBool::new(false),
            forced_pending: AtomicBool::new(false),
            showing: AtomicU8::new(IDLE),
            views: tx,
        });
        let mut view = tray_view::build(&[], &[], time::now_ms());
        let mut icon_size = icon::size();
        // started at log-in the taskbar may not be there yet: keep trying for half a minute
        let mut tries = 0;
        let tray = loop {
            let built = TrayIconBuilder::new()
                .with_tooltip(&view.tooltip)
                .with_icon(icon::icon(&view, icon_size))
                .with_menu(Box::new(menu(&view)))
                .with_menu_on_left_click(false)
                .build();
            match built {
                Ok(t) => break t,
                Err(_) if tries < 30 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_secs(1));
                }
                Err(_) => return,
            }
        };
        let panel = Panel::create(&view);
        let widget = Widget::new();
        let mut ui = panel.as_ref().and_then(Panel::ui).unwrap_or_default();
        widget.set(&view, &ui);
        // A thread timer wakes the message loop once a second, so the checks below run even with no input.
        // SAFETY: a thread timer with no window and no callback; its WM_TIMER is ignored by DispatchMessage.
        unsafe { SetTimer(std::ptr::null_mut(), 0, 1000, None) };
        start_show(&work);
        start_read(&work, AgyMode::Auto);
        let (mut shown, mut read) = (Instant::now(), Instant::now());
        // The left button went down on the icon (a release dragged in from elsewhere does nothing).
        let mut left_down = false;
        // The panel was open (or had just closed) when the left button went down: this click closes it.
        let mut left_closes = false;
        // Menu clicks are handled on this thread while the menu's message is dispatched — by this loop or by a name
        // dialog's own loop: Quit posts the quit message right there, so an open dialog closes and the tray ends.
        let (menu_tx, menu_rx) = mpsc::channel::<String>();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            if e.id.0 == QUIT {
                // SAFETY: posts WM_QUIT to the calling (tray) thread's queue.
                unsafe { PostQuitMessage(0) };
            } else if e.id.0 == ANALYSIS && crate::dialog::is_open() {
                // chosen while a name dialog is open: not acted on when it closes
            } else {
                let _ = menu_tx.send(e.id.0.clone());
            }
        })));
        // SAFETY: MSG is plain data; this is the standard Win32 message pump on this thread.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        loop {
            let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
            if r == 0 || r == -1 {
                break;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            for id in menu_rx.try_iter() {
                if id == REFRESH {
                    start_read(&work, AgyMode::Force);
                    read = Instant::now();
                } else if id == ANALYSIS {
                    crate::analysis::open(&ui);
                }
            }
            // clicks on the icon or the strip while a name dialog was open: not acted on afterwards
            if crate::dialog::take_closed() {
                clicks.try_iter().for_each(drop);
                widget.take_click();
                left_down = false;
                left_closes = false;
            }
            for press in clicks.try_iter() {
                let Some(p) = &panel else { continue };
                match press {
                    Press::Down(MouseButton::Left) => {
                        left_down = true;
                        left_closes = p.is_open() || p.closed_recently();
                    }
                    // the second press of a double click comes as this instead: a double click leaves it open
                    Press::Double(MouseButton::Left) => {
                        left_down = true;
                        left_closes = false;
                    }
                    Press::Up(MouseButton::Left, rect) if std::mem::take(&mut left_down) => {
                        if std::mem::take(&mut left_closes) {
                            p.close();
                        } else {
                            p.open(Some(rect));
                        }
                    }
                    // the menu opens on the right button: never both at once
                    Press::Down(MouseButton::Right) => p.close(),
                    _ => {}
                }
            }
            // a name or hidden flag changed: the same readings, shown again
            if panel.as_ref().is_some_and(Panel::take_reshow) {
                start_show(&work);
                shown = Instant::now();
            }
            if panel.as_ref().is_some_and(Panel::take_analysis) {
                crate::analysis::open(&ui);
            }
            if panel.as_ref().is_some_and(Panel::take_refresh) {
                start_read(&work, AgyMode::Force);
                read = Instant::now();
            }
            if read.elapsed() >= READ_EVERY {
                start_read(&work, AgyMode::Auto);
                read = Instant::now();
            }
            if shown.elapsed() >= SHOW_EVERY {
                start_show(&work);
                shown = Instant::now();
                // the display scale can change while running
                let size = icon::size();
                if size != icon_size {
                    icon_size = size;
                    let _ = tray.set_icon(Some(icon::icon(&view, icon_size)));
                }
            }
            // only the newest finished view matters
            if let Some(next) = rx.try_iter().last()
                && next != view
            {
                show(&tray, &view, &next, icon_size);
                view = next;
                widget.set(&view, &ui);
            }
            if let Some(p) = &panel {
                // also when the numbers did not change, so "읽는 중…" goes away after an unchanged read
                p.update(&view, work.reading.load(Ordering::Acquire));
                p.tick();
                // a click on the taskbar widget opens or closes the panel beside it
                if let Some(at) = widget.take_click() {
                    if p.is_open() {
                        p.close();
                    } else {
                        p.open(Some(at));
                    }
                }
                if let Some(now) = p.ui()
                    && now != ui
                {
                    ui = now;
                    widget.set(&view, &ui);
                    crate::analysis::set_ui(&ui);
                }
            }
            widget.tick();
        }
        widget.remove_window();
        crate::analysis::close();
        // a settings change not yet on disk
        crate::panel::flush_settings();
    }

    /// One tray per user session (a named mutex, kept for the life of the process).
    fn first_instance() -> bool {
        let name: Vec<u16> = "Local\\headroom-tray\0".encode_utf16().collect();
        // SAFETY: creates or opens a named mutex; the handle is intentionally never closed.
        unsafe {
            let m = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            !m.is_null() && GetLastError() != ERROR_ALREADY_EXISTS
        }
    }

    /// Reads the tools on a worker (agy can take seconds), then sends a fresh view. A forced read asked for while
    /// one is running is not dropped: it runs right after.
    fn start_read(work: &Arc<Work>, mode: AgyMode) {
        if work.reading.swap(true, Ordering::AcqRel) {
            if mode == AgyMode::Force {
                work.forced_pending.store(true, Ordering::Release);
            }
            return;
        }
        let work = work.clone();
        std::thread::spawn(move || {
            let mut mode = mode;
            loop {
                if let Ok(cfg) = Config::load() {
                    let _ = collectors::collect(&cfg, &work.store, mode);
                }
                if !work.forced_pending.swap(false, Ordering::AcqRel) {
                    break;
                }
                mode = AgyMode::Force;
            }
            let _ = work.views.send(compute(&work.store));
            work.reading.store(false, Ordering::Release);
        });
    }

    const IDLE: u8 = 0;
    const RUNNING: u8 = 1;
    const AGAIN: u8 = 2;

    fn start_show(work: &Arc<Work>) {
        // running already: it makes one more when it ends (the swap and its end cannot miss each other)
        if work.showing.swap(AGAIN, Ordering::AcqRel) != IDLE {
            return;
        }
        let work = work.clone();
        std::thread::spawn(move || {
            loop {
                work.showing.store(RUNNING, Ordering::Release);
                let _ = work.views.send(compute(&work.store));
                if work
                    .showing
                    .compare_exchange(RUNNING, IDLE, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    break;
                }
            }
        });
    }

    /// The tray shows measured values only (no run-out forecasts), so no history is read: just the latest values.
    fn compute(store: &Store) -> View {
        let now = time::now_ms();
        let cfg = Config::load()
            .unwrap_or_else(|_| Config::from_text(config::config_path(), None).expect("defaults always load"));
        let Ok(l) = store.lock() else {
            return tray_view::build(&[], &[], now);
        };
        let (latest, state) = (l.latest.clone(), l.state.clone());
        drop(l);
        let views = report::build(&cfg, &latest, &state, &BTreeMap::new(), now);
        let people = Directory::new(Some(&cfg), &state);
        let parts = line::parts(Some(&cfg), &latest, None, now, &people);
        let mut view = tray_view::build(&views, &parts, now);
        view.folders = tray_view::folder_rows(&cfg);
        view
    }

    fn menu(v: &View) -> Menu {
        let m = Menu::new();
        for row in &v.rows {
            let _ = m.append(&MenuItem::new(row, false, None));
        }
        let _ = m.append(&PredefinedMenuItem::separator());
        let _ = m.append(&MenuItem::with_id(ANALYSIS, "분석 창", true, None));
        let _ = m.append(&MenuItem::with_id(REFRESH, "지금 새로 읽기", true, None));
        let _ = m.append(&MenuItem::with_id(QUIT, "끝내기", true, None));
        m
    }

    fn show(tray: &TrayIcon, old: &View, new: &View, icon_size: i32) {
        if new.tooltip != old.tooltip {
            let _ = tray.set_tooltip(Some(&new.tooltip));
        }
        if new.level != old.level || new.badge() != old.badge() {
            let _ = tray.set_icon(Some(icon::icon(new, icon_size)));
        }
        if new.rows != old.rows {
            tray.set_menu(Some(Box::new(menu(new))));
        }
    }
}
