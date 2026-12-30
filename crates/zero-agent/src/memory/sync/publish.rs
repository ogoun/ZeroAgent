//! Потоковая отправка выбранных файлов. Клиент zam разбирает ссылки сам,
//! поэтому рядом с копией Markdown доступны только разрешённые вложения.
use super::{TRUST, checked_client, command_path, run_zam, validate_file, writable};
use crate::{
    config::memory_token_from_env,
    home,
    run::{RunError, canonical_project},
};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use za_core::paths::{Roots, private_home_dir};
use za_jail::Exit;
use za_secrets::{MaskStream, SecretMasker};

mod document;

const LIMIT: &str = "отчёт допускает до 64 вложений общим размером до 200 МиБ";
const BAD: &str =
    "нужны файл .md от корня проекта и вложения относительно него без ссылок и переходов вверх";
const SECRET: &str = "отправка отменена, в отчёте или вложениях есть признаки секрета";
const FAILED: &str = "zam не подтвердил отчёт. Проверьте заголовок #, ссылки и список вложений. Повторите с теми же файлами";
const MAX: u64 = 200 * 1024 * 1024;

struct Stage(PathBuf);

impl Stage {
    fn new(home: &Path) -> Result<Self, RunError> {
        let root = private_home_dir(home, "reports")?.canonicalize()?;
        let dir = root.join(uuid::Uuid::now_v7().to_string());
        fs::create_dir(&dir)?;
        let stage = Self(dir);
        fs::create_dir(stage.0.join("files"))?;
        fs::create_dir(stage.0.join("tmp"))?;
        Ok(stage)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if fs::remove_dir_all(&self.0).is_err() {
            eprintln!("Не удалось удалить временную копию отчёта в ZA_HOME/reports.");
        }
    }
}

// Не держим вложения в памяти. Сравнение двух хэшей отфильтрованного
// и исходного текста обнаруживает срабатывание маски и на стыках блоков.
fn copy_checked(
    mut source: impl Read,
    mut dest: impl Write,
    mask: &SecretMasker,
    remaining: &mut u64,
) -> Result<blake3::Hash, RunError> {
    let mut raw = blake3::Hasher::new();
    let mut text = blake3::Hasher::new();
    let mut masked = blake3::Hasher::new();
    let mut stream = MaskStream::default();
    let mut buf = vec![0; 65536];
    loop {
        let n = source.read(&mut buf)?;
        *remaining = remaining
            .checked_sub(n as u64)
            .ok_or(RunError::Recall(LIMIT))?;
        let bytes = &buf[..n];
        let part = String::from_utf8_lossy(bytes);
        text.update(part.as_bytes());
        masked.update(stream.push(mask, &part, n == 0).as_bytes());
        if n == 0 {
            break;
        }
        raw.update(bytes);
        dest.write_all(bytes)?;
    }
    if text.finalize() != masked.finalize() {
        return Err(RunError::Recall(SECRET));
    }
    Ok(raw.finalize())
}

fn prepare(
    stage: &Stage,
    roots: &Roots,
    path: &str,
    attachments: &[String],
    solution: &str,
    area: Option<&str>,
) -> Result<Vec<OsString>, RunError> {
    if attachments.len() > 64 {
        return Err(RunError::Recall(LIMIT));
    }
    let path = path.replace('\\', "/");
    if !path.to_ascii_lowercase().ends_with(".md") {
        return Err(RunError::Recall(BAD));
    }
    let mask = za_memory::process_mask(memory_token_from_env().as_ref()).current();
    let base = path.rfind('/').map_or("", |n| &path[..=n]);
    let mut items: Vec<_> = attachments.iter().map(|p| p.replace('\\', "/")).collect();
    items.sort();
    let mut bytes = MAX;
    let mut key = blake3::Hasher::new_derive_key("zero-agent report v1");
    key.update(
        serde_json::to_string(&(solution, area, &path, &items))
            .expect("strings")
            .as_bytes(),
    );
    // Собственное имя документа не должно подменить невыбранное вложение
    // с распространённым именем, например report.md.
    let body_name = format!(".{}.md", uuid::Uuid::now_v7());
    for name in std::iter::once(None).chain(items.iter().map(Some)) {
        let (src, dst) = match name {
            None => (path.clone(), body_name.as_str()),
            Some(rel) => {
                if rel
                    .split('/')
                    .any(|p| p.is_empty() || p.starts_with('.') || p.ends_with([' ', '.']))
                {
                    return Err(RunError::Recall(BAD));
                }
                (format!("{base}{rel}"), rel.as_str())
            }
        };
        if mask.mask_counted(&src).1 > 0 {
            return Err(RunError::Recall(SECRET));
        }
        let source = validate_file(roots, &src, true)?.ok_or(RunError::Recall(BAD))?;
        let target = stage.0.join("files").join(dst);
        fs::create_dir_all(target.parent().ok_or(RunError::Recall(BAD))?)?;
        let output = File::create_new(target)?;
        let mut body_limit = MAX;
        let remaining = if name.is_none() {
            &mut body_limit
        } else {
            &mut bytes
        };
        key.update(copy_checked(source, output, &mask, remaining)?.as_bytes());
    }
    Ok(report_args(solution, area, &key, &body_name))
}

fn report_args(
    solution: &str,
    area: Option<&str>,
    key: &blake3::Hasher,
    body_name: &str,
) -> Vec<OsString> {
    let mut args = ["report", "--json", "--solution", solution, "--key"]
        .map(OsString::from)
        .to_vec();
    args.push(key.finalize().to_hex().as_str().into());
    if let Some(area) = area {
        args.push(format!("--area={area}").into());
    }
    args.extend(["--".into(), format!("files/{body_name}").into()]);
    args
}

// Адрес собираем на своём сервере. Произвольный URL из ответа не печатаем.
fn receipt(text: &str, base: &str, solution: &str) -> Result<String, RunError> {
    let obj = serde_json::from_str(text).map_err(|_| RunError::Recall(FAILED))?;
    let (id, url) = report_link(&obj, base, solution)?;
    Ok(match url {
        Some(url) => format!("Отчёт p:{id} · {url}"),
        None => format!("Отчёт p:{id}"),
    })
}

fn report_link<'a>(
    obj: &'a serde_json::Value,
    base: &str,
    solution: &str,
) -> Result<(&'a str, Option<String>), RunError> {
    let id = obj["id"]
        .as_str()
        .filter(|s| {
            s.len() == 26
                && s.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
        .ok_or(RunError::Recall(FAILED))?;
    let link = obj["url"]
        .as_str()
        .and_then(|s| s.split_once("/#/u/"))
        .and_then(|(_, s)| s.strip_suffix(&format!("/s/{solution}/j/reports/{id}")))
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    let url = link.map(|user| format!("{base}/#/u/{user}/s/{solution}/j/reports/{id}"));
    Ok((id, url))
}

/// Only the text reviewed in the dialog is submitted. Markdown links are
/// never resolved on the host. A retry of the same review reuses the key.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Review {
    pub id: u64,
    pub confirm: bool,
    solution: uuid::Uuid,
    server: String,
    title: String,
    body: String,
    #[serde(default)]
    artifacts: Vec<String>,
}

pub(crate) enum Destination {
    Report,
    AgentNote,
}

fn report_bundle(
    home: &Path,
    project: &Path,
    ids: &[String],
    data: &mut serde_json::Value,
    secrets: &crate::secret::StoreSecrets,
) -> Result<(String, Vec<u8>), RunError> {
    let boundary = format!("bfg-{}", uuid::Uuid::now_v7());
    let mut body = data["body"]
        .as_str()
        .ok_or(RunError::Recall(BAD))?
        .to_owned();
    let mut parts = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0;
    for id in ids {
        if id.len() != 32 || !seen.insert(id) {
            return Err(RunError::Recall(BAD));
        }
        let (item, bytes) = crate::ui::results::read(home, project, id, secrets)
            .map_err(|_| RunError::Recall(BAD))?;
        total += item.size;
        if total > MAX {
            return Err(RunError::Recall(LIMIT));
        }
        let ext = Path::new(&item.path)
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| {
                !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_alphanumeric())
            })
            .unwrap_or("bin")
            .to_ascii_lowercase();
        let image = if matches!(
            ext.as_str(),
            "png" | "jpeg" | "jpg" | "webp" | "gif" | "svg"
        ) {
            "!"
        } else {
            ""
        };
        let name = format!("result-{id}.{ext}");
        let label = secrets
            .masker()
            .mask(&item.title)
            .replace(['[', ']', '\\', '<', '>', '*', '_', '|', '`'], " ");
        body.push_str(&format!("\n\n{image}[{label} · v{}]({name})", item.version));
        parts.push((name, bytes));
    }
    data["body"] = serde_json::Value::String(body);
    data.as_object_mut().unwrap().remove("kind");
    let mut packet=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"meta\"\r\nContent-Type: application/json\r\n\r\n{data}\r\n").into_bytes();
    packet.reserve(total as usize + ids.len() * 256);
    for (name, bytes) in parts {
        write!(
            packet,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )?;
        packet.extend_from_slice(&bytes);
        packet.extend_from_slice(b"\r\n");
    }
    write!(packet, "--{boundary}--\r\n")?;
    Ok((boundary, packet))
}

impl Review {
    pub(crate) fn artifacts(args: serde_json::Value, solution: &str, base: &str) -> Option<Self> {
        let ids: Vec<String> = serde_json::from_value(args.get("artifacts")?.clone()).ok()?;
        if ids.is_empty() {
            return None;
        }
        Some(Self {
            id: 0,
            confirm: true,
            solution: solution.parse().ok()?,
            server: base.trim_end_matches('/').into(),
            title: args["title"].as_str()?.into(),
            body: args["body"].as_str()?.into(),
            artifacts: ids,
        })
    }

    pub(crate) async fn save(
        &self,
        home: &Path,
        project: &Path,
        current: impl Fn() -> bool,
        destination: Destination,
        reader: Option<&za_store::ProjectStore>,
    ) -> Result<serde_json::Value, RunError> {
        use serde_json::json;
        let title = self.title.trim();
        let body = &self.body;
        if self.artifacts.len() > 64
            || (!self.artifacts.is_empty() && matches!(destination, Destination::AgentNote))
            || !self.confirm
            || title.is_empty()
            || title.chars().count() > 200
            || title.chars().any(za_core::text::hidden_char)
            || body.trim().is_empty()
            || body.len() > 128 * 1024
            || body
                .chars()
                .any(|c| !matches!(c, '\t' | '\r' | '\n') && za_core::text::hidden_char(c))
        {
            return Err(RunError::Recall(FAILED));
        }
        let mask = za_memory::process_mask(memory_token_from_env().as_ref()).current();
        if mask.mask(title) != title || mask.mask(body) != *body {
            return Err(RunError::Recall(SECRET));
        }
        let project = canonical_project(project)?;
        let (b, _) = super::writable_with_reader(home, &project, reader).await?;
        let solution = self.solution.to_string();
        if b.solution.as_deref() != Some(&solution) || !current() {
            return Err(RunError::Recall(TRUST));
        }
        let client = checked_client(home, &solution).await?;
        let base = client.base().trim_end_matches('/');
        if base != self.server {
            return Err(RunError::Recall(TRUST));
        }
        if matches!(destination, Destination::AgentNote) {
            // Repeat local authorization after network probes, just before
            // the POST. A different project or an untrusted file invalidates it.
            let authorized = async || {
                writable(home, &project).await.is_ok_and(|(again, _)| {
                    again.solution == b.solution && again.area == b.area && current()
                })
            };
            let id = za_memory::document::import_reviewed(
                &client,
                &solution,
                b.area.as_deref(),
                title,
                body,
                authorized,
            )
            .await
            .map_err(RunError::Recall)?;
            return Ok(json!({"id":id}));
        }
        let mut data = json!({"kind":"report","title":title,"body":body});
        if let Some(area) = &b.area {
            data["area"] = json!(area);
        }
        let files = if self.artifacts.is_empty() {
            None
        } else {
            let h = home.to_owned();
            let p = project.clone();
            let ids = self.artifacts.clone();
            let token = memory_token_from_env();
            let (meta, bundle) = tokio::task::spawn_blocking(move || {
                let cfg = crate::config::load_config(&h).map_err(|_| RunError::Recall(TRUST))?;
                let secrets = crate::secret::StoreSecrets::unrevealed(&cfg, token.as_ref());
                let bundle = report_bundle(&h, &p, &ids, &mut data, &secrets)?;
                Ok::<_, RunError>((data, bundle))
            })
            .await
            .map_err(|_| RunError::Recall(FAILED))??;
            data = meta;
            Some(bundle)
        };
        let mut hash = blake3::Hasher::new_derive_key("zero-agent reviewed report v1");
        hash.update(solution.as_bytes());
        hash.update(data.to_string().as_bytes());
        let key = hash.finalize().to_hex();
        let (again, _) = super::writable_with_reader(home, &project, reader).await?;
        if again.solution != b.solution || again.area != b.area || !current() {
            return Err(RunError::Recall(TRUST));
        }
        let (_, reply) = if let Some((boundary, packet)) = files {
            client
                .send_report_files(&solution, key.as_str(), &boundary, packet)
                .await
        } else {
            client
                .send_json(
                    axum::http::Method::POST,
                    &format!("/api/v1/spaces/{solution}/entries"),
                    &data,
                    &za_memory::Ctx::default(),
                    Some(key.as_str()),
                    None,
                    std::time::Duration::from_secs(15),
                )
                .await
        }
        .map_err(|_| RunError::Recall(FAILED))?;
        let (id, url) = report_link(&reply, base, &solution)?;
        Ok(json!({"id":id,"url":url}))
    }
}

pub async fn upload_report(
    home: &Path,
    project: &Path,
    path: &str,
    attachments: &[String],
) -> Result<String, RunError> {
    upload(
        home,
        project,
        |stage, roots, id, area| prepare(stage, roots, path, attachments, id, area),
        || Ok(true),
    )
    .await?
    .ok_or(RunError::Recall(FAILED))
}

/// Согласие относится к проверенной копии. Файл проекта повторно не читаем.
pub async fn upload_document(
    home: &Path,
    project: &Path,
    path: &str,
    index: bool,
    approve: impl FnOnce() -> std::io::Result<bool>,
) -> Result<Option<String>, RunError> {
    if index {
        let project = canonical_project(project)?;
        let (b, _) = writable(home, &project).await?;
        let id = b.solution.as_deref().ok_or(RunError::Recall(TRUST))?;
        let roots =
            home::with_user_home(Roots::canonical(&project, home)?).map_err(|e| e.source)?;
        let (ext, bytes) = document::screened(&roots, path)?;
        let client = super::setup::client(home)?;
        if !approve()? {
            return Ok(None);
        }
        let (again, _) = writable(home, &project).await?;
        if again.solution != b.solution || again.area != b.area {
            return Err(RunError::Recall(TRUST));
        }
        return za_memory::document::publish(&client, id, b.area.as_deref(), &ext, &bytes)
            .await
            .map(Some)
            .map_err(RunError::Recall);
    }
    upload(
        home,
        project,
        |stage, roots, id, area| document::prepare(stage, roots, path, id, area),
        approve,
    )
    .await
}

async fn upload(
    home: &Path,
    project: &Path,
    prepare_files: impl FnOnce(&Stage, &Roots, &str, Option<&str>) -> Result<Vec<OsString>, RunError>,
    approve: impl FnOnce() -> std::io::Result<bool>,
) -> Result<Option<String>, RunError> {
    let project = canonical_project(project)?;
    let (b, _) = writable(home, &project).await?;
    let id = b.solution.as_deref().ok_or(RunError::Recall(TRUST))?;
    let roots = home::with_user_home(Roots::canonical(&project, home)?).map_err(|e| e.source)?;
    let stage = Stage::new(home)?;
    let args = prepare_files(&stage, &roots, id, b.area.as_deref())?;
    if !approve()? {
        return Ok(None);
    }
    let client = checked_client(home, id).await?;
    let exe = command_path(&project, env::var_os("PATH").unwrap_or_default(), false)?;
    let (again, _) = writable(home, &project).await?;
    if again.solution != b.solution || again.area != b.area {
        return Err(RunError::Recall(TRUST));
    }
    let out = run_zam(&stage.0, &client, exe, args, stage.0.join("tmp")).await?;
    if out.exit != Exit::Code(0) || out.stdout_truncated {
        return Err(RunError::Recall(FAILED));
    }
    receipt(&out.stdout, client.base(), id).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_stream_is_bounded_and_checks_across_chunks() {
        let token = ["opaque", "value"].concat();
        let mask = SecretMasker::new(vec![("test".into(), token.clone())]);
        let mut data = vec![b' '; 65532];
        data.extend(token.bytes());
        let mut quota = MAX;
        assert!(matches!(
            copy_checked(&data[..], std::io::sink(), &mask, &mut quota),
            Err(RunError::Recall(SECRET))
        ));
        let plain = "Текст".as_bytes();
        let mut out = vec![];
        let mut quota = plain.len() as u64;
        assert_eq!(
            copy_checked(plain, &mut out, &mask, &mut quota).unwrap(),
            blake3::hash(plain)
        );
        assert_eq!(out, plain);
        assert!(copy_checked(plain, &mut out, &mask, &mut quota).is_err());
    }

    #[test]
    fn report_reconstructs_links_from_a_verified_path_only() {
        let id = "A".repeat(26);
        let fake = |url: String| serde_json::json!({"id":id,"url":url}).to_string();
        let tail = format!("/#/u/123/s/abc/j/reports/{id}");
        let got = receipt(&fake(format!("https://other.invalid{tail}")), "here", "abc").unwrap();
        assert_eq!(got, format!("Отчёт p:{id} · here{tail}"));
        assert_eq!(
            receipt(&fake(tail), "here", "xyz").unwrap(),
            format!("Отчёт p:{id}")
        );
        assert!(receipt(r#"{"id":"invalid"}"#, "here", "abc").is_err());
    }
}
