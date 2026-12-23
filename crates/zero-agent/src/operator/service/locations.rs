//! Discover systemd locations without sending raw unit or process data.
use std::collections::BTreeMap;
use za_operator::{ServiceName, ServicePaths, UnitPaths, location_key, location_path};
use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
pub(in crate::operator) async fn paths(name: ServiceName) -> Option<za_operator::Report> {
    use std::{path::Path, time::Duration};
    use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
    let systemctl = Path::new("/usr/bin/systemctl");
    let mut spec = CommandSpec::new(systemctl, systemctl.parent()?, Duration::from_secs(8));
    spec.env_mode = EnvMode::Clear;
    spec.capture_limit = 65536;
    spec.args = [
        "show","--no-pager",
        "--property=Id,LoadState,MainPID,ControlGroup,WorkingDirectory,StateDirectory,CacheDirectory,LogsDirectory,ConfigurationDirectory",
        "--"
    ].into_iter().map(Into::into).collect();
    let service = String::from(name);
    if service.ends_with(".service") {
        spec.args.push(service.into());
    } else {
        for suffix in ["", "-*", "_*", "@*"] {
            spec.args.push(format!("{service}{suffix}.service").into());
        }
    }
    let out = DirectRunner.run(spec).await.ok()?;
    if out.stdout_truncated || out.stderr_truncated || !matches!(out.exit, Exit::Code(0 | 4)) {
        return None;
    }
    tokio::task::spawn_blocking(move || {
        parse(name, &out.stdout, environment, |path| {
            Path::new(path).is_dir()
        })
        .map(za_operator::Report::ServicePaths)
    })
    .await
    .ok()?
}

// Only inspect the main process of the matching unit. Recheck membership in
// case the process exited between systemctl and the read. Never log the buffer.
#[cfg(target_os = "linux")]
fn environment(pid: u32, group: &str) -> Option<Zeroizing<Vec<u8>>> {
    use std::{fs, io::Read};
    let dir = std::path::Path::new("/proc").join(pid.to_string());
    let member = || {
        fs::read_to_string(dir.join("cgroup")).is_ok_and(|s| {
            s.lines().any(|line| {
                line.splitn(3, ':').nth(2).is_some_and(|p| {
                    p == group || p.strip_prefix(group).is_some_and(|s| s.starts_with('/'))
                })
            })
        })
    };
    if !member() {
        return None;
    }
    const MAX: usize = 256 * 1024;
    let mut buf = Zeroizing::new(Vec::new());
    fs::File::open(dir.join("environ"))
        .ok()?
        .take(MAX as u64 + 1)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() <= MAX && member()).then_some(buf)
}

fn parse(
    name: ServiceName,
    text: &str,
    env: impl Fn(u32, &str) -> Option<Zeroizing<Vec<u8>>>,
    exists: impl Fn(&str) -> bool,
) -> Option<ServicePaths> {
    let mut result = ServicePaths::default();
    let mut blocks = text
        .trim()
        .split("\n\n")
        .filter(|s| !s.is_empty())
        .peekable();
    blocks.peek()?;
    for block in blocks {
        let field = |key: &str| block.lines().find_map(|s| s.strip_prefix(key));
        match field("LoadState=")? {
            "not-found" => continue,
            "loaded" | "masked" => (),
            _ => {
                result.partial = true;
                continue;
            }
        }
        let id = field("Id=")?.strip_suffix(".service")?;
        let Ok(unit) = ServiceName::try_from(id.to_owned()) else {
            result.partial = true;
            continue;
        };
        if !name.matches_unit(unit) {
            result.partial = true;
            continue;
        }
        if result.units.iter().any(|p| p.unit == unit) {
            continue;
        }
        if result.units.len() == ServicePaths::MAX_UNITS {
            result.partial = true;
            break;
        }
        let mut directories = BTreeMap::new();
        let working = field("WorkingDirectory=").unwrap_or_default();
        let mut invalid = false;
        let mut add = |key: &str, path: &str| {
            if location_path(path) && exists(path) {
                directories.insert(key.to_string(), path.to_string());
            } else {
                invalid = true;
            }
        };
        if !working.is_empty() && working != "/" {
            add("WorkingDirectory", working);
        }
        for (field_name, root) in [
            ("StateDirectory", "/var/lib"),
            ("CacheDirectory", "/var/cache"),
            ("ConfigurationDirectory", "/etc"),
            ("LogsDirectory", "/var/log"),
        ] {
            if let Some(value) = field(&format!("{field_name}=")).filter(|s| !s.is_empty()) {
                // systemctl may print several names or a bind-mount mapping.
                if value.contains([' ', ':']) || value.starts_with('/') {
                    result.partial = true;
                } else {
                    add(field_name, &format!("{root}/{value}"));
                }
            }
        }
        let pid = field("MainPID=")?.parse::<u32>().ok()?;
        if pid > 0 {
            let group = field("ControlGroup=").unwrap_or_default();
            if let Some(bytes) = group
                .ends_with(&format!("/{id}.service"))
                .then(|| env(pid, group))
                .flatten()
            {
                for pair in bytes.split(|&v| v == 0) {
                    let Some(i) = pair.iter().position(|&b| b == b'=') else {
                        continue;
                    };
                    let Ok(key) = std::str::from_utf8(&pair[..i]) else {
                        continue;
                    };
                    if !location_key(key) || key.bytes().any(|c| c.is_ascii_lowercase()) {
                        continue;
                    }
                    if let Ok(value) = std::str::from_utf8(&pair[i + 1..]) {
                        if !value.starts_with('/') && !value.is_empty() && location_path(working) {
                            add(
                                key,
                                &format!("{working}/{}", value.strip_prefix("./").unwrap_or(value)),
                            );
                        } else {
                            add(key, value);
                        }
                    }
                }
            } else {
                result.partial = true;
            }
        }
        result.partial |= invalid;
        result.units.push(UnitPaths { unit, directories });
        if !result.fits() {
            result.units.pop();
            result.partial = true;
            break;
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn name(s: &str) -> ServiceName {
        ServiceName::try_from(s.to_owned()).unwrap()
    }

    const WEB: &str = "MainPID=55\nControlGroup=/system.slice/photos-web.service\nWorkingDirectory=/opt/photos/app\nStateDirectory=photos\nId=photos-web.service\nLoadState=loaded";
    const NONE: &str = "MainPID=0\nId=photos.service\nLoadState=not-found";
    #[test]
    fn component_services_report_existing_paths_and_never_serialize_raw_env() {
        let input = format!("{NONE}\n\n{WEB}\n\n{}", WEB.replace("-web", "-ml"));
        let paths=parse(name("photos"), &input, |_,_| {
            Some(Zeroizing::new(b"IMMICH_MEDIA_LOCATION=/mnt/photos\0MACHINE_LEARNING_CACHE_FOLDER=/opt/photos/cache\0DATA_DIR=./data\0USER_TOKEN=/never/send\0DB_PASSWORD=synthetic\0WorkingDirectory=/untrusted\0JUNK=\xff\0".to_vec()))
        }, |_| true).unwrap();
        assert_eq!(paths.units.len(), 2);
        assert!(!paths.partial);
        for unit in &paths.units {
            let dirs = &unit.directories;
            assert_eq!(dirs.len(), 5);
            assert_eq!(dirs["IMMICH_MEDIA_LOCATION"], "/mnt/photos");
            assert_eq!(dirs["MACHINE_LEARNING_CACHE_FOLDER"], "/opt/photos/cache");
            assert_eq!(dirs["WorkingDirectory"], "/opt/photos/app");
            assert_eq!(dirs["DATA_DIR"], "/opt/photos/app/data");
            assert_eq!(dirs["StateDirectory"], "/var/lib/photos");
        }
        let text = serde_json::to_string(&paths).unwrap();
        for secret in ["synthetic", "DB_PASSWORD", "TOKEN", "/never", "untrusted"] {
            assert!(!text.contains(secret));
        }
    }

    #[test]
    fn absence_is_distinct_from_incomplete_and_unrelated_services_are_not_inspected() {
        let no_env = |_: u32, _: &str| panic!("unrelated service");
        assert_eq!(
            parse(name("photos"), NONE, no_env, |_| true).unwrap(),
            ServicePaths::default()
        );
        let exact = parse(name("photos.service"), WEB, no_env, |_| true).unwrap();
        assert!(exact.partial && exact.units.is_empty());
        let denied = parse(name("photos"), WEB, |_, _| None, |_| true).unwrap();
        assert!(
            denied.partial
                && !denied.units[0]
                    .directories
                    .contains_key("IMMICH_MEDIA_LOCATION")
        );
        let stale = parse(
            name("photos"),
            &WEB.replace("slice/photos", "slice/another"),
            no_env,
            |_| true,
        )
        .unwrap();
        assert!(stale.partial);
        let invalid = parse(
            name("photos"),
            WEB,
            |_, _| {
                Some(Zeroizing::new(
                    b"DATA_DIR=/missing\0MEDIA_DIR=../outside\0".to_vec(),
                ))
            },
            |dir| dir != "/missing",
        )
        .unwrap();
        assert!(invalid.partial && invalid.units[0].directories.len() == 2);
        assert!(parse(name("photos"), "", no_env, |_| true).is_none());
    }
}
