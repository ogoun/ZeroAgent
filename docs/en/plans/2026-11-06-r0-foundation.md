# R0 Basis: implementation plan

[Documentation](../../README.md) · **English** · [Русский](../../plans/2026-11-06-r0-foundation.md)

> **For executor agents:** MANDATORY SUB-SKILL: superpowers:subagent-driven-development (recommended) or superpowers:executing-plans, task by task. Steps are tracked with checkboxes (`- [ ]`).

**Goal:** journal and effects on SQLite, write and replay of an artificial run on Windows and Linux that survive `kill -9`, plus llama.cpp and ZeroAIMemory probes.

**Architecture:** Cargo workspace. `za-protocol` provides types, `za-store` provides SQLite with a single writer thread, `za-core` provides the intent→receipt effects protocol and recovery, `za-llm` and `za-memory` provide external system verification, the `zero-agent` binary assembles this into `doctor`, `demo-run`, `replay`.

**Tech Stack:** Rust 1.99.1 (edition 2024), tokio, rusqlite bundled, serde, jiff, uuid v7, blake3, reqwest + rustls, clap; axum only in R0 tests.

**Spec:** `docs/specs/2026-11-06-zero-agent-tz/`: part 01 (sections 3–6, 9, 10), part 04 (sections 2, 3, 6, 17), part 10 (section 2). Map of all stages: `docs/plans/2026-11-06-roadmap.md`.

## Global Constraints

- Platforms: Windows x64, Linux x64; tests green on both.
- Dependencies are minimal: crates.io only, with pinned versions. `git =`, external `path =`, submodules, other agents' code, and agent frameworks are prohibited (ARC-012, N-13).
- The journal is append-only. At-least-once guarantee per step, exactly-once promise is prohibited (CORE-001).
- SQLite version ≥ 3.51.3 (ARC-031). One writer thread per file, a pool of readers (ARC-030).
- Temporary files only inside the project: tests use `env!("CARGO_TARGET_TMPDIR")`, working files `.tmp/`. System `%TEMP%` and `/tmp` are prohibited (ARC-021).
- `tracing` for logs. Library errors via `thiserror`, no `unwrap` outside tests.
- No outbound telemetry (ARC-043).
- Commit messages in Russian, in `feat(store): …` style, as in ZeroAIMemory.
- The `docs/journal.md` and `CHANGELOG.md` work journals are updated in every task that changes behavior (OPS-021).

## Review Focus

1. **Disk full during journal write:** `append` returns an error, no acknowledged event is lost, the process does not crash. Test in task 3.
2. **Second process on the same project:** the second `open` receives a clear `StoreError::Locked` error rather than data corruption. Test in task 3.
3. **Clock moved backwards:** event ordering is determined by `seq`, not `ts`. Test in task 3.
4. **Path with Cyrillic characters and spaces:** project data is stored in `Рабочий стол/проект 1` on Windows. Test in task 11.
5. **External system returns garbage:** llama.cpp or memory returned HTML, an empty body, or a disconnect. The result is a typed error and `L0`, not a panic. Tests in tasks 8 and 9.

---

## File structure

```text
Cargo.toml                     workspace, общие версии
rust-toolchain.toml            channel = "1.99.1"
deny.toml                      лицензии и источники
.github/workflows/ci.yml       матрица Windows и Linux
xtask/                         cargo xtask policy
crates/za-protocol/src/        ids.rs, event.rs, run.rs, effect.rs, canonical.rs
crates/za-store/src/           lib.rs, writer.rs, migrate.rs, events.rs, blobs.rs, runs.rs, effects.rs
crates/za-store/migrations/    0001_init.sql
crates/za-store/tests/         conformance.rs, crash.rs
crates/za-store/src/bin/       crash_writer.rs  (только для теста)
crates/za-core/src/            lib.rs, runtime.rs, recovery.rs, demo.rs
crates/za-llm/src/             lib.rs, prefix.rs, probe.rs
crates/za-memory/src/          lib.rs, client.rs, level.rs
crates/zero-agent/src/         main.rs, doctor.rs, home.rs
crates/zero-agent/tests/       r0_acceptance.rs
```

The journal is stored in `ZA_HOME/projects/<project_id>/journal.db`, where `ZA_HOME` is an environment variable or `%LOCALAPPDATA%\zero-agent`, `~/.local/share/zero-agent` (ARC-020).

---

### Task 1: Workspace, CI, and dependency policy

**Files:**
- Create: `Cargo.toml`, `rust-toolchain.toml`, `deny.toml`, `.github/workflows/ci.yml`
- Create: `xtask/Cargo.toml`, `xtask/src/main.rs`, `xtask/src/policy.rs`
- Create: empty crates `crates/za-protocol`, `za-store`, `za-core`, `za-llm`, `za-memory`, `zero-agent` with `src/lib.rs` (`main.rs` for `zero-agent`)
- Modify: `.gitignore` (`target`, `.tmp/` already exist).

**Interfaces:**
- Produces: `cargo xtask policy` returning code 0 when the rules are satisfied, and the `check_lock_sources(lock: &str) -> Vec<Violation>`, `check_direction(metadata: &Metadata) -> Vec<Violation>`, `check_core_size(lines: usize, limit: usize) -> Option<Violation>` functions.

- [ ] **Step 1: Install the toolchain**

Run: `winget install Rustlang.Rustup`, then `rustup show` in the repository root. Expected: `1.99.1` is active on `rust-toolchain.toml`. If the channel is missing, use the one in `ZeroAIMemory/rust-toolchain.toml`.

- [ ] **Step 5: Write the failing `xtask/src/policy.rs` tests**

```rust
#[test]
fn git_dependency_is_rejected() {
    let lock = "[[package]]\nname = \"x\"\nversion = \"1.0.0\"\nsource = \"git+https://example.com/x\"\n";
    assert_eq!(check_lock_sources(lock).len(), 1);
}
#[test]
fn crates_io_source_is_allowed() {
    let lock = "[[package]]\nname = \"x\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
    assert!(check_lock_sources(lock).is_empty());
}
#[test]
fn core_over_limit_is_reported() {
    assert!(check_core_size(5001, 5000).is_some());
    assert!(check_core_size(5000, 5000).is_none());
}
```

- [ ] **Step 3: Run: `cargo test -p xtask` — FAIL, functions are not defined**

- [ ] **Step 4: Implement `policy.rs`**

The source in `Cargo.lock` is allowed only if it is missing or starts with `registry+https://github.com/rust-lang/crates.io-index`. Forbidden package names: `rig-core`, `adk-rust`, `autoagents`. Direction: `za-core` does not depend on `za-server`, `za-peer`, `za-browser`, and `za-protocol` does not depend on any `za-*`. The `za-core` limit is stored in `xtask/core-size-limit.txt`, starting at 5000 lines (ARC-011).

- [ ] **Step 5: Run: `cargo test -p xtask && cargo xtask policy` — PASS**

- [ ] **Step 6: Create `.github/workflows/ci.yml`**

`windows-latest`, `ubuntu-latest` matrix: `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`, `cargo xtask policy`, `cargo deny check`.

- [ ] **Step 7: Commit** `chore: workspace, CI и политика зависимостей`

---

### Task 2: Protocol types

**Files:**
- Create: `crates/za-protocol/src/{ids,event,run,effect,canonical}.rs`
- Modify: `crates/za-protocol/src/lib.rs`

**Interfaces:**
- Produces:

```rust
pub struct RunId(pub Uuid); impl RunId { pub fn new() -> Self } // UUIDv7
pub struct EventId(pub Uuid);
#[derive(Copy, Ord)] pub struct Seq(pub u64);
pub struct BlobHash(pub String); // blake3 hex

pub enum Actor { User, Runtime, Model, Tool, Peer }
pub enum RunRole { Top, Orchestrator, Worker }
pub enum RunStatus { Queued, Running, Pausing, Paused, Cancelling, BlockedOnBudget,
                     Done, Partial, Blocked, Failed, Cancelled }
impl RunStatus { pub fn can_transition(self, to: RunStatus) -> bool;
                 pub fn is_terminal(self) -> bool; }

pub enum EffectClass { Pure, ReadOnly, Idempotent, NonIdempotent }
pub struct EffectKey(pub String);
impl EffectKey { pub fn derive(run: RunId, step: u64, effect_seq: u64) -> Self; }

pub enum EventKind { RunCreated, RunStatus, TurnStarted, ModelRequest, ModelUsage,
    ToolStarted, ToolFinished, EffectIntent, EffectReceipt, InterruptOpened,
    InterruptResolved, Unknown(String) }
impl EventKind { pub fn as_str(&self) -> &str; pub fn parse(s: &str) -> Self; }

pub const SCHEMA_V: u16 = 1;
pub struct NewEvent { pub run_id: RunId, pub parent_seq: Option<Seq>, pub actor: Actor,
                      pub kind: EventKind, pub payload: Value, pub tainted: bool }
pub struct Event { pub seq: Seq, pub id: EventId, pub run_id: RunId, pub parent_seq: Option<Seq>,
    pub ts: Timestamp, pub actor: Actor, pub kind: EventKind, pub schema_v: u16,
    pub payload: Value, pub blob_ref: Option<BlobHash>, pub tainted: bool }

pub fn canonical_json(v: &Value) -> String; // ключи отсортированы рекурсивно
```

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn key_is_stable() {
    let r = RunId(Uuid::parse_str("0190b6a0-0000-7000-8000-000000000001").unwrap());
    assert_eq!(EffectKey::derive(r, 2, 3), EffectKey::derive(r, 2, 3));
    assert_ne!(EffectKey::derive(r, 2, 3), EffectKey::derive(r, 2, 4));
}
#[test] fn terminal_status_has_no_exits() {
    assert!(!RunStatus::Cancelled.can_transition(RunStatus::Running));
    assert!(RunStatus::Running.can_transition(RunStatus::Pausing));
    assert!(RunStatus::Paused.can_transition(RunStatus::Running));
}
#[test] fn event_kind_names_are_dotted_and_unknown_survives() {
    assert_eq!(EventKind::ToolStarted.as_str(), "tool.started");
    assert_eq!(EventKind::parse("future.thing"), EventKind::Unknown("future.thing".into()));
}
#[test] fn canonical_sorts_nested_keys() {
    let v = json!({"b":1,"a":{"d":1,"c":2}});
    assert_eq!(canonical_json(&v), r#"{"a":{"c":2,"d":1},"b":1}"#);
}
```

- [ ] **Step 2: Run `cargo test -p za-protocol` — FAIL**

- [ ] **Step 3: Implement the types**

`EffectKey`: `"{run}:{step}:{effect_seq}"`. Transitions follow the schema in section 4.3 of part 01: `queued→running`, `running⇄paused` through `pausing`, `running→cancelling→cancelled`, `running→blocked_on_budget`, from `blocked_on_budget` to `running`, from `running` to the terminal states, `paused→cancelling`. A provider failure leads to `failed`, not to `paused` (this is the R1 cycle rule, not a transition rule).

- [ ] **Step 4: Run `cargo test -p za-protocol` — PASS**

- [ ] **Step 5: Commit** `feat(protocol): идентификаторы, события, статусы, канонический JSON`

---

### Task 3: Journal on SQLite

**Files:**
- Create: `crates/za-store/src/{lib,writer,migrate,events}.rs`, `crates/za-store/migrations/0001_init.sql`
- Test: `crates/za-store/tests/conformance.rs`

**Interfaces:**
- Consumes: the task 2 types.
- Produces:

```rust
pub struct ProjectStore { /* cheap clone */ }
pub enum StoreError { Locked, Full, SqliteTooOld(String), Sqlite(String), Io(String), Closed }
impl ProjectStore {
    pub fn open(dir: &Path) -> Result<Self, StoreError>;
    pub async fn append(&self, e: NewEvent) -> Result<Seq, StoreError>;
    pub async fn append_batch(&self, e: Vec<NewEvent>) -> Result<Vec<Seq>, StoreError>;
    pub async fn read_after(&self, after: Seq, limit: usize) -> Result<Vec<Event>, StoreError>;
    pub async fn read_run(&self, run: RunId, after: Seq, limit: usize) -> Result<Vec<Event>, StoreError>;
    pub fn sqlite_version(&self) -> String;
}
```

The `0001_init.sql` schema covers the `runs`, `events`, `effects`, `interrupts`, `snapshots`, `blobs` tables from section 5.2 of part 01. The remaining tables are added by the migrations of their own stages.

- [ ] **Step 1: Write the failing `conformance.rs` tests**

`fn dir(name) -> PathBuf` helper: `env!("CARGO_TARGET_TMPDIR")/name`, the directory is recreated.

```rust
#[tokio::test] async fn seq_is_monotonic_and_read_after_resumes() {
    let s = open("seq");
    let a = s.append(ev()).await.unwrap(); let b = s.append(ev()).await.unwrap();
    assert!(b > a);
    assert_eq!(s.read_after(a, 10).await.unwrap().len(), 1);
}
#[tokio::test] async fn concurrent_appends_get_unique_seq() { /* 100 задач, все seq различны */ }
#[tokio::test] async fn order_comes_from_seq_not_clock() {
    // Review Focus 3: события с ts в прошлом читаются в порядке seq
}
#[test] fn second_open_is_locked() {
    let d = dir("lock"); let _a = ProjectStore::open(&d).unwrap();
    assert!(matches!(ProjectStore::open(&d), Err(StoreError::Locked)));
}
#[tokio::test] async fn disk_full_is_an_error_not_a_panic() {
    // Review Focus 1: PRAGMA max_page_count задан малым через тестовый хелпер;
    // append большого payload даёт Err(StoreError::Full); ранее подтверждённые события читаются
}
#[test] fn sqlite_version_is_at_least_3_51_3() { /* сравнение кортежей */ }
```

- [ ] **Step 2: Run `cargo test -p za-store` — FAIL**

- [ ] **Step 3: Implement `migrate.rs`**

SQL is embedded via `include_str!`, the version is in `PRAGMA user_version`, and each migration runs in a transaction.

- [ ] **Step 4: Implement `writer.rs`**

One `std::thread`, queue `std::sync::mpsc`, response via `tokio::sync::oneshot`. Group commit: take the first command, then without waiting take everything accumulated, no more than 256, in a single `BEGIN IMMEDIATE` transaction. PRAGMA: `journal_mode=WAL`, `synchronous=FULL`, `foreign_keys=ON`. Readers: four separate connections with `query_only=ON`. `journal.lock` file locking via `std::fs::File::try_lock`.

`synchronous=FULL` was chosen for CORE-005. If the measurement shows noticeable latency, compare it with `NORMAL` and record the result in the work journal.

- [ ] **Step 5: Run `cargo test -p za-store` — PASS**

If `sqlite_version_is_at_least_3_51_3` fails, raise the `rusqlite` version rather than lowering the threshold.

- [ ] **Step 6: Commit** `feat(store): журнал событий, писатель и миграции`

---

### Task 4: `kill -9` resilience

**Files:**
- Create: `crates/za-store/src/bin/crash_writer.rs`
- Test: `crates/za-store/tests/crash.rs`

**Interfaces:**
- Consumes: `ProjectStore::{open, append, read_after}`.
- Produces: `crash_writer <dir>` test binary. It writes events and after each confirmation prints `seq` to stdout with an immediate flush.

- [ ] **Step 1: Write a failing test**

```rust
#[test] fn acknowledged_events_survive_kill() {
    for round in 0..20 {
        let d = dir(&format!("crash{round}"));
        let mut c = spawn_writer(&d);
        let acked = read_seqs_for(&mut c, Duration::from_millis(50 + round * 37));
        c.kill().unwrap(); // TerminateProcess на Windows, SIGKILL на Linux
        c.wait().unwrap();
        let s = ProjectStore::open(&d).unwrap();
        let got = read_all_seqs(&s);
        assert!(acked.iter().all(|q| got.contains(q)), "потеряно подтверждённое событие");
    }
}
```

- [ ] **Step 2: Run `cargo test -p za-store --test crash` — FAIL, no binary**

- [ ] **Step 3: Implement `crash_writer.rs`**

- [ ] **Step 4: Run — PASS, 20 rounds on both OSes**

Opening after a kill must not produce `Locked`: the `File::try_lock` lock is released by the OS when the process dies.

- [ ] **Step 5: Commit** `test(store): подтверждённые события переживают kill -9`

---

### Task 5: Blobs, runs, snapshots

**Files:**
- Create: `crates/za-store/src/{blobs,runs}.rs`
- Modify: `crates/za-store/tests/conformance.rs`, `crates/za-store/src/events.rs`

**Interfaces:**
- Produces:

```rust
pub const BLOB_THRESHOLD: usize = 64 * 1024;
impl ProjectStore {
    pub async fn put_blob(&self, data: &[u8]) -> Result<BlobHash, StoreError>; // идемпотентно
    pub async fn get_blob(&self, h: &BlobHash) -> Result<Option<Vec<u8>>, StoreError>;
    pub async fn create_run(&self, r: NewRun) -> Result<Run, StoreError>;
    pub async fn get_run(&self, id: RunId) -> Result<Option<Run>, StoreError>;
    pub async fn set_status(&self, id: RunId, to: RunStatus, expected_generation: u64) -> Result<u64, StoreError>;
    pub async fn save_snapshot(&self, id: RunId, seq: Seq, state: Value) -> Result<(), StoreError>;
    pub async fn latest_snapshot(&self, id: RunId) -> Result<Option<(Seq, Value)>, StoreError>;
}
pub struct NewRun { pub id: RunId, pub project_id: String, pub parent_id: Option<RunId>,
                    pub role: RunRole, pub model_profile: Option<String> }
pub struct Run { pub id: RunId, pub parent_id: Option<RunId>, pub root_id: RunId, pub role: RunRole,
                 pub status: RunStatus, pub generation: u64 }
// StoreError дополняется: InvalidTransition { from, to }, StaleGeneration { current }
```

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test] async fn large_payload_goes_to_blob_and_reads_back() {
    // payload 100 КиБ: event.blob_ref заполнен, read_run возвращает исходный payload
}
#[tokio::test] async fn invalid_transition_is_rejected() { /* cancelled → running даёт InvalidTransition */ }
#[tokio::test] async fn stale_generation_is_rejected() { /* SWM-064: старая generation даёт StaleGeneration */ }
#[tokio::test] async fn child_inherits_root() { /* root_id потомка равен root_id родителя */ }
```

- [ ] **Step 2: Run `cargo test -p za-store` — FAIL**

- [ ] **Step 3: Implement**

A blob is stored in the `blobs` table row up to 1 MiB, and larger ones go into a `blobs/<hash>` file next to the database. In `append`, a payload larger than `BLOB_THRESHOLD` is replaced with `null` with `blob_ref` filled in, and on read it is substituted back (ARC-032).

- [ ] **Step 4: Run `cargo test -p za-store` — PASS**

- [ ] **Step 5: Commit** `feat(store): блобы, runs, снимки`

---

### Task 6: Effects protocol and recovery

**Files:**
- Create: `crates/za-store/src/effects.rs`, `crates/za-core/src/{runtime,recovery}.rs`
- Modify: `crates/za-core/src/lib.rs`

**Interfaces:**
- Consumes: `ProjectStore`, `EffectKey`, `EffectClass`.
- Produces:

```rust
// za-store
pub struct EffectRow { pub key: EffectKey, pub class: EffectClass, pub intent_seq: Seq,
                       pub receipt_seq: Option<Seq>, pub result: Option<Value> }
impl ProjectStore {
    pub async fn record_intent(&self, run: RunId, key: &EffectKey, class: EffectClass, name: &str, args: Value) -> Result<Seq, StoreError>;
    pub async fn record_receipt(&self, run: RunId, key: &EffectKey, result: Value) -> Result<Seq, StoreError>;
    pub async fn effect(&self, run: RunId, key: &EffectKey) -> Result<Option<EffectRow>, StoreError>;
    pub async fn pending_effects(&self, run: RunId) -> Result<Vec<EffectRow>, StoreError>;
    pub async fn open_interrupt(&self, id: &str, run: RunId, kind: &str, payload: Value) -> Result<(), StoreError>;
    pub async fn interrupts(&self, run: RunId) -> Result<Vec<InterruptRow>, StoreError>;
}
// za-core
pub struct RunCtx { /* store, run, step, effect_seq */ }
pub struct EffectSpec { pub class: EffectClass, pub name: String, pub args: Value }
pub enum EffectError { Store(StoreError), Unknown { interrupt_id: String }, Failed(String) }
impl RunCtx {
    pub fn new(store: ProjectStore, run: RunId) -> Self;
    pub fn next_step(&mut self);
    pub async fn effect<F, Fut>(&mut self, spec: EffectSpec, f: F) -> Result<Value, EffectError>
      where F: FnOnce() -> Fut, Fut: Future<Output = Result<Value, String>>;
}
pub enum Recovery { Clean, NeedsDecision { interrupt_ids: Vec<String> } }
pub async fn recover(store: &ProjectStore, run: RunId) -> Result<Recovery, StoreError>;
```

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test] async fn completed_effect_is_not_executed_twice() {
    // два RunCtx с одинаковыми run/step: счётчик вызовов замыкания равен 1,
    // второй вызов возвращает записанный результат
}
#[tokio::test] async fn idempotent_intent_without_receipt_is_retried() {
    // record_intent без receipt, class=Idempotent: effect выполняет замыкание
}
#[tokio::test] async fn non_idempotent_intent_without_receipt_interrupts() {
    // CORE-003: EffectError::Unknown, замыкание не вызвано, в interrupts есть UnknownOutcome
}
#[tokio::test] async fn interrupt_id_is_deterministic() { /* CORE-007: одинаковый при повторе */ }
#[tokio::test] async fn intent_is_written_before_execution() {
    // внутри замыкания pending_effects уже содержит этот ключ
}
#[tokio::test] async fn recover_reports_unknown_outcomes() { /* Recovery::NeedsDecision */ }
```

- [ ] **Step 2: Run `cargo test -p za-core` — FAIL**

- [ ] **Step 3: Implement `RunCtx::effect`**

The key comes from `(run, step, effect_seq)`, and `effect_seq` grows within a step. Algorithm:

```text
row = store.effect(key)
receipt есть            → вернуть result
intent есть, нет receipt:
   NonIdempotent        → open_interrupt("unk-{key}", UnknownOutcome), Err(Unknown)
   прочие классы        → выполнить заново
intent нет              → record_intent, выполнить
результат Ok            → record_receipt, вернуть
результат Err           → record_receipt с {"error":…}, Err(Failed)
```

Values are still `serde_json::Value`: a typed `effect<T>` is solution R1, and its ergonomics have not been validated by a prototype (R03).

- [ ] **Step 4: Run `cargo test -p za-core` — PASS**

- [ ] **Step 5: Commit** `feat(core): протокол эффектов намерение→квитанция и восстановление`

---

### Task 7: Prefix and its hash

**Files:**
- Create: `crates/za-llm/src/prefix.rs`
- Modify: `crates/za-llm/src/lib.rs`

**Interfaces:**
- Consumes: `canonical_json`.
- Produces:

```rust
pub struct ToolSchema { pub name: String, pub description: String, pub parameters: Value }
pub struct PromptBlocks { pub tools: Vec<ToolSchema>, pub core: String, pub adapter: String,
                          pub overlay: String, pub agents_md: String }
pub fn render_system(p: &PromptBlocks) -> String;   // единственное system-сообщение (CTX-004)
pub fn render_tools(p: &PromptBlocks) -> String;    // канонический порядок и ключи (CTX-001)
pub fn prefix_hash(p: &PromptBlocks) -> String;     // blake3 hex от tools + system
```

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn tool_order_does_not_change_hash() { /* tools в разном порядке: хэш один */ }
#[test] fn key_order_in_schema_does_not_change_hash() { /* разный порядок ключей parameters */ }
#[test] fn any_block_change_changes_hash() { /* правка core меняет хэш */ }
#[test] fn golden_hash_is_stable() {
    assert_eq!(prefix_hash(&fixture()), include_str!("../tests/golden/prefix.hash").trim());
}
```

- [ ] **Step 2: Run `cargo test -p za-llm` — FAIL**

- [ ] **Step 3: Implement**

Tools are sorted by `name` and serialized via `canonical_json`. Blocks are joined with `\n\n`, and empty ones are skipped. Normalize `\r\n` into `\n`, otherwise the hash will diverge between Windows and Linux. Create the `tests/golden/prefix.hash` file from the first run and pin it in `.gitattributes` as `-text`.

- [ ] **Step 4: Run `cargo test -p za-llm` — PASS**

- [ ] **Step 5: Commit** `feat(llm): рендер и хэш стабильного префикса`

---

### Task 8: llama.cpp probe

**Files:**
- Create: `crates/za-llm/src/probe.rs`
- Test: `crates/za-llm/tests/probe.rs`

**Interfaces:**
- Produces:

```rust
pub struct LlamaProbe { pub n_ctx: u32, pub model: String, pub total_slots: Option<u32> }
pub enum ProbeError { Unreachable(String), BadResponse(String) }
pub async fn probe_llama(base_url: &str) -> Result<LlamaProbe, ProbeError>;
```

- [ ] **Step 1: Write failing tests against a fake axum server**

```rust
#[tokio::test] async fn reads_n_ctx_from_root() { /* /props: {"n_ctx":32768,"model_path":"m.gguf"} */ }
#[tokio::test] async fn reads_n_ctx_from_generation_settings() {
    /* /props: {"default_generation_settings":{"n_ctx":8192}} */
}
#[tokio::test] async fn html_body_is_bad_response() { /* Review Focus 5: не паника */ }
#[tokio::test] async fn connection_refused_is_unreachable() { /* порт без сервера */ }
#[tokio::test] #[ignore = "нужен запущенный llama-server: LLAMA_TEST_URL"]
async fn live_probe() { /* n_ctx > 0 */ }
```

- [ ] **Step 2: Run `cargo test -p za-llm --test probe` — FAIL**

- [ ] **Step 3: Implement**

`GET {base}/props`, 5 s timeout, `n_ctx` from the root or `default_generation_settings`. The exact position of the field in the current llama.cpp version was not verified, so both are supported and a live test from step 1 is required when a server is available.

- [ ] **Step 4: Run `cargo test -p za-llm` — PASS**

- [ ] **Step 5: Commit** `feat(llm): зонд llama.cpp`

---

### Task 9: Memory client and compatibility levels

**Files:**
- Create: `crates/za-memory/src/{client,level}.rs`
- Test: `crates/za-memory/tests/client.rs`, `crates/za-memory/tests/live.rs`

**Interfaces:**
- Produces:

```rust
pub struct MemoryConfig { pub url: String, pub token: String, pub machine: String }
pub enum Level { L0, L1, L2 }
pub struct Health { pub version: String, pub features: Option<Vec<String>>, pub tokenizer_id: Option<String> }
pub struct MemoryClient { /* reqwest */ }
pub enum MemoryError { Unavailable(String), Auth, Conflict(u32), Rejected { status: u16, detail: String }, BadResponse(String) }
impl MemoryClient {
    pub fn new(cfg: MemoryConfig) -> Self;
    pub async fn health(&self) -> Result<Health, MemoryError>;
    pub async fn level(&self) -> Level;  // при ошибке L0, без паники
    pub async fn create_session(&self, s: &NewSession) -> Result<(), MemoryError>;
    pub async fn recall(&self, session: &str, solution: Option<&str>, r: &RecallReq) -> Result<RecallResp, MemoryError>;
}
pub struct NewSession { pub id: String, pub agent: String, pub solution: Option<String>,
                        pub parent_id: Option<String>, pub agent_type: Option<String> }
pub struct RecallReq { pub event: String, pub session_id: String, pub budget_tokens: Option<u32>, pub prompt: Option<String> }
pub struct RecallResp { pub text: String, pub tokens: Option<u32>, pub warnings: Vec<String> }
pub fn is_unknown_field(detail: &str, field: &str) -> bool; // MEM-010
```

- [ ] **Step 1: Write failing tests against a fake server**

```rust
#[tokio::test] async fn no_features_means_l1() { /* /health {status,version,git,uptime_s} */ }
#[tokio::test] async fn m6_feature_means_l2() { /* features:["m6","budget","snippet"] */ }
#[tokio::test] async fn unreachable_means_l0() {}
#[tokio::test] async fn garbage_health_means_l0() { /* Review Focus 5: HTML */ }
#[tokio::test] async fn session_header_is_sent_on_recall() {
    /* сервер проверяет Authorization, X-Zam-Session, X-Zam-Machine */
}
#[tokio::test] async fn recall_passes_session_id_in_body() { /* поле session_id есть */ }
#[test] fn unknown_field_only_when_named() {
    assert!(is_unknown_field("unknown field `new_epoch`, expected one of", "new_epoch"));
    assert!(!is_unknown_field("invalid uuid", "new_epoch"));
}
```

- [ ] **Step 2: Run `cargo test -p za-memory` — FAIL**

- [ ] **Step 3: Implement**

Connect timeout 2 s, recall timeout 1 s (MEM-024). Parse errors as RFC 9457. The token must not reach the logs: `MemoryConfig` type without `derive(Debug)` by the `token` field.

- [ ] **Step 4: Run `cargo test -p za-memory` — PASS**

- [ ] **Step 5: Write the live test `tests/live.rs`**

`#[ignore]`, reads `ZAM_TEST_URL`, `ZAM_TEST_TOKEN`: `health`, `create_session`, `recall {event:"session_start"}`. Run only on a test instance, not on production memory: sessions are created for real.

- [ ] **Step 6: Commit** `feat(memory): клиент, заголовки сессии, уровни совместимости`

---

### Task 10: Demo run

**Files:**
- Create: `crates/za-core/src/demo.rs`
- Modify: `crates/za-core/src/lib.rs`

**Interfaces:**
- Consumes: `RunCtx`, `ProjectStore`, `prefix_hash`.
- Produces:

```rust
pub struct DemoConfig { pub steps: u32, pub workdir: PathBuf, pub crash_at: Option<CrashPoint> }
pub enum CrashPoint { AfterIntent(u32), AfterExecute(u32) } // номер шага
pub enum DemoOutcome { Done, NeedsDecision(Vec<String>) }
pub async fn run_demo(store: &ProjectStore, run: RunId, cfg: &DemoConfig) -> Result<DemoOutcome, EffectError>;
pub async fn replay_hash(store: &ProjectStore, run: RunId) -> Result<String, StoreError>;
```

Each step: a `model` effect (`Idempotent` class, deterministic response by step number, no network) and a `tool` effect (`NonIdempotent` class, appends the `step N` line to `workdir/log.txt`). `replay_hash` is blake3 over the canonical JSON of the significant fields of the run events (`kind`, `actor`, `payload`), without `ts` and `id`.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test] async fn demo_writes_each_step_once() { /* log.txt содержит 1..N по одному разу */ }
#[tokio::test] async fn rerun_after_finish_changes_nothing() { /* файл и replay_hash те же */ }
#[tokio::test] async fn replay_hash_ignores_time() { /* два run с одним сценарием и разным временем */ }
```

- [ ] **Step 2: Run `cargo test -p za-core` — FAIL**

- [ ] **Step 3: Implement `run_demo`**

`crash_at` calls `std::process::abort()` at the specified point: this gives the task 11 test a deterministic death.

- [ ] **Step 4: Run `cargo test -p za-core` — PASS**

- [ ] **Step 5: Commit** `feat(core): демонстрационный run для проверки журнала`

---

### Task 11: Binary, `doctor`, and R0 acceptance

**Files:**
- Create: `crates/zero-agent/src/{doctor,home}.rs`
- Modify: `crates/zero-agent/src/main.rs`
- Test: `crates/zero-agent/tests/r0_acceptance.rs`
- Modify: `docs/journal.md`, `CHANGELOG.md`, `README.md`

**Interfaces:**
- Consumes: everything above.
- Produces: the `zero-agent demo-run --project <dir> [--steps N] [--resume <run>] [--crash-at intent:N|execute:N]`, `zero-agent replay --project <dir> --run <id>` (prints the hash), and `zero-agent doctor [--json]` commands.

```rust
pub fn za_home() -> PathBuf; // ZA_HOME либо платформенный каталог
pub fn project_id(dir: &Path) -> String; // blake3 канонического пути, первые 16 hex
pub struct DoctorReport { pub sqlite: Check, pub llama: Check, pub memory: Check, pub rust: String }
pub enum Check { Ok(String), Warn(String), Fail(String) }
```

- [ ] **Step 1: Write the failing tests**

Run the binary through `env!("CARGO_BIN_EXE_zero-agent")`, with `ZA_HOME` inside `CARGO_TARGET_TMPDIR`.

```rust
#[test] fn crash_after_execute_resumes_without_repeating_idempotent_effects() {
    // --crash-at execute:3, ненулевой выход; --resume: выход с кодом 3 (нужно решение),
    // в журнале есть UnknownOutcome для шага 3 — намерение без квитанции
}
#[test] fn crash_after_intent_is_not_silently_retried() { /* NonIdempotent не выполнен повторно */ }
#[test] fn replay_hash_is_identical_across_two_reads() {}
#[test] fn cyrillic_path_with_spaces_works() {
    // Review Focus 4: проект в "Рабочий стол/проект 1"
}
#[test] fn doctor_warns_when_memory_is_down_and_exits_zero() {
    // memory.url указывает в никуда: Warn, код 0 (MEM-011)
}
#[test] fn doctor_never_prints_the_token() {}
```

- [ ] **Step 2: Run `cargo test -p zero-agent` — FAIL**

- [ ] **Step 3: Implement `main.rs`, `home.rs`, `doctor.rs`**

`clap` derive. Exit codes: 0 ready, 1 error, 3 user decision required. `doctor` checks the SQLite version, llama.cpp availability (`LLAMA_URL`), and memory (`ZAM_URL`, `ZAM_TOKEN`), and shows the L0–L2 level.

- [ ] **Step 4: Run everything: `cargo test --workspace && cargo xtask policy` — PASS on both OSes**

- [ ] **Step 5: Verify the R0 criterion manually on a workstation**

```powershell
cargo run -p zero-agent -- doctor
cargo run -p zero-agent -- demo-run --project .tmp/r0 --steps 20
cargo run -p zero-agent -- replay --project .tmp/r0 --run <id>
```

Expected: `doctor` shows SQLite version ≥ 3.51.3 and the status of external systems, and a repeated `replay` yields the same hash.

- [ ] **Step 6: Update `docs/journal.md`, `CHANGELOG.md`, and the status in `README.md`**

Record the actual `append` latency at `synchronous=FULL` and the SQLite version.

- [ ] **Step 7: Commit** `feat: бинарник zero-agent, doctor, приёмка R0`

---

## R0 requirements coverage

| Requirement | Primary |
|---|---|
| ARC-001 (partially), ARC-002 (partially: the `x86_64-unknown-linux-musl` static build is not checked either locally or in CI) | 1, 11 |
| ARC-006, NFR-08 | 4, 11 |
| ARC-010…012 | 1 |
| ARC-020, ARC-021 | 11, global constraints |
| ARC-030…032, ARC-034…036 | 3, 5, ARC-035 — final fix round |
| CORE-001…005, CORE-006 (partially: snapshots exist in the store, but the core and the demo do not use them; resume is a full node re-run that replays completed effects from the journal, without "snapshot + tail replay"), CORE-007, CORE-012 | 2, 6 |
| CTX-001, CTX-002, CTX-004 | 7 |
| MDL-003…004 (partially) | 8 |
| MEM-010…011, MEM-020 (partially), MEM-024, MEM-130 (beginning) | 9, 11 |
| OPS-014 (partially), OPS-021 | 11 |

The remaining requirements pertain to subsequent phases. See `docs/plans/2026-11-06-roadmap.md`.
