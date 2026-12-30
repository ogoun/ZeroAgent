//! Outbound connections from explicitly paired hosts.
mod console;
mod stage;
pub use console::{Console, ConsoleMode, ConsoleResult, Maintenance, Observation, ResumeAfter};
pub use stage::{Stage, Transfer};
pub mod install;
mod inventory;
pub use inventory::{Details, Inventory, Management, Platform, RecipeId, ServiceName, label};
mod pairing;
mod relay;
pub use relay::{RelayIssue, RelayRoute, bridge};
mod paths;
pub use paths::{ServicePaths, UnitPaths, location_key, location_path};
mod queue;
pub mod release;
pub use queue::{
    AptDiagnosis, AptFacts, Frequency, Job, Kind, Overview, Report, ResultRow, Schedule,
    ServiceState,
};
mod transport;
pub use pairing::{CommandSkip, Controller, Listener, Operator, Record, Request, Response, Status};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("Отправка уже зарегистрирована. Сверьте результат задания")]
    Duplicate,
    #[error("Такое задание уже ожидает выполнения или исполняется")]
    Busy,
    #[error("Не удалось настроить автозапуск Оператора при загрузке узла")]
    Autostart,
    #[error(transparent)]
    Boot(#[from] install::BootIssue),
    #[error(transparent)]
    Relay(#[from] RelayIssue),
    #[error("Проверьте файл разрешённых сценариев на узле")]
    Recipes,
    #[error("Состав группы или права изменились. Обновите список и подтвердите заново")]
    Changed,
    #[error("Проверка защищённого соединения Оператора не пройдена")]
    Untrusted,
    #[error("Узел недоступен")]
    Offline,
    #[error("Неверное сообщение Оператора")]
    Protocol,
    #[error("Время ожидания Оператора истекло")]
    Timeout,
    #[error("Такой узел уже существует или имя недопустимо")]
    Name,
    #[error("Приглашение просрочено, использовано или отозвано")]
    Invitation,
    #[error("Не удалось открыть защищённые данные Оператора")]
    Storage,
    #[error("Проверьте состояние узла и задания")]
    Job,
}
type Result<T> = std::result::Result<T, Error>;
