//! Peer connections use ZA_HOME. The standalone browser Relay uses only --config.
use crate::{
    config::load_config,
    memory::{KeyPlan, command_memory, reveal_once},
};
use std::collections::BTreeMap;
use std::{
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};
use za_peer::{Endpoint, Failure, Peer};
mod project;
pub(crate) use project::task::{TaskMode, record_result};

#[derive(Debug, clap::Subcommand)]
pub enum Command {
    /// Serve the browser Relay, independent of the peer network.
    ServeUi {
        #[arg(long)]
        config: std::path::PathBuf,
    },
    /// Показать подключённые узлы. Временное имя не занимает имя основного соединения.
    List,
    /// Держать соединение до Ctrl+C, переподключаться при потере сети.
    Connect,
    /// Показать псевдонимы доступных проектов на узле.
    Projects { peer: String },
    /// Проверить опубликованную модель и доступность исполнителя без запуска задачи.
    Resources {
        peer: String,
        project: String,
        /// Проверить режим вопросов без инструментов вместо задания на чтение.
        #[arg(long)]
        chat: bool,
    },
    /// Выполнить один запрос в режиме чтения на локальной модели другого узла.
    Task {
        peer: String,
        project: String,
        goal: String,
        #[arg(long)]
        done_when: String,
        #[arg(long, default_value_t = 8192)]
        budget: u64,
        #[arg(long)]
        command_id: Option<uuid::Uuid>,
    },
    /// Заголовки событий в JSONL. --follow продолжает с последнего выведенного seq.
    Events {
        peer: String,
        project: String,
        #[arg(long, default_value_t = 0)]
        after: u64,
        #[arg(long)]
        follow: bool,
    },
    /// Скачать файл в новый файл текущего проекта, продолжить оборванную передачу.
    Fetch {
        peer: String,
        project: String,
        file: String,
        #[arg(long)]
        output: String,
    },
    /// Передать файл в существующий каталог incoming проекта без перезаписи.
    Push {
        peer: String,
        project: String,
        file: String,
        #[arg(long)]
        output: String,
        #[arg(long)]
        command_id: Option<uuid::Uuid>,
    },
    /// Поддерживать связь с запуском. После 12 с без подтверждения цель ставит запуск на паузу.
    Guard {
        peer: String,
        project: String,
        run: uuid::Uuid,
        #[arg(long)]
        generation: u64,
    },
    /// Передать pause или cancel для указанного поколения запуска.
    Control {
        peer: String,
        project: String,
        run: uuid::Uuid,
        #[arg(value_enum)]
        action: project::Action,
        #[arg(long)]
        generation: u64,
        #[arg(long)]
        command_id: Option<uuid::Uuid>,
    },
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    address: String,
    name: String,
    key_ref: String,
    certificate: Option<std::path::PathBuf>,
    #[serde(default)]
    projects: BTreeMap<String, project::Share>,
}

impl Settings {
    fn parse(s: &str) -> Result<Self, Failure> {
        let cfg: Self = toml::from_str(s).map_err(|_| Failure::Address)?;
        if !za_peer::valid_name(&cfg.name)
            || cfg.projects.len() > 64
            || cfg
                .projects
                .iter()
                .any(|(name, share)| !za_peer::valid_name(name) || !share.path.is_absolute())
            || cfg.key_ref.is_empty()
            || cfg.key_ref.len() > 128
            || !cfg
                .key_ref
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        {
            return Err(Failure::Address);
        }
        Ok(cfg)
    }

    fn load(home: &Path) -> Result<(Self, Endpoint), Failure> {
        let cfg = Self::parse(
            &std::fs::read_to_string(home.join("relay.toml")).map_err(|_| Failure::Address)?,
        )?;
        let pem = cfg
            .certificate
            .as_ref()
            .map(|file| std::fs::read(home.join(file)))
            .transpose()
            .map_err(|_| Failure::Certificate)?;
        let endpoint = Endpoint::new(&cfg.address, pem.as_deref())?;
        Ok((cfg, endpoint))
    }

    async fn open(&self, home: &Path, endpoint: &Endpoint, name: &str) -> Result<Peer, Failure> {
        let cfg = load_config(home).map_err(|_| Failure::Address)?;
        if !cfg.memory.as_ref().is_some_and(|m| m.enabled) {
            return Err(Failure::Authentication);
        }
        let verified = endpoint.verify(name).await?;
        let (memory, _mask) = command_memory(home, &cfg, None).await;
        let plan = KeyPlan {
            names: vec![self.key_ref.clone()],
            subscription: None,
        };
        let keys = reveal_once(&memory, &plan, None).await;
        let token = keys
            .values()
            .get(&self.key_ref)
            .ok_or(Failure::Authentication)?;
        verified.authenticate(token).await
    }
}

fn message(err: Failure) -> &'static str {
    match err {
        Failure::Address => "проверьте relay.toml в ZA_HOME, адрес wss://, имя узла и config.toml",
        Failure::Authentication => {
            "ключ недоступен или отвергнут. Проверьте [memory], ZA_MEMORY_TOKEN, key_ref в Vault и токен сервера"
        }
        Failure::Connection => "сеть недоступна или соединение прервано",
        Failure::Certificate => "проверка сертификата или имени сервера не прошла",
        Failure::Duplicate => "имя узла уже занято",
        Failure::Busy => "сервер занят",
        Failure::Offline => "узел недоступен",
        Failure::Refused => "цель отклонила запрос. Проверьте проект, права и состояние запуска",
        Failure::Protocol => "неожиданный ответ relay",
    }
}

fn delay_ms(attempt: u32, random: u32) -> u64 {
    let ms = 1000u64 << attempt.min(6);
    ms / 2 + u64::from(random) % (ms / 2 + 1)
}

impl Command {
    pub async fn run(self) -> ExitCode {
        tokio::select! {
            result=self.execute()=>match result{
                Ok(())=>ExitCode::SUCCESS,
                Err(err)=>{eprintln!("bfg relay: {err}");ExitCode::FAILURE}
            },
            result=tokio::signal::ctrl_c()=>if result.is_ok(){ExitCode::SUCCESS}else{ExitCode::FAILURE}
        }
    }

    async fn execute(&self) -> Result<(), String> {
        // A system service can legitimately have no HOME or user profile.
        if let Self::ServeUi { config } = self {
            return crate::ui::gateway::serve(config)
                .await
                .map_err(|e| e.to_string());
        }
        let home = crate::home::za_home().map_err(|e| e.to_string())?;
        self.peer(&home).await.map_err(|e| message(e).to_owned())
    }

    async fn peer(&self, home: &Path) -> Result<(), Failure> {
        let (cfg, endpoint) = Settings::load(home)?;
        if !matches!(self, Self::List | Self::Connect) {
            return project::client(self, home, &cfg, &endpoint).await;
        }
        if matches!(self, Self::List) {
            let name = format!(
                "list-{:016x}",
                getrandom::u64().map_err(|_| Failure::Connection)?
            );
            let mut peer = cfg.open(home, &endpoint, &name).await?;
            for item in peer.peers().await? {
                if item != name {
                    println!("{item}");
                }
            }
            return Ok(());
        }
        let mut attempt = 0u32;
        loop {
            let err = match cfg.open(home, &endpoint, &cfg.name).await {
                Ok(peer) => {
                    eprintln!("bfg relay: подключён {}. Ctrl+C для отключения.", cfg.name);
                    let since = Instant::now();
                    let result = project::serve(peer, home).await;
                    if since.elapsed() >= Duration::from_secs(30) {
                        attempt = 0;
                    }
                    result.err().unwrap_or(Failure::Connection)
                }
                Err(f) => f,
            };
            if !matches!(err, Failure::Connection | Failure::Busy)
                && !(err == Failure::Duplicate && attempt > 0)
            {
                return Err(err);
            }
            let delay = delay_ms(attempt, getrandom::u32().map_err(|_| Failure::Connection)?);
            eprintln!("bfg relay: {}. Повтор через {delay} мс.", message(err));
            attempt = attempt.saturating_add(1);
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
    }
}

pub(crate) use project::{browser, observe_stop};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_allows_a_reference_only() {
        let text = "address='wss://localhost'\nname='station'\nkey_ref='relay-main'\n";
        assert!(Settings::parse(text).is_ok());
        for extra in ["token='x'", "skip_tls=true", "insecure=true"] {
            assert!(Settings::parse(&format!("{text}{extra}")).is_err());
        }
        assert!(Settings::parse(&text.replace("station", "../outside")).is_err());
    }
    #[test]
    fn bounded_jitter() {
        for n in 0..=32 {
            let d = delay_ms(n, 0);
            assert_eq!(d, 500 << n.min(6));
            assert!(delay_ms(n, 1) > d && delay_ms(n, u32::MAX) <= d * 2);
        }
        assert_eq!(delay_ms(u32::MAX, 0), 32000);
    }
}
