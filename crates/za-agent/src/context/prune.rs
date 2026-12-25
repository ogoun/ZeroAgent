//! Удаление старых результатов инструментов (CTX-008, шаг 2; R1-B2 D45).
//!
//! Результаты активных скиллов (`keep` — `call_id` вызовов `activate_skill`, R1-C2 D118)
//! не трогаются никогда: текст скилла должен оставаться в контексте, пока он активен.
//!
//! Прочие результаты старше последних `keep_turns` ходов и длиннее `min_bytes` заменяются
//! строкой `[result removed to save context; full text: <путь spill>]`. Текст результата
//! всегда пишется в файл из истории (он уже экранирован): у выгруженного результата
//! (D44) это голова, хвост и настоящий указатель на полный файл, поэтому ничего не
//! теряется. Указатель внутри текста не разбирается — текст недоверенный (Ruling I-1
//! ревью задачи 2). Имя файла — по содержимому, `{run}-{blake3[..16]}.txt` (Ruling
//! I-2). Запись на границе — вне эффекта, исключение D30: имя и содержимое
//! детерминированы историей, запись идемпотентна, поэтому реплей границы даёт ту же
//! историю; файловая система на текст новой истории не влияет.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;

use za_llm::{Part, Role};
use za_protocol::RunId;

use super::spill::{SEARCH, content_name, cut, spill_path, write_spill};
use crate::conversation::Conversation;

/// Сколько последних ходов защищено от полной замены ссылкой (D45).
const PRUNE_KEEP_TURNS: usize = 4;
/// Результат длиннее стольких байт удаляется (D45).
const PRUNE_MIN_BYTES: usize = 1024;

/// Текст на месте удалённого результата (D45, D23: уходит модели — по-английски).
/// Вызов, которому отвечает результат, модель видит по `call_id` самого результата.
fn removed(path: &str) -> String {
    format!("[result removed to save context; full text: {path}]")
}

/// D45. Возвращает новую историю и число заменённых; текст каждого заменённого
/// результата — в `{run}-{blake3(content)[..16]}.txt`. Исходная история не меняется;
/// результаты последнего хода и результаты вызовов из `keep` (активные скиллы, D118) не
/// трогаются при любом `keep_turns`. Ошибка — ввод-вывод файла выгрузки (первая; тогда
/// история не меняется) или нарушенный инвариант истории (`InvalidData`).
pub fn prune(
    conv: &Conversation,
    run: RunId,
    project_dir: &Path,
    keep_turns: usize,
    min_bytes: usize,
    keep: &BTreeSet<String>,
) -> io::Result<(Conversation, usize)> {
    rewrite(
        conv,
        run,
        project_dir,
        keep_turns,
        min_bytes,
        keep,
        Options {
            previews: false,
            keep_answers: true,
        },
    )
    .map(|(history, count, _)| (history, count))
}

/// В коротком окне перед сжатием можно оставить выдержки из уже показанных
/// чтений. Текущий ход, другие инструменты и результаты с ошибкой целиком
/// остаются в пределах обычной защиты последних четырёх ходов.
pub(crate) fn prune_boundary(
    conv: &Conversation,
    run: RunId,
    project_dir: &Path,
    keep: &BTreeSet<String>,
    previews: bool,
    keep_answers: bool,
) -> io::Result<(Conversation, usize, usize)> {
    rewrite(
        conv,
        run,
        project_dir,
        PRUNE_KEEP_TURNS,
        PRUNE_MIN_BYTES,
        keep,
        Options {
            previews,
            keep_answers,
        },
    )
}

/// Длина непрерывной серии чтений. Идентификаторы вызовов могут повторяться
/// между ходами, поэтому границу считаем по ответам, без поиска по call_id.
fn consecutive_reads(conv: &Conversation) -> usize {
    let mut count = 0;
    for msg in conv.messages().iter().rev() {
        match msg.role {
            Role::User => break,
            Role::System => (),
            Role::Tool => {
                if msg
                    .parts
                    .iter()
                    .any(|p| matches!(p, Part::ToolResult { is_error: true, .. }))
                {
                    break;
                }
            }
            Role::Assistant => {
                let mut read = false;
                for part in &msg.parts {
                    if let Part::ToolCall(call) = part {
                        if call.name != "read" {
                            return count;
                        }
                        read = true;
                    }
                }
                if !read {
                    break;
                }
                count += 1;
                if count == PRUNE_KEEP_TURNS {
                    break;
                }
            }
        }
    }
    count
}

/// Потенциальные замены до дополнительной обработки недавних чтений.
/// Результаты считаются по сообщениям без создания файлов выгрузки.
pub(crate) fn prune_candidates(
    conv: &Conversation,
    keep: &BTreeSet<String>,
    keep_answers: bool,
) -> (usize, usize) {
    let answers = answer_calls(conv, keep_answers);
    let mut remaining = conv
        .messages()
        .iter()
        .filter(|m| m.role == Role::Assistant)
        .count();
    let turns = remaining;
    let mut candidates = (0, 0);
    for msg in conv.messages() {
        if msg.role == Role::Assistant {
            remaining = remaining.saturating_sub(1);
        }
        if remaining < PRUNE_KEEP_TURNS {
            break;
        }
        if msg.role == Role::Tool {
            for part in &msg.parts {
                if let Part::ToolResult {
                    call_id, content, ..
                } = part
                    && content.len() > PRUNE_MIN_BYTES
                    && !keep.contains(call_id)
                    && !answers.contains(&((turns - remaining).saturating_sub(1), call_id.as_str()))
                {
                    candidates.0 += 1;
                    candidates.1 += content.len();
                }
            }
        }
    }
    candidates
}

struct Options {
    previews: bool,
    keep_answers: bool,
}

/// A tool result carrying a human clarification is input for the next
/// summary. Call IDs may repeat on later turns, even for different tools.
fn answer_calls(conv: &Conversation, enabled: bool) -> BTreeSet<(usize, &str)> {
    let mut answers = BTreeSet::new();
    if enabled {
        for (turn, msg) in conv
            .messages()
            .iter()
            .filter(|m| m.role == Role::Assistant)
            .enumerate()
        {
            for part in &msg.parts {
                if let Part::ToolCall(call) = part
                    && call.name == crate::tools::ASK_USER_TOOL
                {
                    answers.insert((turn, call.id.as_str()));
                }
            }
        }
    }
    answers
}

fn rewrite(
    conv: &Conversation,
    run: RunId,
    project_dir: &Path,
    keep_turns: usize,
    min_bytes: usize,
    keep: &BTreeSet<String>,
    options: Options,
) -> io::Result<(Conversation, usize, usize)> {
    let answers = answer_calls(conv, options.keep_answers);
    let previews = options.previews;
    let turns = conv
        .messages()
        .iter()
        .filter(|m| m.role == Role::Assistant)
        .count();
    let old_before = turns.saturating_sub(keep_turns.max(1));
    let recent = if previews { consecutive_reads(conv) } else { 0 };
    let mut shortened = 0;
    let mut count = 0;
    let mut failure: Option<io::Error> = None;
    let out = conv
        .rewrite_results(&mut |turn, call_id, content| {
            let preview =
                turn >= old_before && turn >= turns.saturating_sub(recent) && turn + 1 < turns;
            if failure.is_some()
                || (turn >= old_before && !preview)
                || content.len() <= min_bytes
                || keep.contains(call_id)
                || answers.contains(&(turn, call_id))
            {
                return None;
            }
            let name = content_name(run, content);
            if let Err(e) = write_spill(project_dir, &name, content.as_bytes()) {
                failure = Some(e);
                return None;
            }
            count += 1;
            let path = spill_path(&name);
            if preview {
                // Вместе с указателем короче PRUNE_MIN_BYTES. Повторный
                // проход не сворачивает выдержки и не создаёт цепочку ссылок.
                shortened += 1;
                Some(cut(content, 384, &format!("{SEARCH}{path}")).content)
            } else {
                Some(removed(&path))
            }
        })
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if let Some(e) = failure {
        return Err(e);
    }
    Ok((out, count, shortened))
}

#[cfg(test)]
mod tests {
    use super::*;
    use za_llm::{Message, ToolCall};

    fn dir() -> std::path::PathBuf {
        crate::test_unique_dir::unique_dir_in(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/za-agent-unit"),
            "read-previews",
        )
    }

    fn turn(c: &mut Conversation, names: &[&str], failed: bool, text: &str) {
        let mut calls = vec![];
        let mut results = vec![];
        for (i, name) in names.iter().enumerate() {
            let id = i.to_string();
            calls.push(Part::ToolCall(ToolCall {
                id: id.clone(),
                name: name.to_string(),
                arguments: serde_json::json!({}),
                raw_arguments: None,
            }));
            results.push(Part::ToolResult {
                call_id: id,
                content: text.into(),
                is_error: failed,
            });
        }
        c.commit_turn(
            vec![],
            Message {
                role: Role::Assistant,
                parts: calls,
            },
        )
        .unwrap();
        c.push_results(results).unwrap();
    }

    #[test]
    fn preview_counts_only_replaceable_old_results_in_bytes() {
        let mut c = Conversation::default();
        c.push_user("review".into()).unwrap();
        let full = "я".repeat(513);
        let keep = BTreeSet::from(["1".to_owned()]);
        turn(&mut c, &["read", "read"], false, &full);
        turn(&mut c, &["read"], false, &"a".repeat(1024));
        for _ in 0..2 {
            turn(&mut c, &["read"], false, &full);
        }
        assert_eq!(prune_candidates(&c, &keep, true), (0, 0));
        turn(&mut c, &["read"], false, &full);
        turn(&mut c, &["read"], false, &full);
        assert_eq!(prune_candidates(&c, &keep, true), (1, 1026));
        let root = dir();
        let (_, actual, _) = prune_boundary(&c, RunId::new(), &root, &keep, false, true).unwrap();
        assert_eq!(actual, 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn earlier_reads_keep_both_ends_and_replay_from_history() {
        let run = RunId::new();
        let root = dir();
        let full = format!("начало\n{}\nпроверено", "текст".repeat(500));
        let mut c = Conversation::default();
        c.push_user("review".into()).unwrap();
        turn(&mut c, &["read", "read"], false, &full);
        turn(&mut c, &["read"], false, &full);
        let keep = BTreeSet::from(["1".to_string()]);
        let (out, count, previews) = prune_boundary(&c, run, &root, &keep, true, true).unwrap();
        assert_eq!((count, previews), (1, 1));
        let path = spill_path(&content_name(run, &full));
        assert_eq!(std::fs::read_to_string(root.join(&path)).unwrap(), full);
        let Part::ToolResult { content, .. } = &out.messages()[2].parts[0] else {
            panic!()
        };
        assert!(content.starts_with("начало") && content.ends_with("проверено"));
        assert!(content.len() <= PRUNE_MIN_BYTES && content.contains(&format!("search {path}")));
        assert_eq!(out.messages()[2].parts[1], c.messages()[2].parts[1]);
        assert_eq!(out.messages()[4], c.messages()[4]);
        assert_eq!(
            prune_boundary(&c, run, &root, &keep, true, true).unwrap().0,
            out
        );
        assert_eq!(
            prune_boundary(&out, run, &root, &keep, true, true).unwrap(),
            (out, 0, 0)
        );
        assert_eq!(
            prune_boundary(&c, run, &root, &keep, false, true).unwrap(),
            (c, 0, 0)
        );
    }

    #[test]
    fn preview_stops_at_user_error_and_mixed_turn_even_when_ids_repeat() {
        for barrier in ["user", "error", "mixed", "edit"] {
            let mut c = Conversation::default();
            c.push_user("review".into()).unwrap();
            let big = "x".repeat(3000);
            turn(&mut c, &["read"], false, &big);
            match barrier {
                "user" => c.push_user("next".into()).unwrap(),
                "error" => turn(&mut c, &["read"], true, &big),
                "mixed" => turn(&mut c, &["read", "edit"], false, &big),
                _ => turn(&mut c, &["edit"], false, &big),
            }
            turn(&mut c, &["read"], false, &big);
            assert_eq!(consecutive_reads(&c), 1);
            assert_eq!(
                prune_boundary(&c, RunId::new(), &dir(), &BTreeSet::new(), true, true).unwrap(),
                (c, 0, 0)
            );
        }
    }

    #[test]
    fn human_answers_survive_pruning_even_when_the_next_tool_reuses_the_id() {
        let mut c = Conversation::default();
        c.push_user("review".into()).unwrap();
        let answer = "important ".repeat(120);
        turn(&mut c, &["ask_user"], false, &answer);
        turn(&mut c, &["read"], false, &"r".repeat(1300));
        for _ in 0..4 {
            turn(&mut c, &["edit"], false, "ok");
        }
        let root = dir();
        let keep = BTreeSet::new();
        for (current, expected) in [(true, (1, 1300)), (false, (2, 2500))] {
            assert_eq!(prune_candidates(&c, &keep, current), expected);
            let (out, count, _) =
                prune_boundary(&c, RunId::new(), &root, &keep, false, current).unwrap();
            assert_eq!(count, expected.0);
            assert_eq!(
                out.messages()
                    .iter()
                    .flat_map(|m| &m.parts)
                    .any(|p| matches!(p, Part::ToolResult{content,..} if content == &answer)),
                current
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn old_meter_does_not_change_context_replay() {
        let meter: crate::ContextMeter = serde_json::from_str("{}").unwrap();
        assert!(!meter.read_previews);
        assert!(!meter.keep_answers);
        assert!(
            serde_json::to_value(&meter)
                .unwrap()
                .get("keep_answers")
                .is_none()
        );
        assert!(
            serde_json::to_value(&meter)
                .unwrap()
                .get("read_previews")
                .is_none()
        );
        let current = crate::ContextMeter {
            read_previews: true,
            keep_answers: true,
            ..meter
        };
        let saved = serde_json::to_value(&current).unwrap();
        assert_eq!(saved["keep_answers"], true);
        assert!(
            serde_json::from_value::<crate::ContextMeter>(saved)
                .unwrap()
                .read_previews
        );
    }
}
