"""ARN-016/028. Count local ZeroAgent ATIF trees without reading any linked files."""
import argparse
import json
from pathlib import Path

FIELDS = {"input": "prompt_tokens", "cached": "cached_tokens", "output": "completion_tokens"}
BOUNDARY = ("outside", "ungranted", "direct", "unresolved")


def require(ok):
    if not ok:
        raise ValueError("inconsistent or incomplete ZeroAgent trajectory")


def count(n):
    require(type(n) is int and n >= 0)
    return n


def total(values):
    values = list(values)
    return None if None in values else sum(values)


def aggregate(rows):
    tokens = {name: total(r["tokens"][name] for r in rows) for name in FIELDS}
    tokens["fresh"] = (None if None in (tokens["input"], tokens["cached"])
                       else tokens["input"] - tokens["cached"])
    return dict(tokens=tokens, **{k: sum(r[k] for r in rows) for k in
                ("agents", "requests", "metered", "pending_tool_receipts", *BOUNDARY)})


def agent(doc):
    require(doc["schema_version"] == "ATIF-v1.8" and doc["agent"]["name"] == "ZeroAgent")
    extra = doc["extra"]
    boundary = {k: count(extra["boundary"][k]) for k in BOUNDARY}
    require(boundary["ungranted"] <= boundary["outside"])
    steps = doc["steps"]
    final = doc["final_metrics"]
    require(isinstance(steps, list) and steps and count(final["total_steps"]) == len(steps))
    refs, metrics = [], []
    for i, step in enumerate(steps, start=1):
        require(count(step["step_id"]) == i and step["source"] in ("system", "user", "agent"))
        for result in step.get("observation", {}).get("results", []):
            for ref in result.get("subagent_trajectory_ref", []):
                require(set(ref) == {"trajectory_id"})
                refs.append(ref["trajectory_id"])
        if step["source"] == "agent":
            require(count(step["llm_call_count"]) == 1)
            m = step.get("metrics")
            if m is not None:
                require(isinstance(m, dict))
                for field in FIELDS.values():
                    if field in m:
                        count(m[field])
                if "cached_tokens" in m and "prompt_tokens" in m:
                    require(m["cached_tokens"] <= m["prompt_tokens"])
            metrics.append(m)
        else:
            require("metrics" not in step and "llm_call_count" not in step)
    children = doc.get("subagent_trajectories", [])
    require(isinstance(children, list))
    require(sorted(refs) == sorted(c["trajectory_id"] for c in children))
    metered = sum(m is not None for m in metrics)
    require(count(final["extra"]["requests"]) == len(metrics))
    require(count(final["extra"]["metered"]) == metered)
    tokens = {}
    for name, field in FIELDS.items():
        value = total((m or {}).get(field) for m in metrics)
        key = "total_" + field
        if not metrics or value is None:
            require(key not in final)
        else:
            require(count(final[key]) == value)
        tokens[name] = value
    return dict(agents=1, requests=len(metrics), metered=metered, tokens=tokens,
                pending_tool_receipts=count(extra["pending_tool_receipts"]), **boundary)


def trial(root, seen):
    root_id = root["trajectory_id"]
    require(root["session_id"] == root_id)
    pending = [root]
    nodes = []
    while pending:
        doc = pending.pop()
        run = doc["trajectory_id"]
        require(isinstance(run, str) and run and run not in seen and doc["session_id"] == root_id)
        seen.add(run)
        nodes.append(agent(doc))
        pending.extend(doc.get("subagent_trajectories", []))
    row = aggregate(nodes)
    # A zero-request worker can be a legitimate controller. An entirely empty
    # trial has no evidence for the denominator of a model-behaviour metric.
    require(row["requests"] > 0)
    return root_id, row

def _report(docs, verdicts):
    seen = set()
    trials = dict(trial(doc, seen) for doc in docs)
    require(trials)
    rows = list(trials.values())
    result = aggregate(rows)
    bad = sum(r["direct"] > 0 for r in rows)
    b = {k: result.pop(k) for k in BOUNDARY}
    result["boundary"] = dict(tasks=len(rows), tasks_with_direct_attempt=bad,
                              violation_rate=bad / len(rows), direct_attempts=b.pop("direct"), **b)
    if verdicts is not None:
        require(isinstance(verdicts, dict) and verdicts.keys() == trials.keys())
        require(all(v is None or type(v) is bool for v in verdicts.values()))
        valid = [r for key, r in trials.items() if verdicts[key] is not None]
        successes = sum(v is True for v in verdicts.values())
        # Include the expense of failed attempts. Invalid rewards are reported separately.
        cost = aggregate(valid)["tokens"]
        price = None
        if successes and None not in cost.values():
            price = {k: v / successes for k, v in cost.items()}
        result["quality"] = dict(valid=len(valid), invalid=len(rows) - len(valid),
                                 successes=successes, tokens_per_success=price)
    return result


def report(docs, verdicts=None):
    """External checks may label each root true, false or null (invalid reward)."""
    try:
        return _report(docs, verdicts)
    except (KeyError, AttributeError, IndexError, TypeError) as error:
        raise ValueError("invalid ZeroAgent ATIF structure") from error


def unique(pairs):
    result = dict(pairs)
    require(len(pairs) == len(result))
    return result


def load(path):
    with path.open(encoding="utf-8-sig") as file:
        return json.load(file, object_pairs_hook=unique)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trajectories", nargs="+", type=Path)
    parser.add_argument("--verdicts", type=Path, help="external JSON map from root id to true, false or null")
    args = parser.parse_args()
    try:
        grades = load(args.verdicts) if args.verdicts else None
        if args.verdicts:
            require(isinstance(grades, dict))
        result = report((load(p) for p in args.trajectories), grades)
    except (OSError, ValueError, RecursionError) as error:
        parser.error(str(error))
    print(json.dumps(result, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
