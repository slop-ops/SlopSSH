#!/usr/bin/env python3
"""Run the core interoperability test against two temporary loopback OpenSSH servers."""

import contextlib
import getpass
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time


def keygen(path):
    subprocess.run(
        ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(path)],
        check=True,
    )


def start_server(root, name, sshd, user, client_key, stack, extra=""):
    key = root / name
    keygen(key)
    fingerprint = subprocess.check_output(
        ["ssh-keygen", "-lf", f"{key}.pub"], text=True
    ).split()[1]
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]

    config = root / f"{name}.conf"
    # OpenSSH keeps the first value of a keyword, so overrides go first.
    config.write_text(
        extra +
        f'Port {port}\nListenAddress 127.0.0.1\nHostKey "{key}"\n'
        f'AuthorizedKeysFile "{client_key}.pub"\nPidFile "{root / name}.pid"\n'
        f"AllowUsers {user}\nStrictModes no\nPasswordAuthentication no\n"
        "KbdInteractiveAuthentication no\nAllowTcpForwarding local\nMaxSessions 3\n"
        + ("UsePAM yes\n" if os.environ.get("GITHUB_ACTIONS") == "true" else "")
        + "PrintMotd no\nSubsystem sftp internal-sftp\n",
        encoding="utf-8",
    )
    subprocess.run([sshd, "-t", "-f", str(config)], check=True)
    log = stack.enter_context((root / f"{name}.log").open("w+"))
    server = subprocess.Popen([sshd, "-D", "-e", "-f", str(config)], stdout=log, stderr=log)
    stack.callback(stop_server, server)
    for _ in range(50):
        if server.poll() is not None:
            break
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                return str(port), fingerprint
        except ConnectionRefusedError:
            time.sleep(0.1)
    log.seek(0)
    raise RuntimeError(f"OpenSSH fixture {name} did not start: {log.read().strip()}")


def stop_server(server):
    if server.poll() is not None:
        return
    server.terminate()
    try:
        server.wait(timeout=3)
    except subprocess.TimeoutExpired:
        server.kill()
        server.wait()


def main():
    sshd = shutil.which("sshd") or "/usr/sbin/sshd"
    with contextlib.ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="slopssh-fixture-")))
        user = getpass.getuser()
        key = root / "client"
        keygen(key)
        jump_port, jump_fingerprint = start_server(root, "jump", sshd, user, key, stack)
        target_port, target_fingerprint = start_server(root, "target", sshd, user, key, stack)
        env = dict(os.environ)
        env.update(
            SLOP_FIXTURE_JUMP_PORT=jump_port,
            SLOP_FIXTURE_TARGET_PORT=target_port,
            SLOP_FIXTURE_TARGET_LOG=str(root / "target.log"),
            SLOP_FIXTURE_JUMP_FINGERPRINT=jump_fingerprint,
            SLOP_FIXTURE_TARGET_FINGERPRINT=target_fingerprint,
            SLOP_FIXTURE_USERNAME=user,
            SLOP_FIXTURE_KEY=str(key),
            SLOP_FIXTURE_KNOWN_HOSTS=str(root / "known_hosts"),
            SLOP_FIXTURE_UPLOAD=str(root / "roundtrip"),
            XDG_CONFIG_HOME=str(root / "config"),
            XDG_DATA_HOME=str(root / "data"),
        )
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "slopssh-core",
             # One test at a time, so that logins in the server log can be counted.
             "--test", "openssh_fixture", "--", "--ignored", "--test-threads=1"],
            env=env,
            check=True,
        )


if __name__ == "__main__":
    main()
