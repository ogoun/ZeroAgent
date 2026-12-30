//! Machine-local subscription setup. Only the route type crosses back into the UI.
use super::{Connection, Network, connect, profile, tokens};
use crate::{
    config::AgentConfig,
    ui::profile::{CHATGPT_MODELS, CHATGPT_ROUTE},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, sync::Arc};
use za_llm::{
    EndpointId, Secret, SecretSource,
    config::{EndpointConfig, ModelsConfig},
};
use za_secrets::MaskCell;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    revision: String,
    proxy: Option<String>,
}

fn protect(bytes: &[u8], save: bool) -> Result<Vec<u8>, ()> {
    #[cfg(windows)]
    {
        crate::ui::profile::protect(bytes, save)
    }
    #[cfg(not(windows))]
    {
        let _ = save;
        Ok(bytes.to_vec())
    } // ProfileFile writes privately with mode 0600.
}
fn read(bytes: Option<&[u8]>) -> Result<Option<Route>, ()> {
    bytes
        .map(|b| serde_json::from_slice(&protect(b, false)?).map_err(|_| ()))
        .transpose()
}
fn custom(url: &str) -> Result<Network, ()> {
    if url.len() > 2048
        || !url.starts_with("http://")
        || url.contains(['\\', '\'', '"'])
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(());
    }
    Network::parse(&format!("HTTPS_PROXY={url}")).map_err(|_| ())
}
fn resolve(route: Option<&Route>) -> Result<Network, ()> {
    match route {
        None => Network::inherited().map_err(|_| ()),
        Some(Route { proxy: None, .. }) => Ok(Network {
            https: String::new(),
            http: String::new(),
        }),
        Some(Route {
            proxy: Some(url), ..
        }) => custom(url),
    }
}
pub(super) fn network(home: &Path) -> Result<Network, ()> {
    resolve(read(CHATGPT_ROUTE.read(home)?.as_deref())?.as_ref())
}

pub(crate) fn status(home: &Path) -> Result<Value, &'static str> {
    let bytes = CHATGPT_ROUTE.read(home).map_err(|_| "storage")?;
    let route = read(bytes.as_deref()).map_err(|_| "storage")?;
    let kind = match &route {
        None => "codex",
        Some(r) if r.proxy.is_some() => "custom",
        Some(_) => "direct",
    };
    Ok(json!({
        "route":kind,"revision":route.as_ref().map_or("",|r|&r.revision),
        "ready":resolve(route.as_ref()).is_ok(),
        "platform":std::env::consts::OS,
        "signed":profile(home,false).and_then(|d|tokens(&d)).is_ok(),
        "codex":Network::executable("codex").is_some(),"zam":Network::executable("zam").is_some()
    }))
}

pub(crate) fn save(
    home: &Path,
    revision: &str,
    kind: &str,
    url: &str,
) -> Result<Value, &'static str> {
    let old = CHATGPT_ROUTE.read(home).map_err(|_| "storage")?;
    if read(old.as_deref())
        .map_err(|_| "storage")?
        .as_ref()
        .map_or("", |r| &r.revision)
        != revision
    {
        return Err("stale");
    }
    let route = match kind {
        "codex" if url.is_empty() => None,
        "direct" if url.is_empty() => Some(None),
        "custom" => Some(Some(url.to_owned())),
        _ => return Err("proxy"),
    }
    .map(|proxy| Route {
        revision: uuid::Uuid::now_v7().to_string(),
        proxy,
    });
    resolve(route.as_ref()).map_err(|_| if kind == "codex" { "env" } else { "proxy" })?;
    let bytes = route
        .map(|r| protect(&serde_json::to_vec(&r).map_err(|_| ())?, true))
        .transpose()
        .map_err(|_| "storage")?;
    CHATGPT_ROUTE
        .replace(home, old.as_deref(), bytes.as_deref())
        .map_err(|_| "storage")?;
    status(home)
}

type Aliases = BTreeMap<String, String>;
fn endpoint(id: &str, slug: &str) -> Result<EndpointConfig, &'static str> {
    if id.to_ascii_lowercase().contains("zam_")
        || id.eq_ignore_ascii_case("local")
        || slug.is_empty()
        || slug.len() > 64
        || !slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("alias");
    }
    let ep = serde_json::from_value(
        json!({"id":id,"model":slug,"backend":"codex_subscription","max_parallel":1}),
    )
    .map_err(|_| "alias")?;
    let mut group = ModelsConfig::default();
    group.endpoints.push(ep);
    group.validate().map_err(|_| "alias")?;
    group.endpoints.pop().ok_or("alias")
}
fn aliases(bytes: Option<&[u8]>) -> Result<Aliases, ()> {
    bytes
        .map(serde_json::from_slice)
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|_| ())
}

/// TOML and runtime endpoints always win. An unreadable sidecar cannot disable local work.
pub(crate) fn merge(home: &Path, cfg: &mut AgentConfig) {
    let Ok(items) = CHATGPT_MODELS
        .read(home)
        .and_then(|b| aliases(b.as_deref()))
    else {
        return;
    };
    for (id, slug) in items {
        if let Ok(ep) = endpoint(&id, &slug) {
            let models = cfg.models.get_or_insert_default();
            if !models
                .endpoints
                .iter()
                .any(|e| e.id.0.eq_ignore_ascii_case(&id))
            {
                models.endpoints.push(ep);
            }
        }
    }
}

pub(crate) fn add(home: &Path, id: &str, slug: &str) -> Result<Value, &'static str> {
    let ep = endpoint(id, slug)?;
    let old = CHATGPT_MODELS.read(home).map_err(|_| "storage")?;
    let mut items = aliases(old.as_deref()).map_err(|_| "storage")?;
    let mut cfg = crate::interactive::config(home).map_err(|_| "storage")?;
    let models = cfg.models.get_or_insert_default();
    if models
        .endpoints
        .iter()
        .any(|e| e.id.0.eq_ignore_ascii_case(id))
        || items.contains_key(id)
    {
        return Err("exists");
    }
    models.endpoints.push(ep);
    models.validate().map_err(|_| "alias")?;
    items.insert(id.to_owned(), slug.to_owned());
    let bytes = serde_json::to_vec(&items).map_err(|_| "storage")?;
    CHATGPT_MODELS
        .replace(home, old.as_deref(), Some(&bytes))
        .map_err(|_| "storage")?;
    Ok(json!({"id":id}))
}

impl SecretSource for Connection {
    fn subscription_refresh(&self, id: &EndpointId) -> Option<Arc<dyn za_llm::http::CodexRefresh>> {
        self.refresh(id)
    }
    fn subscription(&self, id: &EndpointId) -> Option<za_llm::http::CodexSession> {
        self.session(id)
    }
    fn get(&self, _: &str) -> Option<Secret> {
        None
    }
}

pub(crate) async fn catalog(home: &Path) -> Result<Vec<String>, &'static str> {
    let ep = endpoint("catalog", "catalog")?;
    let source = connect(home, &ep.id, &Arc::new(MaskCell::default()))
        .await
        .map_err(|_| "connect")?;
    let models = za_llm::probe::subscription_models(&ep, &source)
        .await
        .map_err(|e| {
            if e == za_llm::ErrorClass::Auth {
                "auth"
            } else {
                "catalog"
            }
        })?;
    if models.is_empty() {
        return Err("empty");
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> std::path::PathBuf {
        crate::test_unique_dir::unique_dir_in(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/zero-agent-unit"),
            "sub-setup",
        )
    }
    #[test]
    fn proxy_is_explicit_private_and_revision_checked() {
        let home = root();
        for bad in [
            "https://example.invalid",
            "http://host/path",
            "http://host?key",
            "http://host\nHTTP_PROXY=http://other",
            "http://host #",
        ] {
            assert_eq!(save(&home, "", "custom", bad).unwrap_err(), "proxy");
        }
        let url = [
            "http://",
            "example",
            ":",
            "fixture",
            "@example.invalid:1000",
        ]
        .concat();
        let state = save(&home, "", "custom", &url).unwrap();
        assert_eq!(state["route"], "custom");
        assert!(!state.to_string().contains("fixture"));
        assert!(
            !status(&home)
                .unwrap()
                .to_string()
                .contains("example.invalid")
        );
        let net = network(&home).unwrap();
        assert_eq!((net.http, net.https), (url.clone(), url));
        #[cfg(windows)]
        assert!(
            !String::from_utf8_lossy(&CHATGPT_ROUTE.read(&home).unwrap().unwrap())
                .contains("fixture")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(CHATGPT_ROUTE.path(&home))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o077,
                0
            );
        }
        assert_eq!(save(&home, "", "direct", "").unwrap_err(), "stale");
        save(&home, state["revision"].as_str().unwrap(), "direct", "").unwrap();
        let net = network(&home).unwrap();
        assert!(net.https.is_empty() && net.http.is_empty());
        std::fs::write(CHATGPT_ROUTE.path(&home), b"broken").unwrap();
        assert!(network(&home).is_err());
        std::fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn profiles_survive_restart_and_cannot_replace_config_or_change_default() {
        let home = root();
        for id in ["local", "/model", "zam_hidden", "x y", ""] {
            assert!(add(&home, id, "fixture").is_err());
        }
        add(&home, "account", "fixture").unwrap();
        assert_eq!(add(&home, "Account", "other").unwrap_err(), "exists");
        let mut cfg =
            crate::config::load_config_with(&home, Some("http://localhost:9000")).unwrap();
        merge(&home, &mut cfg);
        let models = cfg.models.unwrap();
        assert_eq!(models.endpoints.len(), 2);
        assert_eq!(
            models.endpoints[1].backend,
            za_llm::BackendKind::CodexSubscription
        );
        assert_eq!(models.endpoints[1].model.as_deref(), Some("fixture"));
        assert_eq!(models.default.unwrap().0, "local");
        let toml = "[[models.endpoints]]\nid='account'\nbackend='llama_cpp'\nbase_url='http://localhost:9001'\n";
        std::fs::write(home.join("config.toml"), toml).unwrap();
        let configured = crate::config::load_config_with(&home, None)
            .unwrap()
            .models
            .unwrap();
        assert_eq!(configured.endpoints.len(), 1);
        assert_eq!(
            configured.endpoints[0].backend,
            za_llm::BackendKind::LlamaCpp
        );
        std::fs::remove_dir_all(home).unwrap();
    }
}
