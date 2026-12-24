#!/usr/bin/env python3
"""Run the route, authentication and forwarding tests against temporary loopback
OpenSSH servers: two jump hosts, a target and a server requiring two keys.

X11 forwarding is also tested when this process has a local X display. That only
opens a client connection to it; no window is created.
"""

import contextlib
import getpass
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile

PASSPHRASE = "fixture phrase"


def main():
    fixture = runpy.run_path(str(Path(__file__).with_name("run-openssh-fixture.py")))
    sshd = shutil.which("sshd") or "/usr/sbin/sshd"
    with contextlib.ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="slopssh-routes-")))
        user = getpass.getuser()
        key = root / "client"
        fixture["keygen"](key)
        encrypted = root / "encrypted"
        subprocess.run(
            ["ssh-keygen", "-q", "-t", "ed25519", "-N", PASSPHRASE, "-f", str(encrypted)],
            check=True,
        )
        authorized = root / "authorized"
        Path(f"{authorized}.pub").write_text(
            Path(f"{key}.pub").read_text() + Path(f"{encrypted}.pub").read_text()
        )

        # Stands in for xauth on the server and records the cookie sshd is given.
        xauth_log = root / "xauth.log"
        xauth = root / "xauth"
        xauth.write_text(f"#!/bin/sh\ncat >> '{xauth_log}'\n")
        xauth.chmod(0o700)

        def server(name, extra=""):
            return fixture["start_server"](root, name, sshd, user, authorized, stack, extra)

        first, _ = server("first")
        second, _ = server("second")
        target, _ = server(
            "target",
            "AllowTcpForwarding yes\n"
            f'X11Forwarding yes\nX11UseLocalhost yes\nXAuthLocation "{xauth}"\n',
        )
        two_factor, _ = server("twofactor", 'AuthenticationMethods "publickey,publickey"\n')

        env = dict(os.environ)
        env.update(
            SLOP_ROUTES_FIRST_PORT=first,
            SLOP_ROUTES_SECOND_PORT=second,
            SLOP_ROUTES_TARGET_PORT=target,
            SLOP_ROUTES_TWO_FACTOR_PORT=two_factor,
            SLOP_ROUTES_USERNAME=user,
            SLOP_ROUTES_KEY=str(key),
            SLOP_ROUTES_ENCRYPTED_KEY=str(encrypted),
            SLOP_ROUTES_PASSPHRASE=PASSPHRASE,
            SLOP_ROUTES_ROOT=str(root),
            SLOP_ROUTES_XAUTH_LOG=str(xauth_log),
            XDG_CONFIG_HOME=str(root / "config"),
            XDG_DATA_HOME=str(root / "data"),
        )
        local_display = re.fullmatch(r"(?:unix)?:(\d+)(?:\.\d+)?", env.get("DISPLAY", ""))
        if local_display and Path(f"/tmp/.X11-unix/X{local_display[1]}").exists():
            env["SLOP_ROUTES_X11"] = "1"
        else:
            print("No local X display: the X11 test will be skipped.", flush=True)
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "slopssh-core",
             "--test", "routes_fixture", "--", "--ignored", "--nocapture"],
            env=env,
            check=True,
        )


if __name__ == "__main__":
    main()
