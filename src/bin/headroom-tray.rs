//! Headroom in the notification area: an icon whose bar fills with the most-used live 5-hour window, a tooltip with
//! one line per tool, and a menu with each account's details. No console window, ever.
//!
//! The message loop only applies finished views: reading the tools and computing a view (which takes the store lock
//! and reads history files) happen on worker threads, so a slow disk or a stuck lock holder never freezes the icon.
#![cfg_attr(windows, windows_subsystem = "windows")]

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
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::time::{Duration, Instant};

    use headroom::collectors::{self, AgyMode};
    use headroom::config::{self, Config};
    use headroom::store::Store;
    use headroom::tray_view::{self, View};
    use headroom::{line, paths, predict, report, time};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, PostQuitMessage, SetTimer, TranslateMessage,
    };

    /// Redraw from the store this often (cheap: no tool is asked).
    const SHOW_EVERY: Duration = Duration::from_secs(60);
    /// Read the tools this often (Codex logs; agy only when its own 5-minute cooldown allows, never during a game).
    const READ_EVERY: Duration = Duration::from_secs(120);
    const REFRESH: &str = "refresh";
    const QUIT: &str = "quit";

    /// Shared between the loop and the workers.
    struct Work {
        store: Store,
        /// A read is running.
        reading: AtomicBool,
        /// "Read now" was clicked while a read was running: do one more, forced, when it ends.
        forced_pending: AtomicBool,
        /// A view is being computed.
        showing: AtomicBool,
        views: Sender<View>,
    }

    pub fn run() {
        if !first_instance() {
            return;
        }
        // Mouse-over and click events are not used; without a handler they would queue up forever.
        TrayIconEvent::set_event_handler(Some(|_| {}));
        let (tx, rx) = mpsc::channel();
        let work = Arc::new(Work {
            store: Store::new(paths::data_dir()),
            reading: AtomicBool::new(false),
            forced_pending: AtomicBool::new(false),
            showing: AtomicBool::new(false),
            views: tx,
        });
        let mut view = tray_view::build(&[], &[], time::now_ms());
        let Ok(tray) = TrayIconBuilder::new()
            .with_tooltip(&view.tooltip)
            .with_icon(icon(&view))
            .with_menu(Box::new(menu(&view)))
            .with_menu_on_left_click(true)
            .build()
        else {
            return;
        };
        // A thread timer wakes the message loop once a second, so the checks below run even with no input.
        // SAFETY: a thread timer with no window and no callback; its WM_TIMER is ignored by DispatchMessage.
        unsafe { SetTimer(std::ptr::null_mut(), 0, 1000, None) };
        start_show(&work);
        start_read(&work, AgyMode::Auto);
        let (mut shown, mut read) = (Instant::now(), Instant::now());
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
            while let Ok(e) = MenuEvent::receiver().try_recv() {
                match e.id.0.as_str() {
                    QUIT => unsafe { PostQuitMessage(0) },
                    REFRESH => {
                        start_read(&work, AgyMode::Force);
                        read = Instant::now();
                    }
                    _ => {}
                }
            }
            if read.elapsed() >= READ_EVERY {
                start_read(&work, AgyMode::Auto);
                read = Instant::now();
            }
            if shown.elapsed() >= SHOW_EVERY {
                start_show(&work);
                shown = Instant::now();
            }
            // only the newest finished view matters
            if let Some(next) = rx.try_iter().last()
                && next != view
            {
                show(&tray, &view, &next);
                view = next;
            }
        }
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

    fn start_show(work: &Arc<Work>) {
        if work.showing.swap(true, Ordering::AcqRel) {
            return;
        }
        let work = work.clone();
        std::thread::spawn(move || {
            let _ = work.views.send(compute(&work.store));
            work.showing.store(false, Ordering::Release);
        });
    }

    fn compute(store: &Store) -> View {
        let now = time::now_ms();
        let cfg = Config::load()
            .unwrap_or_else(|_| Config::from_text(config::config_path(), None).expect("defaults always load"));
        let Ok(l) = store.lock() else {
            return tray_view::build(&[], &[], now);
        };
        let (latest, state) = (l.latest.clone(), l.state.clone());
        drop(l);
        let since = latest
            .samples
            .values()
            .filter(|s| s.resets_at.is_some_and(|r| r * 1000 > now) && now - s.t <= predict::STALE_AFTER_MS)
            .map(|s| s.t - predict::lookback_ms(&s.window))
            .min();
        let history = since
            .and_then(|t| store.read_samples(t).ok())
            .map(|s| predict::by_key(&s))
            .unwrap_or_default();
        let views = report::build(&cfg, &latest, &state, &history, now);
        let parts = line::parts(Some(&cfg), &latest, &history, now);
        tray_view::build(&views, &parts, now)
    }

    fn icon(v: &View) -> Icon {
        Icon::from_rgba(tray_view::icon_rgba(v.level, v.fill), tray_view::ICON, tray_view::ICON).expect("32x32 RGBA")
    }

    fn menu(v: &View) -> Menu {
        let m = Menu::new();
        for row in &v.rows {
            let _ = m.append(&MenuItem::new(row, false, None));
        }
        let _ = m.append(&PredefinedMenuItem::separator());
        let _ = m.append(&MenuItem::with_id(REFRESH, "지금 새로 읽기", true, None));
        let _ = m.append(&MenuItem::with_id(QUIT, "끝내기", true, None));
        m
    }

    fn show(tray: &TrayIcon, old: &View, new: &View) {
        if new.tooltip != old.tooltip {
            let _ = tray.set_tooltip(Some(&new.tooltip));
        }
        if new.level != old.level || new.fill.round() != old.fill.round() {
            let _ = tray.set_icon(Some(icon(new)));
        }
        if new.rows != old.rows {
            tray.set_menu(Some(Box::new(menu(new))));
        }
    }
}
