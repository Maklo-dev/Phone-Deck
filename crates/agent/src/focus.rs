//! Apps' windows: which app is in front, bringing an app's window to the front
//! for its own shortcuts, and telling the phone which deck section belongs to
//! the app in front, so the right tab opens by itself. Windows calls back on
//! every change of the front window; nothing is polled.

use deck_proto::{write_msg, ServerMsg};
use std::cell::RefCell;
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetMessageW, GetWindow, GetWindowLongW, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, PeekMessageW, PostThreadMessageW, SetForegroundWindow,
    ShowWindow, EVENT_SYSTEM_FOREGROUND, GWL_EXSTYLE, GW_OWNER, MSG, PM_NOREMOVE, SW_RESTORE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_QUIT, WS_EX_TOOLWINDOW,
};

/// "C:\...\Discord.exe" -> "discord": how sections name their apps.
pub fn process_stem(pid: u32) -> Option<String> {
    let path = unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return None;
        }
        String::from_utf16_lossy(&buf[..len as usize])
    };
    Some(Path::new(&path).file_stem()?.to_str()?.to_lowercase())
}

fn window_stem(hwnd: HWND) -> Option<String> {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        None
    } else {
        process_stem(pid)
    }
}

/// The app's main window that was in front most recently: EnumWindows walks
/// from the top of the Z-order down. Hidden, owned and tool windows are skipped.
pub(crate) fn find_window(apps: &[String]) -> Option<HWND> {
    struct Search<'a> {
        apps: &'a [String],
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        let s = &mut *(lp.0 as *mut Search);
        let main = IsWindowVisible(hwnd).as_bool()
            && GetWindow(hwnd, GW_OWNER).map_or(true, |o| o.is_invalid())
            && (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0) == 0
            && GetWindowTextLengthW(hwnd) > 0;
        if main && window_stem(hwnd).is_some_and(|stem| s.apps.contains(&stem)) {
            s.found = Some(hwnd);
            return BOOL(0); // stop
        }
        BOOL(1)
    }
    let mut s = Search { apps, found: None };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut s as *mut Search as isize));
    }
    s.found
}

const VK_MENU: u16 = 0x12;
/// Assigned to nothing: tapped while Alt is held, it keeps Alt's release from opening a menu bar.
const VK_MASK: u16 = 0xE8;

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Brings the app's window to the front for its own shortcuts. Windows lets a
/// background process do that only while a key is held, so Alt is held for
/// the switch, with an unassigned key tapped meanwhile: Alt pressed and
/// released on its own would open the menu bar of the window that gets it.
pub fn bring_to_front(name: &str, apps: &[String]) -> Result<(), String> {
    let hwnd = find_window(apps).ok_or_else(|| format!("{name}: nie ma otwartego okna"))?;
    unsafe {
        if GetForegroundWindow() == hwnd {
            return Ok(());
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let size = std::mem::size_of::<INPUT>() as i32;
        SendInput(&[key(VK_MENU, false), key(VK_MASK, false), key(VK_MASK, true)], size);
        let _ = SetForegroundWindow(hwnd);
        SendInput(&[key(VK_MENU, true)], size);
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(600) {
        if unsafe { GetForegroundWindow() } == hwnd {
            thread::sleep(Duration::from_millis(80)); // let it take the keyboard focus before the keys come
            return Ok(());
        }
        thread::sleep(Duration::from_millis(20));
    }
    Err(format!("{name}: Windows nie pozwolił wysunąć okna"))
}

/// Follows the app in front for one phone session and reports its deck section.
pub struct Watch {
    thread_id: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // The thread may still be starting: wait until its message queue exists.
        for _ in 0..100 {
            let id = self.thread_id.load(Ordering::Acquire);
            if id != 0 {
                unsafe {
                    let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
                }
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Follow {
    out: Arc<Mutex<TcpStream>>,
    sections: Vec<Vec<String>>,
    told: Option<Option<u16>>,
}

thread_local! {
    /// The hook calls back on the thread that set it, with no way to pass state along.
    static FOLLOW: RefCell<Option<Follow>> = const { RefCell::new(None) };
}

/// `sections`: the apps of each deck section, in order (the general one has none).
pub fn watch(out: Arc<Mutex<TcpStream>>, sections: Vec<Vec<String>>) -> Watch {
    let thread_id = Arc::new(AtomicU32::new(0));
    let ready = thread_id.clone();
    let thread = thread::Builder::new()
        .name("foreground".into())
        .spawn(move || unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); // creates this thread's message queue
            FOLLOW.with(|f| *f.borrow_mut() = Some(Follow { out, sections, told: None }));
            let hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            ready.store(GetCurrentThreadId(), Ordering::Release);
            report(GetForegroundWindow());
            // Out-of-context hooks are called from inside GetMessage; WM_QUIT ends the loop.
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
            if !hook.is_invalid() {
                let _ = UnhookWinEvent(hook);
            }
            FOLLOW.with(|f| *f.borrow_mut() = None);
        })
        .ok();
    Watch { thread_id, thread }
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    report(hwnd);
}

/// Tells the phone the section of the app owning `hwnd`, when it differs from the last one.
fn report(hwnd: HWND) {
    let stem = window_stem(hwnd);
    FOLLOW.with(|f| {
        let mut f = f.borrow_mut();
        let Some(f) = f.as_mut() else { return };
        let section =
            stem.and_then(|s| f.sections.iter().position(|apps| apps.contains(&s))).map(|i| i as u16);
        if f.told == Some(section) {
            return;
        }
        f.told = Some(section);
        let _ = write_msg(&mut *f.out.lock().unwrap(), &ServerMsg::ActiveSection(section), &mut Vec::new());
    });
}
