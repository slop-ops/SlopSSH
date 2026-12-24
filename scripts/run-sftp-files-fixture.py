#!/usr/bin/env python3
"""Run the file transfer interoperability test against a temporary loopback OpenSSH server."""

import contextlib
import getpass
import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def fixture_helpers():
    path = Path(__file__).with_name("run-openssh-fixture.py")
    spec = importlib.util.spec_from_file_location("openssh_fixture", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def main():
    helpers = fixture_helpers()
    sshd = shutil.which("sshd") or "/usr/sbin/sshd"
    with contextlib.ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="slopssh-files-")))
        user = getpass.getuser()
        key = root / "client"
        helpers.keygen(key)
        port, fingerprint = helpers.start_server(root, "files", sshd, user, key, stack)
        files = root / "remote"
        files.mkdir()
        env = dict(os.environ)
        env.update(
            SLOP_FIXTURE_TARGET_PORT=port,
            SLOP_FIXTURE_TARGET_FINGERPRINT=fingerprint,
            SLOP_FIXTURE_USERNAME=user,
            SLOP_FIXTURE_KEY=str(key),
            SLOP_FIXTURE_ROOT=str(root),
            XDG_CONFIG_HOME=str(root / "config"),
            XDG_DATA_HOME=str(root / "data"),
        )
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "slopssh-core",
             "--test", "openssh_files", "--", "--ignored"],
            env=env,
            check=True,
        )


if __name__ == "__main__":
    main()
