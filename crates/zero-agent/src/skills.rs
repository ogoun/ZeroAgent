//! Скиллы в бинарнике (R1-C2 D114, D116, D122): каталог run и команда `skills list`.
//!
//! **Каталог** ([`catalog`]) — `za_skills::discover` вне потоков tokio по источникам
//! `user` (`ZA_HOME/skills`), `bundled` (core pack, `za_skills::bundled`), `extra`
//! (`[skills] dirs`) и `project` — только у доверенного проекта и только по деревьям, чей
//! нынешний обход совпал с доверенным набором ([`project_skills`], D116): `discover` читает
//! лишь файлы из этого списка и сверяет BLAKE3 каждого прочитанного. Дерево, изменённое
//! между проверкой доверия и обходом, скиллов не даёт: пропуск с причиной
//! [`TREE_CHANGED`] (защита от гонки; основной путь — недоверие проекта целиком, D83).
//!
//! **Предел записей** `[skills] max_entries` (перенос задачи 12) действует на каждый корень
//! `user` и `extra` отдельно: переполненный корень пропускается целиком с причиной
//! `limit reached: more than <N> entries`, следующие корни обходятся. `skills list` и
//! `doctor` называют такой корень и предел ([`limit_lines`]).
//!
//! **Каталог скилла по ссылке** (junction, символическая ссылка) не читается: ссылки не
//! разворачиваются (D116). Он среди пропущенных с причиной `za_skills::LINKED_SKILL_DIR`, а
//! `skills list` и `doctor` дают подсказку ([`linked_lines`], I1 финального ревью скиллов).

use std::io;
use std::path::Path;
use std::process::ExitCode;

use za_core::paths::Roots;
use za_protocol::skill_source;
use za_skills::{
    Catalog, DiscoverInput, EXTERNAL_LINK, LINKED_SKILL_DIR, Limits, Place, ProjectSkills, Skipped,
    TRUST_LIMITS, discover, tree_hash, tree_listing,
};

use crate::config::{SkillsSettings, load_config};
use crate::models::CommandError;
use crate::run::{RunError, canonical_project, display_path, open_existing};
use crate::trust::{TRUSTED_TREES, TrustCheck, TrustSet, current_set, trust_check};

/// Каталог пользовательских скиллов в `ZA_HOME`.
pub const USER_SKILLS_DIR: &str = "skills";
mod install;
pub use install::install;
pub(crate) use install::pick_pack;
/// Причина пропуска дерева проекта, изменённого после проверки доверия (D116).
pub const TREE_CHANGED: &str = "tree changed since trust";
/// Причина пропуска дерева проекта, которое набор доверия не читает: ссылка в пути или
/// больше 10 000 записей (`za_skills::TRUST_LIMITS`, D116).
pub const TREE_NOT_READ: &str = "not read: link in the path or more than 10000 entries";
/// Начало причины пропуска переполненного корня `user` или `extra` (`za_skills`).
const LIMIT_ENTRIES: &str = "limit reached: more than ";

/// Деревья скиллов доверенного проекта из сверенного обхода (D116): дерево набора доверия
/// обходится заново тем же `tree_listing`, и его хэш сверяется со значением `set`;
/// совпало — дерево входит в [`ProjectSkills`], нет — пропуск [`TREE_CHANGED`]. Дерево со
/// значением `external-link` не читается ([`TREE_NOT_READ`]). Блокирующая.
pub fn project_skills(
    project: &Path,
    set: &TrustSet,
) -> io::Result<(Option<ProjectSkills>, Vec<Skipped>)> {
    // Корни — как у набора доверия (`trust_set`): значения обхода те же.
    let roots = Roots::boundary(project)?;
    let mut trees = Vec::new();
    let mut skipped = Vec::new();
    for rel in TRUSTED_TREES {
        let Some(value) = set.files.get(*rel) else {
            continue;
        };
        let skip = |reason: &str| Skipped {
            path: (*rel).to_owned(),
            reason: reason.to_owned(),
        };
        if value == EXTERNAL_LINK {
            skipped.push(skip(TREE_NOT_READ));
            continue;
        }
        match tree_listing(&roots, rel, &TRUST_LIMITS)? {
            (Place::Found, Some(l)) if tree_hash(&l) == *value => trees.push(l),
            _ => {
                tracing::warn!(
                    tree = *rel,
                    "дерево скиллов изменилось после проверки доверия: скиллы этого дерева не читаются"
                );
                skipped.push(skip(TREE_CHANGED));
            }
        }
    }
    let project = (!trees.is_empty()).then_some(ProjectSkills { roots, trees });
    Ok((project, skipped))
}

/// Вход обнаружения: `user` — `ZA_HOME/skills`, поставка, `extra` по `[skills] dirs`,
/// предел записей корня — `[skills] max_entries`.
fn discover_input(
    home: &Path,
    s: &SkillsSettings,
    project: Option<ProjectSkills>,
) -> DiscoverInput {
    DiscoverInput {
        project,
        user_dir: Some(home.join(USER_SKILLS_DIR)),
        extra_dirs: s.dirs.clone(),
        bundled: za_skills::bundled(),
        limits: Limits {
            entries: s.max_entries,
            ..Limits::default()
        },
    }
}

/// Каталог скиллов (D114, D116): обнаружение в `spawn_blocking`; `project` — доверенный
/// проект и его доверенный набор (недоверенный проект — `None`: проектных скиллов нет,
/// SKL-002). Пропуски деревьев проекта ([`project_skills`]) — в `skipped` каталога.
pub async fn catalog(
    home: &Path,
    s: &SkillsSettings,
    project: Option<(&Path, &TrustSet)>,
) -> io::Result<Catalog> {
    let home = home.to_path_buf();
    let s = s.clone();
    let project = project.map(|(p, set)| (p.to_path_buf(), set.clone()));
    tokio::task::spawn_blocking(move || {
        let (project, skipped) = match &project {
            Some((p, set)) => project_skills(p, set)?,
            None => (None, Vec::new()),
        };
        let mut cat = discover(&discover_input(&home, &s, project));
        cat.skipped.extend(skipped);
        Ok(cat)
    })
    .await
    .map_err(|e| io::Error::other(e.to_string()))?
}

/// Строки о корнях `user` и `extra`, пропущенных пределом записей: какой корень и почему
/// (перенос задачи 12).
pub fn limit_lines(cat: &Catalog, s: &SkillsSettings) -> Vec<String> {
    cat.skipped
        .iter()
        .filter(|k| k.reason.starts_with(LIMIT_ENTRIES) && k.reason.ends_with(" entries"))
        .map(|k| {
            crate::interactive::message!("could not read root {}. More than {} entries ([skills] max_entries = {}). Raise the limit, split skills across several [skills] dirs, or remove unused files", "корень {} не прочитан: больше {} записей (предел [skills] max_entries = {}); поднимите предел, разнесите скиллы по нескольким [skills] dirs или уберите из каталога лишнее",
                k.path, s.max_entries, s.max_entries
            )
        })
        .collect()
}

/// Строки о каталогах скиллов, подключённых ссылкой или junction (I1 финального ревью
/// скиллов): ссылки не разворачиваются (D116), и такой скилл не читается.
pub fn linked_lines(cat: &Catalog) -> Vec<String> {
    cat.skipped
        .iter()
        .filter(|k| k.reason == LINKED_SKILL_DIR)
        .map(|k| {
            crate::interactive::message!("skipped linked skill directory {}. Links are not followed. Replace the link with a copy or add its parent directory to [skills] dirs", "каталог скилла {} подключён ссылкой и не читается: ссылки не разворачиваются; скопируйте каталог скилла на место ссылки или перечислите каталог, где он лежит, в [skills] dirs",
                k.path
            )
        })
        .collect()
}

/// Число скиллов источника.
pub fn count_of(cat: &Catalog, source: &str) -> usize {
    cat.skills.iter().filter(|s| s.source == source).count()
}

/// Сводка каталога: `user N, bundled N, extra N, project N`.
pub fn summary(cat: &Catalog) -> String {
    [
        skill_source::USER,
        skill_source::BUNDLED,
        skill_source::EXTRA,
        skill_source::PROJECT,
    ]
    .iter()
    .map(|s| format!("{s} {}", count_of(cat, s)))
    .collect::<Vec<_>>()
    .join(", ")
}

/// Ошибка команды `skills list`.
#[derive(Debug, thiserror::Error)]
pub enum SkillsCmdError {
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error(transparent)]
    Run(#[from] RunError),
    #[error("каталог скиллов: {0}")]
    Io(#[from] io::Error),
}

/// Доверие к проекту для `skills list`: журнала нет — проект ни разу не доверяли (без
/// отличий); журнал не создаётся.
async fn project_trust(home: &Path, project: &Path) -> Result<TrustCheck, RunError> {
    match open_existing(home, project).await {
        Ok(store) => trust_check(&store, project).await,
        Err(RunError::NoJournal(_)) => Ok(TrustCheck {
            trusted: false,
            diff: None,
            set: current_set(project).await?,
            revoked: false,
            chain_broken: false,
        }),
        Err(e) => Err(e),
    }
}

/// Выбор в терминале использует те же корни и проверку доверия, что и run.
/// В выводе каталога нет путей и текста шагов. Запуск заново проверяет доверие.
pub(crate) async fn terminal_skill(
    home: &Path,
    project: &Path,
    input: &str,
    select: bool,
) -> Result<Option<String>, SkillsCmdError> {
    let cfg = crate::interactive::config(home)?;
    if !cfg.skills.enabled {
        eprintln!("Навыки выключены в настройках.");
        return Ok(None);
    }
    let project = canonical_project(project)?;
    let check = project_trust(home, &project).await?;
    let cat = catalog(
        home,
        &cfg.skills,
        check.trusted.then_some((project.as_path(), &check.set)),
    )
    .await?;
    if !check.trusted {
        eprintln!("Навыки проекта скрыты до подтверждения доверия через /trust.");
    }
    if select {
        let Some((name, task)) = input
            .split_once(char::is_whitespace)
            .filter(|(name, task)| za_skills::valid_name(name) && !task.trim().is_empty())
        else {
            eprintln!("Введите /skill ИМЯ ЗАДАНИЕ. Список доступен через /skills.");
            return Ok(None);
        };
        if !cat.skills.iter().any(|skill| skill.name == name) {
            eprintln!("Навык недоступен. Проверьте имя и источник через /skills.");
            return Ok(None);
        }
        return Ok(Some(format!("/{name} {}", task.trim())));
    }
    let query = input.to_lowercase();
    let mask = za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
    let mut found = 0;
    for skill in cat.skills {
        let line = format!("{}  ({})  {}", skill.name, skill.source, skill.description);
        let label = mask.mask(&line);
        if !label.to_lowercase().contains(&query) {
            continue;
        }
        found += 1;
        if found <= 30 {
            let line = printable(&label);
            let mut short: String = line.chars().take(180).collect();
            if short.len() < line.len() {
                short.push('…');
            }
            eprintln!("  {short}");
        }
    }
    if found == 0 {
        eprintln!("Подходящих навыков нет.");
    } else {
        if found > 30 {
            eprintln!("Показаны первые 30 из {found}. Уточните поиск через /skills ТЕКСТ.");
        }
        eprintln!("Для запуска введите /skill ИМЯ ЗАДАНИЕ.");
    }
    Ok(None)
}

/// `bfg skills list [--project P]` (D122): таблица `name  source  путь` с
/// предупреждениями скилла, затем пропущенные с причинами и корни, не прочитанные пределом
/// записей. Проектные скиллы — только у доверенного проекта; иначе строка «проект не
/// доверен» и отличие доверия (`TrustDiff`), если оно есть.
pub async fn cmd_skills_list(
    home: &Path,
    project: Option<&Path>,
) -> Result<ExitCode, SkillsCmdError> {
    let cfg = load_config(home).map_err(CommandError::from)?;
    let s = &cfg.skills;
    if !s.enabled {
        println!("скиллы выключены: [skills] enabled = false");
        return Ok(ExitCode::SUCCESS);
    }
    let mut notes = Vec::new();
    let checked = match project {
        Some(p) => {
            let p = canonical_project(p)?;
            let check = project_trust(home, &p).await?;
            Some((p, check))
        }
        None => None,
    };
    let trusted = checked.as_ref().filter(|(_, c)| c.trusted);
    if let Some((p, c)) = checked.as_ref().filter(|(_, c)| !c.trusted) {
        notes.push(format!(
            "проект не доверен: скиллы проекта не читаются (доверие: bfg trust --project \"{}\")",
            display_path(p)
        ));
        if c.chain_broken {
            notes.push("цепочка журнала аудита проекта не сходится (bfg audit --verify): прежнее доверие не действует".to_owned());
        }
        if let Some(d) = c.diff.as_ref().filter(|d| !d.is_empty()) {
            notes.push(format!(
                "доверенные файлы проекта изменились после доверия: {}",
                d.describe()
            ));
        }
    }
    let cat = catalog(home, s, trusted.map(|(p, c)| (p.as_path(), &c.set))).await?;
    print!("{}", render_list(&cat, s, &notes));
    Ok(ExitCode::SUCCESS)
}

/// Текст `skills list`: строки `name  source  путь` (по старшинству источника, затем
/// имени) с предупреждениями, затем заметки о проекте, пропущенные, корни, не прочитанные
/// пределом записей, и каталоги скиллов по ссылке ([`linked_lines`]). Пути, причины и
/// предупреждения берутся из файлов источников, поэтому печатаются через [`printable`].
pub fn render_list(cat: &Catalog, s: &SkillsSettings, notes: &[String]) -> String {
    let mut out = String::new();
    for k in &cat.skills {
        out.push_str(&format!(
            "{}  {}  {}",
            k.name,
            k.source,
            printable(&k.display)
        ));
        if !k.warnings.is_empty() {
            let w = k.warnings.join("; ");
            out.push_str(&format!("  предупреждения: {}", printable(&w)));
        }
        out.push('\n');
    }
    if cat.skills.is_empty() {
        out.push_str("скиллов нет\n");
    }
    for n in notes {
        out.push_str(&format!("{n}\n"));
    }
    if !cat.skipped.is_empty() {
        out.push_str("пропущены:\n");
        for k in &cat.skipped {
            out.push_str(&format!(
                "  {}: {}\n",
                printable(&k.path),
                printable(&k.reason)
            ));
        }
    }
    for l in limit_lines(cat, s).into_iter().chain(linked_lines(cat)) {
        out.push_str(&format!("предупреждение: {}\n", printable(&l)));
    }
    out
}

/// Строка для терминала (Minor 8 финального ревью скиллов): управляющие символы и
/// невидимые символы уровня `Untrusted` (D102: bidi, нулевая ширина, теги) — в виде
/// `\u{…}`, остальное как есть (обратная косая путей Windows не удваивается). Иначе имя
/// каталога с U+202E переставляло бы текст строки `skills list`. Признак символа — общий с
/// проверкой имён ресурсов в `za-skills` (`za_core::text::hidden_char`, U+FEFF в любой
/// позиции).
fn printable(s: &str) -> std::borrow::Cow<'_, str> {
    let hidden = za_core::text::hidden_char;
    if !s.chars().any(hidden) {
        return std::borrow::Cow::Borrowed(s);
    }
    std::borrow::Cow::Owned(
        s.chars()
            .map(|c| {
                if hidden(c) {
                    c.escape_unicode().to_string()
                } else {
                    c.to_string()
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::printable;

    /// Minor 8 финального ревью скиллов: управляющие и невидимые символы экранируются,
    /// путь Windows, кириллица и эмодзи без ZWJ — как есть.
    #[test]
    fn printable_escapes_hidden_chars() {
        assert_eq!(printable("C:\\skills\\мой"), "C:\\skills\\мой");
        assert_eq!(
            printable("a\u{202E}b\u{200B}c\u{7}d\u{E0041}\u{feff}"),
            "a\\u{202e}b\\u{200b}c\\u{7}d\\u{e0041}\\u{feff}"
        );
        assert!(matches!(printable("plain"), std::borrow::Cow::Borrowed(_)));
    }
}
