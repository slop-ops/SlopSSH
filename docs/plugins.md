# Plugins (preview)

Plugins are experimental and left out of default builds. The manifest and guest
ABI can change between releases.

## Build the app with plugins

```sh
cd crates/slopssh-tauri
../../frontend/node_modules/.bin/tauri build --features plugins   # or: tauri dev --features plugins
```

Without the feature there is no Wasm runtime, no plugin command and no plugin
settings tab.

## Install the example

```sh
rustup target add wasm32-unknown-unknown
scripts/build-plugins.sh                  # or --out DIR, or set SLOPSSH_PLUGIN_DIR
```

The script builds each plugin, applies the same checks as the app and installs
only `plugin.toml` and `plugin.wasm`. If any plugin fails, nothing is installed.
It needs bash, so on Windows run it from Git Bash with
`--out "$APPDATA/slopssh/plugins"`.

The app reads `<config>/plugins/<directory>/`, where `<config>` is
`~/.config/slopssh` on Linux, `%APPDATA%\slopssh` on Windows, or `config/` next
to a portable executable (pass that with `--out`). `SLOPSSH_PLUGIN_DIR` selects
another folder for both the app and the script. The settings tab shows the folder
in use.

## Consent, updates and removal

Open Settings, then Plugins (preview). A new plugin runs nothing until you choose
**Allow and enable**. Consent is stored in `<config>/plugin_grants.json` for that
plugin id, version and the SHA-256 of its manifest and module. Changing either
file asks again.

Commands of enabled plugins also appear in the command palette as `Name: title`
and can be given a shortcut.

- **Disable** keeps consent and stops the plugin, also after a restart.
- **Revoke access** forgets consent.
- **Uninstall** revokes and deletes the plugin's directory.
- To update, install over the old files, press **Rescan folder** and allow the new
  content.

**Safe mode** runs no plugin: start with `--plugin-safe-mode` or set
`SLOPSSH_PLUGIN_SAFE_MODE=1`.

## What a plugin can do

| Permission | Effect |
|---|---|
| `notifications` | Call `slopssh.notify` to show a toast, labelled with the plugin name |
| `connection-events` | Receive `on_event` when a saved profile connects or its connection ends |

There is no way to run commands, read credentials, see terminal input or output,
open files or sockets, or draw UI. There is no WASI.

A connection event is exactly:

```json
{ "type": "connection", "state": "connected", "profile": "Build box" }
```

`state` is `connected` or `disconnected`. `profile` is the name you gave the saved
profile. If that name contains the host or user name, or `@`, `.` or `:`, the
guest receives `SSH session` instead. A name that identifies a server some other
way is passed on as written.

`disconnected` is sent when you disconnect and when a connection is lost, and the
guest cannot tell which it was. Reconnecting over a live connection sends only
`connected`. Nothing is sent while the app quits.

## Manifest

```toml
id = "hello"                # 2-64 of a-z, 0-9, "-"; starts with a letter
name = "Hello"
version = "0.1.0"           # semantic version
abi_version = 1
description = "Says hello when a saved profile connects."
permissions = ["notifications", "connection-events"]
events = ["connection"]

[[commands]]                # listed without running guest code
id = "greet"
title = "Say hello"
```

Unknown fields and permissions reject the manifest, as do duplicate ids (both
copies), symbolic links, a manifest over 64 KiB or a module over 4 MiB.

Themes are declarative and need no `plugin.wasm`:

```toml
[[themes]]
id = "dusk"
name = "Dusk"
[themes.colors]
bg_primary = "#1e1f22"
bg_secondary = "#2b2d30"
bg_tertiary = "#191a1c"
text_primary = "#dfe1e5"
text_secondary = "#9da0a8"
accent = "#3574f0"
border = "#393b40"
```

Using a plugin theme replaces your custom palette.

## Guest ABI 1

Exports:

| Export | Signature | Needed |
|---|---|---|
| `memory` | linear memory | always |
| `alloc` | `(len: i32) -> i32` | always |
| `dealloc` | `(ptr: i32, len: i32)` | always |
| `on_event` | `(ptr: i32, len: i32) -> i32` | with `events` |
| `run_command` | `(ptr: i32, len: i32) -> i32` | with `commands` |

The only permitted import is `slopssh.notify(ptr: i32, len: i32) -> i32`. Any
other import rejects the module.

**Ownership.** For input the host calls `alloc`, copies the bytes, calls the
handler and then calls `dealloc`. The handler borrows the buffer. `on_event` gets
the event JSON, `run_command` the command id. For output the guest owns the buffer
passed to `notify`; the host copies it during the call and keeps no pointer. Every
pointer and length is bounds-checked.

A handler returns 0 for success. `notify` takes `{"title": "...", "body": "..."}`
(title 1-80 characters, body up to 400) and returns 0, or -1 without permission,
-2 over the rate limit, -3 for invalid JSON or text.

Each call runs in a new instance, so keep no state between calls.

## Limits

| Resource | Limit per call |
|---|---|
| Linear memory | 16 MiB |
| Fuel | 50 million units |
| Time | 500 ms |
| `notify` payload | 1 KiB |
| Host calls | 32 |
| Notifications | 10 per minute per plugin |

A trap, or breaking the memory, fuel, time, payload or host-call limit, disables
that plugin and records why. Nothing it queued in that call is shown. Enabling it
again clears the fault. Guests run one at a time on their own thread.

## Debugging

The settings tab lists packages that were not loaded and why, and the fault of a
disabled plugin. Check a directory without starting the app:

```sh
cargo run -p slopssh-core --features plugins --example validate-plugin -- DIR
```

The app log records traps and dropped events. It never records event payloads or
notification text.

## Cost

Measured on Linux x86-64 with rustc 1.100.0, `cargo build --release -p
slopssh-tauri --features tauri/custom-protocol`, with and without `plugins`:

| Binary | Off | On | Added |
|---|---|---|---|
| As built | 36.4 MB | 50.3 MB | 13.9 MB |
| Stripped | 25.7 MB | 35.9 MB | 10.2 MB (40%) |
| Stripped, xz -9 | 6.5 MB | 8.8 MB | 2.3 MB |

Installer sizes were not measured. The median start to a prompt was 463 and 464 ms
without the feature and 453 and 501 ms with it (20 starts each), so a small cost
cannot be ruled out. With the feature on, startup adds one idle thread and a
directory scan, and the Wasm engine is created only when a module is first
activated or run.
