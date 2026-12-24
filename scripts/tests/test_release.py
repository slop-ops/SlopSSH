import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from common import run, write

PACKAGES = [
    "slopssh_1.2.3_amd64.deb",
    "SlopSSH_1.2.3_amd64.AppImage",
    "SlopSSH_1.2.3_x64-setup.exe",
    "SlopSSH_1.2.3_x64_en-US.msi",
    "slopssh-1.2.3-1-x86_64.pkg.tar.zst",
]


class Release(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.assets = self.root / "assets"
        for name in PACKAGES:
            write(self.assets / name, f"content of {name}")

    def checksum(self):
        result = run(
            "release-checksums.py", "--output", self.assets / "SHA256SUMS", *self.assets.glob("*[!S]")
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def verify(self, *args):
        return run("verify-release.py", self.assets, "--version", "1.2.3", *args)

    def assertRejected(self, result, reason):
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(reason, result.stderr)

    def test_exact_artifact_set(self):
        def check():
            return run("check-release-artifacts.py", "1.2.3", self.assets)

        self.assertEqual(check().returncode, 0)
        deb = self.assets / PACKAGES[0]
        stale = write(self.assets / "slopssh_1.2.2_amd64.deb", "old")
        self.assertRejected(check(), "Unexpected")
        stale.unlink()
        duplicate = write(self.assets / "again" / PACKAGES[0], "twice")
        self.assertRejected(check(), "Invalid package set")
        duplicate.unlink()
        deb.write_text("")
        self.assertRejected(check(), "Invalid package set")
        deb.unlink()
        self.assertRejected(check(), "Missing")

    def test_checksums_round_trip(self):
        self.checksum()
        result = self.verify()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("NOT checked", result.stdout)

    def test_tampering_missing_and_extra_files_are_rejected(self):
        self.checksum()
        deb = self.assets / PACKAGES[0]
        original = deb.read_text()
        deb.write_text("tampered")
        self.assertRejected(self.verify(), "Checksum mismatch")
        deb.write_text(original)
        extra = write(self.assets / "extra.bin", "x")
        self.assertRejected(self.verify(), "Unlisted")
        extra.unlink()
        deb.unlink()
        self.assertRejected(self.verify(), "Missing")

    def test_an_incomplete_or_mixed_set_is_rejected_even_when_checksums_match(self):
        msi = self.assets / PACKAGES[3]
        msi.rename(self.assets / "SlopSSH_1.2.2_x64_en-US.msi")
        self.checksum()
        self.assertRejected(self.verify(), "same version")
        (self.assets / "SlopSSH_1.2.2_x64_en-US.msi").unlink()
        self.checksum()
        self.assertRejected(self.verify(), "Expected one MSI")

    def test_duplicate_names_cannot_be_checksummed(self):
        write(self.assets / "nested" / PACKAGES[0], "twice")
        result = run("release-checksums.py", "--output", self.root / "sums", self.assets)
        self.assertRejected(result, "Duplicate")

    def test_path_in_checksum_file_is_rejected(self):
        self.checksum()
        with (self.assets / "SHA256SUMS").open("a") as sums:
            sums.write(f"{'0' * 64}  ../outside\n")
        self.assertRejected(self.verify(), "Malformed")

    @unittest.skipUnless(shutil.which("gpg") and shutil.which("gpgconf"), "gpg is not installed")
    def test_signature_is_required_and_checked(self):
        self.checksum()
        public = self.root / "release-key.asc"
        home = self.root / "gnupg"
        home.mkdir(mode=0o700)
        gpg = ["gpg", "--homedir", str(home), "--batch", "--quiet", "--pinentry-mode", "loopback"]
        self.addCleanup(
            subprocess.run, ["gpgconf", "--homedir", str(home), "--kill", "all"], check=False
        )
        # A disposable key that exists only for this test.
        subprocess.run(
            [*gpg, "--passphrase", "", "--quick-generate-key", "Test <test@invalid>", "ed25519",
             "sign", "never"],
            check=True,
            capture_output=True,
        )
        public.write_bytes(subprocess.check_output([*gpg, "--armor", "--export"]))

        self.assertRejected(self.verify("--public-key", public), "Unsigned release")
        sums = self.assets / "SHA256SUMS"
        subprocess.run(
            [*gpg, "--armor", "--detach-sign", "--output", str(self.assets / "SHA256SUMS.asc"),
             str(sums)],
            check=True,
        )
        result = self.verify("--public-key", public)
        self.assertEqual(result.returncode, 0, result.stderr)
        sums.write_text(sums.read_text() + "\n")
        self.assertRejected(self.verify("--public-key", public), "Signature check failed")

    def test_dependency_inventory(self):
        metadata = write(
            self.root / "metadata.json",
            json.dumps({"packages": [{"name": "serde", "version": "1.0.0", "license": "MIT"}]}),
        )
        write(
            self.root / "frontend/package-lock.json",
            json.dumps(
                {"packages": {"": {}, "node_modules/a/node_modules/@b/c": {"version": "2.0.0"}}}
            ),
        )
        output = self.root / "inventory.json"
        result = run(
            "dependency-inventory.py", "--root", self.root, "--cargo-metadata", metadata,
            "--output", output,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        inventory = json.loads(output.read_text())
        self.assertEqual(inventory["cargo"][0]["license"], "MIT")
        self.assertEqual(inventory["npm"][0]["name"], "@b/c")


if __name__ == "__main__":
    unittest.main()
