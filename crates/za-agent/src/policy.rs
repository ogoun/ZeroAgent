//! Движок политики R1-C1 (D77–D83; SEC-001…005, SEC-030…036): правила `allow`, `ask`,
//! `deny` по инструменту, пути, разобранной команде и хосту (R1-C2 D105), гранты доступа
//! вне проекта, защищённые пути, режим `bypass`, доверие к проекту и метка недоверенного
//! содержимого.
//!
//! [`decide`] — чистая функция от предметов вызова ([`Subjects`]), их разрешённых путей,
//! режима, доверия, грантов, меток и снимка политики ([`PolicySnapshot`]). Чтений вне
//! эффектов в ней нет (D30): при реплее то же состояние даёт то же решение (D92).
//!
//! Порядок (D80): ранний выход только у `Deny`, у прерывания доверия и у `Allow`.
//! 1. Встроенные запреты, которые не снимают ни правила, ни гранты, ни `bypass`, и которых
//!    нет в снимке политики и её хэше:
//!    - защищённый путь — `Deny("protected path")`: нативная запись в защищённый путь
//!      (D79), любой доступ к защищённому месту памяти `ZA_HOME`, `~/.zeroaimemory/` и
//!      слово команды `bash` внутри него (R1-M D157);
//!    - клиент памяти — `Deny("memory client")`: имя команды любого сегмента `bash` —
//!      `zam` (R1-M D158).
//! 2. Любое правило `deny` — `Deny("policy rule")`.
//! 3. Запрет режима ([`gate`], D14) — `Deny`.
//! 4. `Exec` в недоверенном проекте — [`Decision::Trust`], после отказа —
//!    `Deny("untrusted project")` (D83).
//! 5. Причины `Ask` собираются все: `irreversible` и `rule` (не снимаются ничем: ни
//!    грантом, ни `allow`, ни `bypass`), `outside_project` (снимают только грант или
//!    глобальное `allow` с `path`), `mode` (снимают глобальное `allow` и `bypass`, кроме
//!    `Approval::Always`). `rule` даёт правило `ask`, а также правило `deny` или `ask` с
//!    `domain`, если хост вызова неизвестен ([`Subjects::hosts_unknown`], D104).
//!
//! Правило с `domain` (D105) только ужесточает: `deny` — отказ по совпавшему хосту, `ask` —
//! вопрос; `allow` с `domain` ничего не разрешает (при сборке — `warn`). Хосты вызова
//! нормализованы ([`normalize_host`], D124), шаблон нормализуется и проверяется при сборке
//! снимка (`domain_pattern`: строгое подмножество, иначе ошибка).
//!
//! Метка недоверенного содержимого run ([`PolicyCx::taint`], D82) вопроса не даёт
//! (решение заказчика 2026-11-11: чтение из сети на запуск команд не влияет). Она —
//! происхождение данных в журнале и аудите.
//!
//! Классификатор необратимых команд — дополнительный слой (D81): основная защита —
//! граница проекта, чекпоинты и режимы с подтверждением.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use za_core::net::normalize_host;
use za_core::paths::{self, LexPath, PathError, ResolvedPath, Roots};
use za_core::shell::{self, Segment};
use za_core::{Access, Approval, Gate, RawPath, RiskClass, Subjects, ToolKind, ToolSpec, gate};
use za_protocol::{RunMode, approval_reason, canonical_json, deny_reason};

use crate::prompt::escape_untrusted;

/// Действие правила `[[policy.rules]]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleAction {
    Allow,
    Ask,
    Deny,
}

/// Правило политики (D80): срабатывает, если совпали все заданные поля.
///
/// - `tool` — имя инструмента (шаблон glob, с учётом регистра);
/// - `path` — путь вызова: внутри проекта относительный через `/`, абсолютный шаблон —
///   с абсолютным каноническим путём (glob по компонентам, на Windows без учёта регистра);
/// - `command` — разобранная команда (D81): `deny` и `ask` — `argv0` или текст любого
///   сегмента, `allow` — текст каждого сегмента без подстановок и перенаправлений;
/// - `domain` — хост вызова (R1-C2 D105): имя с glob `*`, `?` без учёта регистра (метка —
///   `[a-z0-9_-]` после punycode) или IP-литерал без glob; `*` пересекает точки
///   (`*.example.com` — поддомены, но не сам `example.com`). Действует у `deny` и `ask`:
///   правило `allow` с `domain` ничего не разрешает. Неизвестный хост вызова при
///   подходящем правиле — вопрос с причиной `rule` (D104).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub action: RuleAction,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    /// Шаблон хоста; в снимке — нормализованный ([`PolicySnapshot::build`]). Без поля
    /// правило сериализуется как в R1-C1: хэш прежних политик не меняется.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

/// Грант из глобальной конфигурации `[[policy.grants]]` (D78).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantConfig {
    pub path: PathBuf,
    #[serde(default)]
    pub mode: GrantMode,
    #[serde(default)]
    pub reason: String,
}

/// Раздел `[policy]` конфигурации: глобальной (`ZA_HOME/config.toml`) или проектной
/// (`.zero-agent/config.toml`, только у доверенного проекта). У проекта действуют только
/// правила `ask` и `deny` (ARC-041).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PolicyConfig {
    pub allow_bypass: bool,
    pub rules: Vec<Rule>,
    pub grants: Vec<GrantConfig>,
}

/// Источник правила снимка.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSource {
    Global,
    Project,
}

/// Снимок политики run (D80, D92): входит в снимок run и не меняется до границы шага.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicySnapshot {
    /// `[policy] allow_bypass` глобальной конфигурации.
    pub allow_bypass: bool,
    /// Действующие правила: глобальные, затем проектные `ask` и `deny`.
    pub rules: Vec<(RuleSource, Rule)>,
    /// BLAKE3 hex канонического JSON `{allow_bypass, rules, grants}`.
    pub hash: String,
    /// Отброшенные проектные `allow` (для `policy.loaded`).
    pub ignored: Vec<Rule>,
}

/// Ошибка политики. Тексты — для человека (CLI, конфигурация), на русском.
#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("policy.rules[{0}]: нужно хотя бы одно поле tool, path, command или domain")]
    Empty(usize),
    #[error("policy.rules[{0}].{1}: неверный шаблон: {2}")]
    Glob(usize, &'static str, String),
    #[error(
        "режим bypass выключен: задайте [policy] allow_bypass = true в глобальной конфигурации"
    )]
    BypassDisabled,
}

impl PolicySnapshot {
    /// Снимок из глобальной и проектной конфигурации (D80, ARC-041). Правило без полей
    /// и неверный шаблон — ошибка; проектные `allow` отбрасываются с `warn` и попадают в
    /// [`PolicySnapshot::ignored`]; `allow_bypass` и гранты проекта не действуют. Шаблон
    /// `domain` в снимке — нормализованный (D105); глобальное `allow` с `domain` остаётся в
    /// снимке, но ничего не разрешает — `warn`.
    pub fn build(
        global: &PolicyConfig,
        project: Option<&PolicyConfig>,
    ) -> Result<Self, PolicyError> {
        let mut rules = Vec::new();
        for (i, r) in global.rules.iter().enumerate() {
            let r = check_rule(i, r)?;
            if r.action == RuleAction::Allow && r.domain.is_some() {
                // Правило остаётся в снимке и хэше, но не действует (M3 ревью задачи 4).
                tracing::warn!(
                    index = i,
                    "правило allow с domain ничего не разрешает (D105)"
                );
            }
            rules.push((RuleSource::Global, r));
        }
        let mut ignored = Vec::new();
        if let Some(p) = project {
            for (i, r) in p.rules.iter().enumerate() {
                let r = check_rule(i, r)?;
                if r.action == RuleAction::Allow {
                    tracing::warn!(index = i, "проектное правило allow не действует (ARC-041)");
                    ignored.push(r);
                } else {
                    rules.push((RuleSource::Project, r));
                }
            }
            if p.allow_bypass {
                tracing::warn!("allow_bypass проектной конфигурации не действует (ARC-041)");
            }
            if !p.grants.is_empty() {
                tracing::warn!(
                    count = p.grants.len(),
                    "гранты проектной конфигурации не действуют: только глобальные (ARC-041)"
                );
            }
        }
        let hash = policy_hash(global.allow_bypass, &rules, &global.grants);
        Ok(Self {
            allow_bypass: global.allow_bypass,
            rules,
            hash,
            ignored,
        })
    }

    /// Косвенная запись из плана не должна обходить запрос подтверждения
    /// или запрет для явного инструмента памяти на любом тире.
    pub fn permits_plan_sync(&self) -> bool {
        self.permits_implicit(&["memory", "memory_update_entry"])
    }

    pub(crate) fn permits_task_sync(&self) -> bool {
        self.permits_implicit(&["memory", "memory_update_entry", "memory_log"])
    }

    pub(crate) fn permits_history_search(&self) -> bool {
        self.permits_implicit(&["memory", "memory_search"])
    }

    pub(crate) fn permits_history_read(&self) -> bool {
        self.permits_implicit(&["memory", "memory_read"])
    }

    pub fn permits_code_sync(&self) -> bool {
        self.permits_implicit(&["memory", "memory_update_entry", "memory_code"])
    }

    fn permits_implicit(&self, names: &[&str]) -> bool {
        !self.rules.iter().any(|(_, rule)| {
            rule.action != RuleAction::Allow
                && rule.path.is_none()
                && rule.command.is_none()
                && rule.domain.is_none()
                && rule.tool.as_deref().is_some_and(|pattern| {
                    text_glob(pattern, true)
                        .map_or(true, |g| names.iter().any(|name| g.is_match(name)))
                })
        })
    }

    /// Режим run допустим политикой: `bypass` — только при `allow_bypass` (D80).
    pub fn check_mode(&self, mode: RunMode) -> Result<(), PolicyError> {
        if mode == RunMode::Bypass && !self.allow_bypass {
            return Err(PolicyError::BypassDisabled);
        }
        Ok(())
    }
}

/// Хэш политики: BLAKE3 канонического JSON (ключи по порядку). Пути грантов — строкой
/// с потерями (`to_string_lossy`): хэш определён и для путей не в UTF-8.
fn policy_hash(allow_bypass: bool, rules: &[(RuleSource, Rule)], grants: &[GrantConfig]) -> String {
    let rules: Vec<Value> = rules
        .iter()
        .map(|(src, r)| json!({"source": src, "rule": r}))
        .collect();
    let grants: Vec<Value> = grants
        .iter()
        .map(|g| json!({"path": g.path.to_string_lossy(), "mode": g.mode, "reason": g.reason}))
        .collect();
    let v = json!({"allow_bypass": allow_bypass, "rules": rules, "grants": grants});
    blake3::hash(canonical_json(&v).as_bytes())
        .to_hex()
        .to_string()
}

/// Проверка правила при сборке: хотя бы одно поле, шаблоны собираются, в `path` нет `..`.
/// Возвращает правило снимка: шаблон `domain` нормализован ([`domain_pattern`]).
fn check_rule(i: usize, r: &Rule) -> Result<Rule, PolicyError> {
    if r.tool.is_none() && r.path.is_none() && r.command.is_none() && r.domain.is_none() {
        return Err(PolicyError::Empty(i));
    }
    let bad = |field: &'static str, why: String| PolicyError::Glob(i, field, why);
    let mut out = r.clone();
    for (field, pat) in [
        ("tool", &r.tool),
        ("path", &r.path),
        ("command", &r.command),
        ("domain", &r.domain),
    ] {
        let Some(pat) = pat else { continue };
        if pat.is_empty() {
            return Err(bad(field, "пустой шаблон".to_owned()));
        }
        let built = match field {
            "path" => path_glob(pat).map(|_| ()),
            "domain" => {
                let norm = domain_pattern(pat).map_err(|why| bad(field, why.to_owned()))?;
                let built = domain_glob(&norm).map(|_| ());
                out.domain = Some(norm);
                built
            }
            _ => text_glob(pat, false).map(|_| ()),
        };
        built.map_err(|e| bad(field, e.to_string()))?;
        if field == "command" {
            text_glob(&argv0_pattern(pat), true).map_err(|e| bad(field, e.to_string()))?;
            // Слова шаблона по отдельности (нормализованная команда, I2): `echo {a b}`
            // — верный glob целиком, но не по словам (N1 повторного ревью).
            if CommandWords::new(pat).is_none() {
                return Err(bad(
                    field,
                    "каждое слово шаблона должно быть верным шаблоном glob".to_owned(),
                ));
            }
        }
        if field == "path" && slashed(pat).split('/').any(|c| c == "..") {
            return Err(bad(
                field,
                "компонент `..` недопустим: путь сверяется канонически".to_owned(),
            ));
        }
    }
    Ok(out)
}

// ---- Шаблоны ----

/// Шаблон пути через `/`: на Windows `\` — разделитель.
fn slashed(s: &str) -> String {
    if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s.to_owned()
    }
}

/// Шаблон или путь через `/` абсолютный: `/…` или `X:/…`.
fn is_absolute_pattern(s: &str) -> bool {
    let b = s.as_bytes();
    s.starts_with('/')
        || (cfg!(windows) && b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// Шаблон `path`: `*` не пересекает `/`, `**` — пересекает; на Windows без учёта регистра.
/// Второе значение — шаблон абсолютный.
fn path_glob(pat: &str) -> Result<(GlobMatcher, bool), globset::Error> {
    let norm = slashed(pat);
    let m = GlobBuilder::new(&norm)
        .literal_separator(true)
        .case_insensitive(cfg!(windows))
        .backslash_escape(false)
        .build()?
        .compile_matcher();
    Ok((m, is_absolute_pattern(&norm)))
}

/// Шаблон текста (имя инструмента, сегмент команды): `*` пересекает любые символы,
/// `\` — обычный символ на всех ОС (пути Windows в командах, m6 ревью).
fn text_glob(pat: &str, case_insensitive: bool) -> Result<GlobMatcher, globset::Error> {
    Ok(GlobBuilder::new(pat)
        .literal_separator(false)
        .case_insensitive(case_insensitive)
        .backslash_escape(false)
        .build()?
        .compile_matcher())
}

/// Символы шаблона glob в `domain`: только `*` и `?` (I1 ревью задачи 4). Классы `[…]` и
/// альтернативы `{…}` не поддерживаются: в шаблоне это ошибка, а не glob.
const GLOB_META: [char; 2] = ['*', '?'];

/// Разделители меток IDNA (UTS 46): точка и её полноширинные и идеографические формы.
const LABEL_DOTS: [char; 4] = ['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'];

/// Текст ошибки шаблона-имени с недопустимым символом.
const BAD_NAME: &str =
    "в имени допустимы только a-z, 0-9, `-`, `_` и `*`, `?`: без схемы, порта, пути, скобок";

/// Нормализованный шаблон `domain` (D105, D124) — та же форма, что у хостов вызова.
///
/// - Шаблон без `*` и `?` (имя хоста или IP-литерал, IPv6 — в `[…]` или без скобок)
///   нормализуется целиком [`normalize_host`]: последняя точка, регистр, punycode,
///   каноническая запись IP. Так `deny domain="127.1"` совпадает с хостом `127.0.0.1`.
/// - Шаблон с `*` или `?` — по меткам: снимается одна последняя точка; ASCII-метки только в
///   нижний регистр; метки не из ASCII — в punycode той же [`normalize_host`]. Метка не из
///   ASCII с символом glob — ошибка: такой шаблон не совпал бы ни с одним хостом.
///
/// **Строгое подмножество (I1 ревью задачи 4).** После нормализации каждая метка имени —
/// только `[a-z0-9_-]` и `*`, `?` (`_` — Ruling прохода fix-4: `_dmarc`, имена служб);
/// IP-адрес — только литералом, без glob ([`ip_like`]). Иначе (`evil.test/*`,
/// `*.evil.test:443`, `https://*.evil.test`, пробел, `[fe80::*]`, `{a,b}`, `%`) — ошибка:
/// такой `deny` молча не совпал бы ни с одним хостом.
///
/// Пустой шаблон, пустая метка (`a..b`), недопустимое имя — ошибка. Результат функции —
/// её неподвижная точка (снимок из журнала собирается тем же шаблоном).
fn domain_pattern(pat: &str) -> Result<String, &'static str> {
    if !pat.contains(GLOB_META) {
        // IPv6 без скобок (так его записывает `normalize_host`) — как литерал в скобках.
        let host = if pat.contains(':') && !pat.starts_with('[') {
            format!("[{pat}]")
        } else {
            pat.to_owned()
        };
        let norm = normalize_host(&host).ok_or("недопустимое имя хоста")?;
        return if norm.parse::<std::net::IpAddr>().is_ok() || name_chars(&norm) {
            Ok(norm)
        } else {
            Err(BAD_NAME)
        };
    }
    let s = pat.strip_suffix('.').unwrap_or(pat);
    let mut labels = Vec::new();
    for label in s.split(LABEL_DOTS) {
        if label.is_empty() {
            return Err("пустая метка");
        }
        if label.is_ascii() {
            labels.push(label.to_ascii_lowercase());
            continue;
        }
        if label.contains(GLOB_META) {
            return Err("метка не из ASCII не может содержать символы шаблона");
        }
        // IDNA действует по меткам; служебная последняя метка `a` не даёт прочесть метку
        // из цифр (`１２３`) как IPv4.
        let ascii = normalize_host(&format!("{label}.a"))
            .and_then(|n| n.strip_suffix(".a").map(str::to_owned))
            .filter(|n| !n.is_empty() && !n.contains('.'))
            .ok_or("метка не переводится в punycode")?;
        labels.push(ascii);
    }
    let norm = labels.join(".");
    if !name_chars(&norm) {
        return Err(BAD_NAME);
    }
    if ip_like(&labels) {
        return Err("IP-адрес — только литералом, без `*` и `?`");
    }
    Ok(norm)
}

/// Каждая метка — непустая, из `[a-z0-9_-]` и символов glob `*`, `?`.
fn name_chars(s: &str) -> bool {
    s.split('.').all(|l| {
        !l.is_empty()
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_*?".contains(&b))
    })
}

/// Шаблон с glob похож на IP-адрес (I1 ревью задачи 4: IP — только литералом).
///
/// - Все метки из цифр и `*`, `?` (`192.168.*.*`, `10.*`): шаблон по числам смешал бы адреса
///   и имена (`10.*` — и `10.0.0.1`, и `10.example`).
/// - Последняя метка без `*`, `?` — число IPv4 по WHATWG, десятичное или `0x…` (`*.1`,
///   `a*.1`, `*.0x1`): хост с такой меткой — только IPv4, а имя с ней не совпадёт ни с одним
///   хостом. Метка с glob (`a.1*`) может совпасть с именем (`a.1abc`) — m3 ревью fix-4.
fn ip_like(labels: &[String]) -> bool {
    let num = |l: &str, hex: bool| {
        l.bytes().all(|b| {
            b"*?".contains(&b)
                || if hex {
                    b.is_ascii_hexdigit()
                } else {
                    b.is_ascii_digit()
                }
        })
    };
    let digit = |l: &String| l.bytes().any(|b| b.is_ascii_digit());
    let last_num = labels.last().is_some_and(|l| {
        !l.contains(GLOB_META)
            && match l.strip_prefix("0x") {
                Some(h) => num(h, true),
                None => digit(l) && num(l, false),
            }
    });
    last_num || (labels.iter().all(|l| num(l, false)) && labels.iter().any(digit))
}

/// Шаблон `domain` (нормализованный): `*` пересекает точки, без учёта регистра.
fn domain_glob(norm: &str) -> Result<GlobMatcher, globset::Error> {
    text_glob(norm, true)
}

/// Шаблон `command` для сравнения с `argv0` (D80): без регистра и `.exe`, как имя
/// команды у [`shell::argv0`].
fn argv0_pattern(pat: &str) -> String {
    let p = pat.trim().to_lowercase();
    p.strip_suffix(".exe").map(str::to_owned).unwrap_or(p)
}

/// Шаблон `command` для `deny` и `ask` по нормализованной команде (I2 ревью):
/// имя — как у [`shell::command_args`] (без обёрток, пути, регистра и `.exe`), слова
/// шаблона после имени — по порядку среди аргументов, между ними допускаются другие
/// (опции git, флаги).
struct CommandWords {
    name: GlobMatcher,
    rest: Vec<GlobMatcher>,
}

impl CommandWords {
    fn new(pat: &str) -> Option<Self> {
        let mut words = pat.split_whitespace();
        let name = text_glob(&argv0_pattern(words.next()?), true).ok()?;
        let rest = words
            .map(|w| text_glob(w, false).ok())
            .collect::<Option<Vec<_>>>()?;
        Some(Self { name, rest })
    }

    fn matches(&self, seg: &Segment) -> bool {
        let Some((name, args)) = shell::command_args(seg) else {
            return false;
        };
        if !self.name.is_match(&name) {
            return false;
        }
        let mut args = args.iter();
        self.rest
            .iter()
            .all(|w| args.by_ref().any(|a| w.is_match(a)))
    }
}

/// Шаблон `command` правила: текст сегмента, имя команды и нормализованная команда.
struct CommandMatch {
    text: GlobMatcher,
    argv0: GlobMatcher,
    words: CommandWords,
}

/// Скомпилированное правило. Неверный шаблон (снимок из журнала, собранный не через
/// [`PolicySnapshot::build`]) — в безопасную сторону: `deny` и `ask` срабатывают,
/// `allow` — нет.
struct Compiled<'a> {
    source: RuleSource,
    rule: &'a Rule,
    tool: Option<Option<GlobMatcher>>,
    path: Option<Option<(GlobMatcher, bool)>>,
    command: Option<Option<CommandMatch>>,
    domain: Option<Option<GlobMatcher>>,
}

impl<'a> Compiled<'a> {
    fn new(source: RuleSource, rule: &'a Rule) -> Self {
        let has_dotdot = |p: &str| slashed(p).split('/').any(|c| c == "..");
        Self {
            source,
            rule,
            // Имена инструментов — в нижнем регистре: шаблон без учёта регистра (m2).
            tool: rule.tool.as_deref().map(|p| text_glob(p, true).ok()),
            path: rule.path.as_deref().map(|p| {
                path_glob(p)
                    .ok()
                    .filter(|_| !p.is_empty() && !has_dotdot(p))
            }),
            command: rule.command.as_deref().map(|p| {
                Some(CommandMatch {
                    text: text_glob(p, false).ok()?,
                    argv0: text_glob(&argv0_pattern(p), true).ok()?,
                    words: CommandWords::new(p)?,
                })
            }),
            // Снимок из `build` уже нормализован: повторная нормализация его не меняет.
            domain: rule
                .domain
                .as_deref()
                .map(|p| domain_pattern(p).ok().and_then(|n| domain_glob(&n).ok())),
        }
    }

    fn broken(&self) -> bool {
        matches!(self.tool, Some(None))
            || matches!(self.path, Some(None))
            || matches!(self.command, Some(None))
            || matches!(self.domain, Some(None))
    }

    /// Условия `tool` и `command`; `strict` — семантика `allow` для команды.
    fn tool_and_command(&self, call: &Call<'_>, strict: bool) -> bool {
        let tool_ok = match &self.tool {
            None => true,
            Some(m) => m.as_ref().is_some_and(|m| m.is_match(call.tool)),
        };
        let cmd_ok = match &self.command {
            None => true,
            Some(None) => false,
            Some(Some(m)) => {
                if !call.has_command || call.segments.is_empty() {
                    false
                } else if strict {
                    call.segments
                        .iter()
                        .all(|s| allow_segment(s) && m.text.is_match(&s.text))
                } else {
                    call.segments.iter().any(|s| {
                        m.text.is_match(&s.text)
                            || shell::argv0(s).is_some_and(|a| m.argv0.is_match(&a))
                            || m.words.matches(s)
                    })
                }
            }
        };
        tool_ok && cmd_ok
    }

    /// Шаблон `path` совпал с путём вызова.
    fn path_matches(&self, p: &CallPath) -> bool {
        match &self.path {
            None | Some(None) => false,
            Some(Some((m, absolute))) => {
                if *absolute {
                    m.is_match(&p.abs)
                } else {
                    p.rel.as_ref().is_some_and(|r| m.is_match(r))
                }
            }
        }
    }

    /// `deny` или `ask` сработало: все заданные поля совпали, `path` — с любым путём,
    /// `domain` — с любым хостом вызова. Сломанный шаблон — срабатывает.
    fn fires(&self, call: &Call<'_>) -> bool {
        self.matches_call(call, false)
    }

    /// Правило `deny` или `ask` с `domain` у вызова с неизвестным хостом (D104, D105):
    /// прочие поля совпали, а хост, который мог бы совпасть, определить нельзя — вопрос
    /// с причиной `rule` (а не отказ: хост мог и не совпасть).
    fn fires_unknown_host(&self, call: &Call<'_>) -> bool {
        self.rule.action != RuleAction::Allow
            && self.rule.domain.is_some()
            && call.hosts_unknown
            && self.matches_call(call, true)
    }

    /// Совпадение заданных полей для `deny` и `ask`; `any_host` — поле `domain` не
    /// сверяется (хост неизвестен).
    fn matches_call(&self, call: &Call<'_>, any_host: bool) -> bool {
        if self.broken() {
            return true;
        }
        let path_ok = match &self.path {
            None => true,
            Some(_) => {
                call.paths.iter().any(|p| self.path_matches(p))
                    || (self.rule.action == RuleAction::Deny
                        && call.words.iter().any(|p| self.path_matches(p)))
            }
        };
        let domain_ok = match &self.domain {
            None => true,
            Some(_) if any_host => true,
            Some(m) => m
                .as_ref()
                .is_some_and(|m| call.hosts.iter().any(|h| m.is_match(h))),
        };
        path_ok && domain_ok && self.tool_and_command(call, false)
    }

    /// Глобальное `allow` применимо к вызову: правило глобальное, шаблоны целы, без
    /// `domain` (D105: правило по домену только ужесточает), а у команды (`Exec`) задано
    /// поле `command` (C1 ревью: правило по `path` или `tool` не разрешает произвольную
    /// команду).
    fn allow_applies(&self, call: &Call<'_>) -> bool {
        !self.broken()
            && self.source == RuleSource::Global
            && self.rule.action == RuleAction::Allow
            && self.rule.domain.is_none()
            && (!call.exec || self.rule.command.is_some())
    }

    /// Глобальное `allow` совпало с вызовом целиком: `path` — с каждым путём (и пути есть).
    fn allows(&self, call: &Call<'_>) -> bool {
        if !self.allow_applies(call) {
            return false;
        }
        let path_ok = match &self.path {
            None => true,
            Some(_) => !call.paths.is_empty() && call.paths.iter().all(|p| self.path_matches(p)),
        };
        path_ok && self.tool_and_command(call, true)
    }

    /// Глобальное `allow` с `path` покрывает внешний путь (D77): явное указание пользователя.
    fn allows_path(&self, call: &Call<'_>, p: &CallPath) -> bool {
        self.allow_applies(call) && self.path_matches(p) && self.tool_and_command(call, true)
    }
}

/// Сегмент допускает `allow` (D80, Ruling 7.16): без подстановок, перенаправлений и
/// неразобранных конструкций.
fn allow_segment(s: &Segment) -> bool {
    !s.has_subst && !s.unparsed && s.redirects.is_empty()
}

// ---- Вызов ----

/// Путь вызова для правил и границы.
struct CallPath {
    /// Канонический путь.
    path: PathBuf,
    /// Доступ для покрытия грантом: у команды — запись (I1 ревью).
    cover: Access,
    /// Абсолютный путь через `/`.
    abs: String,
    /// Внутри проекта — относительный через `/`.
    rel: Option<String>,
    /// Вне проекта, `~` команды или `ZA_HOME`.
    outside: bool,
    /// Вне проекта так, что грант и `allow` не снимают: `~` команды (путь неизвестен до
    /// оболочки) или `ZA_HOME` (защищённое место, D79, D157).
    pinned: bool,
    /// Встроенный запрет пути (шаг 1 [`decide`]): у пути вызова — по разрешению и
    /// [`paths::protected_place`] / [`paths::sealed_place`], у слова команды — только
    /// защищённое место памяти (D157).
    protected: bool,
}

struct Call<'a> {
    tool: &'a str,
    /// Вызов запускает команду (`ToolKind::Exec`).
    exec: bool,
    has_command: bool,
    segments: &'a [Segment],
    paths: Vec<CallPath>,
    /// Все слова-аргументы и цели перенаправлений сегментов команды, разобранные
    /// лексически ([`command_words`]): по ним сверяются правила `deny` с `path` (Ruling:
    /// слова bash) и защищённые места памяти (D157).
    words: Vec<CallPath>,
    /// Разрешение не соответствует [`subject_paths`]: граница неизвестна.
    unresolved: bool,
    /// Нормализованные хосты вызова ([`Subjects::hosts`], D124).
    hosts: &'a [String],
    /// Хост вызова неизвестен ([`Subjects::hosts_unknown`], D104).
    hosts_unknown: bool,
}

/// Пути вызова, которые пакет разрешает перед решением (D77, D98) и передаёт в
/// [`decide`] в том же порядке: [`Subjects::paths`], затем `cwd` команды с доступом
/// `Exec` (команда в чужом каталоге может в нём писать).
pub fn subject_paths(s: &Subjects) -> Vec<RawPath> {
    let mut out = s.paths.clone();
    if let Some(cwd) = &s.cwd {
        out.push(RawPath {
            arg: cwd.clone(),
            access: Access::Exec,
        });
    }
    out
}

fn call_of<'a>(
    cx: &PolicyCx<'_>,
    spec: &'a ToolSpec,
    s: &'a Subjects,
    resolved: &[ResolvedPath],
) -> Call<'a> {
    let raw = subject_paths(s);
    let exec = spec.kind == ToolKind::Exec;
    let project = &cx.roots.project;
    let paths = raw
        .iter()
        .zip(resolved)
        .map(|(r, p)| {
            let inside = p.inside && paths::within(project, &p.path);
            // Оболочка раскрывает начало домашнего каталога (`~`, `$HOME`, `%USERPROFILE%`,
            // `$env:USERPROFILE`, D157) сама; нативные инструменты — нет (D76). Такой путь —
            // вне проекта и не покрывается грантом: раскрытие по корням — best effort.
            let tilde = exec && (r.arg.starts_with('~') || shell::home_rest(&r.arg).is_some());
            let home = paths::in_za_home(cx.roots, &p.path);
            CallPath {
                abs: slashed(&p.path.to_string_lossy()),
                rel: inside.then(|| paths::display(project, &p.path)),
                outside: !inside || tilde || home,
                pinned: tilde || home,
                // Повтор проверки `resolve` (D80, D157): защищённое место — при любом
                // доступе, прочие защищённые пути — от записи.
                protected: p.protected
                    || paths::sealed_place(cx.roots, &p.path)
                    || (r.access == Access::Write && paths::protected_place(cx.roots, &p.path)),
                // Команда с путём может в него писать (`cp`, `tee`, `sed -i`): грант `ro`
                // её не покрывает (I1 ревью, решение заказчика (а)).
                cover: if exec { Access::Write } else { r.access },
                path: p.path.clone(),
            }
        })
        .collect();
    Call {
        tool: &spec.schema.name,
        exec,
        has_command: s.command.is_some(),
        segments: &s.segments,
        paths,
        words: if exec {
            command_words(cx, s)
        } else {
            Vec::new()
        },
        unresolved: raw.len() != resolved.len(),
        hosts: &s.hosts,
        hosts_unknown: s.hosts_unknown,
    }
}

/// Слова сегментов команды как пути (лексически, без ввода-вывода): все слова `argv`,
/// цели перенаправлений и значения опций (`--file=…`, `-Path:…`, `of=…`) каждого сегмента
/// — в том числе тел подстановок и строки вложенной интерпретации, которые [`Subjects`]
/// несёт отдельными сегментами (D81). Относительные — от `cwd`, если он задан; слово с
/// началом домашнего каталога ([`shell::HOME_PREFIXES`]) раскрывается по [`Roots::home`].
/// Слово, которое [`paths::classify`] отвергает, пропускается.
///
/// Слова сверяются с правилами `deny` по `path` и с защищёнными местами памяти
/// ([`paths::sealed_place`], D157: `CallPath::protected`). Граница проекта считается по
/// [`subject_paths`]. Косвенные пути (переменные, подстановки, `cd` и относительный путь)
/// не ловятся — best effort (SEC-002, ADR 0007).
fn command_words(cx: &PolicyCx<'_>, s: &Subjects) -> Vec<CallPath> {
    let project = &cx.roots.project;
    let base = s
        .cwd
        .as_deref()
        .and_then(|c| paths::classify(project, c).ok())
        .map_or_else(|| project.clone(), |l| l.as_path().to_path_buf());
    let mut out: Vec<CallPath> = Vec::new();
    for seg in &s.segments {
        let redirects = seg
            .redirects
            .iter()
            .map(|r| r.trim_start_matches(|c: char| c.is_ascii_digit() || "<>&|".contains(c)));
        for word in seg.argv.iter().map(String::as_str).chain(redirects) {
            for w in word_values(word) {
                let path = match cx.roots.home.as_deref().and_then(|h| home_word(h, w)) {
                    Some(Ok(lex)) => lex.as_path().to_path_buf(),
                    _ => match paths::classify(&base, w) {
                        Ok(lex) => lex.as_path().to_path_buf(),
                        Err(_) => continue,
                    },
                };
                let inside = paths::within(project, &path);
                let abs = slashed(&path.to_string_lossy());
                if out.iter().any(|p| p.abs == abs) {
                    continue;
                }
                out.push(CallPath {
                    abs,
                    rel: inside.then(|| paths::display(project, &path)),
                    outside: !inside,
                    pinned: false,
                    protected: paths::sealed_place(cx.roots, &path),
                    cover: Access::Write,
                    path,
                });
            }
        }
    }
    out
}

/// Слово и его значение-путь: после первого `=` (`--file=…`, `of=…`) и у опции после
/// первого `:` (`-Path:…` PowerShell). Пустые не выдаются.
fn word_values(w: &str) -> impl Iterator<Item = &str> {
    let eq = w.split_once('=').map(|(_, v)| v);
    let colon = w
        .starts_with('-')
        .then(|| w.split_once(':').map(|(_, v)| v))
        .flatten();
    std::iter::once(w)
        .chain(eq)
        .chain(colon)
        .filter(|v| !v.is_empty())
}

/// Слово с началом домашнего каталога ([`shell::home_rest`]) — лексический путь от
/// домашнего каталога `home` ([`paths::classify`]: `..` не уходит за корень, сетевой и
/// device-путь — ошибка); хвост делится и по `/`, и по `\` на любой ОС (в безопасную
/// сторону). Не такое слово — `None`.
fn home_word(home: &Path, w: &str) -> Option<Result<LexPath, PathError>> {
    let rel = shell::home_rest(w)?.replace('\\', "/");
    let rel = rel.trim_start_matches('/');
    Some(paths::classify(
        home,
        if rel.is_empty() { "." } else { rel },
    ))
}

/// Лексический путь слова-пути команды `bash` ([`Subjects::paths`], D77): слово с началом
/// домашнего каталога (`~`, `$HOME`, `%USERPROFILE%`, `$env:USERPROFILE`, D157) — от
/// [`Roots::home`], если он задан (оболочка раскрывает начало сама); прочее и без
/// домашнего каталога — от корня проекта, как аргумент нативного инструмента. Пакет
/// вызовов разрешает так пути команды перед решением; граница таких слов — вне проекта
/// при любом разрешении (`call_of`).
pub fn command_path(roots: &Roots, arg: &str) -> Result<LexPath, PathError> {
    match roots.home.as_deref().and_then(|h| home_word(h, arg)) {
        Some(lex) => lex,
        None => paths::classify(&roots.project, arg),
    }
}

/// Имя команды клиента ZeroAIMemory (D158) — как его даёт [`shell::argv0`]: без пути,
/// `.exe` и регистра.
const MEMORY_CLIENT_NAME: &str = "zam";

/// Сегмент вызывает клиент памяти `zam` (D158): имя команды по [`shell::argv0`] — сквозь
/// обёртки (`env`, `sudo`, `timeout`, оператор вызова `&`), без пути, `.exe` и регистра.
/// Сегменты внутреннего кода (`sh -c`, `bash -c`, `pwsh -Command`, `cmd /c`, `eval`,
/// `iex`) и тела подстановок [`shell::segments`] отдаёт отдельными сегментами следом за
/// своим, поэтому проверка каждого сегмента их покрывает. Имя из переменной или
/// подстановки, непрозрачный код и переименованный бинарник не ловятся (ADR 0007).
fn memory_client_segment(seg: &Segment) -> bool {
    shell::argv0(seg).is_some_and(|n| n == MEMORY_CLIENT_NAME)
}

// ---- Гранты ----

/// Режим гранта: `ro` — чтение, `rw` — чтение, запись и запуск команд в каталоге.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantMode {
    #[default]
    Ro,
    Rw,
}

impl GrantMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ro => "ro",
            Self::Rw => "rw",
        }
    }
}

/// Откуда грант (D78).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantSource {
    /// Флаг `run --grant`.
    Cli,
    /// Одобренный `request_grant`.
    Request,
    /// `[[policy.grants]]` глобальной конфигурации.
    Config,
}

/// Грант доступа вне проекта до конца run (D78); `path` — канонический.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    pub path: PathBuf,
    pub mode: GrantMode,
    pub source: GrantSource,
    pub reason: String,
}

/// Грант покрывает канонический путь: по компонентам, ординально ([`paths::within`]:
/// `/data` не покрывает `/data2`, Ruling 7.22, I1). `ro` — только чтение; `rw` — и
/// запись, и рабочий каталог команды.
pub fn covers(grants: &[Grant], path: &Path, access: Access) -> bool {
    grants.iter().any(|g| {
        paths::within(&g.path, path)
            && match access {
                Access::Read => true,
                Access::Write | Access::Exec => g.mode == GrantMode::Rw,
            }
    })
}

/// Значение флага `run --grant <путь>[=ro|=rw]` (D78): `=`, потому что `:` — часть пути
/// Windows; без режима — `ro`. Путь с `=` пишется с явным режимом (`/a=b=ro`).
pub fn parse_grant_flag(s: &str) -> Result<(PathBuf, GrantMode), String> {
    let (path, mode) = match s.rsplit_once('=') {
        Some((p, "ro")) => (p, GrantMode::Ro),
        Some((p, "rw")) => (p, GrantMode::Rw),
        Some((_, m)) => {
            return Err(format!(
                "--grant {s}: неизвестный режим `{m}`, ожидается ro или rw (<путь>[=ro|=rw])"
            ));
        }
        None => (s, GrantMode::Ro),
    };
    if path.trim().is_empty() {
        return Err(format!("--grant {s}: пустой путь (<путь>[=ro|=rw])"));
    }
    Ok((PathBuf::from(path), mode))
}

/// Текст блока `<grants>` (D78, без тегов): строки `path (ro|rw)`, пути через
/// [`escape_untrusted`]; без грантов — `none`.
pub fn grants_text(grants: &[Grant], root: &Path) -> String {
    if grants.is_empty() {
        return GRANTS_NONE.to_owned();
    }
    grants
        .iter()
        .map(|g| {
            format!(
                "{} ({})",
                escape_controls(&escape_untrusted(&paths::display(root, &g.path))),
                g.mode.as_str()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Управляющие символы пути — видимой записью `\u{..}`: перевод строки в имени не
/// дорисует ложную строку блока `<grants>` (m4 ревью).
fn escape_controls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// `grants_text` без грантов.
const GRANTS_NONE: &str = "none";

// ---- Решение ----

/// Контекст решения: снимок политики и состояние run (D92).
#[derive(Debug, Clone)]
pub struct PolicyCx<'a> {
    pub policy: &'a PolicySnapshot,
    pub mode: RunMode,
    /// Канонические корни run (D76).
    pub roots: &'a Roots,
    /// Проект доверен (D83).
    pub trusted: bool,
    /// Пользователь отказал проекту в доверии.
    pub trust_refused: bool,
    /// Происхождения недоверенного содержимого run (D82). На решение не влияют (решение
    /// заказчика 2026-11-11); поле остаётся частью контекста для R1-C2 (Rule of Two).
    pub taint: &'a BTreeSet<String>,
    pub grants: &'a [Grant],
}

/// Решение о вызове.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Нужно одобрение; причины — константы `approval_reason` в их порядке.
    Ask {
        reasons: Vec<&'static str>,
    },
    /// Нужно доверие к проекту (прерывание `Trust`, D83).
    Trust,
    /// Отказ; строка — причина для `denied: <причина>`.
    Deny(&'static str),
}

/// Решение о вызове (D80). `paths` — разрешение [`subject_paths`] в том же порядке;
/// несоответствие длины — граница неизвестна, `Ask` с `outside_project`.
pub fn decide(
    cx: &PolicyCx<'_>,
    spec: &ToolSpec,
    s: &Subjects,
    paths: &[ResolvedPath],
) -> Decision {
    let call = call_of(cx, spec, s, paths);
    let rules: Vec<Compiled<'_>> = cx
        .policy
        .rules
        .iter()
        .map(|(src, r)| Compiled::new(*src, r))
        .collect();

    // 1. Встроенные запреты ([`builtin_deny`]). В снимок и хэш не входят.
    if let Some(reason) = builtin_of(&call) {
        return Decision::Deny(reason);
    }
    // 2. Правила deny.
    if rules
        .iter()
        .any(|r| r.rule.action == RuleAction::Deny && r.fires(&call))
    {
        return Decision::Deny(deny_reason::POLICY_RULE);
    }
    // 3. Запрет режима. `bypass` без разрешения глобальной конфигурации (снимок не
    // прошёл `check_mode`) послаблений не даёт и решается как `ask`.
    let bypass = cx.mode == RunMode::Bypass && cx.policy.allow_bypass;
    let mode = if (cx.mode == RunMode::Bypass && !bypass)
        || (cx.mode == RunMode::Unattended && !cx.trusted)
    {
        RunMode::Ask
    } else {
        cx.mode
    };
    let by_mode = gate(mode, spec);
    if let Gate::Deny(reason) = by_mode {
        return Decision::Deny(reason);
    }
    // 4. Команды недоверенного проекта (D83).
    if spec.kind == ToolKind::Exec && !cx.trusted {
        return if cx.trust_refused {
            Decision::Deny(deny_reason::UNTRUSTED_PROJECT)
        } else {
            Decision::Trust
        };
    }
    // 5. Причины Ask.
    let allowed = rules.iter().any(|r| r.allows(&call));
    // `Approval::Always` — поправка инструмента: её не снимают ни `bypass`, ни `allow`
    // (I3 ревью, контракт `gate`).
    let always = spec.approval == Approval::Always;
    let want_mode = by_mode == Gate::Ask && (always || (!allowed && !bypass));
    // Правило `ask` сработало, или правило `deny`/`ask` по домену у вызова с неизвестным
    // хостом (D104, D105). Без правил по домену неизвестный хост вопроса не даёт.
    let want_rule = rules.iter().any(|r| {
        (r.rule.action == RuleAction::Ask && r.fires(&call)) || r.fires_unknown_host(&call)
    });
    // Only an explicit task permission covers ordinary, resolved local paths.
    // Unknown paths, shell expansions and agent state still need review.
    let task_access = mode == RunMode::Unattended
        && matches!(spec.kind, ToolKind::Read | ToolKind::Edit | ToolKind::Exec);
    let want_outside = call.unresolved
        || call.paths.iter().any(|p| {
            p.outside
                && (p.pinned
                    || !(task_access
                        || covers(cx.grants, &p.path, p.cover)
                        || rules.iter().any(|r| r.allows_path(&call, p))))
        });
    let want_irreversible = !s.irreversible.is_empty()
        || s.segments.iter().any(|seg| seg.unparsed)
        || spec.risk >= RiskClass::Irreversible;
    let reasons: Vec<&'static str> = [
        (want_mode, approval_reason::MODE),
        (want_rule, approval_reason::RULE),
        (want_outside, approval_reason::OUTSIDE_PROJECT),
        (want_irreversible, approval_reason::IRREVERSIBLE),
    ]
    .into_iter()
    .filter_map(|(on, r)| on.then_some(r))
    .collect();
    if reasons.is_empty() {
        Decision::Allow
    } else {
        Decision::Ask { reasons }
    }
}

/// Встроенные запреты — шаг 1 [`decide`]: защищённый путь (D79), защищённое место памяти у
/// пути или слова команды (D157) — `protected path`; клиент памяти `zam` в любом сегменте
/// (D158) — `memory client`. Их не снимают ни правила, ни режим, ни гранты, ни доверие, ни
/// записанное одобрение (D92): пакет вызовов проверяет их и у одобренного вызова, который
/// ещё не исполнялся (Minor 3 ревью задачи 1 R1-M). `None` — встроенного запрета нет.
pub(crate) fn builtin_deny(
    cx: &PolicyCx<'_>,
    spec: &ToolSpec,
    s: &Subjects,
    paths: &[ResolvedPath],
) -> Option<&'static str> {
    builtin_of(&call_of(cx, spec, s, paths))
}

fn builtin_of(call: &Call<'_>) -> Option<&'static str> {
    if call.paths.iter().chain(&call.words).any(|p| p.protected) {
        return Some(deny_reason::PROTECTED_PATH);
    }
    if call.segments.iter().any(memory_client_segment) {
        return Some(deny_reason::MEMORY_CLIENT);
    }
    None
}

// ---- Тексты для модели ----

/// Образцы текстов политики, уходящих модели (PRM-010, D94): отказы и блок `<grants>`.
pub(crate) fn text_samples() -> Vec<(&'static str, String)> {
    let sample = [
        Grant {
            path: PathBuf::from("/data"),
            mode: GrantMode::Ro,
            source: GrantSource::Cli,
            reason: String::new(),
        },
        Grant {
            path: PathBuf::from("/srv"),
            mode: GrantMode::Rw,
            source: GrantSource::Request,
            reason: String::new(),
        },
    ];
    let root = Path::new("/project");
    let denied = crate::tools::denied_text;
    vec![
        (
            "runtime/policy.denied_memory_client",
            denied(deny_reason::MEMORY_CLIENT),
        ),
        (
            "runtime/policy.denied_policy_rule",
            denied(deny_reason::POLICY_RULE),
        ),
        (
            "runtime/policy.denied_protected_path",
            denied(deny_reason::PROTECTED_PATH),
        ),
        (
            "runtime/policy.denied_untrusted_project",
            denied(deny_reason::UNTRUSTED_PROJECT),
        ),
        ("runtime/policy.grants", grants_text(&sample, root)),
        ("runtime/policy.grants_none", grants_text(&[], root)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotdot_patterns_never_match() {
        // Снимок из журнала с `..` в шаблоне (мимо `build`): allow не срабатывает,
        // deny — срабатывает.
        let allow = Rule {
            action: RuleAction::Allow,
            tool: None,
            path: Some("/data/../**".into()),
            command: None,
            domain: None,
        };
        let c = Compiled::new(RuleSource::Global, &allow);
        assert!(c.broken());
    }

    /// D105: нормализация шаблона `domain` — таблица и неподвижная точка (снимок из
    /// журнала компилируется тем же шаблоном, иначе правило считалось бы сломанным).
    #[test]
    fn domain_pattern_table() {
        for (pat, want) in [
            ("Evil.Test.", "evil.test"),
            ("пример.рф", "xn--e1afmkfd.xn--p1ai"),
            ("*.Пример.РФ.", "*.xn--e1afmkfd.xn--p1ai"),
            ("*.evil\u{3002}test", "*.evil.test"),
            ("１２３.test", "123.test"),
            ("*.１２３.test", "*.123.test"),
            ("127.1", "127.0.0.1"),
            ("[::1]", "::1"),
            ("::FFFF:127.0.0.1", "::ffff:7f00:1"),
            ("*", "*"),
            ("*.*", "*.*"),
            ("api-?.example.com", "api-?.example.com"),
            ("*.EVIL.test", "*.evil.test"),
            ("1*.test", "1*.test"),
            ("10.0.0.1", "10.0.0.1"),
            // Ruling прохода fix-4: `_` в метке допустим (`_dmarc`, имена служб).
            ("a_b.test", "a_b.test"),
            ("*.A_B.test", "*.a_b.test"),
            ("_dmarc.example.com", "_dmarc.example.com"),
            ("svc_?.test", "svc_?.test"),
            // m3 ревью fix-4: последняя метка с glob — не число, имя `a.1abc` возможно.
            ("a.1*", "a.1*"),
            ("x*.0x?", "x*.0x?"),
        ] {
            let got = domain_pattern(pat).unwrap_or_else(|e| panic!("{pat}: {e}"));
            assert_eq!(got, want, "{pat}");
            assert_eq!(
                domain_pattern(&got).as_deref(),
                Ok(want),
                "неподвижная точка {pat}"
            );
        }
        for bad in [
            ".",
            "a..b",
            "evil.test..",
            "*.a..b",
            "при*мер.рф",
            "a b.test",
            // I1 ревью задачи 4: метка — только `[a-z0-9_-]` и `*`, `?`. Путь, порт, схема,
            // пробел, скобки (класс glob и IPv6 с glob), фигурные скобки, `%`, `@`.
            "evil.test/*",
            "*.evil.test:443",
            "https://*.evil.test",
            "*.evil.test ",
            "[fe80::*]",
            "fe80::*",
            "[ab].test",
            "{a,b}.test",
            "*.{a,b}.test",
            "*.te%73t",
            "me@*.evil.test",
            "!*.evil.test",
            // IP-литерал — только без glob.
            "192.168.*.*",
            "10.*",
            "*.1",
            "a*.1",
            "*.0x1",
        ] {
            assert!(domain_pattern(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn argv0_pattern_normalized() {
        assert_eq!(argv0_pattern("RM.EXE"), "rm");
        assert_eq!(argv0_pattern("git push*"), "git push*");
    }
}
