#!/usr/bin/env python3
"""Run the headless core benchmarks and write raw results as JSON.

Measures local PTY echo and output integrity, and against a temporary loopback
OpenSSH server: echo latency idle and during a transfer, output integrity and
SFTP throughput next to the `sftp` command. It does not measure the webview, so
these are lower bounds for what a user sees.

    python3 scripts/benchmarks/run.py --out results.json
"""

import argparse
import contextlib
import datetime
import getpass
import importlib.util
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import time

REPO = Path(__file__).resolve().parents[2]


def fixture_module():
    """Reuse the OpenSSH server setup of the interoperability fixture."""
    path = REPO / "scripts/run-openssh-fixture.py"
    spec = importlib.util.spec_from_file_location("openssh_fixture", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def build() -> str:
    output = subprocess.check_output(
        ["cargo", "build", "--locked", "--release", "-p", "slopssh-core",
         "--example", "perf", "--message-format", "json"],
        cwd=REPO,
    )
    for line in output.splitlines():
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact" and message.get("executable"):
            if message["target"]["name"] == "perf":
                return message["executable"]
    raise SystemExit("The perf example was not built")


def reference_sftp(root: Path, env: dict, size_mib: int, runs: int) -> dict:
    """Time the OpenSSH `sftp` client on the same server and file size."""
    source = root / "sftp-source"
    remote = root / "cli-remote"
    back = root / "cli-back"

    def timed(commands: str) -> float:
        batch = root / "batch"
        batch.write_text(commands, encoding="utf-8")
        start = time.monotonic()
        subprocess.run(
            ["sftp", "-q", "-b", str(batch), "-P", env["SLOP_BENCH_PORT"],
             "-i", env["SLOP_BENCH_KEY"], "-o", "IdentitiesOnly=yes",
             "-o", f"UserKnownHostsFile={env['SLOP_BENCH_KNOWN_HOSTS']}",
             "-o", "StrictHostKeyChecking=yes", f"{env['SLOP_BENCH_USER']}@127.0.0.1"],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        return time.monotonic() - start

    results = []
    for _ in range(runs):
        # A process includes connection setup, so it is measured on its own.
        setup = timed("pwd\n")
        results.append({
            "bytes": size_mib * 1024 * 1024,
            "setup_seconds": setup,
            "upload_seconds": timed(f'put "{source}" "{remote}"\n'),
            "download_seconds": timed(f'get "{remote}" "{back}"\n'),
        })
    version = subprocess.run(["ssh", "-V"], capture_output=True, text=True).stderr.strip()
    return {"client": version, "runs": results}


def metadata(args: argparse.Namespace) -> dict:
    def output(*command: str) -> str:
        return subprocess.check_output(command, cwd=REPO, text=True).strip()

    return {
        "date": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "commit": output("git", "rev-parse", "HEAD"),
        "modified": bool(output("git", "status", "--porcelain")),
        "os": platform.platform(),
        "cpus": os.cpu_count(),
        "load_average_at_start": os.getloadavg(),
        "rustc": output("rustc", "--version"),
        "profile": "release",
        "parameters": {k: v for k, v in vars(args).items() if k != "out"},
    }


def main() -> None:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--out", type=Path, default=Path("benchmark-results.json"))
    parser.add_argument("--keystrokes", type=int, default=1000)
    parser.add_argument("--output-mib", type=int, default=100)
    parser.add_argument("--sftp-mib", type=int, default=1024)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--local-only", action="store_true", help="skip SSH and SFTP")
    args = parser.parse_args()
    if min(args.keystrokes, args.output_mib, args.sftp_mib, args.runs) < 1:
        parser.error("counts and sizes must be at least 1")

    meta = metadata(args)
    binary = build()
    with contextlib.ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="slopssh-bench-")))
        env = dict(os.environ)
        report = root / "report.json"
        env.update(
            SLOP_BENCH_SCRATCH=str(root),
            SLOP_BENCH_REPORT=str(report),
            SLOP_BENCH_KEYSTROKES=str(args.keystrokes),
            SLOP_BENCH_OUTPUT_MIB=str(args.output_mib),
            SLOP_BENCH_SFTP_MIB=str(args.sftp_mib),
            SLOP_BENCH_RUNS=str(args.runs),
            XDG_CONFIG_HOME=str(root / "config"),
            XDG_DATA_HOME=str(root / "data"),
        )
        env.pop("SLOP_BENCH_PORT", None)
        if not args.local_only:
            fixture = fixture_module()
            user = getpass.getuser()
            key = root / "client"
            fixture.keygen(key)
            sshd = shutil.which("sshd") or "/usr/sbin/sshd"
            port, fingerprint = fixture.start_server(root, "bench", sshd, user, key, stack)
            env.update(
                SLOP_BENCH_PORT=port,
                SLOP_BENCH_USER=user,
                SLOP_BENCH_KEY=str(key),
                SLOP_BENCH_FINGERPRINT=fingerprint,
                SLOP_BENCH_KNOWN_HOSTS=str(root / "known_hosts"),
            )
        subprocess.run([binary], env=env, check=True)
        results = json.loads(report.read_text(encoding="utf-8"))
        if not args.local_only:
            results["ssh"]["sftp_cli"] = reference_sftp(root, env, args.sftp_mib, args.runs)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps({"meta": meta, **results}, indent=2) + "\n", encoding="utf-8")
    print(f"Wrote {args.out}")


if __name__ == "__main__":
    main()
