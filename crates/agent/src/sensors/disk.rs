//! Disk throughput straight from the partition manager (IOCTL_DISK_PERFORMANCE),
//! the same source PDH reads, minus the PDH layers. One ioctl per physical disk.
//! Opening a disk with zero access rights is enough, so no admin is needed.

use super::{Catalog, Sensor};
use deck_proto::Unit;
use std::ffi::c_void;
use std::time::Instant;
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Ioctl::{DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE};
use windows::Win32::System::IO::DeviceIoControl;

const MAX_DISKS: u32 = 32;

struct Drive {
    handle: HANDLE,
    prev: Option<DISK_PERFORMANCE>,
}

pub struct Disk {
    drives: Vec<Drive>,
    read_id: u16,
    write_id: u16,
    busy_id: u16,
}

impl Disk {
    pub fn new(cat: &mut Catalog) -> Option<Self> {
        let drives: Vec<Drive> = (0..MAX_DISKS)
            .filter_map(|i| {
                let path = HSTRING::from(format!("\\\\.\\PhysicalDrive{i}"));
                let handle = unsafe {
                    CreateFileW(
                        &path,
                        0,
                        FILE_SHARE_READ | FILE_SHARE_WRITE,
                        None,
                        OPEN_EXISTING,
                        FILE_FLAGS_AND_ATTRIBUTES(0),
                        None,
                    )
                }
                .ok()?;
                if query(handle).is_none() {
                    unsafe { let _ = CloseHandle(handle); }
                    return None;
                }
                Some(Drive { handle, prev: None })
            })
            .collect();
        if drives.is_empty() {
            return None;
        }
        Some(Self {
            drives,
            read_id: cat.add("disk.read", Unit::KiBps, 1),
            write_id: cat.add("disk.write", Unit::KiBps, 1),
            busy_id: cat.add("disk.busy", Unit::Percent, 10),
        })
    }
}

impl Sensor for Disk {
    fn name(&self) -> &str {
        "disk"
    }

    fn prime(&mut self) {
        for d in &mut self.drives {
            d.prev = query(d.handle);
        }
    }

    fn sample(&mut self, _now: Instant, dt: f64, out: &mut [i64]) {
        let (mut read, mut write, mut busy_max) = (0i64, 0i64, 0i64);
        for d in &mut self.drives {
            let Some(cur) = query(d.handle) else { continue };
            if let Some(p) = d.prev {
                read += cur.BytesRead - p.BytesRead;
                write += cur.BytesWritten - p.BytesWritten;
                // IdleTime and QueryTime are both in 100 ns units.
                let span = cur.QueryTime - p.QueryTime;
                let idle = cur.IdleTime - p.IdleTime;
                if span > 0 {
                    busy_max = busy_max.max(((span - idle).max(0) * 1000 / span).min(1000));
                }
            }
            d.prev = Some(cur);
        }
        if dt > 0.0 {
            out[self.read_id as usize] = (read.max(0) as f64 / dt / 1024.0) as i64;
            out[self.write_id as usize] = (write.max(0) as f64 / dt / 1024.0) as i64;
        }
        // The busiest disk, not the average: one pegged drive is what you want to see.
        out[self.busy_id as usize] = busy_max;
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        for d in &self.drives {
            unsafe { let _ = CloseHandle(d.handle); }
        }
    }
}

fn query(h: HANDLE) -> Option<DISK_PERFORMANCE> {
    let mut perf = DISK_PERFORMANCE::default();
    let mut ret = 0u32;
    unsafe {
        DeviceIoControl(
            h,
            IOCTL_DISK_PERFORMANCE,
            None,
            0,
            Some(&mut perf as *mut _ as *mut c_void),
            std::mem::size_of::<DISK_PERFORMANCE>() as u32,
            Some(&mut ret),
            None,
        )
        .ok()?;
    }
    Some(perf)
}
