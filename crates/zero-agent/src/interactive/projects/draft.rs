//! До подтверждения черновик существует только в текущем диалоге.
use std::io::Write;
use std::path::Path;

use super::{Access, Dialog, Result, Roots, confirm, copy, form_line, home, name, paths, plain};
use crate::schedule;

pub(in crate::interactive) struct Draft {
    pub(super) name: String,
    readme: bool,
    memory: bool,
    job: Option<schedule::Add>,
    defaults: Option<(super::RunMode, Option<String>)>,
}

impl Draft {
    pub(super) fn configured(
        name: String,
        readme: bool,
        memory: bool,
        mode: super::RunMode,
        model: Option<String>,
    ) -> Self {
        Self {
            name,
            readme,
            memory,
            job: None,
            defaults: Some((mode, model)),
        }
    }
    pub(super) fn prepare(path: &Path, here: bool) -> Result<Option<Self>> {
        let present = |file: &str| -> std::io::Result<bool> {
            if !here {
                return Ok(false);
            }
            match path.join(file).symlink_metadata() {
                Ok(_) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e),
            }
        };
        let has_readme = present("README.md")?;
        let bound = present(crate::memory::SOLUTION_FILE)?;
        if here {
            notice!(
                "Set up this folder  {}\nExisting files will be kept.",
                "Настройка текущей папки  {}\nСуществующие файлы сохранятся.",
                plain(&path.to_string_lossy())
            );
        }
        let Some(label) = form_line(&message!(
            "Project name [{}] > ",
            "Название проекта [{}] > ",
            plain(name(path))
        ))?
        else {
            return Ok(None);
        };
        if label == "/exit" {
            return Ok(None);
        }
        let name = if label.is_empty() {
            name(path).to_owned()
        } else {
            label
        };
        let mask =
            za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
        if name.is_empty()
            || name.chars().count() > 120
            || name.chars().any(char::is_control)
            || mask.mask(&name).as_ref() != name
        {
            return Err(copy(
                "Enter a single line of up to 120 characters. Leave out secrets.",
                "Введите название без секретов одной строкой до 120 символов.",
            )
            .into());
        }
        let Some(readme) = (if has_readme {
            Some(false)
        } else {
            confirm(copy(
                "Add a README.md with the project name?",
                "Добавить README.md с названием проекта?",
            ))?
        }) else {
            return Ok(None);
        };
        let Some(memory) = (if bound {
            Some(false)
        } else {
            confirm(copy(
                "Plan to create a ZeroAIMemory solution with this name?",
                "Запланировать создание решения ZeroAIMemory с этим именем?",
            ))?
        }) else {
            return Ok(None);
        };
        let Some(scheduled) = confirm(copy(
            "Prepare a scheduled job?",
            "Подготовить задание по расписанию?",
        ))?
        else {
            return Ok(None);
        };
        let job = if scheduled {
            let Some(job) = schedule::prompt_add(None, false)? else {
                return Ok(None);
            };
            Some(job)
        } else {
            None
        };
        let summary = job.as_ref().map(schedule::Add::summary).transpose()?;
        notice!(
            "Project draft\nName  {name}\nFolder  {}\nContents  {}\nHost  this computer\nZeroAIMemory  {}\nJob  {}",
            "Черновик проекта\nНазвание  {name}\nКаталог  {}\nОснова  {}\nУзел  этот компьютер\nZeroAIMemory  {}\nЗадание  {}",
            plain(&path.to_string_lossy()),
            if readme {
                copy("README.md with the project name", "README.md с названием")
            } else if here {
                copy("keep existing files", "сохранить существующие файлы")
            } else {
                copy("empty folder", "пустая папка")
            },
            if memory {
                copy(
                    "new solution named after the project",
                    "новое решение с именем проекта",
                )
            } else if bound {
                copy("keep the existing binding", "сохранить текущую привязку")
            } else {
                copy("off", "выключена")
            },
            summary.as_deref().unwrap_or(copy("none", "нет")),
        );
        if memory || scheduled {
            notice!(
                "Confirm folder trust and each selected service separately.",
                "Отдельно подтвердите доверие к папке и подключение выбранных служб."
            );
        }
        Ok(Some(Self {
            name,
            readme,
            memory,
            job,
            defaults: None,
        }))
    }

    pub(super) fn write_basis(&self, home: &Path, path: &Path) -> Result<()> {
        if self.readme {
            let roots = home::with_user_home(Roots::canonical(path, home)?).map_err(|_| {
                copy(
                    "Could not determine the home directory boundaries.",
                    "Не удалось установить границы домашней папки.",
                )
            })?;
            let lex = paths::classify(&roots.project, "README.md")?;
            let target = paths::resolve(&roots, &lex, Access::Write)?;
            if target.protected || target.path != path.join("README.md") {
                return Err(copy(
                    "The path to README.md has changed.",
                    "Путь к README.md изменился.",
                )
                .into());
            }
            let mut file = paths::create_new_checked(&target)?;
            // Заголовок остаётся текстом даже при разметке в названии проекта.
            let escaped = self.name.chars().fold(String::new(), |mut acc, c| {
                if c.is_ascii_punctuation() {
                    acc.push('\\');
                }
                acc.push(c);
                acc
            });
            writeln!(file, "# {escaped}")?;
            file.sync_all()?;
        }
        Ok(())
    }

    pub(in crate::interactive) async fn setup(self, home: &Path, path: &Path) -> Result<()> {
        use super::super::{
            AuditNew, MemoryMode, audit_action, config, preferences, request_memory, run,
            trust_check,
        };
        let configured = self.defaults.is_some();
        let (mode, model) = self.defaults.unwrap_or_default();
        if let Some(id) = model {
            preferences::remember_model(home, path, &config(home)?, Some(&id)).await;
        }
        if !self.memory && self.job.is_none() && mode == super::RunMode::Ask {
            return Ok(());
        }
        let mut dialog = Dialog::default();
        if super::super::trust(home, path, true, &mut dialog.history).await? != Some(true) {
            notice!(
                "No solution or schedule was created.",
                "Решение и расписание не созданы."
            );
            return Ok(());
        }
        if mode != super::RunMode::Ask {
            let store = run::open_existing(home, path).await?;
            if !trust_check(&store, path).await?.trusted {
                return Err("Project trust changed".into());
            }
            store
                .append_audit(AuditNew {
                    actor: "user".into(),
                    action: audit_action::TERMINAL_MODE.into(),
                    target: run::display_path(path),
                    payload: serde_json::json!({"mode":mode}),
                })
                .await?;
        }
        if self.memory && configured {
            crate::memory::init(home, path, Some(self.name)).await?;
            let mut active = MemoryMode::Off;
            request_memory(
                home,
                path,
                MemoryMode::Full,
                &mut active,
                &mut dialog.history,
                false,
            )
            .await?;
        } else if self.memory {
            let Some(yes) = confirm(&message!(
                "Create the ZeroAIMemory solution “{}” and write .zeroaimemory/solution.toml?",
                "Создать решение ZeroAIMemory «{}» и записать .zeroaimemory/solution.toml?",
                self.name
            ))?
            else {
                return Ok(());
            };
            if yes && let Err(e) = crate::memory::init(home, path, Some(self.name)).await {
                notice!(
                    "Could not create the solution. {e}",
                    "Не удалось создать решение. {e}"
                );
            }
        }
        if let Some(job) = self.job {
            schedule::add(home, path, job).await?;
        }
        Ok(())
    }
}
