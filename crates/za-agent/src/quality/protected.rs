//! Freeze the test inputs once per goal. Recheck on resume and before success.
//! This is an integrity check, not an OS sandbox for the user's acceptance command.
use super::{Goal, digest};
use crate::turn::{CallVerdict, PlannedCall};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use za_core::{
    Access,
    paths::{self, Roots},
};

const BAD: &str = "После --protect, --audit или --audit-edits нужен JSON-массив из 1–32 относительных путей файлов проекта. Укажите его перед --plan и командой.";
const TOO_LARGE: &str = "Для --audit и --audit-edits нужны непустые текстовые файлы UTF-8 без нулевых байтов общим размером до 12 КиБ.";
const MISSING: &str =
    "Цель не подтверждена. Нужны обычные доступные файлы внутри проекта общим размером до 16 МиБ.";
const CHANGED: &str = "Цель не подтверждена. Состав или содержимое защищённых файлов изменились.";
const UNCHANGED: &str =
    "Цель не подтверждена. Для --audit-edits нужна подтверждённая правка с изменением содержимого.";
const SCOPE: &str = "Цель не подтверждена. Для --audit-edits разрешена одна правка за ход в указанном списке файлов.";
const REFUSED: &str = "Цель не подтверждена. Запрещены правки защищённых файлов, дополнительные команды и внешние инструменты.";
type Check<T> = Result<T, &'static str>;
type Snapshot = (String, Vec<(String, String)>);

// Keep only hashes in the resumable state. A successful edit receipt may
// advance one content hash, never the canonical path or the initial stamp.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Edits {
    initial: String,
    bindings: Vec<([u8; 32], [u8; 32])>,
}

impl Edits {
    fn hash(&self) -> String {
        let mut h = blake3::Hasher::new();
        for (path, content) in &self.bindings {
            h.update(path);
            h.update(content);
        }
        h.finalize().to_hex().to_string()
    }

    fn apply(&mut self, path: &Path, hash: &str) -> Option<String> {
        let key = blake3::hash(path.to_str()?.as_bytes());
        let (_, expected) = self
            .bindings
            .iter_mut()
            .find(|(p, _)| p == key.as_bytes())?;
        *expected = *blake3::Hash::from_hex(hash).ok()?.as_bytes();
        Some(self.hash())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Files {
    names: Vec<String>,
    stamp: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) audit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) edits: Option<Edits>,
}

pub(super) fn parse(text: &str) -> Check<(Option<Files>, &str)> {
    let (audit, edits, raw) = if let Some(raw) = text.strip_prefix("--protect ") {
        (false, None, raw)
    } else if let Some(raw) = text.strip_prefix("--audit ") {
        (true, None, raw)
    } else if let Some(raw) = text.strip_prefix("--audit-edits ") {
        (true, Some(Edits::default()), raw)
    } else {
        return Ok((None, text));
    };
    let mut stream = serde_json::Deserializer::from_str(raw).into_iter::<Vec<String>>();
    let names = stream.next().and_then(Result::ok).ok_or(BAD)?;
    let rest = &raw[stream.byte_offset()..];
    if !(1..=32).contains(&names.len())
        || !rest.starts_with(' ')
        || names.iter().any(|name| {
            name.trim().is_empty()
                || name.len() > 1024
                || name.chars().any(char::is_control)
                || name.contains(['\\', ':'])
                || name.starts_with('~')
                || Path::new(name)
                    .components()
                    .any(|p| !matches!(p, Component::Normal(_)))
        })
    {
        return Err(BAD);
    }
    Ok((
        Some(Files {
            names,
            stamp: None,
            audit,
            edits,
        }),
        rest.trim_start(),
    ))
}

impl Files {
    pub(super) fn note_edit(&mut self, path: &Path, hash: &str) {
        if let Some(edits) = &mut self.edits
            && self.stamp.is_some()
        {
            self.stamp = edits.apply(path, hash);
        }
    }

    pub(super) fn instruction(&self) -> String {
        if self.edits.is_some() {
            return format!(
                "Edit only these files, one edit or multi_edit per turn: {}. Read before editing. No other commands, delegation or external tools. An independent reviewer will check the final contents.",
                serde_json::json!(self.names)
            );
        }
        format!(
            "\nRead-only test files: {}. No other shell commands, delegation or external tools.",
            serde_json::json!(self.names)
        )
    }

    pub(super) fn record(&self) -> serde_json::Value {
        let mut record = serde_json::json!({"count":self.names.len(),"blake3":self.stamp});
        if self.audit {
            record["audit"] = true.into();
        }
        if let Some(edits) = &self.edits {
            record["initial_blake3"] = edits.initial.clone().into();
        }
        record
    }

    fn measure(&self, roots: &Roots, edits: &[String]) -> Check<(Edits, Vec<(String, String)>)> {
        let mut texts = Vec::new();
        let mut left = if self.audit {
            12 * 1024
        } else {
            16 * 1024 * 1024
        };
        let mut observed = Edits::default();
        let mut seen = std::collections::BTreeSet::<PathBuf>::new();
        for name in &self.names {
            let lex = paths::classify(&roots.project, name).map_err(|_| MISSING)?;
            let target = paths::resolve(roots, &lex, Access::Read).map_err(|_| MISSING)?;
            if !target.inside
                || target.protected
                || !seen.insert(target.path.clone())
                || !paths::stat_checked(&target).map_err(|_| MISSING)?.is_file()
            {
                return Err(MISSING);
            }
            let mut file = paths::open_checked(&target, false)
                .map_err(|_| MISSING)?
                .take(left + 1);
            let mut content = blake3::Hasher::new();
            let size = if self.audit {
                let mut text = String::new();
                let size = file.read_to_string(&mut text).map_err(|_| TOO_LARGE)? as u64;
                if size > left || text.trim().is_empty() || text.contains('\0') {
                    return Err(TOO_LARGE);
                }
                content.update(text.as_bytes());
                texts.push((name.clone(), text));
                size
            } else {
                std::io::copy(&mut file, &mut content).map_err(|_| MISSING)?
            };
            left = left.checked_sub(size).ok_or(MISSING)?;
            let path = target.path.to_str().ok_or(MISSING)?;
            observed.bindings.push((
                *blake3::hash(path.as_bytes()).as_bytes(),
                *content.finalize().as_bytes(),
            ));
        }
        for edit in edits {
            let lex = paths::classify(&roots.project, edit).map_err(|_| REFUSED)?;
            let target = paths::resolve(roots, &lex, Access::Write).map_err(|_| REFUSED)?;
            if self.edits.is_some() {
                if !target.inside || target.protected || !seen.contains(&target.path) {
                    return Err(SCOPE);
                }
            } else if seen.contains(&target.path) || !target.inside {
                return Err(REFUSED);
            }
        }
        observed.initial = observed.hash();
        Ok((observed, texts))
    }

    async fn snapshot(
        &self,
        roots: &Roots,
        edits: Vec<String>,
    ) -> Check<(Edits, Vec<(String, String)>)> {
        let files = self.clone();
        let roots = roots.clone();
        tokio::task::spawn_blocking(move || files.measure(&roots, &edits))
            .await
            .map_err(|_| MISSING)?
    }
}

impl Goal {
    pub(crate) async fn audit_snapshot(&self, roots: &Roots) -> Check<Option<Snapshot>> {
        let Some(files) = self.protected.as_ref().filter(|f| f.audit) else {
            return Ok(None);
        };
        let (observed, texts) = files.snapshot(roots, Vec::new()).await?;
        let hash = observed.initial;
        if Some(&hash) != files.stamp.as_ref() {
            return Err(CHANGED);
        }
        if files.edits.as_ref().is_some_and(|e| e.initial == hash) {
            return Err(UNCHANGED);
        }
        Ok(Some((hash, texts)))
    }

    pub(crate) fn has_protection(&self) -> bool {
        self.protected.is_some() || self.artifacts.is_some()
    }

    /// Only for a newly submitted goal. Never re-baseline on resume.
    pub async fn freeze_files(&mut self, roots: &Roots, trusted: bool) -> Check<()> {
        if let Some(outputs) = &self.artifacts {
            super::artifacts::Before::capture(roots, outputs.names.clone(), trusted).await?;
        }
        if let Some(files) = &mut self.protected {
            if !trusted {
                return Err("Для защиты и проверки файлов требуется доверенный проект.");
            }
            if files.stamp.is_some() {
                return Err(CHANGED);
            }
            let observed = files.snapshot(roots, Vec::new()).await?.0;
            files.stamp = Some(observed.initial.clone());
            if files.edits.is_some() {
                files.edits = Some(observed);
            }
        }
        Ok(())
    }

    pub(crate) async fn guard_trusted(
        &self,
        roots: &Roots,
        trusted: bool,
        calls: &[PlannedCall],
    ) -> Check<()> {
        if !trusted {
            return Err("Для защиты и проверки файлов требуется доверенный проект.");
        }
        self.guard(roots, calls).await?;
        if self.checked
            && let Some(outputs) = &self.artifacts
        {
            outputs.verify(roots).await?;
        }
        Ok(())
    }

    async fn guard(&self, roots: &Roots, calls: &[PlannedCall]) -> Check<()> {
        let Some(files) = &self.protected else {
            return Ok(());
        };
        let mut edits = Vec::new();
        for item in calls.iter().filter(|c| c.verdict == CallVerdict::Run) {
            let args = &item.call.arguments;
            match item.call.name.as_str() {
                "read" | "glob" | "search" | "ask_user" | "report_progress" | "plan_update"
                | "finish" => (),
                "edit" | "multi_edit" if !files.audit || files.edits.is_some() => {
                    if files.edits.is_some() && calls.len() != 1 {
                        return Err(SCOPE);
                    }
                    edits.push(args["path"].as_str().ok_or(REFUSED)?.to_owned())
                }
                "bash"
                    if args["cmd"]
                        .as_str()
                        .is_some_and(|s| digest(s) == self.expected)
                        && (args.get("cwd").is_none() || args["cwd"] == ".") => {}
                _ => return Err(REFUSED),
            }
        }
        if files.stamp.as_ref() != Some(&files.snapshot(roots, edits).await?.0.initial) {
            return Err(CHANGED);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Roots {
        let dir = crate::test_unique_dir::unique_dir_in(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/za-agent-unit"),
            "goal-protect",
        );
        std::fs::create_dir_all(dir.join("work")).unwrap();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::write(dir.join("work/test.rs"), b"original").unwrap();
        Roots::canonical(&dir.join("work"), &dir.join("home")).unwrap()
    }

    #[test]
    fn artifact_paths_are_an_explicit_bounded_list() {
        for bad in [
            "[]",
            r#"["../report"]"#,
            r#"["logs/.env"]"#,
            r#"["logs//a"]"#,
            r#"["out.txt","OUT.txt"]"#,
            r#"["id_rsa"]"#,
            r#"["a.pem"]"#,
            r#"["/file"]"#,
            r#"["nul:out"]"#,
            r#"["a\\b"]"#,
            r#"["a."]"#,
        ] {
            assert!(
                Goal::parse(&format!("/goal --artifacts {bad} check :: fix")).is_err(),
                "{bad}"
            );
        }
        assert!(Goal::parse(r#"/goal --plan ["A"] --artifacts ["t"] check :: fix"#).is_err());
        assert!(Goal::parse(r#"/goal --artifacts ["a"] --artifacts ["b"] check :: fix"#).is_err());
    }

    #[tokio::test]
    async fn artifact_goal_refuses_old_receipts_and_untrusted_projects() {
        use super::super::{Proof, Verdict};
        let roots = setup();
        let mut goal = Goal::parse(r#"/goal --artifacts ["report.txt"] --plan ["A"] check :: fix"#)
            .unwrap()
            .unwrap();
        assert!(goal.freeze_files(&roots, false).await.is_err());
        goal.freeze_files(&roots, true).await.unwrap();
        std::fs::write(roots.project.join("report.txt"), b"old report").unwrap();
        goal.observe(vec![
            Proof::Plan(vec!["A".to_owned()], 1),
            Proof::Command(Some(digest("check")), None),
        ]);
        assert!(!matches!(goal.finish(), Verdict::Accepted));
    }

    #[tokio::test]
    async fn artifact_receipt_covers_every_output_and_is_rechecked_after_resume() {
        use super::super::{Proof, Verdict, artifacts::Before};
        let roots = setup();
        let mut goal = Goal::parse(
            r#"/goal --artifacts ["report.json","screen.png"] --protect ["test.rs"] check :: fix"#,
        )
        .unwrap()
        .unwrap();
        goal.freeze_files(&roots, true).await.unwrap();
        let (_, names) = goal.artifact_check().unwrap();
        let report = roots.project.join(&names[0]);
        let screen = roots.project.join(&names[1]);
        std::fs::write(&report, b"stale").unwrap();
        let prior = Before::capture(&roots, names.clone(), true).await.unwrap();
        std::fs::write(&screen, b"png").unwrap();
        assert!(prior.finish(&roots).await.is_err(), "one stale output");
        let prior = Before::capture(&roots, names.clone(), true).await.unwrap();
        std::fs::write(&report, b"report").unwrap();
        std::fs::write(&screen, []).unwrap();
        assert!(prior.finish(&roots).await.is_err(), "empty output");
        std::fs::remove_file(&screen).unwrap();
        let prior = Before::capture(&roots, names, true).await.unwrap();
        std::fs::write(&report, b"new report").unwrap();
        std::fs::write(&screen, [0x89, 0x50, 0x4e, 0x47, 0]).unwrap();
        let evidence = prior.finish(&roots).await.unwrap();
        let mut reversed = evidence.clone();
        reversed.reverse();
        goal.observe(vec![
            Proof::Plan(vec!["A".into()], 1),
            Proof::Command(Some(digest("check")), Some(reversed)),
        ]);
        assert!(matches!(goal.finish(), Verdict::Blocked(_)));
        goal.observe(vec![Proof::Command(Some(digest("check")), Some(evidence))]);
        let record = goal.record();
        let files = &record["artifacts"]["observed"];
        assert_eq!(files[0]["previous_blake3"], digest("report"));
        assert_eq!(files[0]["blake3"], digest("new report"));
        assert_eq!(files[1]["bytes"], 5);
        assert!(files[1]["previous_blake3"].is_null());
        assert!(!record.to_string().contains("report.json"));
        let mut resume: Goal = serde_json::from_value(serde_json::to_value(goal).unwrap()).unwrap();
        resume.guard_trusted(&roots, true, &[]).await.unwrap();
        assert!(matches!(resume.finish(), Verdict::Accepted));
        assert!(resume.guard_trusted(&roots, false, &[]).await.is_err());
        std::fs::write(&screen, [1, 2, 3, 4, 5]).unwrap();
        assert!(resume.guard_trusted(&roots, true, &[]).await.is_err());
        resume.observe(vec![Proof::Changed]);
        assert!(resume.record()["artifacts"]["observed"].is_null());
        assert!(!matches!(resume.finish(), Verdict::Accepted));
    }

    #[tokio::test]
    async fn artifact_checks_refuse_aliases_and_oversize_files() {
        use super::super::artifacts::Before;
        let roots = setup();
        let file = roots.project.join("out");
        let names = vec!["out".to_string()];
        let prior = Before::capture(&roots, names.clone(), true).await.unwrap();
        std::fs::hard_link(roots.project.join("test.rs"), &file).unwrap();
        assert!(prior.finish(&roots).await.is_err());
        assert!(Before::capture(&roots, names.clone(), true).await.is_err());
        std::fs::remove_file(&file).unwrap();
        std::fs::File::create(&file)
            .unwrap()
            .set_len(64 * 1024 * 1024 + 1)
            .unwrap();
        assert!(Before::capture(&roots, names.clone(), true).await.is_err());
        std::fs::remove_file(&file).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(roots.project.join("test.rs"), &file).unwrap();
            assert!(Before::capture(&roots, names, true).await.is_err());
        }
    }

    #[test]
    fn validate_options_and_order() {
        for bad in [
            "[]",
            r#"["../hidden"]"#,
            r#"["/file"]"#,
            r#"["a:b"]"#,
            r#"["."]"#,
            r#"[""]"#,
        ] {
            assert!(Goal::parse(&format!("/goal --protect {bad} check :: fix")).is_err());
        }
        assert!(Goal::parse(r#"/goal --plan ["A"] --protect ["t"] check :: fix"#).is_err());
        assert!(Goal::parse(r#"/goal --audit ["t"] --protect ["a"] check :: fix"#).is_err());
        assert!(Goal::parse(r#"/goal --plan ["A"] --audit ["t"] check :: fix"#).is_err());
        assert!(
            Goal::parse(r#"/goal --protect ["test.rs"] --plan ["A"] check :: fix"#)
                .unwrap()
                .unwrap()
                .approved
        );
    }

    #[tokio::test]
    async fn audit_requires_exact_bounded_text_after_resume() {
        let roots = setup();
        let req = r#"/goal --audit ["test.rs"] check :: verify"#;
        let mut goal = Goal::parse(req).unwrap().unwrap();
        goal.freeze_files(&roots, true).await.unwrap();
        let resumed: Goal = serde_json::from_slice(&serde_json::to_vec(&goal).unwrap()).unwrap();
        let (hash, texts) = resumed.audit_snapshot(&roots).await.unwrap().unwrap();
        assert_eq!(resumed.record()["protected"]["blake3"], hash);
        assert_eq!(texts, [("test.rs".to_owned(), "original".to_owned())]);
        let path = roots.project.join("test.rs");
        std::fs::write(&path, "changed").unwrap();
        assert_eq!(resumed.audit_snapshot(&roots).await, Err(CHANGED));
        for bytes in [
            vec![],
            vec![b' '],
            vec![0],
            vec![255],
            vec![b'a'; 12 * 1024 + 1],
        ] {
            std::fs::write(&path, bytes).unwrap();
            let mut goal = Goal::parse(req).unwrap().unwrap();
            assert_eq!(goal.freeze_files(&roots, true).await, Err(TOO_LARGE));
        }
    }

    #[tokio::test]
    async fn snapshot_survives_resume_and_refuses_drift_or_disappearance() {
        let roots = setup();
        let mut goal = Goal::parse(r#"/goal --protect ["test.rs"] check :: fix"#)
            .unwrap()
            .unwrap();
        assert!(goal.freeze_files(&roots, false).await.is_err());
        assert!(goal.guard(&roots, &[]).await.is_err());
        goal.freeze_files(&roots, true).await.unwrap();
        let mut resumed: Goal =
            serde_json::from_slice(&serde_json::to_vec(&goal).unwrap()).unwrap();
        resumed.guard(&roots, &[]).await.unwrap();
        assert!(resumed.freeze_files(&roots, true).await.is_err());
        let path = roots.project.join("test.rs");
        std::fs::write(&path, "tampered").unwrap();
        assert_eq!(resumed.guard(&roots, &[]).await, Err(CHANGED));
        std::fs::remove_file(path).unwrap();
        assert_eq!(resumed.guard(&roots, &[]).await, Err(MISSING));
    }

    #[test]
    fn aliases_are_resolved_before_edit() {
        let roots = setup();
        let (files, _) = parse(r#"--protect ["test.rs"] check :: fix"#).unwrap();
        let files = files.unwrap();
        assert!(files.measure(&roots, &["new.rs".into()]).is_ok());
        for name in ["test.rs", "./test.rs", "sub/../test.rs", "../test.rs"] {
            assert_eq!(files.measure(&roots, &[name.into()]), Err(REFUSED));
        }
        let absolute = roots.project.join("test.rs").to_string_lossy().to_string();
        assert_eq!(files.measure(&roots, &[absolute]), Err(REFUSED));
    }

    #[tokio::test]
    async fn audit_edits_require_bound_receipts_and_a_new_check() {
        use crate::quality::{Proof, audit_criterion, proof};
        let roots = setup();
        let req = r#"/goal --audit-edits ["test.rs"] check :: change text"#;
        assert_eq!(audit_criterion(&Goal::prompt(req)), Some("change text"));
        let mut goal = Goal::parse(req).unwrap().unwrap();
        goal.freeze_files(&roots, true).await.unwrap();
        assert_eq!(goal.audit_snapshot(&roots).await, Err(UNCHANGED));
        let start = goal.record()["protected"]["blake3"].clone();
        let planned = PlannedCall {
            call: za_llm::ToolCall {
                id: "c".into(),
                name: "edit".into(),
                arguments: serde_json::json!({"path":"test.rs"}),
                raw_arguments: None,
            },
            source: za_llm::normalize::CallSource::Native,
            verdict: CallVerdict::Run,
        };
        goal.guard(&roots, std::slice::from_ref(&planned))
            .await
            .unwrap();
        assert_eq!(
            goal.guard(&roots, &[planned.clone(), planned.clone()])
                .await,
            Err(SCOPE)
        );
        goal.observe(vec![
            Proof::Plan(vec!["A".into()], 1),
            Proof::Command(Some(digest("check")), None),
        ]);
        assert!(goal.checked);
        let path = roots.project.join("test.rs");
        std::fs::write(&path, "edited").unwrap();
        assert_eq!(goal.audit_snapshot(&roots).await, Err(CHANGED));
        let mut result = za_core::ToolOutput::ok("changed");
        result.post = Box::new([za_core::Postcondition::FileHash {
            path: path.clone(),
            blake3: digest("edited"),
        }]);
        goal.observe(vec![proof(&planned.call, &result).unwrap()]);
        assert!(!goal.checked);
        let mut resumed: Goal =
            serde_json::from_slice(&serde_json::to_vec(&goal).unwrap()).unwrap();
        let (hash, texts) = resumed.audit_snapshot(&roots).await.unwrap().unwrap();
        assert_eq!(resumed.record()["protected"]["initial_blake3"], start);
        assert_ne!(start, hash);
        assert_eq!(texts[0].1, "edited");
        std::fs::write(&path, "unrelated").unwrap();
        assert_eq!(resumed.guard(&roots, &[]).await, Err(CHANGED));
        std::fs::write(&path, "edited").unwrap();
        resumed.observe(vec![Proof::Edit(
            roots.project.join("other.rs"),
            digest("edited"),
        )]);
        assert_eq!(resumed.guard(&roots, &[]).await, Err(CHANGED));
    }
}
