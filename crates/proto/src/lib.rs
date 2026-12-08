//! Wire protocol shared by the PC agent and the phone.
//!
//! Framing: `u32 little-endian length` + postcard body.
//! Flow: phone connects -> sends `Subscribe` -> agent answers `Hello` with the
//! metric catalog -> agent streams `Frame`s carrying only values that changed.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Read, Write};

pub const PROTOCOL_VERSION: u16 = 1;
pub const DEFAULT_PORT: u16 = 47800;
const MAX_FRAME: usize = 1 << 20;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Percent,
    MiB,
    KiBps,
    Celsius,
    Watt,
    MHz,
}

impl Unit {
    pub fn suffix(self) -> &'static str {
        match self {
            Unit::Percent => "%",
            Unit::MiB => " MiB",
            Unit::KiBps => " KiB/s",
            Unit::Celsius => " °C",
            Unit::Watt => " W",
            Unit::MHz => " MHz",
        }
    }
}

/// One metric in the catalog. Real value = raw / scale.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MetricDesc {
    pub id: u16,
    pub key: String,
    pub unit: Unit,
    pub scale: u16,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum ServerMsg {
    Hello {
        version: u16,
        host: String,
        metrics: Vec<MetricDesc>,
    },
    /// `changes` holds `(metric id, raw value)` for values that changed since the last frame.
    Frame { t_ms: u32, changes: Vec<(u16, i64)> },
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum ClientMsg {
    /// Start (or retune) streaming. Clamped by the agent to 100..=60000 ms.
    Subscribe { interval_ms: u32 },
    /// Stop sampling entirely (e.g. phone screen off). Resume with `Subscribe`.
    Pause,
}

/// Serializes `msg` into `buf` (reused between calls) and writes one frame.
/// Returns bytes put on the wire.
pub fn write_msg<W: Write, T: Serialize>(w: &mut W, msg: &T, buf: &mut Vec<u8>) -> io::Result<usize> {
    buf.clear();
    buf.extend_from_slice(&[0; 4]);
    let mut out = postcard::to_extend(msg, std::mem::take(buf)).map_err(io_err)?;
    let len = (out.len() - 4) as u32;
    out[..4].copy_from_slice(&len.to_le_bytes());
    let res = w.write_all(&out).map(|_| out.len());
    *buf = out;
    res
}

/// Reads one frame into `buf` (reused between calls) and decodes it.
pub fn read_msg<R: Read, T: DeserializeOwned>(r: &mut R, buf: &mut Vec<u8>) -> io::Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    buf.resize(len, 0);
    r.read_exact(buf)?;
    postcard::from_bytes(buf).map_err(io_err)
}

fn io_err(e: postcard::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip_is_compact() {
        let msg = ServerMsg::Frame { t_ms: 1234, changes: vec![(0, 523), (5, 61), (12, 4096)] };
        let mut wire = Vec::new();
        let mut buf = Vec::new();
        let n = write_msg(&mut wire, &msg, &mut buf).unwrap();
        assert!(n < 20, "frame took {n} bytes");
        let back: ServerMsg = read_msg(&mut wire.as_slice(), &mut buf).unwrap();
        match back {
            ServerMsg::Frame { t_ms, changes } => {
                assert_eq!(t_ms, 1234);
                assert_eq!(changes, vec![(0, 523), (5, 61), (12, 4096)]);
            }
            _ => panic!("wrong variant"),
        }
    }
}
