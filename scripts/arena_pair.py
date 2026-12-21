"""Paired, fixed-horizon evaluation. One observation per task, not per model call."""
from collections import defaultdict
import math
import random
from statistics import fmean

from arena_metrics import count, require

SIDES = ("base", "candidate")
COSTS = ("input", "output", "cached", "fresh", "elapsed_ms")
DRAWS = 10_000


def schedule(cases, repeats, seed):
    """Same fixture and inference seed within each pair. Randomize both orders."""
    require(type(seed) is int and 0 <= seed < 2**63)
    require(type(repeats) is int and 1 <= repeats <= 100)
    require(bool(cases) and len(cases) == len(set(cases)))
    rng = random.Random(seed)
    tasks = list(cases) * repeats
    rng.shuffle(tasks)
    seeds = rng.sample(range(1, 2**31), len(tasks))
    return [dict(case=name, seed=s, order=rng.sample(SIDES, 2)) for name, s in zip(tasks, seeds)]


def iqm(values):
    """Average of the central half with fractional weights at the boundaries."""
    a = len(values) / 4
    return sum(x * max(0, min(i + 1, 3 * a) - max(i, a))
               for i, x in enumerate(sorted(values))) / (2 * a)


def bootstrap(groups, alpha, seed):
    # Stratum sizes and pairings remain fixed. Resample task means, never attempts.
    rng = random.Random(seed)
    n = sum(map(len, groups))
    sample = sorted(sum(sum(rng.choices(g, k=len(g))) for g in groups) / n
                    for _ in range(DRAWS))
    trim = math.floor(DRAWS * alpha / 2)
    return [sample[trim], sample[-1 - trim]]


def sign_test(deltas):
    """Exact two-sided paired sign test. Ties carry no evidence of a difference."""
    up = sum(x > 0 for x in deltas)
    down = sum(x < 0 for x in deltas)
    n = up + down
    return min(1.0, 2 * sum(math.comb(n, i) for i in range(min(up, down) + 1)) / (1 << n))


def summarize(config, pairs):
    """Reject partial, substituted or unpaired data. Never score an invalid result as zero."""
    strata = config["strata"]
    plan = schedule(sorted(strata), config["k"], config["seed"])
    alpha, margin = config["alpha"], config["margin"]
    require(0 < alpha < 1 and 0 <= margin < 1 and len(plan) == len(pairs))
    require(config["aa"] == (config["agents"]["base"] == config["agents"]["candidate"]))
    by_task = defaultdict(list)
    differences, invalid = [], []
    failures = {s: set() for s in SIDES}
    costs = {s: dict.fromkeys(COSTS, 0) for s in SIDES}
    successes = dict.fromkeys(SIDES, 0)
    for i, (spec, pair) in enumerate(zip(plan, pairs)):
        require(pair["plan"] == spec and set(pair["runs"]) == set(SIDES))
        results = pair["runs"]
        for side, run in results.items():
            require(run["agent"] == config["agents"][side])
            require(type(run["valid"]) is bool)
            if run["valid"]:
                require(type(run["success"]) is bool)
                require(run["success"] == (run["failure"] is None))
            else:
                require(run["success"] is None and bool(run["failure"]))
            if run["failure"]:
                failures[side].add(run["failure"])
        if any(not x["valid"] for x in results.values()):
            invalid.append(i)
            continue
        scores = [results[s]["success"] for s in SIDES]
        by_task[spec["case"]].append(scores)
        for side, run in results.items():
            successes[side] += int(run["success"])
            for name in COSTS:
                costs[side][name] += count(run[name])
            require(run["input"] - run["cached"] == run["fresh"])
        if scores[0] != scores[1] or results["base"]["failure"] != results["candidate"]["failure"]:
            differences.append(dict(case=spec["case"], seed=spec["seed"],
                                    **{s: f"{i:04d}-{s}/trajectory.json" for s in SIDES}))
    extra = sorted(failures["candidate"] - failures["base"])
    out = dict(pairs=len(plan), invalid_pairs=invalid, invalid_rate=len(invalid) / len(plan),
               verdict="undecided", differences=differences, new_failures=extra,
               cost=costs, cost_delta={k: costs["candidate"][k] - costs["base"][k] for k in COSTS},
               successes=successes, cost_per_success={
                   s: {k: v / successes[s] for k, v in costs[s].items()} if successes[s] else None
                   for s in SIDES})
    if invalid:
        return out  # The local suite has a strict zero-invalid gate.
    means = {case: [fmean(values) for values in zip(*rows)] for case, rows in by_task.items()}
    groups = defaultdict(list)
    for case, (a, b) in means.items():
        groups[strata[case]].append(b - a)
    ds = [x for group in groups.values() for x in group]
    ci = bootstrap(list(groups.values()), alpha, config["seed"])
    p = sign_test(ds)
    out.update(tasks=len(ds), delta=fmean(ds), ci=ci, draws=DRAWS, sign_p=p,
               task_scores=means, iqm_delta=iqm(ds),
               probability_improved=fmean(1 if d > 0 else .5 if d == 0 else 0 for d in ds))
    if config["aa"]:
        out["verdict"] = "aa_difference" if p < alpha or ci[0] > 0 or ci[1] < 0 else "aa_no_signal"
    elif ci[1] < -margin:
        out["verdict"] = "reject"
    elif ci[0] >= -margin and not extra and any(ds):
        out["verdict"] = "non_inferior"
    return out
