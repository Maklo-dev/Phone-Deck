//! Network throughput summed over physical adapters.
//! Adapters are enumerated rarely (GetIfTable2 is expensive); each sample only
//! calls GetIfEntry2 for the handful of interfaces we care about.

use super::{Catalog, Every, Sensor};
use deck_proto::Unit;
use std::time::{Duration, Instant};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfEntry2, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2,
};

const IF_OPER_STATUS_UP: i32 = 1;
const FLAG_HARDWARE: u8 = 0x1;
const FLAG_FILTER: u8 = 0x2;

pub struct Net {
    rx_id: u16,
    tx_id: u16,
    ifaces: Vec<u32>,
    rescan: Every,
    prev: Option<(u64, u64)>,
}

impl Net {
    pub fn new(cat: &mut Catalog) -> Self {
        let mut rescan = Every::new(Duration::from_secs(60));
        rescan.due(Instant::now()); // scan() below counts as the first one
        Self {
            rx_id: cat.add("net.rx", Unit::KiBps, 1),
            tx_id: cat.add("net.tx", Unit::KiBps, 1),
            ifaces: scan(),
            rescan,
            prev: None,
        }
    }
}

impl Sensor for Net {
    fn name(&self) -> &str {
        "net"
    }

    fn prime(&mut self) {
        self.prev = Some(self.totals());
    }

    fn sample(&mut self, now: Instant, dt: f64, out: &mut [i64]) {
        if self.rescan.due(now) {
            let fresh = scan();
            if fresh != self.ifaces {
                self.ifaces = fresh;
                self.prev = None; // counters of a different set: restart the delta
            }
        }
        let now = self.totals();
        if let (Some((prx, ptx)), true) = (self.prev, dt > 0.0) {
            out[self.rx_id as usize] = (now.0.saturating_sub(prx) as f64 / dt / 1024.0) as i64;
            out[self.tx_id as usize] = (now.1.saturating_sub(ptx) as f64 / dt / 1024.0) as i64;
        }
        self.prev = Some(now);
    }
}

impl Net {
    fn totals(&self) -> (u64, u64) {
        let (mut rx, mut tx) = (0, 0);
        for &idx in &self.ifaces {
            let mut row = MIB_IF_ROW2 { InterfaceIndex: idx, ..Default::default() };
            if unsafe { GetIfEntry2(&mut row) }.is_ok() {
                rx += row.InOctets;
                tx += row.OutOctets;
            }
        }
        (rx, tx)
    }
}

/// Physical, up, non-filter interfaces (filter drivers would double count).
fn scan() -> Vec<u32> {
    let mut out = Vec::new();
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table).is_err() || table.is_null() {
            return out;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        for r in rows {
            let flags = r.InterfaceAndOperStatusFlags._bitfield;
            if flags & FLAG_HARDWARE != 0 && flags & FLAG_FILTER == 0 && r.OperStatus.0 == IF_OPER_STATUS_UP {
                out.push(r.InterfaceIndex);
            }
        }
        FreeMibTable(table.cast());
    }
    out.sort_unstable();
    out
}
