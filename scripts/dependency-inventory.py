#!/usr/bin/env python3
"""List every locked Rust and npm dependency with its version and licence."""

import argparse
import json
from pathlib import Path
import subprocess


def cargo_packages(metadata: dict) -> list[dict]:
    return sorted(
        (
            {
                "name": package["name"],
                "version": package["version"],
                "license": package.get("license"),
                "source": package.get("source"),
            }
            for package in metadata["packages"]
        ),
        key=lambda package: (package["name"], package["version"]),
    )


def npm_packages(lock: dict) -> list[dict]:
    return sorted(
        (
            {
                "name": path.rsplit("node_modules/", 1)[-1],
                "version": package.get("version"),
                "license": package.get("license"),
                "dev": bool(package.get("dev")),
            }
            for path, package in lock["packages"].items()
            if path
        ),
        key=lambda package: (package["name"], package["version"] or ""),
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--cargo-metadata", type=Path, help="saved `cargo metadata` output")
    args = parser.parse_args()
    if args.cargo_metadata:
        metadata = json.loads(args.cargo_metadata.read_text(encoding="utf-8"))
    else:
        metadata = json.loads(
            subprocess.check_output(
                ["cargo", "metadata", "--locked", "--format-version", "1"], cwd=args.root
            )
        )
    lock = json.loads((args.root / "frontend/package-lock.json").read_text(encoding="utf-8"))
    inventory = {"cargo": cargo_packages(metadata), "npm": npm_packages(lock)}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(inventory, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
