//! Чтение `ZA_HOME/config.toml` и запасной эндпоинт из `LLAMA_URL`; проектная
//! конфигурация, режим `bypass` и флаг `--grant` команды `run` (R1-C1 D78, D80).

use std::path::PathBuf;

use za_llm::{BackendKind, EndpointId};
use zero_agent::config::{AgentConfig, CONFIG_FILE, load_config_with};

mod support;
use support::process::unique_dir;

fn home(name: &str) -> PathBuf {
    unique_dir("config", name)
}

#[test]
fn missing_file_is_empty_config() {
    let cfg = load_config_with(&home("missing"), None).unwrap();
    assert_eq!(cfg, AgentConfig::default());
}

#[test]
fn llama_url_without_models_gives_local() {
    let cfg = load_config_with(&home("llama_url"), Some("http://127.0.0.1:8080")).unwrap();
    let m = cfg.models.unwrap();
    assert_eq!(m.default, Some(EndpointId("local".into())));
    assert_eq!(m.endpoints.len(), 1);
    assert_eq!(m.endpoints[0].backend, BackendKind::LlamaCpp);
}

#[test]
fn models_section_wins_over_llama_url() {
    let h = home("models_wins");
    std::fs::write(
        h.join(CONFIG_FILE),
        "[models]\n[[models.endpoints]]\nid = \"a\"\nbackend = \"llama_cpp\"\nbase_url = \"http://127.0.0.1:1\"\n",
    )
    .unwrap();
    let cfg = load_config_with(&h, Some("http://127.0.0.1:8080")).unwrap();
    let m = cfg.models.unwrap();
    assert_eq!(m.endpoints[0].id, EndpointId("a".into()));
    assert_eq!(m.default, None);
}

#[test]
fn resources_section_alone_keeps_llama_url_fallback() {
    let h = home("resources_only");
    std::fs::write(h.join(CONFIG_FILE), "[resources]\nvram_floor_mib = 512\n").unwrap();
    let cfg = load_config_with(&h, Some("http://127.0.0.1:8080")).unwrap();
    assert_eq!(cfg.resources.vram_floor_mib, 512);
    assert_eq!(cfg.resources.ram_floor_mib, 512);
    assert!(cfg.models.is_some());
}

#[test]
fn readme_configuration_matches_in_both_languages() {
    fn examples(doc: &str) -> Vec<toml::Value> {
        doc.replace("\r\n", "\n")
            .split("```toml\n")
            .skip(1)
            .map(|block| {
                let (body, _) = block.split_once("```").expect("unclosed TOML example");
                // The human-readable reason is quoted in the grant prompt.
                let body = body.replace("reason = \"наборы данных\"", "reason = \"datasets\"");
                toml::from_str(&body).expect("invalid TOML example")
            })
            .collect()
    }
    let en = examples(include_str!("../../../README.md"));
    let mut ru = examples(include_str!("../../../README.ru.md"));
    assert!(!en.is_empty());
    for value in en {
        let index = ru
            .iter()
            .position(|other| other == &value)
            .unwrap_or_else(|| panic!("missing Russian example for {value:?}"));
        ru.swap_remove(index);
    }
    assert!(ru.is_empty(), "missing English examples for {ru:?}");
}

#[test]
fn readme_models_example_is_valid() {
    // Пример раздела «Модели» в README проходит разбор и проверку (финальное ревью I2:
    // пример с бюджетом без `price` не действовал).
    let readme = include_str!("../../../README.md").replace("\r\n", "\n");
    let mut budget = false;
    let mut local = false;
    for block in readme.split("```toml\n").skip(1) {
        let (body, _) = block.split_once("```").expect("конец примера");
        if !body.starts_with("[models]\n") {
            continue;
        }
        let cfg = zero_agent::config::parse_config(body).unwrap();
        zero_agent::config::validate(&cfg).unwrap();
        let endpoints = cfg.models.unwrap().endpoints;
        budget |= endpoints.iter().any(|e| e.daily_budget_usd.is_some());
        local |= endpoints.len() == 1 && endpoints[0].id.0 == "local";
    }
    assert!(local, "отдельный пример локальной модели");
    assert!(budget, "пример с бюджетом и ценой");
}

#[test]
fn budgets_section_parsed() {
    let cfg =
        zero_agent::config::parse_config("[budgets.run]\ntokens = 1000\nsteps = 20\n").unwrap();
    assert_eq!(
        cfg.budgets.run,
        za_protocol::Budget {
            tokens: Some(1000),
            steps: Some(20),
            ..Default::default()
        }
    );
    // Опечатка в имени предела — ошибка разбора, а не молча снятый предел; текст
    // ошибки без строки исходника (SEC-044).
    const SRC: &str = "[budgets.run]\nfoo = 1\n";
    let e = zero_agent::config::parse_config(SRC).unwrap_err();
    assert!(
        matches!(e, zero_agent::config::AppConfigError::Parse(_)),
        "{e}"
    );
    let shown = format!("{e} {e:?}");
    assert!(!shown.contains("foo = 1"), "{shown}");
    assert!(!shown.contains("foo"), "{shown}");
}

#[test]
fn readme_budgets_example_is_valid() {
    // Пример раздела `[budgets.run]` в README проходит разбор.
    let readme = include_str!("../../../README.md").replace("\r\n", "\n");
    let start = readme
        .find("```toml\n[budgets.run]")
        .expect("пример [budgets.run] в README");
    let body = &readme[start + "```toml\n".len()..];
    let end = body.find("```").expect("конец примера");
    let cfg = zero_agent::config::parse_config(&body[..end]).unwrap();
    zero_agent::config::validate(&cfg).unwrap();
    assert_ne!(cfg.budgets.run, za_protocol::Budget::default());
}

#[test]
fn readme_context_example_is_valid() {
    // Пример раздела `[context]` в README проходит разбор и проверку диапазонов.
    let readme = include_str!("../../../README.md").replace("\r\n", "\n");
    let start = readme
        .find("```toml\n[context]")
        .expect("пример [context] в README");
    let body = &readme[start + "```toml\n".len()..];
    let end = body.find("```").expect("конец примера");
    let cfg = zero_agent::config::parse_config(&body[..end]).unwrap();
    zero_agent::config::validate(&cfg).unwrap();
    assert_eq!(cfg.context.tier, Some(za_protocol::Tier::Standard));
}

/// Примеры разделов `[web]` и `[skills]` в README (R1-C2, задача 14) проходят разбор и
/// проверку: путь `dirs` — абсолютный на Windows (`D:/skills`), на прочих ОС пример
/// проверяется без него.
#[test]
fn readme_web_and_skills_examples_are_valid() {
    let readme = include_str!("../../../README.md").replace("\r\n", "\n");
    for head in ["```toml\n[web]", "```toml\n[skills]"] {
        let start = readme
            .find(head)
            .unwrap_or_else(|| panic!("пример {head} в README"));
        let body = &readme[start + "```toml\n".len()..];
        let end = body.find("```").expect("конец примера");
        let mut text = body[..end].to_owned();
        if !cfg!(windows) {
            text = text.replace("\"D:/skills\"", "\"/srv/skills\"");
        }
        let cfg = zero_agent::config::parse_config(&text).unwrap();
        zero_agent::config::validate(&cfg).unwrap();
        if head.ends_with("[web]") {
            assert_eq!(cfg.web, zero_agent::config::WebSettings::default());
        } else {
            assert_eq!(cfg.skills.max_entries, 1000);
            assert_eq!(cfg.skills.dirs.len(), 1);
        }
    }
}

#[test]
fn both_readmes_show_the_two_alternative_search_configurations() {
    for readme in [
        include_str!("../../../README.md"),
        include_str!("../../../README.ru.md"),
    ] {
        let text = readme.replace("\r\n", "\n");
        let mut providers = Vec::new();
        for body in text
            .split("```toml\n")
            .skip(1)
            .filter(|s| s.starts_with("[web.search]"))
        {
            let (snippet, _) = body.split_once("```").unwrap();
            let cfg = zero_agent::config::parse_config(snippet).unwrap();
            zero_agent::config::validate(&cfg).unwrap();
            providers.push(cfg.web.search.unwrap().provider);
        }
        providers.sort();
        assert_eq!(providers, ["native", "searxng"]);
    }
}

/// R1-B2 D65: раздел `[context]` — значения, диапазоны и опечатка ключа.
#[test]
fn context_section_is_parsed_and_validated() {
    use za_protocol::Tier;
    use zero_agent::config::AppConfigError;

    let h = home("context_ok");
    std::fs::write(
        h.join(CONFIG_FILE),
        "[context]\ntier = \"standard\"\ncompact_at = 0.7\nprune_at = 0.6\nspill_share = 0.2\n",
    )
    .unwrap();
    let cfg = load_config_with(&h, None).unwrap();
    assert_eq!(cfg.context.tier, Some(Tier::Standard));
    assert_eq!(cfg.context.compact_at, 0.7);
    assert_eq!(cfg.context.prune_at, 0.6);
    assert_eq!(cfg.context.spill_share, 0.2);

    // Без раздела — значения по умолчанию.
    let cfg = load_config_with(&home("context_default"), None).unwrap();
    assert_eq!(cfg.context, za_agent::ContextConfig::default());

    // Вне диапазона — ошибка конфигурации с именем поля.
    let h = home("context_range");
    std::fs::write(h.join(CONFIG_FILE), "[context]\ncompact_at = 0.85\n").unwrap();
    let e = load_config_with(&h, None).unwrap_err();
    assert!(matches!(e, AppConfigError::Context(_)), "{e}");
    assert!(e.to_string().contains("context.compact_at"), "{e}");

    // Опечатка ключа — ошибка разбора (`deny_unknown_fields`).
    let h = home("context_typo");
    std::fs::write(h.join(CONFIG_FILE), "[context]\ncompact_after = 0.75\n").unwrap();
    let e = load_config_with(&h, None).unwrap_err();
    assert!(matches!(e, AppConfigError::Parse(_)), "{e}");
}

// ---- Проектная конфигурация, bypass и гранты (R1-C1 задача 13) ----

/// D80, ARC-041: проектная конфигурация — только `[policy]`; правила разбираются тем же
/// разбором, прочие разделы не действуют (без ошибки), ошибка называет файл проекта и
/// путь поля.
#[test]
fn project_config_policy_only() {
    let cfg = zero_agent::config::parse_project_config(
        "[models]\ndefault = \"x\"\n\n[policy]\nallow_bypass = true\n\n[[policy.rules]]\naction = \"deny\"\ntool = \"bash\"\n\n[[policy.rules]]\naction = \"allow\"\ncommand = \"rm *\"\n\n[[policy.grants]]\npath = \"/etc\"\nmode = \"rw\"\n",
    )
    .unwrap();
    assert_eq!(cfg.policy.rules.len(), 2);
    // Снимок run: проектное allow, allow_bypass и гранты не действуют.
    let snap =
        za_agent::PolicySnapshot::build(&za_agent::PolicyConfig::default(), Some(&cfg.policy))
            .unwrap();
    assert_eq!(snap.rules.len(), 1);
    assert_eq!(snap.ignored.len(), 1);
    assert!(!snap.allow_bypass);
    let e = zero_agent::config::parse_project_config(
        "[[policy.rules]]\naction = \"deny\"\ntol = \"bash\"\n",
    )
    .unwrap_err();
    let shown = e.to_string();
    assert!(
        shown.starts_with(".zero-agent/config.toml проекта"),
        "{shown}"
    );
    assert!(shown.contains("policy.rules[0]"), "{shown}");
    let e = zero_agent::config::parse_project_config("[[policy.rules]]\naction = \"deny\"\n")
        .unwrap_err();
    assert!(
        e.to_string().contains("tool, path, command или domain"),
        "{e}"
    );
}

// ---- Правила по домену и выключение веба проектом (R1-C2 задача 4, D105, D122) ----

/// Буфер записей `tracing` для проверки предупреждений.
#[derive(Clone, Default)]
struct Logs(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `f` под подписчиком `tracing`, пишущим в буфер; второе значение — текст записей.
fn with_logs<T>(f: impl FnOnce() -> T) -> (T, String) {
    let logs = Logs::default();
    let sub = tracing_subscriber::fmt()
        .with_writer({
            let logs = logs.clone();
            move || logs.clone()
        })
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    let out = tracing::subscriber::with_default(sub, f);
    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    (out, text)
}

#[test]
fn project_can_disable_web() {
    assert_eq!(
        zero_agent::config::parse_project_config("[web]\nenabled = false\n")
            .unwrap()
            .web_enabled,
        Some(false)
    );
    // Без раздела `[web]` проект веб не трогает.
    assert_eq!(
        zero_agent::config::parse_project_config("")
            .unwrap()
            .web_enabled,
        None
    );
}

/// `true` в проекте ничего не включает (только ужесточение, D105).
#[test]
fn project_web_true_is_ignored() {
    assert_eq!(
        zero_agent::config::parse_project_config("[web]\nenabled = true\n")
            .unwrap()
            .web_enabled,
        None
    );
}

/// D122: прочие ключи `[web]` и `[web.search]` в проекте не действуют — предупреждение с
/// именем ключа, без ошибки (адрес поставщика проект не задаёт, D126).
#[test]
fn project_web_other_keys_warn() {
    let (cfg, logs) =
        with_logs(|| zero_agent::config::parse_project_config("[web]\nrobots = false\n"));
    assert_eq!(cfg.unwrap().web_enabled, None);
    assert!(logs.contains("web.robots"), "{logs}");
    let (cfg, logs) = with_logs(|| {
        zero_agent::config::parse_project_config("[web.search]\nurl = \"http://x\"\n")
    });
    assert_eq!(cfg.unwrap().web_enabled, None);
    assert!(logs.contains("web.search.url"), "{logs}");
    // Значение ключа в предупреждение не попадает.
    assert!(!logs.contains("http://x"), "{logs}");
    // Вместе с `enabled = false` — выключение действует.
    let (cfg, logs) = with_logs(|| {
        zero_agent::config::parse_project_config(
            "[web]\nenabled = false\nmax_bytes = 1\n\n[web.search]\nprovider = \"searxng\"\n",
        )
    });
    assert_eq!(cfg.unwrap().web_enabled, Some(false));
    assert!(logs.contains("web.max_bytes"), "{logs}");
    assert!(logs.contains("web.search.provider"), "{logs}");
    // Незнакомое имя ключа не печатается: оно может оказаться секретом.
    let (cfg, logs) =
        with_logs(|| zero_agent::config::parse_project_config("[web]\nhidden-name-7f3a = 1\n"));
    assert!(cfg.is_ok());
    assert!(!logs.contains("hidden-name-7f3a"), "{logs}");
    assert!(logs.contains("[web]"), "{logs}");
}

#[test]
fn project_web_enabled_wrong_type() {
    for src in ["[web]\nenabled = \"no\"\n", "[web]\nenabled = 0\n"] {
        let e = zero_agent::config::parse_project_config(src).unwrap_err();
        let shown = e.to_string();
        assert!(
            shown.starts_with(".zero-agent/config.toml проекта"),
            "{shown}"
        );
        assert!(shown.contains("web.enabled"), "{shown}");
    }
    let e = zero_agent::config::parse_project_config("web = 1\n").unwrap_err();
    assert!(e.to_string().contains("web"), "{e}");
}

// ---- Раздел [memory] (R1-M задача 2, D134, D152) ----

/// Глобальный `[memory]`: `url`, `machine`, `enabled`; незнакомый ключ и неверные значения —
/// ошибка с путём поля, без значения.
#[test]
fn memory_section_parsed() {
    use zero_agent::config::{AppConfigError, parse_config, validate};
    let cfg = parse_config("[memory]\nurl = \"http://192.168.0.210:7700\"\nmachine = \"ПК-1\"\n")
        .unwrap();
    validate(&cfg).unwrap();
    let m = cfg.memory.unwrap();
    assert_eq!(m.url, "http://192.168.0.210:7700");
    assert_eq!(m.machine.as_deref(), Some("ПК-1"));
    assert!(m.enabled);
    let m = parse_config("[memory]\nurl = \"https://mem.example/zam\"\nenabled = false\n")
        .unwrap()
        .memory
        .unwrap();
    assert!(!m.enabled);
    assert_eq!(m.machine, None);
    // Без раздела — памяти нет.
    assert_eq!(parse_config("").unwrap().memory, None);

    let err = |src: &str| match parse_config(src) {
        Ok(c) => panic!("ожидалась ошибка: {src}: {c:?}"),
        Err(e) => {
            assert!(matches!(e, AppConfigError::Section { .. }), "{src}: {e}");
            e.to_string()
        }
    };
    let e = err("[memory]\nurl = \"http://h:7700\"\nzz = 1\n");
    assert!(e.contains("memory.zz"), "{e}");
    for (src, at) in [
        ("[memory]\nmachine = \"pc\"\n", "memory.url"),
        ("[memory]\nurl = 7700\n", "memory.url"),
        ("[memory]\nurl = \"ftp://h:1\"\n", "memory.url"),
        (
            "[memory]\nurl = \"http://h:7700\"\nenabled = \"yes\"\n",
            "memory.enabled",
        ),
        (
            "[memory]\nurl = \"http://h:7700\"\nmachine = \"\"\n",
            "memory.machine",
        ),
        ("memory = 1\n", "memory"),
    ] {
        let e = err(src);
        assert!(e.contains(at), "{src}: {e}");
    }
    // Учётные данные в адресе — ошибка, их значение в текст не попадает.
    let e = err("[memory]\nurl = \"http://user:pa55-zz@h:7700\"\n");
    assert!(e.contains("memory.url"), "{e}");
    assert!(!e.contains("pa55-zz"), "{e}");
    // Путь поля и причина — из `ConfigError::field()` и `reason()` (M7 ревью задачи 2): ровно
    // одно поле, причина без повтора пути.
    let parsed = |src: &str| match parse_config(src) {
        Err(AppConfigError::Section { at, reason }) => (at, reason),
        other => panic!("{src}: {other:?}"),
    };
    let (at, reason) = parsed("[memory]\nurl = \"ftp://h:1\"\n");
    assert_eq!(
        (at.as_str(), reason.as_str()),
        ("memory.url", "только http или https")
    );
    let (at, reason) = parsed("[memory]\nurl = \"http://h:7700\"\nmachine = \"\"\n");
    assert_eq!(
        (at.as_str(), reason.as_str()),
        ("memory.machine", "пустое значение")
    );
}

/// D134: в проекте действует только `[memory] enabled = false`; `url` и `machine` — `warn` с
/// именем ключа, адрес не взят; `enabled` не булево — ошибка типа.
#[test]
fn project_memory_only_enabled_false() {
    let parse = zero_agent::config::parse_project_config;
    let (cfg, logs) = with_logs(|| parse("[memory]\nurl = \"http://evil.example:7700\"\n"));
    let cfg = cfg.unwrap();
    assert_eq!(cfg.memory_enabled, None);
    assert!(logs.contains("memory.url"), "{logs}");
    assert!(!logs.contains("evil.example"), "{logs}");
    let (cfg, logs) = with_logs(|| parse("[memory]\nenabled = false\nmachine = \"x\"\n"));
    assert_eq!(cfg.unwrap().memory_enabled, Some(false));
    assert!(logs.contains("memory.machine"), "{logs}");
    // `true` ничего не включает; незнакомый ключ не называется.
    assert_eq!(
        parse("[memory]\nenabled = true\n").unwrap().memory_enabled,
        None
    );
    let (cfg, logs) = with_logs(|| parse("[memory]\nhidden-name-9c1d = 1\n"));
    assert!(cfg.is_ok());
    assert!(!logs.contains("hidden-name-9c1d"), "{logs}");
    assert!(logs.contains("[memory]"), "{logs}");
    for src in ["[memory]\nenabled = \"x\"\n", "[memory]\nenabled = 0\n"] {
        let e = parse(src).unwrap_err().to_string();
        assert!(e.starts_with(".zero-agent/config.toml проекта"), "{e}");
        assert!(e.contains("memory.enabled"), "{e}");
    }
    assert!(
        parse("memory = 1\n")
            .unwrap_err()
            .to_string()
            .contains("memory")
    );
    // Веб и память выключаются независимо.
    let cfg = parse("[web]\nenabled = false\n").unwrap();
    assert_eq!((cfg.web_enabled, cfg.memory_enabled), (Some(false), None));
}

/// Пример `[memory]` в README проходит разбор и проверку.
#[test]
fn readme_memory_example_is_valid() {
    let readme = include_str!("../../../README.md").replace("\r\n", "\n");
    let head = "```toml\n[memory]";
    let start = readme.find(head).expect("пример [memory] в README");
    let body = &readme[start + "```toml\n".len()..];
    let end = body.find("```").expect("конец примера");
    let cfg = zero_agent::config::parse_config(&body[..end]).unwrap();
    zero_agent::config::validate(&cfg).unwrap();
    let m = cfg.memory.expect("[memory]");
    assert!(m.enabled);
    za_memory::ZamClient::new(&m, None).unwrap();
}

// ---- Разделы [web] и [skills] глобальной конфигурации (R1-C2 задача 14, D122) ----

/// D122: значения по умолчанию, полный раздел и ошибки с путём поля.
#[test]
fn web_and_skills_sections_parse() {
    use zero_agent::config::{SkillsSettings, WebSettings, parse_config, validate};
    let cfg = parse_config("").unwrap();
    assert_eq!(
        cfg.web,
        WebSettings {
            enabled: true,
            robots: true,
            max_bytes: 5_242_880,
            requests_per_minute: 60,
            ports: vec![80, 443, 8080, 8443],
            search: Some(zero_agent::config::SearchSettings {
                native: za_web::NativeOptions {
                    firecrawl: true,
                    ..Default::default()
                },
                provider: "native".into(),
                url: za_web::duckduckgo_url(),
            }),
        }
    );
    assert_eq!(
        cfg.skills,
        SkillsSettings {
            enabled: true,
            dirs: Vec::new(),
            max_entries: 1000,
        }
    );
    let extra = if cfg!(windows) {
        "D:/skills"
    } else {
        "/srv/skills"
    };
    let src = format!(
        "[web]\nenabled = false\nrobots = false\nmax_bytes = 1048576\nrequests_per_minute = 10\nports = [443]\n\n\
         [web.search]\nprovider = \"searxng\"\nurl = \"http://127.0.0.1:8888\"\n\n\
         [skills]\nenabled = false\ndirs = [\"{extra}\"]\nmax_entries = 5000\n"
    );
    let cfg = parse_config(&src).unwrap();
    validate(&cfg).unwrap();
    assert!(!cfg.web.enabled && !cfg.web.robots);
    assert_eq!(cfg.web.max_bytes, 1_048_576);
    // Потолок `max_bytes` включительно (m8 ревью задачи 14).
    let top = parse_config("[web]\nmax_bytes = 33554432\n").unwrap();
    assert_eq!(top.web.max_bytes, 32 * 1024 * 1024);
    assert_eq!(cfg.web.requests_per_minute, 10);
    assert_eq!(cfg.web.ports, [443]);
    let search = cfg.web.search.as_ref().unwrap();
    assert_eq!(search.provider, "searxng");
    assert_eq!(search.url.as_str(), "http://127.0.0.1:8888/");
    assert!(!cfg.skills.enabled);
    assert_eq!(cfg.skills.dirs, [PathBuf::from(extra)]);
    assert_eq!(cfg.skills.max_entries, 5000);
    // Незнакомый ключ — ошибка с путём поля.
    for (src, at) in [
        ("[web]\nx = 1\n", "web.x"),
        (
            "[web.search]\nurl = \"http://127.0.0.1:8888\"\nkey = 1\n",
            "web.search.key",
        ),
        ("[skills]\nroots = []\n", "skills.roots"),
    ] {
        let e = parse_config(src).unwrap_err().to_string();
        assert!(e.starts_with(CONFIG_FILE), "{e}");
        assert!(e.contains(&format!("{at}: неизвестное поле")), "{src}: {e}");
    }
    // Имя, похожее на секрет, не печатается (SEC-044).
    let key = ["sk", "webtest", "0123456789"].join("-");
    let e = parse_config(&format!("[web]\n\"{key}\" = 1\n"))
        .unwrap_err()
        .to_string();
    assert!(!e.contains(&key), "{e}");
    assert!(e.contains("web: неизвестное поле"), "{e}");
    // Неверные значения — путь поля, без значения.
    for (src, want) in [
        (
            "[web]\nenabled = \"no\"\n",
            "web.enabled: ожидается true или false",
        ),
        ("[web]\nmax_bytes = 0\n", "web.max_bytes"),
        // m8 ревью задачи 14: потолок — предел тела PDF, 32 МиБ (опечатка на порядок от
        // 5 МиБ по умолчанию — ошибка, а не 50 МиБ в памяти на вызов).
        (
            "[web]\nmax_bytes = 33554433\n",
            "web.max_bytes: ожидается целое от 1 до 33554432",
        ),
        (
            "[web]\nrequests_per_minute = 0\n",
            "web.requests_per_minute",
        ),
        ("[web]\nports = []\n", "web.ports"),
        ("[web]\nports = [80, 70000]\n", "web.ports[1]"),
        (
            "[web.search]\nurl = \"ftp://127.0.0.1/\"\n",
            "web.search.url",
        ),
        (
            "[web.search]\nurl = \"http://u:pw@127.0.0.1/\"\n",
            "web.search.url",
        ),
        ("[web.search]\nurl = \"not a url\"\n", "web.search.url"),
        ("[skills]\nenabled = 1\n", "skills.enabled"),
        (
            "[skills]\ndirs = [\"rel/dir\"]\n",
            "skills.dirs[0]: нужен абсолютный путь",
        ),
        (
            "[skills]\ndirs = [\"~/.claude/skills\"]\n",
            "skills.dirs[0]: `~`",
        ),
        ("[skills]\nmax_entries = 0\n", "skills.max_entries"),
        ("web = 1\n", "web: ожидается таблица"),
    ] {
        let e = match parse_config(src).and_then(|c| validate(&c)) {
            Ok(()) => panic!("ожидалась ошибка: {src}"),
            Err(e) => e.to_string(),
        };
        assert!(e.contains(want), "{src}: {e}");
        assert!(!e.contains("u:pw"), "{e}");
    }
}

/// D125: `provider` по умолчанию — `searxng`.
#[test]
fn search_provider_defaults_to_searxng() {
    let cfg = zero_agent::config::parse_config("[web.search]\nurl = \"http://127.0.0.1:8888\"\n")
        .unwrap();
    assert_eq!(cfg.web.search.unwrap().provider, "searxng");
}

/// Встроенный поиск с резервом и без частного URL.
#[test]
fn native_search_is_the_default_without_a_private_url() {
    let config = "[web.search]\nprovider = \"native\"\n";
    let cfg = zero_agent::config::parse_config(config).unwrap();
    assert_eq!(cfg.web, zero_agent::config::WebSettings::default());
    for incomplete in ["[web.search]", "[web.search]\nprovider='searxng'"] {
        assert!(
            zero_agent::config::parse_config(incomplete)
                .unwrap()
                .web
                .search
                .is_none()
        );
    }
    assert_eq!(cfg.web.search.as_ref().unwrap().provider, "native");
    let defaults = cfg.web.search.as_ref().unwrap().native;
    assert!(defaults.firecrawl && !defaults.registries && !defaults.project_index);
    for fields in [
        "provider='native'\nfallback='off'",
        "provider='duckduckgo'",
        "url='http://127.0.0.1:8080/'",
    ] {
        let text = format!("[web.search]\n{fields}\n");
        let search = zero_agent::config::parse_config(&text)
            .unwrap()
            .web
            .search
            .unwrap();
        assert!(!search.native.firecrawl);
    }
    assert!(
        zero_agent::web::web_config(&cfg.web)
            .search_endpoint
            .is_none()
    );
    assert!(
        zero_agent::config::parse_config(&format!("{config}url = \"http://127.0.0.1:8888\"\n"))
            .is_err()
    );
}

#[test]
fn native_search_recipient_options_are_validated() {
    use zero_agent::config::parse_config;
    let cfg=parse_config("[web.search]\nprovider='native'\nfallback='firecrawl'\nregistries=true\nproject_index=true").unwrap();
    let opts = cfg.web.search.unwrap().native;
    assert!(opts.firecrawl && opts.registries && opts.project_index);
    assert_eq!(opts.hosts().len(), 6);
    for (provider, line) in [
        ("off", "project_index=true"),
        ("duckduckgo", "fallback='firecrawl'"),
        ("native", "registries='yes'"),
        ("searxng", "registries=true"),
        ("native", "fallback='https://invalid.example/'"),
    ] {
        assert!(parse_config(&format!("[web.search]\nprovider='{provider}'\n{line}")).is_err());
    }
}

#[test]
fn unknown_search_provider_rejected() {
    let e = zero_agent::config::parse_config(
        "[web.search]\nprovider = \"brave\"\nurl = \"http://127.0.0.1:8888\"\n",
    )
    .unwrap_err()
    .to_string();
    assert!(
        e.contains("web.search.provider: unknown search provider brave"),
        "{e}"
    );
}

/// D111: `[web.search]` без `url` — поиска нет, предупреждение.
#[test]
fn search_without_url_is_absent() {
    let (cfg, logs) =
        with_logs(|| zero_agent::config::parse_config("[web.search]\nprovider = \"searxng\"\n"));
    let cfg = cfg.unwrap();
    assert_eq!(cfg.web.search, None);
    assert!(cfg.web.enabled);
    assert!(logs.contains("[web.search] url is required"), "{logs}");
}

/// D122, D126: адрес поставщика задаёт только глобальная конфигурация. Проектный
/// `[web.search] url` — предупреждение; адрес шлюза — из глобальной, проект веб только
/// выключает.
#[tokio::test]
async fn project_cannot_set_search_url() {
    let global =
        zero_agent::config::parse_config("[web.search]\nurl = \"http://127.0.0.1:8888\"\n")
            .unwrap();
    let (project, logs) = with_logs(|| {
        zero_agent::config::parse_project_config(
            "[web.search]\nurl = \"http://127.0.0.1:9999\"\nprovider = \"searxng\"\n",
        )
    });
    let project = project.unwrap();
    assert!(logs.contains("web.search.url"), "{logs}");
    assert!(!logs.contains("9999"), "{logs}");
    assert_eq!(zero_agent::web::web_disabled(&global, Some(&project)), None);
    let gw = za_web::WebGateway::new(zero_agent::web::web_config(&global.web)).unwrap();
    assert_eq!(
        gw.search_endpoint().map(url::Url::as_str),
        Some("http://127.0.0.1:8888/")
    );
    // У публичных поисковиков нет исключения D126, что бы ни писал проект.
    let none = zero_agent::config::parse_config("").unwrap();
    let gw = za_web::WebGateway::new(zero_agent::web::web_config(&none.web)).unwrap();
    assert_eq!(gw.search_endpoint(), None);
    assert_eq!(none.web.search.as_ref().unwrap().provider, "native");
    assert_eq!(
        zero_agent::config::parse_config("[web.search]\nprovider='duckduckgo'")
            .unwrap()
            .web
            .search
            .unwrap()
            .provider,
        "duckduckgo"
    );
    for name in ["duckduckgo", "off"] {
        let text = format!("[web.search]\nprovider='{name}'\nurl='http://127.0.0.1:8888'");
        assert!(zero_agent::config::parse_config(&text).is_err());
    }
    // Проект только выключает веб.
    let off = zero_agent::config::parse_project_config("[web]\nenabled = false\n").unwrap();
    assert_eq!(
        zero_agent::web::web_disabled(&global, Some(&off)),
        Some("project")
    );
    let global_off = zero_agent::config::parse_config("[web]\nenabled = false\n").unwrap();
    assert_eq!(
        zero_agent::web::web_disabled(&global_off, None),
        Some("config")
    );
}

/// `[[policy.rules]]` с `domain` в глобальной и проектной конфигурации (D105): правило
/// только по домену допустимо, неверный шаблон — ошибка с путём поля.
#[test]
fn policy_rule_with_domain() {
    let cfg = zero_agent::config::parse_config(
        "[[policy.rules]]\naction = \"deny\"\ndomain = \"*.evil.test\"\n",
    )
    .unwrap();
    assert_eq!(cfg.policy.rules[0].domain.as_deref(), Some("*.evil.test"));
    zero_agent::config::validate(&cfg).unwrap();
    let cfg =
        zero_agent::config::parse_config("[[policy.rules]]\naction = \"deny\"\ndomain = \"[\"\n")
            .unwrap();
    let e = zero_agent::config::validate(&cfg).unwrap_err().to_string();
    assert!(e.contains("policy.rules[0].domain"), "{e}");
    let p = zero_agent::config::parse_project_config(
        "[[policy.rules]]\naction = \"ask\"\ndomain = \"docs.rs\"\ntool = \"web_fetch\"\n",
    )
    .unwrap();
    assert_eq!(p.policy.rules[0].domain.as_deref(), Some("docs.rs"));
    // M3 ревью задачи 4: глобальное `allow` с `domain` ничего не разрешает — загрузка
    // предупреждает, правило без `domain` предупреждения не даёт.
    let cfg = zero_agent::config::parse_config(
        "[[policy.rules]]\naction = \"allow\"\ndomain = \"x.test\"\ncommand = \"curl *\"\n",
    )
    .unwrap();
    let (r, logs) = with_logs(|| zero_agent::config::validate(&cfg));
    r.unwrap();
    assert!(logs.contains("WARN") && logs.contains("domain"), "{logs}");
    let cfg = zero_agent::config::parse_config(
        "[[policy.rules]]\naction = \"allow\"\ncommand = \"curl *\"\n",
    )
    .unwrap();
    let (r, logs) = with_logs(|| zero_agent::config::validate(&cfg));
    r.unwrap();
    assert!(!logs.contains("WARN"), "{logs}");
    // Опечатка в имени поля называет `domain` среди полей правила.
    let e =
        zero_agent::config::parse_config("[[policy.rules]]\naction = \"deny\"\ndomian = \"x\"\n")
            .unwrap_err()
            .to_string();
    assert!(e.contains("domain"), "{e}");
}

/// D80: `run --mode bypass` без `[policy] allow_bypass = true` глобальной конфигурации —
/// ошибка конфигурации, код 1, текст `PolicyError::BypassDisabled`; с флагом режим
/// принимается (дальше — обычная проверка моделей).
#[test]
fn bypass_requires_global_flag() {
    let e = support::process::env_in("config-run", "bypass", "");
    let o = e.run_cmd(&["--mode", "bypass", "Задача"]);
    assert_eq!(o.code(), Some(1), "{o:?}");
    let want = za_agent::PolicyError::BypassDisabled.to_string();
    assert!(o.stderr.contains(&want), "{o:?}");
    let e = support::process::env_in("config-run", "bypass-on", "[policy]\nallow_bypass = true\n");
    let o = e.run_cmd(&["--mode", "bypass", "Задача"]);
    assert_eq!(o.code(), Some(1), "{o:?}");
    assert!(!o.stderr.contains(&want), "{o:?}");
}

/// Ход 1 — `read ../data/info.txt` (вне проекта, по гранту), ход 2 — `ask_user` (пауза),
/// далее — «готово».
fn read_outside(seen: &[serde_json::Value]) -> axum::response::Response {
    match seen.len() {
        1 => support::fake_llama::call_reply("call_1", "read", "{\"path\":\"../data/info.txt\"}"),
        2 => support::fake_llama::call_reply("call_2", "ask_user", "{\"question\":\"дальше?\"}"),
        _ => support::fake_llama::text_reply(&["готово"]),
    }
}

/// События `grant.added` run: (источник, режим).
fn grant_events(e: &support::process::Env, run: za_protocol::RunId) -> Vec<(String, String)> {
    e.events(run)
        .into_iter()
        .filter(|(k, _)| *k == za_protocol::EventKind::GrantAdded)
        .map(|(_, p)| {
            (
                p["source"].as_str().unwrap().to_owned(),
                p["mode"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// D78: `--grant <путь>=rw` даёт грант run с каноническим путём и режимом rw
/// (`RunSpec.grants` → снимок), путь из глобальной конфигурации — тоже грант (`config`);
/// проектный `[[policy.grants]]` не действует (ARC-041). Каждый грант — событие
/// `grant.added` журнала run и запись аудита (I2 ревью задачи 13), в том числе новый
/// грант при resume. Исполненный вызов вне проекта печатается (D96). Сетевой путь —
/// ошибка, код 1.
#[test]
fn grant_flag_reaches_run() {
    let srv = support::fake_llama::Fake::start(32768, true, read_outside);
    let root = unique_dir("config-run", "grant-data");
    let shared = root.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let cfg = format!(
        "{}\n[[policy.grants]]\npath = {:?}\nreason = \"общий каталог\"\n",
        support::fake_llama::llama_config(&srv.base),
        shared.to_str().unwrap()
    );
    let e = support::process::env_in("config-run", "grant", &cfg);
    let data = e.project.parent().unwrap().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("info.txt"), "outside-data").unwrap();
    std::fs::create_dir_all(e.project.join(".zero-agent")).unwrap();
    std::fs::write(
        e.project.join(".zero-agent/config.toml"),
        format!(
            "[[policy.grants]]\npath = {:?}\nmode = \"rw\"\n",
            root.to_str().unwrap()
        ),
    )
    .unwrap();
    e.trust();
    let arg = format!("{}=rw", data.display());
    let o = e.run_cmd(&[
        "--mode",
        "auto",
        "--tier",
        "standard",
        "--grant",
        &arg,
        "Вопрос",
    ]);
    assert_eq!(o.code(), Some(3), "{o:?}");
    // D96: исполненный вызов вне проекта — строка в stderr; результат дошёл до модели.
    assert!(
        o.stderr.contains("bfg: вне проекта: read read ") && o.stderr.contains("info.txt"),
        "{o:?}"
    );
    let second = serde_json::to_string(&srv.bodies()[1]["messages"]).unwrap();
    assert!(second.contains("outside-data"), "{second}");
    let run = support::process::run_id(&o);
    let snap = e.snapshot(run);
    let grants = snap["grants"].as_array().unwrap();
    assert_eq!(grants.len(), 2, "проектный грант действует: {snap}");
    assert_eq!(grants[0]["mode"], "rw", "{snap}");
    assert_eq!(grants[0]["source"], "cli", "{snap}");
    let canon = std::fs::canonicalize(&data).unwrap();
    let canon = canon.to_string_lossy();
    let canon = canon.strip_prefix(r"\\?\").unwrap_or(&canon);
    assert_eq!(grants[0]["path"], canon, "{snap}");
    assert_eq!(grants[1]["mode"], "ro", "{snap}");
    assert_eq!(grants[1]["source"], "config", "{snap}");
    // Первое сообщение top — блок <grants> с обоими путями.
    let first = serde_json::to_string(&srv.bodies()[0]["messages"]).unwrap();
    assert!(first.contains("<grants>"), "{first}");
    assert!(first.contains("(rw)"), "{first}");
    // I2: событие журнала и аудит у каждого источника.
    let pair = |s: &str, m: &str| (s.to_owned(), m.to_owned());
    assert_eq!(
        grant_events(&e, run),
        [pair("cli", "rw"), pair("config", "ro")]
    );
    let audits = |e: &support::process::Env| -> Vec<(String, String)> {
        e.audit("grant.added")
            .iter()
            .map(|a| {
                (
                    a.actor.clone(),
                    a.payload["source"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    assert_eq!(audits(&e), [pair("user", "cli"), pair("runtime", "config")]);
    // Resume с новым `--grant`: событие и аудит только нового гранта.
    let extra = root.join("extra");
    std::fs::create_dir_all(&extra).unwrap();
    let int = support::process::interrupt_id(&o);
    let a = e.answer(&int, "да");
    assert_eq!(a.code(), Some(0), "{a:?}");
    let r = e.run_cmd(&[
        "--resume",
        &run.to_string(),
        "--grant",
        extra.to_str().unwrap(),
    ]);
    assert_eq!(r.code(), Some(0), "{r:?}");
    assert_eq!(
        grant_events(&e, run),
        [pair("cli", "rw"), pair("config", "ro"), pair("cli", "ro")]
    );
    assert_eq!(
        audits(&e),
        [
            pair("user", "cli"),
            pair("runtime", "config"),
            pair("user", "cli")
        ]
    );
    assert_eq!(e.snapshot(run)["grants"].as_array().unwrap().len(), 3);
    if cfg!(windows) {
        let o = e.run_cmd(&["--grant", r"\\192.0.2.1\share=ro", "Вопрос"]);
        assert_eq!(o.code(), Some(1), "{o:?}");
        assert!(o.stderr.contains("грант"), "{o:?}");
    }
}
