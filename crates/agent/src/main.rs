mod eco;
mod sensors;

use deck_proto::{read_msg, write_msg, ClientMsg, ServerMsg, DEFAULT_PORT, PROTOCOL_VERSION};
use sensors::{Catalog, Sensors};
use std::io;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn main() -> io::Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--no-eco") {
        args.remove(i);
    } else {
        eco::enable();
    }
    if args.first().map(String::as_str) == Some("--bench") {
        let interval = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(250);
        let rounds = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(40);
        bench(interval, rounds);
        return Ok(());
    }
    let port = args.first().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT);

    // Loopback only: the phone reaches it through `adb reverse tcp:47800 tcp:47800`.
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    eprintln!("deck-agent: listening on 127.0.0.1:{port}");
    eco::trim_memory();

    // Blocking accept: with no phone connected the agent does zero work and
    // holds no sensors (no nvml.dll, no PDH query).
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let peer = s.peer_addr().ok();
                let t = Instant::now();
                let mut catalog = Catalog::default();
                let mut sensors = Sensors::new(&mut catalog);
                eprintln!(
                    "deck-agent: client {peer:?} connected, {} metrics from [{}] ready in {:.0} ms",
                    catalog.descs.len(),
                    sensors.describe(),
                    t.elapsed().as_secs_f64() * 1e3
                );
                if let Err(e) = serve(s, &catalog, &mut sensors) {
                    eprintln!("deck-agent: client {peer:?} dropped: {e}");
                }
                drop(sensors);
                eco::trim_memory();
                eprintln!("deck-agent: client {peer:?} gone, sensors released");
            }
            Err(e) => eprintln!("deck-agent: accept failed: {e}"),
        }
    }
    Ok(())
}

/// `deck-agent --bench [interval_ms] [rounds]`: cost of each sensor per sample.
fn bench(interval_ms: u64, rounds: u32) {
    let t = Instant::now();
    let mut catalog = Catalog::default();
    let mut sensors = Sensors::new(&mut catalog);
    println!("init {:.1} ms, {} metrics", t.elapsed().as_secs_f64() * 1e3, catalog.descs.len());

    let mut out = vec![0i64; catalog.descs.len()];
    sensors.prime();
    let n = sensors.parts().len();
    let (mut wall, mut cycles) = (vec![Duration::ZERO; n], vec![0u64; n]);
    let mut prev = Instant::now();
    for _ in 0..rounds {
        thread::sleep(Duration::from_millis(interval_ms));
        let now = Instant::now();
        let dt = now.duration_since(prev).as_secs_f64();
        prev = now;
        for (i, s) in sensors.parts().iter_mut().enumerate() {
            let (t, c) = (Instant::now(), eco::thread_cycles());
            s.sample(now, dt, &mut out);
            cycles[i] += eco::thread_cycles() - c;
            wall[i] += t.elapsed();
        }
    }

    let r = rounds as f64;
    println!("per sample, every {interval_ms} ms, {rounds} rounds (wall = incl. waiting on drivers):");
    println!("  {:<34} {:>9} {:>12}", "sensor", "wall us", "CPU kcycles");
    for (i, s) in sensors.parts().iter().enumerate() {
        println!("  {:<34} {:>9.1} {:>12.1}", s.name(), wall[i].as_secs_f64() * 1e6 / r, cycles[i] as f64 / 1e3 / r);
    }
    let (w, c): (Duration, u64) = (wall.iter().sum(), cycles.iter().sum());
    println!("  {:<34} {:>9.1} {:>12.1}", "TOTAL", w.as_secs_f64() * 1e6 / r, c as f64 / 1e3 / r);
}

struct Control {
    interval_ms: AtomicU32,
    paused: AtomicBool,
    alive: AtomicBool,
}

fn serve(mut stream: TcpStream, catalog: &Catalog, sensors: &mut Sensors) -> io::Result<()> {
    stream.set_nodelay(true)?;
    let mut buf = Vec::with_capacity(256);

    // The first message must be a Subscribe.
    let first: ClientMsg = read_msg(&mut stream, &mut buf)?;
    let ClientMsg::Subscribe { interval_ms } = first else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected Subscribe"));
    };

    let ctl = Arc::new(Control {
        interval_ms: AtomicU32::new(clamp_interval(interval_ms)),
        paused: AtomicBool::new(false),
        alive: AtomicBool::new(true),
    });

    // Reader thread: applies Subscribe/Pause and wakes the sampler.
    let sampler = thread::current();
    let reader_ctl = ctl.clone();
    let mut reader = stream.try_clone()?;
    let reader_thread = thread::spawn(move || {
        let mut buf = Vec::with_capacity(64);
        loop {
            match read_msg::<_, ClientMsg>(&mut reader, &mut buf) {
                Ok(ClientMsg::Subscribe { interval_ms }) => {
                    reader_ctl.interval_ms.store(clamp_interval(interval_ms), Ordering::Relaxed);
                    reader_ctl.paused.store(false, Ordering::Release);
                }
                Ok(ClientMsg::Pause) => reader_ctl.paused.store(true, Ordering::Release),
                Err(_) => {
                    reader_ctl.alive.store(false, Ordering::Release);
                    sampler.unpark();
                    break;
                }
            }
            sampler.unpark();
        }
    });

    let hello = ServerMsg::Hello {
        version: PROTOCOL_VERSION,
        host: std::env::var("COMPUTERNAME").unwrap_or_default(),
        metrics: catalog.descs.clone(),
    };
    write_msg(&mut stream, &hello, &mut buf)?;

    let n = catalog.descs.len();
    let mut vals = vec![0i64; n];
    let mut last_sent: Vec<Option<i64>> = vec![None; n];
    let mut changes: Vec<(u16, i64)> = Vec::with_capacity(n);

    let start = Instant::now();
    let mut prev = Instant::now();
    sensors.prime();
    let mut next_tick = prev + Duration::from_millis(ctl.interval_ms.load(Ordering::Relaxed) as u64);

    let result = loop {
        if !ctl.alive.load(Ordering::Acquire) {
            break Ok(());
        }
        if ctl.paused.load(Ordering::Acquire) {
            // Screen off on the phone: sleep until a message arrives. Zero CPU.
            thread::park();
            if !ctl.paused.load(Ordering::Acquire) {
                sensors.prime();
                prev = Instant::now();
                next_tick = prev;
            }
            continue;
        }

        let now = Instant::now();
        if now < next_tick {
            // Woken early (spurious or a message) -> recheck state, then keep waiting.
            thread::park_timeout(next_tick - now);
            continue;
        }

        let dt = now.duration_since(prev).as_secs_f64();
        prev = now;
        sensors.sample(now, dt, &mut vals);

        changes.clear();
        for (i, (&v, last)) in vals.iter().zip(last_sent.iter_mut()).enumerate() {
            if *last != Some(v) {
                changes.push((i as u16, v));
                *last = Some(v);
            }
        }

        let msg = ServerMsg::Frame {
            t_ms: now.duration_since(start).as_millis() as u32,
            changes: std::mem::take(&mut changes),
        };
        let res = write_msg(&mut stream, &msg, &mut buf);
        if let ServerMsg::Frame { changes: c, .. } = msg {
            changes = c; // hand the allocation back: no per-frame allocations
        }
        if let Err(e) = res {
            break Err(e);
        }

        let interval = Duration::from_millis(ctl.interval_ms.load(Ordering::Relaxed) as u64);
        next_tick += interval;
        if next_tick < now {
            next_tick = now + interval; // we fell behind (e.g. PC was suspended): don't burst
        }
    };

    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = reader_thread.join();
    result
}

fn clamp_interval(ms: u32) -> u32 {
    ms.clamp(100, 60_000)
}
