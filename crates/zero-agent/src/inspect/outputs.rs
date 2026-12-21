//! UI-034. The user sees the output number used in the receipt. The path
//! stays on this machine, including between opening the report and a click.
use super::{ProjectStore, RunId};
use za_protocol::{Actor, Event, EventKind, RunRole, RunStatus, SCHEMA_V, Seq};

#[derive(serde::Serialize)]
pub(super) struct Media {
    reference: String,
    ordinal: usize,
    video: bool,
    #[serde(skip)]
    path: String,
    #[serde(skip)]
    digest: String,
}

pub(super) struct Verified {
    pub media: Vec<Media>,
    goal: za_agent::quality::Goal,
    at: Seq,
    command: Seq,
    receipt: Seq,
    files: usize,
}

#[derive(serde::Serialize)]
pub(super) struct Claim {
    plan: String,
    command: String,
    receipt: String,
    answer: String,
    done: String,
    files: usize,
}

fn trusted(e: &Event, actor: Actor) -> bool {
    e.actor == actor && !e.tainted && e.schema_v == SCHEMA_V
}

impl Verified {
    pub(super) async fn claim(
        &self,
        store: &ProjectStore,
        turn: &Event,
        plan: &Event,
        review_ok: bool,
    ) -> Option<Claim> {
        if !review_ok
            || !trusted(turn, Actor::Runtime)
            || !trusted(plan, Actor::Model)
            || turn.payload["goal"] != true
            || self.receipt >= turn.seq
            || plan.seq >= turn.seq
            || !self
                .goal
                .confirms_completion(&turn.payload["plan"], &plan.payload)
        {
            return None;
        }
        let run = turn.run_id;
        let row = store.get_run(run).await.ok()??;
        if row.role != RunRole::Top
            || row.parent_id.is_some()
            || row.root_id != run
            || row.status != RunStatus::Done
            || row.generation == 0
        {
            return None;
        }
        let answer = store
            .latest_event(run, EventKind::TurnFinished)
            .await
            .ok()??;
        let done = store.latest_event(run, EventKind::RunStatus).await.ok()??;
        if !trusted(&answer, Actor::Runtime)
            || !trusted(&done, Actor::Runtime)
            || turn.seq >= answer.seq
            || answer.seq > self.at
            || self.at >= done.seq
            || answer.payload["outcome"] != "answer"
            || answer.payload["calls"] != 0
            || !turn.payload["turn"].is_u64()
            || answer.payload["turn"] != turn.payload["turn"]
            || answer.payload["step"] != turn.payload["step"]
            || done.payload["to"] != "done"
            || done.payload["generation"] != row.generation
        {
            return None;
        }
        Some(Claim {
            plan: plan.seq.0.to_string(),
            command: self.command.0.to_string(),
            receipt: self.receipt.0.to_string(),
            answer: answer.seq.0.to_string(),
            done: done.seq.0.to_string(),
            files: self.files,
        })
    }
}

pub(super) async fn collect(
    store: &ProjectStore,
    run: RunId,
    starts: &[Event],
    ends: &[Event],
) -> Option<Verified> {
    // Never fall back to an earlier success after a failed or incomplete check.
    let start = starts.iter().find(|e| e.payload["name"] == "bash")?;
    let end = ends.iter().find(|e| e.payload["name"] == "bash")?;
    let p = &end.payload;
    let args = &start.payload["arguments"];
    if !trusted(start, Actor::Runtime)
        || !trusted(end, Actor::Tool)
        || start.seq >= end.seq
        || p["command_ok"] != true
        || p["is_error"] != false
        || p["exit_code"] != 0
        || p["effect_key"].as_str().is_none_or(str::is_empty)
        || p["call_id"].as_str().is_none_or(str::is_empty)
        || start.payload["effect_key"] != p["effect_key"]
        || start.payload["call_id"] != p["call_id"]
        || (args.get("cwd").is_some() && args["cwd"] != ".")
    {
        return None;
    }
    let (at, mut state) = store.latest_snapshot(run).await.ok()??;
    if end.seq > at {
        return None;
    }
    let goal: za_agent::quality::Goal =
        serde_json::from_value(state.get_mut("counters")?.get_mut("goal")?.take()).ok()?;
    let files = goal.checked_outputs(args["cmd"].as_str()?, &p["artifacts"])?;
    let count = files.len();
    let media = files
        .into_iter()
        .enumerate()
        .filter_map(|(i, (path, digest))| {
            let video = match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => false,
                "mp4" | "m4v" | "mov" | "webm" | "ogv" => true,
                _ => return None,
            };
            let hash = blake3::Hash::from_hex(digest).ok()?;
            Some(Media {
                reference: format!("{run}/{}/{i}/{hash}", end.seq.0),
                ordinal: i + 1,
                video,
                path: path.to_owned(),
                digest: hash.to_hex().to_string(),
            })
        })
        .collect();
    Some(Verified {
        media,
        goal,
        at,
        command: start.seq,
        receipt: end.seq,
        files: count,
    })
}

pub(crate) async fn resolve_media(
    store: &ProjectStore,
    reference: &str,
) -> Option<(String, String)> {
    let run = RunId(reference.split_once('/')?.0.parse().ok()?);
    let starts = store
        .recent_by_kind(run, EventKind::ToolStarted, 100)
        .await
        .ok()?;
    let ends = store
        .recent_by_kind(run, EventKind::ToolFinished, 100)
        .await
        .ok()?;
    let item = collect(store, run, &starts, &ends)
        .await?
        .media
        .into_iter()
        .find(|item| item.reference == reference)?;
    Some((item.path, item.digest))
}
