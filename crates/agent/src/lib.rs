//! Phone Deck PC agent. Two thin binaries share this library:
//! `deck-agent` (console, for development and `--bench`) and
//! `deck-agentw` (no window, started with Windows by `--install`).

#[macro_use]
mod logging;
mod actions;
mod adb;
mod audio;
mod auth;
mod clipboard;
mod crash;
mod eco;
mod focus;
mod extract;
mod install;
mod media;
mod mic;
mod notify;
mod obs;
mod resolve;
mod sensors;
mod tray;
mod wake;
mod ws;

use deck_proto::{read_msg, write_msg, BatteryInfo, ClientMsg, ServerMsg, DEFAULT_PORT, PROTOCOL_VERSION};
use sensors::{Catalog, Sensors};
use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const USAGE: &str = "\
usage: deck-agent [options]
  --port N          TCP port on 127.0.0.1 (default 47800)
  --adb PATH        adb.exe to use (default: DECK_ADB, ANDROID_HOME, PATH)
  --no-adb          do not watch adb / set up `adb reverse`
  --no-auth         do not ask who connects (for deck-probe): any app on the phone gets in
  --no-tray         no tray icon
  --no-eco          no EcoQoS / low priority
  --power-dry-run   power buttons (lock, sleep, restart, shut down) only log what they would do
  --audio           print the volume mixer and exit
  --media           print what is playing and exit
  --mic             print whether the default microphone is muted and exit
  --resolve         print the DaVinci Resolve keys the deck presses (from Resolve's settings) and exit
  --wake            print the network adapter the phone wakes this PC through and exit
  --test-notification  show a Windows notification with a sample code and link
                    (installed deck-agentw.exe only: it needs package identity)
  --install         copy deck-agentw.exe to %LOCALAPPDATA%\\PhoneDeck, start it with Windows
  --uninstall       remove the autostart entry
  --bench [ms] [n]  cost of each sensor per sample
  --version         print the version and exit";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Options {
    pub port: u16,
    pub adb: Option<PathBuf>,
    pub no_adb: bool,
    pub no_auth: bool,
    pub no_tray: bool,
    pub no_eco: bool,
    pub power_dry_run: bool,
}

enum Command {
    Run,
    Audio,
    Media,
    Mic,
    Resolve,
    Wake,
    TestNotification,
    Install,
    Uninstall,
    Bench(u64, u32),
    Version,
}

fn parse_args() -> Result<(Command, Options), String> {
    let mut opts = Options {
        port: DEFAULT_PORT,
        adb: None,
        no_adb: false,
        no_auth: false,
        no_tray: false,
        no_eco: false,
        power_dry_run: false,
    };
    let mut cmd = Command::Run;
    let mut it = std::env::args().skip(1).peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--port" => opts.port = it.next().and_then(|v| v.parse().ok()).ok_or("--port needs a number")?,
            "--adb" => opts.adb = Some(it.next().ok_or("--adb needs a path")?.into()),
            "--no-adb" => opts.no_adb = true,
            "--no-auth" => opts.no_auth = true,
            "--no-tray" => opts.no_tray = true,
            "--no-eco" => opts.no_eco = true,
            "--power-dry-run" => opts.power_dry_run = true,
            "--audio" => cmd = Command::Audio,
            "--test-notification" => cmd = Command::TestNotification,
            "--media" => cmd = Command::Media,
            "--wake" => cmd = Command::Wake,
            "--mic" => cmd = Command::Mic,
            "--resolve" => cmd = Command::Resolve,
            "--install" => cmd = Command::Install,
            "--uninstall" => cmd = Command::Uninstall,
            "--bench" => {
                let mut num = |d| it.next_if(|v| v.parse::<u64>().is_ok()).map_or(d, |v| v.parse().unwrap());
                let interval = num(250);
                let rounds = num(40) as u32;
                cmd = Command::Bench(interval, rounds);
            }
            "-V" | "--version" => cmd = Command::Version,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok((cmd, opts))
}

/// Entry point for both binaries. Returns the process exit code.
pub fn run() -> i32 {
    eco::no_inherit_std_handles();
    let (cmd, opts) = match parse_args() {
        Ok(v) => v,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{e}");
            }
            eprintln!("{USAGE}");
            return 2;
        }
    };
    match cmd {
        Command::Audio => {
            audio::init_thread();
            return match audio::state() {
                Ok(s) => {
                    println!("master {}%{}", s.master, if s.master_muted { " (muted)" } else { "" });
                    for a in s.apps {
                        let flags = format!("{}{}", if a.active { " playing" } else { "" }, if a.muted { " muted" } else { "" });
                        println!("  {:>6}  {:<24} {:>3}%{flags}", a.pid, a.name, a.volume);
                    }
                    0
                }
                Err(e) => {
                    eprintln!("mixer unavailable: {e}");
                    1
                }
            };
        }
        Command::Media => {
            println!("{}", media::describe_now());
            return 0;
        }
        Command::Mic => {
            println!("{}", mic::describe());
            return 0;
        }
        Command::Resolve => {
            print!("{}", resolve::describe());
            return 0;
        }
        Command::Wake => {
            let t = Instant::now();
            let target = wake::target();
            let took = t.elapsed().as_secs_f64() * 1e3;
            return match target {
                Some(w) => {
                    println!("the phone wakes this PC through: {}", wake::describe(&w, true));
                    println!("(looked up in {took:.0} ms)");
                    0
                }
                None => {
                    println!("no adapter that could wake this PC: needs an onboard or PCIe network adapter with an IPv4 gateway");
                    1
                }
            };
        }
        Command::TestNotification => {
            logging::init();
            return notify::show_test();
        }
        Command::Install => return install::install(opts.adb.as_deref()),
        Command::Uninstall => return install::uninstall(),
        Command::Bench(interval, rounds) => {
            if !opts.no_eco {
                eco::enable();
            }
            bench(interval, rounds);
            return 0;
        }
        Command::Version => {
            println!("deck-agent {VERSION} (protocol {PROTOCOL_VERSION})");
            return 0;
        }
        Command::Run => {}
    }

    logging::init();
    crash::install();
    // windows-rs caches WinRT activation factories for the whole process. When
    // the last thread of the multithreaded COM apartment exits (media and reader
    // threads end with every phone session), Windows tears the apartment down
    // and those cached pointers dangle: the next session crashed in RequestAsync.
    // Keep the apartment alive for as long as the agent runs.
    unsafe {
        let _ = windows::Win32::System::Com::CoIncrementMTAUsage();
    }
    notify::check_at_startup();
    if !opts.no_eco {
        eco::enable();
    }
    if opts.power_dry_run {
        actions::set_power_dry_run(true);
        log!("power buttons: dry run, they only log what they would do");
    }

    // Loopback only: the phone reaches it through `adb reverse`. The port also
    // makes the agent single-instance: a second copy fails to bind and exits.
    let listener = match TcpListener::bind(("127.0.0.1", opts.port)) {
        Ok(l) => l,
        Err(e) => {
            log!("cannot listen on 127.0.0.1:{} ({e}); is the agent already running?", opts.port);
            return 1;
        }
    };
    log!("listening on 127.0.0.1:{}", opts.port);

    if !opts.no_tray {
        tray::spawn();
    }
    if !opts.no_adb {
        adb::spawn_watcher(opts.adb.clone().or_else(adb::find_adb), opts.port);
    } else {
        tray::set_adb("adb: wyłączony (--no-adb)");
    }
    let key = if opts.no_auth {
        log!("pairing is off (--no-auth): every app on the phone can use this agent");
        None
    } else {
        Some(auth::Key::load())
    };
    tray::set_phone("czeka na telefon");
    eco::trim_memory();

    // Blocking accept: with no phone connected the agent does zero work and
    // holds no sensors (no nvml.dll, no PDH query).
    let mut refused = String::new();
    for stream in listener.incoming() {
        match stream {
            Ok(mut s) => {
                let peer = s.peer_addr().ok();
                // Before anything else: a stranger costs no sensors and learns nothing.
                let interval_ms = match auth::handshake(&mut s, key.as_ref()) {
                    Ok(ms) => ms,
                    Err(why) => {
                        // The phone tries again every 2 s: say the same thing once.
                        if refused != why {
                            log!("client {peer:?} refused: {why}");
                            refused = why;
                        }
                        continue;
                    }
                };
                refused.clear();
                let t = Instant::now();
                let mut catalog = Catalog::default();
                let mut sensors = Sensors::new(&mut catalog);
                log!(
                    "client {peer:?} connected, {} metrics from [{}] ready in {:.0} ms",
                    catalog.descs.len(),
                    sensors.describe(),
                    t.elapsed().as_secs_f64() * 1e3
                );
                tray::set_phone("telefon połączony");
                if let Err(e) = serve(s, interval_ms, &catalog, &mut sensors) {
                    log!("client {peer:?} dropped: {e}");
                }
                drop(sensors);
                eco::trim_memory();
                tray::set_phone("czeka na telefon");
                log!("client {peer:?} gone, sensors released");
            }
            Err(e) => log!("accept failed: {e}"),
        }
    }
    0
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

/// Shows the phone battery in the tray and logs its curve: every level or status
/// change and every 1 °C step. The log is how we check whether the phone's own
/// "smart charging" really stops at 80% while it sits on the PC all day.
fn report_battery(logged: &mut Option<BatteryInfo>, b: BatteryInfo) {
    let changed = logged.map_or(true, |p| {
        p.level != b.level || p.status != b.status || p.plugged != b.plugged || (p.temp_c10 - b.temp_c10).abs() >= 10
    });
    if changed {
        let warn = if b.temp_c10 >= 400 { "  (!) hot" } else { "" };
        log!(
            "phone battery: {}% {}, {:.1} °C, {:.2} V, {} mA{warn}",
            b.level,
            b.status_text(),
            b.temp_c10 as f32 / 10.0,
            b.voltage_mv as f32 / 1000.0,
            b.current_ma
        );
        *logged = Some(b);
    }
    tray::set_phone(&format!("telefon: {}%, {:.1} °C, {}", b.level, b.temp_c10 as f32 / 10.0, b.status_text()));
}

/// Presses deck button `id` and reports the result to the phone. Launches run on
/// their own thread (ShellExecute can take a while); keys are sent right away.
fn invoke(deck: &Arc<actions::Deck>, id: u16, out: &Arc<Mutex<TcpStream>>) {
    let Some(action) = deck.actions.get(id as usize).cloned() else {
        log!("phone pressed unknown button {id}");
        reply(out, id, Err("nieznany przycisk".into()));
        return;
    };
    let out = out.clone();
    if let actions::Do::Power(p) = &action.run {
        let p = *p;
        // Sleep, restart and shutdown take this connection down: answer first, then act.
        let _ = thread::Builder::new().name("power".into()).spawn(move || {
            let label = &action.desc.label;
            if let Err(e) = actions::power_prepare(p) {
                log!("button '{label}' failed: {e}");
                reply(&out, id, Err(e));
                return;
            }
            reply(&out, id, Ok(()));
            log!("button '{label}': {p:?} now, as asked from the phone");
            thread::sleep(Duration::from_millis(500)); // let the answer reach the phone
            if let Err(e) = actions::power(p) {
                log!("button '{label}' failed: {e}");
                reply(&out, id, Err(e));
            }
        });
        return;
    }
    let slow = actions::is_slow(&action);
    let work = move || {
        let result = actions::run(&action);
        match &result {
            Ok(()) => log!("button '{}' done", action.desc.label),
            Err(e) => log!("button '{}' failed: {e}", action.desc.label),
        }
        reply(&out, id, result);
    };
    if slow {
        let _ = thread::Builder::new().name("deck-action".into()).spawn(work);
    } else {
        work();
    }
}

fn send_audio(out: &Mutex<TcpStream>) {
    match audio::state() {
        Ok(state) => {
            let _ = write_msg(&mut *out.lock().unwrap(), &ServerMsg::Audio(state), &mut Vec::new());
        }
        Err(e) => log!("audio: cannot read the mixer: {e}"),
    }
}

fn reply(out: &Mutex<TcpStream>, id: u16, result: Result<(), String>) {
    let msg = ServerMsg::ActionDone { id, ok: result.is_ok(), error: result.err().unwrap_or_default() };
    let _ = write_msg(&mut *out.lock().unwrap(), &msg, &mut Vec::new());
}

/// One phone session, after [`auth::handshake`] let the phone in.
fn serve(stream: TcpStream, interval_ms: u32, catalog: &Catalog, sensors: &mut Sensors) -> io::Result<()> {
    let mut buf = Vec::with_capacity(256);

    let ctl = Arc::new(Control {
        interval_ms: AtomicU32::new(clamp_interval(interval_ms)),
        paused: AtomicBool::new(false),
        alive: AtomicBool::new(true),
    });

    // Frames (sampler), action results (reader, launch threads) share one socket:
    // every write takes this lock so whole messages never interleave.
    let out = Arc::new(Mutex::new(stream.try_clone()?));
    let deck = Arc::new(actions::load());

    // Reader thread: applies Subscribe/Pause, runs deck actions, wakes the sampler.
    let sampler = thread::current();
    let reader_ctl = ctl.clone();
    let reader_out = out.clone();
    let reader_deck = deck.clone();
    let mut reader = stream.try_clone()?;
    let reader_thread = thread::spawn(move || {
        audio::init_thread();
        let mut buf = Vec::with_capacity(64);
        let mut logged_battery = None;
        loop {
            match read_msg::<_, ClientMsg>(&mut reader, &mut buf) {
                Ok(ClientMsg::Subscribe { interval_ms }) => {
                    reader_ctl.interval_ms.store(clamp_interval(interval_ms), Ordering::Relaxed);
                    reader_ctl.paused.store(false, Ordering::Release);
                }
                Ok(ClientMsg::Pause) => reader_ctl.paused.store(true, Ordering::Release),
                Ok(ClientMsg::Battery(b)) => {
                    report_battery(&mut logged_battery, b);
                    continue; // nothing for the sampler to do
                }
                Ok(ClientMsg::Invoke { id }) => {
                    invoke(&reader_deck, id, &reader_out);
                    continue;
                }
                Ok(ClientMsg::GetAudio) => {
                    send_audio(&reader_out);
                    continue;
                }
                Ok(ClientMsg::SetVolume { pid, volume }) => {
                    if let Err(e) = audio::set_volume(pid, volume) {
                        log!("audio: set volume of {pid} failed: {e}");
                    }
                    send_audio(&reader_out);
                    continue;
                }
                Ok(ClientMsg::DismissNotification { id }) => {
                    notify::dismiss(id); // the watcher sends the new list
                    continue;
                }
                Ok(ClientMsg::ClearNotifications) => {
                    notify::clear_all();
                    continue;
                }
                Ok(ClientMsg::NotificationAction { id, index }) => {
                    // Opening an app can take a moment: keep the reader responsive.
                    let out = reader_out.clone();
                    let _ = thread::Builder::new().name("notify-action".into()).spawn(move || {
                        let result = notify::act(id, index);
                        match &result {
                            // Not the message: it may hold a one-time code, and logs get shared.
                            Ok(_) => log!("notification {id} action {index} done"),
                            Err(e) => log!("notification {id} action {index} failed: {e}"),
                        }
                        let (ok, message) = match result {
                            Ok(m) => (true, m),
                            Err(e) => (false, e),
                        };
                        let msg = ServerMsg::NotificationActionDone { id, ok, message };
                        let _ = write_msg(&mut *out.lock().unwrap(), &msg, &mut Vec::new());
                    });
                    continue;
                }
                Ok(ClientMsg::SetMute { pid, muted }) => {
                    if let Err(e) = audio::set_mute(pid, muted) {
                        log!("audio: mute of {pid} failed: {e}");
                    }
                    send_audio(&reader_out);
                    continue;
                }
                Ok(ClientMsg::Auth { .. }) => continue, // only the handshake asks for it
                // A whole frame we cannot decode (e.g. a newer phone app): skip it, stay connected.
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    log!("ignoring a message this agent does not understand: {e}");
                    continue;
                }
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
    write_msg(&mut *out.lock().unwrap(), &hello, &mut buf)?;
    let buttons = ServerMsg::Actions(deck.actions.iter().map(|a| a.desc.clone()).collect());
    write_msg(&mut *out.lock().unwrap(), &buttons, &mut buf)?;
    // Tabs: "Ogólne", then one per app; older phones skip this and show all buttons at once.
    write_msg(&mut *out.lock().unwrap(), &ServerMsg::Sections(deck.section_descs()), &mut buf)?;
    // Where to send Wake-on-LAN once this PC is off: the phone keeps it for then.
    // On its own thread: asking Windows whether the adapter may wake the PC takes ~0.25 s.
    let wake_out = out.clone();
    let _ = thread::Builder::new().name("wake-target".into()).spawn(move || {
        let target = wake::target();
        match &target {
            Some(t) => log!("wake-on-lan: {}", wake::describe(t, false)),
            None => log!("wake-on-lan: no onboard or PCIe network adapter with an IPv4 gateway"),
        }
        // A session that already ended just fails this write.
        let _ = write_msg(&mut *wake_out.lock().unwrap(), &ServerMsg::Wake(target), &mut Vec::new());
    });
    // Now playing and notifications: event-driven, live exactly as long as this connection.
    let _media = media::watch(out.clone());
    let _notifications = notify::watch(out.clone());
    // The microphone button shows the mute state live, wherever it is changed.
    let _mic = actions::mic_button(&deck.actions).map(|id| mic::watch(out.clone(), id));
    // The tab of the app in front opens on the phone by itself.
    let _foreground = focus::watch(out.clone(), deck.section_apps());
    // OBS buttons show what OBS is doing, and scene slots its scenes (when it runs).
    let _obs = obs::watch(out.clone(), deck.obs_buttons(), deck.obs.clone());
    // DaVinci Resolve's page buttons light up for the page open in Resolve.
    let _resolve = resolve::watch(out.clone(), deck.resolve_pages());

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
        let res = write_msg(&mut *out.lock().unwrap(), &msg, &mut buf);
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
