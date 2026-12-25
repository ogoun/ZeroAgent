//! Один последовательный обход расписаний. Запуск задачи и восстановление остаются
//! в jobs::tick. Отдельный поток не блокирует HTTP при занятой SQLite.
use super::{Error, jobs};
use crate::interactive::{copy, notice};
use crate::{home, run};
use serde::Serialize;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::watch;

tokio::task_local!(static STOP: watch::Receiver<bool>);

pub(crate) fn background() -> bool {
    STOP.try_with(|_| ()).is_ok()
}

pub(super) fn stopping() -> bool {
    STOP.try_with(|stop| *stop.borrow()).unwrap_or(false)
}

pub(crate) async fn shutdown() {
    let mut stop = STOP.with(Clone::clone);
    let _ = stop.wait_for(|v| *v).await;
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum State {
    Pending,
    Checking,
    Idle,
    Busy,
    Interrupted,
    Error,
}

#[derive(Clone, Serialize)]
struct Project {
    id: String,
    state: State,
    #[serde(skip)]
    dir: PathBuf,
}

#[derive(Clone, Serialize)]
pub(crate) struct Status {
    rounds: u64,
    projects: Vec<Project>,
}

#[derive(Clone)]
pub(crate) struct Service {
    state: watch::Sender<Status>,
    stop: watch::Sender<bool>,
    polling: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl Service {
    pub(crate) fn new(mut paths: Vec<PathBuf>) -> io::Result<Self> {
        if paths.is_empty() {
            paths.push(PathBuf::from("."));
        }
        let mut projects: Vec<Project> = Vec::new();
        for path in paths {
            let dir = run::canonical_project(&path).map_err(io::Error::other)?;
            if !dir.is_dir() {
                return Err(io::Error::other(copy(
                    "Scheduling requires a project directory",
                    "для расписания нужна папка проекта",
                )));
            }
            let id = home::project_id(&dir)?;
            if projects.iter().any(|entry| entry.id == id) {
                continue;
            }
            if projects.len() == 32 {
                return Err(io::Error::other(copy(
                    "Up to 32 directories supported at once",
                    "одновременно поддерживается до 32 папок",
                )));
            }
            projects.push(Project {
                id,
                dir,
                state: State::Pending,
            });
        }
        Ok(Self {
            state: watch::channel(Status {
                rounds: 0,
                projects,
            })
            .0,
            stop: watch::channel(false).0,
            polling: Default::default(),
        })
    }

    pub(crate) fn status(&self) -> Status {
        self.state.borrow().clone()
    }

    pub(crate) fn totals(&self) -> (u64, usize, usize, usize) {
        let s = self.state.borrow();
        let count = |state| s.projects.iter().filter(|p| p.state == state).count();
        (
            s.rounds,
            s.projects.len(),
            count(State::Busy),
            count(State::Error),
        )
    }

    pub(super) fn contains(&self, dir: &Path) -> bool {
        home::project_id(dir)
            .is_ok_and(|id| self.state.borrow().projects.iter().any(|p| p.id == id))
    }

    pub(super) fn show(&self, dir: &Path) {
        let current = home::project_id(dir).ok();
        let data = self.status();
        notice!(
            "Managed projects · {} · completed checks · {}",
            "Проектов в обслуживании · {} · завершено обходов · {}",
            data.projects.len(),
            data.rounds
        );
        for (i, p) in data.projects.iter().enumerate() {
            let prefix = if Some(&p.id) == current.as_ref() {
                copy(" · current project", " · текущий проект")
            } else {
                ""
            };
            let state = match p.state {
                State::Pending => copy("Pending", "Ожидает проверки"),
                State::Checking => copy(
                    "Checking or running a job",
                    "Проверка или выполнение задания",
                ),
                State::Idle => copy("Checked", "Проверено"),
                State::Busy => copy("Busy in another process", "Занято другим процессом"),
                State::Interrupted => copy(
                    "Run interrupted. See /schedule history",
                    "Запуск прерван. См. /schedule history",
                ),
                State::Error => copy(
                    "Schedule error. Check the directory and /schedule history",
                    "Ошибка расписания. Проверьте папку и /schedule history",
                ),
            };
            eprintln!("{}. {}{prefix} · {state}", i + 1, p.id);
        }
        if !self.contains(dir) {
            notice!(
                "The current project is outside this check.",
                "Текущий проект не включён в этот обход."
            );
        }
    }

    pub(crate) fn reserve_idle(&self) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        self.polling.clone().try_lock_owned().ok()
    }

    pub(crate) fn stop(&self) {
        self.stop.send_replace(true);
    }

    pub(crate) fn start(&self, home: PathBuf) -> io::Result<std::thread::JoinHandle<()>> {
        let service = self.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("bfg-scheduler".into())
            .spawn(move || {
                runtime.block_on(STOP.scope(service.stop.subscribe(), service.poll(&home)));
                runtime.shutdown_timeout(Duration::from_secs(2));
            })
    }

    async fn poll(&self, home: &Path) {
        loop {
            let projects = self.status().projects;
            for (index, project) in projects.iter().enumerate() {
                let _guard = self.polling.lock().await;
                if stopping() {
                    return;
                }
                self.state
                    .send_modify(|s| s.projects[index].state = State::Checking);
                let result = Box::pin(check(home, project)).await;
                let state = match result {
                    Ok(jobs::Tick::Done) => State::Idle,
                    Ok(jobs::Tick::Busy) => State::Busy,
                    Ok(jobs::Tick::Stopped) => State::Interrupted,
                    Err(_) => State::Error,
                };
                if state != project.state
                    && (state == State::Error || project.state == State::Error)
                {
                    let msg = if state == State::Error {
                        copy("schedule error", "ошибка расписания")
                    } else {
                        copy("schedule available again", "расписание снова доступно")
                    };
                    std::eprintln!(
                        "bfg daemon · {} {} · {msg}",
                        copy("project", "проект"),
                        project.id
                    );
                }
                self.state.send_modify(|s| s.projects[index].state = state);
            }
            self.state
                .send_modify(|s| s.rounds = s.rounds.saturating_add(1));
            tokio::select! {
                ()=shutdown()=>return,
                ()=tokio::time::sleep(Duration::from_secs(15))=>{}
            }
        }
    }
}

async fn check(home: &Path, p: &Project) -> Result<jobs::Tick, Error> {
    if home::project_id(&p.dir)? != p.id || !p.dir.is_dir() {
        return Err(Error::Invalid(copy(
            "Project directory has changed",
            "папка проекта изменилась",
        )));
    }
    let file = jobs::checked_dir(home, &p.dir)?.join("schedule.db");
    if !file.try_exists()? {
        return Ok(jobs::Tick::Done);
    }
    let mut db = jobs::open(home, &p.dir)?;
    jobs::tick(&mut db, home, &p.dir).await
}
