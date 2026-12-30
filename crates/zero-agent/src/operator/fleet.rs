//! Controller-side selection. No expanded list of thousands of nodes in the tool schema.
use super::{Controller, Error, Registry, Result, now};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use za_operator::{Details, Frequency, Kind, Platform};

#[derive(Clone, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Args {
    #[serde(skip)]
    grouped: bool,
    pub node: String,
    pub action: Action,
    #[serde(default)]
    pub os: Option<Platform>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default)]
    pub recipe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip)]
    pub(super) stage: Option<za_operator::Stage>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub independent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance: Option<za_operator::Maintenance>,
    #[serde(default)]
    pub service: Option<za_operator::ServiceName>,
    #[serde(default, deserialize_with = "parse_batch")]
    pub batch: Option<u64>,
    #[serde(default)]
    pub offset: usize,
}
fn parse_batch<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<u64>, D::Error> {
    Option::<Value>::deserialize(d)?
        .map(|v| {
            za_llm::http::operator_batch(&v)
                .ok_or_else(|| serde::de::Error::custom("invalid batch id"))
        })
        .transpose()
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    Inventory,
    Report,
    ServiceStatus,
    ServicePaths,
    Command,
    Upload,
    Download,
    PackagesCheck,
    PackagesUpdateOnce,
    ListenersOnce,
    ListenersWeekly,
    SecurityUpdatesOnce,
    SecurityUpdatesDaily,
    RecipeOnce,
    RecipeDaily,
    RecipeWeekly,
    CancelBatch,
}
use Action::*;

pub(crate) fn maintenance_text(m: &za_operator::Maintenance, command: &str, ru: bool) -> String {
    let mut labels = if ru {
        [
            "До изменения",
            "Изменение и выход из обслуживания",
            "Проверка результата",
            "Возврат и выход из обслуживания",
            "Проверка восстановления",
        ]
    } else {
        [
            "Precheck",
            "Apply and exit maintenance",
            "Verify target",
            "Roll back and exit maintenance",
            "Verify recovery",
        ]
    };
    if let Some(after) = m.resume_after {
        use za_operator::ResumeAfter::*;
        labels[1] = if ru {
            "Выполнить один раз"
        } else {
            "Apply once"
        };
        labels[2] = match (after, ru) {
            (NewBoot, true) => "Проверить после новой загрузки ОС",
            (NewBoot, false) => "Verify after a new OS boot",
            (OperatorRestart, true) => "Проверить после перезапуска Оператора",
            (OperatorRestart, false) => "Verify after the Operator restarts",
        };
    }
    labels
        .into_iter()
        .zip([
            m.precheck.as_str(),
            command,
            &m.verify,
            &m.rollback,
            &m.restored,
        ])
        .enumerate()
        .map(|(i, (label, text))| format!("{}. {label}\n{text}", i + 1))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[test]
fn report_accepts_cloud_handle_and_original_local_number() {
    for batch in [json!("op_000001_0000001"), json!(268435457)] {
        let args: Args =
            serde_json::from_value(json!({"action":"report","node":"*","batch":batch})).unwrap();
        assert_eq!(args.batch, Some(268435457));
    }
    assert!(
        serde_json::from_value::<Args>(json!({"action":"report","node":"*","batch":"fake"}))
            .is_err()
    );
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub(super) struct Member {
    pub(super) binding: String,
    pub(super) grant: String,
    pub(super) details: Details,
    #[serde(skip)]
    pub(super) seen: u64,
}
pub(super) type Members = BTreeMap<String, Member>;

pub(super) fn direct_member(hub: &Controller, name: &str) -> Option<Members> {
    let node = hub.node_status(name)?;
    let member = Member {
        binding: node.binding,
        grant: String::new(),
        details: hub.details(name)?.clone(),
        seen: node.last_seen?,
    };
    Some(BTreeMap::from([(name.to_owned(), member)]))
}

pub(super) fn members(hub: &Controller, project: &str, trust: &str) -> Members {
    hub.status()
        .into_iter()
        .filter_map(|s| {
            let grant = hub.authorization(&s.name, project, trust)?.to_owned();
            let details = hub.details(&s.name)?.clone();
            Some((
                s.name,
                Member {
                    binding: s.binding,
                    grant,
                    details,
                    seen: s.last_seen?,
                },
            ))
        })
        .collect()
}

// A worker can install a signed release between any two polls. Its updater
// reports status, not permission to execute a job. Keep every other field
// (including future capabilities) in the approval and result checks.
fn omit_update_status(details: &mut Details) {
    details.inventory.version = None;
    details.inventory.self_update = false;
    details.inventory.update_failed = false;
}

pub(super) fn same_access(a: &Details, b: &Details) -> bool {
    if a == b {
        return true;
    }
    let (mut a, mut b) = (a.clone(), b.clone());
    omit_update_status(&mut a);
    omit_update_status(&mut b);
    a == b
}

// Up to 0.0.5 checkpoints included the exact updater state. Accept that
// format only on an exact match against the original, still authorized nodes.
pub(super) fn legacy_digest(project: &str, trust: &str, nodes: &Members) -> Result<String> {
    let bytes = serde_json::to_vec(&(project, trust, nodes)).map_err(|_| Error::Job)?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

pub(super) fn digest(project: &str, trust: &str, nodes: &Members) -> Result<String> {
    // Keep at most one temporary member for large fleets. The registry and
    // the UI still see the complete inventory, including update failures.
    struct Access<'a>(&'a Members);
    impl Serialize for Access<'_> {
        fn serialize<S: serde::Serializer>(
            &self,
            serializer: S,
        ) -> std::result::Result<S::Ok, S::Error> {
            serializer.collect_map(self.0.iter().map(|(name, member)| {
                let mut row = member.clone();
                omit_update_status(&mut row.details);
                (name, row)
            }))
        }
    }
    let mut hash = blake3::Hasher::new();
    serde_json::to_writer(&mut hash, &(project, trust, Access(nodes))).map_err(|_| Error::Job)?;
    Ok(hash.finalize().to_hex().to_string())
}

/// Re-read grants and identities, restricting wildcard selection to the
/// original names BEFORE checking their complete digest. A new node cannot
/// join a pending operation. A missing or replaced member fails the check.
pub(super) fn checked_members(
    hub: &Controller,
    project: &str,
    trust: &str,
    expected: &str,
    limit: Option<&Members>,
) -> Result<Members> {
    let mut current = members(hub, project, trust);
    if let Some(original) = limit {
        current.retain(|name, _| original.contains_key(name));
    }
    if digest(project, trust, &current)? != expected {
        return Err(Error::Changed);
    }
    Ok(current)
}

// A recent poll only describes connectivity. Queued work must not inherit
// yesterday's successful exit, nor should a future timer hide a failed run.
pub(super) fn task_status(
    active: Option<za_operator::Job>,
    scheduled: Option<&za_operator::Schedule>,
    last: Option<&za_operator::ResultRow>,
    at: u64,
) -> &'static str {
    use za_operator::Report as R;
    if active.is_some() {
        return "issued";
    }
    if scheduled.is_some_and(|s| s.due <= at || s.frequency == Frequency::Once) {
        return "queued";
    }
    let Some(row) = last else {
        return if scheduled.is_some() {
            "queued"
        } else {
            "idle"
        };
    };
    match row.report {
        R::Exit { code: 0 }
        | R::Ports { .. }
        | R::Service(_)
        | R::ServicePaths(_)
        | R::Packages { .. }
        | R::Updated { .. } => "completed",
        R::Interrupted | R::Expired => "unknown",
        R::Unsupported => match row.apt {
            Some(za_operator::AptDiagnosis::Pending) => "issued",
            Some(za_operator::AptDiagnosis::Checked(f)) if f.cached_upgradable.is_some() => {
                "completed"
            }
            _ => "unsupported",
        },
        R::Denied => "denied",
        _ => "failed",
    }
}

impl Args {
    pub(super) fn direct_allowed(&self, nodes: &Members) -> bool {
        self.single()
            && (self.batch.is_none() || self.action == Report)
            && self.offset == 0
            && (self.read()
                || self.console(nodes).is_some()
                || (self.action == Upload && self.approval(nodes).is_some())
                || self.probe().is_some()
                || nodes.get(&self.node).is_some_and(|node| {
                    self.job(node).is_some_and(|(kind, frequency)| {
                        frequency == Frequency::Once && node.details.inventory.allows(kind)
                    })
                }))
            && self.selected(nodes).is_ok()
    }

    pub(super) fn direct_run(&self, hub: &mut Controller, nodes: &Members) -> Result<Value> {
        if !self.direct_allowed(nodes) {
            return Err(Error::Job);
        }
        if self.read() {
            return self.report(hub, nodes);
        }
        let (kind, frequency) = self
            .job(nodes.get(&self.node).ok_or(Error::Job)?)
            .ok_or(Error::Job)?;
        hub.schedule(&self.node, kind, frequency, now()?)?;
        Ok(json!({"state":"queued","node":self.node,"action":self.action}))
    }

    // A one-shot observation may create a queue receipt. Running a recipe
    // or changing a schedule is never an observation, even with a benign name.
    pub(super) fn observation(&self) -> bool {
        matches!(
            self.action,
            Inventory | Report | ListenersOnce | ServiceStatus | ServicePaths | PackagesCheck
        )
    }

    pub(super) fn console(&self, nodes: &Members) -> Option<za_operator::Console> {
        if matches!(self.action, Upload | Download) {
            let selected = self.selected(nodes).ok()?;
            let inv = &selected.first()?.1.details.inventory;
            let cmd = za_operator::Console {
                platform: inv.platform,
                text: String::new(),
                maintenance: None,
                stage: Some(if self.action == Download {
                    za_operator::Transfer::Download {
                        source: self.remote_path.clone()?,
                    }
                } else {
                    za_operator::Transfer::Upload(self.stage.clone()?)
                }),
            };
            return (cmd.permitted(inv) && selected[0].1.details.management.allows_console(&cmd))
                .then_some(cmd);
        }
        if self.action != Command {
            return None;
        }
        let selected = self.selected(nodes).ok()?;
        let cmd = za_operator::Console {
            stage: None,
            platform: selected.first()?.1.details.inventory.platform,
            text: self.command.clone()?,
            maintenance: self.maintenance.clone(),
        };
        let mask = za_secrets::SecretMasker::default();
        if mask.mask(&cmd.text) != cmd.text
            || self.maintenance.as_ref().is_some_and(|m| {
                selected.len() != 1 || m.steps().into_iter().any(|s| mask.mask(s) != s)
            })
        {
            return None;
        }
        selected
            .iter()
            .all(|(_, n)| {
                let inv = &n.details.inventory;
                n.details.management.allows_console(&cmd)
                    && (cmd.platform == za_operator::Platform::Windows)
                        == (inv.platform == za_operator::Platform::Windows)
                    && za_operator::Console {
                        stage: None,
                        platform: inv.platform,
                        text: cmd.text.clone(),
                        maintenance: cmd.maintenance.clone(),
                    }
                    .permitted(inv)
            })
            .then_some(cmd)
    }

    pub(super) fn read_only(&self, nodes: &Members) -> bool {
        self.observation()
            || self
                .console(nodes)
                .is_some_and(|c| c.observation().is_some())
    }

    pub(super) fn preapproved(&self, nodes: &Members) -> bool {
        self.allowed_by_targets(nodes, false)
    }

    pub(super) fn task_eligible(&self, nodes: &Members) -> bool {
        // A task ends. It cannot grant ongoing authority to a schedule.
        matches!(
            self.action,
            Command | Upload | Download | PackagesUpdateOnce | SecurityUpdatesOnce | RecipeOnce
        ) && self.allowed_by_targets(nodes, true)
    }

    fn allowed_by_targets(&self, nodes: &Members, task: bool) -> bool {
        self.selected(nodes).is_ok_and(|selected| {
            !selected.is_empty()
                && selected.iter().all(|(_, n)| {
                    let policy = &n.details.management;
                    policy.automatic()
                        || (task && policy.node_auto.is_none() && policy.group.is_none())
                })
        })
    }

    pub(super) fn probe(&self) -> Option<Kind> {
        match self.action {
            ServiceStatus => Some(Kind::Service(self.service?)),
            ServicePaths => Some(Kind::ServicePaths(self.service?)),
            PackagesCheck => Some(Kind::PackageCheck),
            ListenersOnce => Some(Kind::Listeners),
            _ => None,
        }
    }

    pub fn read(&self) -> bool {
        matches!(self.action, Inventory | Report)
    }
    fn single(&self) -> bool {
        self.node != "*"
            && !self.node.contains(',')
            && self.os.is_none()
            && self.tags.is_empty()
            && self.group.is_none()
    }
    fn legacy(&self) -> bool {
        !self.grouped
            && self.single()
            && self.batch.is_none()
            && self.recipe.is_none()
            && !matches!(
                self.action,
                Inventory
                    | CancelBatch
                    | ServiceStatus
                    | ServicePaths
                    | PackagesCheck
                    | PackagesUpdateOnce
            )
    }
    fn job(&self, node: &Member) -> Option<(Kind, Frequency)> {
        use Frequency::*;
        match self.action {
            PackagesUpdateOnce => Some((Kind::PackageUpdates, Once)),
            ListenersOnce => Some((Kind::Listeners, Once)),
            ListenersWeekly => Some((Kind::Listeners, Weekly)),
            SecurityUpdatesOnce => Some((Kind::SecurityUpdates, Once)),
            SecurityUpdatesDaily => Some((Kind::SecurityUpdates, Daily)),
            RecipeOnce | RecipeDaily | RecipeWeekly => {
                let id = *node.details.inventory.recipes.get(self.recipe.as_ref()?)?;
                Some((
                    Kind::Recipe(id),
                    match self.action {
                        RecipeDaily => Daily,
                        RecipeWeekly => Weekly,
                        _ => Once,
                    },
                ))
            }
            _ => None,
        }
    }

    // Validate the request shape without consulting grants or contacting a node.
    // These fixed messages can be sent to a model even for untrusted arguments.
    pub(super) fn argument_error(&self) -> Option<&'static str> {
        if self.action == Download {
            if !self.single()
                || self.sha256.is_some()
                || !self
                    .remote_path
                    .as_ref()
                    .is_some_and(|s| !s.is_empty() && s.len() <= 2048)
                || !self
                    .path
                    .as_deref()
                    .is_some_and(|p| p.len() <= 1024 && crate::interactive::files::visible(p))
            {
                return Some(
                    "Download needs one exact node, absolute remote_path and a new project-relative destination path. Do not include file contents.",
                );
            }
        } else if self.remote_path.is_some() {
            return Some("remote_path is only valid for download.");
        } else if self.action == Upload {
            if !self.single()
                || !self
                    .path
                    .as_deref()
                    .is_some_and(|p| p.len() <= 1024 && crate::interactive::files::visible(p))
                || !self.sha256.as_deref().is_some_and(|h| {
                    h.len() == 64
                        && h.bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
            {
                return Some(
                    "Use upload with one exact node, the project-relative path and the 64 lowercase hex characters from project_file.",
                );
            }
        } else if self.path.is_some() || self.sha256.is_some() {
            return Some("path is for transfers only. sha256 is for upload only.");
        }
        let recipe = matches!(self.action, RecipeOnce | RecipeDaily | RecipeWeekly);
        if self.maintenance.is_some()
            && (self.action != Command || !self.single() || self.independent)
        {
            return Some(
                "Maintenance requires action command, one exact node and no independent flag. Keep the full maintenance plan.",
            );
        }
        if self.command.is_some() != (self.action == Command) {
            return Some(
                "Only action command takes a command field and it is required. Keep the intended action.",
            );
        }
        // Probes already return a receipt per node, including busy/offline
        // nodes. A redundant hint cannot change selection or skip a receipt.
        // Only a group console command can opt into partial dispatch.
        if self.independent && self.probe().is_none() && (self.action != Command || self.single()) {
            return Some(
                "Omit independent. Only a group command can skip busy or offline nodes. Keep the original action and targets.",
            );
        }
        if self.service.is_some() != matches!(self.action, ServiceStatus | ServicePaths) {
            return Some(
                "Supply an exact service id only for service_status or service_paths. Both require service.",
            );
        }
        if self.recipe.is_some() != recipe
            || self.recipe.as_ref().is_some_and(|s| !za_operator::label(s))
        {
            return Some(
                "Supply an advertised recipe name only for recipe_* actions. Do not substitute a command.",
            );
        }
        if self.tags.iter().any(|t| !za_operator::label(t)) {
            return Some("Use valid tag labels from inventory. Preserve the requested filter.");
        }
        if self.offset != 0 && ((!self.read() && self.probe().is_none()) || self.legacy()) {
            return Some(
                "Offset is unsupported for this selection. Use next_offset only when returned for the same query.",
            );
        }
        if (self.batch.is_some() && !matches!(self.action, Report | CancelBatch))
            || (self.action == CancelBatch && self.batch.is_none())
        {
            return Some(
                "Batch is required for cancel_batch, optional for report and invalid for other actions. Never reissue a pending change.",
            );
        }
        if self.node.trim() != self.node || self.node.split(',').any(|n| n.trim().is_empty()) {
            return Some(
                "Supply exact node names separated by commas without empty entries. Do not broaden the selection.",
            );
        }
        None
    }

    pub(super) fn selected<'a>(&self, nodes: &'a Members) -> Result<Vec<(&'a String, &'a Member)>> {
        if self.argument_error().is_some() {
            return Err(Error::Job);
        }
        let names: BTreeSet<_> = self.node.split(',').map(str::trim).collect();
        if self.node != "*" && names.iter().any(|s| !nodes.contains_key(*s)) {
            return Err(Error::Job);
        }
        let targets = nodes
            .iter()
            .filter(|(name, m)| {
                let os = m.details.inventory.platform;
                (self.node == "*" || names.contains(name.as_str()))
                    && self
                        .group
                        .as_ref()
                        .is_none_or(|g| m.details.management.group.as_ref() == Some(g))
                    && self.os.is_none_or(|want| {
                        want == os
                            || (want == Platform::Linux
                                && matches!(os, Platform::Debian | Platform::Ubuntu))
                    })
                    && self
                        .tags
                        .iter()
                        .all(|tag| m.details.tags.iter().any(|s| s.eq_ignore_ascii_case(tag)))
            })
            .collect::<Vec<_>>();
        if targets.is_empty() || (self.node != "*" && names.len() != targets.len()) {
            return Err(Error::Job);
        }
        if targets.iter().any(|(_, n)| {
            self.job(n)
                .is_some_and(|(k, _)| !n.details.management.allows(k))
        }) {
            return Err(Error::Job);
        }
        Ok(targets)
    }

    fn supported(&self, node: &Member) -> bool {
        self.read()
            || self.probe().is_some()
            || self.action == CancelBatch
            || self
                .job(node)
                .is_some_and(|(k, _)| node.details.inventory.allows(k))
    }

    pub(super) fn approval(&self, nodes: &Members) -> Option<String> {
        let selected = self.selected(nodes).ok()?;
        if self.action == Download {
            self.console(nodes)?;
            let node = selected.first()?.0;
            let source = self.remote_path.as_ref()?;
            let dest = self.path.as_ref()?;
            return Some(if crate::ui::dialog::russian() {
                format!(
                    "Скачать «{source}» с узла «{node}» в новый файл проекта «{dest}»? Содержимое не передаётся модели."
                )
            } else {
                format!(
                    "Download {source} from {node} to new project file {dest}? Contents are not sent to the model."
                )
            });
        }
        if self.action == Upload {
            let (node, member) = selected.first()?;
            let inv = &member.details.inventory;
            if member.details.management.protected
                || inv.console != Some(za_operator::ConsoleMode::Confirm)
                || inv.version.is_none_or(|v| v < [0, 0, 20])
            {
                return None;
            }
            let path = self.path.as_ref()?;
            let hash = self.sha256.as_ref()?;
            return Some(if crate::ui::dialog::russian() {
                format!(
                    "Передать файл проекта «{path}» на узел «{node}» во временный файл без запуска? SHA-256 {hash}"
                )
            } else {
                format!(
                    "Transfer project file {path} to a temporary file on {node} without executing it? SHA-256 {hash}"
                )
            });
        }
        if self.action != Command && !selected.iter().all(|(_, n)| self.supported(n)) {
            return None;
        }
        let ru = crate::ui::dialog::russian();
        if self.action == Command {
            let cmd = self.console(nodes)?;
            let shell = if cmd.platform == za_operator::Platform::Windows {
                "PowerShell"
            } else {
                "/bin/sh"
            };
            let names = selected
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            if let Some(plan) = &cmd.maintenance {
                let intro = if ru {
                    format!(
                        "Обслуживание на [{names}] через {shell}. После начала изменений узел продолжит без связи. При сбое или перезапуске возможны до трёх попыток возврата. Разрешить весь план?"
                    )
                } else {
                    format!(
                        "Maintenance on [{names}] via {shell}. The node continues offline. Failure or restart can trigger up to three recovery attempts. Approve all steps?"
                    )
                };
                return Some(format!(
                    "{intro}\n{}",
                    maintenance_text(plan, &cmd.text, ru)
                ));
            }
            let line = cmd.text;
            if self.independent {
                return Some(if ru {
                    format!(
                        "Выполнить один раз на доступных узлах [{names}] через {shell}? Пропустить занятые и недоступные узлы. Права учётной записи Оператора. Вывод получит модель.\n{line}"
                    )
                } else {
                    format!(
                        "Run once on available nodes in [{names}] via {shell}? Skip busy and offline nodes. Uses the Operator account. Output goes to the model.\n{line}"
                    )
                });
            }
            return Some(if ru {
                format!(
                    "Выполнить один раз на узлах [{names}] через {shell}? Права учётной записи Оператора. Вывод получит модель.\n{line}"
                )
            } else {
                format!(
                    "Run once on [{names}] via {shell}? Uses the Operator account. Output goes to the model.\n{line}"
                )
            });
        }
        let action: String = if !ru {
            match self.action {
                Command | Upload | Download=>unreachable!(),
                ServicePaths => format!("Locate directories for service '{}'",String::from(self.service?)),
                ServiceStatus => format!("Check service '{}'",String::from(self.service?)),
                PackagesCheck => "Read cached APT updates".into(),
                PackagesUpdateOnce => "Refresh APT and upgrade installed packages once. Services may restart. No removals, new packages or reboot".into(),
                Inventory => "Show the model the OS, tags and available recipe names".into(),
                Report => "Show the model schedules, local TCP listeners and job results".into(),
                ListenersOnce => "Check local TCP listeners once".into(),
                ListenersWeekly => "Check local TCP listeners weekly until cancelled".into(),
                SecurityUpdatesOnce => "Install security updates once. Services may restart. No host reboot".into(),
                SecurityUpdatesDaily => {
                    "Install security updates daily until cancelled, without rebooting".into()
                }
                RecipeOnce | RecipeDaily | RecipeWeekly => format!(
                    "Run local recipe '{}' {}",
                    self.recipe.as_ref()?,
                    match self.action {
                        RecipeDaily => "daily until cancelled",
                        RecipeWeekly => "weekly until cancelled",
                        _ => "once",
                    }
                ),
                CancelBatch => format!("Cancel future runs of batch #{}", self.batch?),
            }
        } else {
            match self.action {
                Command | Upload | Download=>unreachable!(),
                ServicePaths => format!("Найти каталоги службы «{}»",String::from(self.service?)),
                ServiceStatus => format!("Проверить службу «{}»",String::from(self.service?)),
                PackagesCheck => "Прочитать кэш APT".into(),
                PackagesUpdateOnce => "Обновить индексы APT и установленные пакеты один раз. Службы могут перезапуститься. Без удаления, установки новых пакетов и перезагрузки узла".into(),
                Inventory => "Показать модели ОС, метки и имена доступных сценариев".into(),
                Report => {
                    "Показать модели расписание, список TCP-портов и результаты проверок".into()
                }
                ListenersOnce => "Один раз проверить слушающие TCP-порты самого узла".into(),
                ListenersWeekly => {
                    "Проверять слушающие TCP-порты самого узла каждую неделю до отмены".into()
                }
                SecurityUpdatesOnce => {
                    "Установить обновления безопасности один раз. Службы могут перезапуститься. Без перезагрузки узла".into()
                }
                SecurityUpdatesDaily => {
                    "Каждые сутки до отмены устанавливать обновления безопасности без перезагрузки"
                        .into()
                }
                RecipeOnce | RecipeDaily | RecipeWeekly => format!(
                    "Запустить локальный сценарий «{}» {}",
                    self.recipe.as_ref()?,
                    match self.action {
                        RecipeDaily => "ежедневно до отмены",
                        RecipeWeekly => "еженедельно до отмены",
                        _ => "один раз",
                    }
                ),
                CancelBatch => format!("Отменить будущие запуски группы №{}", self.batch?),
            }
        };
        if self.single() {
            return Some(if ru {
                format!("Узел «{}». {action}?", self.node)
            } else {
                format!("Node '{}'. {action}?", self.node)
            });
        }
        let names = selected
            .iter()
            .take(12)
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let count = selected.len();
        let extra = if count > 12 {
            if ru {
                format!(" и ещё {}", count - 12)
            } else {
                format!(" and {} more", count - 12)
            }
        } else {
            String::new()
        };
        let os = self
            .os
            .and_then(|o| serde_json::to_value(o).ok())
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_else(|| "*".into());
        let tags = self.tags.join(", ");
        let group = self.group.as_ref().map_or_else(String::new, |name| {
            format!(" · {} [{name}]", if ru { "Группа" } else { "Group" })
        });
        Some(if ru {
            format!("{action}? Узлов {count}. ОС {os}, метки [{tags}]{group}. {names}{extra}")
        } else {
            format!("{action}? Nodes {count}. OS {os}, tags [{tags}]{group}. {names}{extra}")
        })
    }
    // Do not expose local content fingerprints in tool results. The owner
    // sees the current friendly name, or a marker for a retired revision.
    pub(super) fn report(&self, hub: &Controller, nodes: &Members) -> Result<Value> {
        fn display(v: &mut Value, info: &za_operator::Inventory) {
            match v {
                Value::Array(values) => {
                    for x in values {
                        display(x, info);
                    }
                }
                Value::Object(object) => {
                    if let Some(id) = object.get_mut("recipe")
                        && id.is_string()
                    {
                        let label = info
                            .recipes
                            .iter()
                            .find(|(_, digest)| {
                                id.as_str() == Some(String::from(**digest).as_str())
                            })
                            .map(|(name, _)| name.as_str())
                            .unwrap_or("retired");
                        *id = label.into();
                    } else {
                        for child in object.values_mut() {
                            display(child, info);
                        }
                    }
                }
                _ => (),
            }
        }
        let mut v = self.rows(hub, nodes)?;
        if self.legacy() {
            display(
                &mut v,
                &nodes.get(&self.node).ok_or(Error::Job)?.details.inventory,
            );
        } else if let Some(rows) = v["nodes"].as_array_mut() {
            for row in rows {
                let name = row["name"].as_str().ok_or(Error::Job)?;
                let info = &nodes.get(name).ok_or(Error::Job)?.details.inventory;
                display(row, info)
            }
        }
        Ok(v)
    }
    fn rows(&self, hub: &Controller, nodes: &Members) -> Result<Value> {
        let selected = self.selected(nodes)?;
        let selection = selected.len();
        let at = now()?;
        if self.legacy() {
            let mut row = serde_json::to_value(hub.overview(&self.node).ok_or(Error::Job)?)
                .map_err(|_| Error::Job)?;
            super::probe::describe_contact(&mut row, at, nodes[&self.node].seen);
            return Ok(row);
        }
        let mut rows = Vec::new();
        let mut counts = BTreeMap::<&str, usize>::new();
        let mut total = 0usize;
        let mut size = 0usize;
        let mut full = false;
        for (name, node) in selected {
            let info = &node.details.inventory;
            let state = hub.overview(name).ok_or(Error::Job)?;
            let matches = |id: Option<u64>| self.batch.is_none() || self.batch == id;
            let scheduled = state
                .schedules
                .iter()
                .filter(|s| matches(s.batch))
                .min_by_key(|s| s.due);
            let active = state.active.filter(|j| matches(j.batch));
            let last = state.history.iter().rev().find(|r| matches(r.job.batch));
            if self.batch.is_some() && active.is_none() && last.is_none() && scheduled.is_none() {
                continue;
            }
            let status = task_status(active, scheduled, last, at);
            *counts.entry(status).or_default() += 1;
            total += 1;
            if total <= self.offset || full {
                continue;
            }
            let mut item = json!({"name":name,"os":info.platform,"tags":node.details.tags,"seen":node.seen,"state":status});
            super::probe::describe_contact(&mut item, at, node.seen);
            if let Some(group) = &node.details.management.group {
                item["group"] = json!(group);
            }
            if self.action == Inventory {
                let protected = node.details.management.protected;
                item["recipes"] = if protected {
                    json!([])
                } else {
                    json!(info.recipes.keys().collect::<Vec<_>>())
                };
                item["security_updates"] = (info.security_updates && !protected).into();
                item["listeners"] = info.listeners.into();
                item["services"] = info.services.into();
                item["console"] = json!(info.console);
                item["maintenance"] = json!(info.maintenance);
                item["restart_continuation"] = json!(info.supports_resume());
                item["maintenance_required"] = json!(node.details.management.protected);
                if !info.maintenance && info.console == Some(za_operator::ConsoleMode::Confirm) {
                    item["recovery"] = json!("operator_update_needed");
                }
                item["service_paths"] = info.service_paths.into();
                item["packages_check"] = info.packages.into();
                item["packages_update_once"] =
                    (!protected && info.allows(Kind::PackageUpdates)).into();
            } else {
                item["active"] = json!(active);
                item["scheduled"] = json!(scheduled);
                item["last"] = json!(last);
            }
            size += item.to_string().len() + 1;
            if size > 12000 && !rows.is_empty() {
                full = true;
                continue;
            }
            rows.push(item);
        }
        let offset = self.offset.saturating_add(rows.len());
        let mut page = json!({"total":total,"counts":counts,"nodes":rows,"next_offset":(offset<total).then_some(offset)});
        if self.batch.is_some() && total < selection {
            page["unmatched"] = json!(selection - total);
            page["coverage"] = json!(
                "Counts include only matching receipts. Unmatched nodes may be outside the batch or missing history. Check against the original targets. Do not retry changes."
            );
        }
        if total > 0 && self.offset >= total {
            return Err(Error::Job);
        }
        Ok(page)
    }

    fn change(&self, hub: &mut Controller, nodes: &Members) -> Result<(Value, Vec<String>)> {
        let at = now()?;
        let mut changed = Vec::new();
        let hash = blake3::hash(za_protocol::RunId::new().to_string().as_bytes());
        let batch =
            u64::from_str_radix(&hash.to_hex().as_str()[..13], 16).map_err(|_| Error::Job)?;
        for (name, node) in self.selected(nodes)? {
            if !self.supported(node) {
                return Err(Error::Job);
            }
            if self.action == CancelBatch {
                if hub.cancel_batch(name, self.batch.ok_or(Error::Job)?, &node.grant)? {
                    changed.push(name.clone())
                }
                continue;
            }
            let (kind, frequency) = self.job(node).ok_or(Error::Job)?;
            if self.legacy() {
                hub.schedule(name, kind, frequency, at)?;
                return Ok((
                    json!({"state":"queued","node":name,"kind":kind,"frequency":frequency}),
                    vec![name.clone()],
                ));
            }
            hub.batch(name, kind, frequency, at, batch, &node.grant)?;
            changed.push(name.clone());
        }
        let result = if self.action == CancelBatch {
            json!({"batch":self.batch,"cancelled_schedules":changed.len()})
        } else {
            json!({"state":"queued","batch":batch,"count":changed.len()})
        };
        Ok((result, changed))
    }

    pub(super) fn perform(
        &self,
        db: &Registry,
        project: &str,
        trust: &str,
        expected: &str,
        limit: Option<&Members>,
        effect: Option<&str>,
    ) -> Result<Value> {
        let checked = |hub: &Controller| checked_members(hub, project, trust, expected, limit);
        if self.read() {
            let hub = db.project(project)?;
            return self.report(&hub, &checked(&hub)?);
        }
        db.dispatch(Some(project), &self.node, effect, |hub| {
            let nodes = checked(hub)?;
            self.change(hub, &nodes)
        })
    }
}

/// Administrative dialog. Freeze both selector and roster, including per-host
/// local recipe revisions. No UI-provided pin, command text or grant is trusted.
pub(crate) fn panel(
    home: &std::path::Path,
    project: &str,
    trust: &str,
    args: &Args,
    expected: Option<&str>,
) -> Result<Value> {
    if matches!(args.action, Command | Upload | Download)
        || (args.probe().is_some() && args.action != ListenersOnce)
    {
        return Err(Error::Job);
    }
    let db = Registry::open(home, false)?;
    let hub = db.project(project)?;
    let nodes = members(&hub, project, trust);
    let args = &Args {
        grouped: true,
        ..args.clone()
    };
    let version = digest(project, trust, &nodes)?;
    let proof = blake3::hash(&serde_json::to_vec(&(&version, args)).map_err(|_| Error::Job)?)
        .to_hex()
        .to_string();
    if let Some(token) = expected {
        if proof != token {
            return Err(Error::Changed);
        }
        return args.perform(&db, project, trust, &version, None, None);
    }
    if args.observation() {
        return args.perform(&db, project, trust, &version, None, None);
    }
    let at = now()?;
    let mut blocked = 0;
    let selected=args.selected(&nodes)?.into_iter().filter(|(name,m)|{
        args.action!=CancelBatch || args.batch.is_some_and(|id|hub.owns_batch(name,id,&m.grant))
    }).map(|(name,m)|{
        let enabled=args.supported(m);
        if !enabled{blocked+=1}
        json!({"name":name,"platform":m.details.inventory.platform,"enabled":enabled,"online":super::probe::recent(at,m.seen)})
    }).collect::<Vec<_>>();
    if selected.is_empty() {
        return Err(Error::Job);
    }
    Ok(json!({"proof":proof,"nodes":selected,"blocked":blocked}))
}
