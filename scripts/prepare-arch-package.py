#!/usr/bin/env python3
"""Render the PKGBUILD from the exact source archive that makepkg will use."""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import tarfile
import tomllib


def archive_version(source: Path) -> str:
    with tarfile.open(source, "r:gz") as archive:
        manifests = [
            member for member in archive.getmembers()
            if member.isfile()
            and len(PurePosixPath(member.name).parts) == 2
            and PurePosixPath(member.name).name == "Cargo.toml"
        ]
        if len(manifests) != 1:
            raise ValueError("Expected one workspace manifest at the archive root")
        manifest = manifests[0]
        root = PurePosixPath(manifest.name).parent
        with archive.extractfile(manifest) as file:
            version = tomllib.load(file)["workspace"]["package"]["version"]
        if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) or root.name != f"SlopSSH-{version}":
            raise ValueError("Expected a SlopSSH-<major.minor.patch> source directory")
        for relative in ("packaging/arch/slopssh.desktop", "Cargo.lock", "frontend/package-lock.json"):
            if not archive.getmember(str(root / relative)).isfile():
                raise ValueError(f"{relative} must be a regular file in the release archive")
        for relative in ("frontend/package.json", "crates/slopssh-tauri/tauri.conf.json"):
            with archive.extractfile(str(root / relative)) as file:
                if json.load(file)["version"] != version:
                    raise ValueError(f"{relative} does not match Cargo version {version}")
    return version


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source_archive", type=Path)
    parser.add_argument("destination", type=Path, help="directory for the generated PKGBUILD")
    args = parser.parse_args()
    version = archive_version(args.source_archive)
    with args.source_archive.open("rb") as source:
        checksum = hashlib.file_digest(source, "sha256").hexdigest()
    template = Path(__file__).resolve().parents[1] / "packaging/arch/PKGBUILD.in"
    recipe = template.read_text().replace("@VERSION@", version).replace("@SOURCE_SHA256@", checksum)
    args.destination.mkdir(parents=True, exist_ok=True)
    (args.destination / "PKGBUILD").write_text(recipe)
    print(f"Prepared slopssh {version} from SHA-256 {checksum}")


if __name__ == "__main__":
    main()
