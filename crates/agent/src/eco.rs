//! Make the agent as cheap as possible for the PC.
//!
//! EcoQoS tells the scheduler this process is not latency sensitive. On hybrid
//! CPUs (Intel 12th gen and newer) Thread Director then prefers E-cores, and the
//! CPU may stay in lower clocks while running our code.

use std::ffi::c_void;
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
