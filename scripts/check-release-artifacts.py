"""Reject partial, duplicate, or stale package sets before drafting a release."""

import re
import sys
from pathlib import Path


def main(version: str, root: Path) -> None:
    if re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) is None:
        raise SystemExit(f"Unsupported package version: {version}")

    expected = {
        f"slopssh_{version}_amd64.deb",
        f"SlopSSH_{version}_amd64.AppImage",
        f"SlopSSH_{version}_x64-setup.exe",
        f"SlopSSH_{version}_x64_en-US.msi",
        f"slopssh-{version}-1-x86_64.pkg.tar.zst",
    }
    # The Linux bundle name depends on the bundler. Use the same comparison
    # for all names and reject case-only duplicates.
    expected = {name.casefold() for name in expected}
    files = [path for path in root.rglob("*") if path.is_file()]
    actual = {path.name.casefold() for path in files}
    if expected != actual or len(files) != len(expected) or any(
        path.stat().st_size == 0 for path in files
    ):
        raise SystemExit(
            f"Invalid package set. Missing {sorted(expected - actual)}. "
            f"Unexpected {sorted(actual - expected)}. Files found: {len(files)}."
        )


if __name__ == "__main__":
    main(sys.argv[1], Path(sys.argv[2]))
