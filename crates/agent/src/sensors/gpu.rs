//! NVIDIA GPU via NVML (nvml.dll ships with the driver). No driver of our own,
//! unlike LibreHardwareMonitor/WinRing0. AMD (ADLX) and Intel can come later.
//!
//! Every NVML call goes down to the kernel driver, so this is the most
//! expensive sensor. Values are read in tiers:
//! - each sample: load, power (they move fast and matter most)
//! - every 1 s:   clock, VRAM used
//! - every 2 s:   temperature, fan (thermal inertia)
//! - once:        VRAM total
//!
//! `Nvml` is owned (not leaked), so dropping the sensor calls nvmlShutdown and
//! unloads nvml.dll: ~23 MB that an idle agent does not need.

use super::{Catalog, Every, Sensor};
use deck_proto::Unit;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use nvml_wrapper::{Device, Nvml};
use nvml_wrapper_sys::bindings::nvmlDevice_t;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MIB: u64 = 1024 * 1024;

pub struct Gpu {
    // Declared before `nvml`: the handle must not outlive the library.
    handle: nvmlDevice_t,
    nvml: Nvml,
    name: String,
    total_mib: i64,
    medium: Every,
    slow: Every,
    load: u16,
    mem_used: u16,
    mem_total: u16,
    temp: u16,
    power: u16,
    clock: u16,
    fan: u16,
}

impl Gpu {
    pub fn new(cat: &mut Catalog) -> Option<Self> {
        // System32\nvml.dll is a shim that loads the real DLL from the DriverStore
        // and never unloads it. Loading the real one directly lets it go on drop.
        let nvml = driver_store_nvml()
            .and_then(|p| Nvml::builder().lib_path(p.as_os_str()).init().ok())
            .or_else(|| Nvml::init().ok())?;
        let (handle, name, total_mib) = {
            let dev = nvml.device_by_index(0).ok()?;
            let name = format!("gpu ({})", dev.name().unwrap_or_else(|_| "NVIDIA".into()));
            let total = dev.memory_info().map_or(0, |m| (m.total / MIB) as i64);
            (unsafe { dev.handle() }, name, total)
        };
        Some(Self {
            handle,
            nvml,
            name,
            total_mib,
            medium: Every::new(Duration::from_secs(1)),
            slow: Every::new(Duration::from_secs(2)),
            load: cat.add("gpu.load", Unit::Percent, 10),
            mem_used: cat.add("gpu.mem.used", Unit::MiB, 1),
            mem_total: cat.add("gpu.mem.total", Unit::MiB, 1),
            temp: cat.add("gpu.temp", Unit::Celsius, 1),
            power: cat.add("gpu.power", Unit::Watt, 10),
            clock: cat.add("gpu.clock", Unit::MHz, 1),
            fan: cat.add("gpu.fan", Unit::Percent, 10),
        })
    }
}

/// Newest `nvml.dll` of the installed NVIDIA display driver package.
fn driver_store_nvml() -> Option<PathBuf> {
    let repo = Path::new(&std::env::var_os("SystemRoot")?).join(r"System32\DriverStore\FileRepository");
    std::fs::read_dir(repo)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("nv_dispi.inf_amd64_"))
        .map(|e| e.path().join("nvml.dll"))
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}

impl Sensor for Gpu {
    fn name(&self) -> &str {
        &self.name
    }

    fn sample(&mut self, now: Instant, _dt: f64, out: &mut [i64]) {
        // SAFETY: the handle came from this `nvml`, which is still initialized.
        let d = unsafe { Device::new(self.handle, &self.nvml) };

        if let Ok(u) = d.utilization_rates() {
            out[self.load as usize] = u.gpu as i64 * 10;
        }
        if let Ok(mw) = d.power_usage() {
            out[self.power as usize] = mw as i64 / 100;
        }
        out[self.mem_total as usize] = self.total_mib;

        if self.medium.due(now) {
            if let Ok(c) = d.clock_info(Clock::Graphics) {
                out[self.clock as usize] = c as i64;
            }
            if let Ok(m) = d.memory_info() {
                out[self.mem_used as usize] = (m.used / MIB) as i64;
            }
        }
        if self.slow.due(now) {
            if let Ok(t) = d.temperature(TemperatureSensor::Gpu) {
                out[self.temp as usize] = t as i64;
            }
            if let Ok(f) = d.fan_speed(0) {
                out[self.fan as usize] = f as i64 * 10;
            }
        }
    }
}
