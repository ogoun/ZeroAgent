//! `DirectRunner` — запуск без ОС-изоляции (D84): дерево процессов, потоковый вывод с
//! пределом, тайм-аут, фоновые потомки, убийство дерева при броске future.

use std::path::Path;
use std::pin::pin;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::time::{Instant, sleep_until};

use crate::{BoxFuture, CommandSpec, Exit, KILL_GRACE, Output, Runner, RunnerError, child_env};

/// Размер куска потокового чтения вывода.
const CHUNK: usize = 64 * 1024;
/// Срок вместо тайм-аута, который не помещается в `Instant` (`Duration::MAX`).
const FAR: Duration = Duration::from_secs(10 * 365 * 24 * 3600);

/// Запуск без изоляции: Windows — Job Object с `KILL_ON_JOB_CLOSE` и `CREATE_NO_WINDOW`,
/// Unix — процесс лидер своей группы (на Linux ещё subreaper и маркер дерева); бросок
/// future убивает всё дерево.
#[derive(Debug, Clone, Copy, Default)]
pub struct DirectRunner;

impl DirectRunner {
    /// Start the verified replacement on the same terminal. Unlike a tool, a
    /// successful successor must outlive the parent. Never accept custom argv.
    pub async fn handoff_ui(
        exe: &Path,
        snapshot: &[u8],
        ready: impl std::future::Future<Output = std::io::Result<()>>,
    ) -> std::io::Result<()> {
        use std::io::Error;
        if !exe.is_absolute()
            || exe.file_name()
                != Some(std::ffi::OsStr::new(if cfg!(windows) {
                    "bfg.exe"
                } else {
                    "bfg"
                }))
        {
            return Err(Error::other("expected an installed bfg"));
        }
        let mut child = tokio::process::Command::new(exe)
            .args(std::env::args_os().skip(1).filter(|a| a != "--ui-handoff"))
            .arg("--ui-handoff")
            .stdin(Stdio::piped())
            .spawn()?;
        let result = tokio::time::timeout(Duration::from_secs(60), async {
            let mut pipe = child
                .stdin
                .take()
                .ok_or(Error::other("missing restart pipe"))?;
            pipe.write_all(snapshot).await?;
            drop(pipe);
            tokio::select! {
                biased;
                _=child.wait()=>Err(Error::other("updated bfg exited")),
                result=ready=>result,
            }
        })
        .await
        .unwrap_or_else(|_| Err(Error::other("bfg restart timed out")));
        if result.is_err() && child.try_wait()?.is_none() {
            child.kill().await?
        }
        result
    }

    /// Keep the systemd MainPID when an idle Operator adopts a signed update.
    #[cfg(target_os = "linux")]
    pub fn exec_operator(exe: &Path, home: &Path) -> std::io::Error {
        use std::os::unix::process::CommandExt;
        std::process::Command::new(exe)
            .args(["operator", "run"])
            .env("ZA_HOME", home)
            .exec()
    }

    /// Hand off a confirmed, single-host enrollment to the same executable.
    /// This process belongs to the node user and is stopped with "operator stop".
    /// No command, tool arguments, SSH streams or job permissions are forwarded.
    pub fn start_operator(home: &Path) -> std::io::Result<u32> {
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command
            .args(["operator", "run"])
            .env_clear()
            .env("ZA_HOME", std::path::absolute(home)?)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for key in [
            "HOME",
            "PATH",
            "SystemRoot",
            "WINDIR",
            "USERPROFILE",
            "LOCALAPPDATA",
            "TMP",
            "TEMP",
            "TMPDIR",
            "ZA_LANG",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(not(windows))]
        {
            command.spawn().map(|process| process.id())
        }
        #[cfg(windows)]
        {
            // First build the small, explicit environment above. The short-lived
            // launcher then creates the worker with handle inheritance disabled.
            let reply = command
                .arg("--background")
                .stdout(Stdio::piped())
                .output()?;
            if reply.status.success()
                && let Ok(pid) = String::from_utf8_lossy(&reply.stdout).trim().parse::<u32>()
            {
                return Ok(pid);
            }
            Err(std::io::Error::other("Operator startup failed"))
        }
    }

    /// Windows OpenSSH waits for all inherited pipe handles, even if the
    /// child has its own stdio. Start only this executable with fixed arguments.
    #[cfg(windows)]
    pub fn operator_without_handles() -> std::io::Result<u32> {
        let exe = std::env::current_exe()?;
        let path = exe
            .to_str()
            .ok_or_else(|| std::io::Error::other("Invalid executable path"))?;
        // Explicit null stdio also prevents Windows from duplicating the
        // launcher's standard handles separately from normal inheritance.
        let mut startup = winsafe::STARTUPINFO::default();
        startup.dwFlags = winsafe::co::STARTF::USESTDHANDLES;
        let child = winsafe::CreateProcess(
            Some(path),
            Some("bfg.exe operator run"),
            None,
            None,
            false,
            winsafe::co::CREATE::NEW_PROCESS_GROUP,
            &[],
            None,
            &mut startup,
        )
        .map_err(|_| std::io::Error::other("Cannot start Operator"))?;
        Ok(child.dwProcessId)
    }

    /// Убивает остатки деревьев, переживших агента (Linux, D84): по записям реестра
    /// групп `dir` (`ZA_HOME/projects/<project_id>/procs`, создаёт вызывающий через
    /// `za_core::paths::home_dir`). Читаются только обычные файлы своего формата; сигнал —
    /// только при совпадении `boot_id` и `starttime` лидера (см. модуль `reap`).
    /// Разобранные записи удаляются, чужие файлы не трогаются. Возвращает число процессов,
    /// получивших `SIGKILL`; на прочих ОС — сразу 0 (Windows держит дерево Job Object).
    ///
    /// Блокирующий ввод-вывод: из `async` — через `spawn_blocking`.
    pub fn reap_leftovers(dir: &Path) -> usize {
        crate::reap::reap_leftovers(dir)
    }
}

impl Runner for DirectRunner {
    fn run(&self, spec: CommandSpec) -> BoxFuture<'static, Result<Output, RunnerError>> {
        Box::pin(run(spec, None))
    }

    fn exchange(
        &self,
        spec: CommandSpec,
        handler: crate::LineHandler,
    ) -> BoxFuture<'static, Result<Output, RunnerError>> {
        Box::pin(run(spec, Some(handler)))
    }
}

/// Захваченный поток вывода.
#[derive(Default)]
struct Capture {
    buf: Vec<u8>,
    /// Принято байт (в память или в файл).
    len: usize,
    truncated: bool,
    /// Ошибка записи stdout в файл или обмена по строкам.
    file_error: Option<std::io::Error>,
}

/// Итог запуска до декодирования вывода.
struct Raw {
    exit: Exit,
    out: Capture,
    err: Capture,
    background_killed: bool,
}

/// Событие цикла ожидания.
enum Event {
    Exited(std::io::Result<ExitStatus>),
    OutDone,
    ErrDone,
    /// stdin записан и закрыт (или процесс закрыл его раньше).
    InDone,
    Deadline,
    Drain,
}

async fn run(
    spec: CommandSpec,
    handler: Option<crate::LineHandler>,
) -> Result<Output, RunnerError> {
    let started = Instant::now();
    let limit = spec.capture_limit;
    let to_file = spec.stdout_file.is_some();
    let keep_raw = spec.raw_stdout && !to_file;
    let mut raw = run_raw(spec, handler).await?;
    if let Some(e) = raw.out.file_error.take() {
        return Err(RunnerError::Io(e));
    }
    let out_text = (!keep_raw && !to_file).then_some(raw.out.buf.as_slice());
    let oem = if out_text.is_some_and(crate::decode::needs_code_page)
        || crate::decode::needs_code_page(&raw.err.buf)
    {
        console_code_page().await
    } else {
        None
    };
    let (stdout, stdout_raw) = if to_file {
        (String::new(), None)
    } else if keep_raw {
        (String::new(), Some(std::mem::take(&mut raw.out.buf)))
    } else {
        (crate::decode::decode(&raw.out.buf, limit, oem), None)
    };
    Ok(Output {
        exit: raw.exit,
        stdout,
        stdout_raw,
        stderr: crate::decode::decode(&raw.err.buf, limit.min(crate::CAPTURE_LIMIT), oem),
        stdout_truncated: raw.out.truncated,
        stderr_truncated: raw.err.truncated,
        background_killed: raw.background_killed,
        duration: started.elapsed(),
    })
}

/// Кодовая страница консоли дочерних процессов (Windows): они получают свою скрытую
/// консоль (`CREATE_NO_WINDOW`), как и `chcp`, запущенный так же. Один раз на процесс.
#[cfg(windows)]
async fn console_code_page() -> Option<u32> {
    static CP: tokio::sync::OnceCell<Option<u32>> = tokio::sync::OnceCell::const_new();
    *CP.get_or_init(|| async {
        let cwd = std::env::current_dir().ok()?;
        let spec = CommandSpec::new("chcp.com", cwd, Duration::from_secs(10));
        let raw = run_raw(spec, None).await.ok()?;
        let cp = crate::decode::last_number(&raw.out.buf);
        tracing::debug!(?cp, "кодовая страница консоли");
        cp
    })
    .await
}

/// Вне Windows вывод — UTF-8.
#[cfg(not(windows))]
async fn console_code_page() -> Option<u32> {
    None
}

async fn run_raw(
    mut spec: CommandSpec,
    handler: Option<crate::LineHandler>,
) -> Result<Raw, RunnerError> {
    if handler.is_some()
        && (spec.stdout_file.is_some()
            || spec
                .stdin
                .as_ref()
                .is_none_or(|b| b.is_empty() || b.len() > spec.capture_limit))
    {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput).into());
    }
    let started = Instant::now();
    let base = spec
        .base_env
        .clone()
        .unwrap_or_else(|| std::env::vars_os().collect());
    #[allow(unused_mut)]
    let mut env = child_env(base.into_iter(), &spec, cfg!(windows));
    #[cfg(target_os = "linux")]
    let marker = {
        crate::linux::ensure_subreaper();
        let m = crate::linux::new_marker();
        env.push((crate::linux::MARKER_VAR.into(), m.clone().into()));
        m
    };
    let mut cmd = CommandWrap::with_new(&spec.program, |c| {
        c.args(&spec.args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(env)
            .stdin(if spec.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    });
    #[cfg(windows)]
    {
        use process_wrap::tokio::{CreationFlags, JobObject};
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        cmd.wrap(CreationFlags(CREATE_NO_WINDOW));
        cmd.wrap(JobObject);
    }
    #[cfg(unix)]
    {
        use process_wrap::tokio::ProcessGroup;
        cmd.wrap(ProcessGroup::leader());
    }
    // Обязательна: без неё Job Object не получает `KILL_ON_JOB_CLOSE` (D73).
    cmd.wrap(KillOnDrop);
    // Дескриптор файла вывода — до запуска: ошибка не оставляет живого процесса (N8).
    let mut out_file = match &spec.stdout_file {
        Some(f) => Some(tokio::fs::File::from_std(f.try_clone()?)),
        None => None,
    };
    // Linux: предварительная запись реестра с маркером дерева — до запуска, чтобы смерть
    // агента между запуском и полной записью не оставила дерево без записи (ревью
    // задачи 9, раунд 3). pid и `starttime` лидера допишет `write_leftover`.
    #[cfg(target_os = "linux")]
    let pending = match &spec.leftover {
        Some(left) => unix::write_pending(left, &marker)
            .await
            .map_err(RunnerError::Io)?,
        None => false,
    };
    let spawned = {
        // Linux: запуск и регистрация лидера — под замком сбора зомби, чтобы субрипер не
        // собрал лидера, которого ждёт tokio.
        #[cfg(target_os = "linux")]
        let mut leaders = crate::linux::leaders();
        let r = cmd.spawn();
        #[cfg(target_os = "linux")]
        if let Some(pid) = r.as_ref().ok().and_then(|c| c.id()) {
            leaders.push(pid as i32);
        }
        r
    };
    #[cfg(target_os = "linux")]
    if spawned.is_err()
        && pending
        && let Some(left) = &spec.leftover
    {
        unix::remove_record(&left.file);
    }
    let mut child = spawned.map_err(|source| RunnerError::Spawn {
        program: spec.program.display().to_string(),
        source,
    })?;
    // Страж дерева: бросок future убивает всё дерево и убирает запись реестра. Объявлен
    // после `child`, поэтому срабатывает раньше, чем tokio соберёт лидера.
    #[cfg(target_os = "linux")]
    let mut guard = unix::Guard::new(child.id(), marker);
    #[cfg(all(unix, not(target_os = "linux")))]
    let mut guard = unix::Guard::new(child.id());
    #[cfg(windows)]
    let mut guard = windows_guard::Guard;
    #[cfg(target_os = "linux")]
    if let Some(left) = &spec.leftover {
        if pending {
            guard.own_record(left.file.clone());
        }
        guard.write_leftover(left).await.map_err(RunnerError::Io)?;
    }

    let stdout = child.stdout().take();
    let stderr = child.stderr().take();
    // Вход забирается из спецификации, а не копируется (M9 ревью задачи 9).
    let mut stdin = child.stdin().take().zip(spec.stdin.take());
    let dialogue = handler
        .map(|h| {
            stdin
                .take()
                .map(|io| (h, io))
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        })
        .transpose()?;
    let mut out = Capture::default();
    let mut err = Capture::default();
    let deadline = started
        .checked_add(spec.timeout)
        .unwrap_or_else(|| started + FAR);
    let mut status: Option<ExitStatus> = None;
    let mut timed_out = false;
    let mut background_killed = false;
    let mut killed = false;
    {
        let mut out_fut = pin!(async {
            if let Some((handler, (writer, first))) = dialogue {
                if let Err(e) =
                    exchange_lines(stdout, writer, first, spec.capture_limit, handler, &mut out)
                        .await
                {
                    out.file_error = Some(e);
                }
            } else {
                read_capped(stdout, spec.capture_limit, &mut out, out_file.as_mut()).await;
            }
        });
        // Предел stderr не растёт вместе с пределом сырого stdout (M9).
        let mut err_fut = pin!(read_capped(
            stderr,
            spec.capture_limit.min(crate::CAPTURE_LIMIT),
            &mut err,
            None
        ));
        let mut in_fut = pin!(write_stdin(stdin));
        let mut in_done = false;
        let (mut out_done, mut err_done) = (false, false);
        // Предел ожидания EOF после выхода главного процесса или после убийства дерева.
        let mut drain: Option<Instant> = None;
        loop {
            if out_done && err_done && status.is_some() {
                break;
            }
            let drain_at = drain.unwrap_or(deadline);
            // Инвариант: `inner_mut()` — сам tokio `Child` главного процесса, а не обёртка
            // Job или группы (их `wait()` ждёт всех потомков). Так устроен порядок обёрток
            // process-wrap: `CreationFlags` и `KillOnDrop` child не оборачивают. Нарушение
            // ловит тест `background_child_does_not_hold_call`.
            let event = tokio::select! {
                r = child.inner_mut().wait(), if status.is_none() => Event::Exited(r),
                () = &mut out_fut, if !out_done => Event::OutDone,
                () = &mut err_fut, if !err_done => Event::ErrDone,
                () = &mut in_fut, if !in_done => Event::InDone,
                () = sleep_until(deadline), if status.is_none() && !killed => Event::Deadline,
                () = sleep_until(drain_at), if drain.is_some() => Event::Drain,
            };
            match event {
                Event::Exited(Ok(s)) => {
                    status = Some(s);
                    guard.leader_reaped();
                    if !killed {
                        // Фоновые потомки держат каналы: EOF ждётся не дольше KILL_GRACE.
                        drain = Some(Instant::now() + KILL_GRACE);
                    }
                }
                // Страж убьёт дерево при выходе из функции.
                Event::Exited(Err(e)) => return Err(RunnerError::Io(e)),
                Event::OutDone => out_done = true,
                Event::ErrDone => err_done = true,
                Event::InDone => in_done = true,
                Event::Deadline => {
                    tracing::debug!(program = %spec.program.display(), "тайм-аут, дерево убивается");
                    guard.kill(child.as_mut());
                    timed_out = true;
                    killed = true;
                    drain = Some(Instant::now() + KILL_GRACE);
                }
                Event::Drain if !killed => {
                    tracing::debug!(program = %spec.program.display(), "фоновые потомки держат вывод, дерево убивается");
                    guard.kill(child.as_mut());
                    background_killed = true;
                    killed = true;
                    drain = Some(Instant::now() + KILL_GRACE);
                }
                // Дочитывание после убийства не уложилось в KILL_GRACE: что прочитано — то есть.
                Event::Drain => break,
            }
        }
    }
    // Потомки, закрывшие вывод и не ушедшие сами, не переживают вызов (на Windows Job
    // закрылся бы и так вместе с `child`).
    if !killed {
        guard.kill(child.as_mut());
    }
    guard.finish().await;
    if let Some(f) = out_file.as_mut()
        && out.file_error.is_none()
        && let Err(e) = f.flush().await
    {
        out.file_error = Some(e);
    }
    let exit = match status {
        _ if timed_out => Exit::Timeout,
        Some(s) => exit_of(s),
        // Без статуса цикл выходит только после убийства по тайм-ауту или фоновым потомкам,
        // а во втором случае статус уже есть.
        None => Exit::Timeout,
    };
    Ok(Raw {
        exit,
        out,
        err,
        background_killed,
    })
}

/// Убивает Job или группу через process-wrap: `TerminateJobObject` или `killpg(SIGKILL)`.
/// Ошибка (группа уже пуста) не важна.
fn start_kill(child: &mut dyn ChildWrapper) {
    if let Err(e) = child.start_kill() {
        tracing::debug!(error = %e, "дерево уже завершено");
    }
}

/// Читает поток до EOF: первые `limit` байт — в `cap` (или в файл `file`), остаток
/// отбрасывается с пометкой. Ошибка чтения — конец потока (канал закрыт убитым
/// процессом); ошибка записи в файл запоминается в `cap.file_error`.
async fn read_capped<R: AsyncRead + Unpin>(
    r: Option<R>,
    limit: usize,
    cap: &mut Capture,
    mut file: Option<&mut tokio::fs::File>,
) {
    let Some(mut r) = r else {
        return;
    };
    let mut chunk = vec![0u8; CHUNK];
    loop {
        let n = match r.read(&mut chunk).await {
            Ok(0) => return,
            Ok(n) => n,
            Err(e) => {
                tracing::debug!(error = %e, "чтение вывода прервано");
                return;
            }
        };
        let take = n.min(limit.saturating_sub(cap.len));
        if let Some(f) = file.as_mut() {
            if cap.file_error.is_none()
                && take > 0
                && let Err(e) = f.write_all(&chunk[..take]).await
            {
                cap.file_error = Some(e);
            }
        } else {
            cap.buf.extend_from_slice(&chunk[..take]);
        }
        cap.len += take;
        if take < n {
            cap.truncated = true;
        }
    }
}

/// Один срок на все строки. Читаем с ограничением до выделения памяти
/// под неизвестную строку. После завершения протокола допускается только EOF.
async fn exchange_lines<R: AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    stdout: Option<R>,
    mut writer: W,
    first: Vec<u8>,
    limit: usize,
    mut handler: crate::LineHandler,
    cap: &mut Capture,
) -> std::io::Result<()> {
    use std::io::ErrorKind::InvalidData;
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut reader = BufReader::new(
        stdout
            .ok_or(InvalidData)?
            .take(limit.saturating_add(1) as u64),
    );
    let mut remaining = limit.checked_sub(first.len()).ok_or(InvalidData)?;
    writer.write_all(&first).await?;
    loop {
        writer.flush().await?;
        let start = cap.buf.len();
        let read = reader.read_until(b'\n', &mut cap.buf);
        let n = if let Some(wait) = handler.first_timeout.take() {
            match tokio::time::timeout(wait, read).await {
                Ok(n) => Some(n?),
                Err(_) if cap.buf.is_empty() => None,
                Err(_) => return Err(InvalidData.into()),
            }
        } else {
            Some(read.await?)
        };
        let message = match n {
            None => None,
            Some(n) if n > 0 && cap.buf.len() <= limit && cap.buf.last() == Some(&b'\n') => {
                Some(&cap.buf[start..start + n - 1])
            }
            _ => return Err(InvalidData.into()),
        };
        let Some(next) = (handler.on_line)(message)? else {
            drop(writer);
            return if reader.read(&mut [0]).await? == 0 {
                Ok(())
            } else {
                Err(InvalidData.into())
            };
        };
        remaining = remaining.checked_sub(next.len()).ok_or(InvalidData)?;
        writer.write_all(&next).await?;
    }
}

/// Пишет `data` в stdin процесса и закрывает его (EOF). Ошибка записи — процесс закрыл
/// stdin раньше (вышел или не читает): остаток не нужен.
async fn write_stdin(w: Option<(tokio::process::ChildStdin, Vec<u8>)>) {
    let Some((mut w, data)) = w else {
        return;
    };
    if let Err(e) = w.write_all(&data).await {
        tracing::debug!(error = %e, "запись stdin прервана");
    }
    drop(w);
}

fn exit_of(s: ExitStatus) -> Exit {
    if let Some(code) = s.code() {
        return Exit::Code(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = s.signal() {
            return Exit::Signal(sig);
        }
    }
    // Без кода и сигнала (не бывает на поддерживаемых ОС).
    Exit::Code(-1)
}

/// Windows: дерево держит Job Object, закрытие описателя вместе с `child` убивает его.
#[cfg(windows)]
mod windows_guard {
    use process_wrap::tokio::ChildWrapper;

    pub(super) struct Guard;

    impl Guard {
        pub(super) fn leader_reaped(&mut self) {}

        pub(super) fn kill(&mut self, child: &mut dyn ChildWrapper) {
            super::start_kill(child);
        }

        pub(super) async fn finish(self) {}
    }
}

#[cfg(unix)]
mod unix {
    #[cfg(target_os = "linux")]
    use std::path::PathBuf;

    #[cfg(not(target_os = "linux"))]
    use nix::sys::signal::{Signal, killpg};
    #[cfg(not(target_os = "linux"))]
    use nix::unistd::Pid;
    use process_wrap::tokio::ChildWrapper;

    /// Страж дерева на Unix: бросок future убивает группу (у `ProcessGroupChild` нет
    /// `Drop`, а `kill_on_drop` tokio убивает только лидера), на Linux — и ушедших из неё
    /// потомков; удаляет запись реестра и снимает лидера с учёта.
    pub(super) struct Guard {
        leader: Option<i32>,
        armed: bool,
        leader_alive: bool,
        #[cfg(target_os = "linux")]
        marker: String,
        /// `starttime` лидера; 0 — неизвестен.
        #[cfg(target_os = "linux")]
        since: u64,
        #[cfg(target_os = "linux")]
        file: Option<PathBuf>,
    }

    impl Guard {
        /// Группа лидера `pid` (`ProcessGroup::leader()`: pgid == pid).
        #[cfg(target_os = "linux")]
        pub(super) fn new(pid: Option<u32>, marker: String) -> Self {
            let leader = pid.and_then(|p| i32::try_from(p).ok());
            let since = leader
                .and_then(crate::linux::stat)
                .map_or(0, |s| s.starttime);
            Self {
                leader,
                armed: true,
                leader_alive: true,
                marker,
                since,
                file: None,
            }
        }

        #[cfg(not(target_os = "linux"))]
        pub(super) fn new(pid: Option<u32>) -> Self {
            Self {
                leader: pid.and_then(|p| i32::try_from(p).ok()),
                armed: true,
                leader_alive: true,
            }
        }

        /// Пишет запись реестра (D84). Без `starttime` лидера или `boot_id` запись не
        /// пишется: такую группу потом не отличить от чужой.
        #[cfg(target_os = "linux")]
        pub(super) async fn write_leftover(
            &mut self,
            left: &crate::Leftover,
        ) -> std::io::Result<()> {
            let (Some(leader), Some(boot_id)) = (self.leader, crate::linux::boot_id()) else {
                tracing::warn!("нет лидера или boot_id, запись реестра групп не пишется");
                return Ok(());
            };
            if self.since == 0 {
                tracing::warn!("нет starttime лидера, запись реестра групп не пишется");
                return Ok(());
            }
            let rec = crate::reap::Record {
                v: crate::reap::RECORD_VERSION,
                run: left.run.clone(),
                pgid: leader,
                leader_pid: leader,
                leader_starttime: self.since,
                boot_id,
                marker: self.marker.clone(),
            };
            let text = serde_json::to_vec(&rec).map_err(std::io::Error::other)?;
            let file = left.file.clone();
            tokio::task::spawn_blocking(move || write_record(&file, &text))
                .await
                .map_err(std::io::Error::other)??;
            self.file = Some(left.file.clone());
            Ok(())
        }

        /// Запись реестра этого вызова (предварительная): удаляется вместе со стражем.
        #[cfg(target_os = "linux")]
        pub(super) fn own_record(&mut self, file: PathBuf) {
            self.file = Some(file);
        }

        /// Tokio собрал лидера: его номер больше не наш.
        pub(super) fn leader_reaped(&mut self) {
            self.leader_alive = false;
            #[cfg(target_os = "linux")]
            if let Some(l) = self.leader {
                crate::linux::forget_leader(l);
            }
        }

        /// Убивает дерево. На Linux после сбора лидера группа не трогается: её номер мог
        /// достаться чужому процессу (ревью задачи 5, N1).
        pub(super) fn kill(&mut self, child: &mut dyn ChildWrapper) {
            if self.leader_alive || cfg!(not(target_os = "linux")) {
                super::start_kill(child);
            }
            self.kill_rest();
        }

        /// Linux: ушедшие из группы потомки и усыновлённые процессы с маркером.
        fn kill_rest(&self) {
            let Some(leader) = self.leader else {
                return;
            };
            #[cfg(target_os = "linux")]
            crate::linux::kill_tree(leader, &self.marker, self.leader_alive, self.since);
            #[cfg(not(target_os = "linux"))]
            let _ = killpg(Pid::from_raw(leader), Signal::SIGKILL);
        }

        /// Штатное завершение: дерево уже убито, запись реестра удаляется.
        pub(super) async fn finish(mut self) {
            self.armed = false;
            #[cfg(target_os = "linux")]
            if let Some(file) = self.file.take()
                && let Err(e) = tokio::fs::remove_file(&file).await
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(file = %file.display(), error = %e, "запись реестра групп не удалена");
            }
        }
    }

    /// Предварительная запись реестра до запуска: только маркер дерева (pid и
    /// `starttime` нули — `reap` убивает по маркеру). Нет `boot_id` — запись не пишется,
    /// `false`.
    #[cfg(target_os = "linux")]
    pub(super) async fn write_pending(
        left: &crate::Leftover,
        marker: &str,
    ) -> std::io::Result<bool> {
        let Some(boot_id) = crate::linux::boot_id() else {
            return Ok(false);
        };
        let rec = crate::reap::Record {
            v: crate::reap::RECORD_VERSION,
            run: left.run.clone(),
            pgid: 0,
            leader_pid: 0,
            leader_starttime: 0,
            boot_id,
            marker: marker.to_owned(),
        };
        let text = serde_json::to_vec(&rec).map_err(std::io::Error::other)?;
        let file = left.file.clone();
        tokio::task::spawn_blocking(move || write_record(&file, &text))
            .await
            .map_err(std::io::Error::other)??;
        Ok(true)
    }

    /// Удаляет запись реестра; ошибка — `warn`.
    #[cfg(target_os = "linux")]
    pub(super) fn remove_record(file: &std::path::Path) {
        if let Err(e) = std::fs::remove_file(file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(file = %file.display(), error = %e, "запись реестра не удалена");
        }
    }

    /// Атомарная запись реестра (ревью задачи 5, N4, N5): каталог проверяется
    /// (`check_registry`), временный файл рядом создаётся с `O_CREAT | O_EXCL | O_NOFOLLOW`
    /// и правами 0600, затем `rename` на место (ссылку на месте имени `rename` заменяет, а
    /// не проходит). Обрыв не оставляет полузаписанного `*.json`.
    #[cfg(target_os = "linux")]
    fn write_record(file: &std::path::Path, text: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        use std::sync::atomic::{AtomicU64, Ordering};

        static N: AtomicU64 = AtomicU64::new(0);
        let dir = file.parent().unwrap_or(std::path::Path::new("."));
        crate::reap::check_registry(dir)?;
        let mut tmp = file.as_os_str().to_owned();
        tmp.push(format!(
            ".{}-{}.tmp",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let tmp = PathBuf::from(tmp);
        let r = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(nix::fcntl::OFlag::O_NOFOLLOW.bits())
            .open(&tmp)
            // Без `fsync` (регрессия CI на 84bfdb2): запись нужна после смерти агента, а
            // не после сбоя ОС (тогда умирает и дерево), а `fsync` удлинял окно между
            // запуском лидера и появлением записи — быстрый процесс её не находил.
            .and_then(|mut f| f.write_all(text))
            .and_then(|()| std::fs::rename(&tmp, file));
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        r
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            if self.armed {
                self.kill_rest();
            }
            #[cfg(target_os = "linux")]
            {
                // Короткая синхронная операция в `Drop` (ревью задачи 5, I1): иначе запись
                // отменённого вызова сработала бы позже на чужую группу с тем же номером.
                if let Some(file) = self.file.take()
                    && let Err(e) = std::fs::remove_file(&file)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!(file = %file.display(), error = %e, "запись реестра групп не удалена");
                }
                if self.leader_alive
                    && let Some(l) = self.leader
                {
                    crate::linux::forget_leader(l);
                }
            }
        }
    }
}
