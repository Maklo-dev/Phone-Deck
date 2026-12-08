//! Stand-in for the phone: connects, subscribes, prints values and wire stats.
//!
//! usage: deck-probe [interval_ms=500] [seconds=10] [--quiet] [--port N]

use deck_proto::{read_msg, write_msg, ClientMsg, MetricDesc, ServerMsg, DEFAULT_PORT};
use std::io;
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let quiet = args.iter().any(|a| a == "--quiet");
    let port = args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1)?.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    let nums: Vec<u64> = args.iter().filter_map(|a| a.parse().ok()).collect();
    let interval_ms = nums.first().copied().unwrap_or(500) as u32;
    let secs = nums.get(1).copied().unwrap_or(10);

    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    let mut buf = Vec::new();
    write_msg(&mut s, &ClientMsg::Subscribe { interval_ms }, &mut buf)?;

    let ServerMsg::Hello { version, host, metrics } = read_msg(&mut s, &mut buf)? else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected Hello"));
    };
    let hello_bytes = buf.len() + 4;
    println!("host {host}, protocol v{version}, {} metrics, hello {hello_bytes} B", metrics.len());

    let mut values = vec![0i64; metrics.len()];
    let (mut frames, mut bytes, mut changed) = (0u64, 0u64, 0u64);
    let start = Instant::now();
    let mut last_print = Instant::now();

    while start.elapsed() < Duration::from_secs(secs) {
        let ServerMsg::Frame { changes, .. } = read_msg(&mut s, &mut buf)? else { continue };
        frames += 1;
        bytes += buf.len() as u64 + 4;
        changed += changes.len() as u64;
        for (id, v) in changes {
            if let Some(slot) = values.get_mut(id as usize) {
                *slot = v;
            }
        }
        if !quiet && last_print.elapsed() >= Duration::from_secs(1) {
            last_print = Instant::now();
            print_values(&metrics, &values);
        }
    }

    let el = start.elapsed().as_secs_f64();
    println!(
        "\n{frames} frames in {el:.1}s | avg {:.1} B/frame | {:.0} B/s | avg {:.1} of {} metrics changed per frame",
        bytes as f64 / frames.max(1) as f64,
        bytes as f64 / el,
        changed as f64 / frames.max(1) as f64,
        metrics.len()
    );
    Ok(())
}

fn print_values(metrics: &[MetricDesc], values: &[i64]) {
    let mut line = String::new();
    for (m, v) in metrics.iter().zip(values) {
        if m.key.starts_with("cpu.core") {
            continue; // keep the line readable; per-core values are still received
        }
        let val = *v as f64 / m.scale as f64;
        line.push_str(&format!("{}={}{}  ", m.key, trim(val), m.unit.suffix()));
    }
    println!("{line}");
}

fn trim(v: f64) -> String {
    if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v:.1}") }
}
