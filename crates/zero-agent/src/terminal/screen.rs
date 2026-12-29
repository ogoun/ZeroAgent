use super::edit::Draft;
use crossterm::{
    cursor::{Hide, MoveDown, MoveToColumn, MoveUp, Show},
    queue,
    style::{Attribute, SetAttribute},
    terminal::{Clear, ClearType},
};
use std::io::{self, Write};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(super) struct Screen {
    above: u16,
    height: u16,
    tail: String,
}

pub(super) fn clean(s: &str) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

// Keep a width in reserve at the right edge to avoid implicit terminal wrapping.
fn layout(d: &Draft, width: usize) -> (Vec<String>, usize, usize) {
    let mut rows = vec![String::new()];
    let mut x = 0;
    let mut at = None;
    for (offset, g) in d.text.grapheme_indices(true) {
        let s = if g == "\t" { "  " } else { g };
        let w = s.width();
        if g != "\n" && x + w > width {
            rows.push(String::new());
            x = 0;
        }
        if offset == d.cursor {
            at = Some((rows.len() - 1, x))
        }
        if g == "\n" {
            rows.push(String::new());
            x = 0;
        } else {
            rows.last_mut().unwrap().push_str(s);
            x += w;
        }
    }
    let (row, col) = at.unwrap_or((rows.len() - 1, x));
    (rows, row, col)
}
fn clip(s: &str, width: usize) -> &str {
    let mut left = width;
    for (i, g) in s.grapheme_indices(true) {
        if g == "\n" || g.width() > left {
            return &s[..i];
        }
        left -= g.width();
    }
    s
}
impl Screen {
    fn clear(&mut self, out: &mut impl Write) -> io::Result<()> {
        if self.height != 0 {
            queue!(out, MoveToColumn(0))?;
            if self.above != 0 {
                queue!(out, MoveUp(self.above))?
            }
            // Only erase rows occupied by the previous frame. Clearing the
            // entire viewport below the cursor is very costly over ConPTY.
            queue!(out, Clear(ClearType::CurrentLine))?;
            for _ in 1..self.height {
                queue!(out, MoveDown(1), Clear(ClearType::CurrentLine))?;
            }
            if self.height > 1 {
                queue!(out, MoveUp(self.height - 1))?;
            }
            self.height = 0;
            self.above = 0;
        }
        Ok(())
    }
    pub fn write(&mut self, out: &mut impl Write, s: &str, delta: bool) -> io::Result<()> {
        if !delta && !self.tail.is_empty() {
            self.tail.push('\n');
        }
        self.tail.push_str(&clean(s));
        if delta && !s.contains('\n') {
            return Ok(());
        }
        if !delta {
            self.tail.push('\n');
        }
        if let Some(end) = self.tail.rfind('\n') {
            self.clear(out)?;
            let chunk: String = self.tail.drain(..=end).collect();
            write!(out, "{}", chunk.replace('\n', "\r\n"))?;
        }
        Ok(())
    }
    pub fn paint(
        &mut self,
        out: &mut impl Write,
        label: &str,
        d: &Draft,
        alert: bool,
    ) -> io::Result<()> {
        let (cols, lines) = crossterm::terminal::size()?;
        let width = (cols as usize).saturating_sub(1);
        if width < 6 || lines < 4 {
            return Ok(());
        }
        let (rows, row, col) = layout(d, width - 3);
        let count = (lines as usize / 2).clamp(1, 8).min(rows.len());
        let start = (row + 1).saturating_sub(count);
        let below = count - 1 - (row - start);
        let mut above = row - start;
        queue!(out, Hide)?;
        self.clear(out)?;
        if !self.tail.is_empty() {
            // The committed lines have already scrolled into the terminal.
            let (tail, _, _) = layout(
                &Draft {
                    text: self.tail.clone(),
                    cursor: self.tail.len(),
                },
                width,
            );
            for s in tail
                .iter()
                .rev()
                .take((lines as usize).saturating_sub(count + 2).min(6))
                .rev()
            {
                write!(out, "{s}\r\n")?;
                above += 1;
            }
        }
        if !label.is_empty() {
            queue!(
                out,
                SetAttribute(if alert {
                    Attribute::Reverse
                } else {
                    Attribute::Bold
                })
            )?;
            write!(out, "{}", clip(label, width))?;
            queue!(out, SetAttribute(Attribute::Reset))?;
            write!(out, "\r\n")?;
            above += 1;
        }
        for (i, s) in rows[start..start + count].iter().enumerate() {
            if i > 0 {
                write!(out, "\r\n")?
            }
            write!(out, "{}{}", if i == 0 { "> " } else { "  " }, s)?;
        }
        if below > 0 {
            queue!(out, MoveUp(below as u16))?
        }
        queue!(out, MoveToColumn(col as u16 + 2), Show)?;
        self.height = (above + 1 + below) as u16;
        self.above = above as u16;
        out.flush()
    }
    pub fn finish(&mut self, out: &mut impl Write) -> io::Result<()> {
        self.clear(out)?;
        if !self.tail.is_empty() {
            write!(out, "{}\r\n", self.tail)?
        }
        queue!(out, Show, SetAttribute(Attribute::Reset))?;
        out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_stream_and_notification_do_not_share_a_line() {
        let mut screen = Screen::default();
        let mut out = Vec::new();
        screen.write(&mut out, "фраг", true).unwrap();
        screen.write(&mut out, "мент", true).unwrap();
        screen.write(&mut out, "queued", false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "фрагмент\r\nqueued\r\n");
    }
    #[test]
    fn cursor_tracks_display_cells_and_preserves_input() {
        let text = "а界\u{301}б\nв\tг".to_owned();
        let draft = Draft {
            cursor: "а界\u{301}".len(),
            text,
        };
        let (rows, y, x) = layout(&draft, 3);
        assert_eq!(rows, ["а界\u{301}", "б", "в  ", "г"]);
        assert_eq!((y, x), (1, 0));
        assert_eq!(clean("\x1b]52;bad\x07\r\nx"), "]52;bad\nx");
    }
}
