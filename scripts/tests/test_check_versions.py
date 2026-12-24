import json
from pathlib import Path
import tempfile
import unittest

from common import SCRIPTS, run, write


def fixture(root: Path, version: str = "1.2.3") -> None:
    write(
        root / "Cargo.toml",
        f'[workspace]\nmembers = ["crates/app"]\n[workspace.package]\nversion = "{version}"\n',
    )
    write(root / "crates/app/Cargo.toml", '[package]\nname = "app"\nversion.workspace = true\n')
    write(
        root / "Cargo.lock",
        f'[[package]]\nname = "app"\nversion = "{version}"\n'
        '[[package]]\nname = "other"\nversion = "9.9.9"\nsource = "registry"\n',
    )
    write(root / "crates/slopssh-tauri/tauri.conf.json", json.dumps({"version": version}))
    write(root / "frontend/package.json", json.dumps({"version": version}))
    write(
        root / "frontend/package-lock.json",
        json.dumps({"version": version, "packages": {"": {"version": version}}}),
    )
    write(root / "packaging/arch/PKGBUILD.in", "pkgname=slopssh\npkgver=@VERSION@\n")


class CheckVersions(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        fixture(self.root)

    def check(self, *args):
        return run("check-versions.py", "--root", self.root, *args)

    def test_agreement_with_and_without_a_tag(self):
        self.assertEqual(self.check().returncode, 0)
        self.assertEqual(self.check("v1.2.3").returncode, 0)
        self.assertEqual(self.check("refs/tags/v1.2.3").returncode, 0)

    def test_wrong_tag(self):
        for tag in ("v1.2.4", "1.2.3", "v1.2.3-beta.1"):
            result = self.check(tag)
            self.assertNotEqual(result.returncode, 0, tag)
            self.assertIn("tag is", result.stderr)

    def test_each_file_is_compared(self):
        cases = {
            "tauri.conf.json": ("crates/slopssh-tauri/tauri.conf.json", "1.2.3"),
            "package.json": ("frontend/package.json", "1.2.3"),
            "package-lock.json": ("frontend/package-lock.json", "1.2.3"),
            "Cargo.lock app": ("Cargo.lock", "1.2.3"),
            "PKGBUILD.in pkgver": ("packaging/arch/PKGBUILD.in", "@VERSION@"),
            "crates/app/Cargo.toml": ("crates/app/Cargo.toml", None),
        }
        for place, (path, current) in cases.items():
            with self.subTest(place):
                fixture(self.root)
                file = self.root / path
                text = file.read_text()
                if current is None:
                    text = text.replace("version.workspace = true", 'version = "0.0.1"')
                else:
                    text = text.replace(current, "0.0.1", 1)
                file.write_text(text)
                result = self.check()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(place, result.stderr)

    def test_the_repository_agrees(self):
        result = run("check-versions.py", "--root", SCRIPTS.parent)
        self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
