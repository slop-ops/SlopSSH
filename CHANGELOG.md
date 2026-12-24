# Changelog

All notable changes to SlopSSH (Rust/Tauri rewrite) will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.6.0] - 2026-12-25
Tested on one Linux machine. Windows and the installed packages have had little use so far, so please report problems.

### Added
- Split panes: nested, movable, zoomable, with local and remote shells side by side, restored after a restart. Remote panes come back offline and connect on request.
- Command palette, a shortcut editor with chords, and a warning before pasting several lines.
- Local shell profiles with program, arguments, folder and environment.
- Host key questions before any password is sent, for every jump host as well.
- Keyboard-interactive sign-in, passphrase and password prompts, proxies with a password, up to eight jump hosts, all editable in the session editor.
- Local and remote port forwarding with status, and X11 forwarding on Linux.
- SSH config import with a preview, and export of sessions and snippets without secrets.
- Transfer queue with a limit per host, conflict questions, retry and a list of partial files.
- Log viewer that pages through large files, follows rotation and searches; process, port, disk and load panels that say what is missing.
- Plugin preview with consent, limits and safe mode, left out of default builds.
- Backups of saved hosts, settings and snippets, with automatic recovery of a damaged file.
- Arch Linux packages, checksums and an advisory check in the release workflows.

### Changed
- Terminals, files and tools of a host share one connection.
- Quitting asks when files are unsaved or transfers are running. Closing the window quits when the desktop has no tray.
- Linux passwords are kept in the Secret Service. The kernel keyring used before forgot them at restart, so they have to be entered once more.
- AES-GCM is preferred where the processor supports it. SFTP moved 1 GiB faster than the `sftp` command in both directions on loopback.
- The default is four parallel transfers per host.
- Updates are announced only. The app no longer downloads or runs an installer.
- A release is published only after every test passes and the full package set is checked.

### Fixed
- Processes, search and system information work from Windows. Its builds sent the scripts with Windows line endings, which Linux servers reject.
- Typing no longer waits while another host connects, stalls or transfers.
- Text split between two reads is no longer garbled.
- A failed, cancelled or interrupted transfer leaves the original file as it was.
- Shells of a returning host no longer take the keyboard from another server's pane.
- Saving settings or hosts can no longer leave a half-written file.
- Pasting text copied from another application works on Linux.
- Local shells know their terminal type, report how they ended and leave no process behind.

### Removed
- The `.slopssh` file association, which opened nothing.
- Privileged file commands from the desktop bridge.

### Security
- russh, russh-sftp and other dependencies updated. No advisory known to `cargo deny` or `npm audit` remains.
- A server can only open the forwarding and X11 channels that were asked for.

## [0.5.2] - 2026-09-22

### Added
- System font picker in Settings with cross-platform native font discovery (`get_system_fonts`)
- Canvas-based monospace font width measurement and spacing fallback in `fonts.ts`
- Unit test suite for system font discovery and metric calculations in `fonts.test.ts`

### Fixed
- Terminal tab switching and focus management to prevent blank panes and input routing issues
- Monospace font rendering and alignment inconsistencies in xterm across custom font selections
- GitHub Actions release pipeline safeguards against mismatched release versions and empty artifact uploads

## [0.5.1] - 2026-09-18

### Added
- Tab utilities module (`tabs.ts`) with dynamic non-colliding title calculation (`getNextTerminalTitle`) and adjacent tab reordering (`placeAdjacent`)
- Unit test suite for tab naming and placement in `tabs.test.ts`
- Polished dark dropdown box styling with custom chevron SVG indicator and theme input backgrounds

### Fixed
- Terminal history and buffer clearing when switching between connected hosts and local terminal by preserving workspaces in the DOM with CSS visibility (`display: none` / `.hidden`)
- Terminal split multiplexing destruction: terminals now stay mounted in memory during split toggling, divider resizing, and pane switching
- Auto-creation of a second terminal tab (`Terminal 2`) when activating split mode on a session with 1 tab
- Split tab positioning: secondary terminal tab is placed immediately adjacent to the primary tab in the tab bar when exiting split mode
- Tab naming collisions (repeated "Terminal 2") replaced with sequential numbering based on existing tabs
- Purely white select dropdown menus in Settings and dialogs resolved by setting `color-scheme: dark` across all dark themes

## [0.5.0] - 2026-09-18

### Added
- Real-time host search in sidebar with match counter, clear button, and auto-expanding folders
- Ability to create a host directly inside a specified folder via folder hover button
- Folder selector dropdown in New Session Dialog with destination folder assignment
- Snippets toggle button with icon in terminal controls header bar
- Close button (`✕`) in Snippets panel
- Automatic channel retry with exponential backoff for multiplexed SSH terminal connections

### Changed
- Resolved GUI freezes when opening secondary terminals by releasing `ssh_manager` mutex prior to network round-trips
- Fixed view switching freeze across Terminal, Files, and Tools views in Svelte 5 via immutable workspace updates
- Fixed sidebar folder collapsing/expanding reactivity in Svelte 5 (`new Set`)
- Fixed sidebar server element button styling to properly match dark theme (`background: transparent`)
- Consolidated duplicate `<` collapse buttons into a single clean sidebar toggle button
- Closed remote execution channels immediately on completion to prevent OpenSSH `MaxSessions 10` exhaustion

### Removed
- Obsolete `+$` local terminal button and single-letter `S` snippet button from terminal tab bar


- Session backup rotation: keeps last 5 backup copies (`sessions.json.bak.1` through `.bak.5`) before each save
- Tab state persistence: open tabs saved to disk and restored on next launch
- Auto-update download: download release assets from GitHub to config directory
- Dynamic tray tooltip: shows active SSH sessions and transfer counts in system tray
- Portable mode: detect `portable.marker` file next to binary for relative config paths
- File size check in editor: refuses to open files larger than 10 MB
- `is_portable()` function in config paths module
- `cleanup_tasks()` and `abort_all()` methods on TransferEngine for spawned task management
- `download_update()` method on UpdateChecker for fetching release assets
- `update_tray_tooltip` IPC command for dynamic tray tooltip updates
- `download_update` IPC command for downloading updates
- `save_tab_state`, `load_tab_state`, `clear_tab_state` IPC commands
- `tab_state.rs` module with `TabState` and `SavedTab` structs
- `fileTooLarge` i18n key in all 7 languages

### Changed

- **AppState split into per-concern mutexes** — individual `tokio::sync::Mutex` per field reduces lock contention across all 72 IPC commands
- `TransferEngine::spawn_upload()` and `spawn_download()` now track spawned tasks in a `HashMap<String, JoinHandle<()>>`
- `SessionStore` now supports configurable file paths for testing (`save_to()`, `load_from()`)
- `get_settings` and `open_in_editor` are now async (previously used `blocking_lock()`)
- Config paths module now supports portable mode with `portable.marker` detection

### Removed

- Outer `Mutex<AppState>` wrapper — replaced with internal per-field mutexes
- Unused `state` parameters from commands that don't access AppState

### Documentation

- Added `///` doc comments to all public items in `slopssh-core` (300+ items)
- Added `//!` module-level documentation to all modules in `slopssh-core` (30+ modules)
- Added `ARCHITECTURE.md` describing data flow, IPC model, plugin system, SSH lifecycle

### Tests

- Session store tests: 4 new tests for backup rotation (total: 10)
- Tab state tests: 3 new tests for serialization (total: 3)
- Config paths tests: 1 new test for portable mode detection (total: 12)
- Total: 300 Rust tests + 67 frontend tests = 367 total

## [0.1.0] - 2026-04-15

### Added

- Initial release of SlopSSH Rust/Tauri rewrite
- SSH engine with russh (password, pubkey, keyboard-interactive auth)
- SFTP file browser with upload/download
- Terminal emulator with xterm.js
- Session management with folder tree
- Port forwarding (local and remote)
- Jump host tunneling
- X11 forwarding
- Connection pooling
- System tools (process viewer, log viewer, disk analyzer, search, system info, system load, port viewer)
- SSH key manager
- Command snippets
- Plugin system (WASM sandbox)
- i18n with 7 languages (English, Chinese, German, Spanish, French, Portuguese, Russian)
- Dark/light theme system
- Keyboard shortcuts
- File type associations
- System tray integration
- Auto-updater (GitHub API)
- Cross-platform packaging (Linux deb/AppImage, Windows NSIS/MSI)
- CI/CD via GitHub Actions
- 292 Rust unit tests
- 67 frontend unit tests
- 3 Playwright E2E test specs
