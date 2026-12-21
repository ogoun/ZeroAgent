//! MDL-014, SKL-004. Two loopback servers, real CLI, no external traffic.
mod support;
use serde_json::Value;
use support::{
    fake_llama::{Fake, call_reply, llama_config, text_reply},
    process::{env_in, run_id},
};

fn classifier(history: &[Value]) -> axum::response::Response {
    let request = history.last().unwrap();
    let data: Value =
        serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
    let task = data["task"].as_str().unwrap();
    if task.contains("invalid") {
        return text_reply(&["1. additional text"]);
    }
    if task.contains("unknown") {
        return text_reply(&["99"]);
    }
    if task.contains("nested") {
        return call_reply("extra", "read", r#"{"path":"private.txt"}"#);
    }
    let i = data["choices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r[1] == "deploy-notes")
        .unwrap()[0]
        .to_string();
    text_reply(&[&i])
}

fn trial(case: &str) -> Value {
    let main = Fake::start(32768, true, |_| text_reply(&["done"]));
    let helper = Fake::start(32768, true, classifier);
    let mut config = llama_config(&main.base);
    if case != "default" {
        let url = if matches!(case, "same" | "alias") {
            &main.base
        } else {
            &helper.base
        };
        if case == "alias" {
            config = config.replace(&main.base, &main.base.replace("127.0.0.1", "localhost"));
        }
        let enabled = case != "off";
        config.push_str(&format!("\n[[models.endpoints]]\nid='helper'\nbackend='llama_cpp'\nbase_url='{url}'\n[skill_router]\nendpoint='helper'\nenabled={enabled}\n"));
    }
    let env = env_in("skill-router", case, &config);
    let dir = env.project.join(".agents/skills/deploy-notes");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SKILL.md"),"---\nname: deploy-notes\ndescription: Use when releasing the zebra billing service to staging.\n---\nPrivate skill body\n").unwrap();
    std::fs::write(
        env.project.join("AGENTS.md"),
        "Private project instructions",
    )
    .unwrap();
    if case != "untrusted" {
        let trust = env.run(&["trust", "--project", env.project_arg()]);
        assert_eq!(trust.code(), Some(0), "{trust:?}");
    }
    let task = match case {
        "lexical" => "prepare zebra billing",
        "explicit" => "/deploy-notes prepare",
        "invalid" => "invalid fixture message one",
        "unknown" => "unknown fixture message two",
        "nested" => "nested fixture message three",
        _ => "Составь чек-лист выпуска платёжной системы на тестовый стенд",
    };
    let tier = if case == "standard" {
        "standard"
    } else {
        "small"
    };
    let mut args = vec!["--tier", tier];
    if case == "budget" {
        args.extend(["--max-steps", "5"])
    }
    args.push(task);
    let o = env.run_cmd(&args);
    assert_eq!(o.code(), Some(0), "{case} {o:?}");
    let called = matches!(case, "approved" | "invalid" | "unknown" | "nested");
    let received = helper.bodies();
    assert_eq!(received.len(), usize::from(called), "{case} {o:?}");
    if called {
        let b = &received[0];
        assert!(!b.to_string().contains("Private"));
        assert!(b["tools"].is_null() || b["tools"].as_array().unwrap().is_empty());
        assert_eq!(b["messages"].as_array().unwrap().len(), 2);
        assert_eq!(b["messages"][0]["role"], "system");
        assert!(
            b["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("Return only")
        );
        assert_eq!(b["messages"][1]["role"], "user");
        assert!(b["messages"][1]["content"].as_str().unwrap().contains(task));
    }
    let events = env.events(run_id(&o));
    let rows: Vec<_> = events
        .iter()
        .filter(|(k, p)| *k == za_protocol::EventKind::ModelUsage && p["kind"] == "skill_router")
        .collect();
    assert_eq!(rows.len(), usize::from(called));
    if called {
        assert!(rows[0].1["usage"]["input"].as_u64().unwrap() > 0);
        assert!(!rows[0].1.to_string().contains(task));
    }
    assert_eq!(main.bodies().len(), 1);
    let mut body = main.bodies().remove(0);
    let user = body["messages"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|m| m["role"] == "user")
        .unwrap();
    let content = user["content"].as_str().unwrap();
    assert_eq!(
        content.contains("<skill_card name=\"deploy-notes\">"),
        matches!(case, "approved" | "lexical"),
        "{case} {content}"
    );
    // A card can include the first few lines of a short skill in the primary prompt.
    assert_eq!(content.contains("<skill_content"), case == "explicit");
    assert!(!content.contains("private.txt"));
    user["content"] = Value::Null;
    body
}

#[test]
fn card_without_changes_to_primary_tools_or_system_prompt() {
    let on = trial("approved");
    let off = trial("default");
    assert_eq!(on["tools"], off["tools"]);
    assert_eq!(on["messages"][0]["role"], "system");
    assert_eq!(on["messages"][0]["content"], off["messages"][0]["content"]);
}

#[test]
fn no_extra_request_on_a_direct_match_or_without_eligibility() {
    for case in [
        "off",
        "same",
        "alias",
        "standard",
        "lexical",
        "explicit",
        "budget",
        "untrusted",
    ] {
        trial(case);
    }
}

#[test]
fn output_is_not_forwarded_or_executed() {
    for case in ["invalid", "unknown", "nested"] {
        trial(case);
    }
}

#[test]
fn endpoints_are_validated_before_the_run() {
    let server = Fake::start(32768, true, |_| text_reply(&["done"]));
    for (n, url) in [
        "http://192.0.2.1:8080",
        "http://127.0.0.1:8080/private",
        "http://example.invalid:8000",
        "http://127.0.0.1:8080?who=x",
    ]
    .iter()
    .enumerate()
    {
        let config = format!(
            "{}\n[[models.endpoints]]\nid='helper'\nbackend='llama_cpp'\nbase_url='{url}'\n[skill_router]\nendpoint='helper'\nenabled=true\n",
            llama_config(&server.base)
        );
        let env = env_in("skill-router", &format!("disallowed-{n}"), &config);
        let out = env.run_cmd(&["--tier", "small", "sample"]);
        assert_ne!(out.code(), Some(0), "{out:?}");
        let expected = if url.contains('?') {
            "models.endpoints[helper].base_url"
        } else {
            "skill_router.endpoint"
        };
        assert!(out.stderr.contains(expected), "{out:?}");
    }
    assert!(server.bodies().is_empty());
}
