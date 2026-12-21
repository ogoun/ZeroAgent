from copy import deepcopy
import hashlib
from pathlib import Path
import tempfile
import unittest

import arena_bundle as bundle
from arena_tape import digest, encode


class Bundle(unittest.TestCase):
    def setUp(self):
        cfg = dict(suite="windows-read-v2", k=1, strata=dict.fromkeys(bundle.suite.CASES, "read"))
        self.key = digest(cfg)
        self.folder = self.key[:12]+"-test_abc"
        self.proof = dict(config=cfg, key=self.key, controls={}, summary={}, pairs="pairs")
        self.files = dict.fromkeys(bundle.inventory(self.folder, self.proof))
        self.files.update({"proof.json": self.proof, "config.json": cfg,
                           "report.json": {k: v for k, v in self.proof.items() if k != "config"}})
        self.files["report.json"]["folder"] = self.folder
        self.data = dict(schema=bundle.FORMAT, folder=self.folder, files=self.files)

    def decode(self, data):
        payload = encode(data)
        return bundle.decode(payload, hashlib.sha256(payload).hexdigest())

    def test_inventory(self):
        folder, files, names = self.decode(self.data)
        self.assertEqual(self.folder, folder)
        self.assertEqual(set(names), set(files))
        self.assertEqual(len(names), 4+5*len(bundle.suite.CASES))

    def test_paths_never_supplied_by_archive(self):
        for name in ("../outside", "probe:other", "/absolute", "0000-base/tool.exe", "C:/file"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.decode(dict(self.data, files={**self.files, name: "extra"}))
            with self.assertRaises(ValueError):
                self.decode(dict(self.data, folder=name))

    def test_wrong_digest_broken_proof_missing_or_duplicate_entry(self):
        with self.assertRaises(ValueError):
            bundle.decode(encode(self.data), "f"*64)
        changed = deepcopy(self.data)
        changed["files"]["proof.json"]["config"]["k"] = 0
        with self.assertRaises(ValueError):
            self.decode(changed)
        del self.files["0000-base/tape.json"]
        with self.assertRaises(ValueError):
            self.decode(self.data)
        repeated = b'{"a":1,"a":2}'
        with self.assertRaises(ValueError):
            bundle.decode(repeated, hashlib.sha256(repeated).hexdigest())

    def test_restoration_is_temporary_and_checks_embedded_proof(self):
        base = bundle.arena.ROOT
        base.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=base) as tmp:
            path = Path(tmp)/"trial.json"
            bundle.arena.write(path, self.data)
            with bundle.unpack(path, bundle.arena.sha(path)) as (root, proof):
                self.assertEqual(proof, self.proof)
                self.assertTrue((root/self.folder/"0000-base/tape.json").is_file())
            self.assertFalse(root.exists())
            self.files["report.json"]["pairs"] = "changed"
            changed = Path(tmp)/"other.json"
            bundle.arena.write(changed, self.data)
            with self.assertRaises(ValueError), bundle.unpack(changed, bundle.arena.sha(changed)):
                self.fail("inconsistent proof")
