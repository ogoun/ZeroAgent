//! Explicit update of a trusted managed directory. Build the new package
//! outside skills, keep the complete old directory and never merge trees.
use super::{SkillsCmdError, ensure, managed, populate, preview, refused, safe_directory};
use crate::trust::TrustSet;
use std::{fs, io, path::Path};
use za_core::paths::Roots;

fn move_dir(roots: &Roots, src: &Path, dest: &Path) -> io::Result<()> {
    safe_directory(roots, src.parent().ok_or_else(refused)?)?;
    safe_directory(roots, src)?;
    safe_directory(roots, dest.parent().ok_or_else(refused)?)?;
    match fs::symlink_metadata(dest) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(refused()),
    }
    fs::rename(src, dest)
}

fn publish(
    roots: &Roots,
    pack: &managed::Package,
    prior: &str,
    slot: &str,
    active: &Path,
) -> io::Result<()> {
    let za = roots.project.join(".zero-agent");
    let base = ensure(roots, &za, "skill-backups", false)?;
    let dir = ensure(roots, &base, slot, true)?;
    let staged = ensure(roots, &dir, "new", true)?;
    populate(roots, pack, &staged)?;
    let old = dir.join(pack.name);
    swap(roots, pack, prior, active, &staged, &old)
}

fn swap(
    roots: &Roots,
    pack: &managed::Package,
    prior: &str,
    active: &Path,
    staged: &Path,
    old: &Path,
) -> io::Result<()> {
    let unchanged = |path: &Path| managed::update_candidate(path, pack).as_deref() == Some(prior);
    if !unchanged(active) {
        return Err(refused());
    }
    move_dir(roots, active, old)?;
    let result = (|| {
        let lock = blake3::hash(&pack.files[managed::LOCK]).to_hex();
        if !unchanged(old) || !managed::verify(staged, pack.name, lock.as_str()) {
            return Err(refused());
        }
        move_dir(roots, staged, active)
    })();
    if let Err(e) = result {
        if move_dir(roots, old, active).is_err() {
            eprintln!("Не удалось вернуть прежнюю папку. Проверьте сохранённую копию.");
        }
        return Err(e);
    }
    Ok(())
}

pub(super) async fn confirm(
    home: &Path,
    project: &Path,
    name: &str,
    before: TrustSet,
) -> Result<Option<bool>, SkillsCmdError> {
    let (roots, pack) = preview(home, project, name)?;
    let active = roots.project.join(".zero-agent/skills").join(pack.name);
    let (skills, _) = super::super::project_skills(project, &before)?;
    let previous = skills
        .and_then(|s| s.trees.into_iter().find(|t| t.rel == ".zero-agent/skills"))
        .and_then(|tree| {
            let prefix = format!("{}/", pack.name);
            let dir = za_skills::TreeListing {
                rel: String::new(),
                files: tree
                    .files
                    .into_iter()
                    .filter_map(|(p, v)| Some((p.strip_prefix(&prefix)?.to_owned(), v)))
                    .collect(),
            };
            let expected = za_skills::tree_hash(&dir);
            managed::update_candidate(&active, &pack).filter(|actual| *actual == expected)
        });
    let Some(prior) = previous else {
        eprintln!("Нет подходящего обновления. Проверьте локальные изменения и skills.lock.");
        return Ok(Some(false));
    };
    let slot = uuid::Uuid::now_v7().to_string();
    eprintln!(
        "Заменится папка {}. Прежняя версия останется в .zero-agent/skill-backups/{slot}/{}.",
        pack.name, pack.name
    );
    let Some(yes) = crate::interactive::confirm("Обновить навык с сохранением прежней версии?")?
    else {
        return Ok(None);
    };
    if !yes {
        eprintln!("Файлы не изменены.");
        return Ok(Some(false));
    }
    let now = super::super::project_trust(home, project).await?;
    if !now.trusted || now.set != before {
        eprintln!("Доверие или файлы проекта изменились. Обновление отменено.");
        return Ok(Some(true));
    }
    match publish(&roots, &pack, &prior, &slot, &active) {
        Ok(()) => eprintln!(
            "Навык обновлён. Проверьте изменения и подтвердите доверие через «Доверие» или /trust."
        ),
        Err(_) => eprintln!(
            "Не удалось обновить навык. Проверьте папку проекта и .zero-agent/skill-backups/{slot}."
        ),
    }
    Ok(Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_stage_restores_prior_and_never_overwrites_an_existing_copy() {
        let project = crate::test_unique_dir::unique_dir_in(Path::new(".tmp/updates"), "prior");
        let roots = Roots::canonical(&project, &project.join("profile")).unwrap();
        let pack = managed::package("mcp-adapt").unwrap();
        super::super::save(&roots, &pack).unwrap();
        let active = roots.project.join(".zero-agent/skills/mcp-adapt");
        let lock = active.join(managed::LOCK);
        assert!(managed::update_candidate(&active, &pack).is_none());
        let mut meta: serde_json::Value =
            serde_json::from_slice(&fs::read(&lock).unwrap()).unwrap();
        meta["release"] = serde_json::json!("0.0.0");
        let bytes = serde_json::to_vec(&meta).unwrap();
        fs::write(&lock, &bytes).unwrap();
        let digest = managed::update_candidate(&active, &pack).unwrap();
        let old = roots.project.join("copy");
        let stage = roots.project.join("stage");
        fs::create_dir(&stage).unwrap();
        assert!(swap(&roots, &pack, &digest, &active, &stage, &old).is_err());
        assert!(!old.exists());
        assert_eq!(fs::read(&lock).unwrap(), bytes);
        fs::create_dir(&old).unwrap();
        fs::write(old.join("note"), "keep").unwrap();
        assert!(swap(&roots, &pack, &digest, &active, &stage, &old).is_err());
        assert_eq!(fs::read_to_string(old.join("note")).unwrap(), "keep");
        assert_eq!(fs::read(&lock).unwrap(), bytes);
        fs::write(active.join("extra.txt"), "custom").unwrap();
        assert!(managed::update_candidate(&active, &pack).is_none());
    }
}
