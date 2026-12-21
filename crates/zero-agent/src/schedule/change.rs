//! Условие запуска хранит только локальный отпечаток. Полный текст не входит в запрос.
use super::{Add, Catchup, Error, Rule, parse_rule};
use crate::interactive::{copy, message};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Component, Path};
use za_core::{Access, paths};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
fn invalid_error() -> Error {
    Error::Invalid(copy(
        "Select a regular project file up to 8 MiB without links or secrets",
        "для наблюдения нужен обычный файл проекта до 8 МиБ без ссылок и секретов",
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Change {
    pub(super) path: String,
    cooldown: i64,
    pub(super) until: i64,
    left: u32,
    baseline: String,
    ready: i64,
}

fn validate(path: &str) -> Result<(), Error> {
    if path.is_empty()
        || path.len() > 1024
        || path.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        || path.contains(':')
        || path.starts_with(['/', '\\'])
        || path.split(['/', '\\']).any(|s| {
            matches!(s, "" | "." | "..")
                || s.ends_with([' ', '.'])
                || paths::secret_name(s)
                || [".git", ".zero-agent", ".zeroaimemory", ".ssh"]
                    .iter()
                    .any(|d| s.eq_ignore_ascii_case(d))
        })
        || Path::new(path)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        || za_memory::process_mask(crate::config::memory_token_from_env().as_ref())
            .current()
            .mask(path)
            .as_ref()
            != path
    {
        return Err(invalid_error());
    }
    Ok(())
}

impl Add {
    pub(super) fn rule(&self) -> Result<Rule, Error> {
        let Some(path) = self.on_change.as_deref() else {
            return parse_rule(self.at.clone(), self.every, self.cron.clone());
        };
        validate(path)?;
        if self.catchup != Catchup::Latest || self.web {
            return Err(Error::Invalid(copy(
                "File watches require a local file and --catchup latest",
                "наблюдение работает только с локальными файлами и --catchup latest",
            )));
        }
        let cooldown = self.cooldown.unwrap_or(60);
        let left = self.max_fires.unwrap_or(1);
        if cooldown < 60 || left == 0 {
            return Err(Error::Invalid(copy(
                "Use --cooldown of at least 60 seconds and a positive trigger count",
                "нужны --cooldown от 60 секунд и положительное число срабатываний",
            )));
        }
        let until = self
            .until
            .as_deref()
            .ok_or(Error::Invalid(copy("Set --until", "укажите --until")))?
            .parse::<Timestamp>()?
            .as_second();
        Ok(Rule::Change(Change {
            path: path.into(),
            cooldown,
            until,
            left,
            baseline: String::new(),
            ready: 0,
        }))
    }
}

impl Change {
    pub(super) fn describe(&self) -> String {
        let end = Timestamp::from_second(self.until)
            .map(|t| t.to_string())
            .unwrap_or_default();
        message!(
            "when {} changes · until {end} · {} triggers left · interval at least {} s",
            "при изменении {} · до {end} · осталось срабатываний {} · интервал от {} с",
            self.path,
            self.left,
            self.cooldown
        )
    }

    pub(super) fn next(&self, after: i64) -> Option<i64> {
        (after < self.until && self.left > 0).then(|| after.max(self.ready).min(self.until))
    }

    pub(super) fn digest(&self, home: &Path, project: &Path) -> Result<String, Error> {
        validate(&self.path)?;
        let roots = crate::home::with_user_home(paths::Roots::canonical(project, home)?)
            .map_err(|_| invalid_error())?;
        let lex = paths::classify(&roots.project, &self.path).map_err(|_| invalid_error())?;
        let resolved = paths::resolve(&roots, &lex, Access::Read).map_err(|_| invalid_error())?;
        if !resolved.inside
            || paths::protected_place(&roots, &resolved.path)
            || resolved.path != lex.as_path()
        {
            return Err(invalid_error());
        }
        let mut current = roots.project.clone();
        for part in Path::new(&self.path).components() {
            current.push(part);
            let meta = std::fs::symlink_metadata(&current)?;
            if meta.is_symlink() {
                return Err(invalid_error());
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(invalid_error());
                }
            }
        }
        let meta = paths::stat_checked(&resolved)?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return Err(invalid_error());
        }
        let file = paths::open_checked(&resolved, false)?;
        if !paths::single_link(&file)? {
            return Err(invalid_error());
        }
        let mut h = blake3::Hasher::new();
        if std::io::copy(&mut file.take(MAX_BYTES + 1), &mut h)? > MAX_BYTES {
            return Err(invalid_error());
        }
        Ok(h.finalize().to_hex().to_string())
    }

    pub(super) fn reset(&mut self, home: &Path, project: &Path) -> Result<(), Error> {
        self.baseline = self.digest(home, project)?;
        Ok(())
    }

    pub(super) fn observe(&mut self, actual: i64, current: &str) -> Result<bool, Error> {
        if self.cooldown < 60 || self.baseline.is_empty() || self.left == 0 {
            return Err(Error::Invalid(copy(
                "Invalid trigger condition",
                "недействительное условие запуска",
            )));
        }
        if actual < self.ready || self.baseline == current {
            return Ok(false);
        }
        self.left -= 1;
        self.ready = actual.saturating_add(self.cooldown);
        self.baseline = current.to_owned();
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    #[derive(Parser)]
    struct Test {
        #[command(flatten)]
        add: Add,
    }

    #[test]
    fn watch_arguments_and_paths() {
        let base = [
            "bfg",
            "--on-change",
            "data/rates.csv",
            "--until",
            "2032-01-01T10:00:00Z",
            "сравни",
        ];
        assert!(Test::try_parse_from(&base[..3]).is_err());
        let parse =
            |rest: &[&str]| Test::try_parse_from(base.into_iter().chain(rest.iter().copied()));
        assert!(parse(&["--web"]).is_err());
        assert!(parse(&["--every", "60"]).is_err());
        assert!(parse(&["--max-fires", "0"]).unwrap().add.rule().is_err());
        assert!(parse(&["--cooldown", "10"]).unwrap().add.rule().is_err());
        assert!(parse(&["--catchup", "all"]).unwrap().add.rule().is_err());
        let Rule::Change(change) = parse(&[]).unwrap().add.rule().unwrap() else {
            panic!()
        };
        assert_eq!((change.left, change.cooldown), (1, 60));
        assert!(change.next(change.until).is_none());
        for s in [
            "../a",
            "a/../b",
            "x/.env",
            "x/.git/config",
            "C:/other",
            "a:stream",
            "//server/file",
            "a\n.txt",
        ] {
            assert!(validate(s).is_err(), "{s:?}");
        }
    }
}
