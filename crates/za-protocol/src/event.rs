//! События журнала.

use crate::ids::{BlobHash, EventId, RunId, Seq};
use jiff::Timestamp;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// Версия схемы событий.
pub const SCHEMA_V: u16 = 1;

/// Кто породил событие.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    User,
    Runtime,
    Model,
    Tool,
    Peer,
}

/// Тип события; неизвестные типы сохраняются как `Unknown`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EventKind {
    RunCreated,
    RunStatus,
    TurnStarted,
    ModelRequest,
    ModelUsage,
    ToolStarted,
    ToolFinished,
    EffectIntent,
    EffectReceipt,
    InterruptOpened,
    InterruptResolved,
    /// Склеенный фрагмент стрима модели (D8 R1-B1).
    ModelDelta,
    /// Состояние ожидания модели: очередь, ресурс, генерация.
    AgentHeartbeat,
    PlanUpdated,
    /// Автозапись шага обновила ревизию задачи связанного плана.
    PlanSynced,
    ProgressReported,
    BusSent,
    BusAccepted,
    WorkChanged,
    WorkPlanned,
    WorkMeasured,
    /// Full direct-worker plan after an applied user correction or cancellation.
    SwarmRevised,
    TeamPlanned,
    TeamMeasured,
    ReviewPlanned,
    ReviewMeasured,
    /// Ввод пользователя в run (actor `user`).
    TurnInput,
    /// Reviewed reply to an in-run message. The main task is continuing.
    FollowupAnswered,
    /// Итог хода модели.
    TurnFinished,
    /// Запрошена управляющая команда, применяется на границе шага.
    ControlRequested,
    /// Управляющая команда применена.
    ControlApplied,
    /// Квитанция команды управления с её текущим состоянием.
    ControlAck,
    /// Превышен бюджет run.
    BudgetExceeded,
    /// Память недоступна (уровень L0): один раз за run, на шаге 0 (N-16).
    MemoryUnavailable,
    /// Предупреждение о контексте модели (R1-B2 D43, D62, D70): `kind` — причина.
    ContextAlert,
    /// Старые результаты инструментов заменены ссылками на spill (R1-B2 D45).
    ContextPruned,
    /// История сжата сводкой (R1-B2 D46); событие помечено `tainted`.
    ContextCompacted,
    /// Сработал детектор зацикливания (R1-B2 D54–D61).
    LoopDetected,
    /// Исполненный вызов обратился к путям вне проекта (R1-C1 D77).
    BoundaryOutside,
    /// Выдан грант доступа вне проекта (R1-C1 D78).
    GrantAdded,
    /// Перед вызовом `Edit` или `Exec` сделан чекпоинт (R1-C1 D89).
    CheckpointCreated,
    /// Инструмент изменил файл проекта.
    FileChanged,
    /// Из ввода удалены невидимые символы (R1-C2 D102): `source`, `removed`.
    InputCleaned,
    /// Обращение сетевого шлюза (R1-C2 D112): `url`, `outcome`.
    WebRequest,
    /// Изменилась экспозиция Rule of Two (R1-C2 D106).
    ExposureChanged,
    /// Каталог скиллов run собран (R1-C2): найденные и пропущенные.
    SkillCatalog,
    /// Скилл загружен в контекст (R1-C2).
    SkillActivated,
    /// В тексте ввода замаскированы секреты (R1-M, Important 2 ревью задачи 1): `source`
    /// (`input_source`), `masked` — число замен; значений в событии нет.
    InputMasked,
    /// Подключение к памяти (R1-M D153): `level`, числовая `version`, известные `features`.
    MemoryConnected,
    /// Обращение `/recall` (D153, MEM-125): `event`, `state`, `tokens`, `rules_tokens`,
    /// `omitted_count`, `ms`, `warnings_count`, `hooks_off_count` — расход памяти без текста.
    MemoryRecall,
    /// Вызов инструмента чтения памяти (D153): `tool`, `tokens`, `warnings`, `ms`.
    MemoryTool,
    /// Запись в память (D153): `op`, `kind`, `ref`, `rev`, `outcome` (`memory_outcome`),
    /// `warnings`, `ms`.
    MemoryWrite,
    /// Снимок сессии отправлен (D153): `trigger` (`snapshot_trigger`), `status`, `warnings`.
    MemorySnapshotSent,
    /// Сессия памяти run завершена (D153).
    MemorySessionEnded,
    /// Раскрыт ключ из Vault (D143, D153): `name`, `scope`, `item`, `cached`; значения нет.
    SecretRevealed,
    /// Шаги журнала прежней версии доигрываются без эффектов памяти R1-M (D161, fix-3
    /// задачи 3): `until` — последний такой шаг, `snapshot_seq` и `snapshot_v` — снимок ниже
    /// v5, по которому значение вычислено. Пишет первый resume снимка до первого нового
    /// эффекта; повторный resume того же снимка берёт значение отсюда, а не пересчитывает.
    MemoryLegacy,
    Unknown(String),
}

impl EventKind {
    /// Точечное имя типа.
    pub fn as_str(&self) -> &str {
        match self {
            Self::RunCreated => "run.created",
            Self::RunStatus => "run.status",
            Self::TurnStarted => "turn.started",
            Self::ModelRequest => "model.request",
            Self::ModelUsage => "model.usage",
            Self::ToolStarted => "tool.started",
            Self::ToolFinished => "tool.finished",
            Self::EffectIntent => "effect.intent",
            Self::EffectReceipt => "effect.receipt",
            Self::InterruptOpened => "interrupt.opened",
            Self::InterruptResolved => "interrupt.resolved",
            Self::ModelDelta => "model.delta",
            Self::AgentHeartbeat => "agent.heartbeat",
            Self::PlanUpdated => "plan.updated",
            Self::PlanSynced => "plan.synced",
            Self::ProgressReported => "progress.reported",
            Self::BusSent => "bus.sent",
            Self::BusAccepted => "bus.accepted",
            Self::WorkChanged => "work.changed",
            Self::WorkPlanned => "work.planned",
            Self::WorkMeasured => "work.measured",
            Self::SwarmRevised => "swarm.revised",
            Self::TeamPlanned => "team.planned",
            Self::TeamMeasured => "team.measured",
            Self::ReviewPlanned => "review.planned",
            Self::ReviewMeasured => "review.measured",
            Self::TurnInput => "turn.input",
            Self::FollowupAnswered => "followup.answered",
            Self::TurnFinished => "turn.finished",
            Self::ControlRequested => "control.requested",
            Self::ControlApplied => "control.applied",
            Self::ControlAck => "control.ack",
            Self::BudgetExceeded => "budget.exceeded",
            Self::MemoryUnavailable => "memory.unavailable",
            Self::ContextAlert => "context.alert",
            Self::ContextPruned => "context.pruned",
            Self::ContextCompacted => "context.compacted",
            Self::LoopDetected => "loop.detected",
            Self::BoundaryOutside => "boundary.outside",
            Self::GrantAdded => "grant.added",
            Self::CheckpointCreated => "checkpoint.created",
            Self::FileChanged => "file.changed",
            Self::InputCleaned => "input.cleaned",
            Self::WebRequest => "web.request",
            Self::ExposureChanged => "exposure.changed",
            Self::SkillCatalog => "skill.catalog",
            Self::SkillActivated => "skill.activated",
            Self::InputMasked => "input.masked",
            Self::MemoryConnected => "memory.connected",
            Self::MemoryRecall => "memory.recall",
            Self::MemoryTool => "memory.tool",
            Self::MemoryWrite => "memory.write",
            Self::MemorySnapshotSent => "memory.snapshot_sent",
            Self::MemorySessionEnded => "memory.session_ended",
            Self::SecretRevealed => "secret.revealed",
            Self::MemoryLegacy => "memory.legacy",
            Self::Unknown(s) => s,
        }
    }

    /// Разбор имени; незнакомое имя даёт `Unknown`.
    pub fn parse(s: &str) -> Self {
        match s {
            "run.created" => Self::RunCreated,
            "run.status" => Self::RunStatus,
            "turn.started" => Self::TurnStarted,
            "model.request" => Self::ModelRequest,
            "model.usage" => Self::ModelUsage,
            "tool.started" => Self::ToolStarted,
            "tool.finished" => Self::ToolFinished,
            "effect.intent" => Self::EffectIntent,
            "effect.receipt" => Self::EffectReceipt,
            "interrupt.opened" => Self::InterruptOpened,
            "interrupt.resolved" => Self::InterruptResolved,
            "model.delta" => Self::ModelDelta,
            "agent.heartbeat" => Self::AgentHeartbeat,
            "plan.updated" => Self::PlanUpdated,
            "plan.synced" => Self::PlanSynced,
            "progress.reported" => Self::ProgressReported,
            "bus.sent" => Self::BusSent,
            "bus.accepted" => Self::BusAccepted,
            "work.changed" => Self::WorkChanged,
            "work.planned" => Self::WorkPlanned,
            "work.measured" => Self::WorkMeasured,
            "swarm.revised" => Self::SwarmRevised,
            "team.planned" => Self::TeamPlanned,
            "team.measured" => Self::TeamMeasured,
            "review.planned" => Self::ReviewPlanned,
            "review.measured" => Self::ReviewMeasured,
            "turn.input" => Self::TurnInput,
            "followup.answered" => Self::FollowupAnswered,
            "turn.finished" => Self::TurnFinished,
            "control.requested" => Self::ControlRequested,
            "control.applied" => Self::ControlApplied,
            "control.ack" => Self::ControlAck,
            "budget.exceeded" => Self::BudgetExceeded,
            "memory.unavailable" => Self::MemoryUnavailable,
            "context.alert" => Self::ContextAlert,
            "context.pruned" => Self::ContextPruned,
            "context.compacted" => Self::ContextCompacted,
            "loop.detected" => Self::LoopDetected,
            "boundary.outside" => Self::BoundaryOutside,
            "grant.added" => Self::GrantAdded,
            "checkpoint.created" => Self::CheckpointCreated,
            "file.changed" => Self::FileChanged,
            "input.cleaned" => Self::InputCleaned,
            "web.request" => Self::WebRequest,
            "exposure.changed" => Self::ExposureChanged,
            "skill.catalog" => Self::SkillCatalog,
            "skill.activated" => Self::SkillActivated,
            "input.masked" => Self::InputMasked,
            "memory.connected" => Self::MemoryConnected,
            "memory.recall" => Self::MemoryRecall,
            "memory.tool" => Self::MemoryTool,
            "memory.write" => Self::MemoryWrite,
            "memory.snapshot_sent" => Self::MemorySnapshotSent,
            "memory.session_ended" => Self::MemorySessionEnded,
            "secret.revealed" => Self::SecretRevealed,
            "memory.legacy" => Self::MemoryLegacy,
            other => Self::Unknown(other.to_owned()),
        }
    }
}

impl Serialize for EventKind {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for EventKind {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(Self::parse(&s))
    }
}

/// Событие до записи в журнал (seq, id, ts назначает журнал).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewEvent {
    pub run_id: RunId,
    pub parent_seq: Option<Seq>,
    pub actor: Actor,
    pub kind: EventKind,
    pub payload: Value,
    pub tainted: bool,
}

/// Записанное событие журнала.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub seq: Seq,
    pub id: EventId,
    pub run_id: RunId,
    pub parent_seq: Option<Seq>,
    pub ts: Timestamp,
    pub actor: Actor,
    pub kind: EventKind,
    pub schema_v: u16,
    pub payload: Value,
    pub blob_ref: Option<BlobHash>,
    pub tainted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn event_kind_names_are_dotted_and_unknown_survives() {
        assert_eq!(EventKind::ToolStarted.as_str(), "tool.started");
        assert_eq!(
            EventKind::parse("future.thing"),
            EventKind::Unknown("future.thing".into())
        );
    }

    #[test]
    fn known_kinds_round_trip_through_names() {
        for k in [
            EventKind::RunCreated,
            EventKind::RunStatus,
            EventKind::TurnStarted,
            EventKind::ModelRequest,
            EventKind::ModelUsage,
            EventKind::ToolStarted,
            EventKind::ToolFinished,
            EventKind::EffectIntent,
            EventKind::EffectReceipt,
            EventKind::InterruptOpened,
            EventKind::InterruptResolved,
        ] {
            assert_eq!(EventKind::parse(k.as_str()), k);
        }
    }

    #[test]
    fn new_kinds_round_trip() {
        use EventKind::*;
        for k in [
            ModelDelta,
            AgentHeartbeat,
            PlanUpdated,
            PlanSynced,
            ProgressReported,
            BusSent,
            BusAccepted,
            WorkChanged,
            WorkPlanned,
            WorkMeasured,
            SwarmRevised,
            TeamPlanned,
            TeamMeasured,
            ReviewPlanned,
            ReviewMeasured,
            TurnInput,
            FollowupAnswered,
            TurnFinished,
            ControlRequested,
            ControlApplied,
            ControlAck,
            BudgetExceeded,
            MemoryUnavailable,
            ContextAlert,
            ContextPruned,
            ContextCompacted,
            LoopDetected,
        ] {
            assert_eq!(EventKind::parse(k.as_str()), k);
        }
        assert_eq!(EventKind::AgentHeartbeat.as_str(), "agent.heartbeat");
        assert_eq!(EventKind::ContextAlert.as_str(), "context.alert");
        assert_eq!(EventKind::LoopDetected.as_str(), "loop.detected");
    }

    #[test]
    fn r1c1_kinds_round_trip() {
        use EventKind::*;
        for (k, name) in [
            (BoundaryOutside, "boundary.outside"),
            (GrantAdded, "grant.added"),
            (CheckpointCreated, "checkpoint.created"),
            (FileChanged, "file.changed"),
        ] {
            assert_eq!(k.as_str(), name);
            assert_eq!(EventKind::parse(name), k);
        }
    }

    #[test]
    fn r1c2_kinds_round_trip() {
        use EventKind::*;
        for (k, name) in [
            (InputCleaned, "input.cleaned"),
            (WebRequest, "web.request"),
            (ExposureChanged, "exposure.changed"),
            (SkillCatalog, "skill.catalog"),
            (SkillActivated, "skill.activated"),
        ] {
            assert_eq!(k.as_str(), name);
            assert_eq!(EventKind::parse(name), k);
        }
    }

    #[test]
    fn r1m_kinds_round_trip() {
        use EventKind::*;
        for (k, name) in [
            (InputMasked, "input.masked"),
            (MemoryConnected, "memory.connected"),
            (MemoryRecall, "memory.recall"),
            (MemoryTool, "memory.tool"),
            (MemoryWrite, "memory.write"),
            (MemorySnapshotSent, "memory.snapshot_sent"),
            (MemorySessionEnded, "memory.session_ended"),
            (SecretRevealed, "secret.revealed"),
            (MemoryLegacy, "memory.legacy"),
        ] {
            assert_eq!(k.as_str(), name);
            assert_eq!(EventKind::parse(name), k);
        }
        // Прежнее событие недоступной памяти не меняется.
        assert_eq!(
            EventKind::parse("memory.unavailable"),
            EventKind::MemoryUnavailable
        );
    }

    #[test]
    fn memory_unavailable_kind() {
        assert_eq!(EventKind::MemoryUnavailable.as_str(), "memory.unavailable");
        assert_eq!(
            EventKind::parse("memory.unavailable"),
            EventKind::MemoryUnavailable
        );
    }

    #[test]
    fn event_serde_round_trip() {
        let e = Event {
            seq: Seq(7),
            id: EventId::new(),
            run_id: RunId::new(),
            parent_seq: Some(Seq(3)),
            ts: "2026-11-08T10:00:00Z".parse().unwrap(),
            actor: Actor::Runtime,
            kind: EventKind::Unknown("future.thing".into()),
            schema_v: SCHEMA_V,
            payload: json!({"a":[1,2],"b":"x"}),
            blob_ref: Some(BlobHash("ab".into())),
            tainted: true,
        };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains(r#""kind":"future.thing""#));
        assert!(s.contains(r#""actor":"runtime""#));
        assert_eq!(serde_json::from_str::<Event>(&s).unwrap(), e);
    }
}
