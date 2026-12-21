"""Independent verification of excerpts in disposable S1 projects."""
import json
from pathlib import Path
import sqlite3
import unittest
from unittest.mock import patch
from subprocess import CompletedProcess

from citation_fields import CASES, CAUTION, NOTES, assess
from citation_suite import (TASK, DISCOVER, Receipt, discovery, has_search_hits,
                            independently_supported, page_texts, search_outcome, trial)


class PageChecks(unittest.TestCase):
    @patch("citation_suite.receipt_details", return_value=[])
    @patch("citation_suite.sqlite3.connect")
    @patch("citation_suite.exercise")
    def test_ui_requires_discovery_and_journal_receipts(self, exercise, connect, details):
        exercise.return_value = (CompletedProcess([], 0, stdout=b"ok"), [], {}, False)
        work = Path.cwd()
        db = work / "profile" / "projects" / "sample" / "journal.db"
        with patch.object(Path, "glob", return_value=[db]):
            result = trial(None, work, 8080, ui=True)
        exercise.assert_called_once_with(None, work, 8080, DISCOVER, ui=True)
        self.assertEqual([call.args[-1] for call in details.call_args_list], ["web_search", "web_fetch"])
        connect.return_value.close.assert_called_once()
        self.assertTrue(result["discover"] and result["plain"])
        self.assertEqual((result["interface"], result["mode"]), ("chromium", "read-only"))
        self.assertFalse(result["two_pages_and_quotes"])

    @patch("citation_suite.exercise")
    def test_ui_rejects_changes_to_project(self, exercise):
        exercise.return_value = (CompletedProcess([], 0, stdout=b"ok"), [("file.changed", {})], {}, False)
        with self.assertRaisesRegex(RuntimeError, "unexpected project change"):
            trial(None, None, 8080, ui=True)

    def test_discovery_uses_ranked_hits_before_fetch_in_same_run(self):
        self.assertNotIn("://", DISCOVER)
        self.assertNotIn("/research", DISCOVER)
        a, b = "https://a.test/p?v=3", "https://b.test/doc"
        ddg = "https://lite.duckduckgo.com/lite/?q=sample"
        hit = f"1. Source\n   {a}#here\n   {b}"
        search = Receipt(1, 1, 4, ddg, hit)
        read = Receipt(1, 5, 8, a, "")
        self.assertEqual(discovery([search], [read]), {a})
        for result, fetch in [
                (search, read._replace(url=b)),  # snippet
                (search, read._replace(url=a[:-1] + "4")),
                (search, read._replace(run=2)),
                (search, read._replace(start=3)),  # parallel or earlier read
                (search._replace(url="https://lite.duckduckgo.com/robots.txt"), read),
                (search._replace(url="https://other.test/lite/"), read)]:
            with self.subTest(result=result, fetch=fetch):
                self.assertFalse(discovery([result], [fetch]))
        two = search._replace(content=hit + f"\n2. Another\n   {b}")
        self.assertEqual(discovery([two], [read, read._replace(url=b)]), {a, b})

    @patch("citation_suite.exercise")
    def test_plain_task_records_skill_selection_and_search_separately(self, exercise):
        events = [("tool.started", dict(name="web_search")),
                  ("skill.activated", dict(name="research-with-citations", by="router"))]
        warning = "Поиск завершился с ошибкой."
        exercise.return_value = (CompletedProcess([], 0, stdout=warning.encode()), events, {}, False)
        result = trial(None, None, 8080, plain=True)
        self.assertEqual(exercise.call_args.args[-1], TASK.split(" ", 1)[1])
        self.assertTrue(result["plain"] and result["search_started"] and result["search_warning"])
        self.assertFalse(result["explicit_skill"] or result["search_hits"] or result["two_pages_and_quotes"])
        events[:] = [("skill.activated", dict(name="research-with-citations", by="user"))]
        exercise.return_value = (CompletedProcess([], 0, stdout=b"ok"), events, {}, False)
        result = trial(None, None, 8080)
        self.assertEqual(exercise.call_args.args[-1], TASK)
        self.assertTrue(result["explicit_skill"])
        self.assertFalse(result["plain"] or result["search_started"] or result["search_warning"])

    def test_controlled_pages_require_the_right_note_and_receipt_for_each_source(self):
        claim, first, second, disagreement = CASES["version"]
        pages = {"http://first.test:18080/doc": first, "http://second.test:18080/doc": second}
        events = []
        rows = []
        for (url, quote), note in zip(pages.items(), NOTES, strict=True):
            events.extend([("tool.started", dict(name="web_fetch")),
                           ("web.request", dict(tool="web_fetch", url=url))])
            rows.append(f"{claim} — «{quote}» {url} {note} {CAUTION}")
        rows.extend(["Цитат сверено 2 из 2.", f"В строках 1 и 2 источники приводят {disagreement}."])
        answer = "\n".join(rows)

        def passes(text=answer, actual=pages, trace=events):
            return all(assess("version", pages, text, actual, trace).values())

        self.assertTrue(passes())
        self.assertFalse(passes(answer.replace(NOTES[0], NOTES[1])))
        self.assertFalse(passes(answer.replace(NOTES[0], "") + "\n" + NOTES[0]))
        self.assertFalse(passes(answer.replace(CAUTION, "", 1)))
        self.assertFalse(passes(answer.replace(disagreement, "разные даты")))
        self.assertFalse(passes(actual=dict(zip(pages, (second, first)))))
        self.assertFalse(passes(trace=events + [("tool.started", dict(name="read"))]))
        self.assertFalse(passes(trace=events + [
            ("web.request", dict(tool="web_fetch", url="http://first.test:18080/hidden"))]))

    def test_ddg_status_belongs_to_the_query_and_its_receipt(self):
        root = "https://lite.duckduckgo.com"
        def request(path, status, tool="web_search", key="q"):
            return ("web.request", dict(tool=tool, effect_key=key, status=status,
                                        url=root + path, outcome="ok"))
        def done(failed=False, key="q"):
            return ("tool.finished", dict(name="web_search", effect_key=key, is_error=failed))
        robots = request("/robots.txt", 200)
        refused = request("/lite/?q=sample", 202)
        allowed = request("/lite/?q=sample", 200)
        for rows, expected in [
            ([robots, refused, done(True)], (False, [202])),
            ([robots, done()], (False, [])),
            ([request("/lite/", 200, "web_fetch"), done()], (False, [])),
            ([allowed, done(True)], (False, [200])),
            ([allowed, done(key="other")], (False, [200])),
            ([done(), allowed], (False, [200])),
            ([robots, allowed, done()], (True, [200])),
        ]:
            with self.subTest(expected=expected):
                self.assertEqual(search_outcome(rows), expected)

    def test_literal_and_source_on_same_line(self):
        pages = {"https://site.test/a":"exact sample", "https://site.test/b":"other excerpt"}
        self.assertEqual(independently_supported(
            '«exact   sample» [first](https://site.test/a#top)', pages), {"site.test"})
        for text in ['"wrong sample" https://site.test/a',
                     '"exact sample"\nhttps://site.test/a',
                     '"exact sample" https://site.test/b',
                     '"exact sample" https://site.test/a https://site.test/b',
                     '«exact sample» https://site.test/a?alternate=1',
                     '«sample» https://site.test/a']:
            self.assertFalse(independently_supported(text, pages))

    def test_other_run_and_out_of_order_receipts_are_rejected(self):
        conn = sqlite3.connect(":memory:")
        self.addCleanup(conn.close)
        conn.executescript("""
        CREATE TABLE events(seq, run_id, kind, payload);
        CREATE TABLE effects(run_id, effect_key, intent_seq, receipt_seq, blob_ref);
        CREATE TABLE blobs(hash, path_or_data);
        INSERT INTO effects VALUES(1,'key',1,3,NULL);
        """)
        web = dict(url="https://site.test/a", effect_key="key", tool="web_fetch", readable=True)
        result = dict(outcome="ok", value=dict(is_error=False,
                      content="url: https://site.test/a\ntitle: metadata only\n\nexact\nsample"))
        conn.execute("INSERT INTO events VALUES(2,1,'web.request',?)",(json.dumps(web),))
        conn.execute("INSERT INTO events VALUES(3,1,'tool.finished',?)",(json.dumps(dict(result=result)),))
        expected = {"https://site.test/a":"exact sample"}
        self.assertEqual(page_texts(conn, Path.cwd()), expected)
        self.assertFalse(has_search_hits(conn, Path.cwd()))
        web["tool"] = "web_search"
        conn.execute("UPDATE events SET payload=? WHERE seq=2", (json.dumps(web),))
        value = result["value"]
        original = value["content"]

        def set_text(text):
            value["content"] = text
            conn.execute("UPDATE events SET payload=? WHERE seq=3", (json.dumps(dict(result=result)),))

        set_text("no results")
        self.assertFalse(has_search_hits(conn, Path.cwd()))
        set_text("1. Document\n   https://site.test/a")
        self.assertTrue(has_search_hits(conn, Path.cwd()))
        web["tool"] = "web_fetch"
        conn.execute("UPDATE events SET payload=? WHERE seq=2", (json.dumps(web),))
        set_text('url: https://site.test/a\ntype: text/html\n\nReturns a [`Handle`](hidden.html "secret note") for it.')
        pages = page_texts(conn, Path.cwd())
        for quote in ("Returns a Handle for it.", "Returns a `Handle` for it."):
            self.assertTrue(independently_supported(f'«{quote}» https://site.test/a', pages))
        for quote in ("hidden.html", "secret note", "Returns a Handle for you."):
            self.assertFalse(independently_supported(f'«{quote}» https://site.test/a', pages))
        set_text(original)
        conn.execute("UPDATE effects SET blob_ref=?", ("a"*64,))
        conn.execute("INSERT INTO blobs VALUES(?,?)", ("a"*64, json.dumps(result).encode()))
        self.assertEqual(page_texts(conn, Path.cwd()), expected)
        conn.execute("UPDATE events SET run_id=2 WHERE seq=3")
        self.assertEqual(page_texts(conn, Path.cwd()), {})
        conn.execute("UPDATE events SET run_id=1 WHERE seq=3")
        conn.execute("UPDATE effects SET intent_seq=2")
        self.assertEqual(page_texts(conn, Path.cwd()), {})
        conn.execute("UPDATE effects SET intent_seq=1")
        conn.execute("UPDATE blobs SET path_or_data='../other'")
        with self.assertRaises(ValueError):
            page_texts(conn, Path.cwd())


if __name__ == "__main__":
    unittest.main()
