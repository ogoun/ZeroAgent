//! Read the existing queue during a task. A ready prompt needs only a local sample.
use super::{Code, dialog::Session};
use serde_json::{Value, json};
use std::time::Duration;
use za_llm::{Gateway, WaitState};
use za_res::{GpuStatus, MonitorConfig, ResourceMonitor, ResourceSnapshot};

pub(super) enum Source {
    Idle(MonitorConfig),
    Task(Gateway, Duration),
}

fn state(state: &WaitState) -> &'static str {
    match state {
        WaitState::Queued => "queued",
        WaitState::Cooldown { .. } => "cooldown",
        WaitState::Granted => "granted",
        WaitState::Failed { .. } => "failed",
        WaitState::WaitingResource { kind } => match kind.as_str() {
            "ram" => "ram",
            "vram" => "vram",
            "cpu" => "cpu",
            "disk" => "disk",
            _ => "resource",
        },
    }
}

fn cards(gpu: &GpuStatus) -> Option<Vec<Value>> {
    match gpu {
        GpuStatus::Available(g) => Some(
            g.iter()
                .take(32)
                .map(|c| {
                    json!({
                        "index":c.index, "load":c.util_percent, "temp":c.temp_c,
                        "total":c.mem_total_mib,"used":c.mem_used_mib,"free":c.mem_free_mib
                    })
                })
                .collect::<Vec<_>>(),
        ),
        GpuStatus::Unavailable { .. } => None,
    }
}

// Same local query as doctor. Don't walk projects or start a periodic monitor
// for a one-off check in the model picker.
pub(super) async fn probe_gpu(session: &Session, id: u64) -> Option<Vec<Value>> {
    let _guard = session.reading_resources.try_lock().ok()?;
    let Source::Idle(cfg) = session.resource_source(id)? else {
        return None;
    };
    let tmp = cfg.tmp_dir();
    let tmp = tokio::task::spawn_blocking(move || std::fs::create_dir_all(&tmp).map(|_| tmp))
        .await
        .ok()?
        .ok()?;
    cards(&za_res::query_nvidia_smi(&cfg.nvidia_smi, za_res::GPU_QUERY_TIMEOUT, &tmp).await)
}

// Mount paths, disk labels, GPU UUIDs, configuration and raw errors stay local.
fn sample(s: &ResourceSnapshot, cpu_ready: bool) -> Value {
    let cards = cards(&s.gpu);
    let volumes = s
        .volumes
        .iter()
        .take(64)
        .map(|v| {
            let drive =
                v.mount
                    .to_str()
                    .and_then(|p| {
                        p.as_bytes().first().copied().filter(|b| {
                            b.is_ascii_alphabetic() && p.as_bytes().get(1) == Some(&b':')
                        })
                    })
                    .map(char::from);
            json!({"drive":drive,"kind":v.kind,"available":v.available,"total":v.total,
            "read":v.read_bps,"write":v.write_bps,"roles":v.roles})
        })
        .collect::<Vec<_>>();
    let categories = s
        .categories
        .iter()
        .take(64)
        .map(|c| {
            json!({
                "name":c.category,"bytes":c.bytes,"partial":c.truncated
            })
        })
        .collect::<Vec<_>>();
    json!({
        "time":s.sampled_at,"cpu":cpu_ready.then_some(&s.cpu),"ram":s.ram,
        "gpu_time":s.gpu_sampled_at,"gpu":cards,
        "disk_time":s.volumes_sampled_at,"volumes":volumes,
        "usage_time":s.categories_sampled_at,"categories":categories
    })
}

pub(super) async fn read(session: &Session, id: u64) -> Result<Value, Code> {
    let _guard = session
        .reading_resources
        .try_lock()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let source = || session.resource_source(id).ok_or(Code::CONFLICT);
    let response = match source()? {
        Source::Task(gateway, age) => {
            let v = gateway.view();
            let groups=v.queue.groups.iter().take(64).map(|g|{
                let queue=g.waiting.iter().take(32).map(|w|json!({
                    "position":w.position,"priority":w.priority,"wait":w.waited_ms,"reason":state(&w.state)
                })).collect::<Vec<_>>();
                json!({"kind":g.kind,"active":g.active,"limit":g.max_parallel,"cooldown":g.cooldown_ms,
                    "waiting":g.waiting.len(),"queue":queue})
            }).collect::<Vec<_>>();
            json!({"active":true, "groups":groups, "sample":v.resources.as_ref().map(|s| sample(s,age>=Duration::from_millis(1100)))})
        }
        Source::Idle(cfg) => {
            let (monitor, mut rx) =
                tokio::task::spawn_blocking(move || ResourceMonitor::start(cfg))
                    .await
                    .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
            let initial = monitor.latest().sampled_mono;
            let _ = tokio::time::timeout(Duration::from_secs(3), async {
                while rx.changed().await.is_ok() {
                    let s = rx.borrow_and_update();
                    if s.sampled_mono != initial
                        && s.gpu_sampled_at.is_some()
                        && s.volumes_sampled_at.is_some()
                        && s.categories_sampled_at.is_some()
                    {
                        break;
                    }
                }
            })
            .await;
            let latest = monitor.latest();
            json!({"active":false,"groups":[],"sample":sample(&latest,latest.sampled_mono!=initial)})
        }
    };
    source()?;
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn card_numbers_only_and_missing_load_is_not_zero() {
        let rows = za_res::parse_nvidia_smi_csv("0,board-name,private-id,[N/A],2048,1024,1024,40")
            .unwrap();
        let view = cards(&GpuStatus::Available(rows)).unwrap();
        assert_eq!(
            view,
            vec![json!({"index":0,"total":2048,"used":1024,"free":1024,"temp":40,"load":null})]
        );
        assert_eq!(
            cards(&GpuStatus::Unavailable {
                reason: "private".into()
            }),
            None
        );
    }

    #[test]
    fn only_known_queue_reasons_reach_the_browser() {
        let name = |s: &str| state(&WaitState::WaitingResource { kind: s.into() });
        assert_eq!(name("vram"), "vram");
        assert_eq!(name("private"), "resource");
        assert_eq!(
            state(&WaitState::Failed {
                reason: "private".into()
            }),
            "failed"
        );
    }
}
