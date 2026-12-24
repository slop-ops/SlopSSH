# Supported features: sign-in, routes, forwarding and import

**No installed package has been tested.** Everything marked as tested below ran
from the source tree on one Arch Linux machine (OpenSSH 10.6). CI is configured
to build the DEB, AppImage, Arch, NSIS and MSI packages; building or installing
a package says nothing about the features in it.

## How things were tested

- **memory**: Rust tests against an in-process SSH server
  (`cargo test -p slopssh-core`).
- **OpenSSH**: real `sshd` on loopback (`python3 scripts/run-routes-fixture.py`,
  `python3 scripts/run-openssh-fixture.py`).
- **browser**: Playwright against the web interface with a simulated backend. It
  checks the dialogs, not SSH or the desktop webview.
- **unit**: tests of the logic alone, without a server.
- The release build itself was also [run](baselines/linux-candidate/README.md) on a
  private display with key sign-in, saved passwords and transfers.

| Feature | Tested how (Linux, from source) | DEB | AppImage | Arch | NSIS | MSI |
|---|---|---|---|---|---|---|
| Password, asked while connecting, with bounded retry | memory, browser | untested | untested | untested | untested | untested |
| Public key, unencrypted | memory, OpenSSH | untested | untested | untested | untested | untested |
| Encrypted key, passphrase prompt, cancel | memory, OpenSSH | untested | untested | untested | untested | untested |
| Keyboard-interactive (several rounds, echo per prompt) | memory, browser. Not against OpenSSH with PAM | untested | untested | untested | untested | untested |
| Second factor after a key or password (partial success) | unit only for key then keyboard-interactive. Not run end to end | untested | untested | untested | untested | untested |
| Direct connection | memory, OpenSSH | untested | untested | untested | untested | untested |
| One and two jump hosts | memory, OpenSSH | untested | untested | untested | untested | untested |
| HTTP and SOCKS5 proxy, with and without a password | OpenSSH through a test relay | untested | untested | untested | untested | untested |
| Cancel, timeouts, keepalive, lost jump host, changed host key | memory | untested | untested | untested | untested | untested |
| Local forwarding (`-L`) | memory, OpenSSH, browser | untested | untested | untested | untested | untested |
| Remote forwarding (`-R`), also through jump hosts | memory, OpenSSH, browser | untested | untested | untested | untested | untested |
| X11 forwarding | OpenSSH with Xwayland, connection setup only; no window was opened | untested | untested | untested | not offered | not offered |
| SSH config import with preview | unit, browser | untested | untested | untested | untested | untested |
| Export and import of sessions and snippets | unit, browser | untested | untested | untested | untested | untested |
| Wasm plugins (preview) | Rust tests, the built example, browser | not included | not included | not included | not included | not included |

## Packages

- CI builds packages without the `plugins` feature, so they contain no Wasm
  runtime and no plugin settings. See [the plugin guide](plugins.md) to build
  with it.
- A release build creates a draft. Signing, checksums and promotion to stable are
  described in [releasing.md](releasing.md). None of it has run on GitHub or with
  real keys yet.
- The app says when a newer version exists. It downloads and installs nothing.

Windows behaviour is unverified for every row. macOS has no package and was not
tested.

## Limits

### Sign-in

- ssh-agent, agent forwarding, GSSAPI, FIDO security keys and OpenSSH
  certificates are not supported, and no setting offers them.
- Default key files such as `~/.ssh/id_ed25519` are not tried. A session uses
  the key file it names.
- Keyboard-interactive answers are never saved. While connecting, "Save
  password" is offered only for the destination's and the proxy's password. The
  session editor can also save key passphrases and jump host passwords.

### Proxies and jump hosts

- The session editor sets a proxy or up to eight jump hosts, not both.
- A missing proxy password is asked for while connecting. The editor and this
  prompt were checked in the browser and with unit tests, not in an installed
  package.
- A DNS lookup that is cancelled or times out is abandoned, but the system
  resolver call behind it finishes in the background.

### Forwarding

- Listeners default to `127.0.0.1`. Any other address needs a confirmation.
  For `-R` the server decides whether to honour it (`GatewayPorts`).
- Forwards are not restored after a reconnect. Those of a lost connection stay
  listed as ended until dismissed.
- All channels of a session share one connection and its bandwidth.
- UDP and dynamic (`-D`) forwarding are not supported.

### X11

- Linux only, with a local display socket (`DISPLAY=:N`). The checkbox is hidden
  otherwise and is off by default.
- The server receives a made-up cookie; the real one never leaves this machine.
  A server you forward to can still see and control your X11 (and Xwayland)
  windows.

### Import and export

- `Match` blocks are not evaluated and `ProxyCommand`, `LocalCommand` and
  `RemoteCommand` are never run. They are listed in the preview.
- `LocalForward`, `RemoteForward`, `ForwardX11` and other options are listed as
  not imported.
- Exports contain no passwords or passphrases. They contain host names, user
  names, key file paths and snippet commands, so keep them private.
