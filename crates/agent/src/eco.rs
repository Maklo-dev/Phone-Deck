//! Make the agent as cheap as possible for the PC.
//!
//! EcoQoS tells the scheduler this process is not latency sensitive. On hybrid
//! CPUs (Intel 12th gen and newer) Thread Director then prefers E-cores, and the
//! CPU may stay in lower clocks while running our code.

use std::ffi::c_void;
use windows::Win32::Foundation::{SetHandleInformation, HANDLE_FLAGS, HANDLE_FLAG_INHERIT};
use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::WindowsProgramming::QueryThreadCycleTime;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, ProcessPowerThrottling, SetPriorityClass, SetProcessInformation,
    BELOW_NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_STATE,
};

const THROTTLE_VERSION: u32 = 1;
const THROTTLE_EXECUTION_SPEED: u32 = 0x1;
const THROTTLE_IGNORE_TIMER_RESOLUTION: u32 = 0x4;

pub fn enable() {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: THROTTLE_VERSION,
        ControlMask: THROTTLE_EXECUTION_SPEED | THROTTLE_IGNORE_TIMER_RESOLUTION,
        StateMask: THROTTLE_EXECUTION_SPEED | THROTTLE_IGNORE_TIMER_RESOLUTION,
    };
    unsafe {
        let proc = GetCurrentProcess();
        if let Err(e) = SetProcessInformation(
            proc,
            ProcessPowerThrottling,
            &state as *const _ as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        ) {
            eprintln!("deck-agent: EcoQoS unavailable: {e}");
        }
        // Below normal, not idle: under 100% game load we still want readings to arrive.
        let _ = SetPriorityClass(proc, BELOW_NORMAL_PRIORITY_CLASS);
    }
}

/// Stops child processes (the agent started by `--install`, `adb start-server`
/// and the adb server it forks) from inheriting our stdin/stdout/stderr.
/// Windows hands every inheritable handle to children, whatever `Stdio` says;
/// an inherited pipe keeps the caller's pipeline (`... | Select-Object`) open forever.
pub fn no_inherit_std_handles() {
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        unsafe {
            if let Ok(h) = GetStdHandle(which) {
                if !h.is_invalid() && !h.0.is_null() {
                    let _ = SetHandleInformation(h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
                }
            }
        }
    }
}

/// CPU cycles the current thread has really executed (excludes waiting).
pub fn thread_cycles() -> u64 {
    let mut c = 0u64;
    unsafe {
        let _ = QueryThreadCycleTime(GetCurrentThread(), &mut c);
    }
    c
}

/// Hand our resident pages back to Windows once the phone is gone.
pub fn trim_memory() {
    unsafe {
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}
