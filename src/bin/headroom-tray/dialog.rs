//! A small native window that asks for a name. The panel is a layered bitmap and cannot hold a text box; a native edit
//! box gives Korean input (IME) for free. Modal over the panel: Enter saves, Esc or the close box cancels.

use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_BTNFACE, CreateFontW, DeleteObject, HBRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetDlgItem,
    GetMessageW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, HMENU, IDC_ARROW, IsDialogMessageW, LoadCursorW,
    MSG, PostQuitMessage, RegisterClassExW, SW_SHOW, SendMessageW, SetForegroundWindow, ShowWindow, TranslateMessage,
    WM_CLOSE, WM_COMMAND, WM_SETFONT, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME,
    WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const ID_EDIT: i32 = 100;
const IDOK: i32 = 1;
const IDCANCEL: i32 = 2;
const ES_AUTOHSCROLL: u32 = 0x0080;
const EM_SETSEL: u32 = 0x00B1;
const EM_SETLIMITTEXT: u32 = 0x00C5;
/// Longest name kept.
const MAX_CHARS: usize = 40;

thread_local! {
    /// `Some(true)` saved, `Some(false)` cancelled, `None` still open.
    static DONE: Cell<Option<bool>> = const { Cell::new(None) };
    static TEXT: RefCell<String> = const { RefCell::new(String::new()) };
    static OPEN: Cell<bool> = const { Cell::new(false) };
    /// A dialog closed since the last `take_closed`.
    static CLOSED: Cell<bool> = const { Cell::new(false) };
}

/// Whether a dialog closed since the last call: clicks queued while it was open are stale.
pub fn take_closed() -> bool {
    CLOSED.with(|c| c.replace(false))
}

/// A name dialog is open (the panel must not close because focus moved to it).
pub fn is_open() -> bool {
    OPEN.with(Cell::get)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Asks for a name over `owner`, starting from `current`. `None` when cancelled; an empty string means "no name".
pub fn ask_name(owner: HWND, title: &str, current: &str) -> Option<String> {
    if is_open() {
        return None;
    }
    let class = wide("headroom_name_dialog");
    // SAFETY: registers a plain window class (a second registration fails harmlessly), creates a popup with standard
    // child controls owned by `owner`, and runs a message loop until the user answers; every handle made here is
    // destroyed before returning.
    unsafe {
        let inst = GetModuleHandleW(null());
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as usize as HBRUSH,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
        let dpi = GetDpiForWindow(owner).max(96);
        let s = f64::from(dpi) / 96.0;
        let px = |v: i32| (f64::from(v) * s).round() as i32;
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        let ex = WS_EX_DLGMODALFRAME | WS_EX_TOPMOST;
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: px(340),
            bottom: px(118),
        };
        AdjustWindowRectExForDpi(&mut rc, style, 0, ex, dpi);
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let mut at: RECT = std::mem::zeroed();
        GetWindowRect(owner, &mut at);
        let title = wide(title);
        let dlg = CreateWindowExW(
            ex,
            class.as_ptr(),
            title.as_ptr(),
            style,
            (at.left + at.right - w) / 2,
            (at.top + at.bottom - h) / 2,
            w,
            h,
            owner,
            null_mut(),
            inst,
            null(),
        );
        if dlg.is_null() {
            return None;
        }
        let font = CreateFontW(-px(12), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
        let child = |class: &str, text: &str, style: u32, ex: u32, r: (i32, i32, i32, i32), id: i32| {
            let (c, t) = (wide(class), wide(text));
            let hwnd = CreateWindowExW(
                ex,
                c.as_ptr(),
                t.as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                px(r.0),
                px(r.1),
                px(r.2),
                px(r.3),
                dlg,
                id as usize as HMENU,
                inst,
                null(),
            );
            SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
            hwnd
        };
        child("STATIC", "표시할 이름", 0, 0, (16, 14, 308, 18), -1);
        let edit = child(
            "EDIT",
            current,
            WS_TABSTOP | ES_AUTOHSCROLL,
            WS_EX_CLIENTEDGE,
            (16, 36, 308, 26),
            ID_EDIT,
        );
        child(
            "BUTTON",
            "저장",
            WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            0,
            (172, 76, 72, 28),
            IDOK,
        );
        child(
            "BUTTON",
            "취소",
            WS_TABSTOP | BS_PUSHBUTTON as u32,
            0,
            (252, 76, 72, 28),
            IDCANCEL,
        );
        SendMessageW(edit, EM_SETLIMITTEXT, MAX_CHARS, 0);
        SendMessageW(edit, EM_SETSEL, 0, -1isize as LPARAM);
        DONE.with(|d| d.set(None));
        OPEN.with(|o| o.set(true));
        EnableWindow(owner, 0);
        ShowWindow(dlg, SW_SHOW);
        SetForegroundWindow(dlg);
        SetFocus(edit);
        let mut msg: MSG = std::mem::zeroed();
        let mut quit = false;
        while DONE.with(Cell::get).is_none() {
            let r = GetMessageW(&mut msg, null_mut(), 0, 0);
            if r == 0 || r == -1 {
                // the tray is quitting: answer "cancel" and let the outer loop see the quit too
                quit = r == 0;
                DONE.with(|d| d.set(Some(false)));
                break;
            }
            if IsDialogMessageW(dlg, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        // the owner first, so focus can go back to it
        EnableWindow(owner, 1);
        DestroyWindow(dlg);
        DeleteObject(font);
        OPEN.with(|o| o.set(false));
        CLOSED.with(|c| c.set(true));
        SetForegroundWindow(owner);
        if quit {
            PostQuitMessage(0);
        }
        let saved = DONE.with(Cell::get) == Some(true);
        saved.then(|| TEXT.with(|t| t.borrow().trim().chars().take(MAX_CHARS).collect()))
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            match (wp & 0xFFFF) as i32 {
                IDOK => {
                    // SAFETY: reads the text of our own edit control into a buffer of its length.
                    let text = unsafe {
                        let edit = GetDlgItem(hwnd, ID_EDIT);
                        let n = GetWindowTextLengthW(edit).max(0) as usize;
                        let mut buf = vec![0u16; n + 1];
                        let got = GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
                        String::from_utf16_lossy(&buf[..got])
                    };
                    TEXT.with(|t| *t.borrow_mut() = text);
                    DONE.with(|d| d.set(Some(true)));
                }
                IDCANCEL => DONE.with(|d| d.set(Some(false))),
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            DONE.with(|d| d.set(Some(false)));
            0
        }
        // SAFETY: default handling for our own window.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Runs a system dialog over `owner` as the name dialog does: the panel stays open meanwhile, and clicks queued while it
/// was up are dropped afterwards.
fn modal<R>(f: impl FnOnce() -> R) -> Option<R> {
    if is_open() {
        return None;
    }
    OPEN.with(|o| o.set(true));
    let r = f();
    OPEN.with(|o| o.set(false));
    CLOSED.with(|c| c.set(true));
    Some(r)
}

/// Asks for a folder (Windows' folder browser). `None` when cancelled.
pub fn pick_folder(owner: HWND, title: &str) -> Option<std::path::PathBuf> {
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows_sys::Win32::UI::Shell::{
        BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListW,
    };
    let title = wide(title);
    modal(|| {
        // SAFETY: COM for this thread while the browser is up (undone only if this call set it up or matched it), one
        // folder browser owned by `owner`, its result copied out and freed.
        unsafe {
            let com = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
            let info = BROWSEINFOW {
                hwndOwner: owner,
                pidlRoot: null_mut(),
                pszDisplayName: null_mut(),
                lpszTitle: title.as_ptr(),
                // the new-style browser needs COM in this (single-threaded) mode; without it, the plain one
                ulFlags: BIF_RETURNONLYFSDIRS | if com >= 0 { BIF_NEWDIALOGSTYLE } else { 0 },
                lpfn: None,
                lParam: 0,
                iImage: 0,
            };
            let item = SHBrowseForFolderW(&info);
            let mut out = None;
            if !item.is_null() {
                let mut buf = [0u16; 1024];
                if SHGetPathFromIDListW(item, buf.as_mut_ptr()) != 0 {
                    let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
                    out = Some(std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n])));
                }
                CoTaskMemFree(item.cast());
            }
            if com >= 0 {
                CoUninitialize();
            }
            out
        }
    })
    .flatten()
    .filter(|p| !p.as_os_str().is_empty())
}

/// Asks yes or no in a Windows message box over `owner`.
pub fn confirm(owner: HWND, title: &str, text: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDOK, MB_ICONQUESTION, MB_OKCANCEL, MessageBoxW};
    let (title, text) = (wide(title), wide(text));
    // SAFETY: a standard modal message box owned by `owner`.
    modal(|| unsafe { MessageBoxW(owner, text.as_ptr(), title.as_ptr(), MB_OKCANCEL | MB_ICONQUESTION) == IDOK })
        .unwrap_or(false)
}

/// Puts `text` on the clipboard. Whether it worked (another program can hold the clipboard for a moment).
pub fn copy_text(owner: HWND, text: &str) -> bool {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    let data = wide(text);
    let bytes = data.len() * 2;
    // SAFETY: a movable global block of `bytes` filled with the UTF-16 text and its NUL; on success the clipboard owns
    // it, otherwise it is freed here.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if mem.is_null() {
            return false;
        }
        let at = GlobalLock(mem);
        if at.is_null() {
            GlobalFree(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr().cast::<u8>(), at.cast::<u8>(), bytes);
        GlobalUnlock(mem);
        let mut open = false;
        for _ in 0..5 {
            if OpenClipboard(owner) != 0 {
                open = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !open {
            GlobalFree(mem);
            return false;
        }
        EmptyClipboard();
        let set = !SetClipboardData(CF_UNICODETEXT, mem).is_null();
        CloseClipboard();
        if !set {
            GlobalFree(mem);
        }
        set
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, SetWindowTextW};

    use super::*;

    /// From another thread: waits for the dialog, optionally types `text`, then presses `button`.
    fn answer(text: Option<&'static str>, button: i32) {
        std::thread::spawn(move || {
            let class = wide("headroom_name_dialog");
            for _ in 0..100 {
                std::thread::sleep(Duration::from_millis(50));
                // SAFETY: finds a window by class and sends it plain messages.
                unsafe {
                    let dlg = FindWindowW(class.as_ptr(), null());
                    if dlg.is_null() {
                        continue;
                    }
                    if let Some(t) = text {
                        SetWindowTextW(GetDlgItem(dlg, ID_EDIT), wide(t).as_ptr());
                    }
                    PostMessageW(dlg, WM_COMMAND, button as usize, 0);
                    return;
                }
            }
        });
    }

    /// Opens the window for real, so it is ignored by default: run it on a desktop nobody sees
    /// (`cargo test --bin headroom-tray -- --ignored asks_for_a_name`).
    #[test]
    #[ignore]
    fn asks_for_a_name_and_returns_it() {
        // SAFETY: a plain hidden popup as the owner, destroyed at the end.
        let owner = unsafe {
            CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                null(),
                WS_POPUP,
                100,
                100,
                300,
                200,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        answer(Some("  회사 계정  "), IDOK);
        assert_eq!(ask_name(owner, "이름 바꾸기", "개인").as_deref(), Some("회사 계정"));
        assert!(!is_open());
        answer(None, IDOK);
        assert_eq!(
            ask_name(owner, "이름 바꾸기", "개인").as_deref(),
            Some("개인"),
            "unchanged"
        );
        answer(Some("버릴 이름"), IDCANCEL);
        assert_eq!(ask_name(owner, "이름 바꾸기", "개인"), None, "cancelled");
        // SAFETY: our own window.
        unsafe { DestroyWindow(owner) };
    }
}
