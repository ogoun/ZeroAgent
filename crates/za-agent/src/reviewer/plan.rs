//! Оценка для двух независимых читателей одной модели. Условия допуска
//! к параллельной работе проверяет шлюз заново при каждом запросе.
use serde::Serialize;
use za_protocol::Budget;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewMode {
    Single,
    Pair,
    Auto,
    /// Direct read-only answer or two independent readers, depending on the task.
    Team,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ReviewPlan {
    mode: ReviewMode,
    available: Option<u32>,
    recommended: u8,
    selected: u8,
    reason: &'static str,
}

impl ReviewPlan {
    pub fn new(mode: ReviewMode, available: Option<u32>, budget: &Budget) -> Self {
        // Два независимых прочтения и два finish, затем один ответ.
        // Для прочих единиц пока нет калиброванной нижней оценки.
        let (recommended, reason) = if available.is_none() {
            (1, "unknown_capacity")
        } else if available.unwrap_or_default() < 2 {
            (1, "capacity")
        } else if budget.steps.is_some_and(|n| n < 5) {
            (1, "steps")
        } else if budget.tokens.is_some()
            || budget.usd.is_some()
            || budget.duration_ms.is_some()
            || budget.gpu_ms.is_some()
        {
            (1, "unpriced_budget")
        } else {
            (2, "independent_readers")
        };
        let selected = match mode {
            ReviewMode::Single => 1,
            ReviewMode::Pair => 2,
            ReviewMode::Auto | ReviewMode::Team => recommended,
        };
        Self {
            mode,
            available,
            recommended,
            selected,
            reason,
        }
    }

    pub fn for_task(mut self, task: &str) -> Self {
        if self.team() && !two_questions(task) {
            self.recommended = 1;
            self.selected = 1;
            self.reason = "one_question";
        }
        self
    }

    pub fn team(self) -> bool {
        matches!(self.mode, ReviewMode::Team)
    }

    pub fn selected(self) -> u8 {
        self.selected
    }

    pub(super) fn forecast(self) -> serde_json::Value {
        // Одно чтение и один finish на независимое заключение.
        serde_json::json!({
            "recommended": self.recommended, "selected": self.selected,
            "manual": !matches!(self.mode, ReviewMode::Auto|ReviewMode::Team),
            "expected_requests": 2 * self.selected
        })
    }

    pub fn explanation(self) -> &'static str {
        match self.reason {
            "one_question" => "нет двух отдельных вопросов через |",
            "unknown_capacity" => "нет данных о параллельной работе локальной модели",
            "capacity" => "в очереди модели доступно меньше двух мест",
            "steps" => "меньше пяти шагов на чтение, отчёты и ответ",
            "unpriced_budget" => "для заданных лимитов пока нет оценки расхода пары",
            _ => "для двух независимых проверок есть места и шаги",
        }
    }
}

pub(super) fn two_questions(task: &str) -> bool {
    task.split_once('|').is_some_and(|(a, b)| {
        // Keep case and punctuation significant for paths and code.
        !a.trim().is_empty()
            && !b.trim().is_empty()
            && !b.contains('|')
            && !a.split_whitespace().eq(b.split_whitespace())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn team_requires_both_explicit_parts_and_usable_capacity() {
        for (capacity, task, steps, selected) in [
            (2, "one", 6, 1),
            (2, "a | b | c", 6, 1),
            (2, "a | ", 6, 1),
            (2, "check docs | check   docs ", 6, 1),
            (2, "check A | check a", 6, 2),
            (1, "a | b", 6, 1),
            (2, "a | b", 4, 1),
            (2, "a | b", 5, 2),
        ] {
            let budget = Budget {
                steps: Some(steps),
                ..Default::default()
            };
            let plan = ReviewPlan::new(ReviewMode::Team, Some(capacity), &budget).for_task(task);
            assert_eq!(plan.selected(), selected);
            assert_eq!(plan.forecast()["manual"], false);
        }
    }

    #[test]
    fn auto_reserves_two_reads_two_reports_and_the_answer() {
        let plan = |slots, steps| {
            ReviewPlan::new(
                ReviewMode::Auto,
                slots,
                &Budget {
                    steps,
                    ..Budget::default()
                },
            )
            .selected()
        };
        assert_eq!(plan(None, None), 1);
        assert_eq!(plan(Some(1), Some(20)), 1);
        assert_eq!(plan(Some(2), Some(4)), 1);
        assert_eq!(plan(Some(2), Some(5)), 2);
        assert_eq!(plan(Some(9), None), 2);
    }

    #[test]
    fn explicit_choices_survive_the_estimate() {
        let capped = Budget {
            tokens: Some(4096),
            ..Budget::default()
        };
        for mode in [ReviewMode::Pair, ReviewMode::Auto] {
            let plan = ReviewPlan::new(mode, Some(2), &capped);
            assert_eq!(plan.recommended, 1);
            assert_eq!(
                plan.selected(),
                if matches!(mode, ReviewMode::Pair) {
                    2
                } else {
                    1
                }
            );
        }
        let plan = ReviewPlan::new(ReviewMode::Single, Some(2), &Budget::default());
        assert_eq!((plan.recommended, plan.selected()), (2, 1));
    }
}
