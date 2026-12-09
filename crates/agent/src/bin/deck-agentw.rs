//! Windowless build: what autostart runs. No console window ever appears;
//! status lives in the tray icon, logs in %LOCALAPPDATA%\PhoneDeck\agent.log.

#![windows_subsystem = "windows"]

fn main() {
    std::process::exit(deck_agent::run());
}
