#!/usr/bin/env python3
"""A pretend PC agent with made-up data: runs the phone app without Windows.

For working on the app from any system, and for screenshots that show nobody's
real notifications or music. Speaks crates/proto to one phone at a time; needs
Python 3.11 and nothing else.

    adb reverse tcp:47800 tcp:47800
    python scripts/demo_agent.py            # --tab obs opens that deck tab

A debug build of the app keeps this data away from its real history and settings with

    adb shell am start -S -n dev.maklo.phonedeck/.MainActivity --ez demo true

Buttons answer "done" and do nothing. OBS shows a recording in progress.
"""
import argparse
import math
import socket
import struct
import threading
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PORT = 47800

# ---- postcard, the few rules crates/proto uses


def varint(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        out.append(b | (0x80 if n else 0))
        if not n:
            return bytes(out)


def zigzag(n):
    return varint((n << 1) ^ (n >> 63) if n >= 0 else ((-n) << 1) - 1)


def text(s):
    b = s.encode()
    return varint(len(b)) + b


def flag(b):
    return b"\x01" if b else b"\x00"


def many(items):
    items = list(items)
    return varint(len(items)) + b"".join(items)


def frame(body):
    return struct.pack("<I", len(body)) + body


def protocol_version():
    for line in (ROOT / "crates/proto/src/lib.rs").read_text(encoding="utf-8").splitlines():
        if line.startswith("pub const PROTOCOL_VERSION"):
            return int(line.split("=")[1].strip(" ;"))
    raise SystemExit("no PROTOCOL_VERSION in crates/proto")


# ---- the pretend PC

PERCENT, MIB, KIBPS, CELSIUS, WATT, MHZ = range(6)
CORES = 16


def wave(t, *parts):
    """A sum of slow sines: smooth, never repeating in a screenshot's time. Roughly 0..1."""
    v = sum(a * math.sin(2 * math.pi * (t / period + phase)) for a, period, phase in parts)
    return 0.5 + v / 2


def burst(t, every, length, phase=0.0):
    """0 most of the time, a rounded bump of `length` seconds every `every` seconds."""
    x = ((t / every + phase) % 1.0) * every
    return math.sin(math.pi * x / length) ** 2 if x < length else 0.0


def metrics():
    load = lambda t: 0.10 + 0.28 * wave(t, (0.6, 47, 0), (0.3, 13, 0.3), (0.2, 5, 0.6)) + 0.45 * burst(t, 95, 26)
    gpu = lambda t: 0.06 + 0.10 * wave(t, (0.7, 31, 0.2), (0.3, 7, 0)) + 0.80 * burst(t, 150, 80, 0.55)
    warm = lambda t: 41 + 27 * sum(gpu(t - 4 * i) for i in range(10)) / 10  # follows the load slowly
    yield "cpu.load", PERCENT, 10, lambda t: 100 * load(t)
    for c in range(CORES):
        yield f"cpu.core{c}.load", PERCENT, 10, lambda t, c=c: min(
            100, 100 * load(t) * (0.4 + 1.5 * wave(t, (0.8, 6 + c % 5, c * 0.37), (0.4, 2.7, c * 0.61)) ** 2)
        )
    used = lambda t: 32768 * (0.41 + 0.05 * wave(t, (0.8, 140, 0), (0.2, 23, 0.4)) + 0.10 * burst(t, 150, 80, 0.55))
    yield "mem.load", PERCENT, 10, lambda t: 100 * used(t) / 32768
    yield "mem.used", MIB, 1, used
    yield "mem.total", MIB, 1, lambda t: 32768
    yield "net.rx", KIBPS, 1, lambda t: 40 + 900 * wave(t, (0.5, 9, 0), (0.5, 4, 0.2)) ** 3 + 11000 * burst(t, 120, 34, 0.2)
    yield "net.tx", KIBPS, 1, lambda t: 25 + 260 * wave(t, (0.6, 11, 0.5), (0.4, 3, 0)) ** 2 + 800 * burst(t, 120, 34, 0.2)
    yield "disk.read", KIBPS, 1, lambda t: 300 * wave(t, (0.7, 8, 0), (0.3, 3, 0.1)) ** 4 + 52000 * burst(t, 70, 9, 0.4)
    yield "disk.write", KIBPS, 1, lambda t: 900 * wave(t, (0.6, 10, 0.3), (0.4, 4, 0.7)) ** 2 + 21000 * burst(t, 70, 12, 0.45)
    yield "disk.busy", PERCENT, 10, lambda t: 2 + 6 * wave(t, (1, 9, 0)) + 55 * burst(t, 70, 10, 0.42)
    yield "gpu.load", PERCENT, 10, lambda t: 100 * gpu(t)
    yield "gpu.mem.used", MIB, 1, lambda t: 1400 + 5200 * burst(t, 150, 80, 0.55)
    yield "gpu.mem.total", MIB, 1, lambda t: 12288
    yield "gpu.temp", CELSIUS, 1, warm
    yield "gpu.power", WATT, 10, lambda t: 28 + 190 * gpu(t)
    yield "gpu.clock", MHZ, 1, lambda t: 420 + 1500 * min(1, 1.4 * gpu(t))
    yield "gpu.fan", PERCENT, 10, lambda t: max(0, 2.2 * (warm(t) - 46))


MEDIA, VOLUME, HOTKEY, LAUNCH, POWER = range(5)
KINDS = {"hotkey": HOTKEY, "resolve": HOTKEY, "obs": HOTKEY, "launch": LAUNCH, "media": MEDIA, "volume": VOLUME}
GENERAL = [
    ("⏮ Poprzedni", MEDIA), ("⏯ Play/Pauza", MEDIA), ("⏭ Następny", MEDIA), ("⏹ Stop", MEDIA),
    ("🔉 Ciszej", VOLUME), ("🔊 Głośniej", VOLUME), ("🔇 Wycisz", VOLUME), ("🎤 Mikrofon", VOLUME),
    ("Menedżer zadań", HOTKEY), ("Zrzut ekranu", HOTKEY), ("Kalkulator", LAUNCH), ("Pobrane", LAUNCH),
]
SCENES = ["Gra", "Kamera", "Pulpit", "Zaraz wracam"]
SOUNDS = [("Mikrofon", False), ("Dźwięk pulpitu", False), ("Muzyka", True), ("Discord", False), ("Gra", False)]


def deck():
    """Buttons (label, kind, confirm), tabs (name, ids) and the live state of some, as the agent sends them."""
    buttons = [(label, kind, False) for label, kind in GENERAL]
    tabs = [("Ogólne", list(range(len(buttons))))]
    live = [state(7, False, "WŁĄCZONY")]
    presets = tomllib.loads((ROOT / "crates/agent/src/sections.toml").read_text(encoding="utf-8"))
    for section in presets["section"]:
        ids = []
        for b in section["button"]:
            id_ = len(buttons)
            ids.append(id_)
            buttons.append((b["label"], next(k for key, k in KINDS.items() if key in b), b.get("confirm", False)))
            live += obs(id_, b["obs"]) if "obs" in b else resolve(id_, b.get("resolve", ""))
        tabs.append((section["name"], ids))
    for label, confirm in [("Zablokuj", False), ("Uśpij", True), ("Uruchom ponownie", True), ("Wyłącz", True)]:
        buttons.append((label, POWER, confirm))
    return buttons, tabs, live


def state(id_, lit, words):
    return b"\x09" + varint(id_) + flag(lit) + text(words)


def label(id_, words):
    return b"\x0c" + varint(id_) + text(words)


def obs(id_, command):
    if command.startswith(("scene", "audio")):
        n = int(command.split()[1]) - 1
        if command.startswith("scene"):
            return [label(id_, SCENES[n]), state(id_, n == 0, "NA EKRANIE" if n == 0 else "")] if n < len(SCENES) else [label(id_, "")]
        if n >= len(SOUNDS):
            return [label(id_, "")]
        name, muted = SOUNDS[n]
        return [label(id_, name), state(id_, muted, "WYCISZONY" if muted else "WŁĄCZONY")]
    looks = {
        "record": (True, "NAGRYWA"), "pause": (False, ""), "stream": (False, "WYŁĄCZONA"), "mic": (False, "WŁĄCZONY"),
        "replaybuffer": (True, "WŁĄCZONE"), "replay": (False, "GOTOWE"),
    }
    out = [state(id_, *looks.get(command, (False, "")))]
    if command == "record":  # a clock at 12:34, running: the phone ticks it
        out.append(b"\x0d" + varint(id_) + b"\x01" + varint(754_000) + b"\x01")
    return out


def resolve(id_, command):
    if not command.startswith("workspacePrimaryWorkspace"):
        return []
    lit = command.endswith("Edit")
    return [state(id_, lit, "OTWARTA" if lit else "STRONA")]


OPEN, CODE, LINK, COPY = range(4)
NOTIFICATIONS = [
    ("Discord", "Kuba", "Gramy dziś o 20:00? Potrzebujemy jeszcze jednej osoby.", 40, [(OPEN, "Discord"), (COPY, "")]),
    ("Poczta", "Kod logowania", "Twój kod: 482913. Jest ważny przez 10 minut.", 180, [(OPEN, "Poczta"), (CODE, "482913"), (COPY, "")]),
    ("Steam", "Pobieranie zakończone", "Gra jest gotowa do uruchomienia.", 1500, [(OPEN, "Steam"), (COPY, "")]),
    ("Kalendarz", "Przegląd projektu", "Za 15 minut, https://example.com/spotkanie", 2700, [(OPEN, "Kalendarz"), (LINK, "example.com"), (COPY, "")]),
]
MIXER = [("Gra", 80, False, True), ("Discord", 65, False, True), ("Spotify", 45, False, True), ("Przeglądarka", 100, True, False), ("Dźwięki systemowe", 30, False, False)]


def greeting(catalog, tab):
    yield b"\x00" + varint(protocol_version()) + text("DEMO-PC") + many(
        varint(i) + text(key) + varint(unit) + varint(scale) for i, (key, unit, scale, _) in enumerate(catalog)
    )
    buttons, tabs, live = deck()
    yield b"\x02" + many(varint(i) + text(name) + varint(kind) + flag(ask) for i, (name, kind, ask) in enumerate(buttons))
    yield b"\x0a" + many(text(name) + many(varint(i) for i in ids) for name, ids in tabs)
    yield b"\x0b" + (b"\x01" + varint(tab) if tab is not None else b"\x00")
    yield b"\x04\x01" + text("Spotify") + text("Nocna jazda") + text("Zespół Demo") + flag(True) + varint(83_000) + varint(214_000)
    yield b"\x06" + flag(True) + text("") + many(
        varint(i + 1) + text(app) + text(title) + text(body) + varint(age) + many(varint(k) + text(what) for k, what in actions)
        for i, (app, title, body, age, actions) in enumerate(NOTIFICATIONS)
    )
    # An invented network card (a locally administered MAC address).
    yield b"\x08\x01" + text("Demo Ethernet") + bytes.fromhex("02005eabcdef") + bytes([192, 168, 0, 42]) + bytes([24]) + flag(True) + b"\x01\x01"
    yield from live


def audio():
    return b"\x05" + bytes([70]) + flag(False) + many(
        varint(1000 + i) + text(name) + bytes([volume]) + flag(muted) + flag(active)
        for i, (name, volume, muted, active) in enumerate(MIXER)
    )


def listen(conn, send):
    """Reads the phone's messages: presses are answered, the mixer is sent when asked for."""
    stream = conn.makefile("rb")
    while head := stream.read(4):
        body = stream.read(struct.unpack("<I", head)[0])
        if body[0] == 3:  # Invoke: the id's bytes are the same varint in the answer
            send(b"\x03" + body[1:] + flag(True) + text(""))
        elif body[0] in (4, 5, 6):
            send(audio())


def serve(conn, tab, started):
    lock = threading.Lock()

    def send(body):
        with lock:
            conn.sendall(frame(body))

    catalog = list(metrics())
    conn.recv(64)  # Subscribe
    for body in greeting(catalog, tab):
        send(body)
    threading.Thread(target=listen, args=(conn, send), daemon=True).start()
    while True:
        t = time.monotonic() - started + 1000
        values = many(varint(i) + zigzag(round(value(t) * scale)) for i, (_, _, scale, value) in enumerate(catalog))
        send(b"\x01" + varint(int(t * 1000)) + values)
        time.sleep(0.5)


def main():
    ap = argparse.ArgumentParser(description="A pretend Phone Deck agent with made-up data.")
    ap.add_argument("--port", type=int, default=PORT)
    ap.add_argument("--tab", help='deck tab to open, e.g. "obs"')
    args = ap.parse_args()
    names = [name.lower() for name, _ in deck()[1]]
    tab = names.index(args.tab.lower()) if args.tab else None
    server = socket.create_server(("127.0.0.1", args.port))
    print(f"demo agent on 127.0.0.1:{args.port}; tabs: {', '.join(names)}", flush=True)
    started = time.monotonic()
    while True:
        conn, _ = server.accept()
        print("phone connected", flush=True)
        try:
            serve(conn, tab, started)
        except OSError:
            print("phone gone", flush=True)


if __name__ == "__main__":
    main()
