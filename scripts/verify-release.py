#!/usr/bin/env python3
"""Verify a downloaded release: checksums, the package set and the signature.

Needs only Python and, for the signature, gpg. It shares no code with the
scripts that produce a release.

    verify-release.py DIR --version 1.2.3 --public-key release-key.asc
"""

import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import tempfile

SUMS = "SHA256SUMS"
SIGNATURE = "SHA256SUMS.asc"
# One package of each kind, with the version in its name.
PACKAGES = {
    "DEB": r"slopssh_(?P<version>[0-9.]+)_amd64\.deb",
    "AppImage": r"slopssh_(?P<version>[0-9.]+)_amd64\.appimage",
    "Arch": r"slopssh-(?P<version>[0-9.]+)-1-x86_64\.pkg\.tar\.zst",
    "NSIS": r"slopssh_(?P<version>[0-9.]+)_x64-setup\.exe",
    "MSI": r"slopssh_(?P<version>[0-9.]+)_x64_en-us\.msi",
}


def read_sums(path: Path) -> dict[str, str]:
    entries = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64}) [ *]([^/\\]+)", line)
        if match is None or match[2] in entries or match[2] in (".", ".."):
            raise SystemExit(f"Malformed or repeated line in {SUMS}: {line!r}")
        entries[match[2]] = match[1]
    return entries


def check_signature(directory: Path, public_key: Path) -> None:
    signature = directory / SIGNATURE
    if not signature.is_file():
        raise SystemExit(f"Unsigned release: {SIGNATURE} is missing")
    # A fresh keyring, so only the given key can vouch for the release.
    with tempfile.TemporaryDirectory() as home:
        gpg = ["gpg", "--homedir", home, "--batch", "--quiet", "--no-autostart"]
        imported = subprocess.run([*gpg, "--import", str(public_key)], capture_output=True)
        if imported.returncode != 0:
            raise SystemExit("Could not import the public key")
        verified = subprocess.run(
            [*gpg, "--verify", str(signature), str(directory / SUMS)], capture_output=True
        )
        if verified.returncode != 0:
            raise SystemExit(f"Signature check failed for {SUMS}")


def verify(directory: Path, version: str | None, public_key: Path | None) -> None:
    if not (directory / SUMS).is_file():
        raise SystemExit(f"{SUMS} is missing")
    if public_key is not None:
        check_signature(directory, public_key)
    entries = read_sums(directory / SUMS)

    present = {path.name for path in directory.iterdir()} - {SUMS, SIGNATURE}
    if present != set(entries):
        raise SystemExit(
            f"Files differ from {SUMS}. Missing {sorted(set(entries) - present)}. "
            f"Unlisted {sorted(present - set(entries))}."
        )
    for name, expected in entries.items():
        with (directory / name).open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != expected:
                raise SystemExit(f"Checksum mismatch: {name}")

    versions = set() if version is None else {version}
    for kind, pattern in PACKAGES.items():
        matches = [m for name in entries if (m := re.fullmatch(pattern, name, re.IGNORECASE))]
        if len(matches) != 1:
            raise SystemExit(f"Expected one {kind} package, found {len(matches)}")
        versions.add(matches[0]["version"])
    if len(versions) != 1:
        raise SystemExit(f"Packages are not all the same version: {sorted(versions)}")


def main() -> None:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("directory", type=Path)
    parser.add_argument("--version")
    parser.add_argument("--public-key", type=Path, help="require a signature from this key")
    args = parser.parse_args()
    verify(args.directory, args.version, args.public_key)
    if args.public_key is None:
        print("Checksums and package set match. The signature was NOT checked.")
    else:
        print("Signature, checksums and package set match.")


if __name__ == "__main__":
    main()
