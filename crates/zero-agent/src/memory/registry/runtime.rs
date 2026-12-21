//! Run a reconstructed template under ZA_HOME, never a project executable.
//! Materialized project copies are immutable inputs to a byte comparison only.
use super::{BAD, EXAMPLE, LOCK, Result, RunError, Tool, parse_input, sync};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use za_core::paths;
use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};

const UV: RunError = RunError::Recall(
    "проверьте uv и локальный Python 3.12–3.14 вне проекта. Загрузка и установка из сети отключены",
);
const CUTOFF: &str = "2026-11-06T00:00:00Z";
const LOCK_ARGS: &[&str] = &["lock", "--script", "main.py", "--exclude-newer", CUTOFF];
const RUN_ARGS: &[&str] = &[
    "run",
    "--locked",
    "--exclude-newer",
    CUTOFF,
    "--script",
    "main.py",
];

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        // No project files and no user-controlled directory components.
        if sync::plain(&self.0, true) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn save(dir: &Path, file: &str, content: &str) -> Result<()> {
    let path = dir.join(file);
    match fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
    {
        Ok(mut f) => f.write_all(content.as_bytes())?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    check(&path, content)
}

fn check(path: &Path, content: &str) -> Result<()> {
    if !sync::plain(path, false)
        || fs::metadata(path)?.len() != content.len() as u64
        || fs::read(path)? != content.as_bytes()
    {
        return Err(BAD);
    }
    Ok(())
}

struct Python {
    dir: Scratch,
    exe: PathBuf,
    path: std::ffi::OsString,
}

impl Python {
    fn prepare(home: &Path, project: &Path) -> Result<Self> {
        let (exe, path) = sync::outside_program(
            project,
            env::var_os("PATH").unwrap_or_default(),
            "uv",
            false,
            "нужен uv в PATH вне проекта",
        )?;
        let root = paths::private_home_dir(home, "utility-runtime")?;
        let tmp = root.join(za_protocol::RunId::new().to_string());
        fs::create_dir(&tmp)?;
        Ok(Self {
            dir: Scratch(tmp),
            exe,
            path,
        })
    }
    async fn call(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<String> {
        let dir = &self.dir.0;
        let mut spec = CommandSpec::new(&self.exe, dir, Duration::from_secs(30));
        spec.env_mode = EnvMode::Clear;
        spec.capture_limit = 1024 * 1024;
        spec.tmp_dir = Some(dir.to_owned());
        spec.stdin = input;
        spec.env_set = vec![
            ("PATH".into(), self.path.clone()),
            (
                crate::home::user_home_var().into(),
                dir.as_os_str().to_owned(),
            ),
            ("UV_NO_PYTHON_DOWNLOADS".into(), "1".into()),
            ("UV_CACHE_DIR".into(), dir.join("cache").into_os_string()),
            ("PYTHONNOUSERSITE".into(), "1".into()),
        ];
        spec.args = ["--no-config", "--offline"]
            .iter()
            .chain(args)
            .map(Into::into)
            .collect();
        let out = DirectRunner.run(spec).await.map_err(|_| UV)?;
        if out.exit != Exit::Code(0) || out.stdout_truncated || out.stderr_truncated {
            return Err(UV);
        }
        Ok(out.stdout)
    }
    async fn run(&self, tool: &Tool, input: Vec<String>) -> Result<String> {
        check(&self.dir.0.join("main.py"), &tool.source())?;
        check(&self.dir.0.join("main.py.lock"), LOCK)?;
        let bytes = serde_json::to_vec(&input).map_err(|_| BAD)?;
        if bytes.len() > 65536 {
            return Err(super::INPUT);
        }
        let output = self.call(RUN_ARGS, Some(bytes)).await?;
        let rows: Vec<String> = serde_json::from_str(&output).map_err(|_| BAD)?;
        if rows != tool.reference(input) {
            return Err(BAD);
        }
        // Keep escaped control characters and never interpret terminal markup.
        let visible = serde_json::to_string(&rows).map_err(|_| BAD)?;
        let visible = za_core::text::clean_invisible(&visible, za_core::text::Clean::Untrusted).0;
        let mask =
            za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
        Ok(mask.mask(&visible).into_owned())
    }
}

pub(super) async fn verify(
    home: &Path,
    project: &Path,
    tool: &Tool,
    input: Option<Vec<String>>,
) -> Result<String> {
    if !(cfg!(target_arch = "x86_64") && cfg!(any(windows, target_os = "linux"))) {
        return Err(RunError::Recall(
            "утилита рассчитана на Windows или Linux x64",
        ));
    }
    let python = Python::prepare(home, project)?;
    let source = tool.source();
    save(&python.dir.0, "main.py", &source)?;
    python.call(LOCK_ARGS, None).await?;
    check(&python.dir.0.join("main.py.lock"), LOCK)?;
    for case in [parse_input(EXAMPLE)?, Vec::new()] {
        python.run(tool, case).await?;
    }
    let copy = paths::work_dir(project, &format!("tools/{}@{}", tool.name, tool.version()))?;
    save(&copy, "main.py", &source)?;
    save(&copy, "main.py.lock", LOCK)?;
    let entry = tool.entry();
    save(
        &copy,
        "examples.json",
        &entry["data"]["examples"].to_string(),
    )?;
    save(&copy, "contract.json", &entry["data"]["tool"].to_string())?;
    match input {
        Some(rows) => python.run(tool, rows).await,
        None => Ok(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::Step;
    use super::*;
    #[test]
    fn rejects_preexisting_changed_materialization() {
        let tmp = Scratch(std::env::temp_dir().join(za_protocol::RunId::new().to_string()));
        fs::create_dir(&tmp.0).unwrap();
        save(&tmp.0, "main.py", "original").unwrap();
        assert!(save(&tmp.0, "main.py", "tampered").is_err());
        assert_eq!(
            fs::read_to_string(tmp.0.join("main.py")).unwrap(),
            "original"
        );
    }

    #[tokio::test]
    #[ignore = "requires local uv and Python"]
    async fn offline_script_is_verified_and_reusable() {
        let root = Scratch(std::env::temp_dir().join(za_protocol::RunId::new().to_string()));
        fs::create_dir(&root.0).unwrap();
        let home = root.0.join("home");
        fs::create_dir(&home).unwrap();
        let tool = Tool::new(
            "sanitize",
            vec![Step::Trim, Step::Nonempty, Step::Sort, Step::Unique],
            "2026-12-19",
        )
        .unwrap();
        for project in ["first", "second"] {
            let project = root.0.join(project);
            fs::create_dir(&project).unwrap();
            let raw = vec![" b ".into(), "a".into(), "b".into(), String::new()];
            let result = verify(&home, &project, &tool, Some(raw)).await.unwrap();
            assert_eq!(result, r#"["a","b"]"#);
            let dir = project.join(".zero-agent/work/tools/sanitize@1.0.0");
            check(&dir.join("main.py"), &tool.source()).unwrap();
            assert!(dir.join("contract.json").is_file());
        }
    }
}
