//! RES-020. One on-demand snapshot per authorized project and mode. Never a reservation.
use super::{Failure, Path, Reply, Request, Share, Tunnel, Verb, ask, task, valid_name};
use serde::{Deserialize, Serialize};
use task::TaskMode;
use za_llm::slots::SlotCapacity;

static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offer {
    model: String,
    worker_free: bool,
    slots: Option<Slots>,
    context_tokens: Option<u32>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Slots {
    total: u16,
    free: u16,
}

impl Offer {
    fn new(
        model: String,
        worker_free: bool,
        context: Option<u32>,
        live: Option<SlotCapacity>,
    ) -> Self {
        let context_tokens = match (&live, context) {
            (Some(probe), Some(cap)) => Some(probe.context.min(cap)),
            (Some(probe), None) => Some(probe.context),
            (None, configured) => configured,
        };
        Self {
            model,
            worker_free,
            context_tokens,
            slots: live.map(|v| Slots {
                total: v.total,
                free: v.free,
            }),
        }
    }

    fn valid(&self) -> bool {
        valid_name(&self.model)
            && self.context_tokens != Some(0)
            && self.slots.as_ref().is_none_or(|s| {
                (1..=1024).contains(&s.total) && s.free <= s.total && self.context_tokens.is_some()
            })
    }
}

pub(super) fn permitted(share: &Share, mode: TaskMode) -> bool {
    share.resource_label.as_deref().is_some_and(valid_name)
        && share.worker_model.is_some()
        && share.allows(mode.verb())
        && (mode != TaskMode::Read || share.allows(Verb::Read))
}

pub(super) async fn inspect(home: &Path, share: &Share, occupied: bool) -> Result<Reply, Failure> {
    let label = share
        .resource_label
        .clone()
        .filter(|s| valid_name(s))
        .ok_or(Failure::Refused)?;
    let id = share.worker_model.as_deref().ok_or(Failure::Refused)?;
    let cfg = crate::interactive::config(home).map_err(|_| Failure::Refused)?;
    let ep = crate::schedule::peer_endpoint(&cfg, id).map_err(|_| Failure::Refused)?;
    // The active owner's control mailbox must never block on a model server.
    let live = if !occupied
        && matches!(ep.backend, za_llm::BackendKind::LlamaCpp)
        && let Ok(_permit) = PROBES.try_acquire()
    {
        za_llm::slots::local_capacity(ep.base_url.as_deref().ok_or(Failure::Refused)?).await
    } else {
        None
    };
    let offer = Offer::new(
        label,
        !occupied && task::available(),
        ep.context_tokens,
        live,
    );
    if !offer.valid() {
        return Err(Failure::Refused);
    }
    Ok(Reply::Resources { offer })
}

pub(super) async fn query(
    tunnel: &Tunnel,
    peer: &str,
    project: &str,
    mode: TaskMode,
) -> Result<Offer, Failure> {
    if !valid_name(peer) || !valid_name(project) {
        return Err(Failure::Refused);
    }
    let reply = ask(
        tunnel,
        peer,
        Request::Resources {
            project: project.into(),
            mode,
        },
    )
    .await?;
    match reply {
        Reply::Resources { offer } if offer.valid() => Ok(offer),
        Reply::Denied => Err(Failure::Refused),
        _ => Err(Failure::Protocol),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_published_capability_reachable_in_the_requested_mode() {
        let mut share = Share {
            path: "test".into(),
            hidden: false,
            verbs: Some(vec![Verb::View, Verb::Chat]),
            worker_model: Some("private".into()),
            resource_label: None,
        };
        assert!(!permitted(&share, TaskMode::Chat));
        share.resource_label = Some("worker-1".into());
        assert!(permitted(&share, TaskMode::Chat));
        assert!(!permitted(&share, TaskMode::Read));
        share.verbs = Some(vec![Verb::Run]);
        assert!(!permitted(&share, TaskMode::Read));
        share.verbs = Some(vec![Verb::Run, Verb::Read]);
        assert!(permitted(&share, TaskMode::Read));
        assert!(!permitted(&share, TaskMode::Chat));
        share.hidden = true;
        assert!(!permitted(&share, TaskMode::Read));
    }

    #[test]
    fn unknown_and_saturated_are_distinct_and_cap_is_enforced() {
        let busy = Offer::new(
            "demo".into(),
            true,
            Some(8192),
            Some(SlotCapacity {
                total: 2,
                free: 0,
                context: 16384,
            }),
        );
        assert_eq!(busy.context_tokens, Some(8192));
        assert!(busy.valid());
        assert_eq!(busy.slots.unwrap().free, 0);
        let unknown = Offer::new("demo".into(), false, None, None);
        assert!(unknown.valid());
        assert!(unknown.slots.is_none());
        for v in [
            serde_json::json!({"model":"bad\nlabel","worker_free":true}),
            serde_json::json!({"model":"m","worker_free":true,"slots":{"free":3,"total":2},"context_tokens":1024}),
            serde_json::json!({"model":"m","worker_free":true,"path":"/tmp"}),
            serde_json::json!({"model":"m","worker_free":true,"context_tokens":0}),
        ] {
            assert!(!serde_json::from_value::<Offer>(v).is_ok_and(|s| s.valid()));
        }
    }
}
