//! Pairing: only the Phone Deck app gets to talk to the agent.
//!
//! `adb reverse` opens the agent's port on the phone's localhost, where every
//! app can connect. Without a check any of them could read the PC's
//! notifications and press the deck's buttons. So before it says anything about
//! the PC, the agent sends a random nonce and wants it back signed
//! (HMAC-SHA256) with a key only the Phone Deck app has.
//!
//! The key gets to the app over adb, with nothing to type: when the answer is
//! wrong (a fresh install, another PC) the agent broadcasts the key to the app
//! from adb's shell and hangs up; the app stores it and connects again. The
//! app's receiver takes broadcasts only from senders that hold
//! `android.permission.DUMP`: adb's shell does, apps cannot. The key itself
//! never goes through the port, so an app that sits on the port and plays the
//! agent does not learn it.

use deck_proto::{read_msg, write_msg, ClientMsg, ServerMsg, PROTOCOL_VERSION};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Security::Cryptography::{
    BCryptGenRandom, BCryptHash, BCRYPT_HMAC_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
};

/// A client that says nothing must not keep the phone out (one client at a time).
const ANSWER_WAIT: Duration = Duration::from_secs(5);
/// `am broadcast` takes about a second on the phone: not on every refused connection.
const KEY_EVERY: Duration = Duration::from_secs(10);

pub struct Key([u8; 32]);

impl Key {
    /// This PC's key, from `%LOCALAPPDATA%\PhoneDeck\pairing.key`; made on first use.
    pub fn load() -> Key {
        match crate::logging::app_dir() {
            Some(dir) => Self::load_from(&dir.join("pairing.key")),
            None => Key(random()),
        }
    }

    fn load_from(path: &Path) -> Key {
        if let Some(key) = std::fs::read_to_string(path).ok().and_then(|t| from_hex(t.trim())) {
            return Key(key);
        }
        let key = Key(random());
        match std::fs::write(path, key.hex()) {
            Ok(()) => log!("pairing: made a new key; the phone gets it over adb"),
            // Still works, but every start of the agent pairs the phone again.
            Err(e) => log!("pairing: cannot save the key to {}: {e}", path.display()),
        }
        key
    }

    fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// What the phone must answer to `nonce`.
    fn proof(&self, nonce: &[u8]) -> [u8; 32] {
        let mut out = [0u8; 32];
        let status = unsafe { BCryptHash(BCRYPT_HMAC_SHA256_ALG_HANDLE, Some(&self.0), nonce, &mut out) };
        assert!(status.is_ok(), "HMAC-SHA256 failed: {status:?}"); // never let zeros pass for a proof
        out
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    let status = unsafe { BCryptGenRandom(None, &mut out, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(status.is_ok(), "no random numbers from Windows: {status:?}");
    out
}

fn from_hex(text: &str) -> Option<[u8; 32]> {
    let digits = text.as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let nibble = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = nibble(pair[0])? << 4 | nibble(pair[1])?;
    }
    Some(out)
}

/// Compares without stopping at the first difference, so timing says nothing.
fn same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// Lets a client in: it subscribes, then proves it is paired (not with `--no-auth`,
/// where `key` is None). Returns the interval it asked for. An unpaired client is
/// refused, and the key is sent to the Phone Deck app on the connected phone.
pub fn handshake(s: &mut TcpStream, key: Option<&Key>) -> Result<u32, String> {
    greet(s, key, send_key)
}

/// `give_key` sends the key to the app over adb (see [`send_key`]).
fn greet(s: &mut TcpStream, key: Option<&Key>, give_key: impl FnOnce(&Key) -> Option<bool>) -> Result<u32, String> {
    let quiet = |e: std::io::Error| format!("no proper greeting ({e})");
    s.set_nodelay(true).map_err(quiet)?;
    s.set_read_timeout(Some(ANSWER_WAIT)).map_err(quiet)?;
    let mut buf = Vec::with_capacity(64);
    let ClientMsg::Subscribe { interval_ms } = read_msg(s, &mut buf).map_err(quiet)? else {
        return Err("no proper greeting (expected Subscribe)".into());
    };
    if let Some(key) = key {
        let nonce: [u8; 16] = random();
        write_msg(s, &ServerMsg::Challenge { version: PROTOCOL_VERSION, nonce }, &mut buf).map_err(quiet)?;
        match read_msg(s, &mut buf) {
            Ok(ClientMsg::Auth { proof }) if same(&proof, &key.proof(&nonce)) => {}
            Ok(ClientMsg::Auth { .. }) => {
                return Err(match give_key(key) {
                    Some(true) => "it was not paired yet; the Phone Deck app has the key now".into(),
                    Some(false) => "it is not paired, and no phone with the Phone Deck app took the key".into(),
                    None => "it is not paired".into(),
                })
            }
            Ok(_) | Err(_) => return Err("it did not prove it is paired (an older app?)".into()),
        }
    }
    s.set_read_timeout(None).map_err(quiet)?;
    Ok(interval_ms)
}

/// Sends the key to the app over adb. None: sent moments ago, not again yet.
fn send_key(key: &Key) -> Option<bool> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.is_some_and(|t| t.elapsed() < KEY_EVERY) {
        return None;
    }
    *last = Some(Instant::now());
    Some(crate::adb::send_pairing_key(&key.hex()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn test_key() -> Key {
        Key(std::array::from_fn(|i| i as u8))
    }

    #[test]
    fn proof_is_hmac_sha256() {
        // The same key, nonce and answer as in the app's PairingTest.
        let nonce: [u8; 16] = std::array::from_fn(|i| 0xa0 + i as u8);
        let hex: String = test_key().proof(&nonce).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "b1489727b2602a0e047cb237580a4c795aaf9023c5bc6b0b865c7fa17e0a2367");
    }

    #[test]
    fn a_key_is_made_once_and_read_back() {
        let dir = std::env::temp_dir().join(format!("phonedeck-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pairing.key");
        let first = Key::load_from(&path);
        assert_eq!(Key::load_from(&path).hex(), first.hex());
        std::fs::write(&path, "not a key").unwrap();
        assert_ne!(Key::load_from(&path).hex(), first.hex(), "a broken file gets a new key");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(from_hex(&"0g".repeat(32)), None);
    }

    /// Runs the agent's side of the handshake against `client`: its result, and whether
    /// it sent the key to the phone (only pretended here: a real phone may be connected).
    fn meet(key: Option<Key>, client: impl FnOnce(&mut TcpStream)) -> (Result<u32, String>, bool) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let agent = thread::spawn(move || {
            let mut given = false;
            let result = greet(&mut listener.accept().unwrap().0, key.as_ref(), |_| {
                given = true;
                Some(true)
            });
            (result, given)
        });
        client(&mut TcpStream::connect(address).unwrap());
        agent.join().unwrap()
    }

    fn challenge(s: &mut TcpStream) -> [u8; 16] {
        write_msg(s, &ClientMsg::Subscribe { interval_ms: 500 }, &mut Vec::new()).unwrap();
        match read_msg(s, &mut Vec::new()).unwrap() {
            ServerMsg::Challenge { version, nonce } => {
                assert_eq!(version, PROTOCOL_VERSION);
                nonce
            }
            other => panic!("told an unknown client {other:?}"),
        }
    }

    #[test]
    fn a_paired_phone_gets_in() {
        let (result, given) = meet(Some(test_key()), |s| {
            let proof = test_key().proof(&challenge(s));
            write_msg(s, &ClientMsg::Auth { proof }, &mut Vec::new()).unwrap();
        });
        assert_eq!((result, given), (Ok(500), false));
    }

    #[test]
    fn a_wrong_answer_is_refused_and_the_key_goes_to_the_app() {
        for proof in [[0u8; 32], test_key().proof(b"another nonce")] {
            let (result, given) = meet(Some(test_key()), |s| {
                challenge(s);
                write_msg(s, &ClientMsg::Auth { proof }, &mut Vec::new()).unwrap();
            });
            assert!(result.is_err() && given);
        }
    }

    #[test]
    fn anything_else_is_just_refused() {
        // A button press instead of the answer.
        let (pushy, given) = meet(Some(test_key()), |s| {
            challenge(s);
            write_msg(s, &ClientMsg::Invoke { id: 0 }, &mut Vec::new()).unwrap();
        });
        assert!(pushy.is_err() && !given);
        // Not our protocol at all, e.g. a browser.
        let (web, given) =
            meet(Some(test_key()), |s| std::io::Write::write_all(s, b"GET / HTTP/1.1\r\n\r\n").unwrap());
        assert!(web.is_err() && !given);
    }

    #[test]
    fn without_pairing_a_subscribe_is_enough() {
        let (result, _) = meet(None, |s| {
            write_msg(s, &ClientMsg::Subscribe { interval_ms: 250 }, &mut Vec::new()).unwrap();
        });
        assert_eq!(result, Ok(250));
    }
}
