//! При исследовании и после поиска сверяем ссылки с журналом до вывода ответа.
//! Сравниваем конечный адрес, включая запрос. Якорь не участвует в HTTP-запросе.
//! Наличие ссылки на прочитанный текст само по себе не доказывает утверждение.
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use url::Url;
use za_protocol::{Actor, EffectKey, EventKind, RunId, SCHEMA_V};
use za_store::ProjectStore;

mod facts;

pub(super) fn selected(p: &Value) -> bool {
    p["name"] == "research-with-citations" && p["by"] != za_protocol::skill_by::ROUTER
}

pub(super) async fn active(store: &ProjectStore, run: RunId) -> bool {
    match store
        .recent_by_kind(run, EventKind::SkillActivated, 128)
        .await
    {
        Ok(events) => events.len() == 128 || events.iter().any(|e| selected(&e.payload)),
        Err(_) => true,
    }
}

fn key(raw: &str) -> Option<String> {
    if raw.contains('\\') || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_fragment(None);
    Some(url.to_string())
}

fn source(p: &Value) -> Option<String> {
    if p["tool"] != "web_fetch"
        || p["readable"] != true
        || p["outcome"] != za_protocol::net_outcome::OK
        || !matches!(p["status"].as_u64(), Some(200..=299))
    {
        return None;
    }
    key(p["url"].as_str()?)
}

pub(super) async fn check(store: &ProjectStore, run: RunId, text: &str, research: bool) -> String {
    let mut result = if research || LINK.is_match(text) {
        check_sources(store, run, text).await
    } else {
        text.to_owned()
    };
    // Успешный HTTP-ответ может оказаться CAPTCHA или повреждённой выдачей.
    // Ошибка важна и в ответе без ссылок. Не выводим запросы и текст ошибок.
    if let Ok(calls) = store
        .recent_by_kind(run, EventKind::ToolFinished, 512)
        .await
    {
        result.push_str(search_notice(calls.iter().map(|c| &c.payload)));
    }
    result
}

async fn check_sources(store: &ProjectStore, run: RunId, text: &str) -> String {
    let events = store
        .recent_by_kind(run, EventKind::WebRequest, 512)
        .await
        .unwrap_or_default();
    let mut opened = BTreeSet::new();
    let mut pages = BTreeMap::new();
    let mut unavailable = 0;
    let compare = QUOTE.is_match(text);
    if LINK.is_match(text) {
        let wanted = LINK
            .find_iter(text)
            .filter_map(|m| key(address(m.as_str())))
            .collect::<BTreeSet<_>>();
        // Берём только последнее успешное чтение каждого адреса. Повторный
        // запрос в сеть и подстановка текста из другой версии запрещены.
        let mut seen = BTreeSet::new();
        let mut remaining = 4 * 1024 * 1024;
        for event in events {
            if seen.len() >= 32 || seen.len() == wanted.len() {
                break;
            }
            let Some(url) = source(&event.payload) else {
                continue;
            };
            if !wanted.contains(&url) || !seen.insert(url.clone()) {
                continue;
            }
            // Count a recorded read separately from a link the agent never visited.
            unavailable += 1;
            if event.actor != Actor::Runtime || event.schema_v != SCHEMA_V || event.tainted {
                continue;
            }
            let Some(k) = event.payload["effect_key"].as_str() else {
                continue;
            };
            let Ok(Some(receipt)) = store
                .verified_result(run, &EffectKey(k.to_owned()), "web_fetch", event.seq)
                .await
            else {
                continue;
            };
            let Some((page, html)) = page_body(&receipt, &url, event.payload["status"].as_u64())
            else {
                continue;
            };
            opened.insert(url.clone());
            unavailable -= 1;
            if compare && page.len() <= remaining {
                remaining -= page.len();
                let page = page.to_owned();
                if let Ok(evidence) = tokio::task::spawn_blocking(move || {
                    if html {
                        visible_text(&page)
                    } else {
                        normalized(&page)
                    }
                })
                .await
                {
                    pages.insert(url, evidence);
                }
            }
        }
    }
    let mut answer = render(text, &opened, &pages);
    if unavailable > 0 {
        answer.push_str(&format!(
            "\nУ части прочитанных страниц подтвердить содержимое по журналу не удалось. Таких страниц — {unavailable}. Для проверки откройте их повторно."
        ));
    }
    answer
}

fn search_notice<'a>(calls: impl Iterator<Item = &'a Value>) -> &'static str {
    let (mut failed, mut succeeded) = (false, false);
    for call in calls.filter(|c| c["name"] == "web_search") {
        match call["is_error"].as_bool() {
            Some(true) => failed = true,
            Some(false) => succeeded = true,
            None => (),
        }
    }
    match (failed, succeeded) {
        (true, false) => {
            "\nПоиск завершился с ошибкой. По нему нельзя судить об отсутствии источников."
        }
        (true, true) => {
            "\nЧасть поисковых запросов завершилась с ошибкой. Охват поиска может быть неполным."
        }
        _ => "",
    }
}

// Заголовок инструмента, поисковая выдача и сырой HTML не служат цитатами.
fn page_body<'a>(receipt: &'a Value, url: &str, status: Option<u64>) -> Option<(&'a str, bool)> {
    let value = &receipt["value"];
    if receipt["outcome"] != "ok" || value["is_error"] != false {
        return None;
    }
    let (header, body) = value["content"].as_str()?.split_once("\n\n")?;
    let final_url = header.lines().find_map(|s| s.strip_prefix("url: "))?;
    let code = header
        .lines()
        .find_map(|s| s.strip_prefix("status: "))?
        .parse::<u64>()
        .ok()?;
    if code != status? || !(200..=299).contains(&code) || body.trim().is_empty() {
        return None;
    }
    let html = header
        .lines()
        .any(|line| matches!(line, "type: text/html" | "type: application/xhtml+xml"));
    (key(final_url)? == url).then_some((body, html))
}

// web_fetch хранит извлечённый HTML как Markdown. Берём текст ссылки, но
// не адрес, title, alt картинки или невидимую разметку. Через границу
// блоков нельзя собрать цитату из соседних фрагментов. Сохраняем вариант
// с обратными кавычками вокруг кода, который часто воспроизводит модель.
fn visible_text(markdown: &str) -> String {
    let mut plain = String::new();
    let mut marked = String::new();
    let mut hidden_depth = 0usize;
    let mut has_code = false;
    for event in Parser::new_ext(
        markdown,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    ) {
        let piece = match &event {
            Event::Start(Tag::Image { .. } | Tag::Strikethrough) => {
                hidden_depth += 1;
                "\0"
            }
            Event::End(TagEnd::Image | TagEnd::Strikethrough) => {
                hidden_depth -= 1;
                continue;
            }
            _ if hidden_depth != 0 => continue,
            Event::Text(text) => text.as_ref(),
            Event::Code(code) => {
                has_code = true;
                plain.push_str(code);
                marked.push('`');
                marked.push_str(code);
                marked.push('`');
                continue;
            }
            Event::SoftBreak | Event::HardBreak => " ",
            Event::Start(Tag::Link { .. } | Tag::Strong | Tag::Emphasis)
            | Event::End(TagEnd::Link | TagEnd::Strong | TagEnd::Emphasis) => continue,
            _ => "\0",
        };
        plain.push_str(piece);
        marked.push_str(piece);
    }
    if has_code {
        plain.push('\0');
        plain.push_str(&marked);
    }
    normalized(&plain)
}

fn normalized(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

static QUOTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"«([^«»\n]+)»|“([^“”\n]+)”|„([^„“\n]+)“|"([^"\n]+)""#).unwrap());

static LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s<>"«»\x60\[\]]+"#).unwrap());

fn address(raw: &str) -> &str {
    let mut end = raw.trim_end_matches(['.', ',', ';', ':', '!', '?', '。', '…']);
    let mut extra = end
        .matches(')')
        .count()
        .saturating_sub(end.matches('(').count());
    while extra > 0 && end.ends_with(')') {
        end = &end[..end.len() - 1];
        extra -= 1;
    }
    end
}

/// Граница фразы не должна отрезать часть слова, числа, диапазона или знак.
fn boundary(
    mut inside: impl Iterator<Item = char>,
    mut outside: impl Iterator<Item = char>,
    start: bool,
) -> bool {
    let (Some(a), Some(b)) = (inside.next(), outside.next()) else {
        return true;
    };
    let word = |c: char| c.is_alphanumeric() || c == '_';
    if word(a) && word(b) {
        return false;
    }
    let join = |c| matches!(c, ',' | '.' | ' ' | '/' | ':' | '-' | '–' | '−' | '\'');
    if a.is_numeric() {
        if (start && matches!(b, '-' | '−' | '+' | '±')) || (!start && matches!(b, '%' | '‰'))
        {
            return false;
        }
        // Суффиксы версии (-rc.1, +build) и единицы через дефис
        // принадлежат тому же значению. Не отсекать их при цитировании.
        if (join(b) || (!start && b == '+'))
            && let Some(next) = outside.next()
        {
            if next.is_numeric()
                || (!start && matches!(b, '-' | '+') && word(next))
                || b == ' '
                    && (!start && matches!(next, '%' | '‰')
                        || start && matches!(next, '−' | '±' | '+'))
            {
                return false;
            }
            if b == ' ' && matches!(next, '-' | '–' | '—' | '−') {
                let mut other = outside.skip_while(|c| c.is_whitespace());
                if other.next().is_some_and(char::is_numeric) {
                    return false;
                }
            }
        }
    }
    // Не принимать «Цена 4.» в качестве цитаты из «Цена 4.75».
    !(b.is_numeric() && join(a) && inside.next().is_some_and(char::is_numeric))
}

fn contains_quote(page: &str, quote: &str) -> bool {
    page.match_indices(quote).any(|(i, _)| {
        boundary(quote.chars(), page[..i].chars().rev(), true)
            && boundary(quote.chars().rev(), page[i + quote.len()..].chars(), false)
    })
}

// Фрагмент может быть дословным, хотя из него исключены условия или
// отрицание. Сопоставляем значения только на границах предложений и блоков.
fn standalone(page: &str, quote: &str) -> bool {
    page.match_indices(quote).any(|(i, _)| {
        let left = &page[..i];
        let right = &page[i + quote.len()..];
        let starts = left.is_empty() || left.ends_with('\0') || left.ends_with(". ");
        let ends = if quote.ends_with('.') {
            right.is_empty() || right.starts_with([' ', '\0'])
        } else {
            right.is_empty()
                || right.starts_with('\0')
                || right == "."
                || right.starts_with(". ")
                || right.starts_with(".\0")
        };
        starts && ends
    })
}

// Узкая форма «поле и значение — цитата URL». Уточнения и подписи
// после цитаты могут менять смысл, так что не отбрасываем их молча.
fn value_note(line: &str, quote: &str) -> Option<&'static str> {
    static BULLET: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:[-*+]|[0-9]{1,9}[.)])\s+").unwrap());
    static MARKER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^\[(?:источник|source|[0-9]{1,3})\]\($").unwrap());
    let span = QUOTE.find(line)?;
    let claim = line[..span.start()].trim().strip_suffix(" —")?;
    let claim = BULLET.replace(claim, "");
    let tail = line[span.end()..].trim();
    let link = LINK.find(tail)?;
    let raw = address(link.as_str());
    // У произвольной подписи ссылки может быть смысл, влияющий на вывод.
    let prefix = &tail[..link.start()];
    let suffix = &tail[link.start() + raw.len()..];
    if !matches!((prefix, suffix), ("", "") | ("<", ">"))
        && !(suffix == ")" && MARKER.is_match(prefix))
    {
        return None;
    }
    Some(if facts::compare(&normalized(&claim), quote)? {
        " [Значение совпало с цитатой]"
    } else {
        " [Значение расходится с цитатой]"
    })
}

fn render(text: &str, opened: &BTreeSet<String>, pages: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut verified = BTreeSet::new();
    let mut missing = 0;
    let (mut matched, mut quotes) = (0, 0);
    let mut facts = facts::Facts::default();
    for (index, line) in text.lines().enumerate() {
        let mut links = BTreeSet::new();
        let mut unchecked = false;
        let mut has_words = false;
        let mut row = String::new();
        let mut offset = 0;
        for m in LINK.find_iter(line) {
            let raw = address(m.as_str());
            let before = &line[offset..m.start()];
            has_words |= before.chars().any(char::is_alphanumeric);
            row.push_str(before);
            if let Some(k) = key(raw).filter(|k| opened.contains(k)) {
                verified.insert(k.clone());
                links.insert(k);
                row.push_str(raw);
            } else {
                row.push_str("⟨ссылка не открыта⟩");
                missing += 1;
                unchecked = true;
            }
            offset = m.start() + raw.len();
        }
        row.push_str(&line[offset..]);
        has_words |= line[offset..].chars().any(char::is_alphanumeric);
        // Несколько разных ссылок в одной строке не задают однозначный
        // источник цитаты. Не засчитываем совпадение с произвольной страницей.
        let body = links
            .first()
            .filter(|_| links.len() == 1 && !unchecked)
            .and_then(|k| pages.get(k));
        let before = quotes;
        let mut exact = None;
        for captures in QUOTE.captures_iter(line) {
            quotes += 1;
            let quote = captures
                .iter()
                .skip(1)
                .flatten()
                .next()
                .map(|m| normalized(m.as_str()))
                .unwrap_or_default();
            if quotes <= 128
                && !quote.is_empty()
                && !quote.contains('\0')
                && body.is_some_and(|page| contains_quote(page, &quote))
            {
                matched += 1;
                exact = Some(quote);
            } else {
                unchecked = true;
            }
        }
        // Ссылка без цитаты подтверждает только сам факт чтения адреса.
        unchecked |= quotes == before && has_words;
        let manually_flagged = line.trim_start().starts_with("[Не проверено]");
        if !unchecked
            && !manually_flagged
            && quotes == before + 1
            && let Some(url) = links.first()
            && let Some(quote) = exact
            && body.is_some_and(|page| standalone(page, &quote))
        {
            facts.record(&quote, url, index + 1);
            if let Some(note) = value_note(line, &quote) {
                row.push_str(note);
            }
        }
        let heading = line.trim_matches(['#', '*', ' ', '\t', ':']);
        if (unchecked || links.is_empty())
            && heading.chars().any(char::is_alphanumeric)
            && !matches!(
                heading.to_lowercase().trim_end_matches(':'),
                "источники"
                    | "источники (успешно открыты)"
                    | "источники (открыты)"
                    | "sources"
                    | "ссылки"
                    | "вывод"
                    | "выводы"
                    | "заключение"
                    | "расхождения"
                    | "результаты"
            )
            && !heading.starts_with("[Не проверено]")
        {
            out.push_str("[Не проверено] ");
        }
        out.push_str(&row);
        if !unchecked && !manually_flagged && quotes > before {
            let outside = QUOTE.replace_all(line, " ");
            if LINK
                .replace_all(&outside, " ")
                .chars()
                .any(char::is_alphanumeric)
            {
                out.push_str(" [Текст вне цитаты не проверен]");
            }
        }
        out.push('\n');
    }
    out.push_str(&format!("\nПрочитанных страниц со ссылками в ответе — {}. Скрыто непроверенных ссылок — {missing}. Смысл выводов нужно сверить с текстом источников.",verified.len()));
    if quotes > 0 {
        out.push_str(&format!(" Цитат сверено {matched} из {quotes}."));
    }
    for (a, b, difference) in facts.differences() {
        out.push_str(&format!(
            "\nВ строках {a} и {b} источники приводят {difference}. Сверьте даты и условия."
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::facts::quantity;
    use super::*;
    use serde_json::json;
    #[test]
    fn search_notice_distinguishes_failure_from_recovery_and_direct_reads() {
        let failed = json!({"name":"web_search", "is_error":true});
        let ok = json!({"name":"web_search", "is_error":false});
        let fetch = json!({"name":"web_fetch", "is_error":true});
        assert_eq!(search_notice([&fetch, &ok].into_iter()), "");
        assert_eq!(search_notice([&fetch].into_iter()), "");
        assert!(search_notice([&failed, &fetch].into_iter()).contains("Поиск завершился"));
        for calls in [[&failed, &ok], [&ok, &failed]] {
            assert!(search_notice(calls.into_iter()).contains("Часть поисковых"));
        }
    }

    #[test]
    fn headings_without_claims_do_not_get_warning() {
        let text = render(
            "**Источники (успешно открыты):**\n# Вывод\nЦена выросла.",
            &BTreeSet::new(),
            &BTreeMap::new(),
        );
        assert_eq!(text.matches("[Не проверено]").count(), 1);
    }

    #[test]
    fn only_a_readable_page_can_be_cited() {
        let mut p =
            json!({"tool":"web_fetch","outcome":"ok","status":200,"url":"https://example.test/x"});
        assert!(source(&p).is_none());
        p["readable"] = json!(true);
        assert!(source(&p).is_some());
        p["tool"] = json!("web_search");
        assert!(source(&p).is_none());
        p["tool"] = json!("web_fetch");
        p["status"] = json!(302);
        assert!(source(&p).is_none());
        p["status"] = json!(200);
        p["outcome"] = json!("error");
        assert!(source(&p).is_none());
    }
    #[test]
    fn match_final_page_and_query_without_anchor() {
        let opened = BTreeSet::from(["https://example.test/a_(b)?n=1".to_string()]);
        let text = render(
            "Факт [текст](https://EXAMPLE.test/a_(b)?n=1#c).\nПропуск.\nДругой https://example.test/a_(b)?n=2\nСмесь https://example.test/a_(b)?n=1 и https://example.test.evil/test",
            &opened,
            &BTreeMap::new(),
        );
        assert!(text.starts_with("[Не проверено] Факт [текст](https://EXAMPLE.test/a_(b)?n=1#c)."));
        assert!(text.contains("[Не проверено] Пропуск."));
        assert!(text.contains("[Не проверено] Смесь"));
        assert!(!text.contains("evil"));
        assert!(!text.contains("n=2"));
        assert!(text.contains("Скрыто непроверенных ссылок — 2"));
        assert!(
            !render("Текст HTTPS://x.test", &BTreeSet::new(), &BTreeMap::new()).contains("x.test")
        );
    }

    #[test]
    fn quotes_must_match_their_own_source() {
        let a = "https://example.test/a";
        let b = "https://example.test/b";
        let pages = BTreeMap::from([
            (a.to_owned(), normalized("Цена 100\n  рублей")),
            (b.to_owned(), "Цена 200 рублей".into()),
        ]);
        let opened = pages.keys().cloned().collect();
        let answer = render(
            &format!(
                "A «Цена 100 рублей» {a}#x\nB “Цена 200 рублей” {b}\nC \"Цена 100 рублей\" {b}\nD „Цена 100 рублей“ {a} {b}\nE «Цена 100 рублей» и «ошибка» {a}\nF «Цена 100 рублей»"
            ),
            &opened,
            &pages,
        );
        assert!(answer.starts_with("A «Цена"), "{answer}");
        assert!(answer.contains("\nB “Цена"), "{answer}");
        for label in ["C", "D", "E", "F"] {
            assert!(
                answer.contains(&format!("[Не проверено] {label} ")),
                "{answer}"
            );
        }
        assert!(answer.contains("Цитат сверено 3 из 7"), "{answer}");
        assert!(
            answer.contains("В строках 1 и 2 источники приводят разные числа"),
            "{answer}"
        );
        assert_eq!(answer.matches("разные числа").count(), 1);
    }

    #[test]
    fn truncated_numbers_and_words_are_not_citations() {
        let url = "https://example.test/limits";
        let pages = BTreeMap::from([(url.to_owned(),
            "Лимит 100. Вес 12,5 кг. Налог 15%. Стоимость 10 000. Лимитов нет. Срок 3–5 дней. Баланс −4 рубля. Включено.".to_string())]);
        let opened = BTreeSet::from([url.to_owned()]);
        for bad in [
            "Лимит 10",
            "Вес 12",
            "5 кг",
            "Налог 15",
            "Стоимость 10",
            "Лимито",
            "ключено",
            "5 дней",
            "4 рубля",
        ] {
            let result = render(&format!("«{bad}» {url}"), &opened, &pages);
            assert!(result.starts_with("[Не проверено]"), "{result}");
            assert!(result.contains("Цитат сверено 0 из 1"), "{result}");
        }
        for good in ["Лимит 100", "Вес 12,5", "Налог 15%", "−4 рубля", "Включено"]
        {
            let result = render(&format!("«{good}» {url}"), &opened, &pages);
            assert!(result.contains("Цитат сверено 1 из 1"), "{result}");
        }
        // Первое совпадение неполное, второе точное.
        let pages = BTreeMap::from([(url.to_owned(), "Порог 200. Порог 20.".into())]);
        assert!(
            render(&format!("«Порог 20» {url}"), &opened, &pages).contains("Цитат сверено 1 из 1")
        );
    }

    #[test]
    fn claims_beside_real_quotes_are_not_verified_by_association() {
        let url = "https://example.test/a";
        let pages = BTreeMap::from([(url.to_owned(), "Лимит 10 МБ".to_owned())]);
        let answer = render(
            &format!(
                "Лимит сняли «Лимит 10 МБ» {url}\n«Лимит 10 МБ» {url} без ограничений\n- «Лимит 10 МБ» <{url}>\n«Лимит 10 МБ» и «Ошибка» {url}"
            ),
            &pages.keys().cloned().collect(),
            &pages,
        );
        assert_eq!(
            answer.matches("[Текст вне цитаты не проверен]").count(),
            2,
            "{answer}"
        );
        assert_eq!(answer.matches("[Не проверено]").count(), 1, "{answer}");
        assert!(answer.contains("Цитат сверено 4 из 5"));
        for (page, fragment) in [
            ("Ставка 10 %", "Ставка 10"),
            ("Ставка 10 ‰", "Ставка 10"),
            ("Срок 3 – 5 дней", "Срок 3"),
            ("Срок 3 – 5 дней", "5 дней"),
            ("Баланс − 5 рублей", "5 рублей"),
        ] {
            assert!(!contains_quote(page, fragment), "{fragment}");
        }
    }

    #[test]
    fn prerelease_and_build_are_part_of_a_version() {
        let url = "https://example.test/a";
        for suffix in ["-rc.1", "+build", "-alpha", "+202601"] {
            let page = format!("Версия: 1.2.3{suffix}.");
            assert!(contains_quote(&page, &format!("Версия: 1.2.3{suffix}")));
            let result = render(
                &format!("Версия: 1.2.3 — «Версия: 1.2.3» {url}"),
                &BTreeSet::from([url.to_owned()]),
                &BTreeMap::from([(url.to_owned(), page)]),
            );
            assert!(result.contains("Цитат сверено 0 из 1"), "{result}");
            assert!(!result.contains("[Значение"), "{result}");
        }
    }

    #[test]
    fn compare_explicit_negation_only_with_the_same_subject_and_predicate() {
        for (claim, quote, agrees) in [
            ("Экспорт разрешён", "Экспорт не разрешён.", Some(false)),
            ("Экспорт не разрешён", "Экспорт не разрешён", Some(true)),
            ("IPv6 поддерживается", "IPv6 не поддерживается", Some(false)),
            ("SSH is enabled", "SSH is not enabled.", Some(false)),
            ("Logs are not available", "Logs are available", Some(false)),
            ("SSH is enabled", "SSH is enabled", Some(true)),
            ("SSH is enabled", "SSH is not disabled", None),
            ("Экспорт разрешён", "Экспорт не запрещён", None),
            ("Экспорт разрешён", "Экспорт не разрешён в сети", None),
            ("Экспорт разрешён", "Импорт не разрешён", None),
            ("Доступ открыт", "Доступ, возможно, не открыт", None),
            ("SSH is enabled", "SSH may not be enabled", None),
        ] {
            assert_eq!(facts::compare(claim, quote), agrees, "{claim} · {quote}");
        }
    }

    #[test]
    fn compare_switches_without_interpreting_a_negated_antonym() {
        for (claim, quote, agrees) in [
            ("SSH is enabled", "SSH: Enabled.", Some(true)),
            ("SSH is enabled", "SSH is disabled", Some(false)),
            ("SSH is disabled", "SSH is not disabled.", Some(false)),
            ("SSH is not enabled", "SSH: disabled", None),
            ("SSH is not disabled", "SSH is not enabled", None),
            ("SSH is enabled", "SSH is not disabled.", None),
            ("SSH is enabled", "SSH is available", None),
            ("SSH is enabled", "SSH for guests is disabled", None),
            ("SSH is enabled", "If SSH is disabled", None),
            ("Экспорт включён", "Экспорт включен.", Some(true)),
            ("Экспорт включен", "Экспорт: выключен", Some(false)),
            ("Экспорт включён", "Экспорт отключён", Some(false)),
            ("Экспорт выключен", "Экспорт отключен", Some(true)),
            ("Экспорт включён", "Экспорт не отключён", None),
            ("Печать включена", "Печать выключена", Some(false)),
            ("Шифрование: включено", "Шифрование отключено", Some(false)),
            ("Печать включена", "Печать разрешена", None),
            ("Импорт отключён", "Экспорт включён", None),
            ("Экспорт включён", "Экспорт отключён для гостей", None),
        ] {
            assert_eq!(facts::compare(claim, quote), agrees, "{claim} · {quote}");
            assert_eq!(facts::compare(quote, claim), agrees, "{quote} · {claim}");
        }
    }

    #[test]
    fn permission_paraphrases_keep_availability_and_uncertain_negation_separate() {
        for (claim, quote, agrees) in [
            ("Экспорт разрешён", "Экспорт: разрешено", Some(true)),
            ("Экспорт разрешен", "Экспорт запрещён.", Some(false)),
            ("Экспорт: запрещено", "Экспорт запрещен.", Some(true)),
            ("Печать разрешена", "Печать запрещена.", Some(false)),
            ("Скачивание разрешено", "Скачивание запрещено", Some(false)),
            ("Импорт доступен", "Импорт недоступен", Some(false)),
            ("Справка доступна", "Справка: недоступна.", Some(false)),
            ("Export is permitted", "Export: allowed", Some(true)),
            ("Export is prohibited", "Export is forbidden", Some(true)),
            ("Export is permitted", "Export is forbidden", Some(false)),
            ("Logs are available", "Logs: unavailable", Some(false)),
            ("Export is not allowed", "Export is permitted", Some(false)),
            ("Экспорт разрешён", "Экспорт не запрещён", None),
            ("Экспорт не разрешён", "Экспорт: запрещено", None),
            ("Экспорт разрешён", "Экспорт доступен", None),
            ("Экспорт запрещён", "Экспорт отключён", None),
            ("Печать разрешена", "Печать запрещена для гостей", None),
            ("Экспорт запрещён", "Импорт разрешён", None),
            ("Экспорт запрещён", "Если экспорт разрешён", None),
            ("Export is permitted", "Export may be prohibited", None),
            ("Export is not allowed", "Export is forbidden", None),
            ("Export is prohibited", "Export is unavailable", None),
            ("Export is permitted", "Export is enabled", None),
            ("Export is allowed", "Export is not forbidden", None),
        ] {
            assert_eq!(facts::compare(claim, quote), agrees, "{claim} · {quote}");
            assert_eq!(facts::compare(quote, claim), agrees, "{quote} · {claim}");
        }
    }

    #[test]
    fn permission_conflict_points_to_both_complete_verified_sentences_only() {
        let a = "https://example.test/a";
        let b = "https://example.test/b";
        let answer = format!("Экспорт разрешён — «Экспорт запрещён» {a}\n«Экспорт: разрешено» {b}");
        let mut pages = BTreeMap::from([
            (a.to_string(), "Экспорт запрещён.".to_string()),
            (b.to_string(), "Экспорт: разрешено.".to_string()),
        ]);
        let opened = pages.keys().cloned().collect();
        let result = render(&answer, &opened, &pages);
        assert!(
            result.contains("[Значение расходится с цитатой]"),
            "{result}"
        );
        assert!(
            result.contains("строках 1 и 2 источники приводят противоположные значения"),
            "{result}"
        );
        pages.insert(
            a.to_string(),
            "Экспорт запрещён только для гостей.".to_string(),
        );
        let result = render(&answer, &opened, &pages);
        assert!(!result.contains("противоположные значения"), "{result}");
        assert!(!result.contains("[Значение"), "{result}");
        assert!(result.contains("Текст вне цитаты не проверен"));
    }

    #[test]
    fn conflicts_survive_an_incomparable_first_quote_and_skip_ambiguous_pages() {
        let mut facts = facts::Facts::default();
        facts.record("SSH is not disabled", "a", 1);
        facts.record("SSH is enabled", "b", 2);
        facts.record("SSH: Disabled", "c", 3);
        assert!(
            facts
                .differences()
                .contains(&(2, 3, "противоположные значения"))
        );
        facts.record("SSH is enabled", "c", 4);
        assert!(facts.differences().is_empty());
    }

    #[test]
    fn literal_fragment_does_not_verify_a_conditional_or_partial_statement() {
        let url = "https://example.test/limits";
        for (fragment, page) in [
            ("Лимит 10 МБ", "Лимит 10 МБ только для гостей."),
            ("Лимит 10 МБ", "Лимит 10 МБ, если тариф базовый."),
            ("Доступ: да", "Для гостей Доступ: да."),
            ("Доступ: да", "Доступ: да?"),
            (
                "SSH is enabled",
                "SSH is enabled unless configured otherwise.",
            ),
            ("Экспорт разрешён", "Неверно, что Экспорт разрешён."),
            ("Версия: 1.2.3", "Версия: 1.2.3.4"),
        ] {
            let result = render(
                &format!("{fragment} — «{fragment}» {url}"),
                &BTreeSet::from([url.into()]),
                &BTreeMap::from([(url.into(), page.into())]),
            );
            assert!(!result.contains("[Значение"), "{result}");
            assert!(
                result.contains("[Текст вне цитаты не проверен]")
                    || result.contains("[Не проверено]"),
                "{result}"
            );
        }
        let a = "https://example.test/a";
        let b = "https://example.test/b";
        let pages = BTreeMap::from([
            (a.into(), "SSH is enabled by default.".into()),
            (b.into(), "SSH is not enabled.".into()),
        ]);
        let opened = pages.keys().cloned().collect();
        let answer = format!("«SSH is enabled» {a}\n«SSH is not enabled» {b}");
        assert!(!render(&answer, &opened, &pages).contains("противоположные"));
        let mut pages = pages;
        pages.insert(a.into(), "New policy. SSH is enabled. Next.".into());
        assert!(render(&answer, &opened, &pages).contains("противоположные"));
    }

    #[test]
    fn compare_complete_measures_with_exact_conversions_only() {
        for (claim, quote, expected) in [
            (
                "Задержка: 1,25 с",
                "Задержка составляет 1250 мс.",
                Some(true),
            ),
            (
                "Задержка: 1,25 с",
                "Задержка составляет 1251 мс.",
                Some(false),
            ),
            ("Timeout is 2 s", "Timeout: 2000 ms", Some(true)),
            ("Timeout is 2 s", "Timeout: 2100 ms", Some(false)),
            ("Длина — 1,5 км", "Длина: 1500 м", Some(true)),
            ("Длина — 1,5 км", "Длина: 1501 м", Some(false)),
            ("Масса 0,25 кг", "Масса: 250 г.", Some(true)),
            ("Масса 0,25 кг", "Масса: 251 г.", Some(false)),
            ("Weight: 1 kg", "Weight is 999.99 g", Some(false)),
            ("Доля: 4,25 %", "Доля составляет 4.25%.", Some(true)),
            ("Доля: 4,25 %", "Доля составляет 4.26%.", Some(false)),
            ("Объём: 1 ГБ", "Объём: 1024 МБ", None),
            ("Путь: 10 км", "Путь: 10000 м в день", None),
            ("Масса 1 кг", "Масса до 1000 г", None),
            ("Масса 1 кг", "Масса нетто 1000 г", None),
            ("Масса 1 кг", "Масса: 1,000 г", None),
            ("Порог 1 с", "Порог: 1 м", None),
            ("Порог 1 с", "Порог: 1000 мс при нагрузке", None),
            ("Timeout is 1 s", "Timeout is not 1000 ms", None),
            ("Timeout is 1 s", "timeout: 1000 ms", None),
            ("Ожидание 1 с", "Ожидание: 1 с или 2 с", None),
        ] {
            assert_eq!(facts::compare(claim, quote), expected, "{claim} / {quote}");
        }
    }

    #[test]
    fn dates_with_named_months_keep_the_subject_and_calendar_constraints() {
        for (claim, quote, agrees) in [
            ("Старт 01.03.2026", "Старт: 1 марта 2026 года.", Some(true)),
            ("Старт 2026-03-01", "Старт — 2 марта 2026 г.", Some(false)),
            ("Старт: 2028-02-29", "Старт 29 февраля 2028", Some(true)),
            ("Старт 2026-03-01", "Старт 29 февраля 2026", None),
            ("Старт 2026-03-01", "Старт не ранее 1 марта 2026 года", None),
            ("Старт 2026-03-01", "Старт 1 марта 2026 в 10 утра", None),
            ("Старт 2026-03-01", "Старт 1 май 2026", None),
            ("Старт 2026-03-01", "Финиш 1 марта 2026", None),
        ] {
            assert_eq!(facts::compare(claim, quote), agrees, "{quote}");
        }
    }

    #[test]
    fn markdown_lists_compare_the_value_only_with_a_plain_source_marker() {
        let url = "https://example.test/a";
        let pages = BTreeMap::from([(url.to_owned(), "Доступ: да".to_owned())]);
        let opened = pages.keys().cloned().collect();
        for (prefix, tail, compare) in [
            ("- ", "[Источник](URL)", true),
            ("* ", "[1](URL)", true),
            ("2. ", "[source](URL)", true),
            ("2) ", "<URL>", true),
            ("  - ", "URL", true),
            ("- ", "[Только для гостей](URL)", false),
            ("- ", "[Источник](URL) при продлении", false),
            ("- ", "[Источник](URL) URL", false),
            ("- ", "[Источник](URL \"условие\")", false),
            ("- ", "![Источник](URL)", false),
            ("- ", "[Источник](https://example.test/b)", false),
            ("Если ", "URL", false),
        ] {
            let line = format!("{prefix}Доступ: нет — «Доступ: да» {tail}").replace("URL", url);
            let out = render(&line, &opened, &pages);
            assert_eq!(out.contains("[Значение расходится"), compare, "{line}");
            assert!(!out.contains("[Значение совпало"));
        }
    }

    #[test]
    fn compare_a_stated_value_with_a_single_verified_quote_on_its_line() {
        let url = "https://example.test/a";
        for (claim, quote, agrees) in [
            ("Лимит 10 МБ", "Лимит 100 МБ", Some(false)),
            ("Ставка 4.50%", "Ставка 4,5%", Some(true)),
            ("Задержка: 2 с", "Задержка составляет 2000 мс.", Some(true)),
            ("Задержка: 2 с", "Задержка составляет 2010 мс.", Some(false)),
            ("Старт 01.03.2026", "Старт 2026-03-01.", Some(true)),
            ("Доступ: нет", "Доступ: да", Some(false)),
            (
                "Release version: 1.2.4",
                "Release version: 1.2.3",
                Some(false),
            ),
            ("Лимит 1 ГБ", "Лимит 1 МБ", None),
            ("Старт 01.02.2026", "Старт 02/01/2026", None),
            ("Лимит 20 МБ", "Прежний лимит 10 МБ", None),
            ("Нет лимита", "Лимит 100 МБ", None),
            ("Доступ: нет", "Доступ: нет данных", None),
        ] {
            let pages = BTreeMap::from([(url.to_owned(), quote.to_string())]);
            let result = render(
                &format!("{claim} — «{quote}» {url}"),
                &pages.keys().cloned().collect(),
                &pages,
            );
            assert_eq!(
                result.contains("[Значение расходится с цитатой]"),
                agrees == Some(false),
                "{result}"
            );
            assert_eq!(
                result.contains("[Значение совпало с цитатой]"),
                agrees == Some(true),
                "{result}"
            );
            assert!(
                result.contains("[Текст вне цитаты не проверен]"),
                "{result}"
            );
        }
        let pages = BTreeMap::from([(url.to_owned(), "Доступ: да".to_string())]);
        for line in [
            "Доступ: нет — «Доступ: нет»",
            "Доступ: нет — «Доступ: да» и «Доступ: да»",
            "[Не проверено] Доступ: нет — «Доступ: да»",
            "Доступ: нет — «Доступ: да» в прошлом году",
            "Доступ: нет — «Доступ: да» https://other.test/",
        ] {
            let result = render(
                &format!("{line} {url}"),
                &pages.keys().cloned().collect(),
                &pages,
            );
            assert!(!result.contains("[Значение"), "{result}");
        }
    }

    #[test]
    fn differences_require_one_unambiguous_value_per_source_and_matching_labels() {
        let (a, b, c) = (
            "https://example.test/a",
            "https://example.test/b",
            "https://example.test/c",
        );
        for (first, second, expected) in [
            ("Дата 2024-02-29", "Дата 29.02.2024", ""),
            ("Задержка: 2 с", "Задержка составляет 2000 мс.", ""),
            (
                "Задержка: 2 с",
                "Задержка составляет 2001 мс.",
                "разные числа",
            ),
            ("Путь: 10 км", "Путь: 10001 м в день", ""),
            ("Предел 1 ГБ", "Предел 1001 МБ", ""),
            ("Дата 2024-02-29", "Дата 01.03.2024.", "разные даты"),
            ("Дата 2025-02-29", "Дата 01.03.2025", ""),
            ("Дата 2024-02-29", "Дата 03/01/2024", ""),
            ("Дата 2024-02-29", "Срок 01.03.2024", ""),
            ("Дата 2024-02-29", "Дата 2024-03-01 10:00", ""),
            ("Доступ: да", "Доступ: Нет.", "противоположные значения"),
            ("Доступ: да", "Доступ: Да", ""),
            ("Доступ: да", "Доступ: запрещено", ""),
            ("Доступ: да", "Доступ: нет данных", ""),
            (
                "Mode: Enabled",
                "Mode: disabled",
                "противоположные значения",
            ),
            ("Mode: true", "Other: false", ""),
            (
                "Экспорт включён",
                "Экспорт отключен",
                "противоположные значения",
            ),
            (
                "SSH is enabled",
                "SSH: disabled",
                "противоположные значения",
            ),
            ("SSH is enabled", "SSH is not disabled", ""),
            ("Версия: 1.2.3", "Версия: 1.2.4", "разные версии"),
            ("Версия: v1.2.3", "Версия: 1.2.3", ""),
            ("Version: 1.2.3", "Version: 1.2.3-rc", ""),
            ("Версия: 01.2.3", "Версия: 1.2.4", ""),
            ("Адрес: 1.2.3", "Адрес: 1.2.4", ""),
            ("Version: 1.2.3", "Version: 1.2.3.4", ""),
            ("Версия: 1.2.3", "Версия: 1.2.4.0", ""),
        ] {
            let pages = BTreeMap::from([
                (a.to_owned(), first.to_owned()),
                (b.to_owned(), second.to_owned()),
            ]);
            let answer = render(
                &format!("«{first}» {a}\n«{second}» {b}"),
                &pages.keys().cloned().collect(),
                &pages,
            );
            assert!(answer.contains("Цитат сверено 2 из 2"), "{answer}");
            assert_eq!(
                answer.contains("В строках 1 и 2"),
                !expected.is_empty(),
                "{answer}"
            );
            assert!(answer.contains(expected), "{answer}");
        }
        let pages = BTreeMap::from([
            (a.to_owned(), "Доступ: да. Доступ: нет.".to_owned()),
            (b.to_owned(), "Доступ: нет.".to_owned()),
            (c.to_owned(), "Доступ: да.".to_owned()),
        ]);
        let answer = render(
            &format!("«Доступ: да» {a}\n«Доступ: нет» {b}\n«Доступ: нет» {a}#x\n«Доступ: да» {c}"),
            &pages.keys().cloned().collect(),
            &pages,
        );
        assert_eq!(
            answer.matches("противоположные значения").count(),
            1,
            "{answer}"
        );
        assert!(answer.contains("В строках 2 и 4"), "{answer}");
    }

    #[test]
    fn compare_unambiguous_decimals_without_rounding_or_guessing_units() {
        for (one, two, different) in [
            ("Ставка 10,5%", "Ставка 10.50%", false),
            ("Ставка 10,5%", "Ставка 10.51%", true),
            ("Ставка 10%", "Ставка 10,00%", false),
            ("Ставка 10%", "Ставка 10,01%", true),
            ("Цена 12,50 руб.", "Цена 13.5 руб.", true),
            ("Температура −5 °C", "Температура 5 °C", true),
            ("Температура -5 °C", "Температура −5,00 °C", false),
            ("Цена 1,000 руб.", "Цена 2,000 руб.", false),
            ("Версия 1.2", "Версия 1.3", false),
            ("Ставка 10,5%", "Ставка 10,6 кг", false),
        ] {
            let (a, b) = ("https://example.test/a", "https://example.test/b");
            let pages = BTreeMap::from([
                (a.to_owned(), one.to_string()),
                (b.to_owned(), two.to_string()),
            ]);
            let result = render(
                &format!("«{one}» {a}\n«{two}» {b}"),
                &pages.keys().cloned().collect(),
                &pages,
            );
            assert!(result.contains("Цитат сверено 2 из 2"), "{result}");
            assert_eq!(result.contains("разные числа"), different, "{result}");
        }
    }

    #[test]
    fn no_numeric_comparison_across_units_unverified_quotes_or_same_page() {
        let a = "https://example.test/a";
        let b = "https://example.test/b";
        let pages = BTreeMap::from([
            (a.to_owned(), "Предел 10 МБ. Предел 20 МБ.".into()),
            (
                b.to_owned(),
                "Предел 10 МБ. Предел 20 ГБ. Предел 30 МБ.".into(),
            ),
        ]);
        let opened = pages.keys().cloned().collect();
        let result = render(
            &format!(
                "{a}\n«Предел 10 МБ» {a}\n«Предел 20 МБ» {a}#x\n«Предел 20 ГБ» {b}\n«Предел 10 МБ» {b}\n«Предел 90 МБ» {b}\n[Не проверено] «Предел 30 МБ» {b}\n«Предел 30 МБ» и «ложь» {b}"
            ),
            &opened,
            &pages,
        );
        assert!(result.starts_with(a));
        assert!(!result.contains("разные числа"), "{result}");
        for text in [
            "Версия 2.3",
            "Цена 10,30",
            "−5 градусов",
            "10–30 дней",
            "2026-03-01",
            "5",
            "IPv6",
        ] {
            assert!(quantity(text).is_none(), "{text}");
        }
        assert_eq!(quantity("Скидка 20%"), Some((("Скидка ", "%"), 2000)));
    }

    #[test]
    fn header_error_and_different_page_are_not_evidence() {
        let mut r = json!({"outcome":"ok","value":{"is_error":false,"content":"[web]\nurl: https://example.test/a\nstatus: 200\ntitle: ignored\n\nBody"}});
        assert_eq!(
            page_body(&r, "https://example.test/a", Some(200)),
            Some(("Body", false))
        );
        assert_eq!(page_body(&r, "https://example.test/b", Some(200)), None);
        assert_eq!(page_body(&r, "https://example.test/a", Some(201)), None);
        assert_eq!(page_body(&r, "https://example.test/a", None), None);
        r["value"]["is_error"] = json!(true);
        assert_eq!(page_body(&r, "https://example.test/a", Some(200)), None);
    }

    #[test]
    fn link_labels_and_code_are_visible_but_metadata_is_not() {
        let text = visible_text(
            "Returns a [`Handle`](target.html \"internal note\") for it.\nNext **sentence**.\n\nFinal ![private alt](image.png) example.",
        );
        for yes in [
            "Returns a Handle for it.",
            "Returns a `Handle` for it.",
            "it. Next sentence.",
        ] {
            assert!(text.contains(yes), "{yes}");
        }
        for no in [
            "target.html",
            "internal note",
            "private alt",
            "image.png",
            "sentence. Final",
            "Final example",
            "returns a Handle",
        ] {
            assert!(!text.contains(no), "{no}");
        }
    }

    #[test]
    fn keep_code_and_plain_text_literal_and_never_join_table_cells() {
        let text = visible_text("A | B\n---|---\nwrong | statement\n\n```\n[code](example)\n```");
        assert!(!text.contains("wrong statement"));
        assert!(!visible_text("Cost ~~old price~~ new").contains("old price"));
        assert!(text.contains("[code](example)"));
        let r = json!({"outcome":"ok","value":{"is_error":false,"content":"url: https://example.test/\nstatus: 200\ntype: text/plain\n\nSee [this](item)."}});
        assert_eq!(
            page_body(&r, "https://example.test/", Some(200)),
            Some(("See [this](item).", false))
        );
    }
}
