//! Локальные периодические задания. Независимый журнал привязан к пути проекта.
//! Разрешение действует только для проверенного набора инструкций и подключения.
use crate::interactive::{copy, message, notice};
pub(crate) mod assistant;
mod calendar;
mod monitor;
pub(crate) use calendar::{dates, nearest, overview};
mod change;
pub(crate) mod daemon;
mod jobs;
mod report;
mod timing;

use crate::config::AgentConfig;
use crate::interactive::{config, confirm, form_line};
use crate::run::{self, RunError};
use clap::{Args, Subcommand, ValueEnum};
use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;
use std::time::Duration;
use za_protocol::RunMode;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Db(#[from] rusqlite::Error),
    #[error(transparent)]
    Run(#[from] RunError),
    #[error(transparent)]
    Time(#[from] jiff::Error),
    #[error(
        "{}",
        copy("Invalid saved job format", "неверный формат сохранённого задания")
    )]
    Data(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
pub enum Catchup {
    Latest,
    All,
    Skip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum Rule {
    At(i64),
    Every(i64),
    Monitor(i64),
    Cron(String),
    Change(change::Change),
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("trigger").required(true).args(["at","every","cron","on_change"])))]
pub struct Add {
    /// Один запуск, ISO 8601 с Z или смещением.
    #[arg(long)]
    at: Option<String>,
    /// Интервал в секундах, минимум 60.
    #[arg(long)]
    every: Option<i64>,
    /// Минута, час, число, месяц, день недели (0 и 7 — воскресенье).
    #[arg(long)]
    cron: Option<String>,
    /// При изменении содержимого файла проекта. Нужен --until.
    #[arg(long, requires = "until", conflicts_with = "web", value_name = "PATH")]
    on_change: Option<String>,
    /// Конец наблюдения (ISO 8601, Z или смещение).
    #[arg(long, requires = "on_change")]
    until: Option<String>,
    /// Минимальный интервал между срабатываниями, по умолчанию 60 секунд.
    #[arg(long, requires = "on_change")]
    cooldown: Option<i64>,
    /// Сколько раз сработает условие за весь срок. По умолчанию один.
    #[arg(long, requires = "on_change")]
    max_fires: Option<u32>,
    /// Часовой пояс IANA.
    #[arg(long, default_value = "UTC")]
    timezone: String,
    #[arg(long, value_enum, default_value = "latest")]
    catchup: Catchup,
    /// Разрешить поиск и чтение страниц через веб-шлюз.
    #[arg(long)]
    web: bool,
    #[arg(long)]
    model: Option<String>,
    /// Максимум запусков за скользящие 24 часа.
    #[arg(long, default_value_t = 24)]
    max_runs: u32,
    /// Общий бюджет входных и выходных токенов за скользящие 24 часа.
    /// По умолчанию равен max-runs × max-tokens.
    #[arg(long)]
    daily_tokens: Option<u64>,
    #[arg(long, default_value_t = 12)]
    max_steps: u32,
    #[arg(long, default_value_t = 32768)]
    max_tokens: u64,
    /// Показать ближайшие даты без создания задания и вызова модели.
    #[arg(long)]
    dry_run: bool,
    /// Цель для модели.
    task: String,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Создать после подтверждения.
    Add(Box<Add>),
    /// Показать задания этой папки.
    List,
    /// Посмотреть ближайшие сроки активных заданий без запуска.
    Calendar,
    /// Последние запуски, пропуски и причины остановки.
    History,
    /// Последний успешный отчёт по заданию из журнала проекта.
    Report { id: i64 },
    /// Новые строки по сравнению с предыдущим успешным отчётом.
    Changes { id: i64 },
    /// Приостановить будущие запуски.
    Pause { id: i64 },
    /// Возобновить с подтверждением. Время паузы пропускается.
    Resume { id: i64 },
    /// Снять с расписания с сохранением истории.
    Remove { id: i64 },
    /// Проверить один наступивший срок с подтверждением и действующими лимитами.
    Due { id: i64 },
    /// Один обход, не больше одного запуска на задание.
    Tick,
    /// Обход каждые 15 секунд до Ctrl+C.
    Watch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Mandate {
    // Уровень доступа сеанса сети никогда не берётся из файла расписания.
    #[serde(skip)]
    pub(crate) peer: Option<crate::relay::TaskMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_id: Option<String>,
    pub(crate) trust: String,
    settings: String,
    model: String,
    web: bool,
    max_steps: u32,
    max_tokens: u64,
    max_runs: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    daily_tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Job {
    rule: Rule,
    timezone: String,
    catchup: Catchup,
    mandate: Mandate,
    task: String,
}

async fn trusted(home: &Path, project: &Path) -> Result<String, RunError> {
    let message = copy(
        "Confirm trust using /trust first",
        "сначала подтвердите доверие через /trust",
    );
    if !run::journal_dir(home, project)?
        .join(run::JOURNAL_FILE)
        .is_file()
    {
        return Err(RunError::Dialogue(message));
    }
    let store = run::open_existing(home, project).await?;
    let check = crate::trust::trust_check(&store, project).await?;
    if !check.trusted {
        return Err(RunError::Dialogue(message));
    }
    Ok(check.set.hash())
}

fn fingerprint(home: &Path, cfg: &AgentConfig) -> Result<String, RunError> {
    let mut hash = blake3::Hasher::new();
    match std::fs::read(home.join(crate::config::CONFIG_FILE)) {
        Ok(data) => {
            hash.update(&data);
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    if cfg.llama_url_fallback {
        hash.update(&[0]);
        hash.update(
            std::env::var(crate::doctor::LLAMA_URL_ENV)
                .unwrap_or_default()
                .as_bytes(),
        );
    }
    if config(home)? != *cfg {
        return Err(RunError::Dialogue(copy(
            "Settings changed during loading",
            "настройки изменились при загрузке",
        )));
    }
    Ok(hash.finalize().to_hex().to_string())
}

pub(crate) fn peer_endpoint<'a>(
    cfg: &'a AgentConfig,
    model: &str,
) -> Result<&'a za_llm::config::EndpointConfig, RunError> {
    let ep = cfg
        .models
        .as_ref()
        .and_then(|m| m.endpoints.iter().find(|e| e.id.0 == model))
        .ok_or(RunError::Dialogue(copy(
            "No model configured for the node",
            "нет модели для узла",
        )))?;
    let local = ep
        .base_url
        .as_deref()
        .and_then(|s| url::Url::parse(s).ok())
        .is_some_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && match url.host() {
                    Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                    _ => false,
                }
        });
    if !local
        || ep.key_ref.is_some()
        || ep.zam_proxy.is_some()
        || !matches!(
            ep.backend,
            za_llm::BackendKind::LlamaCpp
                | za_llm::BackendKind::OpenAiCompatible
                | za_llm::BackendKind::Vllm
        )
    {
        return Err(RunError::Dialogue(copy(
            "A local model without a key is required",
            "нужна локальная модель без ключа",
        )));
    }
    Ok(ep)
}

impl Mandate {
    pub(crate) fn for_peer(
        home: &Path,
        project: &Path,
        model: &str,
        trust: String,
        mode: crate::relay::TaskMode,
        tokens: u64,
    ) -> Result<Self, RunError> {
        let cfg = config(home)?;
        let settings = fingerprint(home, &cfg)?;
        peer_endpoint(&cfg, model)?;
        Ok(Self {
            peer: Some(mode),
            project_id: Some(crate::home::project_id(project)?),
            trust,
            settings,
            model: model.into(),
            web: false,
            max_steps: 6,
            max_tokens: tokens,
            max_runs: 1,
            daily_tokens: None,
        })
    }

    fn daily_limit(&self) -> u64 {
        self.daily_tokens
            .unwrap_or_else(|| self.max_tokens.saturating_mul(u64::from(self.max_runs)))
    }

    pub(crate) async fn apply(
        &self,
        home: &Path,
        project: &Path,
        cfg: &mut AgentConfig,
    ) -> Result<(), RunError> {
        let current = crate::home::project_id(project).map_err(|_| {
            RunError::Dialogue(copy(
                "Could not verify the job directory",
                "не удалось проверить папку задания",
            ))
        })?;
        if self.project_id.as_ref() != Some(&current) {
            return Err(RunError::Dialogue(copy(
                "This directory is not approved for scheduling",
                "расписание не утверждено для этой папки",
            )));
        }
        if self.settings != fingerprint(home, cfg)? || self.trust != trusted(home, project).await? {
            return Err(RunError::Dialogue(copy(
                "Settings or instructions changed. Confirm them when creating a new job.",
                "изменилась конфигурация или инструкции. Подтвердите заново при создании задания",
            )));
        }
        cfg.policy.grants.clear();
        cfg.mcp.clear();
        cfg.web.enabled &= self.web;
        cfg.memory = None;
        cfg.skills.enabled = false;
        if self.peer.is_some() {
            let models = cfg.models.as_mut().ok_or(RunError::Dialogue(copy(
                "No model configured for the node",
                "нет модели узла",
            )))?;
            models.endpoints.retain(|e| e.id.0 == self.model);
            models.roles.clear();
            models.default = models.endpoints.first().map(|e| e.id.clone());
        }
        Ok(())
    }
}

impl Job {
    fn show(&self) -> String {
        let when = match &self.rule {
            Rule::Monitor(n) => {
                return message!(
                    "HTTP GET {} every {n} s until 2xx",
                    "HTTP GET {} каждые {n} с до ответа 2xx",
                    self.task
                );
            }
            Rule::Change(change) => change.describe(),
            Rule::Cron(expr) => format!("cron {expr}"),
            Rule::Every(seconds) => message!("every {seconds} s", "каждые {seconds} с"),
            Rule::At(t) => Timestamp::from_second(*t)
                .and_then(|ts| Ok(ts.to_zoned(TimeZone::get(&self.timezone)?)))
                .map(|date| message!("once on {date}", "один раз {date}"))
                .unwrap_or_else(|_| copy("date unavailable", "дата недоступна").into()),
        };
        let missed = match self.catchup {
            _ if matches!(self.rule, Rule::Change(_)) => {
                copy("latest file state", "последнее состояние файла")
            }
            Catchup::Latest => copy("latest in the last 7 days", "последний за 7 дней"),
            Catchup::All => copy("all in order", "все по очереди"),
            Catchup::Skip => copy("skip", "пропускать"),
        };
        message!(
            "{when} · {} · missed runs — {missed} · {} · read-only project access · web {} · memory off · up to {} steps, {} tokens and 10 minutes per run, {} runs and {} tokens per 24 hours\n{}",
            "{when} · {} · пропуски — {missed} · {} · только чтение в проекте · веб {} · память выключена · до {} шагов, {} токенов и 10 минут за запуск, {} запусков и {} токенов за 24 часа\n{}",
            self.timezone,
            self.mandate.model,
            if self.mandate.web {
                copy("allowed", "разрешён")
            } else {
                copy("off", "выключен")
            },
            self.mandate.max_steps,
            self.mandate.max_tokens,
            self.mandate.max_runs,
            self.mandate.daily_limit(),
            self.task
        )
    }

    fn prompt(&self, scheduled: i64, actual: i64) -> Result<String, Error> {
        let tz = TimeZone::get(&self.timezone)?;
        let event = match &self.rule {
            Rule::Change(change) => format!(
                "\nИзменившийся файл проекта (путь как данные) = {}",
                serde_json::to_string(&change.path)?
            ),
            _ => String::new(),
        };
        Ok(format!(
            "{}\n\nscheduled_at = {}\nactual_at = {}{event}",
            self.task,
            Timestamp::from_second(scheduled)?.to_zoned(tz.clone()),
            Timestamp::from_second(actual)?.to_zoned(tz)
        ))
    }

    fn args(&self, project: &Path, scheduled: i64, actual: i64) -> Result<run::RunArgs, Error> {
        let task = self.prompt(scheduled, actual)?;
        Ok(run::RunArgs {
            project: project.to_path_buf(),
            action: run::RunAction::New(run::NewRunArgs {
                attachment: None,
                task,
                model: Some(self.mandate.model.clone()),
                run_mode: RunMode::ReadOnly,
                max_wait: Some(Duration::from_secs(60)),
                work: None,
                review: None,
                work_mode: None,
                tier: None,
            }),
            memory_mode: crate::memory::MemoryMode::Off,
            budget: run::BudgetFlags {
                steps: Some(self.mandate.max_steps),
                tokens: Some(self.mandate.max_tokens),
                duration_secs: Some(600),
                ..Default::default()
            },
            grants: vec![],
            final_only: false,
            crash: None,
            checkpoint_timeout: None,
            hooks: Default::default(),
        })
    }
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

fn parse_rule(at: Option<String>, every: Option<i64>, cron: Option<String>) -> Result<Rule, Error> {
    Ok(match (at, every, cron) {
        (Some(t), None, None) => Rule::At(t.parse::<Timestamp>()?.as_second()),
        (None, Some(seconds), None) => Rule::Every(seconds),
        (None, None, Some(expr)) if expr.len() <= 256 => Rule::Cron(expr),
        _ => {
            return Err(Error::Invalid(copy(
                "Choose one schedule",
                "выберите одно расписание",
            )));
        }
    })
}

pub(crate) async fn add(home: &Path, project: &Path, options: Add) -> Result<(), Error> {
    add_checked(home, project, options, None).await
}

async fn add_checked(
    home: &Path,
    project: &Path,
    options: Add,
    helper: Option<&crate::split::Choice>,
) -> Result<(), Error> {
    let rule = options.rule()?;
    let tz = TimeZone::get(&options.timezone)?;
    let first = rule.next(now(), &tz)?.ok_or(Error::Invalid(copy(
        "The scheduled time has passed",
        "время запуска уже прошло",
    )))?;
    if options.max_runs == 0
        || options.daily_tokens == Some(0)
        || options.max_steps == 0
        || options.max_tokens == 0
        || options.task.trim().is_empty()
        || options.task.len() > 16384
        || options.task.chars().any(char::is_control)
    {
        return Err(Error::Invalid(copy(
            "Enter positive limits and a single-line task up to 16 KiB",
            "нужны положительные лимиты и цель одной строкой до 16 КиБ",
        )));
    }
    if options.dry_run {
        if let Rule::Change(change) = &rule {
            notice!(
                "{}.\nValidated settings. No file was read and no job was saved.",
                "{}.\nПроверены параметры. Файл не читался, задание не сохранено.",
                change.describe()
            );
            return Ok(());
        }
        return calendar::preview(&rule, &tz, first);
    }
    let cfg = config(home).map_err(RunError::from)?;
    let settings = fingerprint(home, &cfg)?;
    // The form can stay open while another session edits profiles or trust.
    // Never bind a previously selected ID to a different local destination.
    if let Some(selected) = helper
        && (options.model.as_ref() != Some(&selected.id.0)
            || crate::split::load(home, project, &cfg).await?.as_ref() != Some(selected))
    {
        return Err(Error::Invalid(copy(
            "The local helper changed. Select it again before scheduling.",
            "Локальный помощник изменился. Выберите его заново перед созданием расписания.",
        )));
    }
    let models = cfg.models.as_ref().ok_or(Error::Invalid(copy(
        "Connect a local model",
        "подключите локальную модель",
    )))?;
    let ep = models
        .endpoints
        .iter()
        .find(|e| {
            Some(&e.id.0)
                == options.model.as_ref().or_else(|| {
                    models
                        .roles
                        .get("top")
                        .or(models.default.as_ref())
                        .map(|id| &id.0)
                })
        })
        .ok_or(Error::Invalid(copy(
            "Model unavailable",
            "модель не найдена",
        )))?;
    if ep.pool() != za_llm::PoolKind::Local || ep.key_ref.is_some() || ep.zam_proxy.is_some() {
        return Err(Error::Invalid(copy(
            "Scheduling requires a local model without a key",
            "расписание поддерживает локальные модели без ключа",
        )));
    }
    if options.web && !cfg.web.enabled {
        return Err(Error::Invalid(copy(
            "Web access is disabled in settings",
            "веб отключён в настройках",
        )));
    }
    let mask = za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
    if mask.mask(&options.task).as_ref() != options.task {
        return Err(Error::Invalid(copy(
            "Detected a secret. The job was not saved.",
            "обнаружен секрет, задание не сохранено",
        )));
    }
    let mandate = Mandate {
        peer: None,
        project_id: Some(crate::home::project_id(project)?),
        trust: trusted(home, project).await?,
        settings,
        model: ep.id.0.clone(),
        web: options.web,
        max_steps: options.max_steps,
        max_tokens: options.max_tokens,
        max_runs: options.max_runs,
        daily_tokens: options.daily_tokens,
    };
    let mut job = Job {
        rule,
        timezone: options.timezone,
        catchup: options.catchup,
        mandate,
        task: options.task,
    };
    eprintln!("{}\n{}", project.display(), job.show());
    if matches!(job.rule, Rule::Change(_)) {
        notice!(
            "After approval I’ll record the file fingerprint. The job will first run when the file changes.",
            "После согласия запомню отпечаток файла. Первый запуск возможен только после изменения."
        );
    } else {
        notice!(
            "First run {}",
            "Первый запуск {}",
            Timestamp::from_second(first)?.to_zoned(tz)
        );
    }
    if confirm(copy(
        "Allow future runs with these permissions without further prompts?",
        "Разрешить запуски с этими правами без повторных вопросов?",
    ))? == Some(true)
    {
        job.mandate
            .apply(home, project, &mut config(home).map_err(RunError::from)?)
            .await?;
        if let Rule::Change(change) = &mut job.rule {
            if change.next(now()).is_none() {
                return Err(Error::Invalid(copy(
                    "The watch period has ended",
                    "срок наблюдения истёк",
                )));
            }
            change.reset(home, project)?;
        }
        let db = jobs::open(home, project)?;
        let id = jobs::insert(&db, &job, first)?;
        if crate::ui::dialog::scheduler().is_some_and(|s| s.contains(project)) {
            notice!(
                "Added job {id}. bfg daemon manages this directory.",
                "Задание {id} добавлено. Эту папку обслуживает bfg daemon."
            );
        } else {
            notice!(
                "Added job {id}. Keep bfg schedule watch running in this directory to run it.",
                "Задание {id} добавлено. Для выполнения оставьте bfg schedule watch запущенным в этой папке."
            );
        }
    }
    Ok(())
}

pub async fn command(home: &Path, action: Command) -> Result<(), Error> {
    let project = run::canonical_project(Path::new("."))?;
    in_project(home, &project, action).await
}

async fn in_project(home: &Path, project: &Path, action: Command) -> Result<(), Error> {
    if matches!(action, Command::Calendar) {
        return calendar::show(
            &jobs::checked_dir(home, project)?.join("schedule.db"),
            now(),
        );
    }
    if let Command::Add(addition) = action {
        return add(home, project, *addition).await;
    }
    let mut db = jobs::open(home, project)?;
    match action {
        Command::List => jobs::list(&db)?,
        Command::History => jobs::history(&db)?,
        Command::Due { id } => Box::pin(jobs::run_due(&mut db, home, project, id)).await?,
        Command::Report { id } | Command::Changes { id } => {
            let changes = matches!(action, Command::Changes { .. });
            let text = Box::pin(report::read(home, project, &db, id, changes)).await?;
            eprintln!("{text}");
        }
        Command::Pause { id } => jobs::set(&db, id, "paused")?,
        Command::Remove { id } => {
            if confirm(&message!(
                "Remove job {id} from the schedule?",
                "Снять задание {id} с расписания?"
            ))? == Some(true)
            {
                jobs::set(&db, id, "removed")?
            }
        }
        Command::Resume { id } => {
            let (mut job, prior) = jobs::paused(&db, id)?;
            let current = crate::home::project_id(project)?;
            if job
                .mandate
                .project_id
                .as_ref()
                .is_some_and(|id| id != &current)
            {
                return Err(Error::Invalid(copy(
                    "This job was approved for a different directory. Create a new job.",
                    "задание утверждено для другой папки. Создайте новое задание",
                )));
            }
            if job.mandate.project_id.is_none() {
                notice!(
                    "This older job has no associated directory. Confirm to link it to {}.",
                    "У старого задания нет привязки. Подтверждение закрепит его за папкой {}.",
                    project.display()
                );
                job.mandate.project_id = Some(current);
            }
            eprintln!("{}", job.show());
            if confirm(copy(
                "Resume automatic runs without further prompts?",
                "Возобновить запуски без повторных вопросов?",
            ))? == Some(true)
            {
                job.mandate
                    .apply(home, project, &mut config(home).map_err(RunError::from)?)
                    .await?;
                if let Rule::Change(change) = &mut job.rule {
                    if change.next(now()).is_none() {
                        return Err(Error::Invalid(copy(
                            "The time or run limit has been reached",
                            "срок или лимит срабатываний исчерпан",
                        )));
                    }
                    change.reset(home, project)?;
                }
                jobs::resume(&db, id, &job, &prior, now())?;
            }
        }
        Command::Tick | Command::Watch => loop {
            if Box::pin(jobs::tick(&mut db, home, project)).await? == jobs::Tick::Stopped
                || matches!(action, Command::Tick)
            {
                break;
            }
            tokio::select! {
                ()=run::ctrl_c()=>break,
                ()=tokio::time::sleep(Duration::from_secs(15))=>{}
            }
        },
        Command::Add(_) | Command::Calendar => unreachable!(),
    }
    Ok(())
}

type RuleFields = (Option<String>, Option<i64>, Option<String>);

fn rule_fields(value: String) -> Result<RuleFields, Error> {
    Ok(if let Some(t) = value.strip_prefix("at ") {
        (Some(t.to_owned()), None, None)
    } else if let Some(s) = value.strip_prefix("every ") {
        (
            None,
            Some(s.parse().map_err(|_| {
                Error::Invalid(copy("Enter the interval in seconds", "интервал в секундах"))
            })?),
            None,
        )
    } else {
        (None, None, Some(value))
    })
}

pub(crate) fn prompt_add(model: Option<String>, preview: bool) -> Result<Option<Add>, Error> {
    let Some(value) = form_line(copy(
        "Schedule (cron such as 0 9 * * 1-5, every 3600 or at with an ISO date) > ",
        "Расписание (cron, например 0 9 * * 1-5, every 3600 или at с датой ISO) > ",
    ))?
    else {
        return Ok(None);
    };
    if value.is_empty() {
        return Ok(None);
    }
    let Some(zone) = form_line(copy(
        "Time zone such as Europe/London [UTC] > ",
        "Часовой пояс, например Europe/Moscow [UTC] > ",
    ))?
    else {
        return Ok(None);
    };
    let timezone = if zone.is_empty() { "UTC".into() } else { zone };
    let (at, every, cron) = rule_fields(value)?;
    if preview {
        let rule = parse_rule(at, every, cron)?;
        let tz = TimeZone::get(&timezone)?;
        let first = rule.next(now(), &tz)?.ok_or(Error::Invalid(copy(
            "The scheduled time has passed",
            "время запуска уже прошло",
        )))?;
        calendar::preview(&rule, &tz, first)?;
        return Ok(None);
    }
    let Some(task) = form_line(copy(
        "Task without secrets, Enter to cancel > ",
        "Цель без секретов, Enter — отмена > ",
    ))?
    else {
        return Ok(None);
    };
    if task.is_empty() {
        return Ok(None);
    }
    let Some(web) = confirm(copy(
        "Allow web search and reading web pages?",
        "Разрешить поиск и чтение веб-страниц?",
    ))?
    else {
        return Ok(None);
    };
    Ok(Some(Add {
        on_change: None,
        until: None,
        cooldown: None,
        max_fires: None,
        task,
        web,
        timezone,
        model,
        at,
        every,
        cron,
        catchup: Catchup::Latest,
        max_runs: 24,
        daily_tokens: None,
        max_steps: 12,
        max_tokens: 32768,
        dry_run: false,
    }))
}

impl Add {
    /// Проверить черновик до создания каталога и до показа текста задания.
    pub(crate) fn summary(&self) -> Result<String, Error> {
        let rule = self.rule()?;
        let tz = TimeZone::get(&self.timezone)?;
        let first = rule.next(now(), &tz)?.ok_or(Error::Invalid(copy(
            "The scheduled time has passed",
            "время запуска уже прошло",
        )))?;
        let mask =
            za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
        if self.task.len() > 16384
            || self.task.chars().any(char::is_control)
            || mask.mask(&self.task).as_ref() != self.task
        {
            return Err(Error::Invalid(copy(
                "Enter a single-line task without secrets, up to 16 KiB",
                "нужна цель без секретов одной строкой до 16 КиБ",
            )));
        }
        let when = match &rule {
            Rule::Change(change) => {
                return Ok(message!(
                    "{} · {} · read only",
                    "{} · {} · только чтение",
                    self.task,
                    change.describe()
                ));
            }
            Rule::Cron(expr) => format!("cron {expr}"),
            Rule::Every(seconds) => message!("every {seconds} s", "каждые {seconds} с"),
            Rule::At(_) => copy("once", "один раз").to_owned(),
            Rule::Monitor(n) => message!(
                "Every {n} s until HTTP 2xx",
                "Каждые {n} с до ответа HTTP 2xx"
            ),
        };
        Ok(message!(
            "{} · {when} · {} · next run {} · read only · web {}",
            "{} · {when} · {} · ближайший запуск {} · только чтение · веб {}",
            self.task,
            self.timezone,
            Timestamp::from_second(first)?.to_zoned(tz),
            if self.web {
                copy("allowed", "разрешён")
            } else {
                copy("off", "выключен")
            }
        ))
    }
}

pub(crate) async fn interactive(
    home: &Path,
    project: &Path,
    args: &str,
    model: Option<String>,
    helper: Option<&crate::split::Choice>,
) -> Result<(), Error> {
    let model = if let Some(local) = helper
        && matches!(args, "add" | "monitor" | "preview")
    {
        notice!(
            "Schedule · local helper {}",
            "Расписание · локальный помощник {}",
            local.id
        );
        Some(local.id.0.clone())
    } else {
        model
    };
    let action = match args {
        "status" => {
            if let Some(service) = crate::ui::dialog::scheduler() {
                service.show(project);
            } else {
                notice!(
                    "No background scheduler for this session. Run bfg daemon in the project directory.",
                    "В этом сеансе нет фонового планировщика. Запустить в папке проекта — bfg daemon."
                );
            }
            return Ok(());
        }
        "" | "list" => Command::List,
        "calendar" => Command::Calendar,
        "history" => Command::History,
        "monitor" => {
            let Some(options) = report::monitor(model)? else {
                return Ok(());
            };
            Command::Add(Box::new(options))
        }
        "add" | "preview" => {
            let Some(options) = prompt_add(model, args == "preview")? else {
                return Ok(());
            };
            Command::Add(Box::new(options))
        }
        _ => {
            let (action, id) = args.split_once(' ').ok_or(Error::Invalid(
                copy("Expected preview, calendar, add, monitor, history, due ID, report ID, changes ID, pause ID, resume ID or remove ID", "ожидается preview, calendar, add, monitor, history, due ID, report ID, changes ID, pause ID, resume ID или remove ID"),
            ))?;
            let id = id
                .parse()
                .map_err(|_| Error::Invalid(copy("Enter a job number", "укажите номер задания")))?;
            match action {
                "report" => Command::Report { id },
                "due" => Command::Due { id },
                "changes" => Command::Changes { id },
                "pause" => Command::Pause { id },
                "resume" => Command::Resume { id },
                "remove" => Command::Remove { id },
                _ => {
                    return Err(Error::Invalid(copy(
                        "Unknown command",
                        "неизвестная команда",
                    )));
                }
            }
        }
    };
    if let Command::Add(addition) = action {
        return add_checked(home, project, *addition, helper).await;
    }
    in_project(home, project, action).await
}
