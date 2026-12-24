#!/usr/bin/env python3
"""Fail unless every place that records the app version agrees, tag included."""

import argparse
import json
from pathlib import Path
import re
import tomllib


def read_versions(root: Path) -> dict[str, str | None]:
    def toml(path: str) -> dict:
        return tomllib.loads((root / path).read_text(encoding="utf-8"))

    def data(path: str) -> dict:
        return json.loads((root / path).read_text(encoding="utf-8"))

    workspace = toml("Cargo.toml")
    versions = {"Cargo.toml": workspace["workspace"]["package"]["version"]}

    members = {}
    for member in workspace["workspace"]["members"]:
        package = toml(f"{member}/Cargo.toml")["package"]
        members[package["name"]] = package
        if package["version"] != {"workspace": True}:
            versions[f"{member}/Cargo.toml"] = package["version"]
    locked = {
        package["name"]: package["version"]
        for package in toml("Cargo.lock")["package"]
        if "source" not in package
    }
    for name in members:
        versions[f"Cargo.lock {name}"] = locked.get(name)

    versions["tauri.conf.json"] = data("crates/slopssh-tauri/tauri.conf.json").get("version")
    versions["package.json"] = data("frontend/package.json").get("version")
    lock = data("frontend/package-lock.json")
    versions["package-lock.json"] = lock.get("version")
    versions["package-lock.json root package"] = lock.get("packages", {}).get("", {}).get("version")

    recipe = (root / "packaging/arch/PKGBUILD.in").read_text(encoding="utf-8")
    pkgver = re.search(r"^pkgver=(.*)$", recipe, re.MULTILINE)
    # The template is filled from the source archive; a literal value must match.
    if pkgver is None or pkgver[1] != "@VERSION@":
        versions["PKGBUILD.in pkgver"] = pkgver[1] if pkgver else None
    return versions


def problems(root: Path, tag: str | None) -> list[str]:
    versions = read_versions(root)
    expected = versions["Cargo.toml"]
    found = [
        f"{place} is {version or 'missing'}, expected {expected}"
        for place, version in versions.items()
        if version != expected
    ]
    if tag is not None and tag.removeprefix("refs/tags/") != f"v{expected}":
        found.append(f"tag is {tag}, expected v{expected}")
    return found


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", nargs="?", help="release tag such as v1.2.3")
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    found = problems(args.root, args.tag)
    if found:
        raise SystemExit("Version mismatch:\n  " + "\n  ".join(found))
    print(f"All versions are {read_versions(args.root)['Cargo.toml']}")


if __name__ == "__main__":
    main()
