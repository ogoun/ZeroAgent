"""Local event checks, independent of the server and credentials."""
from dataclasses import replace
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock
import uuid

from event_inbox import Event, Grant, receive


class EventTest(unittest.TestCase):
    def setUp(self):
        target = Path(__file__).resolve().parents[1] / "target"
        target.mkdir(exist_ok=True)
        work = tempfile.TemporaryDirectory(dir=target)
        self.addCleanup(work.cleanup)
        self.path = Path(work.name) / "inbox.db"
        self.grant = Grant(uuid.uuid4(), 11, 12)
        self.event = Event(self.grant.solution, 11, 9, 12, 4, "untrusted fixture")
        self.tasks = {}

    def write(self, solution, key, body):
        self.assertEqual(solution, str(self.grant.solution))
        self.assertNotIn(self.event.text, str(body))
        value = dict(body, id=str(len(self.tasks) + 1).zfill(26))
        return self.tasks.setdefault(key, value)

    def test_bad_reply_cannot_commit_a_draft(self):
        for bad in (None, {}, {"kind": "idea"}, {"body": "other"}, {"id": 10**25},
                    {"id": "Z" * 26}, {"deleted_at": "yesterday"}):
            def write(*args):
                if not bad:
                    return bad
                return dict(self.write(*args), **bad)
            self.assertEqual(receive(self.path, self.event, lambda: self.grant, write), "conflict")
        self.assertEqual(receive(self.path, self.event, lambda: self.grant, self.write), "drafted")
        self.assertEqual(len(self.tasks), 1)

    def test_thread_and_sequence_are_part_of_identity(self):
        for item in (self.event, replace(self.event, thread=10), replace(self.event, number=5)):
            self.assertEqual(receive(self.path, item, lambda: self.grant, self.write), "drafted")
            self.assertEqual(receive(self.path, item, lambda: self.grant, self.write), "duplicate")
        self.assertEqual(len(self.tasks), 3)
        self.assertEqual(receive(self.path, self.event, lambda: self.grant, self.write), "stale")

    def test_recheck_before_write_and_inside_transaction(self):
        get = Mock(side_effect=[self.grant, None])
        self.assertEqual(receive(self.path, self.event, get, self.write), "denied")
        self.assertFalse(self.tasks)
        get = Mock(side_effect=[self.grant, self.grant, self.grant, None])
        self.assertEqual(receive(self.path, self.event, get, self.write), "denied")
        self.assertEqual(receive(self.path, self.event, lambda: self.grant, self.write), "drafted")
        self.assertEqual(len(self.tasks), 1)


if __name__ == "__main__":
    unittest.main()
