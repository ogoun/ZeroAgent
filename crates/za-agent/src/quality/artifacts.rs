//! Evidence for outputs explicitly requested by the user. Take both samples
//! inside the tool slot. Replay reads the receipt and never invents a baseline.
use super::{Goal, digest};
use serde::{Deserialize, Serialize};
use std::io::{ErrorKind, Read};
use za_core::{
    Access,
    paths::{self, Roots},
};

type Check<T> = Result<T, &'static str>;
const LIMIT: u64 = 64 * 1024 * 1024;
const INVALID: &str = "Сразу после /goal укажите --artifacts и JSON-массив из 1–16 разных относительных путей к выходным файлам проекта.";
const UNSAFE: &str =
    "Для --artifacts нужны обычные файлы в проекте без ссылок общим размером до 64 МиБ.";
pub(super) const MISSING: &str = "Цель не подтверждена. Команда должна создать или изменить каждый указанный файл. Пустые файлы и прежнее содержимое не засчитываются.";
const DRIFT: &str = "Цель не подтверждена. После проверки изменился или исчез выходной файл. Подробности в /evidence.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Artifact {
    name_blake3: String,
    bytes: u64,
    blake3: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_blake3: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Spec {
    pub(super) names: Vec<String>,
    observed: Option<Vec<Artifact>>,
}

fn valid(names: &[String]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    (1..=16).contains(&names.len())
        && names.iter().all(|name| {
            name.len() <= 1024
                && !name.starts_with('~')
                && !name.contains(['\\', ':'])
                && !name.chars().any(char::is_control)
                && name.split('/').all(|part| {
                    !part.is_empty()
                        && !part.starts_with('.')
                        && !part.ends_with('.')
                        && part.trim() == part
                })
                && !paths::secret_name(name)
                && seen.insert(name.to_lowercase())
        })
}

pub(super) fn parse(text: &str) -> Check<(Option<Spec>, &str)> {
    let Some(raw) = text.strip_prefix("--artifacts ") else {
        return Ok((None, text));
    };
    let mut stream = serde_json::Deserializer::from_str(raw).into_iter::<Vec<String>>();
    let names = stream.next().and_then(Result::ok).ok_or(INVALID)?;
    let rest = &raw[stream.byte_offset()..];
    if !rest.starts_with(' ') || !valid(&names) {
        return Err(INVALID);
    }
    Ok((
        Some(Spec {
            names,
            observed: None,
        }),
        rest.trim_start(),
    ))
}

type Sample = Vec<Option<(u64, String)>>;

fn measure(roots: &Roots, names: &[String]) -> Check<Sample> {
    if !valid(names) {
        return Err(INVALID);
    }
    let mut left = LIMIT;
    names
        .iter()
        .map(|name| {
            let lex = paths::classify(&roots.project, name).map_err(|_| UNSAFE)?;
            let target = paths::resolve(roots, &lex, Access::Write).map_err(|_| UNSAFE)?;
            if !target.inside || target.protected || target.path != lex.as_path() {
                return Err(UNSAFE);
            }
            match paths::stat_checked(&target) {
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                Ok(meta) if meta.is_file() && meta.len() <= left => (),
                _ => return Err(UNSAFE),
            }
            let file = paths::open_checked(&target, false).map_err(|_| UNSAFE)?;
            if !paths::single_link(&file).map_err(|_| UNSAFE)? {
                return Err(UNSAFE);
            }
            let mut h = blake3::Hasher::new();
            let size = std::io::copy(&mut file.take(left + 1), &mut h).map_err(|_| UNSAFE)?;
            left = left.checked_sub(size).ok_or(UNSAFE)?;
            Ok(Some((size, h.finalize().to_hex().to_string())))
        })
        .collect()
}

async fn sample(roots: &Roots, names: &[String]) -> Check<Sample> {
    let roots = roots.clone();
    let names = names.to_vec();
    tokio::task::spawn_blocking(move || measure(&roots, &names))
        .await
        .map_err(|_| UNSAFE)?
}

pub(crate) struct Before {
    names: Vec<String>,
    initial: Sample,
}

impl Before {
    pub(crate) async fn capture(roots: &Roots, names: Vec<String>, trusted: bool) -> Check<Self> {
        if !trusted {
            return Err("Для проверки выходных файлов требуется доверенный проект.");
        }
        let initial = sample(roots, &names).await?;
        Ok(Self { names, initial })
    }

    pub(crate) async fn finish(self, roots: &Roots) -> Check<Vec<Artifact>> {
        let after = sample(roots, &self.names).await?;
        self.names
            .iter()
            .zip(self.initial)
            .zip(after)
            .map(|((name, prior), current)| {
                let (bytes, blake3) = current.ok_or(MISSING)?;
                let previous_blake3 = prior.map(|(_, hash)| hash);
                if bytes == 0 || previous_blake3.as_ref() == Some(&blake3) {
                    return Err(MISSING);
                }
                Ok(Artifact {
                    name_blake3: digest(name),
                    bytes,
                    blake3,
                    previous_blake3,
                })
            })
            .collect()
    }
}

impl Spec {
    pub(super) fn record(&self) -> serde_json::Value {
        serde_json::json!({"required":self.names.len(),"observed":self.observed})
    }

    pub(super) fn observe(&mut self, evidence: Option<Vec<Artifact>>) {
        self.observed = evidence;
    }

    pub(super) fn confirmed(&self) -> bool {
        self.observed.as_ref().is_some_and(|files| {
            files.len() == self.names.len()
                && !files.is_empty()
                && files.iter().zip(&self.names).all(|(item, name)| {
                    item.name_blake3 == digest(name)
                        && item.bytes > 0
                        && item.previous_blake3.as_ref() != Some(&item.blake3)
                })
        })
    }

    pub(super) async fn verify(&self, roots: &Roots) -> Check<()> {
        let files = self
            .observed
            .as_ref()
            .filter(|_| self.confirmed())
            .ok_or(MISSING)?;
        let now = sample(roots, &self.names).await.map_err(|_| DRIFT)?;
        if !files.iter().zip(now).all(|(item, current)| {
            current.is_some_and(|(len, hash)| len == item.bytes && hash == item.blake3)
        }) {
            return Err(DRIFT);
        }
        Ok(())
    }
}

impl Goal {
    /// Resolve only the declared outputs actually observed for the requested
    /// command. An empty list means no outputs were requested. Callers must
    /// still validate the current path, bytes and trust.
    pub fn checked_outputs<'a>(
        &'a self,
        command: &str,
        observed: &serde_json::Value,
    ) -> Option<Vec<(&'a str, &'a str)>> {
        if !self.checked || digest(command) != self.expected {
            return None;
        }
        let Some(spec) = self.artifacts.as_ref() else {
            return observed.is_null().then(Vec::new);
        };
        if !valid(&spec.names) || !spec.confirmed() {
            return None;
        }
        let files = spec.observed.as_ref()?;
        if &serde_json::to_value(files).ok()? != observed {
            return None;
        }
        Some(
            spec.names
                .iter()
                .zip(files)
                .map(|(name, file)| (name.as_str(), file.blake3.as_str()))
                .collect(),
        )
    }

    pub(crate) fn artifact_check(&self) -> Option<(String, Vec<String>)> {
        self.artifacts
            .as_ref()
            .map(|spec| (self.expected.clone(), spec.names.clone()))
    }
}

pub(crate) fn requested(
    check: Option<&(String, Vec<String>)>,
    call: &za_llm::ToolCall,
) -> Option<Vec<String>> {
    let (expected, names) = check?;
    let args = &call.arguments;
    (call.name == "bash"
        && (args.get("cwd").is_none() || args["cwd"] == ".")
        && &digest(args["cmd"].as_str()?) == expected)
        .then(|| names.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_requires_the_checked_command_name_and_full_receipt() {
        let mut goal = Goal {
            expected: digest("node save"),
            checked: true,
            artifacts: Some(Box::new(Spec {
                names: vec!["shot.png".into()],
                observed: Some(vec![Artifact {
                    name_blake3: digest("shot.png"),
                    bytes: 4,
                    blake3: digest("body"),
                    previous_blake3: None,
                }]),
            })),
            ..Default::default()
        };
        let receipt = goal.artifacts.as_ref().unwrap().record()["observed"].clone();
        let files = goal.checked_outputs("node save", &receipt).unwrap();
        assert_eq!(files, vec![("shot.png", digest("body").as_str())]);
        assert!(goal.checked_outputs("node other", &receipt).is_none());
        let mut changed = receipt.clone();
        changed[0]["bytes"] = 5.into();
        assert!(goal.checked_outputs("node save", &changed).is_none());
        goal.checked = false;
        assert!(goal.checked_outputs("node save", &receipt).is_none());
        goal.checked = true;
        goal.artifacts.as_mut().unwrap().names[0] = "other.png".into();
        assert!(goal.checked_outputs("node save", &receipt).is_none());
    }
}
