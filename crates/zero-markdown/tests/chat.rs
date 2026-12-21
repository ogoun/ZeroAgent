use zero_markdown::chat::render_html;

#[test]
fn captioned_lists_resume_without_blank_lines() {
    let src = "**Подготовка**\n1. один\n2. два\n3. три\n4. четыре\n\n**На каждую главу**\n5. **План**\n6. текст\n7. текст\n8. текст\n9. текст\n10. текст\n\n**Сборка**  \n11. **Выход**\n\nКонец.";
    for input in [src.to_owned(), src.replace('\n', "\r\n")] {
        let html = render_html(&input);
        assert_eq!(html.matches("<ol").count(), 3, "{html}");
        assert_eq!(html.matches("<li>").count(), 11, "{html}");
        for marker in [
            "<ol start=\"5\">",
            "<ol start=\"11\">",
            "<p><strong>Сборка</strong></p>",
        ] {
            assert!(html.contains(marker), "{html}");
        }
    }
    assert!(render_html("**Этап**:\n8) **Проверка**").contains("start=\"8\""));
    assert!(render_html("4. начало\n\n**Этап**\n5. продолжение").contains("start=\"5\""));
}

#[test]
fn keep_literal_numbers_and_escaped_markers() {
    for src in [
        "Текст\n5. **Имя**",
        "**Дата**\n2026. События года",
        "**Цена**\n5.25",
        "**Шаги**\n5\\. **текст**",
        "**Шаги**\n5.",
        "**Шаги**\n    5. **Пример**",
        "`**Этап**\n5. **Пример**`",
        "```md\n**Этап**\n5. **Пример**\n```",
        "> **Этап**\n> 5. **Проверка**",
    ] {
        let html = render_html(src);
        assert!(!html.contains("<ol"), "{src} -> {html}");
        if src.contains("    5.") {
            assert!(!html.contains("<pre>"), "{html}");
        }
    }
}

#[test]
fn gfm_and_streaming_fragments() {
    let source = "# Заголовок\n\n**текст** и `code`\n\n- [x] шаг\n\n| X | Y |\n|---|---|\n| 1 | 2 |\n\n> цитата\n\n```rust\nlet a = 1 < 2;\n```";
    let html = render_html(source);
    for marker in [
        "<h1>",
        "<strong>текст</strong>",
        "<code>code</code>",
        "disabled",
        "<table>",
        "<blockquote>",
        "hl-",
        "&lt;",
    ] {
        assert!(html.contains(marker), "missing {marker}: {html}");
    }
    assert!(render_html("**не завершено").contains("не завершено"));
    assert!(render_html("**уже завершено**").contains("<strong>уже завершено</strong>"));
    assert!(render_html("```\n2 < 3").contains("2 &lt; 3"));
}

#[test]
fn excessive_input_falls_back_to_plain_text() {
    assert!(render_html(&"x".repeat(262145)).is_empty());
    assert!(render_html(&format!("{}x", "> ".repeat(150))).is_empty());
    assert!(render_html(&"- x\n".repeat(12000)).is_empty());
}

#[test]
fn untrusted_content_cannot_embed_resources_or_navigate_the_app() {
    let src = r#"<script>alert(1)</script>

![описание](https://img.example/pixel) ![local](/api/events)
[web](https://example.org/doc) [relative](/api/pair) [file](file:///a) [editor](vscode://file/x)
[credentials](https://user@example.com/) [host](//example.com) [bad](javascript:alert)
<iframe src="/api/tree"></iframe>
"#;
    let html = render_html(src);
    assert_eq!(html.matches(" href=").count(), 1, "{html}");
    assert!(html.contains("href=\"https://example.org/doc\""));
    assert!(html.contains("noopener noreferrer"));
    assert!(html.contains("описание"));
    assert!(!html.contains("img.example/pixel"));
    for tag in ["<img", "<iframe", "<script", "<style", "<form", "<object"] {
        assert!(!html.contains(tag), "{html}");
    }
}
