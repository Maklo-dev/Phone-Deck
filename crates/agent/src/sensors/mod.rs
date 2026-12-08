mod cpu;
mod disk;
mod disk_pdh;
mod gpu;
mod mem;
mod net;

use deck_proto::{MetricDesc, Unit};
use std::time::{Duration, Instant};

/// Metric registry: each sensor registers its metrics once when it is created
/// and gets back ids that index into the shared value slice.
#[derive(Default)]
pub struct Catalog {
    pub descs: Vec<MetricDesc>,
}

impl Catalog {
    pub fn add(&mut self, key: impl Into<String>, unit: Unit, scale: u16) -> u16 {
        let id = self.descs.len() as u16;
        self.descs.push(MetricDesc { id, key: key.into(), unit, scale });
        id
    }
}

pub trait Sensor {
    fn name(&self) -> &str;
    /// Take baseline readings for counters that are computed as deltas.
    fn prime(&mut self) {}
    fn sample(&mut self, now: Instant, dt_secs: f64, out: &mut [i64]);
}

/// Rate limiter for values that change slowly (temperatures, fans, totals).
pub struct Every {
    period: Duration,
    last: Option<Instant>,
}

impl Every {
    pub const fn new(period: Duration) -> Self {
        Self { period, last: None }
    }

    pub fn due(&mut self, now: Instant) -> bool {
        match self.last {
            Some(t) if now.duration_since(t) < self.period => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }
}

/// All sensors for one phone session. Created on connect, dropped on
/// disconnect, so an idle agent holds no driver libraries or handles.
pub struct Sensors {
    list: Vec<Box<dyn Sensor>>,
}

impl Sensors {
    pub fn new(cat: &mut Catalog) -> Self {
        let mut list: Vec<Box<dyn Sensor>> = vec![
            Box::new(cpu::Cpu::new(cat)),
            Box::new(mem::Mem::new(cat)),
            Box::new(net::Net::new(cat)),
        ];
        if let Some(d) = disk::Disk::new(cat) {
            list.push(Box::new(d));
        } else if let Some(d) = disk_pdh::DiskPdh::new(cat) {
            list.push(Box::new(d));
        }
        if let Some(g) = gpu::Gpu::new(cat) {
            list.push(Box::new(g));
        }
        Self { list }
    }

    pub fn describe(&self) -> String {
        self.list.iter().map(|s| s.name()).collect::<Vec<_>>().join(", ")
    }

    pub fn parts(&mut self) -> &mut [Box<dyn Sensor>] {
        &mut self.list
    }

    pub fn prime(&mut self) {
        self.list.iter_mut().for_each(|s| s.prime());
    }

    pub fn sample(&mut self, now: Instant, dt_secs: f64, out: &mut [i64]) {
        for s in &mut self.list {
            s.sample(now, dt_secs, out);
        }
    }
}
