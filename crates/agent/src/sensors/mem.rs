use super::{Catalog, Sensor};
use deck_proto::Unit;
use std::time::Instant;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

const MIB: u64 = 1024 * 1024;

pub struct Mem {
    load: u16,
    used: u16,
    total: u16,
    commit: u16,
}

impl Mem {
    pub fn new(cat: &mut Catalog) -> Self {
        Self {
            load: cat.add("mem.load", Unit::Percent, 10),
            used: cat.add("mem.used", Unit::MiB, 1),
            total: cat.add("mem.total", Unit::MiB, 1),
            commit: cat.add("mem.commit", Unit::MiB, 1),
        }
    }
}

impl Sensor for Mem {
    fn name(&self) -> &str {
        "mem"
    }

    fn sample(&mut self, _now: Instant, _dt: f64, out: &mut [i64]) {
        let mut s = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if unsafe { GlobalMemoryStatusEx(&mut s) }.is_err() {
            return;
        }
        let used = s.ullTotalPhys - s.ullAvailPhys;
        out[self.load as usize] = (used * 1000 / s.ullTotalPhys.max(1)) as i64;
        out[self.used as usize] = (used / MIB) as i64;
        out[self.total as usize] = (s.ullTotalPhys / MIB) as i64;
        out[self.commit as usize] = ((s.ullTotalPageFile - s.ullAvailPageFile) / MIB) as i64;
    }
}
