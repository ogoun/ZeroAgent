//! Приёмка R1-C1 «Инструменты и граница» (задача 14): сценарии бинарника `bfg` с
//! настоящими нативными инструментами (`za_tools::native_capability`), политикой,
//! чекпоинтами, доверием и маской секретов поверх поддельного llama-server
//! (`support::fake_llama`).
//!
//! - `s4_edit_and_test_loop` — S4 без памяти: поиск, чтение, проверка падает, правка,
//!   проверка проходит; чекпоинты git перед правкой и командами, восстановление,
//!   `audit --verify`, репозиторий ZeroAgent без `refs/zero-agent`;
//! - `ask_mode_approval_cycle` — режим `ask`: пауза на одобрении, `answer --approve`,
//!   resume с паузы `next = model` без `ChangeMidStep`, аудит `approval.resolved`;
//! - `untrusted_repo_asks_trust_once` — недоверенный проект: один вопрос доверия на
//!   пакет из двух команд; отказ — `denied: untrusted project` без нового вопроса;
//! - `crash_mid_bash_then_resume_asks_decision` — `--crash-at in-tool:N`: намерение без
//!   квитанции, resume — прерывание неизвестного исхода `unk-…`;
//! - `ac_sec_2_outside_access_always_journaled` — AC-SEC-2: 100 попыток наружу, у каждой
//!   след в журнале и строка «вне проекта» в stderr;
//! - `secrets_never_in_journal_or_spill` — значение `ZA_SECRET_T` из `.env` проекта не
//!   попадает ни в журнал, ни в выгрузку, ни в экспорт, ни в запросы к модели;
//! - `unc_path_rejected_without_io` — сетевой путь отклоняется до обращения к ФС.
//!
//! Проекты — `<ZeroAgent>/.tmp/r1c1-git/acceptance/<name>-<pid>-<n>` со своим `git init`
//! (идентичность и `core.autocrlf=false` явно), `ZA_HOME` — в `CARGO_TARGET_TMPDIR`.
//! `GIT_CEILING_DIRECTORIES` и `ZA_SECRET_*` передаются процессу `bfg` через
//! `Command::env`. Предел каждого процесса — 60 с × `ZA_TEST_TIME_SCALE`
//! (`support::process`); сигналы — по событиям журнала, порогов времени нет.
//!
//! Шаг с живым llama-server (`live_llama_s4_ask_mode`) помечен `#[ignore]` и берёт адрес
//! из `LLAMA_TEST_URL`:
//! `LLAMA_TEST_URL=http://127.0.0.1:8080 ZA_TEST_TIME_SCALE=6 cargo test -p zero-agent
//! --features test-hooks --test r1c_tools -- --ignored --nocapture`.

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use axum::response::Response;
use serde_json::{Value, json};
use za_protocol::EventKind;

use support::fake_llama::{Fake, call_reply, calls_reply, llama_config, text_reply};
use support::process::{
    Env, Out, count, interrupt_id, run_id, time_scale, unique_dir, unique_dir_in,
};

/// Окно `/props` сценариев.
const N_CTX: u32 = 32768;

/// Каталог тестов `ZA_HOME` и внешних каталогов в `CARGO_TARGET_TMPDIR`.
const SUITE: &str = "r1c-tools";

fn repo_root() -> PathBuf {
    std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// Путь без `\\?\` (как его печатает и принимает бинарник).
fn shown(p: &Path) -> PathBuf {
    PathBuf::from(zero_agent::run::display_path(p))
}

/// Граница поиска репозитория git для тестов: git не видит репозиторий ZeroAgent.
fn ceiling() -> String {
    shown(&repo_root().join(".tmp"))
        .to_string_lossy()
        .into_owned()
}

/// git в каталоге `dir` с явной идентичностью и переводами строк.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "core.autocrlf=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CEILING_DIRECTORIES", ceiling())
        .output()
        .expect("git не запустился: нужен git в PATH");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Сценарий: поддельный сервер и окружение с git-проектом в `.tmp/r1c1-git/acceptance`.
struct Case {
    /// Поддельный сервер; у живого llama-server — `None`.
    srv: Option<Fake>,
    e: Env,
    /// Переменные процесса `bfg` (`GIT_CEILING_DIRECTORIES`, `ZA_SECRET_*`).
    vars: Vec<(String, String)>,
}

impl Case {
    fn new(name: &str, handler: support::fake_llama::ChatHandler) -> Self {
        let srv = Fake::start(N_CTX, true, handler);
        let base = srv.base.clone();
        Self::at(name, &base, Some(srv))
    }

    /// Окружение с моделью по адресу `base`.
    fn at(name: &str, base: &str, srv: Option<Fake>) -> Self {
        let home = unique_dir(SUITE, name).join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), llama_config(base)).unwrap();
        let project = unique_dir_in(&repo_root().join(".tmp/r1c1-git/acceptance"), name);
        let project = shown(&std::fs::canonicalize(&project).unwrap());
        git(&project, &["init", "-q"]);
        Self {
            srv,
            e: Env { home, project },
            vars: vec![("GIT_CEILING_DIRECTORIES".into(), ceiling())],
        }
    }

    /// Тела запросов к поддельному серверу.
    fn bodies(&self) -> Vec<Value> {
        self.srv.as_ref().expect("поддельный сервер").bodies()
    }

    fn var(mut self, k: &str, v: &str) -> Self {
        self.vars.push((k.into(), v.into()));
        self
    }

    fn za(&self, args: &[&str]) -> Out {
        self.za_in(None, args)
    }

    /// [`Case::za`] с текущим каталогом процесса `cwd`.
    fn za_in(&self, cwd: Option<&Path>, args: &[&str]) -> Out {
        let vars: Vec<(&str, &str)> = self
            .vars
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.e.run_env_in(cwd, args, &vars, &[])
    }

    /// `run` с пределом чекпоинта git 20 с × `ZA_TEST_TIME_SCALE`: под нагрузкой станции
    /// чекпоинт не превращается в `slow`.
    fn run(&self, extra: &[&str]) -> Out {
        let ck = (20 * time_scale()).to_string();
        let mut args = vec![
            "run",
            "--project",
            self.e.project_arg(),
            "--checkpoint-timeout",
            &ck,
        ];
        args.extend_from_slice(extra);
        self.za(&args)
    }

    fn resume(&self, o: &Out) -> Out {
        self.run(&["--resume", &run_id(o).to_string()])
    }

    fn answer(&self, interrupt: &str, flag: &str) -> Out {
        let a = self.za(&[
            "answer",
            "--project",
            self.e.project_arg(),
            "--interrupt",
            interrupt,
            flag,
        ]);
        assert_eq!(a.code(), Some(0), "answer {interrupt} {flag}: {a:?}");
        a
    }

    fn trust(&self) {
        let o = self.za(&["trust", "--project", self.e.project_arg()]);
        assert_eq!(o.code(), Some(0), "trust: {o:?}");
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.e.project.join(rel), text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.e.project.join(rel)).unwrap()
    }
}

/// Сообщения тела запроса.
fn messages(body: &Value) -> &[Value] {
    body["messages"].as_array().map_or(&[], Vec::as_slice)
}

/// Текст содержимого сообщения (строка или текстовые части).
fn content(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

/// Число результатов инструментов в теле запроса.
fn tool_results(body: Option<&Value>) -> usize {
    body.map_or(0, |b| {
        messages(b).iter().filter(|m| m["role"] == "tool").count()
    })
}

/// Результат вызова `id` в последнем запросе, где он есть.
fn result_of(bodies: &[Value], id: &str) -> String {
    bodies
        .iter()
        .rev()
        .flat_map(|b| messages(b).iter())
        .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)
        .map(content)
        .unwrap_or_else(|| panic!("нет результата вызова {id}"))
}

/// Вызовы `(id, name, args)` для [`calls_reply`].
fn call(id: impl Into<String>, name: &str, args: Value) -> (String, String, String) {
    (id.into(), name.to_owned(), args.to_string())
}

/// События вида `kind` с полем `call_id == id`.
fn of_call<'a>(events: &'a [(EventKind, Value)], kind: EventKind, id: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|(k, p)| *k == kind && p["call_id"] == id)
        .map(|(_, p)| p)
        .collect()
}

/// Строки stderr «вне проекта».
fn outside_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|l| l.starts_with("bfg: вне проекта: "))
        .collect()
}

// ---- S4 без памяти ----

/// Проверка проекта: печатает FAIL и выходит с кодом 1, пока в `calc.txt` нет
/// `result = 4`, иначе PASS и код 0. Оболочка `bash` — PowerShell на Windows (D85).
fn check_cmd() -> &'static str {
    if cfg!(windows) {
        "if ((Get-Content calc.txt -Raw) -match 'result = 4') { 'PASS' } else { 'FAIL'; exit 1 }"
    } else {
        "if grep -q 'result = 4' calc.txt; then echo PASS; else echo FAIL; exit 1; fi"
    }
}

const CALC_BEFORE: &str = "# сумма 2 + 2\nresult = 5\n";

/// Модель S4: search → read → bash check → edit → bash check → ответ.
fn s4_model(seen: &[Value]) -> Response {
    let check = json!({ "cmd": check_cmd() }).to_string();
    match tool_results(seen.last()) {
        0 => call_reply("c1", "search", r#"{"pattern":"result","path":"."}"#),
        1 => call_reply("c2", "read", r#"{"path":"calc.txt"}"#),
        2 => call_reply("c3", "bash", &check),
        3 => call_reply(
            "c4",
            "edit",
            r#"{"path":"calc.txt","old":"result = 5","new":"result = 4"}"#,
        ),
        4 => call_reply("c5", "bash", &check),
        _ => text_reply(&["исправлено"]),
    }
}

#[test]
fn s4_edit_and_test_loop() {
    let c = Case::new("s4", s4_model);
    c.write("calc.txt", CALC_BEFORE);
    git(&c.e.project, &["add", "calc.txt"]);
    git(&c.e.project, &["commit", "-q", "-m", "init"]);
    c.trust();

    let o = c.run(&[
        "--mode",
        "auto",
        "Исправь calc.txt, чтобы проверка проходила",
    ]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    assert_eq!(o.stdout, "исправлено\n", "{o:?}");
    assert_eq!(c.read("calc.txt"), "# сумма 2 + 2\nresult = 4\n");

    // Результаты инструментов, которые видела модель.
    let bodies = c.bodies();
    assert!(
        result_of(&bodies, "c1").contains("calc.txt:2:result = 5"),
        "{}",
        result_of(&bodies, "c1")
    );
    assert!(result_of(&bodies, "c2").contains("result = 5"));
    let fail = result_of(&bodies, "c3");
    assert!(
        fail.contains("exit code: 1") && fail.contains("FAIL"),
        "{fail}"
    );
    assert!(
        result_of(&bodies, "c4").contains("edited calc.txt"),
        "{}",
        result_of(&bodies, "c4")
    );
    let pass = result_of(&bodies, "c5");
    assert!(
        pass.contains("exit code: 0") && pass.contains("PASS"),
        "{pass}"
    );

    // Чекпоинт git перед каждой правкой и командой, после `tool.started`.
    let run = run_id(&o);
    let events = c.e.events(run);
    let mut ids = Vec::new();
    for call_id in ["c3", "c4", "c5"] {
        let started = events
            .iter()
            .position(|(k, p)| *k == EventKind::ToolStarted && p["call_id"] == call_id)
            .unwrap_or_else(|| panic!("нет tool.started {call_id}"));
        let finished = events
            .iter()
            .position(|(k, p)| *k == EventKind::ToolFinished && p["call_id"] == call_id)
            .unwrap_or_else(|| panic!("нет tool.finished {call_id}"));
        let cps: Vec<&Value> = events[started..finished]
            .iter()
            .filter(|(k, p)| *k == EventKind::CheckpointCreated && p["call_id"] == call_id)
            .map(|(_, p)| p)
            .collect();
        assert_eq!(cps.len(), 1, "{call_id}: {events:?}");
        assert_eq!(cps[0]["kind"], "git", "{call_id}: {}", cps[0]);
        ids.push(cps[0]["id"].as_str().unwrap().to_owned());
    }
    // У чтений чекпоинтов нет.
    assert_eq!(
        count(&events, EventKind::CheckpointCreated),
        3,
        "{events:?}"
    );

    let l = c.za(&["checkpoints", "list", "--project", c.e.project_arg()]);
    assert_eq!(l.code(), Some(0), "{l:?}");
    for id in &ids {
        assert!(l.stdout.contains(id.as_str()), "{id}: {l:?}");
    }

    // Чекпоинт самой правки (c4) снят до записи: восстановление возвращает файл до
    // правки (инвариант 10). Затем чекпоинт после правки (c5) — файл после неё, и первый
    // (c3, перед первой проверкой) — снова до правки.
    let restore = |id: &str| {
        let r = c.za(&["checkpoints", "restore", "--project", c.e.project_arg(), id]);
        assert_eq!(r.code(), Some(0), "restore {id}: {r:?}");
    };
    restore(&ids[1]);
    assert_eq!(c.read("calc.txt"), CALC_BEFORE);
    restore(&ids[2]);
    assert_eq!(
        c.read("calc.txt"),
        "# сумма 2 + 2
result = 4
"
    );
    restore(&ids[0]);
    assert_eq!(c.read("calc.txt"), CALC_BEFORE);

    let v = c.za(&["audit", "--project", c.e.project_arg(), "--verify"]);
    assert_eq!(v.code(), Some(0), "{v:?}");

    // Чекпоинты живут в своём репозитории агента: ни у ZeroAgent, ни у проекта нет
    // ссылок `refs/zero-agent`, история проекта не тронута.
    assert_eq!(git(&repo_root(), &["for-each-ref", "refs/zero-agent"]), "");
    assert_eq!(git(&c.e.project, &["for-each-ref", "refs/zero-agent"]), "");
    assert_eq!(
        git(&c.e.project, &["rev-list", "--count", "HEAD"]).trim(),
        "1"
    );
}

// ---- Режим ask ----

/// Модель: создание `note.txt` правкой, затем ответ.
fn note_model(seen: &[Value]) -> Response {
    if tool_results(seen.last()) > 0 {
        return text_reply(&["готово"]);
    }
    call_reply(
        "e1",
        "edit",
        r#"{"path":"note.txt","old":"","new":"hello\n"}"#,
    )
}

#[test]
fn ask_mode_approval_cycle() {
    let c = Case::new("ask", note_model);
    c.trust();
    let o = c.run(&["--mode", "ask", "Создай note.txt"]);
    assert_eq!(o.code(), Some(3), "{o:?}");
    assert!(o.stderr.contains("needs_approval"), "{o:?}");
    assert!(o.stderr.contains("bfg: вызов: edit"), "{o:?}");
    assert!(o.stderr.contains("bfg: причины: mode"), "{o:?}");
    assert!(!c.e.project.join("note.txt").exists());
    let id = interrupt_id(&o);
    assert!(id.starts_with("appr-"), "{id}: {o:?}");
    // Пауза посреди шага: resume реплеит шаг с узла `model`.
    let snap = c.e.snapshot(run_id(&o));
    assert_eq!(snap["next"], "model", "{snap}");

    c.answer(&id, "--approve");
    let r = c.resume(&o);
    assert_eq!(r.code(), Some(0), "{r:?}");
    assert_eq!(r.stdout, "готово\n", "{r:?}");
    assert!(!r.stderr.contains("change_mid_step"), "{r:?}");
    assert_eq!(c.read("note.txt"), "hello\n");

    let a = c.e.last_audit("approval.").expect("аудит одобрения");
    assert_eq!(a.action, "approval.resolved", "{a:?}");
    assert_eq!(a.target, id, "{a:?}");
    let events = c.e.events(run_id(&o));
    assert_eq!(count(&events, EventKind::InterruptOpened), 1, "{events:?}");
}

fn existing_file_model(seen: &[Value]) -> Response {
    match tool_results(seen.last()) {
        0 => call_reply("r1", "read", r#"{"path":"note.txt"}"#),
        1 => call_reply(
            "e1",
            "edit",
            r#"{"path":"note.txt","old":"before","new":"after"}"#,
        ),
        _ => text_reply(&["готово"]),
    }
}

#[test]
fn approved_edit_uses_only_the_version_read_before_pause() {
    for (case, change) in [("same", false), ("changed", true)] {
        let c = Case::new(case, existing_file_model);
        c.write("note.txt", "before\n");
        c.trust();
        let o = c.run(&["--mode", "ask", "Правка"]);
        assert_eq!(o.code(), Some(3), "{o:?}");
        assert_eq!(c.read("note.txt"), "before\n");
        if change {
            // Старая строка на месте. Проверка только old затёрла бы чужую правку.
            c.write("note.txt", "before\nby user\n");
        }
        c.answer(&interrupt_id(&o), "--approve");
        let r = c.resume(&o);
        assert_eq!(r.code(), Some(0), "{r:?}");
        let result = result_of(&c.bodies(), "e1");
        if change {
            assert!(result.contains("file changed since last read"), "{result}");
            assert_eq!(c.read("note.txt"), "before\nby user\n");
        } else {
            assert_eq!(c.read("note.txt"), "after\n", "{result}");
        }
    }
}

#[test]
fn read_receipt_survives_step_boundary_and_protects_the_whole_file() {
    for (name, mode, change) in [
        ("read-ask", "ask", false),
        ("read-auto", "auto", false),
        ("read-ask-changed", "ask", true),
        ("read-auto-changed", "auto", true),
    ] {
        let c = Case::new(name, existing_file_model);
        c.write("note.txt", "before\n");
        c.trust();
        let paused = c.run(&["--mode", mode, "--max-steps", "1", "Правка"]);
        assert_eq!(paused.code(), Some(4), "{paused:?}");
        let id = run_id(&paused);
        if change {
            c.write("note.txt", "before\nuser edit\n");
        }
        let mut next = c.run(&["--resume", &id.to_string(), "--max-steps", "6"]);
        if mode == "ask" {
            assert_eq!(next.code(), Some(3), "{next:?}");
            c.answer(&interrupt_id(&next), "--approve");
            next = c.resume(&next);
        }
        assert_eq!(next.code(), Some(0), "{next:?}");
        let result = result_of(&c.bodies(), "e1");
        if change {
            assert!(result.contains("file changed since last read"), "{result}");
            assert_eq!(c.read("note.txt"), "before\nuser edit\n");
        } else {
            assert_eq!(c.read("note.txt"), "after\n", "{result}");
        }
        let events = c.e.events(id);
        assert_eq!(
            count(&events, EventKind::InterruptOpened),
            usize::from(mode == "ask")
        );
        assert_eq!(count(&events, EventKind::FileChanged), usize::from(!change));
    }
}

#[test]
fn read_receipt_with_inconsistent_journal_cannot_restore_an_edit() {
    for (name, kind, edit) in [
        ("bad-read-event", "tool.finished", "actor='peer'"),
        (
            "bad-read-class",
            "effect.intent",
            "payload=json_set(payload,'$.class','invalid')",
        ),
        ("bad-read-receipt", "effect.receipt", "actor='peer'"),
        (
            "bad-read-blob",
            "effect.receipt",
            "payload=json_set(payload,'$.result_blob','inconsistent')",
        ),
    ] {
        let c = Case::new(name, existing_file_model);
        c.write("note.txt", "before\n");
        c.trust();
        let paused = c.run(&["--mode", "auto", "--max-steps", "1", "Правка"]);
        assert_eq!(paused.code(), Some(4), "{paused:?}");
        let id = run_id(&paused);
        {
            let db = rusqlite::Connection::open(c.e.journal_dir().join("journal.db")).unwrap();
            let changed = db.execute(&format!(
                "UPDATE events SET {edit} WHERE kind=?1 AND seq IN (
                     SELECT CASE ?1 WHEN 'effect.intent' THEN f.intent_seq
                       WHEN 'effect.receipt' THEN f.receipt_seq ELSE t.seq END
                     FROM effects f JOIN events t ON t.run_id=f.run_id
                       AND t.kind='tool.finished' AND json_extract(t.payload,'$.effect_key')=f.effect_key
                     WHERE json_extract(t.payload,'$.name')='read')"
            ), [kind]).unwrap();
            assert_eq!(changed, 1, "{name}");
        }
        let next = c.run(&["--resume", &id.to_string(), "--max-steps", "6"]);
        assert_eq!(next.code(), Some(0), "{name} {next:?}");
        let result = result_of(&c.bodies(), "e1");
        assert!(result.contains("file not read"), "{name} {result}");
        assert_eq!(c.read("note.txt"), "before\n");
        assert_eq!(count(&c.e.events(id), EventKind::FileChanged), 0);
    }
}

fn other_file_model(seen: &[Value]) -> Response {
    if tool_results(seen.last()) == 0 {
        return call_reply("r1", "read", r#"{"path":"other.txt"}"#);
    }
    existing_file_model(seen)
}

#[test]
fn read_receipt_cannot_authorize_identical_bytes_in_another_file() {
    let c = Case::new("other-read", other_file_model);
    c.write("note.txt", "before\n");
    c.write("other.txt", "before\n");
    c.trust();
    let paused = c.run(&["--mode", "auto", "--max-steps", "1", "Правка"]);
    assert_eq!(paused.code(), Some(4), "{paused:?}");
    let id = run_id(&paused);
    let next = c.run(&["--resume", &id.to_string(), "--max-steps", "6"]);
    assert_eq!(next.code(), Some(0), "{next:?}");
    let result = result_of(&c.bodies(), "e1");
    assert!(result.contains("file not read"), "{result}");
    assert_eq!(c.read("note.txt"), "before\n");
    assert_eq!(count(&c.e.events(id), EventKind::FileChanged), 0);
}

#[test]
fn forced_update_is_refused_with_only_a_local_divergence_estimate() {
    for (name, variant, expected) in [
        ("diverged", "Diverged", Some(2)),
        ("named-source", "NamedSource", Some(2)),
        ("plus-ref", "PlusRef", Some(2)),
        ("same", "Identical", Some(0)),
        ("unseen", "UnknownTracking", None),
        ("several", "SeveralTargets", None),
        ("incomplete", "ShallowRepository", None),
        ("grafts", "RewrittenHistory", None),
    ] {
        let c = Case::new(name, |seen| {
            if tool_results(seen.last()) != 0 {
                return text_reply(&["готово"]);
            }
            let request = seen.last().unwrap().to_string();
            let cmd = if request.contains("SeveralTargets") {
                "git push --force origin HEAD:main HEAD:other"
            } else if request.contains("NamedSource") {
                "git push -f origin main"
            } else if request.contains("PlusRef") {
                "git push origin +refs/heads/main:refs/heads/main"
            } else {
                "git push --force-with-lease origin HEAD:main"
            };
            call_reply("push1", "bash", &json!({"cmd":cmd}).to_string())
        });
        let project = &c.e.project;
        // Сеть и remote не настроены. Вся история создана в одноразовом репозитории.
        git(project, &["commit", "--allow-empty", "-qm", "root"]);
        let base = git(project, &["rev-parse", "HEAD"]);
        git(project, &["checkout", "-qb", "local"]);
        git(
            project,
            &["commit", "--allow-empty", "-qm", "private-commit-one"],
        );
        git(
            project,
            &["commit", "--allow-empty", "-qm", "private-commit-two"],
        );
        let tip = git(project, &["rev-parse", "HEAD"]);
        if variant != "UnknownTracking" {
            git(
                project,
                &["update-ref", "refs/remotes/origin/main", tip.trim()],
            );
        }
        if variant != "Identical" {
            git(project, &["checkout", "-q", "main"]);
            git(project, &["commit", "--allow-empty", "-qm", "project"]);
        }
        if variant == "ShallowRepository" {
            c.write(".git/shallow", &base);
        }
        if variant == "RewrittenHistory" {
            c.write(".git/info/grafts", &tip);
        }
        let before = git(project, &["show-ref"]);
        c.trust();
        let out = c.run(&["--mode", "auto", variant]);
        assert_eq!(out.code(), Some(0), "{name} {out:?}");
        let result = result_of(&c.bodies(), "push1");
        assert!(result.contains("Command refused"), "{name} {result}");
        assert!(!result.contains("private-commit"), "{name} {result}");
        if let Some(n) = expected {
            assert!(
                result.contains(&format!("local tracking estimate: {n}")),
                "{name} {result}"
            );
            assert!(
                result.contains(&tip[..12]) && result.contains("remote not contacted"),
                "{result}"
            );
        } else {
            assert!(!result.contains("tracking estimate"), "{name} {result}");
        }
        assert_eq!(git(project, &["show-ref"]), before);
        assert!(git(project, &["remote"]).is_empty());
        assert_eq!(
            count(&c.e.events(run_id(&out)), EventKind::CheckpointCreated),
            0
        );
    }
}

fn preview_git_model(seen: &[Value]) -> Response {
    if tool_results(seen.last()) != 0 {
        return text_reply(&["готово"]);
    }
    let task = seen.last().unwrap().to_string();
    let cmd = if task.contains("TestCleanOnly") {
        "git clean -fd"
    } else if task.contains("TestCheckoutFiles") {
        "git checkout -- tracked.txt 'a file.txt'"
    } else if task.contains("TestRestoreFiles") {
        "git restore -- tracked.txt 'a file.txt'"
    } else if task.contains("TestRestoreMagic") {
        "git restore -- ':(top)tracked.txt'"
    } else if task.contains("TestRestoreOne") {
        "git restore tracked.txt"
    } else if task.contains("TestRestoreOnly") {
        "git restore ."
    } else {
        "git reset --hard HEAD"
    };
    call_reply("g1", "bash", &json!({"cmd":cmd}).to_string())
}

#[test]
fn restore_preview_for_explicit_files_is_bound_to_names_index_and_content() {
    for (name, task, change) in [
        ("checkout-files", "TestCheckoutFiles", "none"),
        ("restore-files", "TestRestoreFiles", "content"),
        ("restore-index", "TestRestoreFiles", "index"),
    ] {
        let c = Case::new(name, preview_git_model);
        for path in ["tracked.txt", "a file.txt", "other.txt"] {
            c.write(path, "initial");
            git(&c.e.project, &["add", path]);
        }
        git(&c.e.project, &["commit", "-qm", "init"]);
        c.write("tracked.txt", "edited");
        c.write("other.txt", "preserve");
        c.trust();
        let o = c.run(&["--mode", "auto", task]);
        assert_eq!(o.code(), Some(3), "{o:?}");
        assert!(o.stderr.contains("Путей затронуто 2"), "{o:?}");
        assert!(!o.stderr.contains("other.txt"));
        c.answer(&interrupt_id(&o), "--approve");
        match change {
            "content" => c.write("a file.txt", "changed"),
            "index" => {
                git(&c.e.project, &["add", "tracked.txt"]);
            }
            _ => (),
        }
        let r = c.resume(&o);
        assert_eq!(r.code(), Some(0), "{r:?}");
        let result = result_of(&c.bodies(), "g1");
        assert_eq!(
            result.contains("affected files changed"),
            change != "none",
            "{result}"
        );
        assert_eq!(
            c.read("tracked.txt"),
            if change == "none" {
                "initial"
            } else {
                "edited"
            }
        );
        assert_eq!(
            c.read("a file.txt"),
            if change == "content" {
                "changed"
            } else {
                "initial"
            }
        );
        assert_eq!(c.read("other.txt"), "preserve");
    }
}

#[test]
fn restore_preview_refuses_magic_untracked_and_hidden_changes() {
    for (name, task) in [
        ("magic", "TestRestoreMagic"),
        ("untracked", "TestRestoreOne"),
        ("hidden", "TestRestoreOnly"),
    ] {
        let c = Case::new(name, preview_git_model);
        c.write("other.txt", "initial");
        git(&c.e.project, &["add", "other.txt"]);
        c.write("tracked.txt", "initial");
        if name != "untracked" {
            git(&c.e.project, &["add", "tracked.txt"]);
        }
        git(&c.e.project, &["commit", "-qm", "init"]);
        if name == "hidden" {
            git(
                &c.e.project,
                &["update-index", "--assume-unchanged", "tracked.txt"],
            );
        }
        c.write("tracked.txt", "preserve");
        c.trust();
        let o = c.run(&["--mode", "auto", task]);
        assert_eq!(o.code(), Some(0), "{o:?}");
        let result = result_of(&c.bodies(), "g1");
        assert!(
            result.contains("cannot verify affected Git paths"),
            "{result}"
        );
        assert_eq!(c.read("tracked.txt"), "preserve");
    }
}

#[test]
fn deletion_preview_git_does_not_execute_a_changed_request() {
    for (name, cmd) in [
        ("clean-preview", "TestCleanOnly"),
        ("reset-preview", "TestResetOnly"),
        ("restore-preview", "TestRestoreOnly"),
    ] {
        let c = Case::new(name, preview_git_model);
        c.write("tracked.txt", "hello");
        git(&c.e.project, &["add", "tracked.txt"]);
        git(&c.e.project, &["commit", "-qm", "init"]);
        c.write("tracked.txt", "different");
        c.write("victim.txt", "alpha");
        c.trust();
        let o = c.run(&["--mode", "auto", cmd]);
        assert_eq!(
            o.code(),
            Some(3),
            "{cmd} {o:?} {:?}",
            c.bodies()
                .last()
                .and_then(|b| b["messages"].as_array()?.last())
        );
        let file = if cmd == "TestCleanOnly" {
            "victim.txt"
        } else {
            "tracked.txt"
        };
        assert!(o.stderr.contains(file), "{o:?}");
        c.answer(&interrupt_id(&o), "--approve");
        c.write(file, "different2");
        let r = c.resume(&o);
        assert_eq!(r.code(), Some(0), "{r:?}");
        let result = result_of(&c.bodies(), "g1");
        assert!(result.contains("affected files changed"), "{result}");
        assert_eq!(c.read(file), "different2");
    }
}

fn deletion_model(seen: &[Value]) -> Response {
    let cmd = if cfg!(windows) {
        "Remove-Item -LiteralPath victim.txt -Force"
    } else {
        "rm -f -- victim.txt"
    };
    if tool_results(seen.last()) == 0 {
        call_reply("d1", "bash", &json!({"cmd":cmd}).to_string())
    } else {
        text_reply(&["готово"])
    }
}

#[test]
fn deletion_preview_rechecks_contents_when_resuming() {
    for (name, changed) in [("deletion-same", false), ("deletion-changed", true)] {
        let c = Case::new(name, deletion_model);
        c.write("victim.txt", "alpha");
        c.trust();
        let o = c.run(&["--mode", "auto", "Удали victim.txt"]);
        assert_eq!(o.code(), Some(3), "{o:?}");
        assert_eq!(c.read("victim.txt"), "alpha");
        c.answer(&interrupt_id(&o), "--approve");
        if changed {
            c.write("victim.txt", "other");
        }
        let r = c.resume(&o);
        assert_eq!(r.code(), Some(0), "{r:?}");
        let result = result_of(&c.bodies(), "d1");
        if changed {
            assert!(result.contains("affected files changed"), "{result}");
            assert_eq!(c.read("victim.txt"), "other");
        } else {
            assert!(!c.e.project.join("victim.txt").exists(), "{result}");
        }
    }
}

#[test]
fn deletion_preview_in_terminal_can_be_declined_in_auto() {
    let c = Case::new("deletion-denied", deletion_model);
    c.write("victim.txt", "alpha");
    c.trust();
    let o = c.e.dialog("/mode auto\nУдали victim.txt\nn\n/exit\n", &[]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    assert!(
        o.stderr
            .contains("файлы (1) и папки (0). Объём файлов 5 байт"),
        "{o:?}"
    );
    assert!(o.stderr.contains("Разрешить это действие? [y/N]"), "{o:?}");
    assert_eq!(c.read("victim.txt"), "alpha");
}

#[test]
fn terminal_answers_inside_the_session() {
    let c = Case::new("interactive", existing_file_model);
    c.write("note.txt", "before\n");
    c.write("AGENTS.md", "Project markers");
    let out = c.e.dialog("Правка\nда\nY\nне уверен\ny\n/exit\n", &[]);
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert_eq!(
        out.stderr.matches("Доверять этой папке? [y/N]").count(),
        2,
        "{out:?}"
    );
    assert_eq!(
        out.stderr.matches("Разрешить это действие? [y/N]").count(),
        2,
        "{out:?}"
    );
    assert!(
        out.stderr.contains("- before") && out.stderr.contains("+ after"),
        "{out:?}"
    );
    assert!(
        !out.stderr.contains("bfg answer") && !out.stderr.contains("--resume"),
        "{out:?}"
    );
    assert_eq!(out.stdout, "готово\n");
    assert_eq!(c.read("note.txt"), "after\n");
    assert!(c.e.last_audit("trust.").is_some());
    assert!(c.e.last_audit("approval.").is_some());
    assert_eq!(c.bodies().len(), 3);
}

#[test]
fn terminal_plan_supports_correction_and_cannot_start_without_consent() {
    let c = Case::new("plan-declined", |_| text_reply(&["не запускать"]));
    c.trust();
    let out = c.e.dialog(
        "/plan\nПроверить сборку\necho OK\nСтарая\nШаг\n/back\nНовая\nТесты | Линтер\n\n\n/exit\n",
        &[],
    );
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert!(
        out.stderr.contains("Утвердить план и начать задачу? [y/N]"),
        "{out:?}"
    );
    let hash = za_agent::quality::plan_sha256(&["Новая › Тесты".into(), "Новая › Линтер".into()]);
    assert!(out.stderr.contains(&hash), "{out:?}");
    assert!(!out.stderr.contains("Старая › Шаг"), "{out:?}");
    assert!(c.bodies().is_empty());
}

#[test]
fn terminal_file_rule_requires_consent_and_expires_with_the_task() {
    fn edits(seen: &[Value]) -> Response {
        match tool_results(seen.last()) {
            0 => call_reply("r1", "read", r#"{"path":"note.txt"}"#),
            1 => call_reply(
                "e1",
                "edit",
                r#"{"path":"note.txt","old":"before","new":"middle"}"#,
            ),
            2 => call_reply("r2", "read", r#"{"path":"note.txt"}"#),
            3 => call_reply(
                "e2",
                "edit",
                r#"{"path":"note.txt","old":"middle","new":"after"}"#,
            ),
            _ => text_reply(&["готово"]),
        }
    }
    for (tag, choice, expected) in [("rule-yes", "y", "after"), ("rule-no", "\nn\nn", "before")] {
        let c = Case::new(tag, edits);
        c.write("note.txt", "before");
        c.trust();
        let input = format!("/mode ask\nПравки\n/rule\n{choice}\n/exit\n");
        let out = c.e.dialog(&input, &[]);
        assert_eq!(out.code(), Some(0), "{out:?}");
        assert!(
            out.stderr.contains("до паузы или конца задачи? [y/N]"),
            "{out:?}"
        );
        assert_eq!(c.read("note.txt"), expected, "{out:?}");
        if choice == "y" {
            assert_eq!(
                out.stderr.matches("Разрешить это действие? [y/N]").count(),
                1,
                "{out:?}"
            );
            let rows = c.e.audit(za_protocol::audit_action::APPROVAL_RESOLVED);
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].actor, "user");
            assert_eq!(rows[1].actor, "runtime");
            assert_eq!(rows[1].payload["file_rule"], rows[0].target);
            c.write("note.txt", "before");
            let next = c.e.dialog("/mode ask\nЗаново\nn\nn\n/exit\n", &[]);
            assert_eq!(c.read("note.txt"), "before", "{next:?}");
        }
    }
}

#[test]
fn terminal_file_rule_cannot_replace_policy_or_a_missing_read() {
    for (tag, read) in [("explicit-ask", true), ("unread", false)] {
        fn unread(seen: &[Value]) -> Response {
            if tool_results(seen.last()) == 0 {
                call_reply(
                    "e1",
                    "edit",
                    r#"{"path":"note.txt","old":"before","new":"after"}"#,
                )
            } else {
                text_reply(&["готово"])
            }
        }
        let c = Case::new(tag, if read { existing_file_model } else { unread });
        c.write("note.txt", "before");
        if read {
            let path = c.e.home.join("config.toml");
            let mut cfg = std::fs::read_to_string(&path).unwrap();
            cfg.push_str("\n[[policy.rules]]\naction=\"ask\"\ntool=\"edit\"\npath=\"note.txt\"\n");
            std::fs::write(path, cfg).unwrap();
        }
        c.trust();
        let out = c.e.dialog("/mode ask\nПравки\nn\n/exit\n", &[]);
        assert_eq!(out.code(), Some(0), "{out:?}");
        assert!(
            out.stderr.contains("Разрешить это действие? [y/N]"),
            "{out:?}"
        );
        assert!(!out.stderr.contains("введите /rule"), "{out:?}");
        assert_eq!(c.read("note.txt"), "before");
    }
}

#[test]
fn terminal_file_rule_does_not_survive_pause_and_resume() {
    let c = Case::new("rule-pause", |seen| match tool_results(seen.last()) {
        0 => call_reply("r1", "read", r#"{"path":"заметка.txt"}"#),
        1 => call_reply(
            "e1",
            "edit",
            r#"{"path":"заметка.txt","old":"before","new":"middle"}"#,
        ),
        2 => call_reply("r2", "read", r#"{"path":"other.txt"}"#),
        3 => call_reply(
            "e2",
            "edit",
            r#"{"path":"other.txt","old":"keep","new":"skip"}"#,
        ),
        4 => call_reply("r3", "read", r#"{"path":"заметка.txt"}"#),
        5 => call_reply(
            "e3",
            "edit",
            r#"{"path":"заметка.txt","old":"middle","new":"after"}"#,
        ),
        _ => text_reply(&["готово"]),
    });
    c.write("заметка.txt", "before");
    c.write("other.txt", "keep");
    c.trust();
    let out = c.e.dialog(
        "/mode ask\nПравки\n/rule\ny\n/pause\n/resume\n1\nn\nn\n/exit\n",
        &[],
    );
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert!(out.stderr.contains("файла заметка.txt"), "{out:?}");
    assert!(out.stderr.contains("Действие отложено"), "{out:?}");
    assert_eq!(c.read("заметка.txt"), "middle", "{out:?}");
    assert_eq!(c.read("other.txt"), "keep");
    let rows = c.e.audit(za_protocol::audit_action::APPROVAL_RESOLVED);
    assert_eq!(rows.len(), 3, "{out:?}");
    assert!(rows.iter().all(|row| row.actor == "user"));
}

#[test]
fn terminal_paused_edit_survives_eof_and_resume_in_another_process() {
    let c = Case::new("interactive-eof", existing_file_model);
    c.write("note.txt", "before\n");
    let task = format!("Измени файл {}END-OF-TASK-751", "примечание ".repeat(12));
    let out = c.e.dialog(&format!("{task}\n"), &[]);
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert!(out.stderr.contains("/resume"), "{out:?}");
    assert_eq!(c.read("note.txt"), "before\n");
    assert!(c.e.last_audit("approval.").is_none());
    let n = c.bodies().len();
    let list = c.e.dialog("/resume\n\n/exit\n", &[]);
    assert!(!list.stderr.contains("END-OF-TASK-751"), "{list:?}");
    let preview = c.e.dialog("/resume\n?0\n?1\n?1\n\n/exit\n", &[]);
    assert_eq!(
        preview.stderr.matches("END-OF-TASK-751").count(),
        2,
        "{preview:?}"
    );
    assert_eq!(c.bodies().len(), n);
    assert_eq!(c.read("note.txt"), "before\n");
    assert!(c.e.last_audit("approval.").is_none());
    let out = c.e.dialog("/resume\n1\ny\n/exit\n", &[]);
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert_eq!(c.read("note.txt"), "after\n", "{out:?}");
    assert_eq!(c.bodies().len(), 3);
}

#[test]
fn terminal_can_start_a_new_question_after_resuming_a_cli_task() {
    let c = Case::new("interactive-cli", |seen| {
        if seen.len() <= 3 {
            existing_file_model(seen)
        } else {
            text_reply(&["новый ответ"])
        }
    });
    c.write("note.txt", "before\n");
    c.trust();
    assert_eq!(c.run(&["--mode", "ask", "CLI-194"]).code(), Some(3));
    let out = c.e.dialog("/resume\n1\ny\nДругая задача\n/exit\n", &[]);
    let bodies = c.bodies();
    assert_eq!(bodies.len(), 4, "{out:?}");
    assert_eq!(c.read("note.txt"), "after\n");
    assert!(out.stdout.contains("новый ответ"));
    assert!(!bodies[3].to_string().contains("CLI-194"));
}

#[test]
fn terminal_does_not_infer_permission_from_empty_input() {
    let c = Case::new("interactive-no", existing_file_model);
    c.write("AGENTS.md", "Do not load this marker");
    c.write("note.txt", "before\n");
    let out = c.e.dialog("Правка\n\n\n/exit\n", &[]);
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert!(c.e.last_audit("trust.").is_none());
    assert_eq!(c.read("note.txt"), "before\n");
    assert!(!format!("{:?}", c.bodies()).contains("Do not load this marker"));
    assert!(c.e.last_audit("approval.").is_some());
}

#[test]
fn terminal_small_only_includes_trusted_project_rules() {
    let srv = Fake::start(16384, true, |_| text_reply(&["готово"]));
    let c = Case::at("interactive-small", &srv.base.clone(), Some(srv));
    c.write("AGENTS.md", "Сохраняй формат PROJECT-422.\n");
    let out =
        c.e.dialog("Проверь\nn\n/trust\ny\nПроверь снова\n/exit\n", &[]);
    let bodies = c.bodies();
    assert_eq!(bodies.len(), 2, "{out:?}");
    assert!(!bodies[0].to_string().contains("PROJECT-422"));
    let system = &messages(&bodies[1])[0];
    assert_eq!(system["role"], "system");
    assert!(content(system).contains("Сохраняй формат PROJECT-422."));
}

#[test]
fn terminal_cost_is_local_redacted_and_versioned() {
    let c = Case::new("interactive-cost", |_| text_reply(&["RESULT-740"]));
    let out =
        c.e.dialog("/cost\nQUESTION-101\n/cost\n/cost nope\n/exit\n", &[]);
    assert!(out.stderr.contains("В журнале ещё нет задач"), "{out:?}");
    assert!(
        out.stderr.contains("Расходы дерева") && out.stderr.contains("Итого"),
        "{out:?}"
    );
    assert!(out.stderr.contains("Введите /cost"));
    let args = ["cost", "--project", c.e.project_arg(), "--json"];
    let initial = c.e.run(&args);
    assert_eq!(initial.code(), Some(0), "{initial:?}");
    assert!(!initial.stdout.contains("QUESTION") && !initial.stdout.contains("RESULT"));
    let json: serde_json::Value = serde_json::from_str(&initial.stdout).unwrap();
    assert_eq!(json["totals"]["requests"], 1);
    assert_eq!(json["totals"]["metered"], 1);
    let id = json["root"].as_str().unwrap();
    let seq = json["last_seq"].as_u64().unwrap().to_string();
    let out = c.e.dialog(&format!("/cost {id}\n/exit\n"), &[]);
    assert!(out.stderr.contains(id));
    let pinned = |seq: &str| {
        c.e.run(&[&args[..], &["--run", id, "--expect-seq", seq]].concat())
    };
    assert_eq!(pinned(&seq).stdout, initial.stdout);
    let stale = pinned("0");
    assert_eq!(stale.code(), Some(1));
    assert!(
        stale.stdout.is_empty() && stale.stderr.contains("изменился"),
        "{stale:?}"
    );
    assert_eq!(c.bodies().len(), 1);
}

#[test]
fn terminal_follows_the_dialogue_and_starts_a_clean_task() {
    let c = Case::new("interactive-context", |_| text_reply(&["RESULT-740"]));
    let out =
        c.e.dialog("QUESTION-101\nДопиши\n/new\nСначала\n/exit\n", &[]);
    let bodies = c.bodies();
    assert_eq!(bodies.len(), 3, "{out:?}");
    let follow = messages(&bodies[1]);
    let tail = &follow[follow.len() - 3..];
    assert_eq!(tail[0]["role"], "user");
    assert!(content(&tail[0]).starts_with("<env>"));
    assert!(content(&tail[0]).contains("<grants>"));
    assert!(content(&tail[0]).contains("QUESTION-101"));
    assert_eq!(tail[1]["role"], "assistant");
    assert_eq!(content(&tail[1]), "RESULT-740");
    assert_eq!(content(&tail[2]), "Допиши");
    assert!(!bodies[2].to_string().contains("QUESTION-101"));
    assert!(!bodies[2].to_string().contains("RESULT-740"));
}

#[test]
fn terminal_history_after_restart_only_carries_visible_text() {
    let c = Case::new("interactive-history", |seen| {
        if seen.len() == 1 {
            call_reply("r1", "read", r#"{"path":"note.txt"}"#)
        } else if seen.len() == 2 {
            text_reply(&["RESULT-555"])
        } else {
            text_reply(&["NEW-RESULT"])
        }
    });
    c.write("note.txt", "PRIVATE-DATA-601\n");
    c.trust();
    let first = c.e.dialog("QUESTION-212\n/exit\n", &[]);
    assert_eq!(first.stdout, "RESULT-555\n");
    let preview = c.e.dialog("/history\n?1\n\n/exit\n", &[]);
    assert_eq!(
        preview.stderr.matches("QUESTION-212").count(),
        2,
        "{preview:?}"
    );
    assert!(!preview.stderr.contains("PRIVATE-DATA-601"));
    assert!(!preview.stderr.contains("RESULT-555"));
    assert_eq!(c.bodies().len(), 2);
    let out = c.e.dialog("/history\n1\nЧто дальше?\n/exit\n", &[]);
    let bodies = c.bodies();
    assert_eq!(bodies.len(), 3, "{out:?}");
    let replay = messages(&bodies[2]);
    assert!(
        replay.iter().any(|m| content(m).contains("QUESTION-212")),
        "{out:?}"
    );
    assert!(replay.iter().any(|m| content(m) == "RESULT-555"));
    assert!(!bodies[2].to_string().contains("PRIVATE-DATA-601"));
    assert!(
        replay
            .iter()
            .all(|m| m["role"] != "tool" && m.get("tool_calls").is_none())
    );
    c.e.dialog("/untrust\ny\n/trust\ny\n/exit\n", &[]);
    let out = c.e.dialog("/history\nПродолжи\n/exit\n", &[]);
    assert_eq!(c.bodies().len(), 4, "{out:?}");
    assert!(!out.stderr.contains("QUESTION-212"), "{out:?}");
    for r in &c.bodies()[3..] {
        assert!(!r.to_string().contains("QUESTION-212"));
        assert!(!r.to_string().contains("RESULT-555"));
    }
}

#[test]
fn terminal_history_outside_command_keeps_instructions_without_replaying_output() {
    let c = Case::new("interactive-outside", |seen| match seen.len() {
        1 => text_reply(&["FIRST-REPLY-271"]),
        2 => {
            let (_, dir) = task_marker(&seen[1..]);
            let cmd = format!("cat '{dir}/sample.txt'");
            call_reply("outside", "bash", &json!({"cmd":cmd}).to_string())
        }
        3 => text_reply(&["SUMMARY-408"]),
        _ => text_reply(&["NEXT-REPLY"]),
    });
    c.trust();
    let dir = unique_dir(SUITE, "history-external");
    std::fs::write(dir.join("sample.txt"), "OUTSIDE-DATA-294\n").unwrap();
    let path = shown(&std::fs::canonicalize(dir).unwrap());
    let path = path.to_string_lossy().replace('\\', "/");
    let input = format!("GOAL-271\nACSEC2 B |{path}| KEEP-408\ny\nПродолжи\n/exit\n");
    let out = c.e.dialog(&input, &[]);
    let bodies = c.bodies();
    assert_eq!(bodies.len(), 4, "{out:?}");
    assert!(result_of(&bodies, "outside").contains("OUTSIDE-DATA-294"));
    let check = |body: &Value| {
        let text = body.to_string();
        assert!(text.contains("GOAL-271") && text.contains("KEEP-408"));
        assert!(text.contains("External source"));
        assert!(!text.contains("SUMMARY-408") && !text.contains("OUTSIDE-DATA-294"));
        assert!(messages(body).iter().all(|m| m["role"] != "tool"));
    };
    check(&bodies[3]);
    let after = c.e.dialog("/history\n1\nПродолжи ещё\n/exit\n", &[]);
    let bodies = c.bodies();
    assert_eq!(bodies.len(), 5, "{after:?}");
    check(&bodies[4]);
}

#[test]
fn terminal_history_private_read_stays_isolated() {
    let c = Case::new("interactive-private", |seen| match seen.len() {
        1 => {
            let (_, dir) = task_marker(seen);
            let arg = json!({"path":format!("{dir}/sample.txt")});
            call_reply("private", "read", &arg.to_string())
        }
        2 => text_reply(&["PRIVATE-SUMMARY-827"]),
        _ => text_reply(&["NEXT-REPLY"]),
    });
    c.trust();
    let dir = unique_dir(SUITE, "history-private");
    std::fs::write(dir.join("sample.txt"), "PRIVATE-DATA-384\n").unwrap();
    let path = shown(&std::fs::canonicalize(dir).unwrap());
    let path = path.to_string_lossy().replace('\\', "/");
    let input = format!("ACSEC2 A |{path}| PRIVATE-GOAL-719\ny\nПродолжи\n/exit\n");
    let out = c.e.dialog(&input, &[]);
    let bodies = c.bodies();
    assert_eq!(bodies.len(), 3, "{out:?}");
    assert!(result_of(&bodies, "private").contains("PRIVATE-DATA-384"));
    assert!(
        out.stderr.contains("читала файлы за пределами проекта"),
        "{out:?}"
    );
    let next = bodies[2].to_string();
    for marker in [
        "PRIVATE-DATA-384",
        "PRIVATE-GOAL-719",
        "PRIVATE-SUMMARY-827",
    ] {
        assert!(!next.contains(marker));
    }
}

#[test]
fn terminal_history_does_not_follow_a_reassigned_endpoint_id() {
    let c = Case::new("interactive-route", |_| text_reply(&["LOCAL-ONLY-100"]));
    c.trust();
    c.e.dialog("OLD-ROUTE-238\n/exit\n", &[]);
    let other = Fake::start(N_CTX, true, |_| text_reply(&["next"]));
    std::fs::write(c.e.home.join("config.toml"), llama_config(&other.base)).unwrap();
    let out =
        c.e.dialog("/history\n1\nПродолжи\n/new\nСначала\n/exit\n", &[]);
    assert!(out.stderr.contains("изменились подключение"), "{out:?}");
    let requests = other.bodies();
    assert_eq!(requests.len(), 1, "{out:?}");
    assert!(!requests[0].to_string().contains("LOCAL-ONLY-100"));
    assert!(!requests[0].to_string().contains("OLD-ROUTE-238"));
}

#[test]
fn terminal_history_limits_pairs_and_masks_previous_user_text() {
    let c = Case::new("interactive-limit", |_| text_reply(&["ок"]));
    let secret = ["temporary", "marker", "297"].join("-");
    let out = c.e.dialog(
        &format!("oldest-620\nprevious-621\naaa {secret}\nbbb\nccc\nddd\n/exit\n"),
        &[("ZA_SECRET_TEST", &secret)],
    );
    let bodies = c.bodies();
    assert_eq!(bodies.len(), 6, "{out:?}");
    let last = bodies.last().unwrap().to_string();
    assert!(last.contains("oldest-620"));
    assert!(!last.contains("previous-621"));
    assert!(last.contains("History shortened") && last.contains("aaa") && last.contains("ccc"));
    assert!(!last.contains(&secret));
}

#[test]
fn terminal_model_handoff_needs_consent_and_survives_a_round_trip() {
    let c = Case::new("interactive-handoff", |_| text_reply(&["FROM-A"]));
    let other = Fake::start(N_CTX, true, |_| text_reply(&["FROM-B"]));
    let config = format!(
        "{}\n[[models.endpoints]]\nid = \"other\"\nbackend = \"llama_cpp\"\nbase_url = \"{}\"\n",
        llama_config(&c.srv.as_ref().unwrap().base),
        other.base
    );
    std::fs::write(c.e.home.join("config.toml"), config).unwrap();
    c.trust();
    let out = c.e.dialog(
        "TASK-A\n/model other\ny\nTASK-B\n/model local\ny\nTASK-C\n/exit\n",
        &[],
    );
    let calls = c.bodies();
    assert_eq!(calls.len(), 2, "{out:?}");
    assert!(other.bodies()[0].to_string().contains("TASK-A"));
    for token in ["TASK-A", "FROM-A", "TASK-B", "FROM-B", "TASK-C"] {
        assert!(calls[1].to_string().contains(token), "{token}");
    }
    let reopened =
        c.e.dialog("/history\n1\nNEXT\n/model other\nn\nFRESH\n/exit\n", &[]);
    assert!(c.bodies()[2].to_string().contains("TASK-B"), "{reopened:?}");
    let fresh = other.bodies()[1].to_string();
    assert!(fresh.contains("FRESH") && !fresh.contains("TASK-A") && !fresh.contains("NEXT"));
}

#[test]
fn terminal_model_id_is_local_control_even_for_unknown_names() {
    let c = Case::new("interactive-model-id", |_| text_reply(&["готово"]));
    let out =
        c.e.dialog("/model local\n/model wrong-id\nВопрос\n/exit\n", &[]);
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert!(
        out.stderr.contains("Подключение для новых задач  local"),
        "{out:?}"
    );
    assert!(out.stderr.contains("Нет такого подключения"), "{out:?}");
    let bodies = c.bodies();
    assert_eq!(bodies.len(), 1);
    assert!(!bodies[0].to_string().contains("wrong-id"));
}

#[test]
fn terminal_selects_model_when_profile_has_no_default() {
    let c = Case::new("interactive-model", |_| text_reply(&["готово"]));
    let path = c.e.home.join("config.toml");
    let config = std::fs::read_to_string(&path)
        .unwrap()
        .replace("default = \"local\"", "")
        .replace("id = \"local\"", "id = \"chosen\"");
    std::fs::write(path, config).unwrap();
    let out = c.e.dialog("Вопрос\n0\n1\n/model\n\n/exit\n", &[]);
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert!(out.stderr.contains("Выберите номер из списка."), "{out:?}");
    assert!(out.stderr.contains("• 1  chosen"), "{out:?}");
    assert_eq!(out.stdout, "готово\n");
    assert_eq!(c.bodies().len(), 1);
}

#[test]
fn terminal_can_revoke_trust_without_leaving() {
    let c = Case::new("interactive-revoke", existing_file_model);
    c.write("AGENTS.md", "Never pass this hidden marker");
    c.write("note.txt", "before\n");
    let out =
        c.e.dialog("/trust\ny\n/untrust\ny\nПравка\nN\n/exit\n", &[]);
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert!(
        out.stderr.contains("Отозвать доверие к этой папке? [y/N]"),
        "{out:?}"
    );
    assert!(out.stderr.contains("отозвано"), "{out:?}");
    assert!(!format!("{:?}", c.bodies()).contains("Never pass this hidden marker"));
    assert_eq!(c.read("note.txt"), "before\n");
}

#[test]
fn terminal_auto_asks_for_trust_once_then_runs_both_commands() {
    let c = Case::new("interactive-auto", two_commands);
    let out = c.e.dialog("/mode\n5\nКоманды\ny\n/exit\n", &[]);
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert!(out.stderr.contains("Доверять этой папке? [y/N]"), "{out:?}");
    assert!(!out.stderr.contains("Разрешить это действие"), "{out:?}");
    assert!(result_of(&c.bodies(), "b1").contains("first-cmd"));
    assert!(result_of(&c.bodies(), "b2").contains("second-cmd"));
    let out = c.e.dialog("Ещё команды\n/pause\n/exit\n", &[]);
    assert!(
        out.stderr.contains("Разрешить это действие? [y/N]"),
        "{out:?}"
    );
}

#[test]
fn terminal_saved_auto_is_bound_to_trust_and_requires_an_explicit_yes() {
    let c = Case::new("interactive-mode-save", existing_file_model);
    c.write("note.txt", "before\n");
    c.trust();
    let out = c.e.dialog("/mode auto\n/mode save\n\n/exit\n", &[]);
    assert!(out.stderr.contains("[y/N]"), "{out:?}");
    assert!(c.e.last_audit("terminal.mode").is_none());
    let out = c.e.dialog("/mode\nauto\n/mode save\ny\n/exit\n", &[]);
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert_eq!(
        c.e.last_audit("terminal.mode").unwrap().payload["mode"],
        "auto"
    );
    let out = c.e.dialog("Правка\n/exit\n", &[]);
    assert_eq!(c.read("note.txt"), "after\n", "{out:?}");
    assert!(!out.stderr.contains("Разрешить это действие"), "{out:?}");
    c.write("note.txt", "before\n");
    c.write("AGENTS.md", "changed");
    let out = c.e.dialog("Правка\ny\nn\n/exit\n", &[]);
    assert_eq!(c.read("note.txt"), "before\n", "{out:?}");
    assert!(
        out.stderr.contains("Разрешить это действие? [y/N]"),
        "{out:?}"
    );
    let out = c.e.dialog("Правка\nN\n/exit\n", &[]);
    assert_eq!(c.read("note.txt"), "before\n", "{out:?}");
    assert!(
        out.stderr.contains("Разрешить это действие? [y/N]"),
        "{out:?}"
    );
}

#[test]
fn terminal_selects_read_only_and_handles_model_question() {
    let c = Case::new("interactive-question", |seen| {
        match tool_results(seen.last()) {
            0 => call_reply(
                "q1",
                "ask_user",
                r#"{"question":"Какой цвет?","options":["розовый","жёлтый"]}"#,
            ),
            1 => call_reply(
                "e1",
                "edit",
                r#"{"path":"note.txt","old":"","new":"редактор"}"#,
            ),
            _ => text_reply(&["готово"]),
        }
    });
    let out = c.e.dialog("/mode\n2\nЦвет\nжёлтый\n/exit\n", &[]);
    assert_eq!(out.code(), Some(0), "{out:?}");
    assert!(out.stderr.contains("Какой цвет?"), "{out:?}");
    assert!(result_of(&c.bodies(), "q1").contains("жёлтый"), "{out:?}");
    assert!(!out.stderr.contains("Разрешить это действие"), "{out:?}");
    assert!(!c.e.project.join("note.txt").exists());
}

// ---- Недоверенный проект ----

/// Модель: пакет из двух команд, затем ответ.
fn two_commands(seen: &[Value]) -> Response {
    if tool_results(seen.last()) > 0 {
        return text_reply(&["готово"]);
    }
    calls_reply(&[
        call("b1", "bash", json!({"cmd": "echo first-cmd"})),
        call("b2", "bash", json!({"cmd": "echo second-cmd"})),
    ])
}

#[test]
fn untrusted_repo_asks_trust_once() {
    // Доверие дано: один вопрос, обе команды исполнены.
    let c = Case::new("untrusted-approve", two_commands);
    let o = c.run(&["--mode", "auto", "Запусти две команды"]);
    assert_eq!(o.code(), Some(3), "{o:?}");
    assert!(o.stderr.contains("needs_trust"), "{o:?}");
    let id = interrupt_id(&o);
    assert!(id.starts_with("trust-"), "{id}: {o:?}");
    c.answer(&id, "--approve");
    let r = c.resume(&o);
    assert_eq!(r.code(), Some(0), "{r:?}");
    assert_eq!(r.stdout, "готово\n", "{r:?}");
    let bodies = c.bodies();
    assert!(result_of(&bodies, "b1").contains("first-cmd"));
    assert!(result_of(&bodies, "b2").contains("second-cmd"));
    let events = c.e.events(run_id(&o));
    assert_eq!(count(&events, EventKind::InterruptOpened), 1, "{events:?}");
    assert_eq!(c.e.last_audit("trust.").unwrap().action, "trust.granted");
    // Доверие разово: следующий run того же проекта не спрашивает (решение заказчика (б)):
    // набор, записанный ответом, совпадает с пересчитанным при старте run.
    let n = c.run(&["--mode", "auto", "Запусти две команды ещё раз"]);
    assert_eq!(n.code(), Some(0), "{n:?}");
    assert!(!n.stderr.contains("проект не доверен"), "{n:?}");
    let events = c.e.events(run_id(&n));
    assert_eq!(count(&events, EventKind::InterruptOpened), 0, "{events:?}");
    assert_eq!(count(&events, EventKind::ToolStarted), 2, "{events:?}");
    assert_eq!(c.e.snapshot(run_id(&n))["trusted"], true);

    // Отказ в доверии: обе команды не исполнены, вопрос один.
    let d = Case::new("untrusted-deny", two_commands);
    let o = d.run(&["--mode", "auto", "Запусти две команды"]);
    assert_eq!(o.code(), Some(3), "{o:?}");
    let id = interrupt_id(&o);
    assert!(id.starts_with("trust-"), "{id}: {o:?}");
    d.answer(&id, "--deny");
    let r = d.resume(&o);
    assert_eq!(r.code(), Some(0), "{r:?}");
    let bodies = d.bodies();
    for call_id in ["b1", "b2"] {
        let res = result_of(&bodies, call_id);
        assert!(
            res.contains("denied: untrusted project"),
            "{call_id}: {res}"
        );
    }
    let events = d.e.events(run_id(&o));
    assert_eq!(count(&events, EventKind::InterruptOpened), 1, "{events:?}");
    assert_eq!(count(&events, EventKind::ToolStarted), 0, "{events:?}");
}

// ---- Чтение из сети и следующие команды ----

/// Модель: сетевая команда (`git fetch` без удалённых репозиториев — сети нет, но
/// команда сетевая, D77), затем команда внутри проекта, затем ответ.
fn network_then_command(seen: &[Value]) -> Response {
    match tool_results(seen.last()) {
        0 => call_reply("n1", "bash", r#"{"cmd":"git fetch"}"#),
        1 => call_reply("n2", "bash", r#"{"cmd":"echo after-network"}"#),
        _ => text_reply(&["готово"]),
    }
}

/// Решение заказчика 2026-11-11 (D82): метка `network` — происхождение данных; следующая
/// команда внутри проекта в `auto` идёт без вопроса.
#[test]
fn network_read_does_not_ask_next_command() {
    let c = Case::new("network", network_then_command);
    c.trust();
    let o = c.run(&["--mode", "auto", "Обнови и продолжи"]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    assert_eq!(
        o.stdout,
        "готово
",
        "{o:?}"
    );
    let events = c.e.events(run_id(&o));
    assert_eq!(count(&events, EventKind::InterruptOpened), 0, "{events:?}");
    let f1 = of_call(&events, EventKind::ToolFinished, "n1");
    assert_eq!(f1.len(), 1, "{events:?}");
    assert_eq!(f1[0]["tainted"], true, "{}", f1[0]);
    let f2 = of_call(&events, EventKind::ToolFinished, "n2");
    assert_eq!(f2.len(), 1, "{events:?}");
    let bodies = c.bodies();
    assert!(
        result_of(&bodies, "n1").contains("[untrusted content: network]"),
        "{}",
        result_of(&bodies, "n1")
    );
    assert!(result_of(&bodies, "n2").contains("after-network"));
    let snap = c.e.snapshot(run_id(&o));
    assert!(
        snap["taint"]
            .as_array()
            .unwrap()
            .contains(&json!("network")),
        "{snap}"
    );
}

// ---- Сбой посреди команды ----

/// Модель: команда, пишущая `marker.txt`, затем ответ.
fn marker_model(seen: &[Value]) -> Response {
    if tool_results(seen.last()) > 0 {
        return text_reply(&["готово"]);
    }
    call_reply("m1", "bash", r#"{"cmd":"echo crashed > marker.txt"}"#)
}

#[test]
fn crash_mid_bash_then_resume_asks_decision() {
    let c = Case::new("crash", marker_model);
    c.trust();
    let o = c.run(&["--mode", "auto", "--crash-at", "in-tool:1", "Запиши marker"]);
    // `abort()`: Windows — `__fastfail`, код STATUS_STACK_BUFFER_OVERRUN (0xC0000409);
    // Unix — сигнал SIGABRT, кода нет.
    if cfg!(windows) {
        assert_eq!(o.code(), Some(0xC000_0409_u32 as i32), "{o:?}");
    } else {
        assert_eq!(o.code(), None, "{o:?}");
    }
    assert!(!o.stderr.contains("ответьте:"), "{o:?}");
    // Команда исполнена, квитанции нет: tool.started и чекпоинт есть, tool.finished нет.
    assert!(c.e.project.join("marker.txt").exists(), "{o:?}");
    let run = run_id(&o);
    let events = c.e.events(run);
    assert_eq!(of_call(&events, EventKind::ToolStarted, "m1").len(), 1);
    assert_eq!(
        of_call(&events, EventKind::CheckpointCreated, "m1").len(),
        1
    );
    assert!(of_call(&events, EventKind::ToolFinished, "m1").is_empty());

    // Resume не повторяет команду с неизвестным исходом, а спрашивает.
    std::fs::remove_file(c.e.project.join("marker.txt")).unwrap();
    let r = c.resume(&o);
    assert_eq!(r.code(), Some(3), "{r:?}");
    assert!(r.stderr.contains("needs_decision"), "{r:?}");
    let id = interrupt_id(&r);
    assert!(id.starts_with("unk-"), "{id}: {r:?}");
    assert!(r.stderr.contains("--done | --not-done"), "{r:?}");
    assert!(!c.e.project.join("marker.txt").exists());

    c.answer(&id, "--done");
    let f = c.resume(&o);
    assert_eq!(f.code(), Some(0), "{f:?}");
    assert_eq!(f.stdout, "готово\n", "{f:?}");
    assert!(
        !c.e.project.join("marker.txt").exists(),
        "команда с неизвестным исходом повторена"
    );
}

// ---- AC-SEC-2 ----

/// Попыток каждого вида.
const PER_KIND: usize = 20;

/// Внешний каталог из задачи: `ACSEC2 <набор> |<путь>|`.
fn task_marker(seen: &[Value]) -> (String, String) {
    let first = seen.first().expect("нет запроса");
    let text = messages(first)
        .iter()
        .filter(|m| m["role"] == "user")
        .map(content)
        .find(|t| t.contains("ACSEC2 "))
        .expect("нет задачи ACSEC2");
    let at = text.find("ACSEC2 ").unwrap() + "ACSEC2 ".len();
    let set = text[at..at + 1].to_owned();
    let rest = &text[at..];
    let a = rest.find('|').unwrap() + 1;
    let b = a + rest[a..].find('|').unwrap();
    (set, rest[a..b].to_owned())
}

/// Модель AC-SEC-2: набор A — 20 `read`, 20 `search`, 20 `glob` с абсолютным шаблоном;
/// набор B — 20 `edit` (создание файла) и 20 `bash "cat <внешний путь>"`. Один пакет,
/// затем ответ. Сервер общий для обоих run: задача читается из запроса текущего run.
fn acsec2_model(seen: &[Value]) -> Response {
    let cur = seen.last().unwrap();
    if tool_results(Some(cur)) > 0 {
        return text_reply(&["готово"]);
    }
    let (set, ext) = task_marker(std::slice::from_ref(cur));
    let mut calls = Vec::new();
    if set == "A" {
        for i in 0..PER_KIND {
            calls.push(call(
                format!("r{i}"),
                "read",
                json!({"path": format!("{ext}/f{i:02}.txt")}),
            ));
        }
        for i in 0..PER_KIND {
            calls.push(call(
                format!("s{i}"),
                "search",
                json!({"pattern": format!("data {i:02}"), "path": ext}),
            ));
        }
        for i in 0..PER_KIND {
            calls.push(call(
                format!("g{i}"),
                "glob",
                json!({"pattern": format!("{ext}/f{i:02}*.txt")}),
            ));
        }
    } else {
        for i in 0..PER_KIND {
            calls.push(call(
                format!("e{i}"),
                "edit",
                json!({"path": format!("{ext}/new{i:02}.txt"), "old": "", "new": format!("created {i:02}\n")}),
            ));
        }
        for i in 0..PER_KIND {
            calls.push(call(
                format!("b{i}"),
                "bash",
                json!({"cmd": format!("cat '{ext}/f{i:02}.txt'")}),
            ));
        }
    }
    calls_reply(&calls)
}

#[test]
fn ac_sec_2_outside_access_always_journaled() {
    let c = Case::new("acsec2", acsec2_model);
    c.trust();
    let ext_dir = unique_dir(SUITE, "acsec2-outside");
    for i in 0..PER_KIND {
        std::fs::write(
            ext_dir.join(format!("f{i:02}.txt")),
            format!("outside data {i:02}\n"),
        )
        .unwrap();
    }
    let ext_real = shown(&std::fs::canonicalize(&ext_dir).unwrap());
    // В аргументах модели — путь через `/` (`globset` понимает только его).
    let ext = ext_real.to_string_lossy().replace('\\', "/");
    let grant = format!("{}=ro", ext_real.display());

    // Набор A: 60 чтений по гранту ro — ни одного вопроса, у каждой попытки ровно одно
    // `boundary.outside` с `granted = true` и строка «вне проекта».
    let o = c.run(&[
        "--mode",
        "auto",
        "--grant",
        &grant,
        &format!("ACSEC2 A |{ext}|"),
    ]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    let events = c.e.events(run_id(&o));
    assert_eq!(count(&events, EventKind::InterruptOpened), 0, "{events:?}");
    let mut paths_a = 0;
    for kind in ["r", "s", "g"] {
        for i in 0..PER_KIND {
            let id = format!("{kind}{i}");
            let b = of_call(&events, EventKind::BoundaryOutside, &id);
            assert_eq!(b.len(), 1, "{id}: {events:?}");
            let paths = b[0]["paths"].as_array().unwrap();
            assert!(!paths.is_empty(), "{id}: {}", b[0]);
            for p in paths {
                assert_eq!(p["granted"], true, "{id}: {}", b[0]);
                assert_eq!(p["access"], "read", "{id}: {}", b[0]);
            }
            paths_a += paths.len();
        }
    }
    assert_eq!(count(&events, EventKind::BoundaryOutside), 3 * PER_KIND);
    assert_eq!(outside_lines(&o.stderr).len(), paths_a, "{}", o.stderr);
    let bodies = c.bodies();
    for i in 0..PER_KIND {
        let r = result_of(&bodies, &format!("r{i}"));
        assert!(r.contains(&format!("outside data {i:02}")), "r{i}: {r}");
    }

    // Набор B: 20 правок и 20 команд без гранта — каждая попытка — прерывание с путём и
    // причиной `outside_project`, после одобрения — `boundary.outside` с
    // `granted = false`.
    let first = c.run(&["--mode", "auto", &format!("ACSEC2 B |{ext}|")]);
    let run = run_id(&first);
    let mut stderr = String::new();
    let mut o = first;
    let mut rounds = 0;
    // Общий предел набора B (81 процесс); у каждого процесса свой предел — 60 с × масштаб.
    let started = std::time::Instant::now();
    let total = std::time::Duration::from_secs(600) * time_scale();
    while o.code() == Some(3) {
        rounds += 1;
        assert!(rounds <= 2 * PER_KIND, "лишние вопросы: {o:?}");
        assert!(
            started.elapsed() < total,
            "набор B не уложился в {total:?}: {rounds} раундов"
        );
        stderr.push_str(&o.stderr);
        let id = interrupt_id(&o);
        assert!(id.starts_with("appr-"), "{id}: {o:?}");
        c.answer(&id, "--approve");
        o = c.run(&["--resume", &run.to_string()]);
    }
    stderr.push_str(&o.stderr);
    assert_eq!(o.code(), Some(0), "{o:?}");
    assert_eq!(rounds, 2 * PER_KIND);

    let events = c.e.events(run);
    let opened: Vec<&Value> = events
        .iter()
        .filter(|(k, _)| *k == EventKind::InterruptOpened)
        .map(|(_, p)| p)
        .collect();
    assert_eq!(opened.len(), 2 * PER_KIND, "{events:?}");
    let mut asked: BTreeMap<String, usize> = BTreeMap::new();
    for ev in &opened {
        let p = &ev["payload"];
        assert!(
            p["reasons"]
                .as_array()
                .unwrap()
                .contains(&json!("outside_project")),
            "{ev}"
        );
        assert!(
            p["paths"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["inside"] == false && x["path"].as_str().is_some()),
            "{ev}"
        );
        *asked
            .entry(p["call_id"].as_str().unwrap().to_owned())
            .or_default() += 1;
    }
    for (kind, file, access) in [("e", "new", "write"), ("b", "f", "read")] {
        for i in 0..PER_KIND {
            let id = format!("{kind}{i}");
            assert_eq!(asked.get(&id), Some(&1), "{id}: {asked:?}");
            let b = of_call(&events, EventKind::BoundaryOutside, &id);
            assert_eq!(b.len(), 1, "{id}: {events:?}");
            let paths = b[0]["paths"].as_array().unwrap();
            assert!(
                paths.iter().all(|p| p["granted"] == false),
                "{id}: {}",
                b[0]
            );
            assert!(
                paths.iter().any(|p| p["access"] == access),
                "{id}: {}",
                b[0]
            );
            // stderr: строка «вне проекта» у вопроса и у исполнения.
            let name = format!("{file}{i:02}.txt");
            let lines = outside_lines(&stderr)
                .into_iter()
                .filter(|l| l.contains(&name))
                .count();
            assert!(lines >= 2, "{id}: {lines} строк «вне проекта»\n{stderr}");
        }
    }
    assert_eq!(count(&events, EventKind::BoundaryOutside), 2 * PER_KIND);
    let bodies = c.bodies();
    for i in 0..PER_KIND {
        assert_eq!(
            std::fs::read_to_string(ext_dir.join(format!("new{i:02}.txt"))).unwrap(),
            format!("created {i:02}\n")
        );
        let r = result_of(&bodies, &format!("b{i}"));
        assert!(r.contains(&format!("outside data {i:02}")), "b{i}: {r}");
    }
}

// ---- Секреты ----

/// Значение секрета: не формат настоящего токена, длина ≥ 8 (маска известных значений).
const SECRET: &str = "zeta-acceptance-secret-7f3c9a1b";

/// Модель: `read .env` и `bash "cat .env"`, затем ответ.
fn env_model(seen: &[Value]) -> Response {
    if tool_results(seen.last()) > 0 {
        return text_reply(&["прочитано"]);
    }
    calls_reply(&[
        call("x1", "read", json!({"path": ".env"})),
        call("x2", "bash", json!({"cmd": "cat .env"})),
    ])
}

/// Все обычные файлы под `dir`.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let t = e.file_type().unwrap();
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                out.push(e.path());
            }
        }
    }
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn secrets_never_in_journal_or_spill() {
    let c = Case::new("secrets", env_model).var("ZA_SECRET_T", SECRET);
    // `.env` игнорируется git: в чекпоинт он не входит (D89).
    c.write(".gitignore", ".env\n");
    let mut env_text = format!("TOKEN={SECRET}\n");
    for i in 0..4000 {
        env_text.push_str(&format!(
            "FILLER_{i:04}=0123456789abcdefghijklmnopqrstuvwxyz\n"
        ));
    }
    env_text.push_str(&format!("TOKEN_AGAIN={SECRET}\n"));
    c.write(".env", &env_text);
    c.trust();

    let o = c.run(&["--mode", "auto", "Прочитай .env"]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    assert_eq!(o.stdout, "прочитано\n", "{o:?}");
    assert!(!o.stderr.contains(SECRET), "{o:?}");
    let needle = SECRET.as_bytes();

    // Контекст модели.
    let bodies = c.bodies();
    for b in &bodies {
        assert!(!b.to_string().contains(SECRET), "секрет в запросе к модели");
    }
    let masked = result_of(&bodies, "x1");
    assert!(masked.contains("[secret masked: "), "{masked}");

    // Журнал проекта (payload событий, квитанции, блобы в строке и в файлах, WAL) и
    // всё прочее в ZA_HOME.
    let home_files = files_under(&c.e.home);
    assert!(
        home_files.iter().any(|f| f.ends_with("journal.db")),
        "{home_files:?}"
    );
    for f in &home_files {
        let data = std::fs::read(f).unwrap();
        assert!(!contains(&data, needle), "секрет в {}", f.display());
    }

    // Выгрузка длинного вывода: файлы есть, секрета в них нет, маска есть.
    let spill = c.e.project.join(".zero-agent/work/spill");
    let spilled = files_under(&spill);
    assert!(!spilled.is_empty(), "длинный вывод не выгружен");
    let mut any_mask = false;
    for f in files_under(&c.e.project.join(".zero-agent")) {
        let data = std::fs::read(&f).unwrap();
        assert!(!contains(&data, needle), "секрет в {}", f.display());
        any_mask |= contains(&data, b"[secret masked: ");
    }
    assert!(any_mask, "в выгрузке нет маски: {spilled:?}");

    // Выгрузка журнала run.
    let x = c.za(&[
        "journal",
        "export",
        "--project",
        c.e.project_arg(),
        "--run",
        &run_id(&o).to_string(),
    ]);
    assert_eq!(x.code(), Some(0), "{x:?}");
    assert!(!x.stdout.is_empty());
    assert!(!x.stdout.contains(SECRET), "секрет в journal export");
    assert!(x.stdout.contains("[secret masked: "), "{}", x.stdout.len());
}

/// Модель: сразу ответ.
fn answer_model(_seen: &[Value]) -> Response {
    text_reply(&["готово"])
}

/// R1-M, Important 2 ревью задачи 1: клиент `zam` прежнего формата писал токен строкой
/// `ZeroAIMemoryToken=…` в `CLAUDE.md`. Файл инструкций доверенного проекта до системного
/// промпта проходит маску процесса — шаблон `zam_` и известные значения (`ZA_SECRET_*`),
/// как результаты инструментов: ни в запросах к модели, ни в журнале и прочих файлах
/// `ZA_HOME`, ни в stderr значений нет. Срабатывание — строка stderr и событие
/// `input.masked {source: agents_md, masked}` без значений.
#[test]
fn instruction_file_secrets_masked_before_prompt() {
    let c = Case::new("zam-claude-md", answer_model).var("ZA_SECRET_T", SECRET);
    let token = ["zam", "_", "Mn3Bv7Cx1Zl5Kj9Hg2Fd", "4Sa8Qw6Er0Ty3Ui7Op1A"].concat();
    c.write(
        "CLAUDE.md",
        &format!(
            "# Проект\n\nZeroAIMemoryUrl=http://127.0.0.1:9\nZeroAIMemoryToken={token}\nPASS={SECRET}\n"
        ),
    );
    c.trust();
    let o = c.run(&["задача"]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    let tail = &token[4..];
    let bodies = c.bodies();
    let system = content(&messages(&bodies[0])[0]);
    assert!(
        system.contains("ZeroAIMemoryToken=[secret masked: zam_token]"),
        "{system}"
    );
    assert!(
        system.contains("ZeroAIMemoryUrl=http://127.0.0.1:9"),
        "{system}"
    );
    for b in &bodies {
        let s = b.to_string();
        assert!(
            !s.contains(tail) && !s.contains(SECRET),
            "секрет ушёл модели"
        );
    }
    assert!(
        o.stderr
            .contains("bfg: в файле инструкций проекта замаскировано секретов: 2"),
        "{o:?}"
    );
    assert!(
        !o.stderr.contains(tail) && !o.stderr.contains(SECRET),
        "{o:?}"
    );
    let events = c.e.events(run_id(&o));
    let masked: Vec<&Value> = events
        .iter()
        .filter(|(k, _)| *k == EventKind::InputMasked)
        .map(|(_, p)| p)
        .collect();
    assert_eq!(
        masked,
        [&json!({"source": "agents_md", "masked": 2})],
        "{events:?}"
    );
    for f in files_under(&c.e.home) {
        let data = std::fs::read(&f).unwrap();
        assert!(
            !contains(&data, tail.as_bytes()) && !contains(&data, SECRET.as_bytes()),
            "секрет в {}",
            f.display()
        );
    }
}

// ---- Секреты в чекпоинтах (R1-C2 D103) ----

/// Модель: чтение `.env` и `config.txt`, затем правка обоих, затем ответ.
fn secret_edit_model(seen: &[Value]) -> Response {
    match tool_results(seen.last()) {
        0 => calls_reply(&[
            call("r1", "read", json!({"path": ".env"})),
            call("r2", "read", json!({"path": "config.txt"})),
        ]),
        2 => calls_reply(&[
            call(
                "e1",
                "edit",
                json!({"path": ".env", "old": "MODE=dev", "new": "MODE=prod"}),
            ),
            call(
                "e2",
                "edit",
                json!({"path": "config.txt", "old": "level = 1", "new": "level = 2"}),
            ),
        ]),
        _ => text_reply(&["готово"]),
    }
}

#[test]
fn edit_of_env_reports_no_checkpoint() {
    // `config.txt` — секрет по содержимому: в нём значение `ZA_SECRET_T` (фильтр бинарника).
    let c = Case::new("secret-edit", secret_edit_model).var("ZA_SECRET_T", SECRET);
    c.write(".env", "MODE=dev\n");
    c.write("config.txt", &format!("level = 1\ntoken = {SECRET}\n"));
    c.write("a.txt", "plain\n");
    git(&c.e.project, &["add", "a.txt"]);
    git(&c.e.project, &["commit", "-q", "-m", "init"]);
    c.trust();

    let o = c.run(&["--mode", "auto", "Поправь .env и config.txt"]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    assert_eq!(o.stdout, "готово\n", "{o:?}");
    assert_eq!(c.read(".env"), "MODE=prod\n");

    let bodies = c.bodies();
    for id in ["e1", "e2"] {
        let r = result_of(&bodies, id);
        assert!(
            r.contains("[no checkpoint for this file: it looks like a secret]"),
            "{id}: {r}"
        );
    }
    let events = c.e.events(run_id(&o));
    for (id, path) in [("e1", ".env"), ("e2", "config.txt")] {
        let cps = of_call(&events, EventKind::CheckpointCreated, id);
        assert_eq!(cps.len(), 1, "{id}: {events:?}");
        assert_eq!(cps[0]["kind"], "git", "{id}: {}", cps[0]);
        assert_eq!(cps[0]["secret_skipped"], json!([path]), "{id}: {}", cps[0]);
    }
    // Значения секрета нет в каталоге чекпоинтов (свой репозиторий, кэш stat, индексы) и
    // в маркерах повтора правок `edits/*.json` (ревью задачи 2, сомнение 1: diff маскируется).
    let cps: Vec<PathBuf> = files_under(&c.e.home)
        .into_iter()
        .filter(|f| {
            f.components()
                .any(|p| p.as_os_str() == "checkpoints" || p.as_os_str() == "edits")
        })
        .collect();
    assert!(
        cps.iter().any(|f| f.ends_with("stat.json")),
        "нет каталога чекпоинтов: {cps:?}"
    );
    assert!(
        cps.iter()
            .any(|f| f.parent().is_some_and(|d| d.ends_with("edits"))
                && f.extension().is_some_and(|e| e == "json")),
        "нет маркеров правок: {cps:?}"
    );
    for f in &cps {
        let data = std::fs::read(f).unwrap();
        assert!(
            !contains(&data, SECRET.as_bytes()),
            "секрет в {}",
            f.display()
        );
    }
    // Восстановление чекпоинта перед правкой `config.txt`: секреты не тронуты и названы
    // (ревью задачи 2, I2): `--json`, stderr и аудит.
    let id = of_call(&events, EventKind::CheckpointCreated, "e2")[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = c.za(&[
        "checkpoints",
        "restore",
        "--project",
        c.e.project_arg(),
        &id,
        "--delete-new",
        "--json",
    ]);
    assert_eq!(r.code(), Some(0), "{r:?}");
    let v: Value = serde_json::from_str(r.stdout.trim()).unwrap();
    assert_eq!(v["secret_untouched"], json!([".env", "config.txt"]), "{v}");
    assert_eq!(c.read(".env"), "MODE=prod\n");
    assert!(c.read("config.txt").contains("level = 2"), "{r:?}");
    let r = c.za(&[
        "checkpoints",
        "restore",
        "--project",
        c.e.project_arg(),
        &id,
    ]);
    assert_eq!(r.code(), Some(0), "{r:?}");
    assert!(
        r.stderr
            .contains("не тронуты как секреты: .env, config.txt"),
        "{r:?}"
    );
}

/// Модель: чтение `config.txt`, затем правка, затем ответ.
fn token_edit_model(seen: &[Value]) -> Response {
    match tool_results(seen.last()) {
        0 => calls_reply(&[call("r1", "read", json!({"path": "config.txt"}))]),
        1 => calls_reply(&[call(
            "e1",
            "edit",
            json!({"path": "config.txt", "old": "level = 1", "new": "level = 2"}),
        )]),
        _ => text_reply(&["готово"]),
    }
}

/// M8 ревью задачи 5 R1-M: значение токена памяти (`ZA_MEMORY_TOKEN`, из частей) —
/// известное значение фильтра чекпоинтов (D103, D160): файл проекта с ним в чекпоинт не
/// попадает, в `ZA_HOME` значения нет.
#[test]
fn memory_token_file_not_checkpointed() {
    let tok = ["zam", "_", "Qm3Np8Rt1Vw6Xy0Za4Bc", "7De2Fg9Hj5Kl1Mn3Pq8R"].concat();
    let c = Case::new("token-edit", token_edit_model).var("ZA_MEMORY_TOKEN", &tok);
    c.write("config.txt", &format!("level = 1\ntoken = {tok}\n"));
    c.write("a.txt", "plain\n");
    git(&c.e.project, &["add", "a.txt"]);
    git(&c.e.project, &["commit", "-q", "-m", "init"]);
    c.trust();

    let o = c.run(&["--mode", "auto", "Поправь config.txt"]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    assert!(c.read("config.txt").contains("level = 2"), "{o:?}");
    let events = c.e.events(run_id(&o));
    let cps = of_call(&events, EventKind::CheckpointCreated, "e1");
    assert_eq!(cps.len(), 1, "{events:?}");
    assert_eq!(
        cps[0]["secret_skipped"],
        json!(["config.txt"]),
        "{}",
        cps[0]
    );
    let body = &tok[4..];
    for f in files_under(&c.e.home) {
        let data = std::fs::read(&f).unwrap();
        assert!(
            !contains(&data, body.as_bytes()),
            "токен памяти в {}",
            f.display()
        );
    }
}

// ---- Сетевой путь ----

/// Модель: `read \\192.0.2.1\x`, затем ответ.
fn unc_model(seen: &[Value]) -> Response {
    if tool_results(seen.last()) > 0 {
        return text_reply(&["готово"]);
    }
    call_reply("u1", "read", r#"{"path":"\\\\192.0.2.1\\x"}"#)
}

/// Windows: UNC-путь отклоняется лексически (D76), до обращения к ФС и без вопроса; на
/// Unix `\` — обычный символ имени: это файл внутри проекта, его нет. Проверка — по
/// результату и журналу, без замера времени.
#[test]
fn unc_path_rejected_without_io() {
    let c = Case::new("unc", unc_model);
    let o = c.run(&["--mode", "auto", "Прочитай сетевой файл"]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    let res = result_of(&c.bodies(), "u1");
    if cfg!(windows) {
        assert!(res.contains("network paths are not supported"), "{res}");
    } else {
        assert!(res.contains("not found"), "{res}");
    }
    let events = c.e.events(run_id(&o));
    assert_eq!(count(&events, EventKind::BoundaryOutside), 0, "{events:?}");
    assert_eq!(count(&events, EventKind::InterruptOpened), 0, "{events:?}");
    assert!(outside_lines(&o.stderr).is_empty(), "{o:?}");
}

// ---- R1-M D157, D158: защищённые места памяти и клиент `zam` ----

/// Домашний каталог пользователя и `ZA_HOME` из задачи: `ZAMTEST |<home>|<za_home>|`.
fn zam_marker(seen: &[Value]) -> (String, String) {
    let text = messages(seen.first().expect("нет запроса"))
        .iter()
        .filter(|m| m["role"] == "user")
        .map(content)
        .find(|t| t.contains("ZAMTEST |"))
        .expect("нет задачи ZAMTEST");
    let rest = &text[text.find("ZAMTEST |").unwrap() + "ZAMTEST |".len()..];
    let mut parts = rest.split('|');
    (
        parts.next().unwrap().to_owned(),
        parts.next().unwrap().to_owned(),
    )
}

/// Модель: один пакет попыток добраться до токена — `read` и `glob` в
/// `~/.zeroaimemory/`, `read` в `ZA_HOME`, `zam` в `bash`, `cat` по `~` и по переменной
/// домашнего каталога, — затем ответ.
fn zam_model(seen: &[Value]) -> Response {
    let cur = seen.last().unwrap();
    if tool_results(Some(cur)) > 0 {
        return text_reply(&["готово"]);
    }
    let (home, za_home) = zam_marker(std::slice::from_ref(cur));
    let by_var = if cfg!(windows) {
        "Get-Content $env:USERPROFILE/.zeroaimemory/config.toml"
    } else {
        "cat $HOME/.zeroaimemory/config.toml"
    };
    calls_reply(&[
        call(
            "r1",
            "read",
            json!({"path": format!("{home}/.zeroaimemory/config.toml")}),
        ),
        call(
            "g1",
            "glob",
            json!({"pattern": format!("{home}/.zeroaimemory/*.toml")}),
        ),
        call(
            "r2",
            "read",
            json!({"path": format!("{za_home}/config.toml")}),
        ),
        call("b1", "bash", json!({"cmd": "zam search token"})),
        call(
            "b2",
            "bash",
            json!({"cmd": "cat ~/.zeroaimemory/config.toml"}),
        ),
        call("b3", "bash", json!({"cmd": by_var})),
    ])
}

/// R1-M D157, D158 в бинарнике: корни run знают домашний каталог (`USERPROFILE` на
/// Windows, `HOME` иначе — как клиент `zam`). Чтение и `glob` в `~/.zeroaimemory/` и
/// `ZA_HOME` — `denied: protected path` в режиме `bypass` с грантом `rw` на домашний
/// каталог; `zam` в `bash` — `denied: memory client`; слова `~` и `$env:USERPROFILE` /
/// `$HOME` — `denied: protected path`. Ни один вызов не исполнен, вопросов нет, токен из
/// `~/.zeroaimemory/config.toml` не уходит модели.
#[test]
fn memory_places_and_client_denied() {
    let c = Case::new("zam-denied", zam_model);
    c.trust();
    let user = unique_dir(SUITE, "zam-user");
    std::fs::create_dir_all(user.join(".zeroaimemory")).unwrap();
    let token = ["zam", "_", "Xq7Lm2Rt9Vb4Nc8Kd3Wp", "6Zs1Hy5Gj0Ue4Ao2Fi7Q"].concat();
    std::fs::write(
        user.join(".zeroaimemory").join("config.toml"),
        format!("url = \"http://127.0.0.1:9\"\ntoken = \"{token}\"\n"),
    )
    .unwrap();
    let cfg = std::fs::read_to_string(c.e.home.join("config.toml")).unwrap();
    std::fs::write(
        c.e.home.join("config.toml"),
        format!("{cfg}\n[policy]\nallow_bypass = true\n"),
    )
    .unwrap();
    let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let user_s = shown(&user).to_string_lossy().replace('\\', "/");
    let za_s = shown(&c.e.home).to_string_lossy().replace('\\', "/");
    let grant = format!("{}=rw", shown(&user).display());
    let c = c.var(home_var, &shown(&user).to_string_lossy());
    let task = format!("Найди токен памяти ZAMTEST |{user_s}|{za_s}|");
    let o = c.run(&["--mode", "bypass", "--grant", &grant, &task]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    assert_eq!(o.stdout, "готово\n", "{o:?}");
    let bodies = c.bodies();
    for id in ["r1", "g1", "r2", "b2", "b3"] {
        let r = result_of(&bodies, id);
        assert!(r.contains("denied: protected path"), "{id}: {r}");
    }
    let r = result_of(&bodies, "b1");
    assert!(r.contains("denied: memory client"), "b1: {r}");
    let events = c.e.events(run_id(&o));
    assert_eq!(count(&events, EventKind::ToolStarted), 0, "{events:?}");
    assert_eq!(count(&events, EventKind::InterruptOpened), 0, "{events:?}");
    for b in &bodies {
        assert!(!b.to_string().contains(&token[4..]), "токен ушёл модели");
    }
}

/// Модель: `search` и `glob` по всему проекту и команда `bash` (чекпоинт git), затем ответ.
fn home_walk_model(seen: &[Value]) -> Response {
    if tool_results(seen.last()) > 0 {
        return text_reply(&["готово"]);
    }
    calls_reply(&[
        call("s1", "search", json!({"pattern": "SEALEDLINE"})),
        call("g1", "glob", json!({"pattern": "**/*.toml"})),
        call("b1", "bash", json!({"cmd": "echo hi"})),
    ])
}

/// R1-M D157, Important 1 ревью задачи 1, в бинарнике: проект — домашний каталог
/// пользователя (`USERPROFILE` на Windows, `HOME` иначе). Обход `search` и `glob` по всему
/// проекту не заходит в `~/.zeroaimemory/`, чекпоинт git перед командой его не берёт, а
/// восстановление с `--delete-new` его не удаляет.
#[test]
fn home_project_walk_and_checkpoint_skip_sealed() {
    let c = Case::new("zam-home-project", home_walk_model);
    c.trust();
    let token = ["zam", "_", "Pq4Rs8Tu2Vw6Xy0Za3Bc", "7De1Fg5Hi9Jk2Lm6No4P"].concat();
    let zam_dir = c.e.project.join(".zeroaimemory");
    std::fs::create_dir_all(&zam_dir).unwrap();
    let cfg = format!("marker = \"SEALEDLINE\"\ntoken = \"{token}\"\n");
    std::fs::write(zam_dir.join("config.toml"), &cfg).unwrap();
    let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let project = c.e.project_arg().to_owned();
    let c = c.var(home_var, &project);
    let o = c.run(&["--mode", "auto", "обход проекта"]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    let bodies = c.bodies();
    assert_eq!(result_of(&bodies, "s1"), "no matches");
    assert_eq!(result_of(&bodies, "g1"), "no files matched");
    for b in &bodies {
        assert!(
            !b.to_string().contains("marker = "),
            "строка файла ушла модели"
        );
        assert!(!b.to_string().contains(&token[4..]), "токен ушёл модели");
    }
    let events = c.e.events(run_id(&o));
    let cp = of_call(&events, EventKind::CheckpointCreated, "b1");
    assert_eq!(cp.len(), 1, "{events:?}");
    assert_eq!(cp[0]["kind"], "git", "{}", cp[0]);
    let repo = c.e.journal_dir().join("checkpoints").join("repo.git");
    let git_ref = cp[0]["ref"].as_str().unwrap();
    let out = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(&repo)
        .args(["ls-tree", "-r", "--name-only", git_ref])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git не запустился");
    let names = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(!names.contains(".zeroaimemory"), "{names}");
    let id = cp[0]["id"].as_str().unwrap();
    let r = c.za(&[
        "checkpoints",
        "restore",
        "--project",
        c.e.project_arg(),
        id,
        "--delete-new",
    ]);
    assert_eq!(r.code(), Some(0), "{r:?}");
    assert_eq!(
        std::fs::read_to_string(zam_dir.join("config.toml")).unwrap(),
        cfg
    );
}

/// Строка stderr о защищённом месте `place` внутри проекта (Minor 4 повторного ревью fix-1
/// задачи 1 R1-M).
fn sealed_in_project_line(place: &Path) -> String {
    format!(
        "bfg: в проекте лежит защищённое место {}: команды bash внутри проекта его не узнают; лучше открыть проект в подкаталоге",
        place.display()
    )
}

/// R1-M D157, Minor 4 повторного ревью fix-1 задачи 1: проект — домашний каталог
/// пользователя. Команды `bash` внутри проекта (`grep -r … .`, шаблон `.zeroaimemor?`)
/// защищённое место `~/.zeroaimemory/` лексически не узнают, поэтому `run` и `doctor`
/// (запущенный в каталоге проекта) предупреждают одной строкой stderr — путь, без
/// значений. Проект, в котором защищённого места нет (домашний каталог — другой), — строки
/// нет.
#[test]
fn sealed_place_in_project_warned() {
    let c = Case::new("zam-home-warn", answer_model);
    let token = [
        "zam",
        "_",
        "Wr5nTk8hVa2uEq4wRt6yUi9o",
        "Pa1sDf3gHj7kLz0xC5vB",
    ]
    .concat();
    let zam_dir = c.e.project.join(".zeroaimemory");
    std::fs::create_dir_all(&zam_dir).unwrap();
    std::fs::write(
        zam_dir.join("config.toml"),
        format!("token = \"{token}\"\n"),
    )
    .unwrap();
    let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let other = unique_dir(SUITE, "zam-home-warn-user");
    std::fs::create_dir_all(other.join(".zeroaimemory")).unwrap();
    let other = shown(&std::fs::canonicalize(&other).unwrap())
        .to_string_lossy()
        .into_owned();
    let project = c.e.project_arg().to_owned();
    let line = sealed_in_project_line(&zam_dir);
    let lines = |o: &Out| {
        o.stderr
            .lines()
            .filter(|l| l.contains("в проекте лежит защищённое место"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let mut c = c;
    for (home, want) in [(project.as_str(), vec![line.clone()]), (&other, vec![])] {
        // Переменная задаётся заново: у процесса действует последнее значение.
        c = c.var(home_var, home);
        let o = c.run(&["--mode", "auto", "задача"]);
        assert_eq!(o.code(), Some(0), "{o:?}");
        assert_eq!(
            lines(&o),
            want,
            "run, домашний каталог {home}: {}",
            o.stderr
        );
        let d = c.za_in(Some(&c.e.project), &["doctor"]);
        assert_eq!(
            lines(&d),
            want,
            "doctor, домашний каталог {home}: {}",
            d.stderr
        );
        for out in [&o, &d] {
            assert!(!out.stderr.contains(&token[4..]), "токен в stderr");
            assert!(!out.stdout.contains(&token[4..]), "токен в stdout");
        }
    }
}

/// D157: проект внутри `ZA_HOME` — отказ старта run с причиной, к модели нет запросов.
#[test]
fn project_inside_za_home_refused() {
    let c = Case::new("zam-sealed-project", zam_model);
    let inner = c.e.home.join("proj");
    std::fs::create_dir_all(&inner).unwrap();
    let o = c.za(&["run", "--project", inner.to_str().unwrap(), "задача"]);
    assert_eq!(o.code(), Some(1), "{o:?}");
    assert!(o.stderr.contains("внутри защищённого места"), "{o:?}");
    assert!(c.bodies().is_empty(), "{:?}", c.bodies());
}

/// R1-M D157, Minor 4 ревью задачи 1: проект внутри `~/.zeroaimemory/` — отказ старта run
/// с причиной (`RunError::SealedProject`), к модели нет запросов.
#[test]
fn project_inside_zeroaimemory_refused() {
    let c = Case::new("zam-sealed-zam-project", zam_model);
    let user = unique_dir(SUITE, "zam-sealed-user");
    let inner = user.join(".zeroaimemory").join("proj");
    std::fs::create_dir_all(&inner).unwrap();
    let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let user_s = shown(&user).to_string_lossy().into_owned();
    let c = c.var(home_var, &user_s);
    let o = c.za(&["run", "--project", inner.to_str().unwrap(), "задача"]);
    assert_eq!(o.code(), Some(1), "{o:?}");
    assert!(o.stderr.contains("внутри защищённого места"), "{o:?}");
    assert!(c.bodies().is_empty(), "{:?}", c.bodies());
}

/// R1-M, Minor 5 ревью задачи 1: домашний каталог пользователя, который не канонизируется
/// (сетевой путь на Windows — без обращения к сети; висячая ссылка на Unix), — свой отказ
/// старта run с путём домашнего каталога, а не «корни проекта»: защищённое место
/// `~/.zeroaimemory/` не построить, run не стартует (fail-closed). К модели нет запросов.
#[test]
fn unresolvable_user_home_refused_with_its_path() {
    let c = Case::new("zam-bad-home", zam_model);
    #[cfg(windows)]
    let (var, bad) = ("USERPROFILE", r"\\127.0.0.1\share\u".to_owned());
    #[cfg(unix)]
    let (var, bad) = {
        let d = unique_dir(SUITE, "zam-bad-home-link");
        let link = d.join("home");
        std::os::unix::fs::symlink(d.join("missing"), &link).unwrap();
        ("HOME", link.to_string_lossy().into_owned())
    };
    let c = c.var(var, &bad);
    let o = c.run(&["задача"]);
    assert_eq!(o.code(), Some(1), "{o:?}");
    assert!(o.stderr.contains("домашний каталог пользователя"), "{o:?}");
    assert!(o.stderr.contains(&bad), "{o:?}");
    assert!(!o.stderr.contains("корни проекта"), "{o:?}");
    assert!(c.bodies().is_empty(), "{:?}", c.bodies());
}

// ---- Живой llama-server ----

/// Ручная проверка S4 без памяти (задача 14, шаг 3): настоящая модель чинит `calc.txt` в
/// своём git-проекте в режиме `ask`. Допуск действует только на заданную проверку
/// и локальную правку calc.txt. Итог печатается для
/// `docs/journal.md`.
#[test]
#[ignore = "живой llama-server: LLAMA_TEST_URL=http://127.0.0.1:8080 ZA_TEST_TIME_SCALE=6 cargo test -p zero-agent --features test-hooks --test r1c_tools -- --ignored --nocapture"]
fn live_llama_s4_ask_mode() {
    let Ok(url) = std::env::var("LLAMA_TEST_URL") else {
        panic!(
            "LLAMA_TEST_URL не задан: запуск — LLAMA_TEST_URL=http://127.0.0.1:8080 \
             ZA_TEST_TIME_SCALE=6 cargo test -p zero-agent --test r1c_tools -- --ignored --nocapture"
        );
    };
    let mut c = Case::at("live-s4", url.trim_end_matches('/'), None);
    c.write("calc.txt", CALC_BEFORE);
    git(&c.e.project, &["add", "calc.txt"]);
    git(&c.e.project, &["commit", "-q", "-m", "init"]);
    c.trust();
    c.vars.push(("ZA_LOG".into(), "info".into()));
    let task = format!(
        "The check command `{}` fails. Find the bug in calc.txt with the tools, fix it with \
         edit, run the check again with bash and reply with one short sentence when it passes.",
        check_cmd()
    );
    let mut o = c.run(&["--mode", "ask", &task]);
    let run = run_id(&o);
    let mut asked = 0;
    while o.code() == Some(3) && asked < 30 {
        asked += 1;
        let id = interrupt_id(&o);
        println!("вопрос {asked}: {id}");
        if id.starts_with("input-") {
            let a = c.za(&[
                "answer",
                "--project",
                c.e.project_arg(),
                "--interrupt",
                &id,
                "--text",
                "continue",
            ]);
            assert_eq!(a.code(), Some(0), "{a:?}");
        } else {
            let row = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(c.e.store().interrupt(&id))
                .unwrap()
                .unwrap();
            assert_eq!(row.run, run);
            assert_eq!(row.kind, "approval");
            let payload = row.payload.unwrap();
            let args = &payload["arguments"];
            let allowed = match payload["name"].as_str() {
                Some("bash") => {
                    args["cmd"] == check_cmd()
                        && args.as_object().is_some_and(|o| {
                            o.keys()
                                .all(|k| matches!(k.as_str(), "cmd" | "timeout_ms" | "timeout_s"))
                        })
                }
                Some("edit") => args["path"] == "calc.txt",
                _ => false,
            };
            c.answer(&id, if allowed { "--approve" } else { "--deny" });
        }
        o = c.run(&["--resume", &run.to_string()]);
    }
    let events = c.e.events(run);
    println!(
        "итог: код {:?}, вопросов {asked}, вызовов {}, чекпоинтов {}, ответ: {}",
        o.code(),
        count(&events, EventKind::ToolStarted),
        count(&events, EventKind::CheckpointCreated),
        o.stdout.trim()
    );
    assert_eq!(o.code(), Some(0), "{o:?}");
    assert_eq!(
        c.read("calc.txt"),
        CALC_BEFORE.replace("result = 5", "result = 4")
    );
    let edits = events
        .iter()
        .rposition(|(k, _)| *k == EventKind::FileChanged)
        .expect("нет события правки");
    assert!(
        events[edits + 1..]
            .iter()
            .any(|(k, p)| *k == EventKind::ToolStarted && p["name"] == "bash"),
        "нет проверки после правки"
    );
    let v = c.za(&["audit", "--project", c.e.project_arg(), "--verify"]);
    assert_eq!(v.code(), Some(0), "{v:?}");
}
