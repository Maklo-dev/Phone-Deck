//! Per-core CPU load straight from the kernel (NtQuerySystemInformation).
//! One syscall per sample for all cores, no WMI, no PDH.

use super::{Catalog, Sensor};
use deck_proto::Unit;
use std::ffi::c_void;
use std::time::Instant;

const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION: u32 = 8;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CoreTimes {
    idle: i64,
    kernel: i64, // includes idle
    user: i64,
    dpc: i64,
    interrupt: i64,
    interrupt_count: u32,
    _pad: u32,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut c_void, len: u32, ret_len: *mut u32) -> i32;
}

pub struct Cpu {
    prev: Vec<CoreTimes>,
    cur: Vec<CoreTimes>,
    total_id: u16,
    core_ids: Vec<u16>,
}

impl Cpu {
    pub fn new(cat: &mut Catalog) -> Self {
        let mut buf = vec![CoreTimes::default(); 256];
        let n = query(&mut buf);
        buf.truncate(n);
        let total_id = cat.add("cpu.load", Unit::Percent, 10);
        let core_ids = (0..n).map(|i| cat.add(format!("cpu.core{i}.load"), Unit::Percent, 10)).collect();
        Self { prev: buf.clone(), cur: buf, total_id, core_ids }
    }
}

impl Sensor for Cpu {
    fn name(&self) -> &str {
        "cpu"
    }

    fn prime(&mut self) {
        query(&mut self.prev);
    }

    fn sample(&mut self, _now: Instant, _dt: f64, out: &mut [i64]) {
        query(&mut self.cur);
        let (mut busy_sum, mut total_sum) = (0i64, 0i64);
        for ((p, c), &id) in self.prev.iter().zip(&self.cur).zip(&self.core_ids) {
            let idle = c.idle - p.idle;
            let total = (c.kernel - p.kernel) + (c.user - p.user);
            let busy = (total - idle).max(0);
            out[id as usize] = permille(busy, total);
            busy_sum += busy;
            total_sum += total;
        }
        out[self.total_id as usize] = permille(busy_sum, total_sum);
        std::mem::swap(&mut self.prev, &mut self.cur);
    }
}

fn permille(part: i64, whole: i64) -> i64 {
    if whole <= 0 { 0 } else { (part * 1000 / whole).clamp(0, 1000) }
}

fn query(buf: &mut [CoreTimes]) -> usize {
    let mut ret = 0u32;
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION,
            buf.as_mut_ptr().cast(),
            std::mem::size_of_val(buf) as u32,
            &mut ret,
        )
    };
    if status < 0 {
        return 0;
    }
    ret as usize / std::mem::size_of::<CoreTimes>()
}
