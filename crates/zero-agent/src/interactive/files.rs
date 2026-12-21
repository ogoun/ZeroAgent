//! Локальный просмотр без модели и без добавления в историю её запросов.
use super::copy;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};
use za_core::{
    Access,
    paths::{self, Roots},
};
use za_tools::{WalkLimits, glob_in, secret_name};

use crate::secret::StoreSecrets;

fn refused() -> &'static str {
    copy(
        "Cannot preview this file. Select a regular text file in the project.",
        "Файл недоступен для просмотра. Укажите обычный текстовый файл внутри проекта.",
    )
}
const MAX_FILE: u64 = 256 * 1024;

pub(crate) fn visible(path: &str) -> bool {
    !path.contains(':')
        && !path.chars().any(char::is_control)
        && path
            .split(['/', '\\'])
            .all(|part| !part.is_empty() && !part.starts_with('.') && !secret_name(part))
}

pub(super) async fn show(
    home: &Path,
    project: &Path,
    list: bool,
    arg: &str,
    secrets: StoreSecrets,
) -> String {
    let (home, project, arg) = (home.to_owned(), project.to_owned(), arg.to_owned());
    super::localized_blocking(move || {
        let roots = Roots::canonical(&project, &home).map_err(|_| refused())?;
        let roots = crate::home::with_user_home(roots).map_err(|_| refused())?;
        preview(&roots, list, &arg, &secrets)
    })
    .await
    .unwrap_or(Err(refused()))
    .unwrap_or_else(str::to_owned)
}

pub(crate) fn read_text(
    roots: &Roots,
    arg: &str,
    secrets: &StoreSecrets,
    max: u64,
) -> Result<String, &'static str> {
    if !visible(arg) {
        return Err(refused());
    }
    let lex = paths::classify(&roots.project, arg).map_err(|_| refused())?;
    let path = paths::resolve(roots, &lex, Access::Read).map_err(|_| refused())?;
    if !path.inside || path.protected || path.path != lex.as_path() {
        return Err(refused());
    }
    text(roots, &path, secrets, max)
}

fn text(
    roots: &Roots,
    path: &paths::ResolvedPath,
    secrets: &StoreSecrets,
    max: u64,
) -> Result<String, &'static str> {
    if !visible(&paths::display(&roots.project, &path.path))
        || paths::protected_place(roots, &path.path)
    {
        return Err(refused());
    }
    let meta = paths::stat_checked(path).map_err(|_| refused())?;
    if !meta.is_file() {
        return Err(refused());
    }
    let mut bytes = Vec::new();
    if meta.len() <= max {
        paths::open_checked(path, false)
            .map_err(|_| refused())?
            .take(max + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| refused())?;
    }
    if meta.len() > max || bytes.len() as u64 > max {
        return Err(if max == MAX_FILE {
            copy(
                "Choose a file up to 256 KiB for preview.",
                "Для просмотра выберите файл до 256 КиБ.",
            )
        } else {
            copy(
                "Choose a file up to 8 MiB for the collection.",
                "Для подборки выберите файл до 8 МиБ.",
            )
        });
    }
    if bytes.contains(&0) || secrets.checkpoint_filter().matches(&bytes) {
        return Err(refused());
    }
    String::from_utf8(bytes).map_err(|_| refused())
}

fn preview(
    roots: &Roots,
    list: bool,
    arg: &str,
    secrets: &StoreSecrets,
) -> Result<String, &'static str> {
    let masker = secrets.masker();
    let root = &roots.project;
    if list {
        let lex = paths::classify(root, ".").map_err(|_| refused())?;
        let path = paths::resolve(roots, &lex, Access::Read).map_err(|_| refused())?;
        if !path.inside || path.protected || path.path != lex.as_path() {
            return Err(refused());
        }
        let limits = WalkLimits::new(Instant::now() + Duration::from_secs(3));
        let out = glob_in(root, &path, arg, &limits, roots);
        if out.is_error {
            return Err(copy(
                "Check the pattern. Try /files **/*.rs",
                "Проверьте шаблон. Пример команды /files **/*.rs",
            ));
        }
        let mut files = String::new();
        for name in out
            .content
            .lines()
            .filter(|s| visible(s) && *s != "no files matched")
        {
            if files.len() + name.len() > 32768 {
                files.push_str(copy(
                    "… Narrow your search pattern.\n",
                    "… Уточните шаблон поиска.\n",
                ));
                break;
            }
            files.push_str(name);
            files.push('\n');
        }
        if files.is_empty() {
            return Ok(copy("No matching files.", "Подходящих файлов нет.").into());
        }
        return Ok(message!(
            "Use /file PATH to preview\n{}",
            "Для просмотра введите /file ПУТЬ\n{}",
            masker.mask(&files)
        ));
    }
    let content = read_text(roots, arg, secrets, MAX_FILE)?;
    let masked = masker.mask(&content);
    let mut out = message!("File {}\n", "Файл {}\n", masker.mask(arg));
    for (n, line) in masked.lines().enumerate() {
        if n >= 200 || out.len() + line.len() > 32768 {
            out.push_str(copy("… Preview truncated.", "… Предпросмотр сокращён."));
            break;
        }
        out.push_str(&format!("{:>4}  {}\n", n + 1, super::plain(line)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_preview_to_ordinary_relative_names() {
        assert!(visible("docs/Главный файл.md"));
        for name in [
            "",
            "/tmp/file",
            "../file",
            "a/.git/HEAD",
            ".env",
            "a.key",
            "b/id_rsa",
            "a/../b",
            "b:\u{5c}a",
            "file:stream",
            "dir\nname",
            "a\\.zeroaimemory\\token",
        ] {
            assert!(!visible(name), "{name:?}");
        }
    }
}
