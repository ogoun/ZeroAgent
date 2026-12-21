"""Office pack. Set BFG_TEST_OFFICE to an absolute soffice executable for live rendering."""
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT/"examples/skills/docs-office/scripts/office.py"
SPEC = importlib.util.spec_from_file_location("office", SCRIPT)
office = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(office)


class Office(unittest.TestCase):
    def setUp(self):
        target = ROOT/"target"
        target.mkdir(exist_ok=True)
        tmp = tempfile.TemporaryDirectory(dir=target)
        self.addCleanup(tmp.cleanup)
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(tmp.name)
        self.data = dict(title="Проверка дат", sections=[dict(heading="=1+1",
                         points=["{=1+1}", "https://example.invalid", "Один отчёт"])],
                         table=[["Код", "Дата"], ["=2+2", 2026]])
        self.src = Path("brief.json")
        self.src.write_text(json.dumps(self.data), encoding="utf8")

    def test_schema(self):
        self.assertEqual(office.validate(self.data), self.data)
        for override in [dict(title="x\nx"), dict(title=""), dict(title="x"*77), dict(extra=1),
                         dict(sections=[]), dict(sections=[dict(heading="x", points=["q"]*5)]),
                         dict(table=[["x", "y"], [1]]), dict(table=[[1, "x"], [1, 2]]),
                         dict(table=[["x", "y"], [float("nan"), 2]]), dict(table=[["x", "y"], [False, 1]])]:
            with self.subTest(override=override), self.assertRaises(ValueError):
                office.validate({**self.data, **override})

    def test_containment(self):
        for p in (self.src.resolve(), Path("..")/"other", Path("."), "brief.json:secret"):
            with self.assertRaises(ValueError):
                office.project_file(p, 100000)
        with self.assertRaises(ValueError):
            office.project_file(self.src, 2)
        Path("existing").mkdir()
        for d in ("../outside", "new/child", ".", "NUL", "existing"):
            with self.assertRaises(ValueError):
                office.build(self.src, d, office.FORMATS, SCRIPT)

    def test_html_history_match_and_append(self):
        first = office.artifact(self.src, "one")
        before = Path(first["file"]).read_bytes()
        self.assertEqual(first["versions"], 1)
        self.assertEqual(first["sha256"], office.digest(Path(first["file"])))
        self.src.write_text(json.dumps({**self.data, "title": "New"}))
        second = office.artifact(self.src, "two", "one")
        self.assertEqual(second["versions"], 2)
        self.assertEqual(Path(first["file"]).read_bytes(), before)
        self.assertEqual(json.loads(Path("two/history.json").read_bytes())[0], self.data)
        self.assertEqual(Path(second["file"]).read_bytes().count(b'<iframe sandbox=""'), 2)
        with self.assertRaises(ValueError):
            office.artifact(self.src, "one", "two")

    def test_html_rejects_mismatched_page_and_bad_history(self):
        first = office.artifact(self.src, "one")
        Path(first["file"]).write_bytes(b"<script>alert(1)</script>")
        with self.assertRaisesRegex(ValueError, "does not match"):
            office.artifact(self.src, "two", "one")
        for value in ([], 1, [{"title": "bogus"}], [self.data]*12):
            Path("one/history.json").write_text(json.dumps(value))
            with self.assertRaises(ValueError):
                office.artifact(self.src, "two", "one")
        self.assertFalse(Path("two").exists())

    def test_html_isolation_and_numeric_columns(self):
        rows = [["A", "B", "C", "D"], ["<img>", 0, -4, 1], ["<&", 0, 2, "2"]]
        data = dict(self.data, title='"><script>0</script>', table=rows)
        self.src.write_text(json.dumps(data))
        doc = Path(office.artifact(self.src, "out")["file"]).read_text(encoding="utf-8")
        self.assertNotIn("<script>", doc)
        self.assertNotIn("<img>", doc)
        self.assertNotIn("allow-scripts", doc)
        self.assertEqual(doc.count("name=&quot;metric&quot;"), 2)
        self.assertIn("left:0.0000%;width:50.0000%", doc)
        self.assertIn("left:50.0000%;width:25.0000%", doc)
        self.assertIn("left:0.0000%;width:0.0000%", doc)
        self.assertIn("&amp;lt;img&amp;gt;", doc)

    def test_failed_render_publishes_nothing(self):
        from unittest.mock import patch
        with patch.object(office, "write_docx"), patch.object(office, "convert", side_effect=ValueError):
            with self.assertRaises(ValueError):
                office.build(self.src, "out", ["pdf"], SCRIPT)
        self.assertEqual(list(Path.cwd().iterdir()), [self.src.resolve()])

    def test_isolated_staging(self):
        from unittest.mock import patch
        with patch.dict(os.environ, BFG_OFFICE_WORK="relative"):
            with self.assertRaises(ValueError):
                office.staging()
        parent = Path.cwd()/"staging"
        parent.mkdir()
        with patch.dict(os.environ, BFG_OFFICE_WORK=str(parent)), office.staging() as folder:
            self.assertEqual(Path(folder).parent, parent)
        self.assertFalse(Path(folder).exists())

    def study_report(self):
        study_id = "00000000-0000-0000-0000-000000000123"
        report = Path(".zero-agent/work/studies") / study_id / "report.md"
        report.parent.mkdir(parents=True)
        report.write_text("# Сверка источников\n\n    Проверено источников 1 из 2\n"
                          "    Остановка после 1 источников без новых значений. Остальные не учтены.\n"
                          "    Поле · <xml> [one#2]\n\n    Сопоставление дословное.\n"
                          "    Ссылки [source#номер строки в text].\n"
                          "    BLAKE3 всего входного файла " + "1"*64 + "\n\n"
                          "    Поле\n      «Поле: <xml>» [one#2]\n      <xml>   [one#2]\n",
                          encoding="utf8", newline="\n")
        return study_id, report

    def test_study_checks_source_and_output(self):
        study_id, report = self.study_report()
        for invalid in ("", "..", study_id + "/..", "C:" + study_id):
            with self.assertRaises(ValueError):
                office.study_source(invalid)
        good = office.study_source(study_id)
        for data in (b"", good[:-1], good + b"# injected\n", good + b"    bad\x00\n",
                     good.replace(b"BLAKE3", b"OTHER"), good + b"    x\n"*2000):
            report.write_bytes(data)
            with self.assertRaises(ValueError):
                office.study_lines(office.study_source(study_id))
        report.write_bytes(good)
        for dest in ("../out", "a/b", ".zero-agent", "nul"):
            with self.assertRaises(ValueError):
                office.study(study_id, dest, SCRIPT)
        Path("out").mkdir()
        with self.assertRaises(ValueError):
            office.study(study_id, "out", SCRIPT)
        os.link(report, "linked")
        with self.assertRaises(ValueError):
            office.study_source(study_id)

    @unittest.skipUnless(os.getenv("BFG_TEST_OFFICE"), "requires office dependencies")
    def test_study_render_and_recheck(self):
        from unittest.mock import patch
        study_id, report = self.study_report()
        binary = Path(os.environ["BFG_TEST_OFFICE"])
        receipt = office.study(study_id, "export", binary)
        self.assertEqual(receipt["source_sha256"], office.digest(report))
        self.assertEqual(receipt, json.loads(Path("export/receipt.json").read_bytes()))
        for name in ("report.pdf", "report.docx"):
            doc = Path("export")/name
            self.assertEqual(receipt["files"][name], office.digest(doc))
            self.assertIn("«Поле: <xml>» [one#2]", office.inspect(doc)["text"])
            self.assertEqual(receipt["previews"][name], ["study-01.png"])
        with self.assertRaisesRegex(ValueError, "citations changed"):
            office.preview(Path("export/report.pdf"), "wrong", Path.cwd(), ["[other#2]"], exact=True)
        with patch.object(office, "convert"), patch.object(office, "preview",
                side_effect=lambda *a, **k: report.write_bytes(report.read_bytes() + b"    new\n")):
            with self.assertRaisesRegex(ValueError, "report changed"):
                office.study(study_id, "race", binary)
        self.assertFalse(Path("race").exists())

    def test_wave_rejected_before_process_start(self):
        import wave
        from unittest.mock import patch
        with patch.object(office, "windows_read", side_effect=AssertionError):
            with self.assertRaises(ValueError):
                office.speech(self.src, "en-US")
            for channels, rate, count in [(2, 16000, 50), (1, 8000, 50), (1, 16000, 0), (1, 16000, 1920001)]:
                with wave.open("audio.wav", "wb") as w:
                    w.setparams((channels, 2, rate, 0, "NONE", ""))
                    w.writeframes(bytes(count*2*channels))
                with self.assertRaises(ValueError):
                    office.speech("audio.wav", "en-US")

    @unittest.skipUnless(os.getenv("BFG_TEST_OFFICE_SPEECH"), "requires en-US desktop speech and voice")
    def test_offline_dictation(self):
        import subprocess
        ps = Path(os.environ["SystemRoot"])/"System32/WindowsPowerShell/v1.0/powershell.exe"
        script = """
        $ErrorActionPreference = 'Stop'
        Add-Type -AssemblyName System.Speech
        $tts = [System.Speech.Synthesis.SpeechSynthesizer]::new()
        try {
            $tts.SelectVoiceByHints([System.Speech.Synthesis.VoiceGender]::Female,
               [System.Speech.Synthesis.VoiceAge]::Adult,0,[Globalization.CultureInfo]::GetCultureInfo('en-US'))
            $tts.Rate = -2
            $format = [System.Speech.AudioFormat.SpeechAudioFormatInfo]::new(16000,
                [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,
                [System.Speech.AudioFormat.AudioChannel]::Mono)
            $tts.SetOutputToWaveFile((Join-Path $PWD 'audio.wav'),$format)
            $tts.Speak('Open the document. Please check the numbers. Thank you very much.')
        } finally { $tts.Dispose() }
        """
        subprocess.run([str(ps), "-NoProfile", "-NonInteractive", "-Command", script], timeout=30, check=True)
        response = office.speech("audio.wav", "en-US")
        self.assertTrue(response["untrusted"])
        segments = response["segments"]
        self.assertIn("check the numbers", " ".join(s["text"] for s in segments).lower())
        self.assertGreaterEqual(len(segments), 2)
        end = 0
        for segment in segments:
            self.assertGreaterEqual(segment["start_ms"], end)
            self.assertTrue(0 <= segment["confidence"] <= 1 and segment["duration_ms"] > 0)
            end = segment["start_ms"] + segment["duration_ms"]

    @unittest.skipUnless(os.getenv("BFG_TEST_OFFICE"), "set BFG_TEST_OFFICE for integration")
    def test_build_and_read(self):
        binary = Path(os.environ["BFG_TEST_OFFICE"])
        result = office.build(self.src, "out", office.FORMATS, binary)
        dest = Path("out")
        self.assertEqual(result, json.loads((dest/"receipt.json").read_text()))
        self.assertEqual(result["source_sha256"], office.digest(self.src))
        self.assertEqual(set(result["files"]), {"report."+e for e in office.FORMATS})
        for name, sha in result["files"].items():
            self.assertEqual(office.digest(dest/name), sha)
            info = office.inspect(dest/name)
            self.assertTrue(info["untrusted"])
            for fragment in ("Проверка дат", "{=1+1}", "=2+2", "2026"):
                self.assertIn(fragment, info["text"], name)
            self.assertTrue(result["previews"][name])
            for png in result["previews"][name]:
                self.assertIn("PNG ", office.inspect(dest/"preview"/png)["text"])
        with zipfile.ZipFile(dest/"report.xlsx") as book:
            sheet = book.read("xl/worksheets/sheet1.xml")
            self.assertNotRegex(sheet, rb"<f[\s>]")
            self.assertNotIn(b"<hyperlink", sheet)
        with self.assertRaises(ValueError):
            office.build(self.src, "out", office.FORMATS, binary)
        if os.getenv("BFG_TEST_OFFICE_OCR"):
            png = dest/"preview"/result["previews"]["report.pdf"][0]
            with self.assertRaises(ValueError):
                office.ocr(png, "ru -x")
            with self.assertRaises(ValueError):
                office.ocr(self.src, "ru")
            info = office.ocr(png, "ru")
            self.assertTrue(info["untrusted"])
            self.assertIn("Проверка дат", info["text"])

    @unittest.skipUnless(os.getenv("BFG_TEST_OFFICE"), "requires office dependencies")
    def test_untrusted_input(self):
        from defusedxml.common import DTDForbidden
        with zipfile.ZipFile("bad.docx", "w") as archive:
            archive.writestr("word/document.xml", "<!DOCTYPE x><x/>")
        with self.assertRaises(DTDForbidden):
            office.inspect("bad.docx")
        with zipfile.ZipFile("cached.xlsx", "w") as archive:
            archive.writestr("xl/worksheets/sheet1.xml",
                             '<data><c r="A1"><f>1+2</f><v>4</v></c></data>')
        result = office.inspect("cached.xlsx")
        self.assertIn("[formula, cached] 4", result["text"])
        self.assertNotIn("1+2", result["text"])
