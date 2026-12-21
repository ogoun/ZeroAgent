//! Роли и статусы run.

use serde::{Deserialize, Serialize};

/// Роль run в дереве.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunRole {
    Top,
    Orchestrator,
    Worker,
}

/// Статус run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    Pausing,
    Paused,
    Cancelling,
    BlockedOnBudget,
    Done,
    Partial,
    Blocked,
    Failed,
    Cancelled,
}

/// Причины паузы run: поле `reason` события `run.status` при переходе в `paused`.
///
/// Значения — часть протокола: их читают UI, статус и автоподъём после старта,
/// поэтому менять строки нельзя.
pub mod pause_reason {
    /// Нужно решение человека: исход `NonIdempotent`-эффекта неизвестен.
    pub const NEEDS_DECISION: &str = "needs_decision";
    /// Записанный в журнале эффект расходится с тем, что run делает сейчас.
    pub const REPLAY_MISMATCH: &str = "replay_mismatch";
    /// Заявка в очереди к модели ждала дольше `max_wait` (RES-007).
    pub const QUEUE: &str = "queue";
    /// Не хватает ресурса узла: RAM, VRAM, места на диске (RES-012).
    pub const RESOURCE: &str = "resource";
    /// Провайдер модели недоступен или отказал, повторы исчерпаны (MDL-016).
    pub const PROVIDER: &str = "provider";
    /// Отправку облачной модели остановила локальная проверка данных (MDL-017).
    pub const PRIVACY: &str = "privacy";
    /// Дневной бюджет облачной группы исчерпан (RES-004, `QueueError::BudgetExhausted`).
    pub const BUDGET: &str = "budget";
    /// Пауза по команде пользователя (`RunControl::pause`, Ctrl+C).
    pub const COMMAND: &str = "command";
    /// Модель спросила пользователя (`ask_user`), ждём ответа.
    pub const NEEDS_INPUT: &str = "needs_input";
    /// Вызов инструмента ждёт одобрения человека.
    pub const NEEDS_APPROVAL: &str = "needs_approval";
    /// Ждём внешнего результата или таймера.
    pub const WAITING: &str = "waiting";
    /// Внутренняя ошибка рантайма или модели, не относящаяся к провайдеру.
    pub const INTERNAL: &str = "internal";
    /// Контекст модели переполнен.
    pub const CONTEXT: &str = "context";
    /// Модель отказалась отвечать (`finish = Refusal` или фильтр содержимого).
    pub const REFUSAL: &str = "refusal";
    /// Подряд ошибки инструментов одного класса (R1-B2 D57).
    pub const TOOL_ERRORS: &str = "tool_errors";
    /// Модель зациклилась: повтор текста или бесконечное рассуждение (R1-B2 D58, D59, D61).
    pub const MODEL_LOOP: &str = "model_loop";
    /// Разовый сбой журнала посреди шага (R1-C1 D72): пауза только статусом, без
    /// снимка; resume реплеит шаг с последнего снимка.
    pub const STORE: &str = "store";
    /// Первый вызов `Exec` в недоверенном проекте ждёт решения о доверии (R1-C1 D83).
    pub const NEEDS_TRUST: &str = "needs_trust";
}

/// Причины `Ask` политики (R1-C1 D80): поле `reasons` payload прерывания одобрения.
/// Порядок констант — порядок причин в payload (Ruling 1.5).
///
/// Значения — часть протокола (их читают CLI и UI), менять строки нельзя.
pub mod approval_reason {
    /// Режим run требует одобрения.
    pub const MODE: &str = "mode";
    /// Сработало правило `ask`.
    pub const RULE: &str = "rule";
    /// Путь вне проекта без гранта (D77).
    pub const OUTSIDE_PROJECT: &str = "outside_project";
    /// Контекст run помечен недоверенным содержимым (D82).
    pub const TAINTED: &str = "tainted";
    /// Необратимая команда (D81).
    pub const IRREVERSIBLE: &str = "irreversible";
    /// Запрос гранта (`request_grant`, D78).
    pub const GRANT: &str = "grant";
}

/// Причины отказа политики (R1-C1 D79, D80, D83): текст результата `denied: <причина>`.
///
/// Значения — часть протокола, менять строки нельзя.
pub mod deny_reason {
    /// Нативная запись в защищённый путь (D79) или любой доступ к защищённому месту
    /// памяти: `ZA_HOME`, `~/.zeroaimemory/` (R1-M D157).
    pub const PROTECTED_PATH: &str = "protected path";
    /// Вызов клиента памяти `zam` в `bash` (R1-M D158): встроенный запрет, его не снимают
    /// правила, гранты и `bypass`.
    pub const MEMORY_CLIENT: &str = "memory client";
    /// Сработало правило `deny` (D80).
    pub const POLICY_RULE: &str = "policy rule";
    /// Пользователь отказал проекту в доверии (D83).
    pub const UNTRUSTED_PROJECT: &str = "untrusted project";
}

/// Метки необратимых команд (R1-C1 D81): поле `irreversible` payload прерывания.
///
/// Значения — часть протокола, менять строки нельзя.
pub mod irreversible {
    /// Удаление файлов: `rm -r`/`-f`, `find -delete`, `Remove-Item -Recurse`.
    pub const DELETE: &str = "delete";
    /// Сброс рабочей копии git: `reset --hard`, `checkout .`, `clean -f`.
    pub const GIT_RESET: &str = "git_reset";
    /// Принудительный `git push`.
    pub const GIT_FORCE_PUSH: &str = "git_force_push";
    /// Публикация пакета или образа.
    pub const PUBLISH: &str = "publish";
    /// Изменение инфраструктуры: `terraform apply`, `kubectl delete`.
    pub const INFRA: &str = "infra";
    /// `DROP TABLE`, `TRUNCATE` в клиенте СУБД.
    pub const SQL_DROP: &str = "sql_drop";
    /// Применение или откат миграций базы данных.
    pub const MIGRATION: &str = "migration";
    /// Перенаправление `>` в путь вне проекта: там нет чекпоинта.
    pub const OVERWRITE: &str = "overwrite";
    /// Команда не разобрана: неизвестное считается необратимым.
    pub const UNPARSED: &str = "unparsed";
    /// Интерпретатор исполняет код из stdin или конвейера; запуск процесса методом .NET.
    pub const EXEC_UNTRUSTED: &str = "exec_untrusted";
    /// `git config` с ключом, исполняющим код или меняющим поведение git.
    pub const GIT_CONFIG_EXEC: &str = "git_config_exec";
}

/// Происхождения недоверенного содержимого (R1-C1 D82): `LoopState.taint` и первая
/// строка `[untrusted content: <origin>]` результата.
///
/// Значения — часть протокола, менять строки нельзя.
pub mod taint_origin {
    /// Прочитан путь вне проекта, в том числе по гранту.
    pub const OUTSIDE_PROJECT: &str = "outside_project";
    /// Проект не доверен (D83).
    pub const UNTRUSTED_PROJECT: &str = "untrusted_project";
    /// Вывод сетевой команды.
    pub const NETWORK: &str = "network";
    /// Инструмент сам пометил результат недоверенным.
    pub const TOOL: &str = "tool";
    /// Содержимое из сети, полученное через шлюз `za-web` (R1-C2 D110).
    pub const WEB: &str = "web";
    /// Неинструктивные данные от другого участника дерева.
    pub const PEER: &str = "peer";
    /// Текст, выбранный пользователем в браузере.
    pub const ATTACHMENT: &str = "attachment";
}

/// Исход обращения сетевого шлюза (R1-C2 D112): поле `outcome` события `web.request`.
///
/// Значения — часть протокола, менять строки нельзя.
pub mod net_outcome {
    /// Ответ получен.
    pub const OK: &str = "ok";
    /// Обращение отклонено до соединения: адрес, порт, правило, `robots.txt`.
    pub const BLOCKED: &str = "blocked";
    /// Сбой соединения, тайм-аут или ошибка ответа.
    pub const ERROR: &str = "error";
}

/// Причина L0 в поле reason события memory.unavailable. Старые события без причины.
pub mod memory_l0 {
    /// У запуска нет области чтения памяти.
    pub const DISABLED: &str = "disabled";
    /// Запуск в автономном режиме с отложенной записью.
    pub const DEFERRED: &str = "deferred";
    /// Чтение было запрошено, но при старте порт перешёл на L0.
    pub const UNAVAILABLE: &str = "unavailable";
}

/// Optional diagnosis for a refused memory tool. Only fixed values cross
/// the journal boundary. Missing and inaccessible references are indistinguishable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryRefusal {
    Arguments,
    AccessOrReference,
    SearchRequired,
    Unavailable,
    Timeout,
    Busy,
    Authentication,
    Request,
    Response,
    Write,
}

/// Исход записи в память (R1-M D153): поле `outcome` события `memory.write`.
///
/// Значения — часть протокола, менять строки нельзя.
pub mod memory_outcome {
    /// Сервер принял запись.
    pub const WRITTEN: &str = "written";
    /// Повтор с тем же ключом идемпотентности или ревизией: запись уже есть.
    pub const UNCHANGED: &str = "unchanged";
    /// Запись встала в outbox и уйдёт позже (D165).
    pub const QUEUED: &str = "queued";
    /// Шлюз записи отказал (D163), сеть не трогалась.
    pub const REFUSED: &str = "refused";
}

/// Повод снимка сессии памяти (R1-M D138, D149, D167): поле `trigger` тела
/// `PUT /sessions/{id}/snapshot` и события `memory.snapshot_sent`; значения — из списка
/// ZAM (`manual`, `pre_compact`, `post_compact`, `stop`, `session_end`, `catch_up`).
///
/// Значения — часть протокола, менять строки нельзя.
pub mod snapshot_trigger {
    /// Промежуточный снимок при приближении к лимиту.
    pub const MANUAL: &str = "manual";
    /// История ещё доступна до вызова компакции.
    pub const PRE_COMPACT: &str = "pre_compact";
    /// После компакции истории.
    pub const POST_COMPACT: &str = "post_compact";
    /// Пауза run: Ctrl+C, `blocked`.
    pub const STOP: &str = "stop";
    /// Конец run (конечный статус).
    pub const SESSION_END: &str = "session_end";
    /// Догоняющий снимок брошенного прошлого run (D167).
    pub const CATCH_UP: &str = "catch_up";
}

/// Источник скилла (R1-C2): поле `source` каталога и событий `skill.*`.
///
/// Значения — часть протокола, менять строки нельзя.
pub mod skill_source {
    /// `ZA_HOME/skills`.
    pub const USER: &str = "user";
    /// Поставка: core pack.
    pub const BUNDLED: &str = "bundled";
    /// Дополнительный каталог из глобальной конфигурации.
    pub const EXTRA: &str = "extra";
    /// Доверенное дерево проекта.
    pub const PROJECT: &str = "project";
}

/// Кто загрузил скилл (R1-C2 D118, D119): поле `by` события `skill.activated` и
/// `ActiveSkill` снимка run.
///
/// Значения — часть протокола, менять строки нельзя.
pub mod skill_by {
    /// Модель вызовом `activate_skill`.
    pub const MODEL: &str = "model";
    /// Пользователь командой `/имя` в задаче или вводе.
    pub const USER: &str = "user";
    /// Роутер карточек tier small (D119).
    pub const ROUTER: &str = "router";
}

/// Источник очищенного ввода (R1-C2 D102): поле `source` событий `input.cleaned` и
/// `input.masked` (R1-M).
///
/// Значения — часть протокола, менять строки нельзя.
pub mod input_source {
    /// Задача run.
    pub const TASK: &str = "task";
    /// Ввод пользователя или поправка из `inbox`.
    pub const INPUT: &str = "input";
    /// Текст файла инструкций проекта: `AGENTS.md`, без него — `CLAUDE.md`.
    pub const AGENTS_MD: &str = "agents_md";
    pub const ATTACHMENT: &str = "attachment";
}

/// Вид чекпоинта (R1-C1 D89): поле `kind` события `checkpoint.created`.
///
/// Значения — часть протокола, менять строки нельзя.
pub mod checkpoint_kind {
    /// Коммит git под `refs/zero-agent/checkpoints/…`.
    pub const GIT: &str = "git";
    /// Копия затронутых файлов с манифестом.
    pub const FILES: &str = "files";
    /// Чекпоинт не сделан; причина — в `reason`.
    pub const SKIPPED: &str = "skipped";
}

/// Причина чекпоинта вида `skipped` (R1-C1 D89): поле `reason` события
/// `checkpoint.created`.
///
/// Значения — часть протокола, менять строки нельзя.
pub mod checkpoint_reason {
    /// git не уложился в `CHECKPOINT_TIMEOUT`; до конца run чекпоинты git не делаются.
    pub const SLOW: &str = "slow";
    /// В корне проекта нет `.git` или проект недоверен (`Exec`).
    pub const NO_GIT: &str = "no_git";
    /// git нет в `PATH`.
    pub const GIT_NOT_FOUND: &str = "git_not_found";
    /// git отказал по владельцу репозитория (`safe.directory` не трогается).
    pub const GIT_UNSAFE_DIRECTORY: &str = "git_unsafe_directory";
    /// Прочий отказ git (подробности — в логе).
    pub const GIT_ERROR: &str = "git_error";
    /// Сбой ввода-вывода при копии файлов (подробности — в логе).
    pub const IO_ERROR: &str = "io_error";
    /// Новых байт больше предела чекпоинта.
    pub const TOO_LARGE: &str = "too_large";
    /// Базовый снимок своего хранилища ещё наполняется порциями: следующие чекпоинты
    /// продолжат.
    pub const BASE_PENDING: &str = "base_pending";
}

/// Действия журнала аудита (R1-C1 D91): поле `action` записи `audit`.
///
/// Значения — часть протокола, менять строки нельзя.
pub mod audit_action {
    /// Запрос к опубликованному проекту и квитанция команды через relay.
    pub const PEER_ACCESS: &str = "peer.access";
    pub const PEER_CONTROL: &str = "peer.control";
    pub const PEER_TASK: &str = "peer.task";
    pub const PEER_RESULT: &str = "peer.result";
    pub const PEER_UPLOAD: &str = "peer.upload";
    /// Решение о прерывании одобрения.
    pub const APPROVAL_RESOLVED: &str = "approval.resolved";
    /// Выдан грант доступа вне проекта.
    pub const GRANT_ADDED: &str = "grant.added";
    /// Проекту дано доверие.
    pub const TRUST_GRANTED: &str = "trust.granted";
    /// Доверие к проекту отозвано.
    pub const TRUST_REVOKED: &str = "trust.revoked";
    /// Явный выбор режима для следующих сеансов терминала в этом проекте.
    pub const TERMINAL_MODE: &str = "terminal.mode";
    /// Явное согласие на обновление карты при старте полной памяти.
    pub const CODE_SYNC: &str = "terminal.code_sync";
    /// Отпечаток области диалога и ссылки на завершённые запуски, без текста.
    pub const TERMINAL_CONTEXT: &str = "terminal.context";
    /// Загружена политика с новым хэшем.
    pub const POLICY_LOADED: &str = "policy.loaded";
    /// Рабочая копия восстановлена из чекпоинта.
    pub const CHECKPOINT_RESTORED: &str = "checkpoint.restored";
    /// Экспозиция Rule of Two (R1-C2 D106): запись аудита, не причина одобрения —
    /// вызов идёт по режиму (решение заказчика 2026-11-11).
    pub const RULE_OF_TWO: &str = "rule_of_two";
    /// Раскрыт ключ из Vault памяти (R1-M D143): `name`, `scope`, `item`, `session`; значения
    /// нет.
    pub const SECRET_REVEALED: &str = "secret.revealed";
}

/// Детекторы зацикливания: поле `detector` события `loop.detected` (R1-B2 D63) и
/// причина перехода run в `blocked` по детектору (D54–D56); у исхода `degenerate`
/// события `turn.finished` — поле `detector` (D69).
///
/// Значения — часть протокола (их читают UI и инспектор), менять строки нельзя.
pub mod detector {
    /// Один и тот же вызов пятый раз подряд в окне ходов (D54).
    pub const REPEAT: &str = "repeat";
    /// Цикл ходов `X,Y,X,Y` или `X,Y,Z,X,Y,Z` без новых результатов (D55).
    pub const CYCLE: &str = "cycle";
    /// Ходы подряд без прогресса (D56).
    pub const STALL: &str = "stall";
    /// Повтор текста в стриме (D58); тот же хвост у квитанции `interrupted:repetition`.
    pub const REPETITION: &str = "repetition";
    /// Бесконечное рассуждение (D59); тот же хвост у квитанции `interrupted:thinking`.
    pub const THINKING: &str = "thinking";
    /// Обещание без действия: ход без вызовов с оборотом «I will…» (D60).
    pub const PROMISE: &str = "promise";
    /// Ошибки подряд у инструментов одного класса (D57).
    pub const TOOL_ERRORS: &str = "tool_errors";
    /// Ходы подряд с неразобранными вызовами — порча JSON (D61).
    pub const PARSE_ERRORS: &str = "parse_errors";
}

/// Действие детектора: поле `action` события `loop.detected` (R1-B2 D63).
///
/// Значения — часть протокола (их читают UI и инспектор), менять строки нельзя.
pub mod detector_action {
    /// Прошлый результат показан без исполнения (D54).
    pub const REUSE: &str = "reuse";
    /// Вызов отклонён без исполнения (D54).
    pub const REJECT: &str = "reject";
    /// Управляющее сообщение модели (D54, D55, D60).
    pub const NUDGE: &str = "nudge";
    /// Run — `blocked` (D54–D56).
    pub const BLOCK: &str = "block";
    /// Повтор хода с другими параметрами (D58, D59).
    pub const RETRY: &str = "retry";
    /// Run — `paused` (D57–D59, D61).
    pub const PAUSE: &str = "pause";
    /// Пауза перед следующим вызовом модели (D57).
    pub const SLEEP: &str = "sleep";
    /// Аварийная компакция на ближайшей границе (D61).
    pub const COMPACT: &str = "compact";
}

/// Вид события `context.alert`: поле `kind` (R1-B2 D43, D45, D62, D70).
///
/// Значения — часть протокола (их читают UI и инспектор), менять строки нельзя.
pub mod alert_kind {
    /// Числовой ответ расходится с локальным OCR. В событие не попадают сами цифры.
    pub const IMAGE_NUMBER_MISMATCH: &str = "image_number_mismatch";
    /// Запрещён запуск внешнего клиента. Состояние сервера при этом не проверялось.
    pub const MEMORY_CLIENT_DENIED: &str = "memory_client_denied";
    /// Эндпоинт не сообщил размер окна, принят по умолчанию (D43).
    pub const N_CTX_UNKNOWN: &str = "n_ctx_unknown";
    /// Окно сменилось на resume (D43).
    pub const N_CTX_CHANGED: &str = "n_ctx_changed";
    /// Расход хода меньше половины оценки: вероятна обрезка сервером (D43).
    pub const TRUNCATION_SUSPECTED: &str = "truncation_suspected";
    /// Файл выгрузки не записан, удаление пропущено (D45).
    pub const PRUNE_FAILED: &str = "prune_failed";
    /// После компакции оценка выше порога (D70).
    pub const COMPACTION_INSUFFICIENT: &str = "compaction_insufficient";
    /// Компакция завершилась ошибкой модели (D46).
    pub const COMPACTION_FAILED: &str = "compaction_failed";
    /// Доля входа из кэша упала без смены эпохи истории (D62).
    pub const CACHE_DROP: &str = "cache_drop";
}

/// Причины ошибки run: поле `reason` события `run.status` при переходе в `failed`.
///
/// Короткий машинный код класса ошибки цикла; подробность — в логах. Значения —
/// часть протокола (их читают CLI и UI), менять строки нельзя.
pub mod fail_reason {
    /// Ошибка журнала, после которой статус удалось записать.
    pub const STORE: &str = "store";
    /// Контекст run отравлен прежней ошибкой.
    pub const POISONED: &str = "poisoned";
    /// Прочая ошибка протокола эффектов (квитанция-отказ там, где её быть не должно).
    pub const EFFECT: &str = "effect";
    /// Нарушен инвариант истории диалога.
    pub const HISTORY: &str = "history";
    /// Снимок run не пишется или не читается.
    pub const SNAPSHOT: &str = "snapshot";
    /// Нарушен инвариант графа цикла.
    pub const GRAPH: &str = "graph";
    /// Run в статусе, из которого продолжить нельзя.
    pub const NOT_RESUMABLE: &str = "not_resumable";
    /// Эндпоинт модели неизвестен.
    pub const UNKNOWN_ENDPOINT: &str = "unknown_endpoint";
    /// Смена модели посреди шага.
    pub const CHANGE_MID_STEP: &str = "change_mid_step";
    /// Префикс промпта не собирается (конфигурация run).
    pub const PREFIX: &str = "prefix";
    /// Запрос хода не сериализуется.
    pub const REQUEST: &str = "request";
}

impl RunStatus {
    /// Допустим ли переход `self -> to` (схема ТЗ, часть 01, раздел 4.3).
    pub fn can_transition(self, to: RunStatus) -> bool {
        use RunStatus::*;
        matches!(
            (self, to),
            (Queued, Running)
                | (Queued, Cancelling)
                | (Queued, Cancelled)
                | (Running, Pausing)
                // Немедленная пауза в безопасной точке, выбранной самим рантаймом:
                // ожидание решения человека, отказ провайдера.
                | (Running, Paused)
                | (Pausing, Paused)
                | (Pausing, Running)
                | (Pausing, Failed)
                | (Pausing, Cancelling)
                | (Paused, Running)
                | (Running, Cancelling)
                | (Paused, Cancelling)
                | (BlockedOnBudget, Cancelling)
                | (Cancelling, Cancelled)
                | (Running, BlockedOnBudget)
                | (BlockedOnBudget, Running)
                | (Running, Done | Partial | Blocked | Failed)
        )
    }

    /// Терминальный ли статус (выходов нет).
    pub fn is_terminal(self) -> bool {
        use RunStatus::*;
        matches!(self, Done | Partial | Blocked | Failed | Cancelled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_status_has_no_exits() {
        assert!(!RunStatus::Cancelled.can_transition(RunStatus::Running));
        assert!(RunStatus::Running.can_transition(RunStatus::Pausing));
        assert!(RunStatus::Paused.can_transition(RunStatus::Running));
    }

    #[test]
    fn terminal_statuses_never_transition() {
        use RunStatus::*;
        let all = [
            Queued,
            Running,
            Pausing,
            Paused,
            Cancelling,
            BlockedOnBudget,
            Done,
            Partial,
            Blocked,
            Failed,
            Cancelled,
        ];
        for from in all.into_iter().filter(|s| s.is_terminal()) {
            assert!(all.into_iter().all(|to| !from.can_transition(to)));
        }
    }

    #[test]
    fn new_transitions_allowed() {
        use RunStatus::*;
        for (a, b) in [
            (Queued, Cancelling),
            (Queued, Cancelled),
            (Pausing, Cancelling),
            (BlockedOnBudget, Cancelling),
            (Pausing, Running),
            (Pausing, Paused),
            (Pausing, Failed),
        ] {
            assert!(a.can_transition(b), "{a:?} -> {b:?}");
        }
    }

    #[test]
    fn running_can_pause_immediately() {
        // Немедленная пауза в безопасной точке, выбранной рантаймом
        // (ожидание решения, отказ провайдера), минуя `pausing`.
        assert!(RunStatus::Running.can_transition(RunStatus::Paused));
        assert!(!RunStatus::Paused.can_transition(RunStatus::Paused));
    }

    #[test]
    fn every_non_terminal_can_reach_cancelling() {
        use RunStatus::*;
        for s in [Queued, Running, Pausing, Paused, BlockedOnBudget] {
            assert!(s.can_transition(Cancelling), "{s:?}");
        }
        assert!(!Cancelling.can_transition(Cancelling));
    }

    /// R1-M D153: коды памяти — строки протокола; `snapshot_trigger` — значения ZAM.
    #[test]
    fn memory_codes_are_stable() {
        use super::{audit_action, memory_outcome, snapshot_trigger};
        assert_eq!(
            [
                memory_outcome::WRITTEN,
                memory_outcome::UNCHANGED,
                memory_outcome::QUEUED,
                memory_outcome::REFUSED
            ],
            ["written", "unchanged", "queued", "refused"]
        );
        assert_eq!(
            [
                snapshot_trigger::MANUAL,
                snapshot_trigger::PRE_COMPACT,
                snapshot_trigger::POST_COMPACT,
                snapshot_trigger::STOP,
                snapshot_trigger::SESSION_END,
                snapshot_trigger::CATCH_UP
            ],
            [
                "manual",
                "pre_compact",
                "post_compact",
                "stop",
                "session_end",
                "catch_up"
            ]
        );
        assert_eq!(audit_action::SECRET_REVEALED, "secret.revealed");
    }

    #[test]
    fn status_serde_round_trip_snake_case() {
        let s = serde_json::to_string(&RunStatus::BlockedOnBudget).unwrap();
        assert_eq!(s, r#""blocked_on_budget""#);
        assert_eq!(
            serde_json::from_str::<RunStatus>(&s).unwrap(),
            RunStatus::BlockedOnBudget
        );
    }
}
