"""Audit previously scored *local* trials against the bundles in this checkout."""
import argparse
import hashlib
import json
from pathlib import Path

from arena_packs import VALIDATION, PM_FOLLOWUP, SERVICE_HOLDOUT, summarize, treatment
from pack_tree import fingerprint, source_tree

SUITES = {"validation": VALIDATION, "pm-followup": PM_FOLLOWUP, "service-holdout": SERVICE_HOLDOUT}
ROOT = Path(__file__).resolve().parents[1] / "examples" / "skills"


def audit(reports, trees):
    """Reuse only complete trials with the exact current content in both arms."""
    if not trees:
        raise ValueError("empty pack catalog")
    results, obsolete = {}, []
    for path in reports:
        data = path.read_bytes()
        run = json.loads(data)
        suite = SUITES[run["suite"]]
        rows = run["pairs"]
        names = sorted({row["pack"] for row in rows})
        if not names or not set(names) <= set(suite):
            raise ValueError(f"{path.name}: unknown or empty suite")
        if run["tier"] != "small" or run["cache_prompt"] or run["temperature"] != 0:
            raise ValueError(f"{path.name}: incompatible trial profile")
        computed = summarize(rows, names, suite)
        if computed != run["summary"]:
            raise ValueError(f"{path.name}: summary disagrees with scored rows")
        for name in names:
            trials = [r for r in rows if r["pack"] == name]
            version = trials[0]["on"]["tree_sha256"]
            if version != trees.get(name):
                obsolete.append(dict(pack=name, report=path.name, tree_sha256=version))
                continue
            if name in results:
                raise ValueError(f"{name}: multiple current results")
            for row in trials:
                if row["first"] != ("off" if row["case"] % 2 else "on"):
                    raise ValueError(f"{name}: unexpected order")
                for arm in ("off", "on"):
                    item = row[arm]
                    skills = [tuple(s) for s in item["activated"]]
                    if item["tools"] or not treatment(skills, name, arm == "on"):
                        raise ValueError(f"{name}: activation or tool execution")
                    if item["calls"] < 1 or item["cached"] or type(item["ok"]) is not bool:
                        raise ValueError(f"{name}: invalid measurement")
                    if item["ok"] and (item["exit"] or item["status"] != "done"):
                        raise ValueError(f"{name}: invalid success")
            results[name] = dict(report=path.name, report_sha256=hashlib.sha256(data).hexdigest(),
                                 tree_sha256=version, agent_sha256=run["agent_sha256"],
                                 model=run["model"], suite=run["suite"], thinking=run["thinking"],
                                 **computed[name])
    missing = sorted(trees.keys() - results.keys())
    return dict(scope="Scored local argument selection only. Different binary versions and reasoning settings. No model replay or service execution.",
                packs=results, missing=missing, superseded=obsolete,
                passes=not missing and all(r["passes"] for r in results.values()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reports", type=Path, nargs="+")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    trees = {p.parent.name: fingerprint(source_tree(p.parent)) for p in ROOT.glob("*/SKILL.md")}
    result = audit(args.reports, trees)
    with args.out.open("x", encoding="utf-8") as file:
        json.dump(result, file, indent=2, sort_keys=True)
        file.write("\n")
    print("Covered", len(result["packs"]), "missing", result["missing"], "passes", result["passes"])
    return 0 if result["passes"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
