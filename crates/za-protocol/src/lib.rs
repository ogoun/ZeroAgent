//! Типы протокола zero-agent: идентификаторы, события, статусы run, классы эффектов,
//! режимы и тиры, бюджеты, канонический JSON.

pub mod budget;
pub mod canonical;
pub mod effect;
pub mod event;
pub mod ids;
pub mod mask;
pub mod mode;
pub mod resource;
pub mod run;
pub mod tool;

pub use budget::{Budget, BudgetKind};
pub use canonical::canonical_json;
pub use effect::{EffectClass, EffectKey};
pub use event::{Actor, Event, EventKind, NewEvent, SCHEMA_V};
pub use ids::{BlobHash, EventId, RunId, Seq};
pub use mask::{mask_json_with, mask_str_with};
pub use mode::{RunMode, Tier};
pub use resource::Priority;
pub use run::{
    RunRole, RunStatus, alert_kind, approval_reason, audit_action, checkpoint_kind,
    checkpoint_reason, deny_reason, detector, detector_action, fail_reason, input_source,
    irreversible, net_outcome, pause_reason, skill_by, skill_source, snapshot_trigger,
    taint_origin,
};
