//! Keeps `adb reverse tcp:PORT tcp:PORT` alive without the user touching adb.
//!
//! Speaks the adb server's own protocol on 127.0.0.1:5037: `host:track-devices-l`
//! pushes a fresh device list on every change, so the watcher sleeps in a
//! blocking read (zero CPU) and only acts when a phone appears or reconnects.
//! The adb server forgets reverse rules whenever a device or the server itself
//! restarts; both show up here as a device turning `device` again.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const ADB_SERVER: ([u8; 4], u16) = ([127, 0, 0, 1], 5037);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// The phone app's package (android/app/build.gradle.kts).
const APP: &str = "dev.maklo.phonedeck";

/// adb.exe from DECK_ADB, ANDROID_HOME, ANDROID_SDK_ROOT, the Android Studio default, or PATH.
pub fn find_adb() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("DECK_ADB") {
        c.push(p.into());
    }
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(p) = std::env::var_os(var) {
            c.push(PathBuf::from(p).join(r"platform-tools\adb.exe"));
        }
    }
    if let Some(p) = std::env::var_os("LOCALAPPDATA") {
        c.push(PathBuf::from(p).join(r"Android\Sdk\platform-tools\adb.exe"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        c.extend(std::env::split_paths(&path).map(|d| d.join("adb.exe")));
    }
    c.into_iter().find(|p| p.is_file())
}

pub fn spawn_watcher(adb_exe: Option<PathBuf>, port: u16) {
    match &adb_exe {
        Some(p) => log!("adb: using {}", p.display()),
        None => log!("adb: adb.exe not found; will use an adb server if one is running"),
    }
    let _ = thread::Builder::new()
        .name("adb-watch".into())
        .stack_size(64 * 1024)
        .spawn(move || watch(adb_exe.as_deref(), port));
}

fn watch(adb_exe: Option<&Path>, port: u16) {
    let mut backoff = Duration::from_secs(1);
    let mut last_start: Option<Instant> = None;
    loop {
        match connect() {
            Ok(s) => {
                let since = Instant::now();
                match track(s, port) {
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => log!("adb: server stopped"),
                    Err(e) => log!("adb: {e} (is adb up to date?)"),
                    Ok(()) => {}
                }
                if since.elapsed() >= Duration::from_secs(5) {
                    backoff = Duration::from_secs(1);
                    continue; // it worked until now: reconnect (or restart the server) right away
                }
                // Turned away at once, e.g. by an adb too old for track-devices-l: wait
                // below, longer each time, instead of asking in a busy loop.
            }
            // On Windows a closed local port is only reported after ~2 s of SYN
            // retries; a live local server answers in well under 1 s, so a
            // timeout is as good as "refused": there is no server.
            Err(_) => {
                crate::tray::set_adb("adb: serwer nie działa");
                if let Some(exe) = adb_exe {
                    // Start right away, but never more than once per 10 s.
                    if last_start.map_or(true, |t| t.elapsed() >= Duration::from_secs(10)) {
                        log!("adb: server not running, starting it");
                        last_start = Some(Instant::now());
                        let ok = Command::new(exe)
                            .arg("start-server")
                            .creation_flags(CREATE_NO_WINDOW)
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .is_ok_and(|s| s.success());
                        if ok {
                            continue;
                        }
                        log!("adb: start-server failed");
                    }
                }
            }
        }
        thread::sleep(backoff);
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

/// Follows the device list until the server goes away.
fn track(mut s: TcpStream, port: u16) -> io::Result<()> {
    request(&mut s, "host:track-devices-l")?;
    log!("adb: watching devices");

    let mut known: HashMap<String, String> = HashMap::new();
    loop {
        let list = read_payload(&mut s)?; // blocks until something changes
        let mut now: HashMap<String, String> = HashMap::new();
        let mut summary = Vec::new();
        for line in list.lines() {
            let mut parts = line.split_whitespace();
            let (Some(serial), Some(state)) = (parts.next(), parts.next()) else { continue };
            let model = parts.find_map(|p| p.strip_prefix("model:")).unwrap_or(serial).replace('_', " ");
            if known.get(serial).map(String::as_str) != Some(state) {
                on_state(serial, state, &model, port);
            }
            summary.push(match state {
                "device" => format!("{model}"),
                "unauthorized" => format!("{model}: zezwól na debugowanie"),
                other => format!("{model}: {other}"),
            });
            now.insert(serial.to_string(), state.to_string());
        }
        for gone in known.keys().filter(|k| !now.contains_key(*k)) {
            log!("adb: {gone} disconnected");
        }
        crate::tray::set_adb(&if summary.is_empty() {
            "adb: brak telefonu".to_string()
        } else {
            format!("adb: {}", summary.join(", "))
        });
        known = now;
    }
}

fn on_state(serial: &str, state: &str, model: &str, port: u16) {
    match state {
        "device" => {
            // Right after a device appears the server may not route to it yet.
            for attempt in 1..=5 {
                match reverse(serial, port) {
                    Ok(()) => {
                        log!("adb: {model} ({serial}) ready, reverse tcp:{port} set");
                        return;
                    }
                    Err(e) if attempt == 5 => log!("adb: {model} ({serial}) reverse failed: {e}"),
                    Err(_) => thread::sleep(Duration::from_millis(400)),
                }
            }
        }
        "unauthorized" => log!("adb: {model} ({serial}) unauthorized: accept the USB debugging prompt on the phone"),
        other => log!("adb: {model} ({serial}) is {other}"),
    }
}

/// `adb -s SERIAL reverse tcp:PORT tcp:PORT`, spoken directly to the server.
fn reverse(serial: &str, port: u16) -> io::Result<()> {
    let mut s = connect()?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    request(&mut s, &format!("host:transport:{serial}"))?;
    request(&mut s, &format!("reverse:forward:tcp:{port};tcp:{port}"))?;
    status(&mut s) // the device's reverse service answers with its own status
}

/// Gives the pairing key (see auth.rs) to the Phone Deck app on every connected phone:
/// a broadcast to its `PairReceiver`, which takes it only from adb's shell. True if an
/// app took it. Needs only a running adb server, not the watcher above.
pub fn send_pairing_key(hex: &str) -> bool {
    let command = format!("am broadcast -n {APP}/.PairReceiver --es key {hex}");
    let mut taken = false;
    for serial in devices().unwrap_or_default() {
        match shell(&serial, &command) {
            // The receiver answers with result 1; without the app nobody answers (0).
            Ok(out) if out.contains("result=1") => {
                log!("pairing: {serial} has the key now");
                taken = true;
            }
            Ok(_) => log!("pairing: no Phone Deck app on {serial} took the key"),
            Err(e) => log!("pairing: cannot reach {serial} over adb: {e}"),
        }
    }
    taken
}

/// Serials of the phones that are connected and allow this PC.
fn devices() -> io::Result<Vec<String>> {
    let mut s = connect()?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    request(&mut s, "host:devices")?;
    let list = read_payload(&mut s)?;
    Ok(list
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(_, state)| state.trim() == "device")
        .map(|(serial, _)| serial.to_string())
        .collect())
}

/// `adb -s SERIAL shell COMMAND`: its output, once it has ended.
fn shell(serial: &str, command: &str) -> io::Result<String> {
    let mut s = connect()?;
    s.set_read_timeout(Some(Duration::from_secs(8)))?;
    request(&mut s, &format!("host:transport:{serial}"))?;
    request(&mut s, &format!("shell:{command}"))?;
    let mut out = Vec::new();
    s.read_to_end(&mut out)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn connect() -> io::Result<TcpStream> {
    let addr = SocketAddr::from(ADB_SERVER);
    TcpStream::connect_timeout(&addr, Duration::from_secs(1))
}

/// Sends `<4 hex digits length><service>` and expects OKAY.
fn request(s: &mut TcpStream, service: &str) -> io::Result<()> {
    s.write_all(format!("{:04x}{service}", service.len()).as_bytes())?;
    status(s)
}

fn status(s: &mut TcpStream) -> io::Result<()> {
    let mut st = [0u8; 4];
    s.read_exact(&mut st)?;
    match &st {
        b"OKAY" => Ok(()),
        b"FAIL" => Err(io::Error::other(read_payload(s).unwrap_or_else(|_| "FAIL".into()))),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "bad adb status")),
    }
}

fn read_payload(s: &mut TcpStream) -> io::Result<String> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len)?;
    let len = std::str::from_utf8(&len)
        .ok()
        .and_then(|h| usize::from_str_radix(h, 16).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad adb length"))?;
    let mut buf = vec![0u8; len];
    s.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}
