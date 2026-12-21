//! Two loopback endpoints, real CLI approval, resume, metering and refusal.
mod support;
use serde_json::{Value, json};
use support::{
    fake_llama::{Fake, call_reply, llama_config, text_reply},
    process::{env_in, interrupt_id, run_id},
};

fn primary(history: &[Value]) -> axum::response::Response {
    let last = history.last().unwrap();
    if !last["tools"].to_string().contains("ask_advisor")
        || last["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "tool")
    {
        return text_reply(&["done"]);
    }
    call_reply(
        "ad1",
        "ask_advisor",
        &json!({"question":"What is two plus two?"}).to_string(),
    )
}

fn secondary(_: &[Value]) -> axum::response::Response {
    text_reply(&["Only the approved answer"])
}

fn trial(case: &str) {
    let main = Fake::start(65536, true, primary);
    let helper = Fake::start(
        65536,
        true,
        if case == "nested" {
            |_| call_reply("unexpected", "read", r#"{"path":"private.txt"}"#)
        } else {
            secondary
        },
    );
    let other = Fake::start(65536, true, secondary);
    let endpoint = if case == "self" { "local" } else { "helper" };
    let mut config = format!(
        "{}\n[[models.endpoints]]\nid='helper'\nbackend='llama_cpp'\nbase_url='{}'\n",
        llama_config(&main.base),
        helper.base
    );
    if case != "absent" {
        config.push_str(&format!("[advisor]\nendpoint='{endpoint}'\n"));
        if case != "disabled" {
            config.push_str("enabled=true\n");
        }
    }
    let env = env_in("advisor", case, &config);
    let trust = env.run(&["trust", "--project", env.project_arg()]);
    assert_eq!(trust.code(), Some(0), "{trust:?}");
    let tier = if case == "standard" {
        "standard"
    } else {
        "full"
    };
    let mode = if case == "readonly" {
        "read-only"
    } else {
        "auto"
    };
    let result = env.run_cmd(&["--mode", mode, "--tier", tier, "Private context stays here"]);
    assert!(helper.bodies().is_empty());
    assert!(other.bodies().is_empty());
    if matches!(
        case,
        "absent" | "disabled" | "self" | "standard" | "readonly"
    ) {
        assert_eq!(result.code(), Some(0), "{case} {result:?}");
        assert!(
            !main.bodies()[0]["tools"]
                .to_string()
                .contains("ask_advisor")
        );
        return;
    }
    assert_eq!(result.code(), Some(3), "{case} {result:?}");
    assert!(
        result.stderr.contains("What is two plus two?"),
        "{result:?}"
    );
    assert!(result.stderr.contains(&helper.base), "{result:?}");
    assert!(!main.bodies()[0]["tools"].to_string().contains(&helper.base));
    let choice = if case == "deny" {
        "--deny"
    } else {
        "--approve"
    };
    let approved = env.run(&[
        "answer",
        "--project",
        env.project_arg(),
        "--interrupt",
        &interrupt_id(&result),
        choice,
    ]);
    assert_eq!(approved.code(), Some(0), "{approved:?}");
    if case == "rebind" || case == "removed" {
        let changed = if case == "rebind" {
            config.replace(&helper.base, &other.base)
        } else {
            config.replace("enabled=true", "enabled=false")
        };
        std::fs::write(env.home.join("config.toml"), changed).unwrap();
    }
    let run = run_id(&result);
    let finish = env.run_cmd(&["--resume", &run.to_string()]);
    assert_eq!(finish.code(), Some(0), "{case} {finish:?}");
    let allowed = matches!(case, "approved" | "nested");
    let replies = helper.bodies();
    assert_eq!(replies.len(), usize::from(allowed), "{case} {finish:?}");
    assert!(other.bodies().is_empty());
    assert_eq!(
        main.bodies().last().unwrap()["messages"]
            .to_string()
            .contains("Only the approved answer"),
        case == "approved"
    );
    if case == "nested" {
        let response = main.bodies().last().unwrap()["messages"].to_string();
        assert!(response.contains("Advisor did not return a complete text answer."));
        assert!(!response.contains("private.txt"));
    }
    let events = env.events(run);
    let metered: Vec<_> = events
        .iter()
        .filter(|(k, p)| *k == za_protocol::EventKind::ModelUsage && p["kind"] == "advisor")
        .collect();
    assert_eq!(metered.len(), usize::from(allowed));
    if allowed {
        let body = &replies[0];
        assert!(!body.to_string().contains("Private context"));
        assert!(
            body.get("tools")
                .is_none_or(|t| t.as_array().unwrap().is_empty())
        );
        assert_eq!(
            body["messages"],
            json!([{"role":"user","content":"What is two plus two?"}])
        );
        assert_eq!(metered[0].1["endpoint"], "helper");
        assert!(metered[0].1["usage"]["input"].as_u64().unwrap() > 0);
    }
}

#[test]
fn nested_tool_call_is_rejected_but_metered() {
    trial("nested");
}

#[test]
fn explicit_consent_only_for_one_question() {
    trial("approved");
    trial("deny");
}

#[test]
fn changing_or_removing_the_profile_invalidates_consent() {
    trial("rebind");
    trial("removed");
}

#[test]
fn opt_in_full_tier_and_separate_endpoint_required() {
    for case in ["absent", "disabled", "self", "standard", "readonly"] {
        trial(case);
    }
}
