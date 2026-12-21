"""Compare anonymized ledger and statement exports using signed integer amounts."""
import argparse
from collections import defaultdict
import json
import re
import sys


def unique_fields(pairs):
    data = dict(pairs)
    if len(data) != len(pairs):
        raise ValueError
    return data


def load():
    raw = sys.stdin.buffer.read(1_048_577)
    if len(raw) > 1_048_576:
        raise ValueError
    return json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique_fields)


def group(rows):
    if not isinstance(rows, list) or len(rows) > 5000:
        raise ValueError
    result = defaultdict(list)
    for row in rows:
        if not isinstance(row, list) or len(row) != 3:
            raise ValueError
        ref, currency, amount = row
        if not isinstance(ref, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]{0,47}", ref):
            raise ValueError
        if not isinstance(currency, str) or not re.fullmatch(r"[A-Z]{3}", currency):
            raise ValueError
        if type(amount) is not int or abs(amount) > 10**15:
            raise ValueError
        result[currency, ref].append(amount)
    return result


def compare(ledger, statement):
    issues = []
    for key in sorted(ledger.keys() | statement.keys()):
        left, right = ledger.get(key, []), statement.get(key, [])
        if len(left) > 1 or len(right) > 1:
            issue = "duplicate"
        elif not left:
            issue = "missing_ledger"
        elif not right:
            issue = "missing_statement"
        elif left != right:
            issue = "amount"
        else:
            continue
        issues.append(dict(currency=key[0], ref=key[1], issue=issue, ledger=left, statement=right))
    return issues


def report(data, args):
    if not isinstance(data, dict) or set(data) != {"ledger", "statement"}:
        raise ValueError
    groups = {name: group(rows) for name, rows in data.items()}
    if not any(groups.values()):
        raise ValueError
    if args.action == "duplicates":
        return [dict(currency=c, ref=r, count=len(values))
                for (c, r), values in sorted(groups[args.source].items()) if len(values) > 1]
    if args.action == "compare":
        return compare(**groups)
    if not any(c == args.currency for source in groups.values() for c, _ in source):
        raise ValueError
    totals = {name: sum(sum(v) for (c, _), v in source.items() if c == args.currency)
              for name, source in groups.items()}
    return dict(currency=args.currency, delta=totals["ledger"] - totals["statement"], **totals)


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("compare")
    sub.add_parser("totals", allow_abbrev=False).add_argument("--currency", required=True)
    sub.add_parser("duplicates", allow_abbrev=False).add_argument(
        "--source", choices=("ledger", "statement"), required=True)
    args = parser.parse_args()
    try:
        print(json.dumps(report(load(), args)))
    except (ValueError, RecursionError):
        parser.exit(2, "Check ledger, statement, currency and integer amounts. Max 5000 rows per source and 1 MiB.\n")


if __name__ == "__main__":
    main()
