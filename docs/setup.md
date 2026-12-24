# Setup

SlopSSH is in development. **No installed package has been tested**: CI is
configured to build the packages below, and the steps follow from that
configuration, not from an install that was tried. Use disposable hosts,
profiles and files. Back up first if you already run 0.5.2: see
[recovery and rollback](recovery.md).

## Install a package

Packages are attached to draft GitHub releases by the tag workflow, or can be
downloaded as workflow artifacts. They are not signed. Compare the checksum if
one is published with the build you received.

| Package | Install | Remove |
|---|---|---|
| DEB (Debian, Ubuntu) | `sudo apt install ./<file>.deb` | `sudo apt remove slop-ssh` (check the name with `dpkg-deb -f <file>.deb Package`) |
| AppImage | `chmod +x <file>.AppImage`, then run it | Delete the file |
| Arch | `sudo pacman -U ./slopssh-<version>-1-x86_64.pkg.tar.zst` | `sudo pacman -R slopssh` |
| NSIS (`.exe`) | Run the installer | Windows **Installed apps** |
| MSI | Run the installer | Windows **Installed apps** |

Removing a package leaves the [configuration directory](recovery.md), keyring
entries and `known_hosts` in place.

Windows needs WebView2. Windows behaviour is unverified. There is no macOS
package.

The Arch package and the AUR recipe are described in
[arch-packaging.md](arch-packaging.md).

## Build from source

You need stable Rust (edition 2024), Node 22.12 or newer with npm, and Tauri
CLI 2. On Windows use the MSVC toolchain, Visual Studio C++ build tools, the
Windows SDK and WebView2. On Ubuntu install what CI installs:

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libwebkit2gtk-4.1-dev librsvg2-dev patchelf libssl-dev libgtk-3-dev libayatana-appindicator3-dev
```

Then, on either system:

```sh
cargo install tauri-cli --version "^2" --locked
npm ci --prefix frontend
cd crates/slopssh-tauri
cargo tauri dev      # development window; Vite listens on port 1420
cargo tauri build    # packages in target/release/bundle/
```

## First connection

1. Start SlopSSH. **Local shell** opens a terminal on this computer.
2. Choose **Add session** (`Ctrl+Shift+N`). Enter a name, host, port, user and
   how to sign in. Leave the password blank to be asked while connecting.
   A proxy (HTTP CONNECT or SOCKS5) or up to eight jump hosts can be set here,
   not both.
3. Select the host in the sidebar.
4. The first time, SlopSSH shows the server's key fingerprint. Compare it with
   one you got from the administrator over another channel. **Reject** stops
   before anything is sent to sign in. **Trust once** covers this connection.
   **Trust and remember** writes to your OpenSSH `known_hosts`. Each jump host
   is checked separately.
5. Use **Terminal**, **Files** and **Tools** at the top right for the same host.
   Shortcuts are listed in [shortcuts.md](shortcuts.md).

To change a saved host later, open its menu in the sidebar and choose **Edit…**.
To bring hosts over from OpenSSH, use **Import sessions** and pick your SSH
config; nothing is saved before you confirm the preview.

### A server key that changed

SlopSSH blocks the connection and does not replace the old key.

1. Get the new public key or SHA-256 fingerprint from the administrator through
   a trusted channel.
2. Back up `known_hosts`. Find the entry with `ssh-keygen -F hostname`, or
   `ssh-keygen -F '[hostname]:port'` for a custom port.
3. Remove only that stale entry, reconnect and compare the fingerprint again
   before choosing **Trust and remember**.

## Local shell profile

**Settings → Terminal → Local shell** selects the system shell, an absolute
executable path or a detected Windows profile. Arguments are a JSON array such
as `["-NoLogo"]`. Environment overrides are stored in `settings.toml`, so keep
secrets out of them.
