//! Первичная привязка. Из проекта адрес не берём даже после подтверждения доверия.
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::{AgentConfig, config, confirm, copy, form_line, memory_token_from_env};
use crate::config::{CONFIG_FILE, parse_config, validate};

fn address(raw: &str) -> Option<String> {
    if raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || raw.contains('\\')
        || raw.to_ascii_lowercase().contains("zam_")
    {
        return None;
    }
    let url = za_memory::config::base_url(raw).ok()?;
    Some(url.to_string())
}

fn save(home: &Path, url: &str) -> io::Result<()> {
    let path = home.join(CONFIG_FILE);
    fs::create_dir_all(home)?;
    match fs::symlink_metadata(&path) {
        Ok(m) if !m.is_file() => {
            return Err(io::Error::other(copy(
                "expected a regular file",
                "ожидался обычный файл",
            )));
        }
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)?;
    file.try_lock().map_err(io::Error::other)?;
    let mut old = String::new();
    file.read_to_string(&mut old)?;
    let extra = format!("\n[memory]\nurl = {}\n", serde_json::Value::from(url));
    let cfg = parse_config(&format!("{old}{extra}"))
        .and_then(|c| {
            validate(&c)?;
            Ok(c)
        })
        .map_err(|_| {
            io::Error::other(copy(
                "check config.toml. The existing [memory] section will stay unchanged",
                "проверьте config.toml, существующий раздел [memory] заменить нельзя",
            ))
        })?;
    if !cfg.memory.is_some_and(|m| m.url == url) {
        return Err(io::Error::other(copy(
            "could not verify the URL",
            "не удалось проверить адрес",
        )));
    }
    let size = file.seek(SeekFrom::End(0))?;
    if size != old.len() as u64 {
        return Err(io::Error::other(copy(
            "configuration changed",
            "конфигурация изменилась",
        )));
    }
    if let Err(e) = file
        .write_all(extra.as_bytes())
        .and_then(|()| file.sync_all())
    {
        file.set_len(size)?;
        return Err(e);
    }
    Ok(())
}

pub(super) fn setup(home: &Path, cfg: &mut AgentConfig) -> io::Result<bool> {
    if let Some(mem) = &cfg.memory {
        if !mem.enabled {
            notice!(
                "Memory is disabled in ZA_HOME/config.toml. Check enabled.",
                "Память отключена в ZA_HOME/config.toml. Проверьте enabled в [memory]."
            );
            return Ok(true);
        }
        notice!(
            "Address already set in ZA_HOME/config.toml. Edit the file or use the memory settings in bfg ui to change it.",
            "Адрес уже задан в ZA_HOME/config.toml. Замена из диалога запрещена."
        );
    } else {
        let Some(raw) = form_line(copy(
            "ZeroAIMemory URL without a token (Enter to cancel) > ",
            "Адрес ZeroAIMemory без токена (Enter — отмена) > ",
        ))?
        else {
            return Ok(false);
        };
        if raw == "/exit" {
            return Ok(false);
        }
        if raw.is_empty() {
            return Ok(true);
        }
        let Some(url) = address(&raw) else {
            notice!(
                "Enter an HTTP or HTTPS URL without credentials, query parameters or a fragment.",
                "Нужен адрес http или https без учётных данных, параметров и фрагмента."
            );
            return Ok(true);
        };
        let warning = if url.starts_with("http:") {
            copy(
                " HTTP sends the token without encryption.",
                " HTTP передаёт токен без шифрования.",
            )
        } else {
            ""
        };
        let Some(yes) = confirm(&message!(
            "Save {url} in ZA_HOME/config.toml for all projects? ZA_MEMORY_TOKEN will be sent to this server.{warning}",
            "Сохранить {url} в ZA_HOME/config.toml для всех проектов? На этот сервер будет отправляться ZA_MEMORY_TOKEN.{warning}"
        ))?
        else {
            return Ok(false);
        };
        if !yes {
            return Ok(true);
        }
        if let Err(e) = save(home, &url) {
            notice!(
                "Could not save the URL. {e}",
                "Не удалось сохранить адрес. {e}"
            );
            return Ok(true);
        }
        *cfg = config(home).map_err(io::Error::other)?;
        notice!(
            "URL saved. Memory mode unchanged.",
            "Адрес сохранён. Режим памяти не изменился."
        );
    }
    if memory_token_from_env().is_none() {
        notice!(
            "Issue a dedicated agent token in ZeroAIMemory and set ZA_MEMORY_TOKEN before starting bfg. Keep the token out of chat. You can also use the memory settings in bfg ui.",
            "Выпустите отдельный токен агента в ZeroAIMemory и передайте его через переменную окружения ZA_MEMORY_TOKEN при запуске bfg. Не вводите токен в диалог."
        );
    } else {
        notice!(
            "Check the connection with /memory status. Use /memory read to search and read, or /memory full to write.",
            "Проверьте подключение через /memory status. Для поиска и чтения введите /memory read, для записи /memory full."
        );
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_only_and_preserve_config() {
        let home = crate::test_unique_dir::unique_dir_in(Path::new(".tmp/setup"), "existing");
        let path = home.join(CONFIG_FILE);
        let original = "# Пример\r\n[web]\r\nenabled = false";
        fs::write(&path, original).unwrap();
        let server = address("https://example.org/zam").unwrap();
        save(&home, &server).unwrap();
        assert_eq!(config(&home).unwrap().memory.unwrap().url, server);
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.starts_with(original));
        assert!(save(&home, "https://other.invalid").is_err());
        assert_eq!(after, fs::read_to_string(&path).unwrap());
        for raw in [
            "https://user@host",
            "http://host/?x",
            "https://host/#x",
            "http://host/\n[models]",
            "file:///a",
            "",
        ] {
            assert!(address(raw).is_none());
        }
    }
}
