-- The envelope contains the already masked request and its original session.
CREATE TABLE IF NOT EXISTS memory_outbox (
    id INTEGER PRIMARY KEY,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    scope TEXT NOT NULL,
    idem_key TEXT NOT NULL UNIQUE,
    request BLOB NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','sent','failed','dropped')),
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    sent_at TEXT,
    receipt BLOB
);
CREATE INDEX IF NOT EXISTS memory_outbox_pending ON memory_outbox(scope, state, id);
