//! Wake-on-LAN: which network adapter can wake this PC once it is off. Sent to
//! the phone at the start of every session (`ServerMsg::Wake`); the phone keeps
//! it and, when the PC is gone, sends that adapter a magic packet over Wi-Fi.
//! The agent itself never has to be awake for that.
//!
//! Only an adapter on the PCI bus (onboard or a PCIe card) can wake a PC that is
//! off. USB adapters, like the phone's own USB tethering, and virtual ones cannot,
//! so they are skipped even when they carry the default route.

use deck_proto::WakeTarget;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
use windows::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
    GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows::Win32::System::Power::{
    DevicePowerClose, DevicePowerEnumDevices, DevicePowerOpen, DEVICEPOWER_FILTER_DEVICES_PRESENT,
    DEVICEPOWER_FILTER_ON_NAME, DEVICEPOWER_FILTER_WAKEENABLED,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

const IF_TYPE_ETHERNET_CSMACD: u32 = 6;
const IF_TYPE_IEEE80211: u32 = 71;

struct Adapter {
    guid: String,
    description: String,
    mac: [u8; 6],
    ipv4: [u8; 4],
    prefix: u8,
    if_type: u32,
    metric: u32,
}

/// The adapter that would wake this PC: a PCI one that is up with an IPv4
/// gateway, wired before Wi-Fi, then the route Windows prefers. None if there is none.
pub fn target() -> Option<WakeTarget> {
    let best = adapters()
        .into_iter()
        .filter(|a| pnp_id(&a.guid).is_some_and(|id| id.starts_with("PCI\\")))
        .min_by_key(|a| (a.if_type != IF_TYPE_ETHERNET_CSMACD, a.metric))?;
    let armed = wake_enabled(&best.description);
    Some(WakeTarget {
        wired: best.if_type == IF_TYPE_ETHERNET_CSMACD,
        adapter: best.description,
        mac: best.mac,
        ipv4: best.ipv4,
        prefix: best.prefix,
        armed,
    })
}

/// One line for `deck-agent --wake`, and for the log without the whole MAC address
/// (`full` false): people paste logs into bug reports.
pub fn describe(t: &WakeTarget, full: bool) -> String {
    let [a, b, c, d] = t.ipv4;
    let mask = if t.prefix == 0 { 0 } else { u32::MAX << (32 - t.prefix.min(32) as u32) };
    let bcast = (u32::from_be_bytes(t.ipv4) | !mask).to_be_bytes();
    let mac: Vec<String> =
        t.mac.iter().enumerate().map(|(i, x)| if full || i < 3 { format!("{x:02x}") } else { "xx".into() }).collect();
    let mac = mac.join(":");
    let armed = match t.armed {
        Some(true) => "Windows lets it wake the PC",
        Some(false) => "Windows does NOT let it wake the PC (Device Manager > adapter > Power Management)",
        None => "wake permission unknown",
    };
    format!(
        "{} ({}), MAC {mac}, {a}.{b}.{c}.{d}/{} -> broadcast {}.{}.{}.{}; {armed}",
        t.adapter,
        if t.wired { "wired" } else { "Wi-Fi: rarely wakes a PC that is off" },
        t.prefix,
        bcast[0],
        bcast[1],
        bcast[2],
        bcast[3],
    )
}

/// Adapters that are up, have an IPv4 address, a gateway and a 6-byte MAC.
fn adapters() -> Vec<Adapter> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 * 1024u32;
    let mut buf: Vec<u64> = Vec::new(); // u64: the list needs 8-byte alignment
    for _ in 0..4 {
        buf.resize((size as usize).div_ceil(8), 0);
        let rc = unsafe { GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(buf.as_mut_ptr().cast()), &mut size) };
        if rc == ERROR_BUFFER_OVERFLOW.0 {
            continue; // `size` now holds what it needs
        }
        if rc != ERROR_SUCCESS.0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while let Some(a) = unsafe { p.as_ref() } {
            p = a.Next;
            if a.OperStatus != IfOperStatusUp || a.PhysicalAddressLength != 6 || a.FirstGatewayAddress.is_null() {
                continue;
            }
            if a.IfType != IF_TYPE_ETHERNET_CSMACD && a.IfType != IF_TYPE_IEEE80211 {
                continue;
            }
            let Some(unicast) = (unsafe { a.FirstUnicastAddress.as_ref() }) else { continue };
            // Only AF_INET was asked for, so every address is a SOCKADDR_IN.
            let sin = unsafe { &*(unicast.Address.lpSockaddr as *const SOCKADDR_IN) };
            let ip = unsafe { sin.sin_addr.S_un.S_un_b };
            let mut mac = [0u8; 6];
            mac.copy_from_slice(&a.PhysicalAddress[..6]);
            out.push(Adapter {
                guid: unsafe { a.AdapterName.to_string() }.unwrap_or_default(),
                description: unsafe { a.Description.to_string() }.unwrap_or_default(),
                mac,
                ipv4: [ip.s_b1, ip.s_b2, ip.s_b3, ip.s_b4],
                prefix: unicast.OnLinkPrefixLength,
                if_type: a.IfType,
                metric: a.Ipv4Metric,
            });
        }
        return out;
    }
    Vec::new()
}

/// Plug and Play id of an adapter: `PCI\VEN_8086&DEV_15F3…` for onboard and
/// PCIe ones, `USB\…` for USB ones, `ROOT\…` or `SWD\…` for virtual ones.
fn pnp_id(guid: &str) -> Option<String> {
    let key = format!(
        r"SYSTEM\CurrentControlSet\Control\Network\{{4D36E972-E325-11CE-BFC1-08002BE10318}}\{guid}\Connection"
    );
    let mut buf = [0u16; 512];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            w!("PnPInstanceId"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Whether Windows lets the device named `name` wake the PC: the check behind
/// `powercfg /devicequery wake_armed`. Takes ~0.25 s (Windows gathers the power
/// data of every device first), so callers run it off the session thread.
fn wake_enabled(name: &str) -> Option<bool> {
    let mut buf = [0u16; 512];
    let wide: Vec<u16> = name.encode_utf16().collect();
    if wide.len() >= buf.len() {
        return None;
    }
    buf[..wide.len()].copy_from_slice(&wide);
    let mut size = (buf.len() * 2) as u32;
    unsafe {
        if !DevicePowerOpen(None) {
            return None;
        }
        let found = DevicePowerEnumDevices(
            0,
            DEVICEPOWER_FILTER_DEVICES_PRESENT | DEVICEPOWER_FILTER_WAKEENABLED | DEVICEPOWER_FILTER_ON_NAME,
            0,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
        );
        DevicePowerClose();
        Some(found)
    }
}
