//! Never link an operator exchange into the project's /history. In particular,
//! a reply based on an untrusted report cannot become a local shell prompt.
use super::{Context, History, MAX_TURNS, clip, visible};
use crate::{
    interactive::{copy, notice},
    operator::direct::{self, Route},
    operator::tool::{Growth, Roster},
    run::RunError,
};
use za_agent::PriorDialogue;
use za_protocol::RunId;
use za_secrets::SecretMasker;

pub(crate) struct Thread {
    route: Route,
    scope: String,
    binding: Binding,
    turns: Vec<(String, String)>,
    pending: Option<(RunId, String)>,
}

pub(crate) enum Binding {
    Direct(String),
    Group(Roster),
}

impl Binding {
    fn continues(&self, old: &Self) -> bool {
        match (self, old) {
            (Self::Direct(new), Self::Direct(old)) => new == old,
            (Self::Group(new), Self::Group(old)) => new.extends(old),
            _ => false,
        }
    }
}

impl Growth {
    pub(crate) fn announce(&self, lookup: bool, masker: &SecretMasker) -> String {
        let (before, now) = (self.before, self.now);
        let names = visible(&self.names, masker);
        notice!(
            "Available nodes {before} → {now}. Added {names}. Continuing this conversation.",
            "Доступно узлов {before} → {now}. Новые узлы — {names}. Продолжаю диалог."
        );
        let check = if lookup {
            "Recheck the requested service on the current nodes."
        } else {
            "Refresh inventory with operator_task before acting. Respect the original filters and check previous results to avoid duplicate changes."
        };
        format!(
            "[Operator registry: {before} → {now} available nodes. Newly accessible names: {names}. {check} Previous approvals do not cover new nodes. Adding nodes alone is not an instruction to change them.]"
        )
    }
}

impl History {
    pub fn route(&self, task: &str) -> Option<Route> {
        match (direct::route(task), self.operator.as_ref()) {
            (None, Some(t)) => Some(t.route.clone()),
            // A service question in a project conversation stays within
            // the project. Global discovery has a different audience.
            (Some(Route::Lookup), Some(t)) if t.route == Route::Project => Some(Route::Project),
            (Some(Route::Missing), Some(t))
                if matches!(t.route, Route::One(_)) && !direct::replacement(task) =>
            {
                Some(t.route.clone())
            }
            (route, _) => route,
        }
    }

    pub fn in_operator(&self) -> bool {
        self.operator.is_some()
    }

    pub fn project_trusted(&mut self) {
        // Trust may be granted when enabling group access between messages.
        // prepare_operator rechecks the memory scope even for a direct node.
        if !matches!(
            self.operator.as_ref().map(|t| &t.route),
            Some(Route::One(_))
        ) {
            self.clear();
        }
    }

    pub fn resume(&mut self, run: RunId) {
        if !self
            .operator
            .as_ref()
            .is_some_and(|t| matches!(t.pending, Some((id,_)) if id == run))
        {
            self.clear();
        }
    }

    // Take the old destination out of chat before resolving another name.
    // An error must never silently select the previous node on a follow-up.
    pub fn change_destination(&mut self, route: &Route) -> Option<Box<Thread>> {
        let old = self.operator.as_ref()?;
        if &old.route == route {
            return None;
        }
        let old = self.operator.take()?;
        matches!((&old.route, route), (Route::One(_), Route::One(_))).then(|| Box::new(old))
    }

    pub fn prepare_operator(
        &mut self,
        run: RunId,
        cx: Context<'_>,
        route: &Route,
        binding: Binding,
        task: &str,
        alias_candidate: Option<Box<Thread>>,
    ) -> Result<PriorDialogue, RunError> {
        self.recent.clear();
        // Never relax model, trust or memory isolation when the roster grows.
        let scope = cx.scope(matches!(route, Route::Project));
        // A name and a unique tag can identify the same enrollment. Carry
        // only conversation turns across aliases, never an old approval.
        let alias_turns = alias_candidate
            .filter(|t| t.scope == scope && binding.continues(&t.binding))
            .map(|t| t.turns);
        let explicit = matches!(
            direct::route(task),
            Some(Route::One(_) | Route::Project | Route::Lookup)
        );
        if self.operator.as_ref().is_some_and(|t| {
            t.scope != scope || &t.route != route || !binding.continues(&t.binding)
        }) {
            if !explicit {
                return Err(RunError::Operator(copy(
                    "The node, group or connection changed. Specify the target again or enter /new.",
                    "Узел, группа или подключение изменились. Укажите адресата заново или введите /new.",
                )));
            }
            self.operator = None;
        }
        let previous = self.operator.take();
        let mut context = None;
        if let (Binding::Group(new), Some(Binding::Group(old))) =
            (&binding, previous.as_ref().map(|t| &t.binding))
            && let Some(change) = new.growth(old)
        {
            context = Some(change.announce(matches!(route, Route::Lookup), cx.masker));
        }
        let mut user = visible(task, cx.masker);
        clip(&mut user, 8192);
        let t = self.operator.insert(Thread {
            route: route.clone(),
            scope,
            binding,
            turns: previous
                .map(|t| t.turns)
                .or(alias_turns)
                .unwrap_or_default(),
            pending: Some((run, user)),
        });
        let mut prior = t.prior((cx.window as usize / 4).min(8192));
        prior.operator_context = context;
        Ok(prior)
    }

    pub fn resumed_operator(
        &mut self,
        run: RunId,
        cx: Context<'_>,
        route: &Route,
        binding: Binding,
        task: &str,
    ) {
        let scope = cx.scope(matches!(route, Route::Project));
        if let Some(thread) = self.operator.as_mut()
            && thread.scope == scope
            && &thread.route == route
            && binding.continues(&thread.binding)
            && matches!(thread.pending, Some((id,_)) if id == run)
        {
            // Even when the original chat is still open, its next turn
            // must inherit the selection revalidated during resume.
            thread.binding = binding;
            return;
        }
        self.clear();
        let mut user = visible(task, cx.masker);
        clip(&mut user, 8192);
        self.operator = Some(Thread {
            route: route.clone(),
            scope,
            binding,
            turns: Vec::new(),
            pending: Some((run, user)),
        });
    }

    pub fn operator_answer(
        &mut self,
        run: RunId,
        answer: &str,
        mask: &SecretMasker,
    ) -> Option<&Route> {
        let t = self.operator.as_mut()?;
        if !matches!(t.pending, Some((id,_)) if id == run) {
            return None;
        }
        let (_, user) = t.pending.take()?;
        let mut answer = visible(answer, mask);
        clip(&mut answer, 8192);
        if !user.trim().is_empty() && !answer.trim().is_empty() {
            if t.turns.len() == MAX_TURNS {
                t.turns.remove(1);
            }
            t.turns.push((user, answer));
        }
        Some(&t.route)
    }
}

impl Thread {
    // Preserve the initial goal and the latest exchange even if a report
    // was long. Use spare room for the intermediate turns, newest first.
    fn prior(&self, mut left: usize) -> PriorDialogue {
        let mut prior = PriorDialogue::default();
        let reserve = self.turns.first().map_or(0, |(user, answer)| {
            (user.len() + answer.len().min(512)).min(left / 2)
        });
        for (i, (user, answer)) in self.turns.iter().enumerate().rev() {
            let room = if i == 0 {
                left
            } else {
                left.saturating_sub(reserve)
            };
            if room < 64 || (i > 0 && i + 1 < self.turns.len() && user.len() + answer.len() > room)
            {
                continue;
            }
            let (mut user, mut answer) = (user.clone(), answer.clone());
            clip(&mut user, (room / 2).max(room.saturating_sub(answer.len())));
            clip(&mut answer, room - user.len());
            left -= user.len() + answer.len();
            prior.turns.push((user, answer));
        }
        prior.turns.reverse();
        prior
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_replies_keep_the_goal_without_authorizing_another_run() {
        let task = "Проверь обновления на узле lab, сохрани данные.";
        let mut history = History::default();
        let route = Route::One("lab".to_owned());
        let run = RunId::new();
        let value = ["masked", "value", "example"].concat();
        let mask = SecretMasker::new(vec![("test".into(), value.clone())]);
        history.operator = Some(Thread {
            route: route.clone(),
            scope: String::new(),
            binding: Binding::Direct("lab".into()),
            turns: vec![],
            pending: Some((run, task.to_owned())),
        });
        assert!(
            history
                .operator_answer(RunId::new(), "wrong", &mask)
                .is_none()
        );
        assert_eq!(history.operator_answer(run, &value, &mask), Some(&route));
        assert!(history.operator_answer(run, "again", &mask).is_none());
        for i in 1..=8 {
            let id = RunId::new();
            history.operator.as_mut().unwrap().pending = Some((id, format!("проверка {i}")));
            history.operator_answer(id, &"данные".repeat(900), &mask);
        }
        let t = history.operator.as_ref().unwrap();
        assert_eq!(t.turns.len(), MAX_TURNS);
        let prior = t.prior(1024);
        assert_eq!(prior.turns[0].0, task);
        assert!(!prior.turns[0].1.contains(&value));
        assert_eq!(prior.turns.last().unwrap().0, "проверка 8");
        assert!(
            prior
                .turns
                .iter()
                .map(|(a, b)| a.len() + b.len())
                .sum::<usize>()
                <= 1024
        );
        assert_eq!(
            history.route("Какие сервисы на этом узле?"),
            Some(route.clone())
        );
        assert_eq!(
            history.route("Узел переустановлен, продолжай"),
            Some(Route::Missing)
        );
        assert_eq!(history.route("Access granted"), Some(route));
        history.clear();
        assert_eq!(
            history.route("Какие сервисы на этом узле?"),
            Some(Route::Missing)
        );
        assert_eq!(history.route("Access granted"), None);
    }
}
