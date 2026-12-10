//! Tiny logger: timestamped lines to stderr (if there is one) and to
//! %LOCALAPPDATA%\PhoneDeck\agent.log, which is truncated once it passes 1 MB.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_LOG: u64 = 1 << 20;

static FILE: Mutex<Option<File>> = Mutex::new(None);

macro_rules! log {
    ($($t:tt)*) => { $crate::logging::write(format_args!($($t)*)) };
}

/// Folder for the installed agent and its log.
pub fn app_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("PhoneDeck"))
}

pub fn log_path() -> Option<PathBuf> {
    Some(app_dir()?.join("agent.log"))
}

pub fn init() {
    let Some(path) = log_path() else { return };
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let too_big = std::fs::metadata(&path).map_or(false, |m| m.len() > MAX_LOG);
    let file = OpenOptions::new()
        .create(true)
        .append(!too_big)
        .write(true)
        .truncate(too_big)
        .open(&path);
    match file {
        Ok(f) => *FILE.lock().unwrap() = Some(f),
        Err(e) => eprintln!("deck-agent: cannot open log {}: {e}", path.display()),
    }
}

pub fn write(args: std::fmt::Arguments) {
    let t = unsafe { GetLocalTime() };
    let line = format!("{:02}:{:02}:{:02} {args}\n", t.wHour, t.wMinute, t.wSecond);
    // In the windowless build there is no stderr; Rust silently drops the write.
    eprint!("deck-agent {line}");
    if let Some(f) = FILE.lock().unwrap().as_mut() {
        if let Err(e) = f.write_all(line.as_bytes()) {
            eprintln!("deck-agent: log write failed: {e}");
        }
    }
}
