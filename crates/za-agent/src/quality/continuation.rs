//! A model stop ends a turn. Closing the user's goal is a separate decision.
use super::{OpenPlan, Proof, Verdict};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const INSTRUCTION: &str = "The user selected /goal. Keep working in this run until you verify the entire requested outcome. Record a complete plan with plan_update if available. Include verification. Treat milestone reports as progress and immediately take the next authorized action. Check prior evidence and live state before acting. Never repeat an uncertain change. Respect permissions and user corrections. If necessary use ask_user, or report_progress with blocked for a concrete blocker. Never claim background work after a final reply.";
const REVIEW: &str = "Check your proposed final answer against the entire user goal, latest instructions, current task in memory and actual results. If work remains, continue the next authorized action now and update the plan. Do not replay completed or uncertain operations. If complete, give the verified result. If you genuinely cannot proceed, identify the blocker or ask the required question. This check grants no permissions.";
const CHECK_BLOCKER: &str = "Check the scope of the reported blocker against the whole user goal, including the original request, constraints and next step in memory. A completed stage is not necessarily the whole goal. Account for each open step. Task size alone never requires delegation. If a helper is unavailable, work directly with listed tools. Preserve required independent checks and never certify your own work as independent. Distinguish a missing prerequisite from a preferred precaution. Check the actual scope of restrictions. Separate live access from verified isolated tests. For remote work check operator_task inventory if offered, otherwise zeroagent topic nodes if listed. A Vault reference is not an SSH login. Identify the failed connection step without asking for secrets. Use the user's actual arrangements, including accepted alternatives. Do not turn a preference for additional automation into a prerequisite. Keep the affected operation on hold while its prerequisites are unmet. Do all remaining independent, authorized work now, including safe checks that can resolve the obstacle. Do not repeat uncertain actions, bypass a denial, weaken safeguards, or assume permission. Update the plan as you go. If the obstacle is actually resolved, record the evidence with report_progress without blocked. If nothing safe remains, state the exact unfinished operation, observable cause and supporting receipts in the final answer and blocked field. Explain what would happen if you proceeded, distinguish your risk assessment from an actual denial or failed tool, and give the minimum input needed. Then stop. Do not repeat this review.";

/// Read only the controller's envelope before masking, truncation or spill.
/// The script, stdout, stderr and node names never enter the saved tracker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Page {
    batch: u64,
    submitted: Option<usize>,
    received: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    waiting: Vec<String>,
}

impl Page {
    pub(crate) fn capture(out: &za_core::ToolOutput, submitted: bool) -> Option<Self> {
        if out.operator_summary.is_none() && out.command_ok.is_none() {
            return None;
        }
        let v: serde_json::Value = serde_json::from_str(&out.content).ok()?;
        if v.get("check").is_some() || v.get("counts").is_some() || v.get("next_offset").is_none() {
            return None;
        }
        let batch = v["batch"].as_u64()?;
        let total = usize::try_from(v["total"].as_u64()?).ok()?;
        let mut received = Vec::new();
        let mut waiting = Vec::new();
        for row in v["nodes"].as_array()? {
            let result = &row["result"];
            if result["command"]["code"].is_i64()
                || result["exit"]["code"].is_i64()
                || matches!(result.as_str(), Some("failed" | "denied" | "unsupported"))
                || (row["not_queued"] == true
                    && matches!(result.as_str(), Some("offline" | "busy")))
            {
                received.push(super::digest(row["name"].as_str()?));
            } else if result == "pending" {
                waiting.push(super::digest(row["name"].as_str()?));
            }
        }
        if submitted && received.len() == total {
            return None;
        }
        Some(Self {
            batch,
            submitted: submitted.then_some(total),
            received,
            waiting,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Pending {
    total: usize,
    seen: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    waiting: BTreeSet<String>,
    reminded: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub continuous: bool,
    pending: BTreeMap<u64, Pending>,
    milestone: bool,
    blocked: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    blocker_checked: bool,
    /// Only a completion count and a fingerprint survive a checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blocker_at: Option<(usize, Option<String>)>,
    /// Only a published, textual goal report can anchor the next dialogue turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial_answer: bool,
    reviewed: bool,
    stalled: u8,
    completed: u32,
}

impl State {
    pub(crate) fn empty(&self) -> bool {
        self == &Self::default()
    }

    pub(crate) fn reports_blocker(&self) -> bool {
        self.blocked && self.pending.is_empty()
    }

    pub(crate) fn mark_report(&mut self) {
        self.partial_answer = self.pending.is_empty() && (self.blocked || self.stalled >= 2);
    }

    pub fn pending_results(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(crate) fn batches(&self) -> Vec<u64> {
        self.pending
            .iter()
            .filter(|(_, p)| !p.waiting.is_empty())
            .map(|(&id, _)| id)
            .collect()
    }

    pub(crate) fn outstanding(&self) -> Option<String> {
        let (&batch, p) = self.pending.first_key_value()?;
        Some(format!(
            "Operator {}: {}/{} terminal, {} pending at last check. Verify the original batch before proceeding. Never repeat an uncertain change.",
            za_protocol::tool::operator_label(batch),
            p.seen.len(),
            p.total,
            p.waiting.len()
        ))
    }

    /// Only actual pending rows from this run may be consumed. A missing
    /// page, an expired lease or a record from another run is not an exit.
    pub(crate) fn reconcile(
        &mut self,
        batch: u64,
        rows: &[(String, za_core::OperatorJob)],
    ) -> (bool, Option<String>) {
        use za_core::OperatorJob;
        let Some(p) = self.pending.get_mut(&batch) else {
            return (false, None);
        };
        let mut active = false;
        let mut failed = 0;
        let before = p.seen.len();
        for (name, state) in rows {
            let key = super::digest(name);
            if !p.waiting.contains(&key) {
                continue;
            }
            match state {
                OperatorJob::Pending => active = true,
                OperatorJob::Exit(code) => {
                    p.waiting.remove(&key);
                    p.seen.insert(key);
                    failed += usize::from(*code != 0);
                }
                _ => {}
            }
        }
        let new = p.seen.len() - before;
        if new == 0 {
            return (active, None);
        }
        p.reminded = false;
        let left = p.total.saturating_sub(p.seen.len());
        if left == 0 {
            self.pending.remove(&batch);
        }
        (
            active && left != 0,
            Some(format!(
                "Operator {}: {new} new confirmed exits ({failed} nonzero), {left} unconfirmed. This confirms termination only. Read report for this batch and verify the outcome before dependent steps. Never reissue this command.",
                za_protocol::tool::operator_label(batch)
            )),
        )
    }

    pub(crate) fn input(&mut self, goal: bool) {
        self.continuous |= goal;
        self.milestone = false;
        self.blocked = false;
        self.blocker_checked = false;
        self.blocker_at = None;
        self.partial_answer = false;
        self.reviewed = false;
        self.stalled = 0;
        for p in self.pending.values_mut() {
            p.reminded = false;
        }
    }

    pub(crate) fn observe(&mut self, pages: &[Page], proofs: &[Proof], action: bool) {
        for page in pages {
            if let Some(total) = page.submitted {
                self.pending.entry(page.batch).or_insert_with(|| Pending {
                    total,
                    ..Default::default()
                });
            }
            // A standalone report, lookup, recurring schedule or someone
            // else's batch never creates an obligation in this conversation.
            if let Some(p) = self.pending.get_mut(&page.batch) {
                let before = p.seen.len();
                p.seen.extend(page.received.iter().cloned());
                p.waiting.extend(page.waiting.iter().cloned());
                p.waiting.retain(|name| !p.seen.contains(name));
                if p.seen.len() >= p.total {
                    self.pending.remove(&page.batch);
                } else if before < p.seen.len() {
                    p.reminded = false;
                }
            }
        }
        if action {
            self.stalled = 0;
        }
        for proof in proofs {
            match proof {
                Proof::Progress(blocked) => {
                    if !blocked {
                        self.blocker_checked = false;
                        self.blocker_at = None;
                        self.reviewed = false;
                    }
                    self.blocked = *blocked;
                    self.milestone = !blocked;
                }
                Proof::Plan(steps, completed) => {
                    if self.continuous && completed.count_ones() > self.completed {
                        self.stalled = 0;
                        self.completed = completed.count_ones();
                    }
                    if (completed.count_ones() as usize) < steps.len() {
                        self.reviewed = false;
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn finish(
        &mut self,
        plan: Option<&OpenPlan>,
        can_plan: bool,
        ru: bool,
        can_act: bool,
    ) -> Verdict {
        if let Some((&batch, p)) = self.pending.iter_mut().next() {
            let id = za_protocol::tool::operator_label(batch);
            let missing = p.total - p.seen.len();
            if !p.reminded && can_act && !self.blocked {
                p.reminded = true;
                return Verdict::Retry(format!(
                    "Unconfirmed Operator results: {missing}. Read operator_task action report with batch {id} and the original selector. Check pending rows and missing pages. Never reissue the command. Verify results before continuing. If unavailable, explain the blocker."
                ));
            }
            return Verdict::Blocked(if ru {
                format!(
                    "Оператор · {id}. Получено {} из {} результатов. Без подтверждения — {missing}, из них ожидали ответа при последней проверке — {}. Проверьте задание в разделе «Узлы → Задания». Не повторяйте команду до выяснения результата.",
                    p.seen.len(),
                    p.total,
                    p.waiting.len()
                )
            } else {
                format!(
                    "Operator · {id}. Received {} of {} results. Unconfirmed results: {missing}, including {} pending at last check. Check Nodes → Tasks before continuing. Do not repeat the command.",
                    p.seen.len(),
                    p.total,
                    p.waiting.len()
                )
            });
        }
        // A blocker on one step is not evidence that every branch is blocked.
        // A repeated report, a read or a plan rewrite cannot renew this check.
        if self.blocked && can_act {
            let at = plan.filter(|p| !p.missing && !p.rejected_update).map(|p| {
                (
                    usize::from(p.total).saturating_sub(p.pending.len()),
                    p.recent_work.last().cloned(),
                )
            });
            let advanced = matches!((&self.blocker_at,&at),
                (Some((before,last)), Some((done,work))) if done>before && work.is_some() && last!=work
                    && plan.is_some_and(|p| !p.pending.is_empty()));
            if !self.blocker_checked || advanced {
                self.blocker_checked = true;
                self.blocker_at = at;
                return Verdict::Retry(CHECK_BLOCKER.into());
            }
        }
        if (self.continuous && !can_act)
            || (self.blocked && (self.continuous || plan.is_none_or(|p| p.pending.is_empty())))
        {
            return Verdict::Blocked(
                if ru {
                    "Выполнение цели приостановлено из-за препятствия."
                } else {
                    "Goal blocked."
                }
                .into(),
            );
        }
        let missing = self.continuous && can_plan && plan.is_none();
        let open = self.continuous && plan.is_some_and(|p| !p.pending.is_empty());
        if missing || open {
            if self.stalled >= 2 || !can_act {
                return Verdict::Blocked(if ru {
                    "Цель не подтверждена. Модель не продвинулась по плану. Проверьте /evidence."
                } else {
                    "Goal unverified. No further plan progress. Check /evidence."
                }.into());
            }
            self.stalled += 1;
            let next = plan.map_or_else(|| "Record the complete plan with plan_update now.".to_owned(), |p| format!("{} Continue the next unfinished step now. Keep open labels verbatim. Record completed steps with plan_update.", p.summary()));
            return Verdict::Retry(format!(
                "{next} Check prior results. Never repeat actions for plan bookkeeping. Respect refusals. If blocked, report_progress with blocked and explain why."
            ));
        }
        if can_act
            && !self.reviewed
            && (self.continuous || self.milestone && plan.is_none_or(|p| p.pending.is_empty()))
        {
            self.reviewed = true;
            self.milestone = false;
            return Verdict::Retry(REVIEW.into());
        }
        Verdict::Accepted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quality::{Goal, continuous_task, routable_task};
    use serde_json::json;

    #[test]
    fn free_goals_keep_selectors_and_memory_intent_but_never_override_checks() {
        assert_eq!(
            routable_task(" /goal  inspect node dev "),
            Some("inspect node dev")
        );
        assert_eq!(
            continuous_task("/goal -- inspect std::env"),
            Some("inspect std::env")
        );
        assert!(crate::resume_intent("/goal Продолжай"));
        assert!(!crate::resume_intent("/goal inspect node dev"));
        assert!(Goal::parse("/goal inspect node dev").unwrap().is_none());
        assert!(Goal::parse("/goal cargo test :: fix").unwrap().is_some());
        for bad in ["/goal", "/goal --plan bad", "/goal --", "/goal --unknown x"] {
            assert!(Goal::parse(bad).is_err());
            assert!(routable_task(bad).is_none());
        }
        assert_eq!(routable_task("/goal cargo test :: fix"), None);
        assert_eq!(continuous_task("/goals x"), None);
    }

    fn page(batch: u64, submitted: bool, rows: serde_json::Value) -> Page {
        let mut out = za_core::ToolOutput::ok(
            json!({
                "batch":batch,"total":2,"next_offset":null,"nodes":rows,
            })
            .to_string(),
        );
        out.command_ok = Some(false);
        Page::capture(&out, submitted).unwrap()
    }

    #[test]
    fn only_a_recorded_non_delivery_resolves_an_offline_row() {
        let mut state = State::default();
        let a = json!({"name":"alpha","result":"busy","not_queued":true});
        let mut b = json!({"name":"bravo","result":"offline"});
        state.observe(&[page(1, true, json!([a, b]))], &[], true);
        assert!(matches!(
            state.finish(None, false, false, true),
            Verdict::Retry(_)
        ));
        b["not_queued"] = json!(true);
        state.observe(&[page(1, false, json!([b]))], &[], true);
        assert!(matches!(
            state.finish(None, false, false, true),
            Verdict::Accepted
        ));
    }

    #[test]
    fn five_thousand_receipts_survive_pagination_duplicate_pages_and_resume() {
        let mut state = State::default();
        for start in (0..5000).step_by(50) {
            let mut out = za_core::ToolOutput::ok(json!({
                "batch":31,"total":5000,"next_offset":start+50,
                "nodes":(start..start+50).map(|id|json!({"name":format!("node-{id}"),"result":{"exit":{"code":0}}})).collect::<Vec<_>>(),
            }).to_string());
            out.command_ok = Some(true);
            let page = Page::capture(&out, start == 0).unwrap();
            state.observe(std::slice::from_ref(&page), &[], true);
            if start == 2450 {
                state = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
                state.observe(&[page], &[], true);
            }
            if start < 4950 {
                assert!(matches!(
                    state.finish(None, false, false, true),
                    Verdict::Retry(_)
                ));
            }
        }
        assert!(matches!(
            state.finish(None, false, false, true),
            Verdict::Accepted
        ));
    }

    #[test]
    fn late_receipts_are_scoped_consumed_once_and_do_not_fill_missing_pages() {
        use za_core::OperatorJob::*;
        let mut state = State::default();
        let row = json!({"name":"private-label","result":"pending"});
        state.observe(&[page(7, true, json!([row]))], &[], true);
        let json = serde_json::to_string(&state).unwrap();
        assert!(!json.contains("private-label"));
        let mut state: State = serde_json::from_str(&json).unwrap();
        assert_eq!(state.batches(), [7]);
        let check = |state: &mut State, batch, job| {
            state.reconcile(batch, &[("private-label".into(), job)])
        };
        assert_eq!(check(&mut state, 7, Pending), (true, None));
        assert_eq!(check(&mut state, 8, Exit(0)), (false, None));
        assert_eq!(check(&mut state, 7, Expired), (false, None));
        assert_eq!(
            state.reconcile(7, &[("other".into(), Exit(0))]),
            (false, None)
        );
        assert!(
            check(&mut state, 7, Exit(71))
                .1
                .unwrap()
                .contains("1 nonzero")
        );
        assert_eq!(check(&mut state, 7, Exit(0)), (false, None));
        state.observe(&[page(7, false, json!([row]))], &[], true);
        assert!(state.batches().is_empty());
        assert!(state.outstanding().unwrap().contains("1/2"));
        state.observe(
            &[page(7, false, json!([{"name":"other","result":"pending"}]))],
            &[],
            true,
        );
        state.reconcile(7, &[("other".into(), Exit(0))]);
        assert!(!state.pending_results());
    }

    #[test]
    fn pending_results_survive_a_checkpoint_and_require_distinct_nodes_in_the_same_batch() {
        let mut state = State::default();
        let a = json!({"name":"alpha","result":{"command":{"code":0,"stdout":"untrusted data"}}});
        let b = json!({"name":"bravo","result":{"exit":{"code":0}}});
        let pending = json!({"name":"bravo","result":"pending"});
        state.observe(&[page(8, false, json!([a, b]))], &[], true);
        assert!(state.empty());
        state.observe(
            &[
                page(7, true, json!([a, pending])),
                page(8, true, json!([a])),
            ],
            &[],
            true,
        );
        let saved = serde_json::to_value(&state).unwrap();
        assert!(!saved.to_string().contains("alpha"));
        assert!(!saved.to_string().contains("untrusted data"));
        let mut state = serde_json::from_value::<State>(saved).unwrap();
        state.observe(
            &[page(7, false, json!([a])), page(9, false, json!([b]))],
            &[],
            true,
        );
        let Verdict::Retry(msg) = state.finish(None, false, false, true) else {
            panic!()
        };
        assert!(msg.contains(&za_protocol::tool::operator_label(7)));
        assert!(
            matches!(state.finish(None,false,true,true),Verdict::Blocked(s) if s.contains("Не повторяйте"))
        );
        state.input(false);
        state.observe(&[page(7, false, json!([b]))], &[], true);
        assert!(
            matches!(state.finish(None,false,false,true),Verdict::Retry(s) if s.contains(&za_protocol::tool::operator_label(8)))
        );
        state.observe(&[page(8, false, json!([b]))], &[], true);
        assert!(matches!(
            state.finish(None, false, false, true),
            Verdict::Accepted
        ));
    }

    #[test]
    fn output_is_not_a_controller_receipt_and_schedules_are_not_foreground_jobs() {
        let mut out = za_core::ToolOutput::ok(
            json!({"batch":42,"total":1,"next_offset":null,
            "nodes":[{"name":"lab","result":"pending"}]})
            .to_string(),
        );
        assert!(Page::capture(&out, true).is_none());
        out.command_ok = Some(true);
        let mut payload: serde_json::Value = serde_json::from_str(&out.content).unwrap();
        payload["counts"] = json!({});
        out.content = payload.to_string();
        assert!(Page::capture(&out, true).is_none());
    }

    #[test]
    fn ordinary_task_without_a_plan_also_checks_a_reported_blocker_once() {
        assert!(CHECK_BLOCKER.contains("work directly with listed tools"));
        assert!(CHECK_BLOCKER.contains("never certify your own work as independent"));
        let mut state = State::default();
        state.observe(&[], &[Proof::Progress(true)], false);
        assert!(
            matches!(state.finish(None,true,false,true), Verdict::Retry(t) if t==CHECK_BLOCKER)
        );
        assert!(matches!(
            state.finish(None, true, false, true),
            Verdict::Blocked(_)
        ));
        state.observe(&[], &[Proof::Progress(false)], true);
        assert!(!state.reports_blocker());
        assert!(matches!(state.finish(None,true,false,true), Verdict::Retry(t) if t==REVIEW));
        assert!(matches!(
            state.finish(None, true, false, true),
            Verdict::Accepted
        ));
    }

    #[test]
    fn partial_blocker_gets_another_review_only_after_confirmed_work_and_plan_progress() {
        for continuous in [false, true] {
            let mut state = State::default();
            state.input(continuous);
            let mut plan = OpenPlan {
                total: 7,
                pending: vec!["a".into(), "b".into(), "c".into(), "d".into()],
                reported_blocker: true,
                ..Default::default()
            };
            let check = |s: &mut State, p: &OpenPlan| {
                s.observe(&[], &[Proof::Progress(true)], false);
                matches!(s.finish(Some(p),true,false,true), Verdict::Retry(t) if t==CHECK_BLOCKER)
            };
            assert!(check(&mut state, &plan));
            state = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert!(!check(&mut state, &plan));
            plan.recent_work.push("new-receipt".into());
            assert!(!check(&mut state, &plan));
            // A completed stage plus a newly discovered stage leave four open.
            plan.total = 8;
            plan.pending[0] = "e".into();
            assert!(check(&mut state, &plan));
            plan.total = 9;
            assert!(!check(&mut state, &plan));
            plan.recent_work.push("another".into());
            plan.rejected_update = true;
            assert!(!check(&mut state, &plan));
            let verdict = state.finish(Some(&plan), true, false, false);
            if continuous {
                assert!(matches!(verdict, Verdict::Blocked(_)));
            } else {
                // In ordinary mode the subsequent open-plan gate decides.
                assert!(matches!(verdict, Verdict::Accepted));
                assert!(matches!(plan.finish(false, false), Verdict::Blocked(_)));
            }
        }
    }

    #[test]
    fn progress_across_many_steps_is_not_a_stall_and_a_correction_reopens_review() {
        let mut state = State::default();
        state.input(true);
        let mut plan = None;
        for done in 0..=5 {
            let proof = [Proof::Plan(
                (1..=5).map(|i| format!("stage {i}")).collect(),
                (1 << done) - 1,
            )];
            state.observe(&[], &proof, false);
            OpenPlan::observe(&mut plan, &proof);
            let Verdict::Retry(reason) = state.finish(plan.as_deref(), true, true, true) else {
                panic!()
            };
            assert_eq!(reason == REVIEW, done == 5);
        }
        assert!(matches!(
            state.finish(plan.as_deref(), true, true, true),
            Verdict::Accepted
        ));
        state.input(false);
        assert!(matches!(
            state.finish(plan.as_deref(), true, true, true),
            Verdict::Retry(_)
        ));
        assert!(matches!(
            state.finish(plan.as_deref(), true, true, false),
            Verdict::Blocked(_)
        ));
    }
}
