//! Внешний идентификатор не заменяет локальный. Запрос и квитанция пишутся атомарно.
use super::{Connection, ProjectStore, RunId, StopAction, StopRequest, StoreError, json};
use crate::{AuditNew, audit};
use uuid::Uuid;
use za_protocol::audit_action::PEER_CONTROL;

pub(super) struct Origin {
    name: String,
    id: Uuid,
}

impl Origin {
    pub(super) fn lookup(
        &self,
        c: &Connection,
        run: RunId,
        generation: u64,
        action: StopAction,
    ) -> Result<Option<StopRequest>, StoreError> {
        let entries = audit::by_action_target(c, PEER_CONTROL, &self.id.to_string())?;
        let Some(entry) = entries.first() else {
            return Ok(None);
        };
        let body = &entry.payload;
        if entries.len() != 1
            || body["peer"] != self.name
            || body["run"] != json!(run)
            || body["generation"] != generation
            || body["request"]["action"] != json!(action)
        {
            return Err(StoreError::Bus("идентификатор команды уже занят"));
        }
        let request = serde_json::from_value(body["request"].clone())
            .map_err(|_| StoreError::Bus("испорчена квитанция удалённой команды"))?;
        Ok(Some(request))
    }

    pub(super) fn save(
        self,
        c: &Connection,
        run: RunId,
        generation: u64,
        request: &StopRequest,
    ) -> Result<(), StoreError> {
        audit::insert(
            c,
            &AuditNew {
                actor: "peer".into(),
                action: PEER_CONTROL.into(),
                target: self.id.to_string(),
                payload: json!({"peer":self.name,"run":run,"generation":generation,"request":request}),
            },
        )?;
        Ok(())
    }
}

impl ProjectStore {
    /// Только после проверки права control. Новая команда действует сутки от создания UUIDv7.
    /// Указанное имя — заявление участника, а не средство авторизации.
    pub async fn request_peer_stop(
        &self,
        peer: &str,
        id: Uuid,
        run: RunId,
        generation: u64,
        action: StopAction,
    ) -> Result<StopRequest, StoreError> {
        if !matches!(action, StopAction::Pause | StopAction::Cancel)
            || id.get_version_num() != 7
            || id.get_variant() != uuid::Variant::RFC4122
            || !(1..=48).contains(&peer.len())
            || !peer
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err(StoreError::Bus("неверная удалённая команда"));
        }
        let issued = (id.as_u128() >> 80) as i64;
        let age = jiff::Timestamp::now().as_millisecond() - issued;
        if !(-300_000..86_400_000).contains(&age) {
            return Err(StoreError::Bus("истёк срок команды"));
        }
        self.record_stop(
            run,
            action,
            super::StopTarget::Peer {
                generation,
                origin: Origin {
                    name: peer.to_owned(),
                    id,
                },
            },
            None,
        )
        .await
    }
}
