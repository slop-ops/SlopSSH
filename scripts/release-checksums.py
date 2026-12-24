#!/usr/bin/env python3
"""Write SHA256SUMS for the release files. Check it with verify-release.py."""

import argparse
import hashlib
from pathlib import Path


def collect(inputs: list[Path]) -> list[Path]:
    files = []
    for path in inputs:
        if path.is_dir():
            files.extend(entry for entry in path.rglob("*") if entry.is_file())
        elif path.is_file():
            files.append(path)
        else:
            raise SystemExit(f"Not found: {path}")
    names = [file.name for file in files]
    duplicates = sorted({name for name in names if names.count(name) > 1})
    if duplicates:
        # Release assets share one flat namespace.
        raise SystemExit(f"Duplicate file names: {duplicates}")
    if not files:
        raise SystemExit("No release files to checksum")
    return sorted(files, key=lambda file: file.name)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", nargs="+", type=Path, help="files or directories")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    lines = []
    for file in collect(args.inputs):
        with file.open("rb") as stream:
            lines.append(f"{hashlib.file_digest(stream, 'sha256').hexdigest()}  {file.name}\n")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text("".join(lines), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
