//! Runtime provenance for file hints in the current request history.
//! Previous requests and snapshots retain their original immutable blobs.
use super::{Conversation, HistoryError, Part, Role};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileHints {
    blocks: BTreeMap<usize, Block>,
    stale: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Block {
    range: Range<usize>,
    hash: String,
}

fn fingerprint(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

impl FileHints {
    pub(crate) fn remap(&mut self, positions: &[Option<usize>]) {
        self.blocks = std::mem::take(&mut self.blocks)
            .into_iter()
            .filter_map(|(i, b)| Some((positions.get(i).copied().flatten()?, b)))
            .collect();
    }

    pub(crate) fn invalidate(&mut self, id: &str) {
        self.stale.insert(id.to_owned());
    }

    pub(crate) fn invalidated(&self) -> usize {
        self.stale.len()
    }

    pub(crate) fn stale(&self, id: &str) -> bool {
        self.stale.contains(id)
    }

    // Only formats emitted by the file index and recall. Never drop a
    // rule, a user instruction or an unrelated title mentioning the id.
    fn rewrite(&self, message: &mut String, range: &mut Range<usize>) -> bool {
        if self.stale.is_empty() {
            return false;
        }
        let Some(block) = message.get(range.clone()) else {
            return false;
        };
        let mut edits = Vec::new();
        let mut start = range.start;
        for line in block.split_inclusive('\n') {
            let raw = line.trim_end();
            let id = raw
                .split_once(' ')
                .and_then(|(id, rest)| {
                    (rest.starts_with("[file] ")
                        || rest == "[read matches indexed file version only]")
                        .then_some(id)
                })
                .or_else(|| {
                    raw.strip_prefix("ZeroAIMemory: ")?
                        .rsplit_once("] ")
                        .map(|(_, id)| id)
                });
            if let Some(id) = id.filter(|id| self.stale(id)) {
                edits.push((
                    start..start + raw.len(),
                    format!("{id} [stale file reference]"),
                ));
            } else if raw.trim_start().starts_with("записано: ")
                || raw.trim_start().starts_with("задачи: ")
                || raw.contains("; записано: ")
            {
                for span in za_core::memory::stale_title_ranges(raw, |id| self.stale(id)) {
                    edits.push((
                        start + span.start..start + span.end,
                        " [stale file reference]".to_owned(),
                    ));
                }
            }
            start += line.len();
        }
        let changed = !edits.is_empty();
        for (span, warning) in edits.into_iter().rev() {
            range.end = range.end - span.len() + warning.len();
            message.replace_range(span, &warning);
        }
        changed
    }
}

impl Conversation {
    /// Only the runtime can register the exact byte range that it generated.
    pub(crate) fn push_with_hint(
        &mut self,
        mut text: String,
        mut range: Range<usize>,
        hints: &mut Option<FileHints>,
    ) -> Result<(), HistoryError> {
        if let Some(hints) = hints
            && let Some(data) = text.get(range.clone())
            && !za_core::memory::refs_in(data).is_empty()
        {
            hints.rewrite(&mut text, &mut range);
            hints.blocks.insert(
                self.msgs.len(),
                Block {
                    range,
                    hash: fingerprint(&text),
                },
            );
        }
        self.push_user(text)
    }

    /// Rebase only registered messages before the next persist. An index
    /// alone cannot identify a message after context compaction or resume.
    pub(crate) fn recheck_hints(&mut self, hints: &mut FileHints) {
        let blocks = std::mem::take(&mut hints.blocks);
        for (i, mut block) in blocks {
            let Some(message) = self.msgs.get_mut(i) else {
                continue;
            };
            let [Part::Text(text)] = message.parts.as_mut_slice() else {
                continue;
            };
            if message.role != Role::User || fingerprint(text) != block.hash {
                continue;
            }
            if hints.rewrite(text, &mut block.range) {
                block.hash = fingerprint(text);
                self.refs[i] = None;
            }
            hints.blocks.insert(i, block);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "i:01MA2FN2G7EEYTT67VQ2MEXCFQ";
    fn text(conv: &Conversation, i: usize) -> &str {
        match &conv.messages()[i].parts[0] {
            Part::Text(body) => body.as_str(),
            _ => panic!("user text"),
        }
    }

    #[test]
    fn only_attributed_lines_change_even_after_round_trip() {
        let mut conv = Conversation::default();
        let mut map = Some(FileHints::default());
        let title = format!("{ID} [file] файл — старое");
        let body = format!(
            "<memory>\n{title}\n{ID} [read matches indexed file version only]\n\
             ZeroAIMemory: old [discovery] {ID}\nkeep {ID}\n\
             i:01MA2FN2G7EEYTT67VQ2MEXCFR [file] other\n  записано: {ID} «пакет «v1» старое» (discovery) · i:01MA2FN2G7EEYTT67VQ2MEXCFR «другое»\n</memory>"
        );
        let user = format!("{title}\n{body}");
        let msg = format!("{user}\n{body}\n{user}");
        let start = user.len() + 1;
        conv.push_with_hint(msg.clone(), start..start + body.len(), &mut map)
            .unwrap();
        conv.push_user(msg.clone()).unwrap();
        let mut hints: FileHints =
            serde_json::from_value(serde_json::to_value(map.unwrap()).unwrap()).unwrap();
        let before = conv.clone();
        hints.invalidate(ID);
        conv.recheck_hints(&mut hints);
        assert_eq!(text(&before, 0), msg);
        assert_eq!(text(&conv, 1), msg);
        let rewritten = text(&conv, 0)
            .strip_prefix(&user)
            .unwrap()
            .strip_suffix(&user)
            .unwrap();
        assert_eq!(rewritten.matches("[stale file reference]").count(), 4);
        assert!(rewritten.contains("«другое»") && !rewritten.contains("«v1»"));
        assert!(rewritten.contains("keep ") && rewritten.contains("[file] other"));
        assert!(!rewritten.contains("matches indexed") && !rewritten.contains("старое"));
        let stable = conv.clone();
        conv.recheck_hints(&mut hints);
        assert_eq!(conv, stable);
        let mut map = Some(hints);
        conv.push_with_hint(body.clone(), 0..body.len(), &mut map)
            .unwrap();
        assert!(!text(&conv, 2).contains("matches indexed"));
    }

    #[test]
    fn changed_message_at_same_index_is_never_rewritten() {
        let mut map = Some(FileHints::default());
        let record = format!("{ID} [file] an entry");
        Conversation::default()
            .push_with_hint(record.clone(), 0..record.len(), &mut map)
            .unwrap();
        let mut hints = map.unwrap();
        hints.invalidate(ID);
        let new_text = format!("{record} with subsequent user text");
        let mut conv = Conversation::default();
        conv.push_user(new_text.clone()).unwrap();
        conv.recheck_hints(&mut hints);
        assert_eq!(text(&conv, 0), new_text);
        assert!(hints.blocks.is_empty());
    }
}
