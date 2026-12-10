//! `--install` / `--uninstall`: autostart for the current user, no admin needed.
//!
//! The windowless exe is copied to %LOCALAPPDATA%\PhoneDeck first, so the
//! running agent never locks target\release and `cargo build` keeps working.

use crate::logging::app_dir;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use windows::core::w;
use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};

const RUN_KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE: windows::core::PCWSTR = w!("PhoneDeckAgent");
const DETACHED_PROCESS: u32 = 0x0000_0008;

pub fn install(adb: Option<&Path>) -> i32 {
    let Some(src) = std::env::current_exe().ok().map(|e| e.with_file_name("deck-agentw.exe")) else {
        return fail("cannot locate this executable");
    };
    if !src.is_file() {
        return fail(&format!("{} not found: build it with `cargo build --release`", src.display()));
    }
    let Some(data) = app_dir() else { return fail("LOCALAPPDATA is not set") };
    // The exe lives in its own subfolder: with package identity (packaging/), that
    // folder becomes the package's install location, which the agent may not write
    // to. Log and deck.toml stay one level up, in the writable data folder.
    let dir = data.join("app");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail(&format!("cannot create {}: {e}", dir.display()));
    }
    let dst = dir.join("deck-agentw.exe");
    let legacy = data.join("deck-agentw.exe");
    if legacy.exists() && std::fs::remove_file(&legacy).is_err() {
        return fail(&format!("{} is in use: quit the agent from the tray icon first", legacy.display()));
    }
    if let Err(e) = std::fs::copy(&src, &dst) {
        return fail(&format!(
            "cannot copy to {} ({e}). If the agent is running, quit it from the tray icon first.",
            dst.display()
        ));
    }

    let adb = adb.map(Path::to_path_buf).or_else(crate::adb::find_adb);
    let mut args: Vec<String> = Vec::new();
    if let Some(a) = &adb {
        args.push("--adb".into());
        args.push(a.display().to_string());
    }
    let command = std::iter::once(&dst.display().to_string())
        .chain(&args)
        .map(|a| format!("\"{a}\""))
        .collect::<Vec<_>>()
        .join(" ");

    let data: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
    let err = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
    };
    if err.is_err() {
        return fail(&format!("cannot write the autostart entry: {err:?}"));
    }

    println!("installed: {}", dst.display());
    println!("autostart: HKCU\\...\\Run\\PhoneDeckAgent = {command}");
    match &adb {
        Some(a) => println!("adb:       {}", a.display()),
        None => println!("adb:       not found; pass --adb PATH to --install, or `adb reverse` stays manual"),
    }
    // No inherited handles: the agent must not keep this terminal's pipes open.
    let started = Command::new(&dst)
        .args(&args)
        .creation_flags(DETACHED_PROCESS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        Ok(_) => println!("started: look for the Phone Deck icon in the tray"),
        Err(e) => println!("installed, but could not start it now: {e}"),
    }
    0
}

pub fn uninstall() -> i32 {
    let err = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE) };
    if err.is_err() {
        println!("no autostart entry to remove");
    } else {
        println!("autostart entry removed");
    }
    if let Some(dir) = app_dir() {
        println!("files stay in {} (quit the agent from the tray, then delete the folder)", dir.display());
    }
    0
}

fn fail(msg: &str) -> i32 {
    eprintln!("install failed: {msg}");
    1
}
