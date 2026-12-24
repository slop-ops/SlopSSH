"""Run the real desktop binary on a private display, driven through WebKitWebDriver.

`run(main)` re-executes the calling script inside a bubblewrap sandbox with its
own process, network and IPC namespaces, an empty /home, /run and /tmp, an
Xvfb display and a private D-Bus session, then calls `main(env)` there. The
user's display, keyring, configuration and SSH keys are not visible from inside.
"""

import argparse
import base64
import contextlib
import ctypes
import ctypes.util
import getpass
import http.client
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import socket
import subprocess
import sys
import time

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
INSIDE = os.environ.get("SLOP_NATIVE_INSIDE") == "1"
SANDBOX = Path("/tmp/slop")


# ------------------------------------------------------------------ outside

def setting(name, fallback):
    value = os.environ.get(name) or fallback
    return Path(value).resolve() if value else None


def configuration():
    return {
        "binary": setting("SLOP_NATIVE_BINARY", str(REPO / "target/release/slopssh-tauri")),
        "xvfb": setting("SLOP_NATIVE_XVFB", shutil.which("Xvfb")),
        # A directory holding usr/lib with WebKitGTK 4.1, when it is not installed.
        "libroot": setting("SLOP_NATIVE_LIBROOT", None),
        "webdriver": setting("SLOP_NATIVE_WEBDRIVER", shutil.which("WebKitWebDriver")),
    }


def missing_prerequisites(config):
    missing = []
    if sys.platform != "linux":
        return ["Linux"]
    if not config["binary"] or not config["binary"].is_file():
        missing.append("a release binary (see README.md; SLOP_NATIVE_BINARY)")
    if not config["xvfb"] or not config["xvfb"].is_file():
        missing.append("Xvfb (SLOP_NATIVE_XVFB)")
    if not config["webdriver"] or not config["webdriver"].is_file():
        missing.append("WebKitWebDriver (SLOP_NATIVE_WEBDRIVER)")
    library = "libwebkit2gtk-4.1.so.0"
    roots = [Path("/usr/lib"), Path("/usr/lib/x86_64-linux-gnu")]
    if config["libroot"]:
        roots.append(config["libroot"] / "usr/lib")
    if not any((root / library).exists() for root in roots):
        missing.append("WebKitGTK 4.1 (SLOP_NATIVE_LIBROOT)")
    for tool in ("bwrap", "dbus-run-session", "ssh-keygen", "sftp"):
        if not shutil.which(tool):
            missing.append(tool)
    if not (shutil.which("sshd") or Path("/usr/sbin/sshd").exists()):
        missing.append("sshd")
    if not missing:
        probe = subprocess.run(
            ["bwrap", "--unshare-user", "--unshare-net", "--ro-bind", "/", "/", "true"],
            capture_output=True)
        if probe.returncode:
            missing.append("unprivileged user namespaces")
    return missing


def sandbox_command(config, work, script, argv):
    user = getpass.getuser()
    uid, gid = os.getuid(), os.getgid()
    etc = work / "etc"
    etc.mkdir(parents=True, exist_ok=True)
    home = SANDBOX / "home"
    (etc / "passwd").write_text(
        f"root:x:0:0::/root:/bin/sh\n{user}:x:{uid}:{gid}::{home}/remote:/bin/bash\n"
        "sshd:x:74:74::/usr/share/empty.sshd:/usr/bin/nologin\n"
        "nobody:x:65534:65534::/:/usr/bin/nologin\n")
    # sshd insists on giving its terminals to the tty group, which only our own
    # group can be inside an unprivileged namespace.
    (etc / "group").write_text(f"root:x:0:\ntty:x:{gid}:\n{user}:x:{gid}:\nnobody:x:65534:\n")

    command = [
        "bwrap", "--die-with-parent", "--unshare-user", "--unshare-pid", "--unshare-net",
        "--unshare-ipc", "--unshare-uts", "--ro-bind", "/", "/",
        "--tmpfs", "/home", "--tmpfs", "/root", "--tmpfs", "/run", "--tmpfs", "/tmp",
        "--tmpfs", "/var/tmp",
    ]
    if config["libroot"]:
        command += ["--overlay-src", "/usr/lib", "--overlay-src",
                    str(config["libroot"] / "usr/lib"), "--ro-overlay", "/usr/lib"]
    command += ["--proc", "/proc", "--dev", "/dev"]
    xvfb_root = config["xvfb"].parent
    for path in (REPO, script.parent, xvfb_root, config["binary"].parent, config["webdriver"].parent):
        if not str(path).startswith("/usr"):
            command += ["--ro-bind", str(path), str(path)]
    command += [
        "--bind", str(work), str(work),
        "--ro-bind", str(etc / "passwd"), "/etc/passwd",
        "--ro-bind", str(etc / "group"), "/etc/group",
        "--clearenv",
        "--setenv", "PATH", "/usr/bin:/usr/sbin",
        "--setenv", "LANG", "C.UTF-8",
        "--setenv", "HOME", str(home / "app"),
        "--setenv", "SHELL", "/bin/bash",
        "--setenv", "XDG_CONFIG_HOME", str(home / "app/.config"),
        "--setenv", "XDG_DATA_HOME", str(home / "app/.local/share"),
        "--setenv", "XDG_CACHE_HOME", str(home / "app/.cache"),
        "--setenv", "XDG_RUNTIME_DIR", str(SANDBOX / "run"),
        "--setenv", "SLOP_NATIVE_INSIDE", "1",
        "--setenv", "SLOP_NATIVE_CONFIG",
        json.dumps({key: str(value) if value else None for key, value in config.items()}),
        "--setenv", "SLOP_NATIVE_WORK", str(work),
        "--chdir", str(work),
        "--", "dbus-run-session", "--config-file", str(etc / "dbus.conf"), "--",
        sys.executable, "-B", str(script), *argv,
    ]
    # No service directories: nothing on the private bus can be auto-started.
    (etc / "dbus.conf").write_text(
        '<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>'
        '<auth>EXTERNAL</auth><policy context="default"><allow send_destination="*" '
        'eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>\n')
    return command


def parser(description):
    result = argparse.ArgumentParser(description=description)
    result.add_argument("--out", type=Path, help="directory for results and screenshots")
    return result


def run(main, arguments, name):
    """Entry point of a harness script: sandbox first, then `main(env, arguments)`."""
    if not INSIDE:
        config = configuration()
        missing = missing_prerequisites(config)
        if missing:
            print(f"skipped: {name} needs {', '.join(missing)}")
            return 0
        work = (arguments.out or REPO / "target/native" / f"{name}-{int(time.time())}").resolve()
        work.mkdir(parents=True, exist_ok=True)
        script = Path(sys.argv[0]).resolve()
        print(f"{name}: results in {work}", flush=True)
        return subprocess.run(sandbox_command(config, work, script, sys.argv[1:])).returncode

    with Environment(Path(os.environ["SLOP_NATIVE_WORK"])) as env:
        return main(env, arguments) or 0


# ------------------------------------------------------------------- inside

def assert_isolated():
    """Refuses to start anything when the sandbox is not what it should be."""
    problems = []
    for variable in ("WAYLAND_DISPLAY", "DISPLAY"):
        if os.environ.get(variable):
            problems.append(f"{variable} is inherited")
    inside = [str(p) for p in Path("/home").glob("*/*") if p.name in (".ssh", ".config")]
    if inside:
        problems.append(f"real home directories are visible: {inside}")
    if list(Path("/run/user").glob("*")) if Path("/run/user").exists() else False:
        problems.append("the user's runtime directory is visible")
    interfaces = [name for _, name in socket.if_nameindex()]
    if interfaces != ["lo"]:
        problems.append(f"the network is shared: {interfaces}")
    if problems:
        raise RuntimeError("sandbox is not isolated: " + "; ".join(problems))


def free_port():
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        return reservation.getsockname()[1]


def wait_until(check, timeout=15, interval=0.05, message="condition"):
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        try:
            value = check()
            if value:
                return value
        except Exception as error:  # the page may be mid-update
            last = error
        time.sleep(interval)
    raise TimeoutError(f"timed out waiting for {message}" + (f": {last}" if last else ""))


def process_table():
    """pid -> (parent, command line) for every process in this namespace."""
    table = {}
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            stat = (entry / "stat").read_text()
            state, parent = stat[stat.rindex(")") + 2:].split()[:2]
            if state == "Z":
                continue
            command = (entry / "cmdline").read_bytes().replace(b"\0", b" ").decode().strip()
            table[int(entry.name)] = (int(parent), command or stat[stat.index("("):][:20])
        except (OSError, ValueError):
            continue
    return table


def descendants(root):
    table = process_table()
    found, frontier = [], {root}
    while frontier:
        frontier = {pid for pid, (parent, _) in table.items() if parent in frontier}
        found.extend(sorted(frontier))
    return found


def private_kernel_keyring():
    """Kernel keyrings are not covered by the sandbox: give this run its own, so
    nothing the application saves can reach the user's."""
    name = ctypes.util.find_library("keyutils")
    if not name:
        raise RuntimeError("libkeyutils is required to isolate the kernel keyring")
    library = ctypes.CDLL(name, use_errno=True)
    library.keyctl_join_session_keyring.argtypes = [ctypes.c_char_p]
    if library.keyctl_join_session_keyring(None) < 0:
        raise OSError(ctypes.get_errno(), "could not create a private session keyring")


class Sshd:
    """One OpenSSH server on loopback, started and stopped by this harness."""

    def __init__(self, root, name, client_key):
        self.name = name
        self.root = root
        key = root / f"{name}_host"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(key)], check=True)
        self.fingerprint = subprocess.check_output(
            ["ssh-keygen", "-lf", f"{key}.pub"], text=True).split()[1]
        self.port = free_port()
        self.config = root / f"{name}.conf"
        self.config.write_text(
            f'Port {self.port}\nListenAddress 127.0.0.1\nHostKey "{key}"\n'
            f'AuthorizedKeysFile "{client_key}.pub"\nPidFile "{root / name}.pid"\n'
            "StrictModes no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n"
            "MaxSessions 20\nMaxStartups 100\nPrintMotd no\n"
            "PerSourcePenalties no\nSubsystem sftp internal-sftp\n")
        self.binary = shutil.which("sshd") or "/usr/sbin/sshd"
        self.log = root / f"{name}.log"
        self.server = None
        self.start()

    def start(self):
        with self.log.open("a") as log:
            self.server = subprocess.Popen(
                [self.binary, "-D", "-e", "-f", str(self.config)], stdout=log, stderr=log)

        def listening():
            if self.server.poll() is not None:
                raise RuntimeError(self.log.read_text())
            with socket.create_connection(("127.0.0.1", self.port), timeout=0.2):
                return True
        wait_until(listening, message=f"sshd {self.name}")

    def connections(self):
        """Server processes of the live connections, not the listener."""
        table = process_table()
        return [pid for pid, (parent, command) in table.items()
                if parent == self.server.pid and "sshd" in command]

    def drop_connections(self):
        """Kills this server's sessions, as a network or server failure would."""
        for pid in reversed(descendants(self.server.pid)):
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGKILL)

    def stop(self):
        if self.server and self.server.poll() is None:
            self.drop_connections()
            self.server.terminate()
            with contextlib.suppress(subprocess.TimeoutExpired):
                self.server.wait(timeout=3)
            if self.server.poll() is None:
                self.server.kill()
                self.server.wait()


class WebDriverError(RuntimeError):
    pass


class App:
    """One launch of the desktop binary under WebKitWebDriver."""

    def __init__(self, env, extra_env=None):
        self.env = env
        self.port = free_port()
        environment = dict(os.environ, TAURI_AUTOMATION="true", TAURI_WEBVIEW_AUTOMATION="true",
                           **(extra_env or {}))
        self.log = env.work / "app.log"
        with self.log.open("a") as log:
            self.driver = subprocess.Popen(
                [env.config["webdriver"], f"--port={self.port}", "--host=127.0.0.1"],
                stdout=log, stderr=log, env=environment)
        wait_until(lambda: socket.create_connection(("127.0.0.1", self.port), 0.2).close() or True,
                   message="WebKitWebDriver")
        self.connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=120)
        self.session = None
        self.started = time.time()
        value = self._call("POST", "/session", {"capabilities": {"alwaysMatch": {
            "webkitgtk:browserOptions": {"binary": env.config["binary"], "args": []}}}})
        self.session = value["sessionId"]
        self.capabilities = value["capabilities"]
        self._call("POST", f"/session/{self.session}/timeouts", {"script": 100000})
        self.pid = wait_until(self._find_pid, message="application process")

    def _find_pid(self):
        for pid in descendants(self.driver.pid):
            with contextlib.suppress(OSError):
                if os.readlink(f"/proc/{pid}/exe") == self.env.config["binary"]:
                    return pid

    def _call(self, method, path, body=None):
        payload = None if body is None else json.dumps(body)
        self.connection.request(method, path, payload, {"Content-Type": "application/json"})
        response = self.connection.getresponse()
        value = json.loads(response.read())["value"]
        if response.status != 200:
            raise WebDriverError(f"{value.get('error')}: {value.get('message')}")
        return value

    def js(self, script, *args):
        """Runs a function body in the page and returns its value."""
        return self._call("POST", f"/session/{self.session}/execute/sync",
                          {"script": script, "args": list(args)})

    def js_async(self, script, *args):
        """Runs the body of an async function; its return value is awaited."""
        wrapped = (
            "const done = arguments[arguments.length - 1];"
            "const args = [...arguments].slice(0, -1);"
            f"(async function () {{ {script} }}).apply(null, args)"
            ".then((v) => done({ok: v === undefined ? null : v}), (e) => done({error: String(e)}));")
        result = self._call("POST", f"/session/{self.session}/execute/async",
                            {"script": wrapped, "args": list(args)})
        if "error" in result:
            raise WebDriverError(result["error"])
        return result["ok"]

    def invoke(self, command, arguments=None):
        return self.js_async(
            "return await window.__TAURI_INTERNALS__.invoke(args[0], args[1])",
            command, arguments or {})

    def screenshot(self, name):
        path = self.env.work / f"{name}.png"
        data = self._call("GET", f"/session/{self.session}/screenshot")
        path.write_bytes(base64.b64decode(data))
        return path

    def alive(self):
        return Path(f"/proc/{self.pid}").exists() and self.pid in process_table()

    def wait_exit(self, timeout=20):
        wait_until(lambda: not self.alive(), timeout=timeout, message="application exit")

    def close(self):
        """Ends the WebDriver session and the driver, whatever state the app is in."""
        if self.session and self.alive():
            with contextlib.suppress(Exception):
                self.connection.close()
                self.connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
                self._call("DELETE", f"/session/{self.session}")
        self.session = None
        for pid in [*reversed(descendants(self.driver.pid)), self.driver.pid]:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGKILL)
        self.driver.wait()


class FakeTray:
    """A desktop tray on the private bus, so that closing the window can hide it."""

    def __init__(self):
        self.process = subprocess.Popen(
            [sys.executable, "-B", str(Path(__file__).with_name("fake_tray.py"))],
            stdout=subprocess.PIPE, text=True)
        self.item = None
        if self.process.stdout.readline().strip() != "ready":
            self.stop()
            raise RuntimeError("the fake tray did not start")

    def click(self, label):
        """Chooses an entry of the application's tray menu."""
        import gi
        gi.require_version("Gtk", "3.0")
        from gi.repository import Gio, GLib

        if self.item is None:
            _, sender, path = self.process.stdout.readline().split()
            self.item = sender, path
        sender, path = self.item
        bus = Gio.bus_get_sync(Gio.BusType.SESSION)

        def call(object_path, interface, method, arguments):
            return bus.call_sync(sender, object_path, interface, method, arguments, None,
                                 Gio.DBusCallFlags.NONE, 3000, None).unpack()

        menu = call(path, "org.freedesktop.DBus.Properties", "Get",
                    GLib.Variant("(ss)", ("org.kde.StatusNotifierItem", "Menu")))[0]
        _, (_, _, entries) = call(menu, "com.canonical.dbusmenu", "GetLayout",
                                  GLib.Variant("(iias)", (0, -1, [])))
        entry = next(number for number, properties, _ in entries
                     if properties.get("label") == label)
        call(menu, "com.canonical.dbusmenu", "Event",
             GLib.Variant("(isvu)", (entry, "clicked", GLib.Variant("i", 0), 0)))

    def stop(self):
        if self.process.poll() is None:
            self.process.terminate()
        self.process.wait()


class Environment:
    """Xvfb, the SSH fixtures and the apps of one harness run."""

    def __init__(self, work):
        self.work = work
        self.config = json.loads(os.environ["SLOP_NATIVE_CONFIG"])
        self.apps = []
        self.servers = []
        self.xvfb = None

    def __enter__(self):
        assert_isolated()
        private_kernel_keyring()
        for directory in (SANDBOX / "run", Path(os.environ["HOME"]), SANDBOX / "home/remote",
                          SANDBOX / "keys"):
            directory.mkdir(parents=True, exist_ok=True)
        (SANDBOX / "run").chmod(0o700)
        # A short, predictable prompt for the local and the remote shell.
        for directory in (Path(os.environ["HOME"]), SANDBOX / "home/remote"):
            (directory / ".bashrc").write_text("PS1='\\W$ '\nunset HISTFILE\n")
            (directory / ".bash_profile").write_text(". ~/.bashrc\n")
        with (self.work / "xvfb.log").open("w") as log:
            self.xvfb = subprocess.Popen(
                [self.config["xvfb"], ":99", "-screen", "0", "1440x900x24", "-nolisten", "tcp",
                 "-noreset"], stdout=log, stderr=log)
        os.environ["DISPLAY"] = ":99"
        os.environ["NO_AT_BRIDGE"] = "1"
        wait_until(lambda: Path("/tmp/.X11-unix/X99").exists() and self.xvfb.poll() is None,
                   message="Xvfb")
        import x11
        self.x = x11.Display()
        self.client_key = SANDBOX / "keys/client"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(self.client_key)],
                       check=True)
        return self

    def __exit__(self, *_):
        for app in self.apps:
            with contextlib.suppress(Exception):
                app.close()
        for server in self.servers:
            server.stop()
        if self.xvfb:
            self.xvfb.terminate()
            self.xvfb.wait()

    def sshd(self, name):
        server = Sshd(SANDBOX / "keys", name, self.client_key)
        self.servers.append(server)
        return server

    def app(self, extra_env=None):
        app = App(self, extra_env)
        self.apps.append(app)
        return app

    def session_info(self, name, server):
        """A saved host pointing at a fixture, as the backend stores it."""
        return {
            "id": f"fixture-{name.lower()}", "name": name, "host": "127.0.0.1", "port": server.port,
            "username": getpass.getuser(), "auth_type": "public_key",
            "private_key_path": str(self.client_key), "proxy_type": "none", "jump_hosts": [],
            "x11_forwarding": False, "encoding": "utf-8",
        }

    def leftovers(self):
        """Processes that are not part of the harness itself."""
        mine = {os.getpid(), self.xvfb.pid if self.xvfb else -1}
        mine.update(app.driver.pid for app in self.apps)
        for server in self.servers:
            mine.add(server.server.pid)
        found = {}
        for pid, (_, command) in process_table().items():
            if (pid in mine or pid == 1 or "dbus-daemon" in command or "dbus-run-session" in command
                    or "fake_tray.py" in command):
                continue
            found[pid] = command
        return found


def machine():
    """What a result file needs to be compared with another."""
    cpu = next((line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                if line.startswith("model name")), "unknown")
    memory = int(Path("/proc/meminfo").read_text().split()[1]) // 1024
    return {
        "cpu": cpu, "logical_cpus": os.cpu_count(), "memory_mib": memory,
        "kernel": platform.release(), "load_average": list(os.getloadavg()),
        "display": "Xvfb 1440x900x24, software rendering, no window manager or compositor",
    }
