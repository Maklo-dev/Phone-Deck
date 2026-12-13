//! A small WebSocket client (RFC 6455) over a plain TcpStream: enough to talk to
//! OBS on this PC. Text messages, ping/pong and close; frames from the client
//! are masked, as the RFC requires. Localhost only, so no TLS.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// Larger messages are refused (OBS's answers are a few kilobytes).
const MAX_MESSAGE: u64 = 16 << 20;

pub enum Message {
    Text(String),
    /// The close code; 1005 when the peer sent none.
    Close(u16),
}

/// Connects to 127.0.0.1:`port` and upgrades to WebSocket with `protocol`.
/// Returns a buffered reader and a writer on the same socket.
pub fn connect(port: u16, protocol: &str) -> io::Result<(BufReader<TcpStream>, TcpStream)> {
    // A listening localhost port answers at once. A closed one does not fail at
    // once on Windows (it retries for about a second), so give up sooner.
    let socket = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(300))?;
    socket.set_nodelay(true)?;
    let mut w = socket.try_clone()?;
    let key = base64(&random_bytes::<16>());
    write!(
        w,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: {protocol}\r\n\r\n"
    )?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut r = BufReader::new(socket);
    let mut line = String::new();
    r.read_line(&mut line)?;
    if !line.starts_with("HTTP/1.1 101") {
        return Err(io::Error::other(format!("no WebSocket upgrade: {}", line.trim())));
    }
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if line == "\r\n" {
            break;
        }
    }
    r.get_ref().set_read_timeout(None)?;
    Ok((r, w))
}

fn read_frame(r: &mut impl Read) -> io::Result<(bool, u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    r.read_exact(&mut h)?;
    let fin = h[0] & 0x80 != 0;
    let opcode = h[0] & 0x0F;
    let masked = h[1] & 0x80 != 0;
    let mut len = (h[1] & 0x7F) as u64;
    if len == 126 {
        let mut b = [0u8; 2];
        r.read_exact(&mut b)?;
        len = u16::from_be_bytes(b) as u64;
    } else if len == 127 {
        let mut b = [0u8; 8];
        r.read_exact(&mut b)?;
        len = u64::from_be_bytes(b);
    }
    if len > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "WebSocket frame too large"));
    }
    let mut mask = [0u8; 4];
    if masked {
        r.read_exact(&mut mask)?;
    }
    let mut payload = vec![0u8; len as usize];
    r.read_exact(&mut payload)?;
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Ok((fin, opcode, payload))
}

/// Reads one whole message, joining fragments; a ping is answered through `pong`.
/// Binary messages are skipped (OBS's JSON protocol sends none).
pub fn read_message(r: &mut impl Read, pong: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<Message> {
    let mut data: Vec<u8> = Vec::new();
    let mut text = false;
    loop {
        let (fin, opcode, payload) = read_frame(r)?;
        match opcode {
            0x1 | 0x2 => {
                text = opcode == 0x1;
                data = payload;
            }
            0x0 => {
                if data.len() as u64 + payload.len() as u64 > MAX_MESSAGE {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "WebSocket message too large"));
                }
                data.extend_from_slice(&payload);
            }
            0x8 => {
                let code = if payload.len() >= 2 { u16::from_be_bytes([payload[0], payload[1]]) } else { 1005 };
                return Ok(Message::Close(code));
            }
            0x9 => {
                pong(&payload)?;
                continue;
            }
            0xA => continue,
            other => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("WebSocket opcode {other}"))),
        }
        if fin {
            if text {
                return String::from_utf8(std::mem::take(&mut data))
                    .map(Message::Text)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
            }
            data.clear();
        }
    }
}

/// One masked frame from the client.
pub fn write_frame(w: &mut impl Write, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let len = payload.len();
    let mut frame = Vec::with_capacity(len + 14);
    frame.push(0x80 | opcode);
    if len < 126 {
        frame.push(0x80 | len as u8);
    } else if len <= 0xFFFF {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    let mask = random_bytes::<4>();
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    w.write_all(&frame)
}

pub fn send_text(w: &mut impl Write, text: &str) -> io::Result<()> {
    write_frame(w, 0x1, text.as_bytes())
}

pub fn send_pong(w: &mut impl Write, payload: &[u8]) -> io::Result<()> {
    write_frame(w, 0xA, payload)
}

/// Not for secrets: masks and the handshake key only need to differ each time.
fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    for chunk in out.chunks_mut(8) {
        let v = RandomState::new().build_hasher().finish();
        chunk.copy_from_slice(&v.to_le_bytes()[..chunk.len()]);
    }
    out
}

/// Standard base64 with padding.
pub fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(ABC[(n >> 18) as usize & 63] as char);
        out.push(ABC[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { ABC[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { ABC[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648() {
        for (raw, b64) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(raw.as_bytes()), b64);
        }
    }

    #[test]
    fn masked_frames_read_back_at_every_length_size() {
        for len in [0usize, 1, 125, 126, 65_535, 65_536, 200_000] {
            let payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let mut wire = Vec::new();
            write_frame(&mut wire, 0x1, &payload).unwrap();
            assert_eq!(wire[1] & 0x80, 0x80, "client frames are masked");
            let (fin, opcode, back) = read_frame(&mut wire.as_slice()).unwrap();
            assert!(fin);
            assert_eq!(opcode, 0x1);
            assert_eq!(back, payload, "length {len}");
        }
    }

    #[test]
    fn fragments_join_and_pings_get_pongs() {
        // A server's (unmasked) frames: ping, "Zażó" without FIN, continuation "łć", then close 4009.
        let mut wire = vec![0x89, 0x02, b'h', b'i'];
        let first = "Zażó".as_bytes();
        wire.extend([0x01, first.len() as u8]);
        wire.extend_from_slice(first);
        let rest = "łć".as_bytes();
        wire.extend([0x80, rest.len() as u8]);
        wire.extend_from_slice(rest);
        wire.extend([0x88, 0x02, 0x0F, 0xA9]);
        let mut r = wire.as_slice();
        let mut pongs = Vec::new();
        let mut pong = |p: &[u8]| {
            pongs.push(p.to_vec());
            Ok(())
        };
        match read_message(&mut r, &mut pong).unwrap() {
            Message::Text(t) => assert_eq!(t, "Zażółć"),
            Message::Close(_) => panic!("expected text"),
        }
        match read_message(&mut r, &mut pong).unwrap() {
            Message::Close(code) => assert_eq!(code, 4009),
            Message::Text(_) => panic!("expected close"),
        }
        assert_eq!(pongs, vec![b"hi".to_vec()]);
    }
}
