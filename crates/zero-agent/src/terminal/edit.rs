//! Editing is independent of terminal I/O and of the agent's conversation history.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default, Clone)]
pub(super) struct Draft {
    pub text: String,
    pub cursor: usize,
}

impl Draft {
    fn before(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }
    fn after(&self) -> usize {
        self.text[self.cursor..]
            .graphemes(true)
            .next()
            .map_or(self.cursor, |s| self.cursor + s.len())
    }
    fn line_start(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1)
    }
    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |i| self.cursor + i)
    }
    fn erase(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        self.cursor = from;
    }
    pub fn insert(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
        // Combining marks and ZWJ sequences may join an existing right neighbour.
        if self.cursor < self.text.len() {
            self.cursor = self
                .text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .find(|i| *i >= self.cursor)
                .unwrap_or(self.text.len());
        }
    }
    fn vertical(&mut self, up: bool) -> bool {
        let start = self.line_start();
        let col = self.text[start..self.cursor].width();
        let target = if up {
            if start == 0 {
                return false;
            }
            self.text[..start - 1].rfind('\n').map_or(0, |i| i + 1)
        } else {
            let end = self.line_end();
            if end == self.text.len() {
                return false;
            }
            end + 1
        };
        self.cursor = target;
        let mut width = 0;
        for g in self.text[target..].graphemes(true) {
            if g == "\n" || width + g.width() > col {
                break;
            }
            width += g.width();
            self.cursor += g.len();
        }
        true
    }
    fn key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Left => self.cursor = self.before(),
            KeyCode::Right => self.cursor = self.after(),
            KeyCode::Home => self.cursor = self.line_start(),
            KeyCode::End => self.cursor = self.line_end(),
            KeyCode::Char('a') if ctrl => self.cursor = self.line_start(),
            KeyCode::Char('e') if ctrl => self.cursor = self.line_end(),
            KeyCode::Char('u') if ctrl => self.erase(self.line_start(), self.cursor),
            KeyCode::Char('k') if ctrl => self.erase(self.cursor, self.line_end()),
            KeyCode::Char('w') if ctrl => {
                let before = self.text[..self.cursor].trim_end();
                let start = before.trim_end_matches(|c: char| !c.is_whitespace()).len();
                self.erase(start, self.cursor);
            }
            KeyCode::Backspace => self.erase(self.before(), self.cursor),
            KeyCode::Delete => self.erase(self.cursor, self.after()),
            KeyCode::Char('j') if ctrl => self.insert("\n"),
            KeyCode::Enter => self.insert("\n"),
            KeyCode::Char(c)
                if !ctrl && !c.is_control() && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.insert(&c.to_string())
            }
            _ => {}
        }
    }
}

#[derive(Default)]
pub(super) struct Editor {
    pub draft: Draft,
    history: std::collections::VecDeque<String>,
    selected: Option<usize>,
    restore: Option<Draft>,
    search: Option<String>,
    completion: Option<(Draft, usize)>,
}

fn commands(prefix: &str) -> Vec<&'static str> {
    if !prefix.starts_with('/') || prefix.contains(char::is_whitespace) {
        return Vec::new();
    }
    let mut names: Vec<_> = crate::interactive::HELP
        .lines()
        .filter_map(|s| s.split_whitespace().next())
        .chain(["/help"])
        .filter(|s| s.starts_with(prefix))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}
impl Editor {
    pub fn choices(&self) -> Vec<&'static str> {
        if self.search.is_some() || self.draft.cursor != self.draft.text.len() {
            return Vec::new();
        }
        let prefix = self.completion.as_ref().map_or(&self.draft, |(d, _)| d);
        commands(&prefix.text)
    }
    pub fn complete(&mut self) {
        let options = self.choices();
        if options.is_empty() {
            return;
        }
        let (initial, n) = self
            .completion
            .take()
            .unwrap_or_else(|| (self.draft.clone(), 0));
        self.reset();
        let command = options[n % options.len()];
        self.draft = Draft {
            text: command.to_owned(),
            cursor: command.len(),
        };
        self.completion = Some((initial, n + 1));
    }
    pub fn record(&mut self, text: &str) {
        // Never recall form answers, commands (including setup), or a raw attachment.
        if text.is_empty()
            || text.starts_with(['/', '@'])
            || text.len() > 16384
            || self.history.back().is_some_and(|last| last == text)
        {
            return;
        }
        if self.history.len() >= 200 {
            self.history.pop_front();
        }
        self.history.push_back(text.to_owned());
    }
    pub fn take(&mut self) -> String {
        self.reset();
        std::mem::take(&mut self.draft).text
    }
    fn reset(&mut self) {
        self.selected = None;
        self.restore = None;
        self.search = None;
        self.completion = None;
    }
    fn cancel(&mut self) {
        self.draft = self
            .completion
            .take()
            .map(|(d, _)| d)
            .or_else(|| self.restore.take())
            .unwrap_or_default();
        self.reset();
    }
    fn select(&mut self, i: usize) {
        let Some(text) = self.history.get(i) else {
            self.cancel();
            return;
        };
        self.restore.get_or_insert_with(|| self.draft.clone());
        self.draft = Draft {
            text: text.clone(),
            cursor: text.len(),
        };
        self.selected = Some(i);
    }
    pub fn searching(&self) -> Option<&str> {
        self.search.as_deref()
    }
    fn find(&mut self, again: bool) {
        let limit = if again {
            self.selected.unwrap_or(self.history.len())
        } else {
            self.history.len()
        };
        let query = self.search.as_deref().unwrap_or_default().to_lowercase();
        if let Some(i) = (0..limit)
            .rev()
            .find(|&i| self.history[i].to_lowercase().contains(&query))
        {
            self.select(i);
        } else if !again {
            self.selected = None;
            self.draft = Draft::default();
        }
    }
    pub fn insert(&mut self, text: &str) {
        if let Some(q) = &mut self.search {
            q.push_str(text);
            self.find(false);
        } else {
            self.reset();
            self.draft.insert(text);
        }
    }
    pub fn key(&mut self, k: KeyEvent, allow_history: bool) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if k.code == KeyCode::Esc {
            self.cancel();
            return;
        }
        if allow_history && ctrl && k.code == KeyCode::Char('r') {
            self.completion = None;
            self.restore.get_or_insert_with(|| self.draft.clone());
            self.search.get_or_insert_default();
            self.find(true);
            return;
        }
        if let Some(q) = &mut self.search {
            match k.code {
                KeyCode::Enter => {
                    if self.selected.is_none() {
                        self.cancel()
                    } else {
                        self.reset()
                    }
                    return;
                }
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Char(c) if !ctrl && !c.is_control() => q.push(c),
                _ => return,
            }
            self.find(false);
            return;
        }
        if matches!(k.code, KeyCode::Up | KeyCode::Down) && k.modifiers.is_empty() {
            let up = k.code == KeyCode::Up;
            if self.draft.vertical(up) || !allow_history {
                return;
            }
            if self.selected.is_none() && (!self.draft.text.is_empty() || !up) {
                return;
            }
            let i = self.selected.unwrap_or(self.history.len());
            self.select(if up { i.saturating_sub(1) } else { i + 1 });
            return;
        }
        let cursor = self.draft.cursor;
        let len = self.draft.text.len();
        self.draft.key(k);
        if len != self.draft.text.len() || cursor != self.draft.cursor {
            self.reset()
        }
    }
}
