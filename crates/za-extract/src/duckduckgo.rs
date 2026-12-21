//! DuckDuckGo Lite. Разбор только в подпроцессе, под тем же стражем DOM, что и HTML.
//! Декодирование атрибутов и текстовых сущностей выполняет html5ever.
use markup5ever_rcdom::{Handle, NodeData};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Row {
    pub href: String,
    pub title: String,
    pub snippet: String,
}

fn text(root: &Handle) -> String {
    let mut stack = vec![root.clone()];
    let mut out = String::new();
    while let Some(node) = stack.pop() {
        match &node.data {
            NodeData::Text { contents } => out.push_str(&contents.borrow()),
            NodeData::Element { name, .. } if crate::html::SKIPPED_TAGS.contains(&&*name.local) => {
                continue;
            }
            _ => {}
        }
        if out.len() >= 4096 {
            out.truncate(out.floor_char_boundary(4096));
            break;
        }
        stack.extend(node.children.borrow().iter().rev().cloned());
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Строки идут в порядке выдачи. Описание лежит в следующей строке таблицы.
/// Пропускать рекламу нужно вместе с её описанием.
pub fn rows(html: &str) -> Result<Vec<Row>, &'static str> {
    if html.len() > crate::HTML_MAX_BYTES || crate::attrs::attr_check(html).is_err() {
        return Err("DuckDuckGo page too large or complex");
    }
    let root = crate::guard::guarded_parse(html).map_err(|_| "DuckDuckGo page too complex")?;
    // Drop последнего Rc корня у rcdom очищает детей даже у узлов в стеке.
    let mut stack = vec![root.clone()];
    let mut rows: Vec<Row> = Vec::new();
    let mut empty = false;
    let mut wants_snippet = false;
    while let Some(node) = stack.pop() {
        if let NodeData::Element { name, attrs, .. } = &node.data {
            let tag = &*name.local;
            if crate::html::SKIPPED_TAGS.contains(&tag) {
                continue;
            }
            let attrs = attrs.borrow();
            let attr = |key: &str| {
                attrs
                    .iter()
                    .find(|a| &*a.name.local == key)
                    .map_or("", |a| &*a.value)
            };
            let has = |key: &str| attr("class").split_ascii_whitespace().any(|c| c == key);
            if attr("id") == "challenge-form" || has("anomaly-modal") {
                return Err("DuckDuckGo requires human verification (CAPTCHA)");
            }
            if has("no-results") || has("no-results__message") {
                empty = true;
            }
            if tag == "a" && has("result-link") {
                let href = attr("href");
                wants_snippet = !href.is_empty()
                    && href.len() <= 8192
                    && !has("result-sponsored")
                    && rows.len() < 40;
                if wants_snippet {
                    rows.push(Row {
                        href: href.into(),
                        title: text(&node),
                        snippet: String::new(),
                    });
                }
                continue;
            }
            if tag == "td" && has("result-snippet") {
                if wants_snippet && let Some(row) = rows.last_mut() {
                    row.snippet = text(&node);
                }
                wants_snippet = false;
                continue;
            }
        }
        stack.extend(node.children.borrow().iter().rev().cloned());
    }
    if rows.is_empty() && !empty {
        return Err("unrecognized DuckDuckGo Lite response");
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_lite_table() {
        let html = r#"<table><tr><td><a href='//duckduckgo.com/l/?uddg=A&amp;rut=B' class='result-link'>Тест <b>Rust</b> &amp; C</a></td></tr>
        <tr><td class='result-snippet'> First <script>bad</script> <b>line</b> </td></tr>
        <tr><td><a class='result-link result-sponsored' href='https://ad.test/'>ad</a></td></tr>
        <tr><td class='result-snippet'>advert</td></tr></table>"#;
        let found = rows(html).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].href, "//duckduckgo.com/l/?uddg=A&rut=B");
        assert_eq!(found[0].title, "Тест Rust & C");
        assert_eq!(found[0].snippet, "First line");
    }

    #[test]
    fn empty_is_not_a_challenge_or_broken_response() {
        assert!(
            rows("<div class='no-results'>Nothing</div>")
                .unwrap()
                .is_empty()
        );
        assert!(
            rows("<form id='challenge-form'></form>")
                .unwrap_err()
                .contains("CAPTCHA")
        );
        assert!(rows("<div>unknown</div>").is_err());
    }
}
