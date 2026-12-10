//! Puts text on the PC clipboard (for notification actions).

use std::thread;
use std::time::Duration;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;

/// Copies `text`. With `private`, Windows is also told to keep it out of the
/// clipboard history (Win+V) and the cloud clipboard: for one-time codes.
pub fn set_text(text: &str, private: bool) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        // Another app may hold the clipboard for a moment.
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
        if !opened {
            return Err("schowek PC jest zajęty przez inną aplikację".into());
        }
        let result = (|| {
            EmptyClipboard().map_err(|e| format!("nie można wyczyścić schowka: {e}"))?;
            put(CF_UNICODETEXT.0 as u32, bytes_of(&wide))?;
            if private {
                // Documented opt-out formats: a DWORD 0 under each name.
                for name in [w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard")] {
                    let format = RegisterClipboardFormatW(name);
                    if format != 0 {
                        put(format, &0u32.to_le_bytes())?;
                    }
                }
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

fn bytes_of(wide: &[u16]) -> &[u8] {
    // SAFETY: u16 has no padding; the slice covers exactly the same memory.
    unsafe { std::slice::from_raw_parts(wide.as_ptr().cast(), std::mem::size_of_val(wide)) }
}

/// Hands one clipboard format to Windows. Caller has the clipboard open.
unsafe fn put(format: u32, data: &[u8]) -> Result<(), String> {
    let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, data.len()).map_err(|e| format!("brak pamięci: {e}"))?;
    let p = GlobalLock(mem) as *mut u8;
    if p.is_null() {
        let _ = GlobalFree(Some(mem));
        return Err("nie można zablokować pamięci schowka".into());
    }
    std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
    let _ = GlobalUnlock(mem); // reports "error" when the lock count reaches 0; that is success
    if let Err(e) = SetClipboardData(format, Some(HANDLE(mem.0))) {
        let _ = GlobalFree(Some(mem));
        return Err(format!("nie można ustawić schowka: {e}"));
    }
    Ok(()) // Windows owns `mem` now
}
