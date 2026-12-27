//! Tiny logger: timestamped lines to stderr (if there is one) and to
//! %LOCALAPPDATA%\PhoneDeck\agent.log. Past 1 MB the file becomes agent.old.log
//! and a new one starts, so the two never take more than about 2 MB.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_LOG: u64 = 1 << 20;

struct Log {
    file: File,
    size: u64,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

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
    *LOG.lock().unwrap() = open();
    log!("Phone Deck agent {}", crate::VERSION);
}

/// The log to append to; a full one is set aside first.
fn open() -> Option<Log> {
    let path = log_path()?;
    let _ = std::fs::create_dir_all(path.parent()?);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG) {
        let _ = std::fs::rename(&path, path.with_file_name("agent.old.log"));
    }
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => {
            let size = file.metadata().map_or(0, |m| m.len());
            Some(Log { file, size })
        }
        Err(e) => {
            eprintln!("deck-agent: cannot open log {}: {e}", path.display());
            None
        }
    }
}

pub fn write(args: std::fmt::Arguments) {
    let t = unsafe { GetLocalTime() };
    let line = format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02} {args}\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    // In the windowless build there is no stderr; Rust silently drops the write.
    eprint!("deck-agent {line}");
    let mut log = LOG.lock().unwrap();
    if log.as_ref().is_some_and(|l| l.size > MAX_LOG) {
        *log = None; // closed before it is renamed
        *log = open();
    }
    if let Some(l) = log.as_mut() {
        match l.file.write_all(line.as_bytes()) {
            Ok(()) => l.size += line.len() as u64,
            Err(e) => eprintln!("deck-agent: log write failed: {e}"),
        }
    }
}
