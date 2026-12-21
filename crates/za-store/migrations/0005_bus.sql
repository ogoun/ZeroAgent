-- Состав получателей фиксируется в транзакции отправителя.
CREATE TABLE IF NOT EXISTS bus_subscriptions (
    swarm_id BLOB NOT NULL REFERENCES runs(id),
    topic TEXT NOT NULL,
    recipient BLOB NOT NULL REFERENCES runs(id),
    PRIMARY KEY (swarm_id, topic, recipient)
) STRICT;

CREATE TABLE IF NOT EXISTS bus_messages (
    seq INTEGER PRIMARY KEY REFERENCES events(seq),
    swarm_id BLOB NOT NULL REFERENCES runs(id),
    from_run BLOB NOT NULL REFERENCES runs(id),
    to_run BLOB REFERENCES runs(id),
    topic TEXT,
    kind TEXT NOT NULL,
    payload TEXT NOT NULL,
    tainted INTEGER NOT NULL CHECK(tainted=1),
    created_at INTEGER NOT NULL,
    idempotency_key TEXT NOT NULL,
    UNIQUE(from_run,idempotency_key),
    CHECK((to_run IS NULL) != (topic IS NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS bus_limit ON bus_messages(from_run,created_at);

CREATE TABLE IF NOT EXISTS bus_delivery (
    seq INTEGER NOT NULL REFERENCES bus_messages(seq),
    recipient BLOB NOT NULL REFERENCES runs(id),
    ack_seq INTEGER REFERENCES events(seq),
    PRIMARY KEY (seq,recipient)
) STRICT;
CREATE INDEX IF NOT EXISTS bus_pending ON bus_delivery(recipient,seq) WHERE ack_seq IS NULL;

-- Единица работы из адресного предложения. Из шины попадает только в draft.
CREATE TABLE IF NOT EXISTS work_items (
    id INTEGER PRIMARY KEY REFERENCES bus_messages(seq),
    owner BLOB NOT NULL REFERENCES runs(id),
    state TEXT NOT NULL CHECK(state IN ('draft','ready','running','done')),
    version INTEGER NOT NULL DEFAULT 1,
    lease_owner BLOB REFERENCES runs(id),
    lease_epoch INTEGER NOT NULL DEFAULT 0,
    lease_expires INTEGER
) STRICT;
CREATE INDEX IF NOT EXISTS work_pending ON work_items(owner,state,id);
CREATE INDEX IF NOT EXISTS work_active ON work_items(lease_owner,lease_expires) WHERE state='running';

CREATE TABLE IF NOT EXISTS work_deps (
    item INTEGER NOT NULL REFERENCES work_items(id),
    prerequisite INTEGER NOT NULL REFERENCES work_items(id),
    CHECK(item!=prerequisite),
    PRIMARY KEY (item, prerequisite)
) STRICT;

CREATE TABLE IF NOT EXISTS work_scope (
    item INTEGER NOT NULL REFERENCES work_items(id),
    path TEXT NOT NULL,
    writable INTEGER NOT NULL CHECK(writable IN (0,1)),
    PRIMARY KEY (item,path)
) STRICT;
