from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import arena_snapshot as snapshot
from arena_tape import digest, encode


class Snapshot(unittest.TestCase):
    def setUp(self):
        target = Path(__file__).resolve().parents[1]/"target"
        target.mkdir(exist_ok=True)
        tmp = tempfile.TemporaryDirectory(dir=target)
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.store = self.root/"objects"
        self.data = self.root/"archived.json"
        self.agent = self.root/"agent"
        self.agent.write_bytes(b"synthetic agent")
        self.artifact = self.root/"model.dat"
        self.artifact.write_bytes(b"model")
        self.cfg = dict(suite="windows-read-v2", strata=dict.fromkeys(snapshot.bundle.suite.CASES, "read"),
                        k=1, scripts=snapshot.arena.tools(), runtime={"model.dat": snapshot.arena.sha(self.artifact)},
                        agents=dict.fromkeys(snapshot.SIDES, snapshot.arena.sha(self.agent)),
                        os="test", cpu="test", python="test", utc_day="2000-01-01")
        key = digest(self.cfg)
        folder = key[:12]+"-test_abc"
        proof = dict(config=self.cfg, key=key, controls={}, summary={}, pairs="pairs")
        files = dict.fromkeys(snapshot.bundle.inventory(folder, proof))
        files.update({"proof.json": proof, "config.json": self.cfg, "report.json": dict(folder=folder, **proof)})
        self.data.write_bytes(encode(dict(schema=snapshot.bundle.FORMAT, folder=folder, files=files)))
        self.key = snapshot.arena.sha(self.data)
        self.agents = dict.fromkeys(snapshot.SIDES, self.agent)
        for obj, attr, result in [(snapshot.arena, "ROOT", self.root),
                                  (snapshot.archive, "restore", {"passed": 1})]:
            p = patch.object(obj, attr, result if attr == "ROOT" else Mock(return_value=result))
            p.start()
            self.addCleanup(p.stop)

    def save(self):
        return snapshot.save(self.store, self.data, self.key, self.agents, [self.artifact])

    def test_round_trip_by_key_without_original_inputs(self):
        first = self.save()
        self.assertEqual(self.save()["added_bytes"], 0)
        self.assertEqual(first["objects"], 3+len(self.cfg["scripts"]))
        for p in (self.agent, self.artifact, self.data):
            p.unlink()
        dest = self.root/"export"
        with patch.object(snapshot.arena_portable, "portable", side_effect=AssertionError):
            result = snapshot.recover(self.store, self.key, output=dest)
        self.assertFalse(any(result["environment"].values()))
        self.assertEqual((dest/"runtime/model.dat").read_bytes(), b"model")
        self.assertEqual((dest/"agents/base/bfg.exe").read_bytes(), b"synthetic agent")
        self.assertEqual(snapshot.arena.sha(dest/"experiment.bundle.json"), self.key)
        with self.assertRaises(FileExistsError):
            snapshot.recover(self.store, self.key, output=dest)

    def test_corrupt_store_never_executes(self):
        self.save()
        (self.store/self.cfg["agents"]["candidate"]).write_bytes(b"changed")
        with patch.object(snapshot.arena_portable, "portable", side_effect=AssertionError):
            with self.assertRaises(ValueError):
                snapshot.recover(self.store, self.key, replay=True)
        with self.assertRaises(ValueError):
            self.save()

    def test_corrupt_input_does_not_publish_key(self):
        self.artifact.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.save()
        self.assertFalse((self.store/self.key).exists())

    def test_runtime_names(self):
        for name in ("..", "CON.txt", "aux .foo", "a:stream", "a.", "/bad", "../bad", r"a\b"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                list(snapshot.entries({**self.cfg, "runtime": {name: "x"}}))
        with self.assertRaises(ValueError):
            list(snapshot.entries({**self.cfg, "runtime": {"m": "x", "M": "y"}}))

    def test_keys(self):
        for key in ["../bad", "a"*63, "a"*65, "z"*64]:
            with self.assertRaises(ValueError):
                snapshot.recover(self.root, key)

    def test_drift_allows_manual_export_only(self):
        self.save()
        scripts = {k: "a"*64 for k in self.cfg["scripts"]}
        with patch.object(snapshot.arena, "tools", return_value=scripts):
            with self.assertRaises(ValueError):
                snapshot.recover(self.store, self.key, replay=True)
            result = snapshot.recover(self.store, self.key, output=self.root/"manual")
            self.assertFalse(result["scripts_match"])
            self.assertNotIn("verification", result)
