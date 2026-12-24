"""Helpers for the script tests. Run them all from the repository root with
`python3 -m unittest discover -s scripts/tests`."""

from pathlib import Path
import subprocess
import sys

SCRIPTS = Path(__file__).resolve().parents[1]


def run(script: str, *args: object) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, str(SCRIPTS / script), *map(str, args)],
        capture_output=True,
        text=True,
    )


def write(path: Path, content: str) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")
    return path
