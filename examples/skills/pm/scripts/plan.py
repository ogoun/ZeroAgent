"""Read a local dependency graph from stdin. Emit estimates in working days."""
import argparse
from graphlib import CycleError, TopologicalSorter
import json
import re
import sys

LIMIT = 256 * 1024
ID = re.compile(r"[A-Za-z][A-Za-z0-9_-]{0,47}")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique(items):
    obj = dict(items)
    require(len(obj) == len(items), "duplicate field")
    return obj


def parse(data):
    require(len(data) <= LIMIT, "input exceeds 256 KiB")
    tasks = json.loads(data.decode("utf-8-sig"), object_pairs_hook=unique)
    require(type(tasks) is list and 1 <= len(tasks) <= 512, "expected 1 to 512 tasks")
    deps, days = {}, {}
    for task in tasks:
        require(type(task) is dict and set(task) == {"id", "after", "remaining"}, "invalid fields")
        key, after, duration = task["id"], task["after"], task["remaining"]
        require(type(key) is str and ID.fullmatch(key) and key not in deps, "invalid or repeated task")
        require(type(duration) is int and 0 <= duration <= 10000, "invalid remaining days")
        require(type(after) is list and len(after) <= 64
                and all(type(p) is str and ID.fullmatch(p) for p in after)
                and len(set(after)) == len(after), "invalid dependencies")
        days[key], deps[key] = duration, sorted(after)

    for key, parents in deps.items():
        require(all(p in days for p in parents), "unknown dependency")
        require(days[key] or not any(days[p] for p in parents), "finished task has unfinished dependency")
    try:
        order = list(TopologicalSorter(deps).static_order())
    except CycleError:
        raise ValueError("dependency cycle") from None
    return order, deps, days


def schedule(order, deps, days):
    finish, parent = {}, {}
    for key in order:
        pending = (p for p in deps[key] if days[p])
        prior = min(pending, key=lambda p: (-finish[p], p), default=None)
        parent[key] = prior
        finish[key] = finish.get(prior, 0) + days[key]
    return finish, parent


def estimate(data, action, *, goal=None, task=None, extra=None):
    order, deps, days = parse(data)
    finish, parent = schedule(order, deps, days)
    duration = max(finish.values())
    if action == "overview":
        return dict(total=len(days), done=sum(v == 0 for v in days.values()), days=duration,
                    ready=sorted(k for k in order if days[k] and not parent[k]))
    if action == "path":
        require(goal in days, "unknown goal")
        key, path = goal, []
        while key and days[key]:
            path.append(key)
            key = parent[key]
        return dict(goal=goal, days=finish[goal], path=path[::-1])
    require(action == "delay" and days.get(task), "expected an unfinished task")
    require(type(extra) is int and 1 <= extra <= 10000, "invalid delay")
    days[task] += extra
    later, _ = schedule(order, deps, days)
    revised = max(later.values())
    return dict(task=task, extra=extra, before=duration, after=revised, slip=revised-duration,
                affected=sorted(k for k in order if later[k] > finish[k]))


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    actions.add_parser("overview", allow_abbrev=False)
    path = actions.add_parser("path", allow_abbrev=False)
    path.add_argument("--goal", required=True)
    delay = actions.add_parser("delay", allow_abbrev=False)
    delay.add_argument("--task", required=True)
    delay.add_argument("--days", dest="extra", type=int, required=True)
    args = parser.parse_args()
    try:
        print(json.dumps(estimate(sys.stdin.buffer.read(LIMIT+1), **vars(args)), sort_keys=True))
    except (OSError, ValueError, RecursionError):
        parser.exit(2, "Invalid project plan, task selection or duration.\n")


if __name__ == "__main__":
    main()
