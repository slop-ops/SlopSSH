#!/usr/bin/env python3
"""Run the remote tools tests against temporary loopback OpenSSH servers.

One server allows commands, the other only SFTP. Needs about 10 MiB of real
disk space; the 1 GiB log fixture is sparse.
"""

import contextlib
import getpass
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile


def main():
    fixture = runpy.run_path(str(Path(__file__).with_name("run-openssh-fixture.py")))
    sshd = shutil.which("sshd") or "/usr/sbin/sshd"
    with contextlib.ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="slopssh-tools-")))
        user = getpass.getuser()
        key = root / "client"
        fixture["keygen"](key)
        shell_port, shell_fingerprint = fixture["start_server"](
            root, "shell", sshd, user, key, stack
        )
        sftp_port, sftp_fingerprint = fixture["start_server"](
            root, "sftponly", sshd, user, key, stack, "ForceCommand internal-sftp\n"
        )
        work = root / "work"
        work.mkdir()
        env = dict(os.environ)
        env.update(
            SLOP_TOOLS_PORT=shell_port,
            SLOP_TOOLS_FINGERPRINT=shell_fingerprint,
            SLOP_TOOLS_SFTP_PORT=sftp_port,
            SLOP_TOOLS_SFTP_FINGERPRINT=sftp_fingerprint,
            SLOP_TOOLS_USERNAME=user,
            SLOP_TOOLS_KEY=str(key),
            SLOP_TOOLS_WORK=str(work),
            XDG_CONFIG_HOME=str(root / "config"),
            XDG_DATA_HOME=str(root / "data"),
        )
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "slopssh-core",
             "--test", "tools_fixture", "--", "--ignored"],
            env=env,
            check=True,
        )


if __name__ == "__main__":
    main()
