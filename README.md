# SlopSSH

A desktop SSH client for Windows and Linux built with Rust, Tauri 2, Svelte 5 and xterm.js. The goal is to switch between local shells, SSH panes, remote files and diagnostics without losing your keyboard focus or your place on the server.

**0.6 is a beta.** [Packages](https://github.com/slop-ops/SlopSSH/releases) exist for Windows, Arch Linux, Debian and Ubuntu, and as an AppImage. They are not signed. The app has been tested on one Linux machine ([results](docs/baselines/linux-candidate/README.md)), not yet on Windows. Keep backups and [report problems](https://github.com/slop-ops/SlopSSH/issues/new/choose).

## What you can evaluate

| Area | Present in source | Limits to expect |
|---|---|---|
| Terminal | Local shells and SSH shells, search, paste confirmation, WebGL option | Not yet tested on Windows |
| Workspace | Saved hosts in folders, tabs, split panes, command palette, rebindable shortcuts, snippets with preview, layout restore | Remote panes are offline after a restart |
| Sessions | Editor for sign-in, proxy and jump hosts, SSH config import, export without secrets | No ssh-agent or certificates. Proxy and jump hosts cannot be combined |
| Remote files | Dual-pane SFTP, queue with per-host limit, conflict prompts, staged writes, editor, file operations | No folder transfers or resume |
| Administration | Processes, system load, disk, ports, log tail, search, key management | Linux servers; depends on remote commands and permissions |
| Connectivity | Password, key and keyboard-interactive sign-in, HTTP and SOCKS5 proxy, jump hosts, local and remote forwarding, X11 on Linux | See the supported-feature table for how each was tested |
| Customization | Themes, fonts, partial translations | [Plugins](docs/plugins.md) are a preview that packages leave out |

These describe implementation coverage. A successful build alone does not establish interoperability, speed or production support.

## Documentation

- [Setup and first connection](docs/setup.md)
- [Keyboard shortcuts](docs/shortcuts.md)
- [Known limitations](docs/limitations.md) and [supported features](docs/supported-features.md)
- [Data, backup, recovery and rollback](docs/recovery.md)
- [Security policy and private reporting](SECURITY.md)
- [Pilot material](docs/pilot/README.md) (for the beta)

The [production review](PRODUCTION_REVIEW.md) and [sprint plan](PLAN.md) describe the path to 1.0 and what is still open.

## Work on SlopSSH

- [Contribution and test guide](CONTRIBUTING.md)
- [Webview code and tests](frontend/README.md)
- [Plugin preview](docs/plugins.md) and [example plugin](crates/slopssh-plugins/README.md)
- [Release history](CHANGELOG.md) and [GPL-3.0 license](LICENSE)
