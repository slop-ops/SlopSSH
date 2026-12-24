# SlopSSH production plan

**Starting point** — 0.5.2, commit cb355c9. The [review](PRODUCTION_REVIEW.md) explains the defects and the [previous checklist](docs/previous-fix-plan.md) records earlier work. Its completion labels are historical.

**Status, 25 December 2026** — The implementation work of S0–S11 is done and tested on one Linux machine. 0.6.0 is the beta for live testers. **It is not a stable release:** nothing has been tried on Windows, nothing is signed and nobody outside the project has used it. See [status](#status).

**Release promise** — A Windows or Linux user can open a native shell, verify an SSH server, split panes, switch by keyboard, transfer and edit files, investigate a problem and recover from a disconnect without sending input to the wrong host or damaging an existing file.

## Delivery model

Plan for two-week iterations with one primary engineering stream. Each sprint is a scope estimate. Split work that exceeds capacity and keep the exit criteria. Re-estimate after S0 and S3. Owners below are responsibilities one person can cover sequentially. Start with Windows 11 x64 and Ubuntu 24.04 x64 as proposed reference systems. Add other platforms only with repeatable package tests.

| Milestone | Required evidence | Distribution |
|---|---|---|
| S0–S2 | Baseline, safe connection decisions, clean Windows launch | Internal builds with throwaway data |
| S3–S6 | Responsive terminal, keyboard, layout recovery and usable navigation | Terminal alpha with unsafe file mutations and unverified tools disabled |
| S7–S9 | File integrity, useful diagnostics, verified routes | Opt-in beta |
| S10 | Working isolated guest or preview removed from default build | Separate preview |
| S11–S12 | Measured performance, verified packages, field feedback and rollback drill | Release candidate then stable |

S1 and S2 can proceed independently after S0. S3 feeds S4 and S5. Prototype S6 during S4, integrate after S5. S7 requires S1 and the connection model from S3. S8 builds on S7. Start the S9 fixtures in S1. S10 depends on S4's action model and may slip independently. Start performance and packaging checks in S0 and repeat every sprint.

Every ticket needs a failing example, an owner, a regression test at the appropriate layer, a failure or cancellation case and an updated user-facing description. Attach OS, build SHA and results to the milestone. Reopen any ticket whose advertised workflow still fails. Hide incomplete features from stable builds, including menu entries and IPC access.

## Status

A checked ticket is implemented and has evidence on Linux. An unchecked one says what is missing. Exit criteria are met only where the table says so.

| Sprint | State | Exit criteria |
|---|---|---|
| S0 | Workflows, fixtures and baseline written | Open: no workflow has run, no Windows baseline |
| S1 | Done | Met on Linux |
| S2 | Done in code. Windows code only type-checked | Open: needs Windows |
| S3 | Done | Met on Linux except Ctrl+C over SSH (384 ms, target 250). `vim`, `tmux` and PowerShell not tried |
| S4 | Done | Met with simulated keys. IME and a second physical layout not tried at a real shell |
| S5 | Done | Met on Linux |
| S6 | Done except the user study | Open: no participants. No screen reader check |
| S7 | Done | Met on Linux, up to 3 GiB files |
| S8 | Done | Met on Linux |
| S9 | Done except suspend and network changes | Met on Linux for the routes in [supported features](docs/supported-features.md) |
| S10 | Done, left out of default builds | Met on Linux |
| S11 | Scripts, workflows and measurements done | Open: signature and fresh VM. The eight-hour soak was dropped |
| S12 | Material prepared | Open: no pilot |

### Local verification

- `cargo test --workspace`: 451 tests, 468 with the plugin preview. Clippy without warnings in both.
- Against real OpenSSH servers on loopback: 16 tests (`scripts/run-*-fixture.py`).
- Web interface: 244 unit tests, 63 Playwright tests with a simulated backend, type check without errors or warnings.
- The release build on a private display: 17 functional scenarios, the budgets below and one hour under load. See the [results](docs/baselines/linux-candidate/README.md).
- `cargo deny` and `npm audit`: no known advisory, and none ignored.
- The Windows terminal code passes Clippy for the Windows target. It has not run on Windows since it was changed.
- The [Linux 0.5.2 baseline](docs/baselines/linux-0.5.2/README.md) has the earlier measurements, and Tabby and Muon SSH beside it.

### What only the owner can do

1. Push the branch and let the workflows run (S0.3, S11.2). In GitHub, enable private vulnerability reporting and add reviewers to the `stable-release` environment.
2. Run the [Windows checks](docs/windows-launch-verification.md) on Windows 11 (S0.5, S2) and the install, upgrade and removal tests on clean machines (S11.4).
3. For a stable release, obtain a code-signing certificate and a release key and store them as described in [releasing](docs/releasing.md) (S11.3). The beta is unsigned by choice.
4. Find five people for the three tasks in S6.1 and a pilot group for [S12](docs/pilot/README.md).

### Native smoke checklist for S0–S2

- Record the build SHA, package, OS, webview, shell and process tree. Start from an isolated profile with disposable fixtures.
- On Windows 11 install both package types separately. Launch from Explorer with a cleared `SHELL` and a machine without Git Bash or WSL. Verify a native prompt and capture any extra window before opening settings, during font enumeration and after restoring tabs.
- On Windows and Ubuntu, resize an idle local shell and close it while waiting for input. Open another shell, run a simple command and exit with a nonzero status. Check the visible exit status and repeat open and close while watching child processes.
- With a disposable SSH host, confirm the fingerprint independently and exercise reject, trust once and remember. Reconnect after each decision. Rotate the fixture key and verify it stays blocked. Repeat behind a disposable jump host and compare server authentication logs.
- Attach findings to the sprint before promoting any package. The browser IPC mocks cover UI behavior. The in-memory SSH fixture covers handshake order.

## S0 — Establish a trustworthy baseline

**Release engineering and QA · 3–5 days initially**

- [x] S0.1 Change tag publication to draft or prerelease pending explicit promotion. Make Linux build retries return failure on exhaustion. Verify with a forced build failure in a dry run.
- [x] S0.2 Build a small test environment with isolated profiles, a disposable OpenSSH/SFTP server, known fingerprints, controllable disconnects, a second host and a local PTY echo fixture. Keep secrets and transcripts out of artifacts.
- [ ] S0.3 Add Windows and Linux test jobs. Pin Node, Tauri CLI and lockfile use. Isolate XDG paths and DISPLAY tests. Run formatting, Clippy, unit tests, frontend checks, build and browser flows. Archive failures.
  - **Open:** Written in `verify.yml` and `audit.yml`. Never run on GitHub.
- [x] S0.4 Replace body fallbacks and tautologies in app.spec.ts with named controls, actual dialog opening, focus return and an accessibility scan. Mock IPC explicitly in the browser. Add a packaged native smoke checklist.
- [ ] S0.5 Record startup video, process tree, shell resolution, latency, memory, package size and screenshots for 0.5.2. Time the same tasks on Tabby and Muon where supported. Record versions and defaults.
  - **Open:** Linux is recorded. Windows is missing, and the Tabby and Muon SSH runs were single launches with different defaults.

**Exit** — Reproduce or mark each reported issue unconfirmed with environment details. Breaking the settings button fails a test. Broken packaging cannot publish. Store baseline data before changing performance-sensitive paths.

## S1 — Establish trust before authentication

**Core and desktop · P0 · review 1–3**

- [x] S1.1 Model resolving, verifying, awaiting decision, authenticating, connected, cancelled and failed. Pass an attempt-scoped trust request to the UI without holding the global session lock. Reject on timeout, dialog close or stale response.
- [x] S1.2 Display host, port, hop, algorithm and fingerprint. Offer reject, trust once and remember. Keep changed keys blocked with a separate verified replacement flow. Surface persistence errors. Recheck each hop and reconnect.
- [x] S1.3 Prefer native keyring, display actual storage mode and fall back to memory. Require explicit legacy file migration, verify reads before removal, handle corruption and delete credentials when requested. Redact logs, errors and exported profiles.
- [x] S1.4 Inventory remote command construction, plugin access, local file commands and imported settings. Disable unsafe privileged writes and unverified update downloads. Separate explicit user commands from typed file and tool operations.

**Exit** — A test server records zero authentication attempts for unknown keys before approval, changed keys, denial and timeout. Remembered matches reconnect. Concurrent dialogs cannot approve another host. Locked keyring, corrupted file and portable profile tests pass.

## S2 — Fix native launch and PTY lifetime

**Desktop and core · review 5–6**

- [ ] S2.1 Reproduce from Explorer using installed MSI and NSIS builds. Compare a clean launch, restored local tabs, first shell and font settings. Identify the owner of every console before changing flags.
  - **Open:** Needs Windows 11 with installed MSI and NSIS builds.
- [ ] S2.2 Use the Windows GUI subsystem for release builds and keep debug logs accessible. Suppress console creation only for confirmed noninteractive helpers. Verify the PTY remains interactive.
  - **Open:** Implemented. Needs a check on Windows that no console appears.
- [ ] S2.3 Add profiles with executable, argument list, working directory and environment overrides. Validate saved choices. On Windows prefer explicit selection, detected pwsh, Windows PowerShell, then a valid ComSpec or system cmd. Offer WSL and Git Bash only when available. On Unix validate SHELL and fall back to /bin/sh. Explain missing selections and offer recovery.
  - **Open:** Implemented and tested on Linux. Shell detection has not run on Windows.
- [ ] S2.4 Retain the child and an interruptible reader. Deliver exit code once. Close handles, terminate owned jobs when appropriate and reap off the UI path. Release the registry lock before waiting. Prevent late output after close.
  - **Open:** Implemented and tested on Linux, including 100 open and close cycles. The ConPTY tests have not run on Windows.

**Exit** — On Windows without Git, WSL or SHELL, launch from Explorer ten times with no extra console and a usable prompt. Repeat with a stale Unix SHELL, a path containing spaces and a custom profile. On both OSes verify resize, shell exit and 100 open/close cycles with no orphan or blocked shutdown.

## S3 — Make terminal I/O responsive and correct

**Core and webview · review 7–9**

- [x] S3.1 Instrument input enqueue, channel write, output receipt and xterm render without logging content. Reproduce typing in host B while A connects, idles or transfers.
- [x] S3.2 Release the registry lock after handle lookup. Replace the timed read under the channel mutex with split I/O or a single task selecting incoming data and queued writes, resize and close. Preserve input order, coalesce resizes and bound buffering.
- [x] S3.3 Extract a shared terminal controller for local and SSH adapters. Feed xterm byte arrays or a per-channel streaming decoder. Batch output within a frame budget and honor renderer backpressure. Benchmark binary IPC against base64 before switching.
- [x] S3.4 Model shell EOF, nonzero exit, transport loss and intentional close separately. Keep scrollback on exit. Dispose listeners and renderer resources exactly once, including close during async open. Refit on visibility and DPI changes.

**Exit** — Split UTF-8 at every byte boundary in a multilingual fixture, including emoji and combining text. Verify no dropped or duplicated output. Exercise vim, less, tmux, top and PowerShell with alternate screen, colors, mouse, cursor keys and repeated resize. Host B remains responsive while A times out. Meet the latency targets below or record a blocking trace.

## S4 — Keyboard-first control

**Webview and native menu · review 8, 10**

- [x] S4.1 Define command IDs, titles, contexts, defaults and enablement. Route menu, toolbar, palette, snippets and key handlers through one dispatcher. Resolve modal, focused widget, active pane and global scopes in order. Preserve unclaimed input for the shell.
- [x] S4.2 Add a searchable shortcut editor with replace, unbind, reset, collision hints, chord timeout and persisted overrides. Handle physical versus logical keys, shifted letters, AltGr, IME and non-English layouts. Prevent double firing by native accelerators.
- [x] S4.3 Provide local/SSH tab creation, next/previous, direct selection, reopen, split, move focus, resize, zoom, close, search, files, tools and settings. Show bindings next to commands. Default Ctrl+C to interrupt and Ctrl+W to shell editing in terminals. Use explicit app shortcuts for copy and close.
- [x] S4.4 Send custom editing sequences through the input adapter. Centralize keyboard and context-menu paste through xterm. Respect bracketed paste, warn before multiline sends and show the destination. Make copy-on-select optional.

**Exit** — A keyboard-only session opens three tabs, cycles both ways, changes bindings, restarts and verifies the override. Test Ctrl+C/D/R/W, Escape, Tab, Ctrl+Backspace, selection, clipboard denial, multiline cancel, IME and two layouts at a real shell. One action reaches exactly one target.

## S5 — Multiplexing and restart recovery

**Workspace and SSH · review 9–11**

- [x] S5.1 Replace paired pane fields with a recursive split tree. A tab owns a root, a split owns direction, ratio and children, a leaf references a unique terminal. Persist focused leaf and tab order. Keep saved profile IDs separate from live transport and channel IDs.
- [x] S5.2 Support mixed local and remote leaves, directional focus, move, equalize, zoom, minimum sizes and close-to-sibling. Label each host clearly. Moving a pane must preserve its running terminal and scrollback.
- [x] S5.3 Reuse one verified SSH transport per compatible live session, with independent channels for panes and SFTP. Track owners, forward and transfer lifetimes. Handle server channel limits visibly. Never share across different identities or trust routes.
- [x] S5.4 Version and atomically save layout metadata. Migrate old flat tabs, validate IDs and ratios, back up malformed state and restore offline placeholders. Reconnect on explicit action. Never replay previous input, secrets or snippets.

**Exit** — Build four nested panes across two servers and one local shell. Verify focus, resize, close, move, zoom and restart. Count server transports and channels. Dropping one connection leaves other hosts usable. A shell exit leaves siblings alive. Restore a 0.5.2 profile without losing sessions.

## S6 — Redesign the daily workspace

**Design and webview · review 12**

- [ ] S6.1 Capture current screens and test three tasks with five representative users. Start a shell, split and switch host, then find a remote file and return. Record misdirected input, completion time and where users hesitate.
  - **Open:** Needs five participants.
- [x] S6.2 Prototype one searchable, collapsible session rail, one workspace tab strip, a compact Terminal / Files / Tools switch and a status area showing target, connection state and transfer count. Keep secondary actions in the palette or overflow. Give empty state direct Local shell, Connect and Import actions.
- [x] S6.3 Extract workspace state, menu dispatch and persistence from AppShell. Define shared spacing, typography, focus, contrast and semantic color tokens. Replace duplicated buttons and mixed icon styles. Use text plus icons for error, offline and connecting states.
- [ ] S6.4 Fix label associations and keyboard access. Restore focus after dialogs. Test light and dark themes, long translated text, 1024×768 through 4K, 100–200% scaling, keyboard-only use and screen reader announcements. Preserve user-selected terminal colors.
  - **Open:** Labels, focus return, both themes, long text at 1024×768, and layouts from 640×400 to 4K at 100–200% scaling are tested, the last in a browser only. No screen reader has been tried.

**Exit** — At least four of five participants complete each task unaided with no wrong-host input. Save comparable screenshots, eliminate accessibility warnings on the changed paths and check the smallest supported window for unreachable controls.

## S7 — Make SFTP and editing safe

**Core and files UI · P0 for file operations · review 3–4**

- [x] S7.1 Define queued, running, cancelling, cancelled, failed and committed states. Register before spawning. Limit concurrency by host, report final state once, support retry and keep progress visible when switching views.
- [x] S7.2 Stage uploads and downloads beside their destination. Validate length, close and flush before replacement. Detect destination changes, ask before overwrite and offer keep-both. Refuse unsafe replacement when atomic rename is unavailable. Reconcile abandoned partial files after restart.
- [x] S7.3 Add editor conflict detection against original metadata and content where needed. Preserve line endings, encoding and permissions. Reject unsupported binary or oversized input cleanly. Protect unsaved buffers on disconnect. Keep privileged save disabled pending a separate review.
- [ ] S7.4 Validate keyboard navigation, rename, permissions, symlink behavior, archive handling, local Windows paths and remote POSIX paths. Add open-terminal-here and reveal-in-files with explicit host and directory. Confirm deletes with count and location.
  - **Open:** Done for Linux and POSIX servers. Local Windows paths have not been tried on Windows.

**Exit** — Compare hashes in both directions for empty, small, multi-gigabyte and Unicode-named fixtures. Cancel before start, midway and before commit. Simulate full disk, permission denial, server loss and concurrent edit. The original survives every failed replacement. Queue totals match outcomes, including after reconnect.

## S8 — Connect Muon-style tools to the workspace

**Tools and webview · review 3, 12–13**

- [x] S8.1 Define the first remote target as Linux with OpenSSH. Detect available utilities and SFTP support per connection. Explain missing dependencies and permission failures per panel. Keep SFTP-only accounts usable.
- [x] S8.2 Replace periodic full tail reloads with bounded pages, follow mode, rotation detection, cancellable search and navigation to a match. Handle very long lines. Link file search results to editor, directory, logs or terminal as appropriate.
- [x] S8.3 Verify process, port, disk, system load and key views against known fixtures. Time out long scans, limit rows, label sampling time and stale results. Confirm state-changing actions with host and target. Keep read-only alternatives available.
- [x] S8.4 Pause polling in hidden views, cancel outstanding requests and discard responses from previous connection generations. Bound cache size and clear on disconnect. Scope snippets to the focused pane with a preview for multiline actions.

**Exit** — From a terminal locate a log, search beyond its first page, follow rotation, inspect a process and return to the same pane. A 1 GiB fixture opens without downloading the whole file. No hidden dashboard polling after settling. Test restricted accounts, missing tools and two hosts with identical paths.

## S9 — Verify connection profiles and routes

**SSH and QA · review 1, 11, 14**

- [x] S9.1 Exercise password, encrypted and unencrypted keys, passphrase cancellation and wrong credentials. Add interactive challenge rounds with per-prompt echo handling and cancellation. Treat agent authentication and forwarding as separate features.
- [ ] S9.2 Test direct, proxy, single jump and multi-hop connections against the S1 decision flow. Cover lost intermediate host, slow DNS, keepalive, suspend/resume and network changes. Bound retries, allow cancellation and require fresh trust decisions where identity changes.
  - **Open:** Proxies, jumps, slow DNS, keepalive and a lost hop are tested. Suspend, resume and a change of network are not.
- [x] S9.3 Test local and remote forwarding start, port collision, stop, disconnect and cleanup. Default to loopback. Warn on broader binding. Surface failed cancellation. Restrict X11 to verified platforms or hide it.
- [x] S9.4 Round-trip nested folders, imported SSH config, snippets, key references and portable settings. Preview unsupported directives and duplicate names. Verify no auto-execution on import. Publish a supported-feature table for each package.

**Exit** — For each advertised route run connect, shell, second channel, SFTP where supported, reconnect and close. No unexpected listener, reused credential or stale connection remains. Remove unsupported choices from the beta. Issue the beta only after S7 integrity tests and all earlier gates pass.

## S10 — Plugin preview

**Runtime and developer experience · review 17**

- [x] S10.1 Decide which features can be declarative, starting with themes and command metadata. For Wasm define a versioned manifest, host imports, event schema, memory ownership, compatibility and uninstall behavior. Keep the runtime optional.
- [x] S10.2 Repair the build script to copy validated Wasm only, fail on bad builds and respect the selected plugin directory. Use one real manifest in discovery and execution. Reject duplicates and incompatible versions before activation.
- [x] S10.3 Grant nothing by default. Scope permissions to plugin version and check every host call. Set memory, execution time, fuel and output limits. Isolate faults from the terminal. Provide safe mode and revocation. Exclude shell execution, secrets, arbitrary UI code and raw terminal capture in the preview.
- [x] S10.4 Wire hello to a sanitized connection event and a notification. Register one palette action through S4. Document build, installation, consent, debugging, update and removal. Measure package and startup cost with the runtime on and off.

**Exit** — A clean install can enable hello, see one notification, disable it and receive none after restart. Malformed, incompatible, looping and over-budget guests fail safely. If any gate fails, ship the client without the preview and track extension work separately.

## S11 — Measure and package the release candidate

**Performance and release engineering · review 7, 13, 15–16**

- [x] S11.1 Repeat S0 against release builds. Profile IPC copies, renderer fallback, event-loop stalls, session locks and idle polling. Optimize only measured bottlenecks. Run an eight-hour soak with ten shells, repeated transfers and reconnects.
  - One hour of load passed. The owner dropped the eight-hour run on 25 December 2026 in favour of feedback from beta testers. Two budgets are missed: Ctrl+C over SSH and memory kept after the first ten tabs.
- [ ] S11.2 Verify version equality across tag, Cargo, Tauri, npm and package metadata. Build from a clean checkout with locked dependencies. Check advisories, licenses, release permissions and dependency inventory. Require DEB, AppImage, Arch, NSIS and MSI packages and fail on missing, stale or duplicate artifacts.
  - **Open:** The checks and package workflows exist and the checks pass locally. The five packages have not been built by CI.
- [ ] S11.3 Sign Windows binaries and installers, publish signed checksums for every package and independently verify downloads. Separate release channels. Keep updates notification-only until signature, platform, version, interrupted download and rejection tests pass. Never execute an unverified download.
  - **Not for the beta:** Signing, checksums, verification and promotion are scripted and tested with throwaway keys. There is no certificate or release key. The updater only notifies.
- [ ] S11.4 On fresh VMs test install, first start, upgrade from 0.5.2, profile backup, uninstall, reinstall and rollback. Validate file associations, tray exit, fonts, clipboard, keyboard and no extra console. Publish setup, shortcuts, limitations, recovery and private issue-reporting instructions.
  - **Open:** The instructions are published. A rollback to 0.5.2 worked with a build from source. No package has been installed on a clean machine.

**Exit** — QA can verify and install the exact candidate from draft artifacts on each target. All critical tests pass twice on clean environments. A deliberately incomplete package set fails promotion. A previous compatible version restores a backed-up profile.

### Proposed performance budgets

These are starting targets. The [measured results](docs/baselines/linux-candidate/README.md) meet all but two on Linux. Confirm hardware, webview version and measurement methods in S0. Track process trees including the webview and report shared memory separately. Record per-OS results. Do not compare debug and release builds.

| Metric | Repeatable measurement | Initial acceptance target |
|---|---|---|
| Startup | Launch to first usable local prompt, 20 warm starts and 5 cold starts | Warm p95 ≤ 1.5 s, report cold runs separately |
| Interaction | 1,000 keystrokes to visible echo in a local PTY and loopback SSH, idle and during transfer | Local p95 ≤ 35 ms, loopback ≤ 50 ms, loaded ≤ 80 ms |
| Pane focus | 100 switches with ten shells open, key to visible target and input acknowledgement | p95 ≤ 75 ms, zero misroutes |
| Output | Known 100 MiB stream, compare received bytes before rendering, measure scroll and interrupt | No missing bytes, interrupt acknowledged within 250 ms on loopback |
| Footprint | Idle for 60 s, one and ten tabs, then 100 open/close cycles | Idle CPU < 1% of one core, retained growth ≤ 10% after settling |
| Transfers | Three 1 GiB runs against command-line SFTP on the same host and network | Median ≥ 80% of reference throughput, matching hashes |
| Distribution | Download size, installed size and whole-process memory against baseline and references | Investigate > 10% regression before promotion |

Use the same font, geometry, scrollback, shell, hardware and server for comparisons. Record raw results and p50/p95 when samples support them. Separate application delay from WAN latency. If the stack misses targets after profiling, prototype one alternative transport or renderer against the same fixtures before deciding on a rewrite.

## S12 — Pilot, promote and recover

**Release owner and QA**

- [ ] S12.1 Recruit a small opt-in group covering both platforms, mixed keyboard layouts, home and enterprise networks, large transfers and long sessions. Collect consent-based redacted diagnostics and task outcomes. Review issues daily for at least 14 days.
  - **Open:** Guide, consent form and triage list are ready. No pilot has run.
- [ ] S12.2 Require zero unresolved P0 or P1 defects in enabled paths, successful S11 evidence, no unexplained crashes in the soak, completed recovery rehearsal and documented lower-priority defects. Restart affected tests after every candidate change.
  - **Open:** Waits for S11 and the pilot.
- [ ] S12.3 Promote the tested artifact hashes without rebuilding. Publish compatibility, checksums, release notes, known issues and rollback instructions. Verify public downloads independently. Assign a release owner for the first 48 hours and review again after one week.
  - **Open:** The promotion workflow publishes the tested files without rebuilding. It has never run.
- [ ] S12.4 On trust failure, data loss, wrong-host input, signature mismatch or repeated startup failure, stop promotion immediately. Withdraw affected update metadata, notify users, preserve redacted evidence and point to the last verified compatible build. Restore pre-upgrade backups before downgrading an incompatible schema. If no safe build exists, suspend distribution until a fixed candidate passes the affected gates.
  - **Open:** The incident runbook is written. It has not been rehearsed.

**Exit** — Record a dated go/no-go decision with evidence links, known limitations, artifact hashes and named support owner. Review incident trends and prioritize the next patch before beginning new parity work.

## Later backlog

Evaluate tmux integration, agent forwarding, serial and Telnet profiles, Quake window, Zmodem, search inside compressed archives, cross-server transfer, audited privileged editing, opt-in broadcast input and a signed extension catalog separately. Each needs a demonstrated user task, support owner and failure model. Keep the terminal, trust and transfer gates in every release.
