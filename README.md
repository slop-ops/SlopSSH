# SlopSSH

A desktop SSH client for Windows and Linux built with Rust, Tauri 2, Svelte 5 and xterm.js. The goal is to switch between local shells, SSH panes, remote files and diagnostics without losing your keyboard focus or your place on the server.

**SlopSSH is in development. Use disposable profiles, hosts and files.** Transfers can write directly to their final destination. Avoid editing important files with this build.

Read the [production review](PRODUCTION_REVIEW.md) for evidence and the [sprint plan](PLAN.md) for the proposed path to 1.0.

## What you can evaluate

| Area | Present in source | Limits to expect |
|---|---|---|
| Terminal | Local PTY, SSH shells, tabs, search in SSH, WebGL option | Windows package launch needs verification. Editing shortcuts and output decoding need work |
| Workspaces | Session tree, session tabs, horizontal or vertical SSH split, snippets | Two pane slots, separate local tabs, incomplete restart recovery |
| Remote files | Dual-pane SFTP, queue, editor, file operations | Test with copies. Cancellation and conflicts need stronger guarantees |
| Administration | Processes, system load, disk, ports, log tail, search, key management | Depends on remote commands and permissions. Log tail has limited history |
| Connectivity | Password and key paths, proxies, jump hosts, forwarding code | Test each route independently. X11 is platform dependent |
| Customization | Themes, fonts, seven locale files, plugin settings | Plugin discovery is experimental. Guest execution is unfinished |

These describe implementation coverage. A successful build alone does not establish interoperability, speed or production support.

## Run from the repository root

Use stable Rust with Cargo (edition 2024), Node 22.12+ with npm, and Tauri CLI 2. On Windows use the MSVC Rust toolchain, Visual Studio C++ build tools, Windows SDK and WebView2. On Ubuntu install the desktop build dependencies used by CI.

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libwebkit2gtk-4.1-dev librsvg2-dev patchelf libssl-dev libgtk-3-dev libayatana-appindicator3-dev
```

Then on either platform run

```sh
cargo install tauri-cli --version "^2" --locked
npm ci --prefix frontend
cd crates/slopssh-tauri
cargo tauri dev
```

The desktop config starts Vite on port 1420. Run inside a graphical session. For a local package run `cargo tauri build` from the same directory. With default Cargo paths, look under the repository's `target/release/bundle/` for DEB and AppImage on Linux or NSIS and MSI on Windows. Use CI or a local package build to test packaging. The tag workflow creates a draft prerelease for review.

## Arch Linux

Arch x86_64 packages are built in CI and attached to draft releases. See the [Arch and AUR guide](docs/arch-packaging.md) for installing a workflow artifact and publishing the source recipe.

## First SSH connection

Compare the server fingerprint with an administrator or another trusted source. Rejection stops authentication. Trust once applies to the current connection. Trust and remember writes to your OpenSSH known_hosts file. Each jump host has its own check. If a known key changes, verify the new fingerprint independently before updating known_hosts.

### Replacing a changed SSH key

1. Obtain the replacement public key or SHA-256 fingerprint from the server administrator through a trusted channel. If you have the public key file, compare it with `ssh-keygen -lf server-key.pub`.
2. Back up your OpenSSH known_hosts file. Find the affected entry with `ssh-keygen -F hostname`. For a custom port, use the quoted endpoint `[hostname]:port`.
3. Remove or replace only the stale entry for the verified endpoint. Reconnect and compare any prompt with the independently verified fingerprint before selecting **Trust and remember**.

## Local shell profiles

Open **Settings → Terminal → Local shell**. Choose the system shell, a custom absolute executable path, or a detected Windows profile. Arguments are a JSON array, such as `["-NoLogo"]`. The working directory must be an absolute path. Environment overrides are stored with settings, so keep secrets in the credential store. If a configured executable disappears, the terminal offers a one-time launch with system defaults.

## State and recovery

The normal config location is the OS configuration directory plus `slopssh`, usually `~/.config/slopssh` or `%APPDATA%\slopssh`. A `portable.marker` beside the executable selects a sibling `config` directory. See [path resolution](crates/slopssh-core/src/config/paths.rs).

Close the app and back up the directory before trying a new build. It may include settings.toml, sessions.json, snippets.json, tab_state.json and credentials.json. OS keyring entries are separate. When the keyring is unavailable, newly saved credentials stay in memory until exit. **Settings → Connection** shows the storage mode and can copy an older credentials.json into the keyring. The app verifies each entry before offered source removal. To delete credentials from the active store without deleting a connection profile, choose **Forget saved credentials** in the saved host’s context menu. Treat backups, logs, screenshots and session exports as sensitive. To revert a test, close the app and restore the matching build and configuration together. Tab state cannot keep a shell process alive after exit.

## Work on SlopSSH

- [Contribution and test guide](CONTRIBUTING.md)
- [Webview code and tests](frontend/README.md)
- [Wasm experiments](crates/slopssh-plugins/README.md)
- [Release history](CHANGELOG.md) and [GPL-3.0 license](LICENSE)
