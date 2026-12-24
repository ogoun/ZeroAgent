"""Loopback-only test application and maintenance commands for its private copy."""
import http.client
import os
import sqlite3
import sys
import time
from contextlib import closing
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

os.chdir(Path(__file__).parent)
offline = Path("maintenance")


def read(name):
    with closing(sqlite3.connect(f"file:{name}?mode=ro", uri=True)) as db:
        version = db.execute("PRAGMA user_version").fetchone()[0]
        rows = db.execute("SELECT value FROM items ORDER BY id").fetchall()
    return f"{version}:".encode() + b",".join(row[0].encode() for row in rows)


def copy_db(src, dst):
    with closing(sqlite3.connect(f"file:{src}?mode=ro", uri=True)) as db:
        with closing(sqlite3.connect(dst)) as out:
            db.backup(out)


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        status, data = (503, b"offline") if offline.exists() else (200, read("app.db"))
        self.send_response(status)
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


def fetch():
    with closing(http.client.HTTPConnection("127.0.0.1", int(Path("port").read_text()), timeout=3)) as c:
        c.request("GET", "/")
        res = c.getresponse()
        return res.status, res.read()


action = sys.argv[1]
if action == "serve":
    with closing(sqlite3.connect("app.db")) as db:
        db.executescript("""
            PRAGMA user_version = 1;
            CREATE TABLE items(id INTEGER PRIMARY KEY, value TEXT NOT NULL);
            INSERT INTO items VALUES (1, 'first'), (2, 'second');
        """)
    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        Path("port.tmp").write_text(str(server.server_port))
        Path("port.tmp").rename("port")
        server.serve_forever()
elif action == "backup":
    copy_db("app.db", "copy.db")
elif action == "precheck":
    sys.exit(not (Path("copy.db").is_file() and read("copy.db") == b"1:first,second"
                  and fetch() == (200, b"1:first,second")))
elif action in ("migrate", "migrate-broken"):
    offline.touch()
    with closing(sqlite3.connect("app.db")) as db:
        db.executescript("ALTER TABLE items ADD COLUMN note TEXT; PRAGMA user_version = 2;")
        if action == "migrate-broken":
            db.execute("DELETE FROM items WHERE id = 2")
        db.commit()
    if action == "migrate-broken":
        Path("changed").touch()
        for _ in range(500):
            if Path("release").exists():
                break
            time.sleep(0.02)
        else:
            sys.exit(1)
    offline.unlink()
elif action == "rollback":
    offline.touch()
    copy_db("copy.db", "app.db")
    offline.unlink()
elif action == "baseline":
    sys.exit(fetch() != (200, b"1:first,second"))
elif action == "unavailable":
    sys.exit(fetch() != (503, b"offline") or read("app.db") != b"2:first")
elif action == "healthy":
    response = fetch()
    if response == (200, b"2:first"):
        Path("wrong-data").touch()
    sys.exit(response != (200, b"2:first,second"))
else:
    sys.exit(2)
