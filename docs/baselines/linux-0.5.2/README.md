# SlopSSH 0.5.2 Linux baseline

The unmodified release source was built from tag v0.5.2 at commit `cb355c979d1121154ebd8843eecc7876470dea5d`. The test ran on Arch Linux with a Core i5-12450H, WebKitGTK 4.1 API version 2.54.4, and an isolated 1280×800 Xvfb display. SlopSSH used a fresh configuration and a `/bin/sh` local terminal. The test did not connect to a real host or load saved profiles.

| Metric | Observation |
|---|---|
| Launch to mapped window | 702 ms in the recorded run |
| Local terminal | Ctrl+T opened a usable `sh-5.3$` prompt |
| Enter to file update from a local shell command | 20 commands, median 118.28 ms, range 71.56–203.48 ms |
| App process tree with one local terminal | 487.2 MiB summed RSS, which can count shared pages more than once |
| Raw optimized Rust executable | 57,786,288 bytes |
| Locally generated Debian installer | 18,474,536 bytes |

Open the [startup video](startup.mp4), [terminal screenshot](startup.png), or [raw measurements and process tree](measurement.json). The command timer starts immediately before Enter and stops when the shell updates a test file. It measures the input path and command completion. The Debian package was generated from the same release build with Tauri CLI 2.11.0. Its SHA-256 is `9362b8149f6d503f4eb7eb18e5156056eeeb5ca45f22571a36fe3aaf9a2ce6f5`. Paint latency and the other package formats remain unmeasured.

The current SlopSSH debug build also opened a saved custom profile in the native window. The [smoke-test screenshot](current-custom-shell.png) shows its custom `PS1` value, and 20 commands completed through the PTY. Keep this result separate from the optimized 0.5.2 timings.

## Tabby and Muon SSH

| App and configuration | Launch to mapped window | Command completion | Summed RSS |
|---|---:|---|---:|
| Tabby 1.0.238, Xvfb with Openbox, welcome view and two Bash tabs | 1,847 ms | 20 commands, median 85.78 ms, range 67.14–139.95 ms | 968.7 MiB |
| Muon SSH 1.0.4, OpenJDK 21.0.13.1, Xvfb with Openbox, empty saved-host profile | 1,361 ms | Local-shell task unavailable | 114.4 MiB |

See the [Tabby samples](tabby-measurement.json), [Tabby welcome view](tabby-welcome.png), [Muon SSH samples](muon-measurement.json), and [Muon SSH connection screen](muon-startup.png). Muon SSH was extracted from the upstream 1.0.4 Debian package and run with a temporary Java runtime. [Muon SSH release](https://github.com/subhra74/snowflake/releases/tag/v1.0.4)

These single launches used different window sizes and default shells. Use the measured values as a baseline for planning, with controlled repeated runs before making relative speed or memory claims. Windows launches and other installer sizes remain open.

## Candidate Debian package smoke test

The candidate Debian package was generated locally with Tauri CLI 2.11.0. It was 18,646,368 bytes and its SHA-256 was
`2402227a2156dca1aa643f22fe7bd5b1f72bf7b8befeb9e18e4b7319315561d7`.
The executable was extracted and run against WebKitGTK 4.1 on a private Xvfb display.

- With a stale absolute SHELL value and a fresh profile, the system-shell option opened `/bin/sh` and completed 20 commands. See the [terminal](candidate-system-shell.png) and [raw sample](candidate-system-shell.json).
- With a saved custom profile, the same package used an explicit `/bin/sh` executable, an argument list, a working directory containing spaces, and a custom prompt supplied through the profile environment. It completed another 20 commands. See the [terminal](candidate-custom-profile.png) and [raw sample](candidate-custom-profile.json).
