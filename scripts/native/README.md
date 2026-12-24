# The release binary on a private display

Linux only. These scripts start the real desktop binary with its real backend,
drive it with X input and `WebKitWebDriver`, and connect only to their own `sshd`
on loopback.

| Script | What it does | Time |
|---|---|---|
| `smoke.py` | Functional run with screenshots; fails on the first broken behaviour of each scenario | 2 min |
| `bench.py` | The budgets in `PLAN.md`; name sections to run only those | 30 min |
| `soak.py` | Ten shells with output, transfers and reconnects, `--minutes N` | as asked |

Each writes `results.json`, screenshots and `app.log` into `--out`
(default `target/native/<name>-<time>`).

## Isolation

Nothing is run outside a `bubblewrap` sandbox with its own user, PID, network,
IPC and UTS namespaces. `/home`, `/root`, `/run` and `/tmp` are empty, the
repository is read-only, and `HOME`, the XDG directories, the D-Bus session and
the kernel session keyring are new. The window is drawn on `Xvfb`, so it never
appears on your screen. The script checks all of this and refuses to start
anything otherwise.

## Prerequisites

A script that lacks one prints `skipped: ... needs ...` and exits 0.

- `bwrap`, `dbus-run-session`, `sshd`, `ssh-keygen`, `ss`
- Python 3 with PyGObject (GTK 3) for the clipboard and the tray
- `Xvfb`, or `SLOP_NATIVE_XVFB=/path/to/Xvfb`
- `WebKitWebDriver`, or `SLOP_NATIVE_WEBDRIVER`
- WebKitGTK 4.1, or `SLOP_NATIVE_LIBROOT=<dir>` holding an unpacked `usr/lib`
- `gnome-keyring` and `secret-tool`, for the saved-password scenario only

## Running

```sh
cd frontend && npm run build && cd ..
cargo build --release --locked -p slopssh-tauri --features tauri/custom-protocol
python3 -B scripts/native/smoke.py
python3 -B scripts/native/bench.py
python3 -B scripts/native/soak.py --minutes 480
```

`SLOP_NATIVE_BINARY` picks another binary. The `ipc` section of `bench.py`
compares transports only with a binary built with
`--features tauri/custom-protocol,ipc-bench`; do not release that build.

## Reading the numbers

Latency runs from the injected key to the changed pixels on the X server, so it
includes input handling, the shell, IPC and rendering. There is no GPU, no
compositor and no screen refresh: WebKit draws in software. Results compare
builds on the same machine; they are not what a user sees on hardware. Run timing
sections on an idle machine and keep the recorded load average with them.
