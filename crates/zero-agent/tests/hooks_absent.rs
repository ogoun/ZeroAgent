//! Страж D128 (m2 ревью задачи 15 R1-C2): бинарник обычной сборки — без признака
//! `test-hooks` — не знает тестовых крюков `run --web-resolve` (подмена имён мимо фильтра
//! адресов шлюза), `extract --hang` и `extract --crash`. Регрессию вида «крюк перенесли под
//! `debug_assertions`» поймает шаг CI `cargo test --workspace`: цель собирается только без
//! признака (с ним весь файл пуст).
//!
//! Разбор аргументов отвергает флаги до любой работы: ни конфигурации, ни сети, ни
//! журнала; `ZA_HOME` — пустой каталог теста.
//!
//! R1-M D143 (решение владельца 1): обычная сборка `ZA_SECRET_*` не читает — без `[memory]`
//! облачный эндпоинт `inactive` с причиной «память не настроена», запасного источника нет.

#![cfg(not(feature = "test-hooks"))]

mod support;

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// Пустой `ZA_HOME` теста в `CARGO_TARGET_TMPDIR`.
fn home(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("zero-agent-hooks-absent")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(name: &str, args: &[&str]) -> Output {
    let home = home(name);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bfg"));
    support::process::strip_private_env(&mut cmd);
    let out = cmd
        .args(args)
        .env("ZA_HOME", &home)
        .env_remove("LLAMA_URL")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    // Отказ разбора аргументов ничего не создаёт.
    assert_eq!(
        std::fs::read_dir(&home).unwrap().count(),
        0,
        "{args:?}: ZA_HOME не пуст"
    );
    out
}

#[test]
fn memory_compare_requires_test_hooks() {
    let out = run("memory-compare", &["memory", "compare", "--help"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unrecognized subcommand 'compare'"));
}

/// Флаг отвергнут разбором аргументов: код не 0 и `unexpected argument '<флаг>'`.
fn assert_rejected(out: &Output, flag: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{flag}: {out:?}");
    assert!(
        stderr.contains(&format!("unexpected argument '{flag}'")),
        "{flag}: {stderr}"
    );
}

#[test]
fn run_test_default_subscription_is_unknown() {
    let flag = "--test-default-subscription";
    let out = run("subscription", &["run", flag, "x"]);
    assert_rejected(&out, flag);
}

#[test]
fn run_web_resolve_is_unknown() {
    let project = home("project");
    let out = run(
        "web-resolve",
        &[
            "run",
            "--project",
            project.to_str().unwrap(),
            "--web-resolve",
            "docs.test=127.0.0.1:80",
            "x",
        ],
    );
    assert_rejected(&out, "--web-resolve");
}

#[test]
fn extract_hang_and_crash_are_unknown() {
    // У обычной сборки ошибка должна возникнуть до --help. При регрессии
    // справка прервёт разбор, не запуская зависание или аварийный выход.
    for (name, flag) in [("hang", "--hang"), ("crash", "--crash")] {
        assert_rejected(&run(name, &["extract", flag, "html", "--help"]), flag);
    }
}

/// R1-M D143: с `ZA_SECRET_X` и без `[memory]` облачный эндпоинт — `inactive` с причиной
/// «память не настроена»; до провайдера (несуществующий порт) дело не доходит.
#[test]
fn env_secret_not_read_without_test_hooks() {
    let home = home("no-env-secret");
    std::fs::write(
        home.join("config.toml"),
        "[models]\n[[models.endpoints]]\nid = \"cloud\"\nbackend = \"anthropic\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"m\"\nkey_ref = \"x\"\n",
    )
    .unwrap();
    let value = ["env", "-value-", "0123456789abcdef"].concat();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bfg"));
    support::process::strip_private_env(&mut cmd);
    let out = cmd
        .args(["models", "probe", "cloud", "--json"])
        .env("ZA_HOME", &home)
        .env("ZA_SECRET_X", &value)
        .env_remove("LLAMA_URL")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v["state"], "inactive", "{v}");
    assert_eq!(
        v["reason"], "ключ x недоступен: память не настроена ([memory] url)",
        "{v}"
    );
    assert!(!stdout.contains(&value));
}
