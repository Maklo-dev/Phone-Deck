//! Fallback disk sensor via PDH, used when IOCTL_DISK_PERFORMANCE is unavailable.

use super::{Catalog, Sensor};
use deck_proto::Unit;
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
};

pub struct DiskPdh {
    query: PDH_HQUERY,
    read: PDH_HCOUNTER,
    write: PDH_HCOUNTER,
    idle: PDH_HCOUNTER,
    read_id: u16,
    write_id: u16,
    busy_id: u16,
}

impl DiskPdh {
    pub fn new(cat: &mut Catalog) -> Option<Self> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let add = |path: PCWSTR| {
                let mut c = PDH_HCOUNTER::default();
                (PdhAddEnglishCounterW(query, path, 0, &mut c) == 0).then_some(c)
            };
            let (Some(read), Some(write), Some(idle)) = (
                add(w!("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec")),
                add(w!("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec")),
                add(w!("\\PhysicalDisk(_Total)\\% Idle Time")),
            ) else {
                PdhCloseQuery(query);
                return None;
            };
            Some(Self {
                query,
                read,
                write,
                idle,
                read_id: cat.add("disk.read", Unit::KiBps, 1),
                write_id: cat.add("disk.write", Unit::KiBps, 1),
                busy_id: cat.add("disk.busy", Unit::Percent, 10),
            })
        }
    }
}

impl Sensor for DiskPdh {
    fn name(&self) -> &str {
        "disk (pdh)"
    }

    fn prime(&mut self) {
        unsafe { PdhCollectQueryData(self.query) };
    }

    fn sample(&mut self, _now: Instant, _dt: f64, out: &mut [i64]) {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return;
            }
        }
        if let Some(v) = value(self.read) {
            out[self.read_id as usize] = (v / 1024.0) as i64;
        }
        if let Some(v) = value(self.write) {
            out[self.write_id as usize] = (v / 1024.0) as i64;
        }
        if let Some(v) = value(self.idle) {
            out[self.busy_id as usize] = ((100.0 - v.min(100.0)) * 10.0) as i64;
        }
    }
}

fn value(c: PDH_HCOUNTER) -> Option<f64> {
    let mut v = PDH_FMT_COUNTERVALUE::default();
    let ok = unsafe { PdhGetFormattedCounterValue(c, PDH_FMT_DOUBLE, None, &mut v) } == 0;
    ok.then(|| unsafe { v.Anonymous.doubleValue })
}

impl Drop for DiskPdh {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}
