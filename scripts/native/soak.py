#!/usr/bin/env python3
"""Ten shells with steady output, repeated transfers and reconnects, for as long
as asked. Samples memory, file descriptors, threads, stalls and errors.

    python3 -B scripts/native/soak.py --minutes 480     # the eight-hour run
"""

import json
import os
from pathlib import Path
import sys
import time

import harness
import ui
import bench

MIB = 1024 * 1024
# About 400 lines a second in each shell. The time comes last, so that the bottom
# of a pane differs from one look to the next.
OUTPUT = "while :; do seq 1 200; date +%T.%N; sleep 0.5; done"
HOSTS = ("Alpha", "Beta")

WATCH = """const errors = [];
window.__soak = {errors, committed: 0, bytes: 0, failed: [], stop: false, longestStallMs: 0, stalls: 0};
let last = performance.now();
setInterval(() => {
    const now = performance.now(), late = now - last - 100;
    last = now;
    if (late > 200) window.__soak.stalls++;
    window.__soak.longestStallMs = Math.max(window.__soak.longestStallMs, Math.round(late));
}, 100);
addEventListener('error', (e) => errors.push(String(e.message)));
addEventListener('unhandledrejection', (e) => errors.push(String(e.reason)));
for (const level of ['error', 'warn']) {
    const original = console[level];
    console[level] = (...a) => { errors.push(`${level}: ${a.map(String).join(' ')}`); original(...a); };
}"""

# One download after another from Alpha, each with a fresh id.
PUMP = """const [source, destination] = args;
const invoke = window.__TAURI_INTERNALS__.invoke;
let number = 0, current = null;
const step = async () => {
    const entry = (await invoke('transfer_list')).find((t) => t.id === current);
    if (entry && entry.status === 'Committed') { window.__soak.committed++; window.__soak.bytes += entry.total_bytes; }
    if (entry && entry.status === 'Failed') window.__soak.failed.push(entry.error);
    if (!window.__soak.stop && (!current || entry?.status === 'Committed' || entry?.status === 'Failed')) {
        await invoke('transfer_clear_completed');
        current = `soak-${number++}`;
        await invoke('transfer_enqueue', {spec: {id: current, sessionId: 'fixture-alpha', direction: 'download',
            sourcePath: source, destDir: destination, name: 'soak.bin', policy: 'overwrite'}});
    }
};
const loop = async () => { try { await step(); } catch (e) { window.__soak.failed.push(String(e)); }
    setTimeout(loop, 500); };
loop();"""


def ssh_leaf(number, host):
    return {"type": "leaf", "id": f"leaf{number}", "terminalId": f"term{number}", "kind": "ssh",
            "profileId": f"fixture-{host.lower()}", "title": host}


def process_sample(app):
    processes = []
    for pid in [app.pid, *harness.descendants(app.pid)]:
        try:
            name = Path(f"/proc/{pid}/comm").read_text().strip()
            status = Path(f"/proc/{pid}/status").read_text()
            rollup = Path(f"/proc/{pid}/smaps_rollup").read_text()
            descriptors = len(os.listdir(f"/proc/{pid}/fd"))
        except OSError:
            continue
        if name not in ("slopssh-tauri", "WebKitWebProces", "WebKitNetworkPr"):
            continue
        processes.append({
            "name": name, "fds": descriptors,
            "threads": int(status.split("Threads:")[1].split()[0]),
            "pss_mib": round(int(rollup.split("\nPss:")[1].split()[0]) / 1024, 1)})
    return processes


class Panes:
    def __init__(self, window):
        self.window = window
        self.click_to_focus_ms = []

    def boxes(self):
        return self.window.js("""return [...document.querySelectorAll('.pane:not(.hidden)')].map((p) => {
            const r = p.getBoundingClientRect();
            return {x: r.x, y: r.y, width: r.width, height: r.height, label: p.getAttribute('aria-label')}; })""")

    def start_output(self, index):
        box = self.boxes()[index]
        clicked = time.monotonic()
        self.window.x.click(box["x"] + box["width"] / 2,
                            box["y"] + self.window.menu_height + box["height"] / 2)
        # Keys may overtake a click while the page is busy drawing, so wait.
        self.window.wait("""const pane = document.querySelectorAll('.pane:not(.hidden)')[arguments[0]];
            return pane.contains(document.activeElement) && document.activeElement.tagName === 'TEXTAREA';""",
                         index, message=f"focus in pane {index}", timeout=60)
        self.click_to_focus_ms.append(round((time.monotonic() - clicked) * 1000))
        self.window.x.type(OUTPUT + "\n")
        # The page takes injected keys one by one; a click sent now would overtake them.
        time.sleep(2)

    def stalled(self):
        """Panes whose picture does not change over two seconds."""
        x = self.window.x
        regions = [(int(b["x"]) + 2, int(b["y"] + self.window.menu_height) + 30,
                    int(b["width"]) - 20, int(b["height"]) - 34) for b in self.boxes()]
        first = [x.region(*r) for r in regions]
        moved = [False] * len(regions)
        for _ in range(8):
            time.sleep(0.25)
            moved = [m or x.region(*r) != f for m, r, f in zip(moved, regions, first)]
        return [i for i, m in enumerate(moved) if not m]


def main(env, arguments):
    servers = {name: env.sshd(name.lower()) for name in HOSTS}
    kinds = ["local", "Alpha", "Beta", "local", "Alpha", "Beta", "local", "Alpha", "Beta", "local"]
    nodes = [bench.leaf(i) if kind == "local" else ssh_leaf(i, kind) for i, kind in enumerate(kinds)]
    bench.write_workspace(env, [{
        "type": "split", "id": "root", "direction": "row", "ratio": 0.5,
        "first": bench.stack("column", nodes[:5]), "second": bench.stack("column", nodes[5:])}])
    # Saved hosts first, then a restart so that the restored panes know them.
    saved = ui.workspace_file(env).read_text()
    ui.workspace_file(env).unlink()
    window = ui.start(env)
    for name, server in servers.items():
        window.app.invoke("create_session", {"session": env.session_info(name, server)})
    window.app.close()
    harness.wait_until(lambda: not env.x.main_window(), message="window gone")
    ui.workspace_file(env).write_text(saved)
    window = ui.start(env)
    window.wait("return document.querySelectorAll('.pane:not(.hidden)').length === 10")
    panes = Panes(window)

    def connect(name):
        """Presses Connect, Reconnect or Open shell on the host's panes until none does,
        accepting its key once."""
        for _ in range(len(kinds)):
            found = window.js("""const [port] = arguments;
                const button = [...document.querySelectorAll('.pane button, [role=status] button')].find((b) =>
                  /^(Connect|Reconnect|Open shell)$/.test(b.textContent.trim()) &&
                  b.closest('.pane')?.getAttribute('aria-label')?.includes(`:${port},`));
                // Small panes scroll their offline notice.
                if (button) { button.dataset.target = 'yes'; button.scrollIntoView({block: 'center'}); }
                return !!button;""", servers[name].port)
            if not found:
                return
            window.click("[data-target=yes]")
            time.sleep(1)
            if window.js("return !!document.querySelector('dialog[open] code')"):
                window.click("dialog[open] button", "Trust and remember")
            time.sleep(2)
            window.js("document.querySelector('[data-target]')?.removeAttribute('data-target')")
        window.shot(f"unconnected-{name}")
        raise RuntimeError(f"{name} panes still offer to connect")

    for name in HOSTS:
        connect(name)
    labels = [box["label"] for box in panes.boxes()]
    for index in range(10):
        panes.start_output(index)

    source, target = env.work / "soak-source.bin", env.work / "soak-target"
    with source.open("wb") as out:
        for _ in range(64):
            out.write(os.urandom(MIB))
    digest = bench.file_digest(source)
    target.mkdir(exist_ok=True)
    window.js(WATCH)
    window.app.js_async(PUMP, str(source), str(target))

    started = time.monotonic()
    ends = started + arguments.minutes * 60
    next_reconnect = started + arguments.reconnect_every
    samples, problems, reconnects, hash_checks = [], [], 0, 0

    def note(what):
        problem = {"minute": round((time.monotonic() - started) / 60, 1), "what": what}
        problems.append(problem)
        print(f"problem at {problem['minute']} min: {what}", flush=True)

    def write():
        log = (env.work / "app.log").read_text(errors="replace")
        page = window.js("return window.__soak")
        report = {
            "machine": harness.machine(), "asked_minutes": arguments.minutes,
            "ran_minutes": round((time.monotonic() - started) / 60, 1),
            "shells": {"local": kinds.count("local"), "ssh": len(kinds) - kinds.count("local")},
            "reconnects": reconnects, "transfers_committed": page["committed"],
            "transferred_mib": round(page["bytes"] / MIB), "transfer_failures": page["failed"][-20:],
            "hash_checks_passed": hash_checks,
            "event_loop_stalls_over_200ms": page["stalls"],
            "longest_event_loop_stall_ms": page["longestStallMs"],
            "page_errors": page["errors"][-20:], "page_error_count": len(page["errors"]),
            "click_to_focus_ms": panes.click_to_focus_ms,
            "log_errors": [line for line in log.splitlines()
                           if " ERROR" in line or "panicked" in line][-20:],
            "problems": problems, "samples": samples,
        }
        (env.work / "results.json").write_text(json.dumps(report, indent=1) + "\n")
        return report

    while time.monotonic() < ends and window.app.alive():
        time.sleep(max(0, min(arguments.sample_every, ends - time.monotonic())))
        stalled = panes.stalled()
        if stalled:
            note(f"panes without new output: {[labels[i] for i in stalled]}")
            window.shot(f"stalled-{len(problems)}")
        copy = target / "soak.bin"
        if copy.exists():
            # The name only ever holds a complete file.
            if bench.file_digest(copy) == digest:
                hash_checks += 1
            else:
                note("a committed download does not match its source")
        samples.append({"minute": round((time.monotonic() - started) / 60, 2),
                        "load": os.getloadavg()[0], "processes": process_sample(window.app)})
        write()
        if time.monotonic() >= next_reconnect and time.monotonic() < ends - 30:
            next_reconnect += arguments.reconnect_every
            name = HOSTS[reconnects % len(HOSTS)]
            try:
                servers[name].drop_connections()
                window.wait("return document.body.innerText.includes(arguments[0])",
                            f"The connection to {name} was lost", message="loss notice")
                connect(name)
                for index, kind in enumerate(kinds):
                    if kind == name:
                        panes.start_output(index)
                reconnects += 1
            except Exception as error:
                note(f"reconnecting {name}: {error}")
                window.shot(f"reconnect-{len(problems)}")

    if not window.app.alive():
        note("the application exited")
        return 1
    window.shot("end")
    report = write()
    # A running transfer is rightly asked about, so let the last one finish.
    window.js("window.__soak.stop = true")
    window.wait("return !document.body.innerText.includes('transfer(s)')", message="transfers to end",
                timeout=120)
    env.x.close_window(env.x.main_window()[0])
    try:
        window.app.wait_exit(30)
        harness.wait_until(lambda: not env.leftovers(), timeout=20, message="processes to end")
        report["clean_exit"] = True
    except TimeoutError as error:
        report["clean_exit"] = str(error)
    window.app.close()
    (env.work / "results.json").write_text(json.dumps(report, indent=1) + "\n")
    source.unlink()
    for path in target.iterdir():
        path.unlink()
    print(json.dumps({k: v for k, v in report.items() if k not in ("samples", "machine")}, indent=1))
    return 1 if problems or report["clean_exit"] is not True else 0


if __name__ == "__main__":
    parser = harness.parser(__doc__)
    parser.add_argument("--minutes", type=float, default=60)
    parser.add_argument("--sample-every", type=float, default=30, help="seconds")
    parser.add_argument("--reconnect-every", type=float, default=180, help="seconds")
    sys.exit(harness.run(main, parser.parse_args(), "soak"))
