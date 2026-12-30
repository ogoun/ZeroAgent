//! Only a closed set of diagnostics may pass from the SSH channel to the UI.
use super::Failure;

#[derive(
    Debug, Copy, Clone, thiserror::Error, serde::Serialize, serde::Deserialize, PartialEq, Eq,
)]
pub enum BootIssue {
    #[error(transparent)]
    Relay(crate::RelayIssue),
    #[error(
        "Файл передан. SSH не подтвердил запуск Оператора. Проверьте разрешение на выполнение команд для этой учётной записи."
    )]
    SshExec,
    #[error(
        "Канал SSH закрылся до подтверждения установки. Проверьте состояние службы и регистрацию узла перед повтором."
    )]
    SshClosed,
    #[error(
        "Процесс установки завершился без подтверждения автозапуска. Проверьте службу Оператора и журнал ОС на узле."
    )]
    NoAck,
    #[error(
        "Автозапуск Оператора уже настроен, но в выбранном каталоге нет его профиля. Проверьте учётную запись SSH и ZA_HOME службы. Существующая служба сохранена."
    )]
    ExistingService,
    #[error(
        "Оператор сообщил об установке, но агент не получил подтверждённый ответ узла. Проверьте состояние службы и привязку к этому агенту."
    )]
    NotSeen,
    #[error(
        "Оператор не смог запуститься на узле. Проверьте права на запуск, архитектуру и совместимость системных библиотек."
    )]
    Launch,
    #[error(
        "Оператор не смог разобрать приглашение. Проверьте версии bfg на обеих сторонах и передачу стандартного ввода по SSH."
    )]
    Invitation,
    #[error(
        "Оператор не получил приглашение на стандартном вводе. Проверьте, не читает ли его сценарий входа SSH."
    )]
    InvitationInput,
    #[error(
        "Срок приглашения истёк по часам узла. Сверьте UTC с агентом и повторите подключение с новым приглашением. Срок действия 10 минут."
    )]
    InvitationExpired,
    #[error(
        "По часам узла приглашение ещё не выдано. Узел отстаёт от агента. Сверьте UTC и синхронизацию времени на обеих сторонах."
    )]
    InvitationEarly,
    #[error("Оператор получил недопустимый адрес агента. Проверьте адрес и порт подключения.")]
    InvitationAddress,
    #[error(
        "Оператор получил некорректный адрес Relay. Укажите HTTPS-адрес без пути и параметров."
    )]
    RelayAddress,
    #[error(
        "Не прошла взаимная проверка сертификатов Оператора и агента. Проверьте время и привязку узла."
    )]
    ControllerTls,
    #[error(
        "Установщик не нашёл абсолютный путь к данным Оператора. Проверьте ZA_HOME или домашний каталог в неинтерактивном сеансе SSH."
    )]
    Home,
    #[error(
        "Оператор не смог прочитать или сохранить локальный профиль. Проверьте доступ к домашнему каталогу и свободное место."
    )]
    Profile,
    #[error("Замена отменена. На узле выполняется задание или ожидается доставка его результата.")]
    Busy,
    #[error(
        "Нет подтверждённой установки этого Оператора. Проверьте учётную запись SSH, имя узла и службу автозапуска."
    )]
    Ownership,
    #[error(
        "Связь с агентом не подтверждена. Проверьте обратный маршрут или HTTPS и WebSocket через Relay."
    )]
    Route,
    #[error(
        "Не удалось восстановить прежнюю установку. Проверьте службу и резервный файл bfg.previous на узле."
    )]
    Rollback,
    #[error(
        "Системный systemd недоступен. Проверьте на узле командой systemctl --system show -p Version."
    )]
    SystemManager,
    #[error(
        "Недоступен systemd пользователя SSH. Проверьте systemctl --user show -p Version и наличие сеанса через loginctl."
    )]
    UserManager,
    #[error(
        "Не удалось включить запуск без входа. Проверьте разрешение на loginctl enable-linger для пользователя SSH."
    )]
    Linger,
    #[error(
        "Обнаружена другая служба zeroagent-operator.service или её переопределение. Проверьте systemctl cat zeroagent-operator.service и systemctl --user cat zeroagent-operator.service."
    )]
    Conflict,
    #[error(
        "Проверьте владельца и права доступа к каталогу Оператора, профилю и каталогу служб systemd."
    )]
    Files,
    #[error(
        "systemd не подтвердил включение zeroagent-operator.service. Проверьте права на включение службы и журнал systemd."
    )]
    Enable,
    #[error(
        "Планировщик заданий Windows не подтвердил создание задания ZeroAgent Operator. Проверьте права на запуск при загрузке."
    )]
    Scheduler,
}

impl BootIssue {
    pub fn english(self) -> &'static str {
        match self {
            Self::Relay(issue) => issue.english(),
            Self::ExistingService => {
                "The Operator already starts at boot but its profile was not found here. Check the SSH account and service ZA_HOME. The existing startup entry was preserved."
            }
            Self::SshExec => {
                "Upload verified. SSH did not acknowledge the Operator command. Check whether this account can execute commands."
            }
            Self::SshClosed => {
                "SSH closed before installation was confirmed. Check service status and node registration before retrying."
            }
            Self::NoAck => {
                "The installer exited without confirming startup. Check the Operator service and system logs on the node."
            }
            Self::NotSeen => {
                "The Operator reported installation but the agent did not receive a verified check-in. Check service status and pairing with this agent."
            }
            Self::Launch => {
                "The Operator could not start on the node. Check execute permissions, architecture and system library compatibility."
            }
            Self::Invitation => {
                "The Operator could not parse the invitation. Check bfg versions and SSH standard input forwarding."
            }
            Self::InvitationInput => {
                "No invitation arrived on the Operator's standard input. Check whether an SSH login script consumes it."
            }
            Self::InvitationExpired => {
                "The invitation has expired according to the node. Compare UTC clocks and retry with a new invitation. Invitations last 10 minutes."
            }
            Self::InvitationEarly => {
                "The node clock is behind the agent. The invitation is not yet valid. Check UTC and clock synchronization at both ends."
            }
            Self::InvitationAddress => {
                "The Operator received an invalid agent address. Check the connection address and port."
            }
            Self::RelayAddress => {
                "The Operator received an invalid Relay address. Use an HTTPS origin without a path or query."
            }
            Self::ControllerTls => {
                "Mutual TLS between the Operator and the agent failed. Check clocks and node pairing."
            }
            Self::Home => {
                "The installer could not determine an absolute Operator data path. Check ZA_HOME or the home directory in the non-interactive SSH session."
            }
            Self::Profile => {
                "The Operator could not load or save its profile. Check home directory access and free space."
            }
            Self::Busy => "An active job or a pending receipt prevents replacement.",
            Self::Ownership => {
                "Could not verify the previous installation. Check the SSH account, node name and boot service."
            }
            Self::Route => {
                "Could not contact the agent. Check the return route or HTTPS and WebSocket via Relay."
            }
            Self::Rollback => {
                "Could not restore the previous installation. Check the service and bfg.previous on the node."
            }
            Self::SystemManager => {
                "The system manager is unavailable. Check systemctl --system show -p Version on the node."
            }
            Self::UserManager => {
                "The SSH account has no user systemd connection. Check systemctl --user show -p Version and the session in loginctl."
            }
            Self::Linger => {
                "Could not enable startup before sign-in. Check permission to run loginctl enable-linger for the SSH account."
            }
            Self::Conflict => {
                "Another zeroagent-operator.service or an override exists. Check systemctl cat zeroagent-operator.service and systemctl --user cat zeroagent-operator.service."
            }
            Self::Files => {
                "Check ownership and permissions on the Operator directory, its profile and the systemd unit directory."
            }
            Self::Enable => {
                "systemd did not confirm enabling zeroagent-operator.service. Check service permissions and the systemd journal."
            }
            Self::Scheduler => {
                "Windows Task Scheduler did not confirm registration of ZeroAgent Operator. Check permission to register a boot task."
            }
        }
    }

    pub fn marker(self) -> String {
        format!(
            "BFG_BOOT_ERROR {}",
            serde_json::to_string(&self).expect("unit variant")
        )
    }
}

pub(super) fn failure(data: &[u8], status: u32) -> Failure {
    for line in data.split(|&v| v == b'\n').map(<[u8]>::trim_ascii) {
        if line == b"BFG_BOOT_UNAVAILABLE" {
            return Failure::Autostart;
        }
        if let Some(code) = line.strip_prefix(b"BFG_BOOT_ERROR ")
            && let Ok(issue) = serde_json::from_slice::<BootIssue>(code)
        {
            return Failure::Boot(issue);
        }
    }
    match status {
        126 | 127 => Failure::Boot(BootIssue::Launch),
        _ => Failure::Boot(BootIssue::NoAck),
    }
}

#[test]
fn only_known_ssh_diagnostics_leave_the_installer() {
    let output = format!(
        "untrusted output\r\n{}\r\n",
        BootIssue::SystemManager.marker()
    );
    assert!(matches!(
        failure(output.as_bytes(), 1),
        Failure::Boot(BootIssue::SystemManager)
    ));
    assert!(matches!(
        failure(b"BFG_BOOT_ERROR \"untrusted\"", 1),
        Failure::Boot(BootIssue::NoAck)
    ));
    assert!(matches!(
        failure(b"BFG_BOOT_UNAVAILABLE\r\n", 1),
        Failure::Autostart
    ));
    for issue in [
        BootIssue::Relay(crate::RelayIssue::Forbidden),
        BootIssue::Invitation,
        BootIssue::InvitationInput,
        BootIssue::InvitationExpired,
        BootIssue::InvitationEarly,
        BootIssue::InvitationAddress,
        BootIssue::RelayAddress,
        BootIssue::Profile,
        BootIssue::ControllerTls,
        BootIssue::Home,
        BootIssue::ExistingService,
    ] {
        let output = format!("untrusted output\n{}\r\n", issue.marker());
        assert!(matches!(failure(output.as_bytes(),1),Failure::Boot(v) if v==issue));
        assert!(!issue.english().is_empty());
    }
    assert!(matches!(
        failure(br#"BFG_BOOT_ERROR {"Relay":"external text"}"#, 1),
        Failure::Boot(BootIssue::NoAck)
    ));
    assert!(matches!(
        failure(b"", 127),
        Failure::Boot(BootIssue::Launch)
    ));
}
