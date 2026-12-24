#!/usr/bin/env python3
"""Functional run of the release binary: first launch, shells, SSH, panes,
files, tools, restart, migration and every way of quitting.

Writes results.json and screenshots. Exits non-zero when a check fails.
"""

import ctypes
import getpass
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import traceback

import harness
import ui

CHECKS = []
# Scenarios leave the running app here for the next one.
STATE = {}


def scenario(function):
    CHECKS.append(function)
    return function


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else None


def app_home():
    return Path(os.environ["HOME"])


def remote_home():
    return harness.SANDBOX / "home/remote"


def fresh(env, name="app"):
    """Ends the running app, if any, and starts another one."""
    if STATE.get(name):
        STATE[name].app.close()
    STATE[name] = ui.start(env)
    return STATE[name]


def quit_cleanly(env, window, within=20):
    """The app is expected to be on its way out: nothing may be left of it."""
    window.app.wait_exit(within)
    # A hung web process is ended by WebKit's own watchdog after ten seconds.
    harness.wait_until(lambda: not env.leftovers(), timeout=20,
                       message=f"no process left, found {env.leftovers()}")
    for server in env.servers:
        sockets = subprocess.run(["ss", "-Htn", "state", "established", f"( sport = :{server.port} )"],
                                 capture_output=True, text=True).stdout.strip()
        check(not sockets, f"sockets still open to {server.name}: {sockets}")
    window.app.close()
    STATE.pop("app", None)


def close_button(env):
    env.x.close_window(env.x.main_window()[0])


@scenario
def first_launch(env):
    config = Path(os.environ["XDG_CONFIG_HOME"]) / "slopssh"
    check(not config.exists(), "the profile is not empty")
    window = fresh(env)
    window.wait("return document.body.innerText.includes('No open terminals')")
    window.shot("01-first-launch")
    # A policy without ipc: makes Tauri fall back to its slower message channel.
    blocked = window.app.js_async("""const blocked = [];
        document.addEventListener('securitypolicyviolation', (e) => blocked.push(e.blockedURI));
        await fetch(window.__TAURI_INTERNALS__.convertFileSrc('get_version', 'ipc'),
                    {method: 'POST', body: '{}'}).catch(() => {});
        await new Promise((resolve) => setTimeout(resolve, 200));
        return blocked;""")
    check(not blocked, f"the content security policy blocks IPC: {blocked}")
    status = window.app.invoke("credential_status")
    check(status["mode"] == "session_only", f"no secret service runs, yet mode is {status['mode']}")


@scenario
def local_shell(env):
    window = STATE["app"]
    window.click("button.btn.primary", "Local shell")
    out = app_home() / "out"
    check(window.run("printf '%s %s' \"$TERM\" \"$COLORTERM\"", out) == "xterm-256color truecolor",
          f"terminal type is {out.read_text()!r}")

    window.run("sleep 30")
    started = time.monotonic()
    window.key("c", "Control_L")
    check(window.run("echo interrupted", out, timeout=5) == "interrupted", "no prompt after Ctrl+C")
    check(time.monotonic() - started < 5, "Ctrl+C did not interrupt sleep")

    rows, columns = map(int, window.run("stty size", out).split())
    handle = env.x.main_window()[0]
    env.x.x.XResizeWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_uint, ctypes.c_uint]
    env.x.x.XResizeWindow(env.x.display, handle, 900, 600)
    env.x.x.XFlush(env.x.display)
    time.sleep(1)
    small = tuple(map(int, window.run("stty size", out).split()))
    check(small[0] < rows and small[1] < columns, f"resize: {rows}x{columns} -> {small}")
    window.shot("02-resized")
    env.x.x.XResizeWindow(env.x.display, handle, 1280, 800)
    env.x.x.XFlush(env.x.display)
    time.sleep(1)


@scenario
def full_screen_programs(env):
    """The alternate screen, cursor keys, resizing and control keys, as programs use them."""
    window = STATE["app"]
    home = app_home()
    (home / "long.txt").write_text("".join(f"row-{n}\n" for n in range(1, 501)))
    window.run("clear; echo before-the-programs")

    ran = []
    if shutil.which("less"):
        window.run("less long.txt")
        for _ in range(3):
            window.key("Down", pause=0.1)
        text = window.screen_text()
        check("row-4\n" in text and "row-3\n" not in text, f"less did not scroll by rows: {text[:200]!r}")
        check("before-the-programs" not in text, "less is not on the alternate screen")
        window.shot("02-less")
        window.key("q")
        ran.append("less")
    if shutil.which("nano"):
        window.run("nano --ignorercfiles note.txt")
        window.x.type("first")
        window.key("Return")
        window.x.type("second")
        window.key("Up")
        window.key("Home")
        window.x.type("the ")
        window.key("o", "Control_L")
        window.key("Return")
        window.key("x", "Control_L")
        check((home / "note.txt").read_text() == "the first\nsecond\n",
              f"nano saved {(home / 'note.txt').read_text()!r}")
        ran.append("nano")

    window.run("echo after-the-programs")
    text = window.screen_text()
    check(text.find("before-the-programs") >= 0 and "after-the-programs" in text and "row-4" not in text,
          f"the shell's screen did not come back: {text[:300]!r}")
    # Last, because top redraws the normal screen and leaves its output there.
    if shutil.which("top"):
        window.run("top -d 0.5")
        time.sleep(1.5)
        text = window.screen_text()
        check("load average" in text and "PID" in text, f"top shows {text[:200]!r}")
        window.shot("02-top")
        window.key("q")
        ran.append("top")
    return "passed" if ran else "skipped: needs less, top or nano"


@scenario
def clipboard(env):
    window = STATE["app"]
    pasted = app_home() / "pasted"
    for name, paste in [
        ("keyboard", lambda: window.chord("v")),
        ("context menu", lambda: window.x.click(*window.center(".terminal-panel.active .xterm-screen"), 3)),
    ]:
        pasted.unlink(missing_ok=True)
        window.terminal_ready()
        with ui.Clipboard(f"echo from-{name[0]} > {pasted}"):
            paste()
            time.sleep(0.8)
            window.key("Return")
        harness.wait_until(pasted.exists, timeout=5, message=f"{name} paste")
    window.shot("03-paste")

    window.run("clear; echo copy-$((40+2))")
    check("copy-42" in window.screen_text(), "copy did not reach the clipboard")


@scenario
def saved_hosts_and_host_key(env):
    window = STATE["app"]
    STATE["alpha"] = alpha = env.sshd("alpha")
    STATE["beta"] = beta = env.sshd("beta")
    window.app.invoke("create_session", {"session": env.session_info("Beta", beta)})
    window.chord("n")
    window.fill("Name", "Alpha")
    window.fill("Host", "127.0.0.1")
    window.fill("Port", str(alpha.port))
    window.fill("Username", getpass.getuser())
    window.js("""const l = [...document.querySelectorAll('dialog[open] label, [role=dialog] label')]
        .find((l) => l.textContent.trim().startsWith('Authentication'));
        l.control.value = 'public_key';
        l.control.dispatchEvent(new Event('change', {bubbles: true}));""")
    window.fill("Private Key Path", str(env.client_key))
    window.shot("04-new-host")
    window.click("dialog[open] button, [role=dialog] button", "Create")
    window.wait("return document.querySelector('nav').innerText.includes('Alpha')")

    window.click("nav button", "Alpha")
    window.wait("return !!document.querySelector('dialog[open] code')")
    shown = window.dialog()
    check(alpha.fingerprint in shown, f"wrong fingerprint in the prompt: {shown}")
    window.shot("05-host-key")
    check(not alpha.log.read_text().count("Accepted publickey"), "signed in before approval")
    window.click("dialog[open] button", "Trust and remember")
    out = remote_home() / "out"
    check(window.run("echo ${SSH_CONNECTION##* }", out) == str(alpha.port), "not on Alpha")
    check(window.run("echo $TERM", out) == "xterm-256color", "remote terminal type")


def pane_port(window, index):
    out = remote_home() / f"pane{index}"
    return window.run("echo port=${SSH_CONNECTION##* }", out)


def row_action(window, host, action):
    if host == "Local shell":
        window.click('[aria-label="Local shell actions"]')
    else:
        window.js("""const b = [...document.querySelectorAll('[aria-label="Host actions"]')]
            .find((b) => b.closest('li').textContent.includes(arguments[0]));
            b.dataset.target = 'yes';""", host)
        window.click("[data-target=yes]")
        window.js("document.querySelector('[data-target]')?.removeAttribute('data-target')")
    window.click("[role=menuitem]", action)


@scenario
def four_panes(env):
    window = STATE["app"]
    alpha, beta = STATE["alpha"], STATE["beta"]
    row_action(window, "Beta", "Split right")
    window.wait("return !!document.querySelector('dialog[open] code')")
    window.click("dialog[open] button", "Trust and remember")
    window.terminal_ready()
    row_action(window, "Local shell", "Split down")
    window.terminal_ready()
    window.chord("Left")
    window.chord("s")
    window.wait("return document.querySelectorAll('.pane:not(.hidden)').length === 4")
    time.sleep(1.5)

    seen = {}
    for index, move in enumerate(["Up", "Right", "Down", None]):
        seen[index] = pane_port(window, index)
        if move:
            window.chord(move)
    window.shot("06-four-panes")
    ports = sorted(seen.values())
    expected = sorted([f"port={alpha.port}", f"port={alpha.port}", f"port={beta.port}", "port="])
    check(ports == expected, f"input went to the wrong shells: {seen}")
    check(len(alpha.connections()) == 1 and len(beta.connections()) == 1,
          "panes of one host do not share its connection")


@scenario
def drop_and_reconnect(env):
    window = STATE["app"]
    alpha, beta = STATE["alpha"], STATE["beta"]
    # The focused pane is the local one; go to a pane of Alpha.
    window.chord("Left")
    check(pane_port(window, "drop") == f"port={alpha.port}", "expected to be on Alpha")
    window.run("clear; echo before-the-drop")
    alpha.drop_connections()
    window.wait("return document.body.innerText.includes('The connection to Alpha was lost')")
    window.shot("07-lost")
    check(window.js("""return [...document.querySelectorAll('.pane')]
        .filter((p) => p.getAttribute('aria-label')?.endsWith('Connection lost')).length""") == 2,
          "exactly the two Alpha panes should be lost")
    check(len(beta.connections()) == 1, "Beta lost its connection too")

    window.click(".pane[data-focused] [role=status] button", "Reconnect")
    window.wait("return !document.body.innerText.includes('The connection to Alpha was lost')")
    time.sleep(1.5)
    window.run("echo after-the-reconnect")
    window.shot("08-reconnected")
    text = window.screen_text()
    before, after = text.find("before-the-drop"), text.rfind("after-the-reconnect")
    check(0 <= before < after, f"scrollback was overwritten: {text.strip()[:400]!r}")


@scenario
def sftp_transfers(env):
    window = STATE["app"]
    local, remote = app_home() / "xfer", remote_home() / "xfer"
    local.mkdir()
    remote.mkdir()
    names = ["up.bin", "empty.txt", "ünïcode name 漢字.txt"]
    (local / names[0]).write_bytes(os.urandom(8 * 1024 * 1024))
    (local / names[1]).write_bytes(b"")
    (local / names[2]).write_text("héllo\n")
    (remote / "down.bin").write_bytes(os.urandom(8 * 1024 * 1024))
    (remote / "edit.txt").write_bytes(b"line one\r\nline two\r\n")

    window.click("button", "Files")
    for pane in ("remote", "local"):
        window.click(f".file-pane.{pane} tbody tr", "xfer", double=True)
        window.wait("return document.querySelector(arguments[0]).innerText.includes('.bin')",
                    f".file-pane.{pane}")
    control = window.x._keycode("Control_L")
    window.click(".file-pane.local tbody tr", names[0])
    window.x.xtst.XTestFakeKeyEvent(window.x.display, control, 1, 0)
    for name in names[1:]:
        window.click(".file-pane.local tbody tr", name)
    window.x.xtst.XTestFakeKeyEvent(window.x.display, control, 0, 0)
    window.x.x.XFlush(window.x.display)
    window.click("button.upload-btn")
    for name in names:
        harness.wait_until(lambda: digest(remote / name) == digest(local / name),
                           timeout=30, message=f"upload of {name}")
    window.click(".file-pane.remote tbody tr", "down.bin")
    window.click("button.download-btn")
    harness.wait_until(lambda: digest(local / "down.bin") == digest(remote / "down.bin"),
                       timeout=30, message="download")
    window.wait("return document.body.innerText.includes('4 done')")
    window.shot("09-transferred")


@scenario
def editor_save_and_conflict(env):
    window = STATE["app"]
    target = remote_home() / "xfer/edit.txt"
    window.click(".file-pane.remote tbody tr", "edit.txt", double=True)
    window.wait("return document.activeElement?.tagName === 'TEXTAREA'", message="editor")
    window.key("End", "Control_L")
    window.x.type("added\n")
    window.key("s", "Control_L", pause=1.5)
    check(target.read_bytes() == b"line one\r\nline two\r\nadded\r\n",
          f"saved {target.read_bytes()!r}")

    target.write_bytes(b"changed on the server\n")
    window.x.type("mine\n")
    window.key("s", "Control_L", pause=1.5)
    check("changed on the server since it was opened" in window.text(), "no conflict reported")
    check(target.read_bytes() == b"changed on the server\n", "the conflict overwrote the file")
    window.shot("10-conflict")


@scenario
def tools(env):
    window = STATE["app"]
    log = remote_home() / "app.log"
    log.write_text("".join(f"line {i} {'needle' if i == 4321 else 'ok'}\n" for i in range(6000)))
    window.click("button", "Tools")
    window.wait("return document.body.innerText.includes('sshd')", message="process list")
    window.shot("11-processes")
    for tab, expected in [("Disk", "Mount Point"), ("System Info", "Arch"), ("Ports", "LISTEN")]:
        window.click("[role=tab]", tab)
        if tab == "System Info" and not Path("/etc/arch-release").exists():
            expected = "PRETTY_NAME"
        window.wait("return document.body.innerText.includes(arguments[0])", expected, message=tab)
    window.click("[role=tab]", "Logs")
    window.set_input("input.grow", str(log))
    window.key("Return", pause=1)
    # The list only renders the rows in view, which start the last page.
    window.wait("return document.body.innerText.includes('line 5000 ok')", message="log page")
    window.set_input("input.grow[placeholder^=Search]", "needle")
    window.key("Return", pause=1)
    window.wait("return document.body.innerText.includes('line 4321 needle')", message="log search")
    window.shot("12-log-search")


@scenario
def close_without_tray_with_unsaved_buffer(env):
    """The editor still holds the buffer that conflicted."""
    window = STATE["app"]
    target = remote_home() / "xfer/edit.txt"
    close_button(env)
    window.wait("return document.body.innerText.includes('unsaved changes that will be lost')",
                message="quit dialog")
    window.shot("13-unsaved")
    window.click("[role=dialog] button, [role=alertdialog] button, dialog[open] button", "Keep editing")
    # Longer than the time after which a silent window is quit anyway.
    time.sleep(6)
    check(window.app.alive() and env.x.main_window(), "keeping the buffer did not keep the window")

    tray = harness.FakeTray()
    try:
        close_button(env)
        harness.wait_until(lambda: not env.x.main_window(), message="window hidden to the tray")
        time.sleep(6)
        check(window.app.alive(), "quit although a tray holds the window")
        check(len(STATE["alpha"].connections()) == 1, "hiding dropped the connection")
        tray.click("Show Window")
        harness.wait_until(env.x.main_window, message="window shown again")
        close_button(env)
        tray.click("Quit")
        harness.wait_until(env.x.main_window, message="window brought forward to ask")
        window.wait("return document.body.innerText.includes('unsaved changes that will be lost')")
        window.shot("14-tray-quit")
        window.click("[role=dialog] button, [role=alertdialog] button, dialog[open] button",
                     "Quit and discard")
        quit_cleanly(env, window)
    finally:
        tray.stop()
    check(target.read_bytes() == b"changed on the server\n", "discarding wrote the file")


@scenario
def restart_restores_offline(env):
    saved = ui.saved_workspace(env)
    check(saved["version"] == 2, "layout was not saved")
    logins = [server.log.read_text().count("Accepted publickey") for server in env.servers]
    window = fresh(env)
    window.wait("return document.querySelectorAll('.pane').length >= 4")
    time.sleep(2)
    window.shot("15-restored")
    check([server.log.read_text().count("Accepted publickey") for server in env.servers] == logins,
          "connected without being asked")
    check(window.js("return document.querySelectorAll('.placeholder').length") == 3,
          "expected three offline remote panes")


@scenario
def menu_quit(env):
    window = STATE["app"]
    # The File menu and its last entry, in the native menu bar.
    env.x.click(20, window.menu_height // 2)
    time.sleep(0.8)
    window.shot("16-file-menu")
    env.x.click(46, 124)
    quit_cleanly(env, window)


@scenario
def close_without_tray_quits(env):
    window = fresh(env)
    window.click("button", "Local shell")
    window.terminal_ready()
    close_button(env)
    quit_cleanly(env, window)


@scenario
def forced_quit_when_the_page_hangs(env):
    window = fresh(env)
    window.click("button", "Local shell")
    window.terminal_ready()
    window.x.type("sleep 600 &\n")
    time.sleep(0.5)
    window.js("setTimeout(() => { for (;;) {} }, 50)")
    time.sleep(0.5)
    started = time.monotonic()
    close_button(env)
    window.app.wait_exit(15)
    STATE["forced_quit_seconds"] = round(time.monotonic() - started, 1)
    check(4 < STATE["forced_quit_seconds"] < 9, f"took {STATE['forced_quit_seconds']} s")
    quit_cleanly(env, window)


@scenario
def migrates_a_0_5_2_profile(env):
    """tab_state.json as 0.5.2 wrote it: one flat entry per terminal, and the
    session id, not a tab id, as the active one."""
    directory = ui.workspace_file(env).parent
    for path in directory.glob("workspace.json*"):
        path.unlink()
    legacy = json.dumps({"tabs": [
        {"session_id": "__local__", "channel_id": "8d0c1b52-1111-4a0e-9c1a-000000000001",
         "title": "Local 1", "is_local": True},
        {"session_id": "fixture-beta", "channel_id": "8d0c1b52-1111-4a0e-9c1a-000000000002",
         "title": "Beta", "is_local": False},
        {"session_id": "fixture-beta", "channel_id": "8d0c1b52-1111-4a0e-9c1a-000000000003",
         "title": "Terminal 2", "is_local": False},
    ], "active_tab_id": "fixture-beta"}, indent=2)
    (directory / "tab_state.json").write_text(legacy)
    window = fresh(env)
    window.wait("return document.body.innerText.includes('Terminal 2')")
    time.sleep(1.5)
    window.shot("17-migrated")
    titles = window.text("[role=tablist]")
    for title in ("Local 1", "Beta", "Terminal 2"):
        check(title in titles, f"{title} is missing from {titles!r}")
    check("Not connected to Beta" in window.text(), "the migrated host pane is not offline")
    check((directory / "tab_state.json").read_text() == legacy, "the old file was changed")
    # The new file is written with the first change to the layout.
    window.click("[role=tab]", "Local 1")
    harness.wait_until(lambda: ui.workspace_file(env).exists(), message="workspace.json")
    check(len(ui.saved_workspace(env)["tabs"]) == 3, "not every tab was carried over")
    check((directory / "tab_state.json").read_text() == legacy, "the old file was changed")


@scenario
def passwords_survive_in_the_secret_service(env):
    if not shutil.which("gnome-keyring-daemon") or not shutil.which("secret-tool"):
        return "skipped: gnome-keyring is not installed"
    STATE.pop("app").app.close()
    keyring = subprocess.Popen(
        ["gnome-keyring-daemon", "--foreground", "--unlock", "--components=secrets"],
        stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        keyring.stdin.write(b"fixture\n")
        keyring.stdin.close()
        time.sleep(1.5)
        window = fresh(env)
        entry = {"sessionId": "fixture-secret", "field": "password"}
        window.app.invoke("credential_save", dict(entry, value="not-a-real-password"))
        check(window.app.invoke("credential_status")["mode"] == "keyring", "not using the keyring")
        stored = subprocess.run(["secret-tool", "search", "service", "slopssh"],
                                capture_output=True, text=True)
        check("fixture-secret" in stored.stdout + stored.stderr, "not in the Secret Service")
        window = fresh(env)
        check(window.app.invoke("credential_exists", entry), "gone after a restart")
        window.app.invoke("credential_delete", {"sessionId": "fixture-secret"})
        STATE.pop("app").app.close()
    finally:
        keyring.terminate()
        keyring.wait()


def main(env, arguments):
    results = []
    for function in CHECKS:
        if arguments.only and function.__name__ not in arguments.only:
            continue
        started = time.monotonic()
        entry = {"check": function.__name__}
        try:
            entry["result"] = function(env) or "passed"
        except Exception as error:
            entry["result"] = "FAILED"
            entry["error"] = f"{type(error).__name__}: {error}"
            traceback.print_exc()
            env.x.screenshot(env.work / f"failed-{function.__name__}.png")
        entry["seconds"] = round(time.monotonic() - started, 1)
        results.append(entry)
        print(f"{entry['result']:8} {function.__name__} ({entry['seconds']} s)", flush=True)
    (env.work / "results.json").write_text(json.dumps(
        {"machine": harness.machine(), "forced_quit_seconds": STATE.get("forced_quit_seconds"),
         "checks": results}, indent=2) + "\n")
    return 1 if any(r["result"] == "FAILED" for r in results) else 0


if __name__ == "__main__":
    parser = harness.parser(__doc__)
    parser.add_argument("only", nargs="*", help="scenario names; later ones need earlier state")
    sys.exit(harness.run(main, parser.parse_args(), "smoke"))
