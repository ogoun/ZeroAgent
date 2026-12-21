"""Offline release check of the actual bfg binary in one disposable project."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from pack_tree import fingerprint, source_tree


ROOT = Path(__file__).resolve().parents[1]
PACKS = ROOT / "examples" / "skills"


class PackRelease(unittest.TestCase):
    @unittest.skipUnless(os.getenv("BFG_TEST_BIN"), "set BFG_TEST_BIN to a built bfg executable")
    def test_packs_match_sources_and_share_one_trusted_project(self):
        agent = Path(os.environ["BFG_TEST_BIN"]).resolve(strict=True)
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        temporary = tempfile.TemporaryDirectory(dir=target)
        self.addCleanup(temporary.cleanup)
        home, project = (Path(temporary.name) / p for p in ("home", "project"))
        home.mkdir()
        project.mkdir()
        env = {k: v for k, v in os.environ.items()
               if k.upper() in ("PATH", "SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT", "LANG", "LC_ALL")}
        env.update(ZA_HOME=str(home), TEMP=temporary.name, TMP=temporary.name, TMPDIR=temporary.name)

        def invoke(*args, consent=b""):
            return subprocess.run([agent, *args], cwd=project, input=consent, capture_output=True,
                                  env=env, timeout=30, check=True)

        release = invoke("--version").stdout.decode().strip().split()[-1]
        installed = project / ".zero-agent" / "skills"
        names = sorted(f.parent.name for f in PACKS.glob("*/SKILL.md"))
        self.assertTrue(names)
        for name in names:
            folder = installed / name
            expected = source_tree(PACKS / name)
            preview = invoke("skills", "install", name, "--dry-run")
            self.assertFalse(folder.exists())
            result = invoke("skills", "install", name, consent=b"y\n")
            self.assertIn(b"[y/N]", result.stderr)
            actual = {f.relative_to(folder).as_posix(): f.read_bytes()
                      for f in folder.rglob("*") if f.is_file()}
            lock = json.loads(actual.pop("skills.lock"))
            self.assertEqual(set(actual), set(expected), name)
            for relative, content in expected.items():
                self.assertEqual(actual[relative], content, f"{name}/{relative}")
            self.assertEqual(lock["source"], "bundled:zero-agent/" + name)
            self.assertEqual(lock["release"], release)
            self.assertEqual(lock["version"], 1)
            self.assertEqual(lock["tree_sha256"], fingerprint(expected))
            self.assertIn(lock["tree_sha256"].encode(), preview.stderr)
        self.assertEqual(sorted(f.name for f in installed.iterdir()), names)

        def catalog(*, mismatch=False):
            listing = invoke("skills", "list", "--project", ".").stdout.decode()
            self.assertEqual("skills.lock mismatch" in listing, mismatch)
            rows = (line.split() for line in listing.splitlines())
            return sorted(row[0] for row in rows if len(row) > 1 and row[1] == "project")

        self.assertEqual(catalog(), [])
        invoke("trust", "--project", ".")
        self.assertEqual(catalog(), names)
        # Reconfirming trust after a local change must not bless a modified managed pack.
        # Preserve a valid header so the ordinary Markdown parser would still accept this file.
        with (installed / names[0] / "SKILL.md").open("ab") as skill:
            skill.write(b"\nLocal note.\n")
        invoke("trust", "--project", ".")
        self.assertEqual(catalog(mismatch=True), names[1:])


if __name__ == "__main__":
    unittest.main()
