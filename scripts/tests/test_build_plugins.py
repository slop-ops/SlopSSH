"""build-plugins.sh against a stand-in cargo, so no toolchain is needed."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from common import SCRIPTS, write

FAKE_CARGO = """#!/usr/bin/env bash
set -e
if [[ $1 == build ]]; then
    while (($#)); do [[ $1 == --manifest-path ]] && manifest=$2; shift; done
    name=$(basename "$(dirname "$manifest")")
    [[ $name != broken ]] || exit 101
    out="$CARGO_TARGET_DIR/wasm32-unknown-unknown/release"
    mkdir -p "$out"
    [[ $name == empty ]] || echo module > "$out/$name.wasm"
    echo leftover > "$out/lib$name.so"
else
    # The validator: refuse one plugin.
    [[ ${@: -1} != */invalid ]]
fi
"""


@unittest.skipIf(os.name == "nt" or not shutil.which("bash"), "needs a Unix shell")
class BuildPlugins(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        write(self.root / "bin/cargo", FAKE_CARGO).chmod(0o755)
        for name in ("good", "broken", "invalid", "empty"):
            write(self.root / "sources" / name / "plugin.toml", f'id = "{name}"\n')
            write(self.root / "sources" / name / "Cargo.toml", "")

    def build(self, *args, **extra):
        env = dict(os.environ)
        env.pop("SLOPSSH_PLUGIN_DIR", None)
        env.update(
            PATH=f"{self.root / 'bin'}{os.pathsep}{env['PATH']}",
            SLOPSSH_PLUGIN_SOURCES=str(self.root / "sources"),
            XDG_CONFIG_HOME=str(self.root / "config"),
            **extra,
        )
        return subprocess.run(
            ["bash", str(SCRIPTS / "build-plugins.sh"), *args],
            env=env,
            capture_output=True,
            text=True,
        )

    def installed(self, directory):
        root = self.root / directory
        return sorted(str(p.relative_to(root)) for p in root.rglob("*") if p.is_file())

    def test_installs_only_manifest_and_module_into_the_chosen_directory(self):
        result = self.build("--out", str(self.root / "out dir"), "good")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.installed("out dir"), ["good/plugin.toml", "good/plugin.wasm"])
        self.assertFalse((self.root / "config").exists())

        result = self.build("good", SLOPSSH_PLUGIN_DIR=str(self.root / "from-env"))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.installed("from-env"), ["good/plugin.toml", "good/plugin.wasm"])

        result = self.build("good")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.root / "config/slopssh/plugins/good/plugin.wasm").is_file())

    def test_any_bad_plugin_installs_nothing_and_fails(self):
        for name in ("broken", "invalid", "empty", "missing", "../good"):
            with self.subTest(name):
                result = self.build("--out", str(self.root / "out"), "good", name)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse((self.root / "out").exists())


if __name__ == "__main__":
    unittest.main()
