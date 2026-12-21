//! Isolated chat answers. No remote embeds, report handlers or document routes.
use std::borrow::Cow;
use std::sync::LazyLock;

use ammonia::{Builder, UrlRelative};
use comrak::{Arena, nodes::NodeValue};

use crate::options::comrak_options;
use crate::render::{LinkTarget, NoResolve, parse_for_display, render_tree};
use crate::sanitize::{builder, filter};

static CHAT: LazyLock<Builder<'static>> = LazyLock::new(|| {
    let mut b = builder(&["http", "https"], chat_attribute, &[]);
    b.rm_tags(&["img", "audio", "video"])
        .url_relative(UrlRelative::Deny);
    b
});

fn web_link(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && !host.is_empty()
        && !host.contains('@')
        && !url.contains('\\')
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || invisible(c))
}

fn invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn chat_attribute<'a>(tag: &str, attr: &str, value: &'a str) -> Option<Cow<'a, str>> {
    match attr {
        "src" | "id" | "download" | "data-target" | "data-sourcepos" => None,
        "href" if tag != "a" || !web_link(value) => None,
        _ => filter(tag, attr, value, invisible),
    }
}

/// Render a complete answer or the current streaming prefix as a sanitized fragment.
/// An empty result tells the caller to keep the original plain text.
pub fn render_html(src: &str) -> String {
    if src.len() > 256 * 1024 {
        return String::new();
    }
    let arena = Arena::new();
    let mut options = comrak_options();
    options.extension.front_matter_delimiter = None;
    options.render.sourcepos = false;
    options.render.escape = true;
    let root = parse_for_display(&arena, src, &options);
    // Bound the tree before highlighting or formatting deeply nested quotes/lists.
    for (index, node) in root.descendants().enumerate() {
        if index >= 32768 || node.ancestors().nth(128).is_some() {
            return String::new();
        }
        let mut data = node.data.borrow_mut();
        if matches!(data.value, NodeValue::Image(_)) {
            // Keep the description, never request the image.
            data.value = NodeValue::Emph;
        }
    }
    render_tree(
        &arena,
        root,
        &options,
        &NoResolve,
        Some(|url| {
            if web_link(url) {
                LinkTarget::External
            } else {
                LinkTarget::Blocked
            }
        }),
        &CHAT,
    )
    .0
}
