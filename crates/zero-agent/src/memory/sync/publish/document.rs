//! MEM-102. Вложение без разбора ссылок. Проверяется ровно тот набор байтов,
//! который получает клиент. Имена в отчёте не зависят от пользовательского пути.
use super::{Roots, RunError, Stage, memory_token_from_env, report_args, validate_file};
use regex::Regex;
use std::{
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    sync::LazyLock,
};
use za_secrets::SecretMasker;

const MAX: u64 = 2 * 1024 * 1024;
const BAD: &str = "нужен непустой документ .txt, .md или .csv в UTF-8 до 2 МиБ без скрытых символов, ссылок и скрытых путей";
const PRIVATE: &str = "отправка отменена, в документе или пути есть признаки секрета или личных данных. Проверьте и обезличьте файл";

// Контактные данные, номера документов и длинные последовательности цифр,
// включая распространённые разделители в телефонах и номерах карт.
fn personal(text: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?i)(?:[\w.+%-]@[\w-]|[＠]|\d(?:[\t \p{Zs}().‐‑–—+-]*\d){8}|",
        r"(?:телефон|мобильный|тел\.|phone|паспорт|passport|снилс|инн|ssn|дата рождения|date of birth)",
        r"[\s:№#=+()\-]*\d|(?:фио|ф\.и\.о\.|full name|адрес проживания)\s*[:=]\s*\S)"
    )).expect("document screening pattern")
    });
    PATTERN.is_match(text)
}

fn check(text: &str, mask: &SecretMasker) -> Result<(), RunError> {
    if text.trim().is_empty()
        || text
            .chars()
            .any(|c| !matches!(c, '\r' | '\n' | '\t') && za_core::text::hidden_char(c))
    {
        return Err(RunError::Recall(BAD));
    }
    if mask.mask_counted(text).1 > 0 || personal(text) {
        return Err(RunError::Recall(PRIVATE));
    }
    Ok(())
}

pub(super) fn screened(roots: &Roots, path: &str) -> Result<(String, Vec<u8>), RunError> {
    let path = path.replace('\\', "/");
    let ext = path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(ext.as_str(), "md" | "txt" | "csv")
        || path.len() > 1024
        || path
            .split('/')
            .any(|p| p.starts_with('.') || p.ends_with([' ', '.']))
    {
        return Err(RunError::Recall(BAD));
    }
    let mask = za_memory::process_mask(memory_token_from_env().as_ref()).current();
    check(&path, &mask)?;
    let source = validate_file(roots, &path, true)?.ok_or(RunError::Recall(BAD))?;
    let mut bytes = Vec::new();
    source.take(MAX + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX {
        return Err(RunError::Recall(BAD));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| RunError::Recall(BAD))?;
    check(text.strip_prefix('\u{feff}').unwrap_or(text), &mask)?;
    Ok((ext, bytes))
}

pub(super) fn prepare(
    stage: &Stage,
    roots: &Roots,
    path: &str,
    solution: &str,
    area: Option<&str>,
) -> Result<Vec<OsString>, RunError> {
    let (ext, bytes) = screened(roots, path)?;
    let name = format!("document.{ext}");
    let mut key = blake3::Hasher::new_derive_key("ZeroAgent document v1");
    key.update(&serde_json::to_vec(&(solution, area, &name)).expect("strings"));
    key.update(&bytes);
    let id = key.finalize().to_hex();
    let dir = stage.0.join("files");
    File::create_new(dir.join(&name))?.write_all(&bytes)?;
    let body = format!("# Документ {}\n\n[Скачать документ]({name})\n", &id[..12]);
    File::create_new(dir.join("index.md"))?.write_all(body.as_bytes())?;
    Ok(report_args(solution, area, &key, "index.md"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_contacts_and_identifiers_without_echoing_input() {
        let mask = SecretMasker::new(vec![]);
        for s in [
            "a@b.example",
            "номер +7 (000) 111-22-33",
            "123-456-789 01",
            "0000 0000 0000 0000",
            "паспорт: 111111",
            "ФИО: Тест",
            "１２３４５６７８９",
        ] {
            assert!(matches!(check(s, &mask), Err(RunError::Recall(PRIVATE))));
        }
        for s in ["\t", "abc\u{202e}def", "x\0y", "ab\u{200b}cd"] {
            assert!(matches!(check(s, &mask), Err(RunError::Recall(BAD))));
        }
        check("Данные за 2026-12-18\r\nраздел,число\nтесты,42\n", &mask).unwrap();
    }
}
