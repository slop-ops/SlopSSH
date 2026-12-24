# SlopSSH 0.5.2 production review

Reviewed 2026-12-14 at `cb355c9`. **Hold stable distribution.** Build a dependable terminal and safe SSH/SFTP client first. Keep the existing stack through a measured beta. There is clear evidence of waiting, duplicated input handling and incomplete lifecycle management. Changing renderers or languages now would leave those problems in place.

The findings below describe the reviewed commit. The current implementation status is recorded in PLAN.md.

## Scope and evidence

This is a source review of the core, desktop adapter, webview, plugin examples and delivery workflows, plus local checks on Linux. Findings describe code paths and likely consequences. Windows behavior is user-reported. No instrumented native session, real server interoperability run, visual usability study or competitor benchmark was performed. P0 blocks use with real credentials or important data. P1 blocks the daily-driver beta. P2 is a parity gap that can be scoped out explicitly. Sprint IDs refer to [PLAN.md](PLAN.md).

## What to borrow

The [Tabby feature list](https://github.com/Eugeny/tabby#terminal-features) describes nested panes, keyboard chords, remembered tabs, shell profiles, Unicode, paste handling and Windows shell choices. Its [plugin examples](https://github.com/Eugeny/tabby#plugins) illustrate how extensions add actions and themes. [Muon SSH's feature guide](https://github.com/subhra74/snowflake#features) centers on administering a server from files, editor, logs and process views without installing a server agent. These are upstream descriptions, not measured performance claims.

| User task | Reference behavior | SlopSSH today | Product decision |
|---|---|---|---|
| Start work on Windows | Tabby profiles for PowerShell, CMD, WSL and Unix-like shells | Environment-based PTY launch | Native defaults first, optional detected profiles, S2 |
| Drive the app from a terminal | Tabby configurable chords and shortcuts | Global bindings plus independent terminal and menu handlers | One scoped command registry and palette, S4 |
| Work across panes | Tabby nested splits and remembered tabs | Two SSH slots, separate local workspace | One recursive layout with keyboard focus and restore, S5 |
| Use full-screen programs | Tabby Unicode, fast output, paste protections | xterm with IPC and custom handlers | Verify bytes, modes, resize and latency before changing emulator, S3–4 |
| Connect through infrastructure | Tabby jumps, forwarding, agents and login scripts | Jump, proxy, forwarding and X11 code, limited interactive auth | Certify routes independently, defer agent forwarding and script automation, S1/S9 |
| Move and edit files | Muon file actions, remote editor, privileged workflows and cross-server drag | Dual-pane SFTP, queue, editor and archive commands | Safe single-server operations first, defer privilege elevation and cross-server copies, S7 |
| Diagnose an incident | Muon paged large logs, content search, process and disk analysis | Tail refresh, search scripts and dashboard panels | Bounded paging, capability checks and linked tools, S8 |
| Reuse context | Muon opens terminals at a directory and offers snippets | Separate views and snippet callbacks | Open here, reveal file, preview target and return focus, S6–8 |
| Extend the client | Tabby settings-based plugin ecosystem | Discovery, metadata and Wasmtime pieces | Versioned Wasm preview with one working example, S10 |

Three distinct promises matter. **Pane multiplexing** arranges concurrent terminal views. **SSH multiplexing** shares a verified connection among independent shell and SFTP channels. **Process persistence** needs a surviving process on the server or a separate host service. A saved layout cannot resume a dead shell. Offer explicit tmux attachment later if users need remote continuity.

## Findings by failure mode

Paths below use [core](crates/slopssh-core/src), [desktop](crates/slopssh-tauri/src) and [UI](frontend/src) as roots.

### P0 · Trust, secrets and remote writes

1. **Unknown server approval comes too late (S1).** In core `ssh/connection.rs`, `check_server_key` rejects a changed key but records an unknown key and returns true. Authentication proceeds before `ssh/session_manager.rs` collects the pending decision. UI `lib/api/invoke.ts` defines acceptHostKey without a corresponding UI call site. A later dialog alone cannot protect first use. Pause before authentication and bind the decision to that exact connection attempt, including every jump.
2. **Credential failures are ambiguous (S1).** Desktop `state.rs` selects keyring with automatic fallback. Core `credentials/store.rs` writes credentials.json using machine-derived encryption from utils.rs and returns the stored value on decryption error. The user may misunderstand where secrets live, and unreadable data can be treated as a password. Default to session-only storage when the keyring is unavailable. Handle legacy files explicitly and preserve originals until migration is verified.
3. **Remote actions mix filenames with command text (S1/S7/S8).** UI `components/files/FileEditor.svelte` constructs a privileged copy command. `components/tools/LogViewer.svelte` builds a tail command with partial escaping. A filename must remain data even when supplied by the remote system. Prefer SFTP, keep intentional interactive commands separate, centralize unavoidable shell operations and disable unverified privileged actions.
4. **Transfer interruption threatens existing content (S7).** Core `file_transfer/engine.rs` creates the remote destination for upload and uses File::create on the final download path before completion. Cancellation cannot restore an overwritten original. Use a unique sibling temporary file and an explicit commit operation. Clarify what happens when the server lacks safe replacement. Editor writes need the same protection plus conflict checks.

### P1 · Terminal behavior and speed

5. **Windows launch has two separate problems (S2).** Core `local_terminal/pty.rs` reads SHELL with a /bin/sh fallback on every OS. A Bash value could be inherited. No hardcoded Bash search was found there. Desktop `main.rs` lacks a Windows GUI subsystem attribute and `commands/system_cmds.rs` invokes reg for font enumeration. Trace process parentage and window lifetime in release builds. A persistent console and a brief helper window can require different fixes.
6. **Closing an idle local session can stall (S2).** The child handle goes out of scope after spawn. Drop sets a flag, takes a reader field initialized to None and joins the thread while the master still exists. The blocking read may never observe cancellation. Desktop `local_terminal_cmds.rs` closes under the manager lock. Own termination and reaping, signal exit once and wait outside the shared lock.
7. **Typing can queue behind a read (S3).** Core `ssh/channel.rs` holds the channel mutex around a wait with a 100 ms timeout. Write, resize and EOF need that mutex. Desktop `commands/ssh_cmds.rs` also holds the shared manager lock across connect and shell writes. One slow host can affect another. The timeout is a code fact, not measured input latency. Measure queue wait separately from network and paint. Use independently driven channel I/O with bounded queues.
8. **Text and control input can be wrong (S3/S4).** Both terminal components instantiate a decoder per output chunk. UTF-8 characters may span messages. Ctrl+Backspace and Ctrl+Delete call terminal.write, which feeds the display instead of the PTY. Right-click sends clipboard text straight to the backend, bypassing xterm's paste handling. Use a shared byte pipeline, explicit input actions, bracketed paste and a multiline preview.
9. **Shell exit and transport loss need different UI (S3/S5).** The SSH read loop forwards Data, ignores other messages and exits silently on None. A local EOF ends the reader thread. TerminalHolder forwards a terminal disconnect callback at session scope. Provide per-channel exit status, preserve scrollback and distinguish closing one pane from losing every channel.
10. **Keyboard ownership is fragmented (S4).** UI `lib/utils/shortcuts.ts` skips textareas except Escape, which also affects xterm's input surface. Custom bindings follow defaults and serialization excludes actions already present in defaults. AppShell next/previous handlers only set a tab when a remote workspace exists. Native `menu.rs` assigns Ctrl+W to close, conflicting with shell word deletion. Test key delivery at the receiver with and without a selection, composition and modal focus.
11. **Restore saves the wrong level of identity (S5).** UI `components/layout/AppShell.svelte` stores activeSessionId as active_tab_id, omits split geometry and skips offline remote sessions on restore. A fresh process normally has no live handles. Model saved profile, live connection, tab, pane and channel independently. Reopen offline placeholders and reconnect deliberately.

### P1 · UX, operations and delivery

12. **The control hierarchy competes with the work (S6).** AppShell spans 1,422 lines including CSS. It renders a session bar, toolbar, terminal controls and another tab layer, with repeated creation actions and separate local markup. The empty state gives hints while actions live elsewhere. Reduce persistent rows, keep the target host visible, put frequent actions within keyboard reach and show recovery next to the affected pane. Verify with timed tasks and screenshots before accepting a redesign.
13. **Hidden work has a cost (S3/S8).** AppShell hides mounted workspaces and views. LogViewer runs effects and a refresh timer, and `lib/utils/toolCache.ts` has time-based freshness without a capacity limit. Check idle polling and memory by session count. Keep shell output alive with bounded scrollback while pausing background dashboards. Tail plus local filtering cannot search older pages.
14. **Authentication and networking need proof (S9).** Desktop ssh_connect supplies one pre-collected password response for keyboard-interactive. That does not establish multi-round MFA support. Core `ssh/port_forward.rs` drops remote cancellation errors. Verify actual listener closure, connection identity, timeout behavior and reconnect cleanup. Avoid advertising SCP, agent support or automatic recovery without a complete tested route.
15. **Release mechanics can overstate readiness (S0/S11).** CI runs tests on Ubuntu and builds on Windows. The release workflow publishes directly as stable, and the Linux retry loop can finish successfully after the last failed build because sleep succeeds. Asset filtering checks a nonempty count. Core `updater/github.rs` buffers downloads and writes them without signature verification in that path. Require exact artifacts, independent verification and a staged release decision.
16. **Smoke coverage gives weak signals (S0).** UI `tests/e2e/app.spec.ts` accepts body as a sidebar fallback, checks a boolean's type for settings and accepts zero headings. A green run cannot prove those interactions. Desktop webviews, native menus and process handling require their own tests.

### P2 · Extensions

17. **Discovery is disconnected from guest behavior (S10).** Core `plugin/host.rs` synthesizes a manifest with ExecuteCommand and dispatches Rust callbacks. WasmLoader in loader.rs compiles modules and creates stores, with no production caller found. The hello guest exports its own manifest. The build script skips installation on Wasm success and attempts a native-library fallback. Keep execution disabled until grants, resource bounds, compatibility and clean disablement are demonstrated. Measure the impact of including Wasmtime in the default build.

## Local verification

| Check | Result and interpretation |
|---|---|
| Rust core | First parallel run had 299 passes, two read-only log-directory errors and one DISPLAY failure. With writable temporary XDG_CONFIG_HOME and XDG_DATA_HOME and `cargo test --locked -p slopssh-core -- --test-threads=1`, all 302 passed. Isolate environment-dependent tests before relying on parallel CI. |
| Desktop workspace | `cargo test --locked --workspace` stopped during compilation because pkg-config could not find javascriptcoregtk-4.1. Desktop behavior remains unverified. |
| Frontend | Node 26.15.0 with existing dependencies. 86 Vitest tests passed across eight files. Type checking reported zero errors and 23 warnings, including 15 unassociated form labels. Vite built successfully with warnings including chunk size and an ineffective dynamic locale import. |
| Browser | The pinned Chromium shell was missing and installation stalled. A temporary Playwright configuration using existing Chromium shell build 1255 and the same six tests yielded five passes. The sidebar assertion failed because the locator matched both body and aside. The page snapshot contained the sidebar. Vite also logged missing Tauri transformCallback errors. This run measures the browser harness only. |

These checks establish a baseline for S0. No application fixes were applied as part of this review.
