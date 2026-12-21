//! Установка из встроенного набора. Не открывает сеть и не запускает код пакета.
use super::{SkillsCmdError, display_path, printable};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use za_core::paths::{self, Roots};
use za_skills::{SKILL_FILE, managed};

mod update;

fn refused() -> io::Error {
    io::Error::other("нужен обычный каталог внутри проекта без ссылок и перенаправлений")
}

fn safe_directory(roots: &Roots, path: &Path) -> io::Result<()> {
    let m = std::fs::symlink_metadata(path)?;
    if !m.is_dir()
        || m.is_symlink()
        || paths::sealed_place(roots, path)
        || !paths::within(&roots.project, path)
        || Roots::boundary(path)?.project != path
    {
        return Err(refused());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(refused());
        }
    }
    Ok(())
}

fn ensure(roots: &Roots, parent: &Path, name: &str, exclusive: bool) -> io::Result<PathBuf> {
    safe_directory(roots, parent)?;
    let dir = parent.join(name);
    if paths::sealed_place(roots, &dir) {
        return Err(refused());
    }
    match std::fs::create_dir(&dir) {
        Ok(()) => {}
        Err(e) if !exclusive && e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    safe_directory(roots, &dir)?;
    Ok(dir)
}

fn save(roots: &Roots, pack: &managed::Package) -> io::Result<()> {
    let za = ensure(roots, &roots.project, ".zero-agent", false)?;
    let skills = ensure(roots, &za, "skills", false)?;
    let dir = ensure(roots, &skills, pack.name, true)?;
    populate(roots, pack, &dir)
}

fn populate(roots: &Roots, pack: &managed::Package, dir: &Path) -> io::Result<()> {
    // SKILL.md публикуется последним. Неполное дерево не попадает в каталог.
    for rel in pack
        .files
        .keys()
        .copied()
        .filter(|n| *n != SKILL_FILE)
        .chain([SKILL_FILE])
    {
        let mut parent = dir.to_owned();
        let mut parts = rel.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_some() {
                parent = ensure(roots, &parent, part, false)?;
            } else {
                safe_directory(roots, &parent)?;
                let dest = parent.join(part);
                if paths::sealed_place(roots, &dest) {
                    return Err(refused());
                }
                let mut file = paths::create_new_checked(&paths::ResolvedPath {
                    path: dest,
                    inside: true,
                    protected: true,
                })?;
                file.write_all(&pack.files[rel])?;
                file.sync_all()?;
            }
        }
    }
    let lock = blake3::hash(&pack.files[managed::LOCK]).to_hex();
    if !managed::verify(dir, pack.name, lock.as_str()) {
        return Err(io::Error::other("не совпали файлы установленного навыка"));
    }
    Ok(())
}

fn preview(
    home: &Path,
    project: &Path,
    name: &str,
) -> Result<(Roots, managed::Package), SkillsCmdError> {
    let pack = managed::package(name).ok_or_else(|| {
        io::Error::other(format!(
            "укажите точное имя из поставки bfg — {}",
            managed::NAMES.join(", ")
        ))
    })?;
    let roots =
        crate::home::with_user_home(Roots::canonical(project, home)?).map_err(|_| refused())?;
    let dir = roots
        .project
        .join(".zero-agent")
        .join("skills")
        .join(pack.name);
    eprintln!(
        "{} · из поставки bfg · SHA-256 {}\n{}",
        pack.name,
        pack.sha256,
        printable(&display_path(&dir))
    );
    for (name, data) in &pack.files {
        let kind = if name.starts_with("scripts/") || name.ends_with(".gd") {
            "скрипт"
        } else if name.starts_with("template/") {
            "шаблон проекта Godot"
        } else if *name == "requirements.txt" {
            "зависимости с SHA-256"
        } else {
            "данные"
        };
        eprintln!("  {name} · {kind} · {} байт", data.len());
    }
    eprintln!(
        "\n{}",
        printable(&String::from_utf8_lossy(&pack.files[SKILL_FILE]))
    );
    eprintln!("Установка только копирует файлы. Права и зависимости не меняются.");
    Ok((roots, pack))
}

pub fn install(
    home: &Path,
    project: &Path,
    name: &str,
    dry_run: bool,
) -> Result<(), SkillsCmdError> {
    let (roots, pack) = preview(home, project, name)?;
    if dry_run || crate::interactive::confirm("Установить навык в эту папку?")? != Some(true)
    {
        eprintln!("Файлы не записаны.");
        return Ok(());
    }
    save(&roots, &pack)?;
    eprintln!("Навык установлен. Проверьте проект и подтвердите доверие через /trust.");
    Ok(())
}

/// None ends the session. A write attempt invalidates the previous project context.
pub(crate) async fn pick_pack(
    home: &Path,
    project: &Path,
    arg: &str,
) -> Result<Option<bool>, SkillsCmdError> {
    let before = super::project_trust(home, project).await?;
    if !before.trusted {
        eprintln!("Сначала проверьте проект. Выберите «Доверие» или введите /trust.");
        return Ok(Some(false));
    }
    if !arg.is_empty() {
        if let Some(name) = arg.strip_prefix("update ") {
            return update::confirm(home, project, name.trim(), before.set).await;
        }
        eprintln!("Выберите /packs или /packs update ИМЯ.");
        return Ok(Some(false));
    }
    let mut labels: Vec<_> = managed::NAMES
        .iter()
        .map(|name| {
            let purpose = match *name {
                "docs-office" => "Документы",
                "mcp-adapt" => "Адаптеры MCP",
                "gamedev" => "Игры на Godot",
                "design" => "Макеты и графика",
                "re" => "Форматы PE и ELF",
                "deploy" => "Публикация сайта",
                "pm" => "Сроки и зависимости",
                "marketing-seo" => "Метаданные страниц",
                "career" => "Опыт для резюме",
                "compliance-finance" => "Сверка операций",
                "docuseal" => "Подпись документов",
                "comfy" => "Изображения в ComfyUI",
                _ => "Навык",
            };
            format!("{purpose} · {name}")
        })
        .collect();
    // On small screens the end of the list is below the fold. Keep cancel
    // reachable next to the first pack without renumbering terminal choices.
    let ui = crate::ui::dialog::connected();
    if ui {
        labels.insert(0, "Отмена".into());
        let data = serde_json::json!({"labels":labels,"numbered":true});
        crate::ui::dialog::output("choices", format_args!("{data}"));
    } else {
        labels.push("Отмена".into());
        for (i, label) in labels.iter().enumerate() {
            eprintln!("  {}  {label}", i + 1);
        }
    }
    let Some(answer) = crate::interactive::line("Выберите навык для просмотра > ")?
    else {
        return Ok(None);
    };
    if answer == "/exit" {
        return Ok(None);
    }
    let Some(name) = answer
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(if ui { 2 } else { 1 }))
        .and_then(|i| managed::NAMES.get(i))
    else {
        eprintln!("Установка отменена.");
        return Ok(Some(false));
    };
    let (roots, pack) = preview(home, project, name)?;
    let dir = roots
        .project
        .join(".zero-agent")
        .join("skills")
        .join(pack.name);
    if dir.try_exists()? {
        eprintln!("Папка навыка уже существует. Файлы не изменены.");
        return Ok(Some(false));
    }
    let Some(yes) = crate::interactive::confirm("Установить навык в эту папку?")?
    else {
        return Ok(None);
    };
    if !yes {
        eprintln!("Файлы не записаны.");
        return Ok(Some(false));
    }
    let now = super::project_trust(home, project).await?;
    if !now.trusted || now.set != before.set {
        eprintln!("Доверие или файлы проекта изменились. Установка отменена.");
        return Ok(Some(true));
    }
    match save(&roots, &pack) {
        Ok(()) => eprintln!(
            "Навык установлен. Чтобы использовать его, проверьте изменения и подтвердите доверие через «Доверие» или /trust."
        ),
        Err(e) => eprintln!(
            "Не удалось установить навык. Проверьте папку проекта. {}",
            printable(&e.to_string())
        ),
    }
    Ok(Some(true))
}
