"""Local event pilot. Only trusted fixture code supplies identity and the project grant.

The receiver never handles webhooks, executes issue text or sends replies. The injected
writer must implement durable idempotency, including after a lost response.
"""
from contextlib import closing
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re
import sqlite3
import uuid


@dataclass(frozen=True)
class Event:
    solution: uuid.UUID  # Captured by the trusted receiver, never taken from issue text.
    repository: int
    thread: int
    actor: int
    number: int  # Monotonic sequence assigned by the trusted source, per thread.
    text: str


@dataclass(frozen=True)
class Grant:
    solution: uuid.UUID
    repository: int
    actor: int


def allowed(grant, event):
    return (isinstance(grant, Grant) and isinstance(grant.solution, uuid.UUID)
            and all(type(n) is int and 0 < n < 2**63 for n in
                    (grant.repository, grant.actor, event.repository, event.actor, event.thread, event.number))
            and event.solution == grant.solution
            and event.repository == grant.repository and event.actor == grant.actor
            and type(event.text) is str and 0 < len(event.text.encode()) <= 8192)


def stage(db, scope, event, digest):
    db.execute("""CREATE TABLE IF NOT EXISTS inbox (
        scope TEXT NOT NULL, seq INTEGER NOT NULL, digest TEXT NOT NULL,
        task TEXT, draft TEXT, PRIMARY KEY(scope, seq))""")
    with db:
        db.execute("BEGIN IMMEDIATE")
        row = db.execute("SELECT seq, digest, task FROM inbox WHERE scope=? ORDER BY seq DESC LIMIT 1",
                         (scope,)).fetchone()
        if row:
            seq, previous, task = row
            if seq > event.number:
                return "stale"
            if seq == event.number:
                if previous != digest:
                    return "conflict"
                return "duplicate" if task else "pending"
            if not task:
                return "busy"
        db.execute("INSERT INTO inbox(scope, seq, digest) VALUES(?,?,?)", (scope, event.number, digest))
    return "pending"


def receive(path: Path, event: Event, current_grant, write):
    """Stage before writing. Retrying pending work reconstructs the same key and payload."""
    grant = current_grant()
    if not allowed(grant, event):
        return "denied"
    scope = f"fixture/{grant.solution}/{event.repository}/{event.thread}"
    digest = hashlib.sha256(json.dumps([event.actor, event.text]).encode()).hexdigest()
    key = hashlib.sha256(f"{scope}/{event.number}".encode()).hexdigest()
    with closing(sqlite3.connect(path, timeout=5)) as db:
        state = stage(db, scope, event, digest)
        if state != "pending":
            return state
        if current_grant() != grant:
            return "denied"
        # Issue text is untrusted. Keep a fingerprint and a locator, never executable instructions.
        title = f"Preview repository {event.repository}, discussion {event.thread}, event {event.number}"
        body = f"Read-only fixture. Scope {scope}. Content digest {digest}."
        task = write(str(grant.solution), key, dict(kind="task", title=title, body=body,
                                                    data={"priority": "normal"}))
        if current_grant() != grant:
            return "denied"
        if (not isinstance(task, dict) or task.get("kind") != "task" or task.get("title") != title
                or task.get("body") != body or task.get("deleted_at") is not None
                or not isinstance(task.get("id"), str)
                or not re.fullmatch(r"[0-7][0-9A-HJKMNP-TV-Z]{25}", task["id"])):
            return "conflict"
        with db:
            db.execute("BEGIN IMMEDIATE")
            if current_grant() != grant:
                return "denied"
            updated = db.execute("""UPDATE inbox SET task=?, draft=?
                WHERE scope=? AND seq=? AND digest=? AND task IS NULL""",
                (task["id"], f"Task k:{task['id']} received for review.", scope, event.number, digest))
            if updated.rowcount:
                return "drafted"
            stored, = db.execute("SELECT task FROM inbox WHERE scope=? AND seq=?", (scope, event.number)).fetchone()
            return "duplicate" if stored == task["id"] else "conflict"
