use super::*;

#[test]
fn russian_keyboard_shortcuts_do_not_translate_text() {
    let mut d = Desk::default();
    let _r = question(&mut d, task("project"));
    d.task.record("предыдущая");
    keys(&mut d, &[KeyCode::Char('с')], 200);
    assert_eq!(d.task.draft.text, "с");
    for (ch, expected) in [('к', "предыдущая"), ('С', "")] {
        d.key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL),
            Instant::now(),
            &mut io::sink(),
        )
        .unwrap();
        assert_eq!(d.task.draft.text, expected);
    }
}

#[test]
fn queued_is_not_applied_and_no_input_is_replayed_after_a_run() {
    let mut d = Desk::default();
    let mut out = Vec::new();
    for msg in [
        Message::Queued(42),
        Message::Queued(43),
        Message::Applied(43),
        Message::End,
        Message::End,
    ] {
        d.message(msg, &mut out).unwrap();
    }
    let report = String::from_utf8(out).unwrap();
    assert_eq!(report.matches("! #42").count(), 1);
    assert!(!report.contains("! #43"));
    assert!(d.queued.is_empty());
    assert!(d.task.draft.text.is_empty());
}

fn question(d: &mut Desk, kind: Kind) -> mpsc::Receiver<Option<String>> {
    let (tx, rx) = mpsc::channel();
    d.message(Message::Line(kind, "Input".into(), tx), &mut io::sink())
        .unwrap();
    rx
}
fn task(name: &str) -> Kind {
    Kind::Task {
        project: name.into(),
        general: false,
        status: "local".into(),
    }
}
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}
fn keys(d: &mut Desk, codes: &[KeyCode], delay: u64) {
    for &code in codes {
        let when = d.last.unwrap_or_else(Instant::now) + Duration::from_millis(delay);
        d.key(key(code), when, &mut io::sink()).unwrap();
    }
}

#[test]
fn approvals_are_never_history_and_require_focus() {
    let mut d = Desk::default();
    let first = question(&mut d, task("one"));
    d.task.insert("прошлая задача");
    keys(&mut d, &[KeyCode::Enter], 180);
    assert_eq!(first.try_recv().unwrap().unwrap(), "прошлая задача");
    let reply = question(&mut d, Kind::Approval);
    keys(&mut d, &[KeyCode::Char('y'), KeyCode::Enter], 180);
    assert!(reply.try_recv().is_err());
    assert_eq!(d.task.draft.text, "y");
    keys(&mut d, &[KeyCode::F(2), KeyCode::Up], 180);
    d.event(Event::Paste("y\r".into()), &mut io::sink())
        .unwrap();
    assert!(d.form.draft.text.is_empty());
    keys(&mut d, &[KeyCode::Char('n'), KeyCode::Enter], 180);
    assert_eq!(reply.try_recv().unwrap().unwrap(), "n");
    let _next = question(&mut d, task("one"));
    assert_eq!(d.task.draft.text, "y");
    keys(&mut d, &[KeyCode::Esc, KeyCode::Up], 180);
    assert_eq!(d.task.draft.text, "прошлая задача");
}

#[test]
fn form_and_project_history_are_isolated() {
    let mut d = Desk::default();
    let first = question(&mut d, task("a"));
    d.task.insert("old");
    keys(&mut d, &[KeyCode::Enter], 150);
    assert!(first.try_recv().is_ok());
    let form = question(&mut d, Kind::Form);
    keys(
        &mut d,
        &[KeyCode::Up, KeyCode::Char('1'), KeyCode::Enter],
        150,
    );
    assert_eq!(form.try_recv().unwrap().unwrap(), "1");
    d.task.insert("belongs to a");
    let _other = question(&mut d, task("b"));
    keys(&mut d, &[KeyCode::Up], 150);
    assert!(d.task.draft.text.is_empty());
}

#[test]
fn burst_and_bracketed_multiline_paste_never_run_a_command() {
    let mut d = Desk::default();
    let reply = question(&mut d, task("test"));
    keys(
        &mut d,
        &[
            KeyCode::Char('y'),
            KeyCode::Enter,
            KeyCode::Char('/'),
            KeyCode::Char('x'),
            KeyCode::Enter,
        ],
        1,
    );
    d.event(Event::Paste("a\r\nb\rc\x1b".into()), &mut io::sink())
        .unwrap();
    assert!(reply.try_recv().is_err());
    assert_eq!(d.task.draft.text, "y\n/x\na\nb\nc");
    keys(&mut d, &[KeyCode::Enter], 150);
    assert_eq!(reply.try_recv().unwrap().unwrap(), "y\n/x\na\nb\nc");
    let approve = question(&mut d, Kind::Approval);
    keys(&mut d, &[KeyCode::Tab], 150);
    keys(&mut d, &[KeyCode::Char('y'), KeyCode::Enter], 1);
    assert!(approve.try_recv().is_err());
}

#[test]
fn reverse_search_preserves_draft_and_needs_explicit_send() {
    let mut d = Desk::default();
    let r = question(&mut d, task("test"));
    for s in ["Сравни А", "Сравни Б", "Сравни Б", "/mode", "@project"] {
        d.task.record(s);
    }
    d.task.insert("черновик");
    let reverse = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
    d.task.key(reverse, true);
    d.task.insert("срАв");
    assert_eq!(d.task.draft.text, "Сравни Б");
    d.task.key(reverse, true);
    assert_eq!(d.task.draft.text, "Сравни А");
    keys(&mut d, &[KeyCode::Esc], 160);
    assert_eq!(d.task.draft.text, "черновик");
    d.task.key(reverse, true);
    keys(&mut d, &[KeyCode::Enter], 160);
    assert!(r.try_recv().is_err());
    assert_eq!(d.task.draft.text, "Сравни Б");
    keys(&mut d, &[KeyCode::Enter], 160);
    assert_eq!(r.try_recv().unwrap().unwrap(), "Сравни Б");
}

#[test]
fn complete_from_help_without_submitting() {
    let mut d = Desk::default();
    let r = question(&mut d, task("test"));
    d.task.insert("/mod");
    assert_eq!(d.task.choices(), ["/mode", "/model"]);
    keys(&mut d, &[KeyCode::Tab], 150);
    assert_eq!(d.task.draft.text, "/mode");
    keys(&mut d, &[KeyCode::Tab], 150);
    assert_eq!(d.task.draft.text, "/model");
    keys(&mut d, &[KeyCode::Esc], 150);
    assert_eq!(d.task.draft.text, "/mod");
    assert!(r.try_recv().is_err());
}

#[test]
fn edit_unicode_clusters_and_lines() {
    let mut e = Editor::default();
    e.insert("а界👩‍💻е\u{301}");
    for expected in ["а界👩‍💻", "а界"] {
        e.key(key(KeyCode::Backspace), true);
        assert_eq!(e.draft.text, expected);
    }
    e.insert("\nabc");
    e.key(key(KeyCode::Up), true);
    assert_eq!(e.draft.cursor, "а界".len());
    e.key(key(KeyCode::Down), true);
    assert_eq!(e.draft.cursor, e.draft.text.len());
}

#[test]
fn receipt_rejection_or_closed_channel_restores_only_the_unsent_message() {
    for delivered in [Some(false), None, Some(true)] {
        let mut d = Desk::default();
        let (ack, rx) = oneshot::channel();
        d.waiting = Some(Sent {
            ack: rx,
            draft: Some("correct".into()),
        });
        d.task.insert("next");
        assert!(!d.receipt(&mut io::sink()).unwrap());
        if let Some(sent) = delivered {
            ack.send(sent).unwrap()
        } else {
            drop(ack)
        }
        assert!(d.receipt(&mut io::sink()).unwrap());
        assert_eq!(
            d.task.draft.text,
            if delivered == Some(true) {
                "next"
            } else {
                "next\ncorrect"
            }
        );
        assert!(!d.receipt(&mut io::sink()).unwrap());
    }
}
