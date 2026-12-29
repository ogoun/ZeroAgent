//! Библиотечная часть бинарника bfg: каталог данных, открытие журнала, конфигурация
//! (`config.toml`), команды моделей (`models`, `ask`), ресурсов (`resources`), `doctor` и
//! цикла агента (`run`, `answer`, R1-B1), инспектора запроса и метрик run (`inspect`, `stats`,
//! R1-B2), журнала аудита и выгрузки журнала (`audit`, `journal export`), набора доверенных
//! файлов проекта и доверия к нему (`trust`), чекпоинтов рабочей копии (`checkpoints`),
//! секретов (`secret list`, R1-C1), извлекатель в отдельном процессе (`extract`), каталог
//! скиллов и `skills list` (`skills`), веб — шлюз, инструменты и проверка поиска (`web`,
//! R1-C2), память ZeroAIMemory — привязка проекта и ключи из Vault (`memory`, R1-M).

pub mod ui;

// Диалог работает в одном task-local контексте. В остальных командах вывод остаётся
// на stderr. Решения и вопросы передаются отдельно от произвольного текста.
macro_rules! eprintln {
    ($($arg:tt)*) => {{
        $crate::ui::dialog::note(format_args!($($arg)*));
    }};
}

pub mod acp;
mod advisor;
pub mod audit;
pub mod checkpoints;
pub mod config;
pub mod connectors;
mod dialogue;
pub mod doctor;
pub mod extract;
pub mod home;
pub mod inspect;
pub mod interactive;
pub mod journal;
pub mod memory;
pub mod migrations;
pub mod models;
pub mod operator;
mod phases;
pub mod relay;
pub mod resources;
mod rpc;
pub mod run;
pub mod schedule;
pub mod secret;
pub mod skills;
mod split;
pub mod subscription;
mod terminal;
pub mod trust;
pub mod web;

/// Уникальный каталог unit-тестов — общий помощник workspace.
#[cfg(test)]
#[path = "../../../test-support/unique_dir.rs"]
mod test_unique_dir;
