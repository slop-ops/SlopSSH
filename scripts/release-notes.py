#!/usr/bin/env python3
"""Print the CHANGELOG section of one version."""

from pathlib import Path
import re
import sys


def section(changelog: str, version: str) -> str:
    found = re.search(
        rf"^## \[{re.escape(version)}\].*?\n(.*?)(?=^## \[|\Z)", changelog, re.MULTILINE | re.DOTALL
    )
    if found is None or not found[1].strip():
        raise SystemExit(f"CHANGELOG.md has no section for {version}")
    return found[1].strip()


if __name__ == "__main__":
    text = (Path(__file__).resolve().parents[1] / "CHANGELOG.md").read_text(encoding="utf-8")
    print(section(text, sys.argv[1]))
