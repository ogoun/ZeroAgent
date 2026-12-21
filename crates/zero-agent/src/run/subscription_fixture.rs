//! Изолированный тест продолжения двух правок. Компилируется только для debug + test-hooks.
use super::{LoopDeps, MemoryMode, Path, RunArgs, ToolRegistry, canonical_project};

pub(super) fn bound(home: &Path, project: &Path, args: &RunArgs) -> bool {
    if !args.hooks.test_default_subscription || args.memory_mode != MemoryMode::Full {
        return false;
    }
    let Some(target) = std::env::var_os("ZA_TEST_EDIT_PROJECT") else {
        return false;
    };
    let Ok(home) = canonical_project(home) else {
        return false;
    };
    if canonical_project(Path::new(&target)).as_deref().ok() != Some(project)
        || !home.ends_with("za")
        || !project.ends_with("project")
        || home.parent() != project.parent()
    {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(project) else {
        return false;
    };
    let mut found = 0;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            return false;
        };
        if canonical_project(&entry.path()).ok().as_ref() != Some(&entry.path()) {
            return false;
        }
        match entry.file_name().to_str() {
            Some(".zeroaimemory") if meta.is_dir() => found += 1,
            Some(".zero-agent") if meta.is_dir() => {}
            Some("first.py" | "second.py") if meta.is_file() && meta.len() <= 4096 => found += 1,
            _ => return false,
        }
    }
    found == 3
}

// У памяти остаются автоматические чтение, снимки и завершение сессии.
// Модель не может запустить команду, запросить доступ или записать заметку.
pub(super) fn restrict(deps: &mut LoopDeps) {
    deps.tools = ToolRegistry::default().into();
    for cap in &mut deps.capabilities {
        cap.tools
            .retain(|t| matches!(t.spec().schema.name.as_str(), "read" | "edit"));
    }
}
