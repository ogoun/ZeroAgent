"""Run reference commands as isolated scripts against local synthetic data."""
import json
from pathlib import Path
import subprocess
import sys
import unittest

from arena_packs import CAREER, CASES, FINANCE, SCRIPTS, SEO, VALIDATION, problem

ROOT = Path(__file__).resolve().parents[1] / "examples/skills"
PAGES = ('id,title,description,canonical\r\n'
         'home,"Приём, здесь",,home\r\n'
         'en,"ПРИЁМ,  ЗДЕСЬ","A\nB",unknown\r\n'
         'fr,,a b,\r\n')
PROFILE = dict(required=["Rust", "SQL_2", "PostgreSQL"], optional=["Go", "Python"],
               projects=[dict(id="P1", skills=["Go", "SQL_2"]), dict(id="P2", skills=["Go", "Rust"])])
BOOKS = dict(ledger=[["x", "EUR", -10], ["x", "JPY", 200], ["x", "JPY", 100], ["y", "USD", 20]],
             statement=[["x", "EUR", -11], ["x", "JPY", 300], ["z", "RUB", 10], ["z", "RUB", 12]])


def run(pack, data, *args, bad=False):
    path = ROOT / pack / "scripts" / (SCRIPTS[pack] + ".py")
    raw = data if isinstance(data, bytes) else data.encode() if isinstance(data, str) else json.dumps(data).encode()
    proc = subprocess.run([sys.executable, "-I", "-B", "-X", "utf8", path, *args],
                          input=raw, capture_output=True, timeout=8)
    if bad:
        if proc.returncode != 2 or proc.stdout or b"Traceback" in proc.stderr or b"PRIVATE" in proc.stderr:
            raise AssertionError((pack, args, proc.returncode))
        return
    proc.check_returncode()
    return json.loads(proc.stdout)


class DomainCases(unittest.TestCase):
    def test_examples_all_runnable(self):
        for suite in CASES, VALIDATION:
            for pack, data in [(CAREER, PROFILE), (SEO, PAGES), (FINANCE, BOOKS)]:
                for case in suite[pack]:
                    _, args = problem(pack, case)
                    with self.subTest(case=case):
                        result = run(pack, data, *args)
                        if args == ["examples", "--skill", "PostgreSQL"]:
                            self.assertEqual(result, [])
                        else:
                            self.assertTrue(result)

    def test_pages(self):
        self.assertEqual(run(SEO, PAGES, "missing", "--field", "title"), ["fr"])
        self.assertEqual(run(SEO, PAGES, "missing", "--field", "description"), ["home"])
        self.assertEqual(run(SEO, PAGES, "duplicates", "--field", "title"), [["home", "en"]])
        self.assertEqual(run(SEO, PAGES, "duplicates", "--field", "description"), [["en", "fr"]])
        self.assertEqual(run(SEO, PAGES, "canonical"), {"en": "unknown"})

    def test_bad_pages(self):
        for data in (PAGES + "en,,,\n", PAGES.replace("home,", "../home,"), PAGES + "de,unterminated",
                     PAGES + 'de,"', PAGES.replace("title", "name"), PAGES + "de,a,b,../../PRIVATE"):
            run(SEO, data, "canonical", bad=True)

    def test_evidence(self):
        self.assertEqual(run(CAREER, PROFILE, "gaps", "--level", "required"), ["PostgreSQL"])
        self.assertEqual(run(CAREER, PROFILE, "gaps", "--level", "optional"), ["Python"])
        self.assertEqual(run(CAREER, PROFILE, "examples", "--skill", "Go"), ["P1", "P2"])
        self.assertEqual(run(CAREER, PROFILE, "coverage"),
                         {"Rust": ["P2"], "SQL_2": ["P1"], "PostgreSQL": [], "Go": ["P1", "P2"], "Python": []})
        run(CAREER, PROFILE, "examples", "--skill", "Missing", bad=True)

    def test_bad_evidence(self):
        for data in (dict(PROFILE, required=["Go"]), dict(PROFILE, projects=PROFILE["projects"] * 2),
                     dict(PROFILE, optional=[None]), dict(PROFILE, required=["SQL", "SQL"]),
                     dict(PROFILE, email="PRIVATE"), dict(PROFILE, projects=[dict(id="X", skills="SQL")])):
            run(CAREER, data, "coverage", bad=True)

    def test_reconciliation(self):
        issues = run(FINANCE, BOOKS, "compare")
        self.assertEqual([x["issue"] for x in issues], ["amount", "duplicate", "duplicate", "missing_statement"])
        self.assertEqual(issues[1]["ledger"], [200, 100])
        self.assertEqual(run(FINANCE, BOOKS, "totals", "--currency", "EUR"),
                         dict(currency="EUR", ledger=-10, statement=-11, delta=1))
        self.assertEqual(run(FINANCE, BOOKS, "duplicates", "--source", "statement"),
                         [dict(currency="RUB", ref="z", count=2)])
        self.assertEqual(run(FINANCE, dict(ledger=[], statement=[["x", "RUB", 0]]), "compare")[0]["issue"],
                         "missing_ledger")
        self.assertEqual(run(FINANCE, dict(ledger=[["r", "EUR", 0]], statement=[["r", "EUR", 0]]), "compare"), [])
        run(FINANCE, BOOKS, "totals", "--currency", "AAA", bad=True)

    def test_reject_invalid_amounts_and_inputs(self):
        for value in (True, 1.5, None, "PRIVATE", 10**16):
            run(FINANCE, dict(BOOKS, ledger=[["ref", "EUR", value]]), "compare", bad=True)
        for pack, action in [(FINANCE, "compare"), (CAREER, "coverage"), (SEO, "canonical")]:
            for data in (b"\xff", b" " * 1_048_577, '{"PRIVATE":1,"PRIVATE":2}', "[" * 10000):
                run(pack, data, action, bad=True)


if __name__ == "__main__":
    unittest.main()
