# Working on SlopSSH

Follow the [setup instructions](docs/setup.md) and pick a reproducible scenario from [PLAN.md](PLAN.md). Record the commit, OS, install method, shell or SSH server, keyboard layout, display scale and expected versus observed behavior. Keep credentials, private hosts, command output and identifying paths out of public reports. Report sensitive issues privately as described in [SECURITY.md](SECURITY.md).

## Where changes belong

- `crates/slopssh-core/src` owns SSH, PTYs, persistence and transfers. Keep it independent of Tauri. Use typed errors and explicit cancellation. Avoid panics and holding shared locks across I/O.
- `crates/slopssh-tauri/src` owns application state, commands, menus and events. Check argument names, serialization, authorization, error mapping and resource cleanup on both sides of IPC.
- `frontend/src` owns views, interaction and presentation. Use Svelte 5 runes, PascalCase components and camelCase functions. Update translated strings and test keyboard access.
- `scripts` contains remote helpers. Treat remote output and paths as data. Document required utilities, supported systems and how an operation stops.

## Checks from the root

```sh
cargo fmt --all -- --check
cargo test --locked -p slopssh-core
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
npm --prefix frontend test
npm --prefix frontend run check
npm --prefix frontend run build
```

Core tests can run without the desktop dependencies. If pkg-config cannot find javascriptcoregtk-4.1, check the WebKitGTK 4.1 development installation. For browser tests see the [frontend guide](frontend/README.md). The plugin examples have separate workspaces.

## Evidence for review

1. Reproduce the original failure with a small test or a recorded native scenario. Include a cancellation or error path.
2. Keep refactoring separate from behavioral changes where possible. Explain any on-disk format changes and how an older profile recovers.
3. Attach commands and outcomes, including skipped checks. For UI changes include before and after frames, visible focus, light and dark themes and a narrow window. For terminal changes verify actual input at the receiving shell.
4. For performance claims include hardware, build profile, webview, input fixture, sample count and raw timings. Compare equivalent workloads.
5. Update help, relevant guides and the Unreleased section of the changelog. Leave release tags to maintainers following the release gates in PLAN.md.

The optional OpenSSH integration fixture starts two loopback-only servers with throwaway keys and an isolated known_hosts file. On Linux with `sshd`, `ssh-keygen`, and Python 3 installed, run `python3 scripts/run-openssh-fixture.py`. The test verifies both fingerprints, SFTP through the jump host, reconnect, and changed-key rejection. The fixture removes keys and server logs when it exits.

To exercise the real credential store on a desktop, run the opt-in fixture with
`cargo test --locked -p slopssh-core --test native_keyring -- --ignored`.
It saves, reads, and deletes a unique test entry. For installed Windows launch
checks use the [Explorer and installer runbook](docs/windows-launch-verification.md).
