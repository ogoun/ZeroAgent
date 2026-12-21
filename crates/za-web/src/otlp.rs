//! Fixed OTLP metrics schema. No custom log text, attributes or dynamic labels.
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

/// A single cumulative metric. Names and help text are static in the binary.
pub struct MetricSample {
    pub name: &'static str,
    pub description: &'static str,
    pub counter: bool,
    pub value: u64,
}

pub(crate) struct Snapshot {
    instance: String,
    started: u64,
}

fn unix_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .try_into()
        .unwrap_or(u64::MAX)
}

impl Snapshot {
    pub(crate) fn new(instance: u128) -> Self {
        Self {
            instance: format!("{instance:032x}"),
            started: unix_nanos(),
        }
    }

    pub(crate) fn payload(&self, samples: &[MetricSample]) -> Value {
        let now = unix_nanos().max(self.started).to_string();
        let metrics=samples.iter().map(|sample|{
            let mut metric=json!({"name":sample.name,"description":sample.description});
            let mut point=json!({"timeUnixNano":now,"asInt":sample.value.min(i64::MAX as u64).to_string()});
            if sample.counter {
                point["startTimeUnixNano"]=json!(self.started.to_string());
                metric["sum"]=json!({"aggregationTemporality":2,"isMonotonic":true,"dataPoints":[point]});
            } else {
                metric["gauge"]=json!({"dataPoints":[point]});
            }
            metric
        }).collect::<Vec<_>>();
        json!({"resourceMetrics":[{
            "resource":{"attributes":[
                {"key":"service.name","value":{"stringValue":"zeroagent"}},
                {"key":"service.instance.id","value":{"stringValue":self.instance}}
            ]},
            "scopeMetrics":[{"scope":{"name":"zeroagent.ui"},"metrics":metrics}]
        }]})
    }
}

pub(crate) fn acknowledged(bytes: &[u8]) -> bool {
    let Ok(msg) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    msg.is_object()
        && msg.get("partialSuccess").is_none_or(|p| {
            p.is_object()
                && p.get("rejectedDataPoints")
                    .is_none_or(|n| n == "0" || n == 0)
                && p.get("errorMessage").is_none_or(|e| e == "")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_acknowledgement_is_healthy() {
        assert!(acknowledged(br#"{}"#));
        assert!(acknowledged(
            br#"{"partialSuccess":{"rejectedDataPoints":"0"}}"#
        ));
        assert!(!acknowledged(
            br#"{"partialSuccess":{"rejectedDataPoints":1}}"#
        ));
        assert!(!acknowledged(
            br#"{"partialSuccess":{"errorMessage":"stop"}}"#
        ));
        assert!(!acknowledged(b"null"));
        assert!(!acknowledged(b""));
    }
}
