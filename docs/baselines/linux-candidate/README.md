# Linux release candidate, measured in the real application

Measured on 24 and 25 December 2026 with [`scripts/native`](../../../scripts/native/README.md):
an optimized build from source, on a private Xvfb display with software
rendering, against OpenSSH 10.6 on loopback. Machine: Core i5-12450H, 24 GB,
Arch Linux, kernel 7.3.9.

There is no GPU, compositor, screen refresh or network delay in these numbers.
Compare them with other builds on the same machine, not with what a user sees.

## Against the budgets in PLAN.md

| Metric | Budget | Result | Met |
|---|---|---|---|
| Warm start to a visible prompt, 20 starts | p95 ≤ 1.5 s | p95 0.51 s | yes |
| Cold start | reported | not measured: dropping the file cache needs root or a reboot | – |
| Key to screen, local, 1,000 keys | p95 ≤ 35 ms | p95 28 ms | yes |
| Key to screen, loopback SSH, 1,000 keys | p95 ≤ 50 ms | p95 28 ms | yes |
| Key to screen, SSH during a transfer, 1,000 keys | p95 ≤ 80 ms | p95 33 ms | yes |
| Pane switch to echo in the new pane, 100 switches, ten shells | p95 ≤ 75 ms, no misroutes | p95 51 ms, none | yes |
| 100 MiB stream, local and SSH | no missing bytes | identical; 13.5 and 14.2 MiB/s | yes |
| Ctrl+C during endless output, local | ≤ 250 ms | p95 74 ms to the prompt | yes |
| Ctrl+C during endless output, loopback SSH | ≤ 250 ms | median 317 ms, **p95 384 ms** | **no** |
| Idle CPU, one tab / ten tabs | < 1% of a core | 0.5% / 0.7% | yes |
| Memory after 100 open and close cycles | growth ≤ 10% | **+27%** over the first tab, −0.2% over the cycles themselves | **no** |
| 1 GiB SFTP, median of three | ≥ 80% of `sftp` | download 135%, upload 131%; hashes match | yes |
| Executable size | investigate > +10% | 37.8 MB, 0.5.2 was 57.8 MB | yes |

**Ctrl+C over SSH.** About 3 MiB still arrives after the key: the 2 MiB SSH
window plus what is queued on either side. The window belongs to the whole
connection in the SSH library, so a smaller one would also slow downloads from
distant servers. It was 1,307 ms before the per-shell backlog was cut to 64 KiB.

**Memory.** One tab uses 427 MiB (proportional set size, WebKit included), ten
use 555 MiB, and closing nine returns only 12 MiB. The next 100 cycles add
nothing. The memory is held by the web process; why was not investigated.

One 3 GiB transfer in each direction also matched its hash.

## One hour under load

Ten shells with steady output (four local, six over two servers), one 64 MiB
download after another, and a server connection killed about every three minutes.
The plan asks for eight hours; this was one.

| | |
|---|---|
| Connections killed and recovered | 19 |
| Transfers committed | 7,098 (444 GiB) |
| Transfers reported as failed | 3, with connection errors |
| Files hashed after commit | 107, all correct |
| Page stalls over 200 ms | 0, longest 30 ms |
| Page errors, error log lines, stalled panes | 0 |
| Backend memory | 139 MiB at the start, 162 after 15 minutes, 173 after 45, 174 at the end |
| Web process memory | 485 to 501 MiB |

## Events or binary messages

Terminal output travels as base64 events. The binary channel is slower for small
messages (512 bytes: 11 against 29 MiB/s; 4 KiB: 47 against 99) and faster for
large ones (32 KiB: 296 against 222; 64 KiB: 432 against 244). Both far exceed
the 14 MiB/s that the terminal draws, so the transport was left as it is.

## Functional run

17 scenarios passed three times in a row: first launch, local shell, full-screen
programs (`less`, `nano`, `top`), clipboard, saved hosts and host key, four panes
on two servers, drop and reconnect, transfers, editor conflict, tools, closing
with unsaved work, restore, quitting, a hung page, a 0.5.2 profile and passwords
in the Secret Service. `vim` and `tmux` were not installed.

Checked once by hand-written scripts that are not in the repository:

- 0.5.2 built from `cb355c9` opened a profile written by this version, showed the
  same host and settings and saved a change; this version then read it back.
- In a build with plugins, the example did nothing before consent, showed one
  notification after it, and none after being disabled and restarted. Median
  start to prompt was 463 and 464 ms without the feature, 453 and 501 ms with it
  (20 starts each), so a small cost cannot be ruled out.

## Raw results

[budgets](budgets.json), [startup](startup.json), [transport](ipc.json),
[one hour](soak-60min.json), [functional run](functional.json).

The timings and the hour of load come from commit `b4f56af`, startup included.
The transport comparison is from `786d911`. Later commits changed the settings
dialog and dialog focus only; the functional run is of the final code.
