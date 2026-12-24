#!/usr/bin/env python3
"""Measures the release binary against the budgets in PLAN.md.

Latencies are taken from the X server: from injecting a key to the pixels that
show its effect. Everything is drawn in software on a virtual display, so the
numbers are comparable with each other, not with a real screen.
"""

import json
import math
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

import harness
import ui

MIB = 1024 * 1024
SECTIONS = {}
RESULTS = {}


def section(function):
    SECTIONS[function.__name__] = function
    return function


def stats(samples, unit="ms"):
    ordered = sorted(samples)

    def rank(share):
        return round(ordered[max(0, math.ceil(share * len(ordered)) - 1)], 2)

    return {"n": len(ordered), "unit": unit, "min": round(ordered[0], 2), "p50": rank(0.5),
            "p95": rank(0.95), "max": round(ordered[-1], 2), "samples": [round(s, 2) for s in samples]}


# ------------------------------------------------------------- the profile

def leaf(number):
    return {"type": "leaf", "id": f"leaf{number}", "terminalId": f"term{number}", "kind": "local",
            "profileId": None, "title": f"Shell {number}"}


def stack(direction, nodes):
    """Equal shares of the space, as nested two-way splits."""
    if len(nodes) == 1:
        return nodes[0]
    return {"type": "split", "id": f"{direction}-{nodes[0].get('id')}", "direction": direction,
            "ratio": 1 / len(nodes), "first": nodes[0], "second": stack(direction, nodes[1:])}


def write_workspace(env, roots):
    path = ui.workspace_file(env)
    path.parent.mkdir(parents=True, exist_ok=True)
    tabs = []
    for number, root in enumerate(roots):
        first = root
        while first["type"] == "split":
            first = first["first"]
        tabs.append({"id": f"tab{number}", "title": first["title"], "root": root,
                     "focusedLeafId": first["id"], "zoomedLeafId": None})
    path.write_text(json.dumps({"version": 2, "tabs": tabs, "activeTabId": "tab0" if tabs else None}))


# ------------------------------------------------------- without WebDriver

class Direct:
    """The application started the way a user starts it."""

    def __init__(self, env):
        self.env = env
        self.started = time.perf_counter()
        with (env.work / "app.log").open("a") as log:
            self.process = subprocess.Popen([env.config["binary"]], stdout=log, stderr=log)

    def tree(self):
        return [self.process.pid, *harness.descendants(self.process.pid)]

    def shells(self):
        return sum(1 for pid in harness.descendants(self.process.pid)
                   if Path(f"/proc/{pid}/comm").exists()
                   and Path(f"/proc/{pid}/comm").read_text().strip() == "bash")

    def close(self):
        members = self.tree()
        self.process.send_signal(signal.SIGKILL)
        self.process.wait()
        for pid in members[1:]:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        harness.wait_until(lambda: not self.env.x.main_window(), message="window gone")


def lit(data):
    """A dark terminal with something written on it."""
    greens = data[1::4]
    dark = sum(1 for value in greens if value < 70)
    bright = sum(1 for value in greens if value > 140)
    return dark > 0.6 * len(greens) and bright >= 8


def wait_for(condition, timeout=20, interval=0.001, message="condition"):
    deadline = time.perf_counter() + timeout
    while time.perf_counter() < deadline:
        if condition():
            return time.perf_counter()
        time.sleep(interval)
    raise TimeoutError(f"timed out waiting for {message}")


def stable(read, quiet=0.25, timeout=20):
    """Waits until `read()` stops changing; returns (value, time of the last change)."""
    value, changed = read(), time.perf_counter()
    deadline = changed + timeout
    while time.perf_counter() - changed < quiet:
        if time.perf_counter() > deadline:
            raise TimeoutError("the screen never settled")
        time.sleep(0.002)
        now = read()
        if now != value:
            value, changed = now, time.perf_counter()
    return value, changed


def geometry(window, pane=".terminal-panel.active, .pane:not(.hidden)[data-focused]"):
    """Screen position of the focused terminal and the size of one cell."""
    return window.js("""const area = [...document.querySelectorAll('.xterm-helper-textarea')]
            .find((e) => e === document.activeElement);
        const screen = area.closest('.xterm-screen').getBoundingClientRect();
        const cell = area.getBoundingClientRect();
        return {x: screen.x, y: screen.y, width: screen.width, height: screen.height,
                cellWidth: cell.width, cellHeight: cell.height};""")


def screen_region(window, box):
    """Rounds a page rectangle to screen pixels."""
    return (int(box[0]), int(box[1] + window.menu_height), max(1, int(box[2])), max(1, int(box[3])))


# ----------------------------------------------------------------- startup

@section
def startup(env, arguments):
    write_workspace(env, [leaf(1)])
    window = ui.start(env)
    window.terminal_ready()
    g = geometry(window)
    region = screen_region(window, (g["x"], g["y"], 6 * g["cellWidth"], g["cellHeight"]))
    window.app.close()
    harness.wait_until(lambda: not env.x.main_window(), message="window gone")

    samples, mapped = [], []
    probe = Path(os.environ["HOME"]) / "usable"
    for run in range(arguments.starts + 1):
        probe.unlink(missing_ok=True)
        app = Direct(env)
        seen = wait_for(env.x.main_window, message="window")
        prompt = wait_for(lambda: lit(env.x.region(*region)), message="prompt on screen")
        env.x.type("touch ~/usable\n")
        wait_for(probe.exists, message="the prompt to take input")
        app.close()
        if run:  # The first one fills the file cache and is not counted.
            mapped.append((seen - app.started) * 1000)
            samples.append((prompt - app.started) * 1000)
    return {"warm_launch_to_visible_prompt": stats(samples),
            "warm_launch_to_window": stats(mapped),
            "cold": "not measured: dropping the file cache needs root or a reboot",
            "budget": "warm p95 <= 1500 ms"}


# -------------------------------------------------------------- keystrokes

def echo_latencies(window, env, count):
    g = geometry(window)
    env.x.key("l", "Control_L")
    time.sleep(0.5)
    g = geometry(window)
    row = screen_region(window, (g["x"], g["y"], g["width"], g["cellHeight"]))

    def read():
        return env.x.region(*row)

    empty, _ = stable(read)
    samples, lost = [], 0
    before = empty
    for number in range(count):
        started = time.perf_counter()
        env.x.key("a")
        try:
            samples.append((wait_for(lambda: read() != before, timeout=2, interval=0.0002)
                            - started) * 1000)
        except TimeoutError:
            lost += 1
        time.sleep(0.008)
        before = read()
        if number % 40 == 39:
            env.x.key("u", "Control_L")
            before, _ = stable(read, quiet=0.1)
    env.x.key("u", "Control_L")
    time.sleep(0.3)
    return dict(stats(samples), no_echo_within_2s=lost)


def open_remote(env, window, server):
    window.app.invoke("create_session", {"session": env.session_info("Alpha", server)})
    # The list is read at startup.
    window.js("location.reload()")
    time.sleep(1.5)
    window.click("nav button", "Alpha")
    window.wait("return !!document.querySelector('dialog[open] code')")
    window.click("dialog[open] button", "Trust and remember")
    window.terminal_ready()
    time.sleep(1)


def new_window(env, name, server=None):
    """A fresh profile with one local shell and, optionally, one saved host."""
    write_workspace(env, [leaf(1)])
    sessions = ui.workspace_file(env).with_name("sessions.json")
    sessions.unlink(missing_ok=True)
    window = ui.start(env)
    window.terminal_ready()
    if server:
        window.app.invoke("create_session", {"session": env.session_info("Alpha", server)})
        window.app.close()
        harness.wait_until(lambda: not env.x.main_window(), message="window gone")
        write_workspace(env, [leaf(1)])
        window = ui.start(env)
        window.terminal_ready()
    return window


def connect(window):
    window.click("nav button", "Alpha")
    window.wait("return !!document.activeElement && (!!document.querySelector('dialog[open] code')"
                " || document.activeElement.className === 'xterm-helper-textarea')")
    if window.js("return !!document.querySelector('dialog[open] code')"):
        window.click("dialog[open] button", "Trust and remember")
    window.terminal_ready()
    time.sleep(1.5)


LOAD = """const [sessionId, source, destination] = args;
const invoke = window.__TAURI_INTERNALS__.invoke;
let number = 0;
window.__load = {bytes: 0, stop: false};
const next = () => invoke('transfer_enqueue', {spec: {id: `load-${number++}`, sessionId,
    direction: 'download', sourcePath: source, destDir: destination, name: 'load.bin',
    policy: 'overwrite'}});
await next();
window.__load.timer = setInterval(async () => {
    const all = await invoke('transfer_list');
    const last = all.find((t) => t.id === `load-${number - 1}`);
    if (last?.status === 'Committed') { window.__load.bytes += last.total_bytes; await next(); }
    if (last?.status === 'Failed') window.__load.error = last.error;
}, 100);"""


@section
def keystrokes(env, arguments):
    server = env.sshd("keys")
    window = new_window(env, "keys", server)
    result = {"local_idle": echo_latencies(window, env, arguments.keys)}
    connect(window)
    result["loopback_idle"] = echo_latencies(window, env, arguments.keys)

    source = env.work / "load-source.bin"
    with source.open("wb") as out:
        for _ in range(256):
            out.write(os.urandom(MIB))
    target = env.work / "load-target"
    target.mkdir(exist_ok=True)
    window.app.js_async(LOAD, "fixture-alpha", str(source), str(target))
    time.sleep(1)
    for name in ("loopback_during_transfer", "local_during_transfer"):
        if name.startswith("local"):
            window.click("[role=tab]", "Shell 1")
            window.terminal_ready()
        started, before = time.perf_counter(), window.js("return window.__load.bytes")
        result[name] = echo_latencies(window, env, arguments.keys)
        moved = window.js("return window.__load.bytes") - before
        result[name]["transfer_mib_per_s"] = round(moved / MIB / (time.perf_counter() - started), 1)
        result[name]["transfer_error"] = window.js("return window.__load.error ?? null")
    window.app.close()
    source.unlink()
    for path in target.iterdir():
        path.unlink()
    result["budget"] = "p95: local <= 35 ms, loopback <= 50 ms, during a transfer <= 80 ms"
    return result


# -------------------------------------------------------------- pane focus

@section
def focus(env, arguments):
    left = stack("column", [leaf(i) for i in range(1, 6)])
    right = stack("column", [leaf(i) for i in range(6, 11)])
    write_workspace(env, [{"type": "split", "id": "root", "direction": "row", "ratio": 0.5,
                           "first": left, "second": right}])
    window = ui.start(env)
    window.wait("return document.querySelectorAll('.pane:not(.hidden) .xterm-screen').length === 10")
    window.terminal_ready()
    time.sleep(2)
    cell = geometry(window)
    boxes = window.js("""return [...document.querySelectorAll('.pane:not(.hidden) .xterm-screen')]
        .map((e) => { const r = e.getBoundingClientRect(); return [r.x, r.y]; })""")
    # Left column top to bottom, then the right column.
    boxes.sort()
    width, height = cell["cellWidth"], cell["cellHeight"]
    typed = [0] * 10

    def cell_at(pane, column):
        x, y = boxes[pane]
        return screen_region(window, (x + column * width + 1, y + 1, width - 2, height - 2))

    moves = [("Down", p) for p in (1, 2, 3, 4)] + [("Right", 9)] + \
            [("Up", p) for p in (8, 7, 6, 5)] + [("Left", 0)]
    visible, echoed, misrouted = [], [], 0
    for number in range(arguments.switches):
        key, pane = moves[number % len(moves)]
        column = 3 + typed[pane]  # The prompt is three cells.
        watched = [cell_at(pane, column), cell_at(pane, column + 1)]
        before = [env.x.region(*r) for r in watched]
        others = [cell_at(i, 3 + typed[i] + 1) for i in range(10) if i != pane]
        idle = [env.x.region(*r) for r in others]
        started = time.perf_counter()
        env.x.key(key, "Control_L", "Shift_L")
        env.x.key("a")
        shown = wait_for(lambda: env.x.region(*watched[0]) != before[0], interval=0.0002)
        arrived = wait_for(lambda: env.x.region(*watched[1]) != before[1], interval=0.0002)
        visible.append((shown - started) * 1000)
        echoed.append((arrived - started) * 1000)
        typed[pane] += 1
        time.sleep(0.15)
        misrouted += sum(env.x.region(*r) != old for r, old in zip(others, idle))
    # What each shell really received.
    received = []
    for pane in range(10):
        x, y = boxes[pane]
        env.x.click(x + 40, y + window.menu_height + 2.5 * height)
        time.sleep(0.2)
        received.append(window.screen_text().split("\n")[0].count("a"))
    window.app.close()
    return {"key_to_target_cursor": stats(visible), "key_to_echo_in_target": stats(echoed),
            "misrouted": misrouted, "typed_per_pane": typed, "received_per_pane": received,
            "budget": "p95 <= 75 ms, no misroutes"}


# ------------------------------------------------------------------ output

COLLECT = """const [event] = args;
window.__out = {chunks: [], times: []};
const handler = window.__TAURI_INTERNALS__.transformCallback((e) => {
    window.__out.chunks.push(e.payload); window.__out.times.push(Date.now()); });
await window.__TAURI_INTERNALS__.invoke('plugin:event|listen',
    {event, target: {kind: 'Any'}, handler});"""

EVENTS = """const names = [];
for (const name of Object.getOwnPropertyNames(window)) {
    let value; try { value = window[name]; } catch { continue; }
    if (value && typeof value === 'object')
        names.push(...Object.getOwnPropertyNames(value).filter((k) => k.startsWith('terminal-output-')));
}
return names;"""

ENDED = """const chunks = window.__out.chunks;
let tail = '';
for (let i = chunks.length - 1; i >= 0 && tail.length < 4096; i--) tail = atob(chunks[i]) + tail;
return tail.includes('\\x01E\\x01');"""

DIGEST = """const parts = window.__out.chunks.map((c) => Uint8Array.from(atob(c), (ch) => ch.charCodeAt(0)));
const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
let at = 0; for (const p of parts) { all.set(p, at); at += p.length; }
const find = (marker, from) => { for (let i = from; i < all.length - 2; i++)
    if (all[i] === 1 && all[i + 1] === marker && all[i + 2] === 1) return i; return -1; };
const start = find(66, 0), end = find(69, start + 3);
const body = all.subarray(start + 3, end);
const hash = [...new Uint8Array(await crypto.subtle.digest('SHA-256', body))]
    .map((b) => b.toString(16).padStart(2, '0')).join('');
return {bytes: body.length, sha256: hash, chunks: parts.length, received: all.length};"""


def flood(env, window, event, source, digest):
    window.app.js_async(COLLECT, event)
    env.x.type("clear\n")
    time.sleep(0.5)
    window.js("window.__out.chunks.length = 0; window.__out.times.length = 0;")
    env.x.type(f"stty -onlcr; printf '\\001B\\001'; cat {source}; printf '\\001E\\001'; stty onlcr")
    time.sleep(0.5)
    started = time.time() * 1000
    env.x.key("Return")
    harness.wait_until(lambda: window.js(ENDED), timeout=600, interval=0.3,
                       message="the end of the stream")
    finished = window.js("return window.__out.times.at(-1)")
    measured = window.app.js_async(DIGEST)
    seconds = (finished - started) / 1000
    return {"sent_bytes": source.stat().st_size, "received_bytes": measured["bytes"],
            "identical": measured["sha256"] == digest, "seconds": round(seconds, 2),
            "mib_per_s": round(source.stat().st_size / MIB / seconds, 2),
            "mean_chunk_bytes": round(measured["received"] / measured["chunks"])}


def interrupts(env, window, trials):
    g = geometry(window)
    area = screen_region(window, (g["x"], g["y"], g["width"] / 2, g["height"]))
    backend, screen, stale = [], [], []
    for _ in range(trials):
        env.x.type("clear\n")
        time.sleep(0.5)
        env.x.type("seq 1 1000000000\n")
        time.sleep(1.5)
        window.js("window.__out.chunks.length = 0; window.__out.times.length = 0;")
        time.sleep(0.2)
        wall = time.time() * 1000
        started = time.perf_counter()
        env.x.key("c", "Control_L")
        _, last = stable(lambda: env.x.region(*area), quiet=0.5, timeout=60)
        screen.append((last - started) * 1000)
        stale.append(window.js("""return window.__out.chunks.reduce((n, c, i) =>
            window.__out.times[i] >= arguments[0] ? n + atob(c).length : n, 0);""", wall) / 1024)
        arrived = window.js("""const i = window.__out.chunks.findLastIndex((c) => atob(c).includes('$ '));
            return i < 0 ? null : window.__out.times[i];""")
        backend.append(arrived - wall)
    return {"key_to_prompt_received": stats(backend), "key_to_screen_settled": stats(screen),
            "output_delivered_after_the_key": stats(stale, "KiB")}


@section
def output(env, arguments):
    import base64
    import hashlib

    source = env.work / "stream.txt"
    with source.open("wb") as out:
        remaining = arguments.stream_mib * MIB
        while remaining:
            block = base64.encodebytes(os.urandom(57 * 4096))[:remaining]
            out.write(block)
            remaining -= len(block)
    digest = hashlib.sha256(source.read_bytes()).hexdigest()

    server = env.sshd("output")
    window = new_window(env, "output", server)
    result = {}
    local_event = window.js(EVENTS)[0]
    result["local"] = flood(env, window, local_event, source, digest)
    result["local"]["interrupt"] = interrupts(env, window, arguments.interrupts)
    window.js("location.reload()")
    time.sleep(2)
    local = set(window.js(EVENTS))
    connect(window)
    remote_event = (set(window.js(EVENTS)) - local).pop()
    result["loopback"] = flood(env, window, remote_event, source, digest)
    result["loopback"]["interrupt"] = interrupts(env, window, arguments.interrupts)
    window.app.close()
    source.unlink()
    result["budget"] = "no missing bytes; interrupt acknowledged within 250 ms on loopback"
    return result


# ------------------------------------------------------- idle CPU and memory

def cpu_ticks(pids):
    total = 0
    for pid in pids:
        try:
            fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        except OSError:
            continue
        total += int(fields[11]) + int(fields[12])
    return total


def memory(app):
    """Proportional set size of the application and everything it started."""
    processes = []
    for pid in app.tree():
        try:
            rollup = Path(f"/proc/{pid}/smaps_rollup").read_text()
            name = Path(f"/proc/{pid}/comm").read_text().strip()
        except OSError:
            continue
        values = {line.split(":")[0]: int(line.split()[1]) for line in rollup.splitlines()[1:]}
        processes.append({"name": name, "pss_kib": values["Pss"],
                          "private_kib": values["Private_Clean"] + values["Private_Dirty"],
                          "shared_kib": values["Shared_Clean"] + values["Shared_Dirty"]})
    totals = {key: round(sum(p[key] for p in processes) / 1024, 1)
              for key in ("pss_kib", "private_kib", "shared_kib")}
    return {"pss_mib": totals["pss_kib"], "private_mib": totals["private_kib"],
            "shared_mib": totals["shared_kib"], "processes": processes}


def idle_cpu(app, seconds):
    pids = app.tree()
    before, started = cpu_ticks(pids), time.monotonic()
    time.sleep(seconds)
    spent = (cpu_ticks(pids) - before) / os.sysconf("SC_CLK_TCK")
    return round(100 * spent / (time.monotonic() - started), 2)


def tabs_open(env):
    try:
        return len(ui.saved_workspace(env)["tabs"])
    except (OSError, ValueError):
        return -1


@section
def footprint(env, arguments):
    write_workspace(env, [leaf(1)])
    app = Direct(env)
    wait_for(lambda: app.shells() == 1, message="first shell")
    time.sleep(arguments.settle)

    def open_tab():
        count = app.shells()
        env.x.key("t", "Control_L", "Shift_L")
        wait_for(lambda: app.shells() == count + 1, interval=0.02, message="a new shell")
        time.sleep(0.25)

    def close_tab():
        count = app.shells()
        env.x.key("x", "Control_L", "Shift_L")
        wait_for(lambda: app.shells() == count - 1, interval=0.02, message="a shell to end")
        time.sleep(0.25)

    result = {"one_tab": memory(app)}
    result["one_tab"]["idle_cpu_percent_of_one_core"] = idle_cpu(app, arguments.idle)
    for _ in range(9):
        open_tab()
    time.sleep(arguments.settle)
    assert tabs_open(env) == 10, f"expected ten tabs, have {tabs_open(env)}"
    result["ten_tabs"] = memory(app)
    result["ten_tabs"]["idle_cpu_percent_of_one_core"] = idle_cpu(app, arguments.idle)
    for _ in range(9):
        close_tab()
    time.sleep(arguments.settle)
    result["back_to_one_tab"] = memory(app)
    for number in range(arguments.cycles):
        open_tab()
        close_tab()
        if number == arguments.cycles // 2:
            result["half_way_through_cycles"] = memory(app)
    time.sleep(arguments.settle)
    assert app.shells() == 1 and tabs_open(env) == 1, "tabs were left behind"
    result["after_cycles"] = memory(app)
    result["cycles"] = arguments.cycles
    for label, base in (("growth_percent_over_one_tab", "one_tab"),
                        ("growth_percent_over_back_to_one_tab", "back_to_one_tab")):
        result[label] = round(100 * (result["after_cycles"]["pss_mib"] / result[base]["pss_mib"] - 1), 1)
    app.close()
    result["budget"] = "idle CPU < 1% of one core; retained growth <= 10% after settling"
    return result


# --------------------------------------------------------------------- SFTP

def transfer(window, number, direction, source, destination, name):
    spec = {"id": f"bench-{number}", "sessionId": "fixture-alpha", "direction": direction,
            "sourcePath": str(source), "destDir": str(destination), "name": name,
            "policy": "overwrite"}
    started = time.perf_counter()
    window.app.invoke("transfer_enqueue", {"spec": spec})

    def done():
        for entry in window.app.invoke("transfer_list"):
            if entry["id"] == spec["id"]:
                if entry["status"] == "Failed":
                    raise RuntimeError(entry["error"])
                return entry["status"] == "Committed"
        return False

    return wait_for(done, timeout=900, interval=0.05, message="transfer") - started


def file_digest(path):
    return subprocess.run(["sha256sum", str(path)], capture_output=True, text=True,
                          check=True).stdout.split()[0]


@section
def sftp(env, arguments):
    server = env.sshd("sftp")
    window = new_window(env, "sftp", server)
    connect(window)
    source = env.work / "big.bin"
    with source.open("wb") as out:
        for _ in range(arguments.sftp_mib):
            out.write(os.urandom(MIB))
    digest = file_digest(source)
    target = env.work / "sftp-target"
    target.mkdir(exist_ok=True)
    command = ["sftp", "-F", "/dev/null", "-q", "-i", str(env.client_key), "-P", str(server.port),
               "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null",
               "-o", "IdentitiesOnly=yes", "-b", "-", f"{os.environ.get('USER') or harness.getpass.getuser()}@127.0.0.1"]
    runs = []
    for number in range(arguments.sftp_runs):
        for direction, verb in (("download", "get"), ("upload", "put")):
            entry = {"run": number + 1, "direction": direction, "load_before": os.getloadavg()[0]}
            for client in ("app", "sftp"):
                destination = target / f"{client}.bin"
                destination.unlink(missing_ok=True)
                os.sync()
                if client == "app":
                    seconds = transfer(window, f"{number}-{direction}", direction, source, target,
                                       destination.name)
                else:
                    started = time.perf_counter()
                    subprocess.run(command, input=f"{verb} {source} {destination}\n", text=True,
                                   check=True, capture_output=True)
                    seconds = time.perf_counter() - started
                entry[f"{client}_mib_per_s"] = round(arguments.sftp_mib / seconds, 1)
                entry[f"{client}_hash_matches"] = file_digest(destination) == digest
                destination.unlink()
            runs.append(entry)
    window.app.close()
    source.unlink()
    result = {"file_mib": arguments.sftp_mib, "runs": runs}
    for direction in ("download", "upload"):
        chosen = [r for r in runs if r["direction"] == direction]
        app = sorted(r["app_mib_per_s"] for r in chosen)[len(chosen) // 2]
        reference = sorted(r["sftp_mib_per_s"] for r in chosen)[len(chosen) // 2]
        result[direction] = {"app_median_mib_per_s": app, "sftp_median_mib_per_s": reference,
                             "percent_of_sftp": round(100 * app / reference, 1)}
    result["budget"] = "median >= 80% of the sftp command, matching hashes"
    return result


# ---------------------------------------------------------------------- IPC

ROUND_TRIPS = """const samples = [];
for (let i = 0; i < 500; i++) {
    const started = performance.now();
    await window.__TAURI_INTERNALS__.invoke('get_version');
    samples.push(performance.now() - started);
}
return samples;"""

TRANSPORT = """const [binary, chunk, total] = args;
const internals = window.__TAURI_INTERNALS__;
let received = 0, finish;
const done = new Promise((resolve) => { finish = resolve; });
const count = (n) => { received += n; if (received >= total) finish(); };
const channel = internals.transformCallback((m) => { if (m.message !== undefined) count(m.message.byteLength); });
const listener = internals.transformCallback((e) => {
    const text = atob(e.payload);
    const bytes = new Uint8Array(text.length);
    for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
    count(bytes.length);
});
await internals.invoke('plugin:event|listen', {event: 'ipc-bench', target: {kind: 'Any'}, handler: listener});
const started = performance.now();
await internals.invoke('ipc_bench', {binary, chunk, total, onData: `__CHANNEL__:${channel}`});
await done;
return performance.now() - started;"""


@section
def ipc(env, arguments):
    write_workspace(env, [])
    window = ui.start(env)
    result = {"invoke_round_trip": stats(window.app.js_async(ROUND_TRIPS))}
    try:
        window.app.js_async(TRANSPORT, False, 1024, 1024)
    except harness.WebDriverError as error:
        result["transport"] = f"not measured: build with --features ipc-bench ({error})"
        window.app.close()
        return result
    result["transport"] = []
    for chunk in (512, 4096, 32768, 65536):
        # Small messages are far slower; keep each run within the driver's time limit.
        total = min(32 * MIB, chunk * 4096)
        entry = {"chunk_bytes": chunk, "total_mib": total // MIB}
        for name, binary in (("base64_events", False), ("binary_channel", True)):
            times = []
            for _ in range(3):
                window.js("location.reload()")
                time.sleep(1)
                times.append(window.app.js_async(TRANSPORT, binary, chunk, total))
            entry[f"{name}_mib_per_s"] = round(total / MIB / (sorted(times)[1] / 1000), 1)
        result["transport"].append(entry)
    window.app.close()
    return result


@section
def size(env, arguments):
    return {"binary_bytes": Path(env.config["binary"]).stat().st_size,
            "baseline_0_5_2_bytes": 57786288}


# ----------------------------------------------------------------------------

def main(env, arguments):
    # A blinking cursor would look like an echo to the pixel probe. GTK's setting
    # is what the terminal sees as reduced motion.
    gtk = Path(os.environ["XDG_CONFIG_HOME"]) / "gtk-3.0"
    gtk.mkdir(parents=True, exist_ok=True)
    (gtk / "settings.ini").write_text("[Settings]\ngtk-enable-animations=0\n")
    results = {"machine": harness.machine(), "binary": str(env.config["binary"]), "sections": {}}
    failed = False
    for name in arguments.only or list(SECTIONS):
        load = os.getloadavg()
        started = time.monotonic()
        print(f"{name} (load {load[0]:.2f}) ...", flush=True)
        try:
            entry = SECTIONS[name](env, arguments)
        except Exception as error:
            import traceback
            traceback.print_exc()
            env.x.screenshot(env.work / f"failed-{name}.png")
            entry, failed = {"error": f"{type(error).__name__}: {error}"}, True
            for app in env.apps:
                app.close()
        entry["load_average"] = {"before": load, "after": os.getloadavg()}
        entry["seconds"] = round(time.monotonic() - started)
        results["sections"][name] = entry
        (env.work / "results.json").write_text(json.dumps(results, indent=1) + "\n")
    return 1 if failed else 0


if __name__ == "__main__":
    parser = harness.parser(__doc__)
    parser.add_argument("only", nargs="*", metavar="section",
                        help="startup keystrokes focus output footprint sftp ipc size")
    for flag, default in [("starts", 20), ("keys", 1000), ("switches", 100), ("stream-mib", 100),
                          ("interrupts", 10), ("settle", 30), ("idle", 60), ("cycles", 100),
                          ("sftp-mib", 1024), ("sftp-runs", 3)]:
        parser.add_argument(f"--{flag}", type=int, default=default)
    sys.exit(harness.run(main, parser.parse_args(), "bench"))
