# Headless core benchmarks

Covers the parts of the budget in `PLAN.md` that run without a webview. Needs
Linux, `sshd`, `ssh-keygen`, `sftp`, Python 3.11 and the Rust toolchain. It uses
a temporary loopback server with throwaway keys and its own known_hosts file.

```sh
python3 scripts/benchmarks/run.py --out /tmp/results.json
# quick check of the harness itself
python3 scripts/benchmarks/run.py --keystrokes 50 --output-mib 4 --sftp-mib 8 --runs 1
```

| Result | Budget |
|---|---|
| `local.echo.p95_ms` | at most 35 ms |
| `ssh.echo_idle.p95_ms` | at most 50 ms |
| `ssh.echo_during_transfer.p95_ms` | at most 80 ms |
| `local.output`, `ssh.output` | all bytes received, `sha256_matches` true |
| `ssh.sftp` against `ssh.sftp_cli` | median at least 80% of the reference |

For the reference, subtract `setup_seconds` from each `sftp` time, since each run
is a new process. Echo latency here ends when core delivers the bytes, so it
excludes IPC and rendering. Run on an idle machine and keep the raw JSON with the
build it came from. `ssh_adapter.rs` in `crates/slopssh-core/examples/perf` is
the only file that depends on the SSH API.
