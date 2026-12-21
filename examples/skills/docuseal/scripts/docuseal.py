"""Local draft validation and interactive DocuSeal operations for existing templates."""
import argparse
from getpass import getpass, GetPassWarning
import http.client
import json
from pathlib import Path
import re
import sys
import warnings

HOST = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}")
LABEL = re.compile(r"[\w .()+/-]{1,100}")
LOCAL = re.compile(r"[A-Za-z0-9_+-]+(?:\.[A-Za-z0-9_+-]+)*")
LIMIT = 2 * 1024 * 1024


def require(ok):
    if not ok:
        raise ValueError("invalid input or unconfirmed service response")


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs))
    return obj


def read_draft(path):
    require(not path.is_symlink() and path.is_file() and path.suffix == ".json")
    with path.open("rb") as stream:
        raw = stream.read(16385)
    require(len(raw) <= 16384)
    return json.loads(raw.decode("utf-8"), object_pairs_hook=unique)


def label(s):
    require(isinstance(s, str) and LABEL.fullmatch(s) and s == s.strip() and s)
    return s


def validate(data):
    require(isinstance(data, dict) and set(data) == {"template_id", "submitters"})
    uid, rows = data["template_id"], data["submitters"]
    require(type(uid) is int and 0 < uid < 2**53 and isinstance(rows, list) and 1 <= len(rows) <= 10)
    roles, emails = set(), set()
    for row in rows:
        require(isinstance(row, dict) and set(row) == {"role", "email"})
        role = label(row["role"]).casefold()
        address = row["email"]
        require(isinstance(address, str) and len(address) <= 254)
        user, _, host = address.partition("@")
        require(len(user) <= 64 and LOCAL.fullmatch(user) and HOST.fullmatch(host))
        require(role not in roles and address.lower() not in emails)
        roles.add(role)
        emails.add(address.lower())


def remote(host, key):
    require(len(host) <= 253 and HOST.fullmatch(host))
    require(re.fullmatch(r"[!-~]{1,2048}", key))

    def request(method, path, body=None):
        require((method == "GET" and re.fullmatch(r"/templates/[1-9][0-9]*", path))
                or (method == "POST" and path == "/submissions"))
        connection = http.client.HTTPSConnection(host, timeout=20)
        try:
            headers = {"X-Auth-Token": key, "Content-Type": "application/json", "Accept": "application/json"}
            connection.request(method, path, None if body is None else json.dumps(body).encode(), headers)
            reply = connection.getresponse()
            require(reply.status == 200 and reply.headers.get_content_type() == "application/json")
            raw = reply.read(LIMIT + 1)
            require(len(raw) <= LIMIT)
            return json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
        finally:
            connection.close()
    return request


def perform(action, host, data, request, ask):
    validate(data)
    uid, rows = data["template_id"], data["submitters"]
    preview = {"template_id": uid, "recipients": len(rows)}
    if action == "preview":
        return preview
    require(action in ("inspect", "send_documents") and len(host) <= 253 and HOST.fullmatch(host))
    template = request("GET", f"/templates/{uid}")
    require(isinstance(template, dict) and type(template.get("id")) is int and template["id"] == uid)
    title = label(template.get("name"))
    parties = template.get("submitters")
    require(isinstance(parties, list) and len(parties) == len(rows))
    for party, row in zip(parties, rows):
        require(isinstance(party, dict) and party.get("name") == row["role"])
        require(not party.get("email") and not party.get("phone"))
    if action == "inspect":
        return {**preview, "roles_match": True}
    body = {"template_id": uid, "submitters": [dict(row) for row in rows],
            "send_email": True, "send_sms": False, "order": "preserved"}
    lines = [f"DocuSeal / {host} / template #{uid} / {title}", "E-mail recipients in signing order:"]
    for index, row in enumerate(body["submitters"], 1):
        lines.append(f"{index}. {row['role']} <{row['email']}>")
    if ask("\n".join(lines) + "\nSend signature requests by email? [y/N] ").strip().lower() != "y":
        return {"cancelled": True}
    # Exactly one attempt. A timeout does not imply the server rejected the submission.
    result = request("POST", "/submissions", body)
    require(isinstance(result, list) and len(result) == len(rows))
    sid = result[0]["submission_id"]
    require(type(sid) is int and 0 < sid < 2**53)
    require(all(r["submission_id"] == sid for r in result))
    require({(r["role"], r["email"].lower()) for r in result}
            == {(r["role"], r["email"].lower()) for r in body["submitters"]})
    return {"submission_id": sid, "recipients": len(result)}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("draft", type=Path)
    parser.add_argument("--action", choices=("preview", "inspect", "send_documents"), default="preview")
    args = parser.parse_args(argv)
    warnings.simplefilter("error", GetPassWarning)
    try:
        data = read_draft(args.draft)
        validate(data)
        host, request = "", None
        if args.action != "preview":
            require(all(stream.isatty() for stream in (sys.stdin, sys.stdout, sys.stderr)))
            host = input("DocuSeal API host (DNS name only): ").strip().lower()
            require(len(host) <= 253 and HOST.fullmatch(host))
            if input(f"Connect to {host} for {args.action}? [y/N] ").strip().lower() != "y":
                return 1
            request = remote(host, getpass("DocuSeal API key: "))
        result = perform(args.action, host, data, request, input)
        print(json.dumps(result, sort_keys=True))
        return 1 if result.get("cancelled") else 0
    except (Exception, KeyboardInterrupt):
        print("Check draft, terminal and template. No confirmed result. Check DocuSeal before any retry.",
              file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
