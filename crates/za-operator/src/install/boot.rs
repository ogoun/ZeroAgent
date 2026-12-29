//! Only a closed set of diagnostics may pass from the SSH channel to the UI.
use super::Failure;

#[derive(
    Debug, Copy, Clone, thiserror::Error, serde::Serialize, serde::Deserialize, PartialEq, Eq,
)]
pub enum BootIssue {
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

pub(super) fn failure(data: &[u8]) -> Failure {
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
    Failure::Join
}

#[test]
fn only_known_ssh_diagnostics_leave_the_installer() {
    let output = format!(
        "untrusted output\r\n{}\r\n",
        BootIssue::SystemManager.marker()
    );
    assert!(matches!(
        failure(output.as_bytes()),
        Failure::Boot(BootIssue::SystemManager)
    ));
    assert!(matches!(
        failure(b"BFG_BOOT_ERROR \"untrusted\""),
        Failure::Join
    ));
    assert!(matches!(
        failure(b"BFG_BOOT_UNAVAILABLE\r\n"),
        Failure::Autostart
    ));
}
