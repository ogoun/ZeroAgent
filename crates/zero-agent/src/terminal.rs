//! Single terminal owner for interactive `bfg`. The browser, ACP, subcommands and
//! redirected streams do not start a terminal. No web server or persistent key log.
mod edit;
mod screen;
#[cfg(test)]
mod tests;

use crate::interactive::copy;
use crate::ui::dialog::TerminalControl;
use crossterm::{
    cursor::Show,
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute, terminal,
};
use edit::Editor;
use screen::Screen;
use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use za_agent::InputMode;

pub(crate) enum Kind {
    Task {
        project: PathBuf,
        general: bool,
        status: String,
    },
    Form,
    Approval,
}
enum Message {
    Line(Kind, String, mpsc::Sender<Option<String>>),
    Output(String, bool),
    Queued(u64),
    Applied(u64),
    Running(TerminalControl),
    Enable,
    End,
    Exit,
}

static CHANNEL: Mutex<Option<mpsc::SyncSender<Message>>> = Mutex::new(None);
fn sender() -> Option<mpsc::SyncSender<Message>> {
    CHANNEL.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
fn send(m: Message) {
    if let Some(tx) = sender() {
        let _ = tx.send(m);
    }
}
pub(crate) fn enabled() -> bool {
    sender().is_some()
}
pub(crate) fn output(kind: &str, args: std::fmt::Arguments<'_>) -> bool {
    if !matches!(kind, "note" | "delta" | "applied" | "queued") {
        return false;
    }
    let Some(tx) = sender() else { return false };
    let msg = match kind {
        "queued" => {
            let Ok(payload) = serde_json::from_str::<serde_json::Value>(&args.to_string()) else {
                return false;
            };
            let Some(seq) = payload["seq"].as_u64() else {
                return false;
            };
            Message::Queued(seq)
        }
        "applied" => {
            let Ok(seq) = args.to_string().parse() else {
                return false;
            };
            Message::Applied(seq)
        }
        _ => Message::Output(args.to_string(), kind == "delta"),
    };
    tx.send(msg).is_ok()
}
pub(crate) fn running(link: TerminalControl) {
    send(Message::Running(link))
}
pub(crate) fn enable_input() {
    send(Message::Enable)
}
pub(crate) fn ended() {
    send(Message::End)
}

pub(crate) fn read(prompt: &str, kind: Kind) -> Option<io::Result<Option<String>>> {
    let tx = sender()?;
    let (reply, rx) = mpsc::channel();
    let _ = tx.send(Message::Line(kind, prompt.to_string(), reply));
    Some(rx.recv().map_err(|_| io::Error::other("terminal closed")))
}

pub(crate) struct Guard(Option<thread::JoinHandle<()>>);
impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(tx) = CHANNEL.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(Message::Exit);
        }
        if let Some(worker) = self.0.take() {
            let _ = worker.join();
        }
    }
}
struct Raw;
impl Drop for Raw {
    fn drop(&mut self) {
        let _ = execute!(io::stderr(), DisableBracketedPaste, Show);
        let _ = terminal::disable_raw_mode();
    }
}

pub(crate) fn start() -> Option<Guard> {
    if !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || !io::stderr().is_terminal()
        || std::env::var("TERM").as_deref() == Ok("dumb")
        || std::env::var("ZA_PLAIN").as_deref() == Ok("1")
    {
        return None;
    }
    let mut slot = CHANNEL.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() {
        return None;
    }
    let (cols, rows) = terminal::size().ok()?;
    if cols < 8 || rows < 4 {
        return None;
    }
    terminal::enable_raw_mode().ok()?;
    let raw = Raw;
    execute!(io::stderr(), EnableBracketedPaste).ok()?;
    let (tx, rx) = mpsc::sync_channel(256);
    let worker = thread::Builder::new()
        .name("bfg-terminal".into())
        .spawn(move || {
            let result = run(rx);
            drop(raw);
            if let Err(e) = result {
                std::eprintln!("bfg: {e}")
            }
        })
        .ok()?;
    *slot = Some(tx);
    Some(Guard(Some(worker)))
}

struct Question {
    reply: mpsc::Sender<Option<String>>,
    task: bool,
    approval: bool,
    focused: bool,
}
struct Sent {
    ack: oneshot::Receiver<bool>,
    draft: Option<String>,
}
#[derive(Default)]
struct Desk {
    context: Option<(PathBuf, bool)>,
    task: Editor,
    form: Editor,
    status: String,
    line: Option<Question>,
    control: Option<TerminalControl>,
    steer: bool,
    waiting: Option<Sent>,
    queued: std::collections::BTreeSet<u64>,
    // Some Windows terminals deliver paste as a burst of ordinary key presses.
    last: Option<Instant>,
    typed: bool,
    last_enter: Option<Instant>,
    screen: Screen,
}
impl Desk {
    fn message(&mut self, msg: Message, out: &mut impl Write) -> io::Result<bool> {
        match msg {
            Message::Exit => return Ok(false),
            Message::Running(link) => {
                self.control = Some(link);
                self.steer = false;
            }
            Message::Enable => self.steer = true,
            Message::End => {
                self.control = None;
                self.steer = false;
                for seq in std::mem::take(&mut self.queued) {
                    let label = copy(
                        "No confirmation that this input was applied. Check the run before retrying. Ctrl+R for history.",
                        "Применение уточнения не подтверждено. Проверьте запуск перед повтором. Ctrl+R открывает историю.",
                    );
                    self.screen
                        .write(out, &format!("! #{seq} · {label}"), false)?;
                }
            }
            Message::Queued(seq) => {
                self.queued.insert(seq);
                let label = copy("Input queued", "Уточнение в очереди");
                self.screen.write(out, &format!("{label} #{seq}"), false)?;
            }
            Message::Applied(seq) => {
                self.queued.remove(&seq);
                let label = copy("Input applied", "Уточнение применено");
                self.screen
                    .write(out, &format!("✓ {label} #{seq}"), false)?;
            }
            Message::Output(text, delta) => self.screen.write(out, &text, delta)?,
            Message::Line(kind, prompt, reply) => {
                if self.line.is_some() {
                    return Err(io::Error::other("overlapping input requests"));
                }
                let task = matches!(kind, Kind::Task { .. });
                let approval = matches!(kind, Kind::Approval);
                if let Kind::Task {
                    project,
                    general,
                    status,
                } = kind
                {
                    let ctx = (project, general);
                    if self.context.as_ref() != Some(&ctx) {
                        self.context = Some(ctx);
                        self.task = Editor::default();
                        self.waiting = None;
                    }
                    self.status = screen::clean(&status);
                } else {
                    self.form = Editor::default();
                    self.screen.write(out, prompt.trim(), false)?;
                }
                let focused = task
                    || (!approval && self.control.is_none() && self.task.draft.text.is_empty());
                self.line = Some(Question {
                    reply,
                    task,
                    approval,
                    focused,
                });
            }
        }
        Ok(true)
    }
    fn form_active(&self) -> bool {
        self.line.as_ref().is_some_and(|q| !q.task && q.focused)
    }
    fn pending(&self) -> bool {
        self.line.as_ref().is_some_and(|q| !q.focused)
    }
    fn editor(&mut self) -> &mut Editor {
        if self.form_active() {
            &mut self.form
        } else {
            &mut self.task
        }
    }
    fn paint(&mut self, out: &mut impl Write) -> io::Result<()> {
        let alert = self.pending() || self.form_active();
        let editor = if self.form_active() {
            &self.form
        } else {
            &self.task
        };
        let label = if self.pending() {
            copy(
                "! Action required · F2 or Tab to answer · draft preserved",
                "! Требуется ответ · F2 или Tab для ответа · черновик сохранён",
            )
            .into()
        } else if self.form_active() {
            if self.line.as_ref().is_some_and(|q| q.approval) {
                "[y/N]".into()
            } else {
                copy("Answer", "Ответ").into()
            }
        } else if let Some(s) = editor.searching() {
            format!(
                "Ctrl+R · {} · Esc · {s}",
                copy("Enter selects", "Enter выбирает")
            )
        } else if self.waiting.is_some() {
            copy("Waiting for receipt…", "Жду квитанцию…").into()
        } else if self.steer {
            copy(
                "Enter correct now · Tab queue at step boundary · Ctrl+C pause",
                "Enter уточнить сейчас · Tab в очередь к шагу · Ctrl+C пауза",
            )
            .into()
        } else if self.control.is_some() {
            copy("Working · Ctrl+C pause", "В работе · Ctrl+C пауза").into()
        } else if self.line.is_some() {
            let options = editor.choices();
            if options.is_empty() {
                format!("{} · ↑ ↓ · Ctrl+R · Alt+Enter · /help", self.status)
            } else {
                format!("Tab · {} · Esc", options.join("  "))
            }
        } else {
            String::new()
        };
        self.screen.paint(out, &label, &editor.draft, alert)
    }
    fn receipt(&mut self, out: &mut impl Write) -> io::Result<bool> {
        let Some(mut pending) = self.waiting.take() else {
            return Ok(false);
        };
        match pending.ack.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => {
                self.waiting = Some(pending);
                return Ok(false);
            }
            Ok(true) => {
                if let Some(text) = pending.draft {
                    self.task.record(&text);
                } else {
                    self.screen
                        .write(out, copy("Pause requested", "Пауза запрошена"), false)?;
                }
            }
            _ => {
                if let Some(text) = pending.draft {
                    if !self.task.draft.text.is_empty() {
                        self.task.insert("\n")
                    }
                    self.task.insert(&text);
                }
                self.screen.write(
                    out,
                    copy(
                        "No receipt. Check the run before retrying.",
                        "Нет квитанции. Проверьте запуск перед повтором.",
                    ),
                    false,
                )?;
            }
        }
        Ok(true)
    }
    fn finish(&mut self, out: &mut impl Write, abort: bool) -> io::Result<()> {
        if let Some(q) = self.line.take() {
            let text = if q.task {
                self.task.take()
            } else {
                self.form.take()
            };
            let reply = if abort {
                None
            } else {
                Some(text.trim().to_owned())
            };
            if q.task
                && let Some(s) = &reply
            {
                self.task.record(s);
                self.screen.write(out, &format!("> {s}"), false)?;
            }
            let _ = q.reply.send(reply);
        }
        Ok(())
    }
    fn transmit(&mut self, out: &mut impl Write, mode: InputMode) -> io::Result<()> {
        if !self.steer || self.waiting.is_some() {
            return Ok(());
        }
        let Some(link) = &self.control else {
            return Ok(());
        };
        let text = self.task.draft.text.trim();
        if text.is_empty() {
            return Ok(());
        }
        if text.starts_with('/') {
            return self.screen.write(
                out,
                copy(
                    "Commands are available at the next prompt.",
                    "Команды доступны в следующем приглашении.",
                ),
                false,
            );
        }
        if let Some(ack) = link.message(text.to_owned(), mode) {
            self.waiting = Some(Sent {
                ack,
                draft: Some(self.task.take()),
            });
        } else {
            self.screen.write(
                out,
                copy(
                    "Run changed. Draft kept.",
                    "Запуск изменился. Черновик сохранён.",
                ),
                false,
            )?;
        }
        Ok(())
    }
    fn key(&mut self, mut k: KeyEvent, now: Instant, out: &mut impl Write) -> io::Result<()> {
        if k.kind == KeyEventKind::Release {
            return Ok(());
        }
        let fast = self
            .last
            .replace(now)
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(12));
        let burst = fast && self.typed;
        self.typed = burst || matches!(k.code, KeyCode::Char(_));
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        // ConPTY reports Ctrl shortcuts using the active keyboard layout.
        // Only translate shortcuts. Ordinary input and [y/N] stay literal.
        if ctrl
            && !k.modifiers.contains(KeyModifiers::ALT)
            && let KeyCode::Char(ch) = k.code
        {
            k.code = KeyCode::Char(match ch {
                'с' | 'С' => 'c',
                'в' | 'В' => 'd',
                'к' | 'К' => 'r',
                'ф' | 'Ф' => 'a',
                'у' | 'У' => 'e',
                'г' | 'Г' => 'u',
                'л' | 'Л' => 'k',
                'ц' | 'Ц' => 'w',
                'о' | 'О' => 'j',
                other => other.to_ascii_lowercase(),
            });
        }
        let fresh = k.kind == KeyEventKind::Press;
        let enter = k.code == KeyCode::Enter && k.modifiers.is_empty();
        let tab = k.code == KeyCode::Tab && k.modifiers.is_empty();
        if enter || tab || k.code == KeyCode::F(2) {
            if !fresh {
                return Ok(());
            }
            if burst && (enter || tab) {
                if !self.form_active() {
                    self.task.insert(if enter { "\n" } else { "\t" })
                }
                return Ok(());
            }
        }
        if self.pending() && (tab || k.code == KeyCode::F(2)) {
            if let Some(q) = &mut self.line {
                q.focused = true;
            }
            return Ok(());
        }
        if ctrl && matches!(k.code, KeyCode::Char('c' | 'd')) {
            if !fresh {
                return Ok(());
            }
            if self.line.is_some() && !self.pending() {
                if self.form_active() || self.task.draft.text.is_empty() {
                    self.finish(out, true)?
                } else {
                    self.task.take();
                }
            } else if self.waiting.is_none()
                && let Some(link) = &self.control
                && let Some(ack) = link.pause()
            {
                self.waiting = Some(Sent { ack, draft: None });
            }
            return Ok(());
        }
        if self.pending() && enter {
            return Ok(());
        }
        if enter && self.editor().searching().is_none() {
            if self
                .last_enter
                .replace(now)
                .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(90))
            {
                return Ok(());
            }
            if self.line.is_some() {
                return self.finish(out, false);
            }
            return self.transmit(out, InputMode::Interrupt);
        }
        if tab && self.task.searching().is_none() {
            if self.line.is_none() {
                return self.transmit(out, InputMode::Queue);
            }
            if !self.form_active() {
                self.task.complete();
            }
            return Ok(());
        }
        let history = !self.form_active();
        self.editor().key(k, history);
        Ok(())
    }
    fn event(&mut self, ev: Event, out: &mut impl Write) -> io::Result<()> {
        match ev {
            Event::Paste(text) => {
                if !self.line.as_ref().is_some_and(|q| q.focused && q.approval) {
                    self.editor().insert(&screen::clean(
                        &text.replace("\r\n", "\n").replace('\r', "\n"),
                    ));
                }
            }
            Event::Key(k) => self.key(k, Instant::now(), out)?,
            _ => {}
        }
        Ok(())
    }
}
fn run(rx: mpsc::Receiver<Message>) -> io::Result<()> {
    let mut desk = Desk::default();
    let mut out = io::BufWriter::new(io::stderr());
    loop {
        let mut dirty = desk.receipt(&mut out)?;
        for msg in rx.try_iter().take(128) {
            if !desk.message(msg, &mut out)? {
                return desk.screen.finish(&mut out);
            }
            dirty = true;
        }
        if event::poll(if dirty {
            Duration::ZERO
        } else {
            Duration::from_millis(16)
        })? {
            for _ in 0..128 {
                let ev = event::read()?;
                if matches!(
                    &ev,
                    Event::Resize(..)
                        | Event::Paste(_)
                        | Event::Key(KeyEvent {
                            kind: KeyEventKind::Press | KeyEventKind::Repeat,
                            ..
                        })
                ) {
                    desk.event(ev, &mut out)?;
                    dirty = true;
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        if dirty {
            desk.paint(&mut out)?;
            out.flush()?;
        }
    }
}
