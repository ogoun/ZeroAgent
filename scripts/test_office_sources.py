"""Changes to the shipped skill and its separately installed libraries require review."""
import json
from pathlib import Path
import shutil
import tempfile
import unittest

import check_office_sources as sources


class OfficeSources(unittest.TestCase):
    def setUp(self):
        tmp = sources.ROOT / ".tmp"
        tmp.mkdir(exist_ok=True)
        directory = tempfile.TemporaryDirectory(dir=tmp)
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.pack = self.root / sources.PACK
        shutil.copytree(sources.ROOT / sources.PACK, self.pack)
        shutil.copyfile(sources.ROOT / "LICENSE", self.root / "LICENSE")
        self.review = json.loads(sources.REVIEW.read_text(encoding="utf-8"))

    def test_current_pack_and_checkout_line_endings(self):
        sources.verify(self.root, self.review)
        script = self.pack / "scripts/ocr.ps1"
        script.write_bytes(script.read_bytes().replace(b"\r\n", b"\n").replace(b"\n", b"\r\n"))
        sources.verify(self.root, self.review)

    def test_changed_added_or_missing_requires_review(self):
        for relative in ("LICENSE", str(sources.PACK / "scripts/office.py"),
                         str(sources.PACK / ".hidden")):
            with self.subTest(relative=relative):
                file = self.root / relative
                original = file.read_bytes() if file.exists() else None
                file.write_bytes(b"unreviewed\n")
                with self.assertRaises(ValueError):
                    sources.verify(self.root, self.review)
                file.unlink()
                if original:
                    with self.assertRaises(ValueError):
                        sources.verify(self.root, self.review)
                    file.write_bytes(original)

    def test_no_links_even_to_matching_data(self):
        file = self.pack / "SKILL.md"
        target = self.root / "same"
        file.rename(target)
        try:
            file.symlink_to(target)
        except OSError:
            self.skipTest("symlinks unavailable")
        with self.assertRaisesRegex(ValueError, "link"):
            sources.verify(self.root, self.review)

    def test_dependency_changes_even_with_refreshed_file_digest(self):
        file = self.pack / "requirements.txt"
        original = file.read_text(encoding="utf-8")
        for changed in ("defusedxml==0.7.2", "defusedxml>=0.7.1", "unknown==0.7.1",
                        "--find-links=other\ndefusedxml==0.7.1"):
            with self.subTest(changed=changed):
                file.write_text(original.replace("defusedxml==0.7.1", changed), encoding="utf-8")
                self.review["files"]["requirements.txt"] = sources.digest(file)
                with self.assertRaises(ValueError):
                    sources.verify(self.root, self.review)

    def test_missing_or_changed_license(self):
        entry = self.review["dependencies"]["defusedxml"]
        dist = self.root / "defusedxml-0.7.1.dist-info"
        dist.mkdir()
        metadata = dist / "METADATA"
        raw = "Name: defusedxml\nVersion: 0.7.1\nLicense: PSFL\n"
        metadata.write_text(raw, encoding="utf-8")
        license_file = dist / "LICENSE"
        license_file.write_bytes(b"sample")
        entry["notices"] = {"LICENSE": sources.digest(license_file)}
        sources.check_installation(self.root, {"defusedxml": entry})
        for altered in (raw.replace("PSFL", "Other"), raw.replace("0.7.1", "1.0"),
                        raw + "License-File: ../elsewhere\n"):
            metadata.write_text(altered, encoding="utf-8")
            with self.assertRaises(ValueError):
                sources.check_installation(self.root, {"defusedxml": entry})
        metadata.write_text(raw, encoding="utf-8")
        license_file.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            sources.check_installation(self.root, {"defusedxml": entry})
        license_file.unlink()
        with self.assertRaises(ValueError):
            sources.check_installation(self.root, {"defusedxml": entry})


if __name__ == "__main__":
    unittest.main()
