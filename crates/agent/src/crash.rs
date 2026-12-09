//! Crash reporter for the windowless agent, which has no console to print to.
//! A vectored exception handler logs fatal-looking exceptions (access
//! violation, stack overflow) with a backtrace to agent.log, then lets Windows
//! continue as it would have. Function names need debug info
//! (CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none).

use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::System::Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS};

const ACCESS_VIOLATION: i32 = 0xC000_0005_u32 as i32;
const STACK_OVERFLOW: i32 = 0xC000_00FD_u32 as i32;
const CONTINUE_SEARCH: i32 = 0;

static REPORTED: AtomicBool = AtomicBool::new(false);

pub fn install() {
    unsafe {
        AddVectoredExceptionHandler(1, Some(handler));
    }
    std::panic::set_hook(Box::new(|info| {
        log!("PANIC: {info}\n{}", std::backtrace::Backtrace::force_capture());
    }));
}

unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    let rec = &*(*info).ExceptionRecord;
    let code = rec.ExceptionCode.0;
    if (code == ACCESS_VIOLATION || code == STACK_OVERFLOW) && !REPORTED.swap(true, Ordering::SeqCst) {
        let thread = std::thread::current();
        if code == STACK_OVERFLOW {
            // No stack left for a backtrace.
            log!("CRASH: stack overflow on thread {:?}", thread.name());
        } else {
            log!(
                "CRASH: access violation at {:?} on thread {:?}\n{}",
                rec.ExceptionAddress,
                thread.name(),
                std::backtrace::Backtrace::force_capture()
            );
        }
    }
    CONTINUE_SEARCH
}
