//! Optional local Prometheus endpoint. Never copy payload strings or identifiers.
use super::{Code, HeaderMap, IntoResponse, Response, Shared, State, header, profile::METRICS};
use serde_json::Value;
use std::{fmt::Write, io, path::Path};
use za_protocol::EventKind;
use za_web::MetricSample as Sample;

pub(super) struct Key(String);

impl Key {
    pub(super) fn open(home: &Path) -> io::Result<Self> {
        let invalid = || io::Error::other("проверьте файл ZA_HOME/metrics.token и права на него");
        if METRICS.read(home).map_err(|_| invalid())?.is_none() {
            let new = super::token()?;
            // Another server sharing the profile may have won the race.
            let _ = METRICS.replace(home, None, Some(new.as_bytes()));
        }
        let bytes = METRICS.read(home).ok().flatten().ok_or_else(invalid)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if home.join("metrics.token").metadata()?.permissions().mode() & 0o077 != 0 {
                return Err(invalid());
            }
        }
        let raw = std::str::from_utf8(&bytes)
            .map_err(|_| invalid())?
            .trim_end_matches(['\r', '\n']);
        if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        Ok(Self(raw.to_owned()))
    }

    fn accepts(&self, headers: &HeaderMap) -> bool {
        super::single(headers, "authorization")
            .and_then(|v| v.split_once(' '))
            .is_some_and(|(scheme, credential)| {
                scheme.eq_ignore_ascii_case("Bearer") && super::same(&self.0, credential)
            })
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Counters {
    reports: u64,
    input: u64,
    cached: u64,
    output: u64,
    started: u64,
    finished: u64,
    failed: u64,
    lost: u64,
}

impl Counters {
    pub(crate) fn skipped(&mut self, n: u64) {
        self.lost = self.lost.saturating_add(n);
    }

    pub(super) fn observe(&mut self, kind: &EventKind, payload: &Value) {
        match kind {
            EventKind::ToolStarted => self.started = self.started.saturating_add(1),
            EventKind::ToolFinished => {
                self.finished = self.finished.saturating_add(1);
                if payload["is_error"] != false || payload["command_ok"] == false {
                    self.failed = self.failed.saturating_add(1);
                }
            }
            EventKind::ModelUsage => {
                let tokens = |k: &str| payload["usage"][k].as_u64().unwrap_or_default();
                self.reports = self.reports.saturating_add(1);
                self.input = self.input.saturating_add(tokens("input"));
                self.cached = self.cached.saturating_add(tokens("cached"));
                self.output = self.output.saturating_add(tokens("output"));
            }
            _ => {}
        }
    }
}

pub(super) struct Snapshot {
    pub(super) counters: Counters,
    pub(super) events: u64,
    pub(super) bytes: usize,
    pub(super) waiting: bool,
    pub(super) active: bool,
}

pub(super) fn samples(session: &super::dialog::Session) -> Vec<Sample> {
    let scheduler = session.scheduler.as_ref().map(|s| s.totals());
    let mut samples = Vec::with_capacity(16);
    let snapshot = session.metrics();
    let c = snapshot.counters;
    samples.push(Sample {
        name: "zeroagent_ui_events_total",
        description: "UI events created, excluding replays.",
        counter: true,
        value: snapshot.events,
    });
    samples.push(Sample {
        name: "zeroagent_ui_buffer_bytes",
        description: "Text bytes retained in the in-memory UI event queue.",
        counter: false,
        value: snapshot.bytes as u64,
    });
    samples.push(Sample {
        name: "zeroagent_ui_active",
        description: "Whether the interactive session has an active run.",
        counter: false,
        value: u64::from(snapshot.active),
    });
    samples.push(Sample {
        name: "zeroagent_ui_waiting",
        description: "Whether the interactive session awaits input, including idle.",
        counter: false,
        value: u64::from(snapshot.waiting),
    });
    samples.push(Sample {
        name: "zeroagent_ui_skipped_events_total",
        description: "Agent events skipped due to receiver lag.",
        counter: true,
        value: c.lost,
    });
    samples.push(Sample {
        name: "zeroagent_ui_usage_reports_total",
        description: "Model usage events observed by the interactive session.",
        counter: true,
        value: c.reports,
    });
    samples.push(Sample {
        name: "zeroagent_ui_input_tokens_total",
        description: "Observed model input tokens including cache hits.",
        counter: true,
        value: c.input,
    });
    samples.push(Sample {
        name: "zeroagent_ui_cached_tokens_total",
        description: "Observed model input tokens served from cache.",
        counter: true,
        value: c.cached,
    });
    samples.push(Sample {
        name: "zeroagent_ui_output_tokens_total",
        description: "Observed model output tokens.",
        counter: true,
        value: c.output,
    });
    samples.push(Sample {
        name: "zeroagent_ui_tool_starts_total",
        description: "Tool starts observed by the interactive session.",
        counter: true,
        value: c.started,
    });
    samples.push(Sample {
        name: "zeroagent_ui_tool_finishes_total",
        description: "Tool completions observed by the interactive session.",
        counter: true,
        value: c.finished,
    });
    samples.push(Sample {
        name: "zeroagent_ui_tool_errors_total",
        description: "Observed tools that failed or returned unsuccessful commands.",
        counter: true,
        value: c.failed,
    });
    if let Some((rounds, projects, busy, errors)) = scheduler {
        samples.push(Sample {
            name: "zeroagent_scheduler_rounds_total",
            description: "Completed scheduler rounds.",
            counter: true,
            value: rounds,
        });
        samples.push(Sample {
            name: "zeroagent_scheduler_projects",
            description: "Projects registered with this scheduler.",
            counter: false,
            value: projects as u64,
        });
        samples.push(Sample {
            name: "zeroagent_scheduler_busy_projects",
            description: "Projects locked by another process at last check.",
            counter: false,
            value: busy as u64,
        });
        samples.push(Sample {
            name: "zeroagent_scheduler_error_projects",
            description: "Projects with an error at last check.",
            counter: false,
            value: errors as u64,
        });
    }
    samples
}

pub(super) async fn scrape(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if !app.metrics.as_ref().is_some_and(|k| k.accepts(&headers)) {
        return (Code::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response();
    }
    let mut out = String::new();
    for Sample {
        name,
        description,
        counter,
        value,
    } in samples(&app.session)
    {
        let kind = if counter { "counter" } else { "gauge" };
        writeln!(
            out,
            "# HELP {name} {description}\n# TYPE {name} {kind}\n{name} {value}"
        )
        .expect("format into string");
    }
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        out,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ambiguous_header_is_rejected() {
        let key = Key(super::super::token().unwrap());
        let mut headers = HeaderMap::new();
        let value = format!("Bearer {}", key.0)
            .parse::<axum::http::HeaderValue>()
            .unwrap();
        headers.insert(header::AUTHORIZATION, value.clone());
        assert!(key.accepts(&headers));
        headers.append(header::AUTHORIZATION, value);
        assert!(!key.accepts(&headers));
    }

    #[test]
    fn monotonic_counts_including_tool_errors_and_skips() {
        let mut c = Counters::default();
        for p in [
            json!({"is_error":false}),
            json!({"is_error":true}),
            json!({"is_error":false,"command_ok":false}),
        ] {
            c.observe(&EventKind::ToolStarted, &p);
            c.observe(&EventKind::ToolFinished, &p);
        }
        c.skipped(7);
        c.skipped(2);
        assert_eq!((c.started, c.finished, c.failed, c.lost), (3, 3, 2, 9));
        for n in [u64::MAX, 1] {
            c.observe(
                &EventKind::ModelUsage,
                &json!({"usage":{"input":n,"cached":3,"output":2}}),
            );
        }
        assert_eq!(
            (c.reports, c.input, c.cached, c.output),
            (2, u64::MAX, 6, 4)
        );
    }
}
