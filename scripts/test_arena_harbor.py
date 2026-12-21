"""Contract with the pinned Harbor models. No Docker or real inference in unit tests."""
from datetime import datetime, timedelta, UTC
import json
from pathlib import Path
import tempfile
import unittest

from harbor.models.trial.result import TrialResult
from arena_harbor import AgentContext, compare, digest, executable, load, measure, options, task_id, write
from test_arena_metrics import doc
import harbor_report

ROOT = Path(__file__).resolve().parents[1] / "target"


def result(spec, data, score, elapsed):
    agent = AgentContext()
    measure(data, agent)
    agent.metadata["zeroagent"].update(exit_code=0, binary=spec.agent.kwargs["binary_sha256"])
    dest = spec.trials_dir / spec.trial_name
    (dest / "agent").mkdir(parents=True)
    write(dest / "agent" / "trajectory.json", data)
    now = datetime.now(UTC)
    return TrialResult(trial_name=spec.trial_name, task_name=spec.task.path.name,
                       trial_uri=dest.as_uri(), task_id=spec.task.get_task_id(), task_checksum="abc",
                       config=spec, agent_info=dict(name="zeroagent", version="0.0.1"),
                       agent_execution=dict(started_at=now, finished_at=now + timedelta(milliseconds=elapsed)),
                       agent_result=agent, verifier_result=dict(rewards={"reward": score}))


def identify(task):
    return task.name, "abc"


class Pair(unittest.IsolatedAsyncioTestCase):
    def test_docker_read_tasks_match_the_native_fixtures(self):
        from harbor_cases import fixtures
        from harbor_tasks import generate
        ROOT.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=ROOT) as folder:
            root = Path(folder) / "cases"
            generate(root)
            with self.assertRaises(FileExistsError):
                generate(root)
            expected = fixtures()
            self.assertEqual(len(expected), 50)
            self.assertEqual({p.name for p in root.iterdir()}, set(expected))
            seen = set()
            for name, (file, content, question, answer) in expected.items():
                case = root / name
                label, checksum = task_id(case.resolve())
                self.assertEqual(label, name)
                self.assertNotIn(checksum, seen)
                seen.add(checksum)
                self.assertEqual((case / "instruction.md").read_bytes(), question.encode())
                env = case / "environment"
                self.assertEqual({p.name for p in env.iterdir()}, {"Dockerfile", file})
                self.assertEqual((env / file).read_bytes(), content.encode())
                self.assertIn(f"COPY {file} ./\n", (env / "Dockerfile").read_text())
                self.assertIn(f'= "{answer}"', (case / "tests/test.sh").read_text())

    def test_receipt_must_be_for_requested_file_and_reported_success(self):
        from harbor_cases import fixtures
        from harbor_recheck import grade
        case = next(iter(fixtures().values()))
        path, text, prompt, answer = case
        call = dict(tool_call_id="1", function_name="read", arguments=dict(path=path))
        receipt = dict(source_call_id="1", content=text, extra=dict(receipt=True, is_error=False))
        data = dict(steps=[
            dict(source="user", message=prompt),
            dict(source="agent", tool_calls=[call], observation=dict(results=[receipt]),
                 metrics=dict(prompt_tokens=21, cached_tokens=15, completion_tokens=7)),
            dict(source="agent", message=answer)])
        self.assertEqual(grade(data, case), (True, dict(input=21, cached=15, fresh=6, output=7)))
        call["function_name"] = "search"
        self.assertTrue(grade(data, case)[0])
        call["function_name"] = "glob"
        self.assertFalse(grade(data, case)[0])
        call["function_name"] = "read"
        receipt["extra"]["is_error"] = True
        self.assertFalse(grade(data, case)[0])
        receipt["extra"]["is_error"] = False
        call["arguments"]["path"] = "different"
        self.assertFalse(grade(data, case)[0])
        call["arguments"]["path"] = path
        receipt["source_call_id"] = "other"
        self.assertFalse(grade(data, case)[0])

    def test_closed_book_positive_and_negative_controls(self):
        from collections import Counter
        from harbor_cases import fixtures
        from harbor_pair_check import verified
        cases = fixtures()
        self.assertEqual(len(cases), 50)
        self.assertEqual(Counter(k.split("-")[0] for k in cases),
                         dict.fromkeys(("notes", "config", "source", "log", "table"), 10))
        for path, text, prompt, answer in cases.values():
            self.assertIn(path, prompt)
            self.assertNotIn(answer, prompt)
            observation = dict(results=[dict(content=text)])
            trajectory = dict(steps=[dict(source="agent", observation=observation)])
            self.assertTrue(verified(answer, answer, trajectory))
            self.assertFalse(verified("", answer, trajectory))
            self.assertFalse(verified(answer + " extra", answer, trajectory))
            self.assertFalse(verified(answer, answer, dict(steps=[dict(source="agent", message=answer)])))

    async def test_groups_cover_every_task_exactly(self):
        for strata in ({}, {"wrong":"one"}, {"example":""}):
            with self.assertRaises(ValueError):
                await compare(self.args, self.simulate, identify=identify, strata=strata)
        self.assertFalse(self.args.out.exists())
        await compare(self.args, self.simulate, identify=identify, strata={"example":"one"})
        self.assertEqual(load(self.args.out/"config.json")["strata"], {"example":"one"})

    def setUp(self):
        ROOT.mkdir(exist_ok=True)
        tmp = tempfile.TemporaryDirectory(dir=ROOT)
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.task = self.root / "example"
        self.task.mkdir()
        for side in ("base", "candidate"):
            (self.root / side).write_bytes(b"\x7fELF" + side.encode())
        self.args = options(["try", "--base", str(self.root / "base"), "--candidate",
                             str(self.root / "candidate"), "--out", str(self.root / "report"),
                             "--task", str(self.task), "--k", "1", "--endpoint", "http://model:8080"])

    async def simulate(self, spec):
        label = spec.trial_name
        ok = label.endswith("-base")
        payload = doc(label, label)
        payload["agent"]["version"] = "0.0.1"
        return result(spec, payload, int(ok), 100 if ok else 125)

    async def test_report_and_divergent_links(self):
        out = await compare(self.args, self.simulate, identify=identify)
        self.assertEqual(out, load(self.args.out / "report.json"))
        summary = out["summary"]
        self.assertEqual(summary["invalid_pairs"], [])
        self.assertEqual(summary["ci"], [-1, -1])
        self.assertEqual(summary["verdict"], "reject")
        self.assertEqual(summary["new_failures"], ["reward_zero"])
        self.assertEqual(summary["cost_delta"]["elapsed_ms"], 25)
        self.assertEqual(summary["cost"]["base"]["fresh"], 6)
        document = (self.args.out / "report.md").read_text(encoding="utf-8")
        self.assertEqual(document, harbor_report.markdown(self.args.out))
        self.assertIn("Доверительный интервал 95 % от -100.00 до -100.00 п.п.", document)
        self.assertIn("Время агента, мс | 100 | 125 | +25 |", document)
        self.assertIn("Расхождения (1)", document)
        self.assertIn("[reward_zero](0000-candidate/trajectory.json)", document)
        self.assertIn("[успех](0000-base/trajectory.json)", document)
        with self.assertRaises(FileExistsError):
            harbor_report.publish(self.args.out)
        for side in ("base", "candidate"):
            data = load(self.args.out / summary["differences"][0][side])
            self.assertEqual(data["trajectory_id"], "0000-" + side)
            row = load(self.args.out / ("0000-" + side) / "run.json")
            self.assertEqual(digest(data), row["trajectory"])
        with self.assertRaises(FileExistsError):
            await compare(self.args, self.simulate, identify=identify)

    async def test_invalid_is_never_zero(self):
        for problem in ("binary", "task", "verifier", "cached", "error", "reused", "link", "agent", "text"):
            async def simulate(spec):
                row = await self.simulate(spec)
                if spec.trial_name.endswith("candidate"):
                    if problem == "binary":
                        row.agent_result.metadata["zeroagent"]["binary"] = "b" * 64
                    elif problem == "task":
                        row.task_checksum = "def"
                    elif problem == "verifier":
                        row.verifier_result.rewards["reward"] = .9
                    elif problem == "cached":
                        row.agent_result.n_cache_tokens = 333
                    elif problem == "error":
                        raise RuntimeError("private data")
                    elif problem == "agent":
                        row.agent_result.metadata["zeroagent"]["exit_code"] = 1
                    elif problem == "link":
                        row.trial_name = "unexpected"
                    elif problem == "text":
                        path = spec.trials_dir / spec.trial_name / "agent" / "trajectory.json"
                        data = load(path)
                        data["steps"][0]["message"] = "changed"
                        path.write_text(json.dumps(data), encoding="utf-8")
                if problem == "reused":
                    data = doc()
                    data["agent"]["version"] = "0.0.1"
                    path = spec.trials_dir / spec.trial_name / "agent" / "trajectory.json"
                    path.write_text(json.dumps(data), encoding="utf-8")
                    row.agent_result.metadata["zeroagent_atif"] = digest(data)
                return row
            with self.subTest(problem=problem):
                self.args.out = self.root / problem
                report = await compare(self.args, simulate, identify=identify)
                summary = report["summary"]
                self.assertEqual(summary["invalid_pairs"], [0])
                self.assertNotIn("ci", summary)
                self.assertEqual(summary["verdict"], "undecided")
                self.assertNotIn("private data", str(report))

    async def test_report_rechecks_files_before_rendering_an_existing_run(self):
        root = self.args.out
        await compare(self.args, self.simulate, identify=identify)
        for relative, edit in [
                ("report.json", lambda d: d["summary"].update(verdict="non_inferior")),
                ("config.json", lambda d: d.update(margin=.9)),
                ("0000.json", lambda d: d["plan"].update(case="other")),
                ("0000-base/run.json", lambda d: d.update(elapsed_ms=200)),
                ("0000-candidate/trajectory.json", lambda d: d.update(trajectory_id="another"))]:
            with self.subTest(relative=relative):
                path = root / relative
                original = path.read_bytes()
                data = load(path)
                edit(data)
                path.write_text(json.dumps(data), encoding="utf-8")
                with self.assertRaises(ValueError):
                    harbor_report.markdown(root)
                path.write_bytes(original)
        (root / "0000-base/trajectory.json").rename(root / "absent.json")
        with self.assertRaises(FileNotFoundError):
            harbor_report.markdown(root)

    async def test_check_detects_edited_markdown_and_extra_pairs_without_writing(self):
        root = self.args.out
        await compare(self.args, self.simulate, identify=identify)
        harbor_report.check(root)
        report = root / "report.md"
        original = report.read_bytes()
        report.write_bytes(original.replace(b"125", b"120"))
        with self.assertRaises(ValueError):
            harbor_report.check(root)
        self.assertNotEqual(report.read_bytes(), original)
        report.write_bytes(original)
        (root / "0001.json").write_bytes((root / "0000.json").read_bytes())
        with self.assertRaises(ValueError):
            harbor_report.check(root)

    async def test_invalid_run_has_no_confidence_interval_or_broken_links(self):
        async def broken(spec):
            if spec.trial_name.endswith("candidate"):
                raise RuntimeError("private message")
            return await self.simulate(spec)
        await compare(self.args, broken, identify=identify)
        document = harbor_report.markdown(self.args.out)
        self.assertIn("Недействительные пары (1)", document)
        self.assertIn("Доверительный интервал не рассчитывался", document)
        self.assertIn("[invalid_RuntimeError](0000-candidate/run.json)", document)
        self.assertNotIn("candidate/trajectory.json", document)
        self.assertNotIn("private message", document)

    async def test_reject_ambiguous_tasks_and_wrong_executable(self):
        self.args.task *= 2
        with self.assertRaises(ValueError):
            await compare(self.args, self.simulate, identify=identify)
        with self.assertRaises(ValueError):
            executable(Path(__file__))
        self.assertFalse(self.args.out.exists())

    async def test_real_task_config_and_checksum(self):
        (self.task / "task.toml").write_text('schema_version = "1.4"\n', encoding="utf-8")
        (self.task / "instruction.md").write_text("Compare.", encoding="utf-8")
        (self.task / "tests").mkdir()
        (self.task / "tests/test.sh").write_bytes(b"exit 0\n")
        (self.task / "environment").mkdir()
        (self.task / "environment/Dockerfile").write_bytes(b"FROM scratch\n")
        name, checksum = task_id(self.task)
        self.assertEqual(name, "example")

        async def exercise(spec):
            self.assertEqual(spec.environment.type.value, "docker")
            self.assertTrue(spec.environment.delete)
            self.assertEqual(spec.agent.kwargs["mode"], "read-only")
            row = await self.simulate(spec)
            row.task_checksum = checksum
            return row
        out = await compare(self.args, exercise)
        self.assertEqual(out["summary"]["invalid_pairs"], [])
        (self.task / "instruction.md").write_text("Changed.", encoding="utf-8")
        self.assertNotEqual(task_id(self.task)[1], checksum)


if __name__ == "__main__":
    unittest.main()
