//! Команда `resources`: ресурсы узла, очередь к моделям и эндпоинты (UI-046, D32).
//!
//! Данные — `ResourcesView` запущенного `Gateway` с монитором ресурсов. Первые замеры
//! монитора идут в фоне (CPU — через 1 с, GPU — до 5 с на `nvidia-smi`, тома и
//! категории — сразу), поэтому разовый вывод ждёт их не дольше [`FIRST_SAMPLE_WAIT`];
//! не дождавшаяся часть видна по пустой отметке времени (`*_sampled_at: null`).
//! `--watch` печатает вид каждые [`WATCH_EVERY`] до прерывания (Ctrl+C).

use crate::interactive::{copy, message};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use za_llm::ResourcesView;
use za_res::{GpuStatus, ResourceSnapshot};

use crate::config::load_config;
use crate::models::{CommandError, render_endpoints, start_gateway};

/// Предел ожидания первых замеров всех частей снимка.
pub const FIRST_SAMPLE_WAIT: Duration = Duration::from_secs(10);
/// Не раньше этого срока: первый замер CPU монитор делает через период (1 с).
const FIRST_CPU: Duration = Duration::from_millis(1100);
/// Период вывода `--watch`.
pub const WATCH_EVERY: Duration = Duration::from_secs(2);

/// Все части снимка замерены хотя бы раз.
fn complete(s: &ResourceSnapshot) -> bool {
    s.gpu_sampled_at.is_some()
        && s.volumes_sampled_at.is_some()
        && s.categories_sampled_at.is_some()
}

/// `bfg resources [--json] [--watch]`.
pub async fn cmd_resources(home: &Path, json: bool, watch: bool) -> Result<ExitCode, CommandError> {
    show(home, load_config(home)?, json, watch).await
}

pub(crate) async fn show(
    home: &Path,
    cfg: crate::config::AgentConfig,
    json: bool,
    watch: bool,
) -> Result<ExitCode, CommandError> {
    // Ресурсам ключи не нужны (D143).
    let token = crate::config::memory_token_from_env();
    let secrets = std::sync::Arc::new(crate::secret::StoreSecrets::unrevealed(
        &cfg,
        token.as_ref(),
    ));
    let s = start_gateway(home, &cfg, true, secrets).await?;
    let started = tokio::time::Instant::now();
    tokio::time::sleep(FIRST_CPU).await;
    while started.elapsed() < FIRST_SAMPLE_WAIT
        && !s.gateway.view().resources.as_ref().is_some_and(complete)
    {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    loop {
        let view = s.gateway.view();
        if json {
            let text = if watch {
                serde_json::to_string(&view)?
            } else {
                serde_json::to_string_pretty(&view)?
            };
            println!("{text}");
        } else {
            let report = render(&view);
            if !crate::ui::dialog::output("note", format_args!("{report}")) {
                print!("{report}");
            }
        }
        if !watch {
            return Ok(ExitCode::SUCCESS);
        }
        if !json {
            println!();
        }
        tokio::time::sleep(WATCH_EVERY).await;
    }
}

const MIB: u64 = 1 << 20;
const GIB: f64 = (1u64 << 30) as f64;

fn gib(bytes: u64) -> String {
    message!("{:.1} GiB", "{:.1} ГиБ", bytes as f64 / GIB)
}

fn size(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        gib(bytes)
    } else {
        message!("{:.1} MiB", "{:.1} МиБ", bytes as f64 / MIB as f64)
    }
}

fn snake<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|x| x.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn opt<T: std::fmt::Display>(v: Option<T>, unit: &str) -> String {
    v.map_or_else(|| copy("n/a", "н/д").to_owned(), |x| format!("{x}{unit}"))
}

/// Строки GPU: по карте или причина недоступности.
pub fn render_gpu(g: &GpuStatus) -> Vec<String> {
    match g {
        GpuStatus::Available(cards) => cards
            .iter()
            .map(|c| {
                message!(
                    "{} {}: {} MiB total, {} used, {} free, load {}, {}",
                    "{} {}: всего {} МиБ, занято {}, свободно {}, загрузка {}, {}",
                    c.index,
                    c.name,
                    c.mem_total_mib,
                    opt(c.mem_used_mib, copy(" MiB", " МиБ")),
                    opt(c.mem_free_mib, copy(" MiB", " МиБ")),
                    opt(c.util_percent, " %"),
                    opt(c.temp_c, " °C"),
                )
            })
            .collect(),
        GpuStatus::Unavailable { reason } => {
            vec![message!("unavailable: {reason}", "недоступен: {reason}")]
        }
    }
}

/// Вид для человека.
pub fn render(v: &ResourcesView) -> String {
    let mut out = String::new();
    match &v.resources {
        Some(s) => {
            out.push_str(&message!(
                "Host resources (sampled at {})\n",
                "Ресурсы узла (замер {})\n",
                s.sampled_at
            ));
            out.push_str(&message!(
                "  CPU  {:.1} % across {} cores, busy for {} ms\n",
                "  CPU  {:.1} % из {} ядер, занят подряд {} мс\n",
                s.cpu.usage_percent,
                s.cpu.cores,
                s.cpu.busy_ms
            ));
            out.push_str(&message!(
                "  RAM  {} free of {}\n",
                "  RAM  свободно {} из {}\n",
                gib(s.ram.available),
                gib(s.ram.total)
            ));
            for line in render_gpu(&s.gpu) {
                out.push_str(&format!("  GPU  {line}\n"));
            }
            if s.volumes_sampled_at.is_none() {
                out.push_str(copy(
                    "  Volumes: measurement in progress\n",
                    "  Тома: замер не завершён\n",
                ));
            }
            for vol in &s.volumes {
                let roles: Vec<String> = vol.roles.iter().map(snake).collect();
                out.push_str(&message!(
                    "  Volume  {} ({}, {}): {} free of {}{}\n",
                    "  Том  {} ({}, {}): свободно {} из {}{}\n",
                    vol.mount.display(),
                    vol.name,
                    snake(&vol.kind),
                    gib(vol.available),
                    gib(vol.total),
                    if roles.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", roles.join(", "))
                    }
                ));
            }
            if s.categories_sampled_at.is_none() {
                out.push_str(copy(
                    "  Data categories: scan in progress\n",
                    "  Категории данных: обход не завершён\n",
                ));
            }
            for c in &s.categories {
                out.push_str(&message!(
                    "  Data {:<16} {}{} {}\n",
                    "  Данные {:<16} {}{} {}\n",
                    snake(&c.category),
                    c.bytes.map_or_else(|| copy("none", "нет").to_owned(), size),
                    if c.truncated {
                        copy(" (lower bound)", " (не меньше)")
                    } else {
                        ""
                    },
                    c.path.display()
                ));
            }
        }
        None => out.push_str(copy(
            "Host resources: monitor not running\n",
            "Ресурсы узла: монитор не запущен\n",
        )),
    }
    out.push_str(copy("Model queue\n", "Очередь к моделям\n"));
    if v.queue.groups.is_empty() {
        out.push_str(copy("  no groups\n", "  групп нет\n"));
    }
    for g in &v.queue.groups {
        out.push_str(&message!(
            "  {} ({}): {} of {} in use, {} waiting{}, spent today {:.4} USD\n",
            "  {} ({}): занято {} из {}, ждут {}{}, потрачено сегодня {:.4} USD\n",
            g.id,
            snake(&g.kind),
            g.active,
            g.max_parallel,
            g.waiting.len(),
            g.cooldown_ms.map_or_else(String::new, |ms| message!(
                ", cooldown {ms} ms",
                ", пауза {ms} мс"
            )),
            g.spent_today_usd
        ));
        for w in &g.waiting {
            out.push_str(&message!(
                "    #{} run {} {} waiting for {} ms: {:?}\n",
                "    #{} run {} {} ждёт {} мс: {:?}\n",
                w.position,
                w.run_id,
                snake(&w.priority),
                w.waited_ms,
                w.state
            ));
        }
    }
    out.push_str(copy("Models\n", "Модели\n"));
    for line in render_endpoints(&v.endpoints, &v.warnings, None).lines() {
        out.push_str(&format!("  {line}\n"));
    }
    out
}
