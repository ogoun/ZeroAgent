//! User-initiated backups. The model cannot choose files or a restore destination.
use super::copy;
use std::path::Path;
use uuid::Uuid;
use za_store::{StoreError, backup};

use super::{confirm, line};
use crate::{home::journal_dir, journal, run::JOURNAL_FILE, ui::dialog};

const PAGE: usize = 6;

fn label(name: &str) -> String {
    let Some((version, raw)) = name
        .strip_prefix("backup-v")
        .and_then(|n| n.split_once('-'))
    else {
        return name.to_owned();
    };
    let Some(time) = Uuid::parse_str(raw)
        .ok()
        .and_then(|id| id.get_timestamp())
        .and_then(|ts| i64::try_from(ts.to_unix().0).ok())
        .and_then(|sec| jiff::Timestamp::from_second(sec).ok())
    else {
        return name.to_owned();
    };
    format!(
        "{} UTC · v{version} · {}",
        time.strftime("%Y-%m-%d %H:%M:%S"),
        &raw[raw.len() - 8..]
    )
}

fn choose(labels: &[String]) -> Result<Option<usize>, StoreError> {
    if dialog::connected() {
        let data = serde_json::json!({"labels":labels,"numbered":true});
        dialog::output("choices", format_args!("{data}"));
    } else {
        for (i, label) in labels.iter().enumerate() {
            eprintln!("  {}  {label}", i + 1);
        }
    }
    let Some(value) = line(copy(
        "Create a backup or choose a snapshot to restore > ",
        "Создайте копию или выберите снимок для восстановления > ",
    ))?
    else {
        return Ok(None);
    };
    if value == "/exit" {
        return Ok(None);
    }
    Ok(Some(value.parse::<usize>().unwrap_or_default()))
}

pub(super) async fn manage(home: &Path, project: &Path) -> Result<bool, StoreError> {
    let dir = journal_dir(home, project)?;
    if !dir.is_dir() {
        notice!(
            "This project has no journal yet.",
            "Журнал проекта ещё не создан."
        );
        return Ok(true);
    }
    // A snapshot can outlive the source DB. Do not open it just to list backups.
    let mut names = {
        let dir = dir.clone();
        super::localized_blocking(move || backup::list(&dir))
            .await
            .map_err(|e| StoreError::Io(e.to_string()))??
    };
    // The ID is a time-ordered UUID. Don't sort by schema version.
    names.sort_by_key(|name| {
        std::cmp::Reverse(
            name.splitn(3, '-')
                .nth(2)
                .and_then(|raw| Uuid::parse_str(raw).ok()),
        )
    });
    let mut start = 0;
    let selected = loop {
        let end = (start + PAGE).min(names.len());
        let mut labels = vec![
            copy("Cancel", "Отмена").to_owned(),
            copy("Back up the journal", "Создать копию журнала").to_owned(),
        ];
        labels.extend(names[start..end].iter().map(|n| label(n)));
        if end < names.len() {
            labels.push(copy("Older", "Старее").into());
        }
        if start > 0 {
            labels.push(copy("Newer", "Новее").into());
        }
        let Some(n) = choose(&labels)? else {
            return Ok(false);
        };
        match n {
            2 => break None,
            n if (3..=2 + end - start).contains(&n) => break Some(names[start + n - 3].clone()),
            n if n == 3 + end - start && end < names.len() => start = end,
            n if n == labels.len() && start > 0 => start -= PAGE,
            _ => return Ok(true),
        }
    };
    if let Some(name) = selected {
        let profile = format!("restored-{}", Uuid::now_v7());
        let prompt = message!(
            "Restore {name} into a new profile at ZA_HOME/{profile}? The current journal will stay unchanged.",
            "Восстановить {name} в новый профиль ZA_HOME/{profile}? Текущий журнал останется без изменений."
        );
        match confirm(&prompt)? {
            Some(true) => {}
            Some(false) => return Ok(true),
            None => return Ok(false),
        }
        let target = home.join(&profile);
        let project = project.to_owned();
        super::localized_blocking(move || journal::restore_profile(&dir, &project, &name, &target))
            .await
            .map_err(|e| StoreError::Io(e.to_string()))??;
        notice!(
            "Journal restored to ZA_HOME/{profile}. This window is still using the previous profile. Review trust, permissions and completed actions before continuing.",
            "Журнал восстановлен в ZA_HOME/{profile}. Текущее окно осталось в прежнем профиле. До продолжения проверьте доверие, разрешения и выполненные действия."
        );
    } else {
        if !dir.join(JOURNAL_FILE).is_file() {
            notice!(
                "This project has no journal yet.",
                "Журнал проекта ещё не создан."
            );
            return Ok(true);
        }
        match confirm(copy(
            "Save the journal and related data to your agent profile? The backup may contain confidential data.",
            "Сохранить журнал и связанные данные в профиле агента? Копия может содержать конфиденциальные данные.",
        ))? {
            Some(true) => {}
            Some(false) => return Ok(true),
            None => return Ok(false),
        }
        let path = journal::open_read_only_async(&dir).await?.backup().await?;
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            notice!(
                "Journal backup saved. {name}",
                "Копия журнала сохранена. {name}"
            );
        }
    }
    Ok(true)
}
