//! Tray icon: status in the tooltip and the menu, plus "show log" and "quit".
//! Runs on its own thread, asleep in GetMessage until the user clicks it.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW, GetCursorPos,
    GetMessageW, GetSystemMetrics, LoadIconW, LoadImageW, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow,
    TrackPopupMenu, TranslateMessage, HICON, IDI_APPLICATION, IMAGE_ICON, LR_SHARED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, SW_SHOWNORMAL, TPM_NONOTIFY,
    SM_CXSMICON, SM_CYSMICON, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};

const WM_TRAY: u32 = WM_APP + 1;
const ID_LOG: usize = 1;
const ID_QUIT: usize = 2;

struct State {
    hwnd: usize, // HWND is !Send; the raw value is fine to share
    phone: String,
    adb: String,
}

static STATE: Mutex<State> = Mutex::new(State { hwnd: 0, phone: String::new(), adb: String::new() });
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

pub fn spawn() {
    let _ = thread::Builder::new().name("tray".into()).stack_size(256 * 1024).spawn(run);
}

pub fn set_phone(text: &str) {
    update(|s| s.phone = text.to_string());
}

pub fn set_adb(text: &str) {
    update(|s| s.adb = text.to_string());
}

fn update(f: impl FnOnce(&mut State)) {
    let (hwnd, tip) = {
        let mut s = STATE.lock().unwrap();
        f(&mut s);
        (s.hwnd, tooltip(&s))
    };
    // Outside the lock: Shell_NotifyIcon talks to Explorer and may take a moment.
    if hwnd != 0 {
        notify(NIM_MODIFY, HWND(hwnd as _), &tip);
    }
}

fn tooltip(s: &State) -> String {
    format!("Phone Deck {}\n{}\n{}", crate::VERSION, s.phone, s.adb)
}

/// The exe's own icon (resource 1, see build.rs) in the tray's size.
fn icon() -> HICON {
    unsafe {
        let (w, h) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        GetModuleHandleW(None)
            .and_then(|exe| LoadImageW(Some(exe.into()), PCWSTR(1 as *const u16), IMAGE_ICON, w, h, LR_SHARED))
            .map(|h| HICON(h.0))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
    }
}

fn notify(op: NOTIFY_ICON_MESSAGE, hwnd: HWND, tip: &str) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon(),
        ..Default::default()
    };
    for (dst, src) in nid.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
        *dst = src;
    }
    unsafe {
        let _ = Shell_NotifyIconW(op, &nid);
    }
}

fn run() {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = w!("PhoneDeckTray");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: module.into(),
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            log!("tray: RegisterClass failed");
            return;
        }
        // Explorer broadcasts this after it restarts; the icon has to be added again.
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);

        // A hidden top-level window (not message-only, so it gets the broadcast above).
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Phone Deck"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                log!("tray: CreateWindow failed: {e}");
                return;
            }
        };
        let tip = {
            let mut s = STATE.lock().unwrap();
            s.hwnd = hwnd.0 as usize;
            tooltip(&s)
        };
        notify(NIM_ADD, hwnd, &tip);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TRAY {
        let event = (lp.0 & 0xFFFF) as u32;
        if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
            show_menu(hwnd);
        }
        return LRESULT(0);
    }
    if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::Relaxed) {
        let tip = tooltip(&STATE.lock().unwrap());
        notify(NIM_ADD, hwnd, &tip);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe fn show_menu(hwnd: HWND) {
    let (phone, adb) = {
        let s = STATE.lock().unwrap();
        (s.phone.clone(), s.adb.clone())
    };
    let Ok(menu) = CreatePopupMenu() else { return };
    let title = format!("Phone Deck {}", crate::VERSION);
    for (flags, id, text) in [
        (MF_STRING | MF_GRAYED, 0, title.as_str()),
        (MF_STRING | MF_GRAYED, 0, phone.as_str()),
        (MF_STRING | MF_GRAYED, 0, adb.as_str()),
        (MF_SEPARATOR, 0, ""),
        (MF_STRING, ID_LOG, "Pokaż log"),
        (MF_STRING, ID_QUIT, "Zakończ"),
    ] {
        let h = HSTRING::from(text);
        let _ = AppendMenuW(menu, flags, id, if text.is_empty() { PCWSTR::null() } else { PCWSTR(h.as_ptr()) });
    }
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    // Without this the menu does not close when the user clicks elsewhere.
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, pt.x, pt.y, Some(0), hwnd, None);
    let _ = DestroyMenu(menu);

    match cmd.0 as usize {
        ID_LOG => {
            if let Some(path) = crate::logging::log_path() {
                let file = HSTRING::from(path.as_os_str());
                ShellExecuteW(None, w!("open"), &file, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
            }
        }
        ID_QUIT => {
            log!("quit from tray");
            notify(NIM_DELETE, hwnd, "");
            std::process::exit(0);
        }
        _ => {}
    }
}
