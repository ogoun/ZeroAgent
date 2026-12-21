"""Rebuild a local, human-readable Harbor comparison from retained runs. No inference."""
from pathlib import Path
import argparse
import re

from arena_metrics import count, load, require
from arena_pair import schedule, SIDES, summarize
from arena_tape import digest

VERDICTS = {"reject": "Кандидат хуже допустимой границы", "undecided": "Недостаточно данных для решения",
            "non_inferior": "Кандидат прошёл проверку неухудшения",
            "aa_difference": "A/A показал различие", "aa_no_signal": "A/A не выявил различий"}
METRICS = {"input": "Вход", "cached": "Из кэша", "fresh": "Новый ввод", "output": "Выход",
           "elapsed_ms": "Время агента, мс"}


def read(root, rel):
    path = root / rel
    require(path.resolve(strict=True) == path and path.is_file() and path.stat().st_size <= 64 * 1024**2)
    return load(path)


def verify(root):
    cfg, report = read(root, "config.json"), read(root, "report.json")
    require(digest(cfg) == report["config_digest"] and report["runner"] == cfg["runner"])
    require(cfg["runner"] in ("fixture", "docker") and set(cfg["tasks"]) == set(cfg["strata"]))
    for sha in cfg["agents"].values():
        require(re.fullmatch("[a-f0-9]{64}", sha))
    for case in cfg["tasks"]:
        require(re.fullmatch("[a-zA-Z0-9][a-zA-Z0-9_.-]{0,119}", case))
    plan = schedule(sorted(cfg["tasks"]), cfg["k"], cfg["seed"])
    expected = {f"{i:04d}{suffix}" for i in range(len(plan))
                for suffix in (".json", "-base", "-candidate")}
    require(expected == {p.name for p in root.iterdir()
                         if re.fullmatch(r"[0-9]+(?:\.json|-base|-candidate)", p.name)})
    pairs, seen = [], set()
    for i, item in enumerate(plan):
        pair = read(root, f"{i:04d}.json")
        require(pair["plan"] == item)
        for side in SIDES:
            row = pair["runs"][side]
            label = f"{i:04d}-{side}"
            require(digest(row) == digest(read(root, f"{label}/run.json")))
            if row["valid"]:
                doc = read(root, f"{label}/trajectory.json")
                require(digest(doc) == row["trajectory"] and doc["trajectory_id"] not in seen)
                seen.add(doc["trajectory_id"])
            if row["failure"] is not None:
                require(re.fullmatch("[A-Za-z0-9_]+", row["failure"]))
        pairs.append(pair)
    require(report["pairs_digest"] == digest(pairs))
    summary = summarize(cfg, pairs)
    require(digest(summary) == digest(report["summary"]))
    return cfg, count(report["wall_ms"]), pairs, summary


def markdown(root):
    cfg, wall, pairs, s = verify(root.resolve(strict=True))
    valid = len(pairs) - len(s["invalid_pairs"])
    lines = ["# Сравнение ZeroAgent в Harbor", "", "**" + VERDICTS[s["verdict"]] + "**", "",
             f"Стенд `{cfg['runner']}` · задач {len(cfg['tasks'])} · повторов {cfg['k']} · "
             f"пригодных пар {valid} из {len(pairs)} · весь прогон {wall} мс.", "",
             f"База `{cfg['agents']['base'][:12]}` · кандидат `{cfg['agents']['candidate'][:12]}`.", ""]
    if "ci" in s:
        low, high = s["ci"]
        lines += [f"Изменение доли успехов {s['delta']*100:+.2f} п.п. "
                  f"Доверительный интервал {100*(1-cfg['alpha']):g} % от {low*100:+.2f} до {high*100:+.2f} п.п. "
                  f"Граница неухудшения {cfg['margin']*100:g} п.п. "
                  f"Знаковый тест p = {s['sign_p']:.5g}.", ""]
    else:
        lines += ["Есть недействительные пары. Доверительный интервал не рассчитывался. "
                  "Таблица учитывает только пригодные пары.", ""]
    lines += ["| Метрика | База | Кандидат | Изменение |", "|---|---:|---:|---:|"]
    for key, title in {"successes": "Успехи", **METRICS}.items():
        a, b = [s[key][side] if key == "successes" else s["cost"][side][key] for side in SIDES]
        lines.append(f"| {title} | {a} | {b} | {b-a:+d} |")
    failures = ", ".join(f"`{code}`" for code in s["new_failures"]) or "нет"
    lines += ["", f"Новые типы сбоев у кандидата — {failures}.", ""]
    groups = {"Расхождения": [], "Общие ошибки": [], "Недействительные пары": []}
    for i, pair in enumerate(pairs):
        a, b = (pair["runs"][side] for side in SIDES)
        if not (a["valid"] and b["valid"]):
            section = "Недействительные пары"
        elif a["failure"] != b["failure"]:
            section = "Расхождения"
        elif a["success"]:
            continue
        else:
            section = "Общие ошибки"
        row = [f"`{pair['plan']['case']}`", str(pair["plan"]["seed"])]
        for side in SIDES:
            run = pair["runs"][side]
            filename = "trajectory.json" if run["valid"] else "run.json"
            row.append(f"[{run['failure'] or 'успех'}]({i:04d}-{side}/{filename})")
        groups[section].append("| " + " | ".join(row) + " |")
    require(len(groups["Расхождения"]) == len(s["differences"]))
    for title, rows in groups.items():
        lines.extend([f"## {title} ({len(rows)})", ""])
        if rows:
            lines += ["| Задача | Seed пары | База | Кандидат |", "|---|---:|---|---|", *rows, ""]
    return "\n".join(lines + ["[Метрики](report.json) · [Условия](config.json)", ""])


def publish(root):
    text = markdown(root)
    with (root / "report.md").open("x", encoding="utf-8", newline="\n") as dest:
        dest.write(text)


def check(root):
    path = root.resolve(strict=True) / "report.md"
    expected = markdown(root).encode("utf-8")
    require(path.resolve(strict=True) == path and path.is_file() and path.stat().st_size == len(expected))
    require(path.read_bytes() == expected)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("directory", type=Path)
    cli.add_argument("--check", action="store_true", help="compare with the existing report without rewriting")
    args = cli.parse_args()
    try:
        if args.check:
            check(args.directory)
        else:
            publish(args.directory)
    except FileExistsError:
        cli.error("report.md already exists. Use --check to verify it.")
    except (OSError, KeyError, TypeError, ValueError, AttributeError, ArithmeticError):
        cli.error("incomplete or inconsistent Harbor run or report")
