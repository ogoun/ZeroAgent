//! Сборка запроса (задача 9): замороженный префикс (блоки 1–5, CTX-003, CTX-005),
//! первое сообщение (блок 6, D24), запрос хода (D7, MDL-022), лимит `AGENTS.md` (D22).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use za_agent::{
    CAPABILITY_LIMIT, Conversation, ENV_LIMIT, EnvInfo, FrozenPrefix, PrefixError, RunSetup,
    TurnOptions, WorkMode, approx_tokens, build_request, env_in_role_limit, first_message,
    mode_overlay, reasoning_for, render_env, request_hash, role_core, role_limit,
};
use za_core::Capability;
use za_llm::{
    ChatRequest, Effort, EndpointId, Message, Part, ReasoningMode, Role, ToolCall, ToolSchema,
};
use za_protocol::{Priority, RunMode, RunRole, Tier};

fn setup(role: RunRole, tier: Tier, work_mode: Option<WorkMode>) -> RunSetup {
    RunSetup {
        task_node_scope: None,
        role,
        tier,
        work_mode,
        run_mode: RunMode::Ask,
        endpoint: EndpointId("local".into()),
        n_ctx: 8192,
        reasoning: reasoning_for(tier),
        priority: Priority::Top,
        max_wait: None,
        project_id: "proj-1".into(),
        project_dir: PathBuf::from("H:/p"),
        context: za_agent::ContextConfig::default(),
    }
}

fn tool(name: &str) -> ToolSchema {
    ToolSchema {
        name: name.into(),
        description: format!("tool {name}"),
        parameters: json!({"type": "object", "properties": {}}),
    }
}

fn env() -> EnvInfo {
    EnvInfo {
        os: "windows".into(),
        shell: "powershell".into(),
        project_dir: "H:/p".into(),
        date: "2026-11-09".into(),
        tier: Tier::Small,
        n_ctx: 8192,
        budget: "-".into(),
        branch: "main".into(),
    }
}

/// `freeze` с заведомо различными именами инструментов.
fn freeze(
    s: &RunSetup,
    tools: &[ToolSchema],
    caps: &[Capability],
    agents_md: Option<&str>,
) -> FrozenPrefix {
    za_agent::freeze(s, tools, caps, agents_md).unwrap()
}

#[test]
fn large_goals_do_not_require_unlisted_delegation_tools() {
    let tools = [tool("read"), tool("edit"), tool("plan_update")];
    for tier in [Tier::Small, Tier::Standard, Tier::Full] {
        let s = setup(RunRole::Top, tier, Some(WorkMode::Coder));
        for project in [None, Some("project rules")] {
            let f = freeze(&s, &tools, &[], project);
            assert!(!f.system.contains("assign_orchestrator"), "{tier:?}");
            assert!(!f.system.contains("control_child"), "{tier:?}");
            assert!(f.system.contains("Work directly"), "{tier:?}");
            assert!(f.system.contains("required independent checks"), "{tier:?}");
            if project.is_some() {
                assert!(f.system.contains("project rules"));
            }
        }
    }
}

#[test]
fn operator_chat_separates_node_paths_from_controller_files() {
    for tier in [Tier::Small, Tier::Standard, Tier::Full] {
        let s = setup(RunRole::Top, tier, Some(WorkMode::Operator));
        let node = freeze(&s, &[tool("operator_task")], &[], None);
        assert!(
            node.system
                .starts_with(include_str!("../prompts/top_operator.txt"))
        );
        assert!(node.system.contains("Operator account"));
        assert!(!node.system.contains("request_grant"));
        assert!(!node.system.contains("<grants>"));
        let mixed = freeze(
            &s,
            &[tool("operator_task"), tool("read")],
            &[],
            Some("project rules"),
        );
        assert!(mixed.system.contains("Check project root in <env>"));
        assert!(
            mixed
                .system
                .contains("Read or write outside it only within <grants>")
        );
        assert!(mixed.system.contains("request_grant"));
        assert!(mixed.system.contains("project rules"));
        assert_ne!(mixed.prefix_hash, node.prefix_hash);
    }
}

#[test]
fn tool_reference_is_frozen_but_not_in_model_prefix() {
    let mut s = setup(RunRole::Top, Tier::Standard, None);
    s.n_ctx = 32768;
    let mut tools: Vec<_> = (0..9).map(|i| tool(&format!("doc_{i}"))).collect();
    let mut read = tool("read");
    read.parameters["properties"]["key"] = json!({"type":"string","description":"only in help"});
    tools.push(read);
    let ordinary = freeze(&s, &tools, &[], None);
    assert!(ordinary.tool_docs.is_empty());
    s.context.tool_search = true;
    tools.push(za_agent::tool_search_tool().spec().schema.clone());
    let prefix = freeze(&s, &tools, &[], None);
    assert_eq!(prefix.tool_docs, ordinary.tools);
    assert_eq!(prefix.tools.len(), tools.len());
    assert_ne!(prefix.prefix_hash, ordinary.prefix_hash);
    let saved = serde_json::to_value(&prefix).unwrap();
    let restored: FrozenPrefix = serde_json::from_value(saved).unwrap();
    assert_eq!(restored, prefix);
    let req = build_request(
        &restored,
        &s,
        &Conversation::default(),
        &TurnOptions::default(),
    );
    assert!(
        !serde_json::to_string(&req)
            .unwrap()
            .contains("only in help")
    );
    s.n_ctx = 16384;
    let small = freeze(&s, &tools, &[], None);
    assert_eq!(small.tools, ordinary.tools);
    assert!(small.tool_docs.is_empty());
}

const MODES: [Option<WorkMode>; 5] = [
    None,
    Some(WorkMode::Coder),
    Some(WorkMode::Researcher),
    Some(WorkMode::Operator),
    Some(WorkMode::Writer),
];

/// Сильный инвариант лимита роли (решение контроллера): оценка фиксированных текстов
/// (Core и overlay, если он в лимите роли — у всех, кроме top small; `approx_tokens`,
/// как в рантайме) + байты всего переменного текста system (инструкции capability,
/// `AGENTS.md`, их разделители) + резерв `<env>` ≤ `role_limit`. Если фиксированные
/// тексты уже не оставляют места, переменного текста нет вовсе.
fn assert_within_role_limit(s: &RunSetup, f: &FrozenPrefix) {
    let overlay = s.work_mode.map(mode_overlay).unwrap_or_default();
    let project_core = include_str!("../prompts/top_project.txt");
    let small_project = f.system.starts_with(project_core);
    let core = if small_project {
        assert_eq!((s.role, s.tier), (RunRole::Top, Tier::Small));
        project_core
    } else {
        role_core(s.role)
    };
    let fixed_text = if overlay.is_empty() {
        core.to_string()
    } else {
        format!("{core}\n\n{overlay}")
    };
    // Переменный текст стоит между Core и overlay (блок 2) и после overlay (блок 5).
    let variable = f.system.len() - fixed_text.len();
    let counted = if s.role == RunRole::Top && s.tier == Tier::Small {
        core.to_string()
    } else {
        fixed_text
    };
    let reserve = if env_in_role_limit(s.role, s.tier) {
        ENV_LIMIT
    } else {
        0
    };
    let limit = role_limit(s.role, s.tier);
    let fixed = if small_project {
        400
    } else {
        approx_tokens(&counted)
    } + reserve;
    if fixed >= limit {
        assert_eq!(variable, 0, "{:?}/{:?}/{:?}", s.role, s.tier, s.work_mode);
    } else {
        assert!(
            fixed + variable as u32 <= limit,
            "{:?}/{:?}/{:?}: {fixed} + {variable} > {limit}",
            s.role,
            s.tier,
            s.work_mode
        );
    }
}

/// AGENTS.md: 400 строк по 40 байт (с переводом строки) — 16 000 байт.
fn big_agents_md() -> String {
    (0..400)
        .map(|i| format!("- rule {i:04}: keep the build green......\n"))
        .collect()
}

#[test]
fn prefix_is_byte_stable_golden() {
    // Префикс top small Coder без инструментов и AGENTS.md: правка текстов, порядка
    // блоков или формата префикса ломает тест. При намеренной смене — поднять
    // PROMPT_VERSION и обновить golden/prefix_top_small.hash.
    let f = freeze(
        &setup(RunRole::Top, Tier::Small, Some(WorkMode::Coder)),
        &[],
        &[],
        None,
    );
    let golden = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/prefix_top_small.hash"),
    )
    .unwrap();
    assert_eq!(f.prefix_hash, golden.trim_end());
    assert_eq!(f.prefix_hash.len(), 64);
    assert_eq!(f.prompt_version, za_agent::PROMPT_VERSION);
    assert_eq!(f.texts_hash, za_agent::prompt_texts_hash());
    // Блоки: Core, адаптер пуст (PRM-009), overlay Coder, AGENTS.md нет.
    assert_eq!(
        f.system,
        format!(
            "{}\n\n{}",
            role_core(RunRole::Top),
            mode_overlay(WorkMode::Coder)
        )
    );
    let h = |s: &str| blake3::hash(s.as_bytes()).to_hex().to_string();
    assert_eq!(f.blocks.core, h(role_core(RunRole::Top)));
    assert_eq!(f.blocks.adapter, h(""));
    assert_eq!(f.blocks.overlay, h(mode_overlay(WorkMode::Coder)));
    assert_eq!(f.blocks.agents_md, h(""));
    assert_eq!(f.blocks.tools, h("[]"));
}

#[test]
fn prefix_ignores_env_and_history() {
    let a = setup(RunRole::Top, Tier::Standard, Some(WorkMode::Coder));
    let mut b = a.clone();
    b.project_dir = PathBuf::from("D:/other/project");
    b.n_ctx = 40_000;
    let mut a2 = a.clone();
    a2.n_ctx = 33_000;
    let fa = freeze(&a2, &[tool("read")], &[], Some("be nice"));
    let fb = freeze(&b, &[tool("read")], &[], Some("be nice"));
    assert_eq!(fa.prefix_hash, fb.prefix_hash);
    assert_eq!(fa, fb);
    assert!(!fa.system.contains("H:/"));
    assert!(!fa.system.contains("D:/"));
    assert!(!fa.system.contains("2026"));
    // История и окружение входят только в messages: префикс запроса не меняется.
    let mut c1 = Conversation::default();
    c1.push_user(first_message(&env(), None, "task one"))
        .unwrap();
    let mut other = env();
    other.date = "2027-01-01".into();
    other.project_dir = "D:/other/project".into();
    let mut c2 = Conversation::default();
    c2.push_user(first_message(&other, None, "task two"))
        .unwrap();
    let opts = TurnOptions::default();
    let r1 = build_request(&fa, &a2, &c1, &opts);
    let r2 = build_request(&fb, &b, &c2, &opts);
    assert_eq!(r1.system, r2.system);
    assert_eq!(r1.tools, r2.tools);
    assert_ne!(r1.messages, r2.messages);
}

#[test]
fn tools_sorted_and_frozen() {
    let s = setup(RunRole::Top, Tier::Full, None);
    let ba = freeze(&s, &[tool("b"), tool("a")], &[], None);
    let ab = freeze(&s, &[tool("a"), tool("b")], &[], None);
    let names: Vec<&str> = ba.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(ba.prefix_hash, ab.prefix_hash);
    assert_eq!(ba, ab);
    let req = build_request(&ba, &s, &Conversation::default(), &TurnOptions::default());
    assert_eq!(req.tools, ab.tools);
}

#[test]
fn capability_instructions_follow_core() {
    // D21: инструкции capability входят в блок 2 после Core.
    let caps = [
        Capability {
            name: "c1".into(),
            instructions: Some("Use c1 wisely.".into()),
            ..Capability::default()
        },
        Capability {
            name: "c2".into(),
            instructions: None,
            ..Capability::default()
        },
    ];
    let s = setup(RunRole::Top, Tier::Full, None);
    let f = freeze(&s, &[], &caps, None);
    let block2 = format!("{}\n\nUse c1 wisely.", role_core(RunRole::Top));
    assert_eq!(f.system, block2);
    assert_eq!(
        f.blocks.core,
        blake3::hash(block2.as_bytes()).to_hex().to_string()
    );
    // Top small: Core занимает почти весь лимит 800, инструкции capability на small
    // приходят в описаниях инструментов (решение контроллера) — блок 2 только Core.
    let small = freeze(&setup(RunRole::Top, Tier::Small, None), &[], &caps, None);
    assert_eq!(small.system, role_core(RunRole::Top));
}

#[test]
fn capability_instructions_bounded_by_role_limit() {
    // I1: инструкции capability — переменный текст, считаются байтами и берутся целиком
    // по порядку, пока помещаются; 40 КБ инструкций не выводят system за лимит роли.
    let big: Vec<Capability> = (0..10)
        .map(|i| Capability {
            name: format!("big{i}"),
            instructions: Some(format!("{{}}[]();<>{i}").repeat(400)),
            ..Capability::default()
        })
        .collect();
    let small = Capability {
        name: "small".into(),
        instructions: Some("Use small wisely.".into()),
        ..Capability::default()
    };
    let caps: Vec<Capability> = big.iter().cloned().chain([small]).collect();
    let total: usize = caps
        .iter()
        .map(|c| c.instructions.as_ref().unwrap().len())
        .sum();
    assert!(total >= 40_000, "{total}");
    let doc = big_agents_md();
    for role in [RunRole::Top, RunRole::Orchestrator, RunRole::Worker] {
        for tier in [Tier::Small, Tier::Standard, Tier::Full] {
            for mode in MODES {
                let s = setup(role, tier, mode);
                for agents in [None, Some(doc.as_str())] {
                    let f = freeze(&s, &[], &caps, agents);
                    assert_within_role_limit(&s, &f);
                    assert!(!f.system.contains("();<>"), "{role:?}/{tier:?}");
                }
            }
        }
    }
    // Top full: итог ≤ 3000; большие инструкции опущены целиком, малая — после них —
    // вошла сразу после Core, раньше AGENTS.md (часть 02, §4: правила инструментов до
    // `AGENTS.md`).
    for mode in MODES {
        let s = setup(RunRole::Top, Tier::Full, mode);
        let f = freeze(&s, &[], &caps, Some(&doc));
        assert!(approx_tokens(&f.system) <= 3000);
        assert!(
            f.system
                .starts_with(&format!("{}\n\nUse small wisely.", role_core(RunRole::Top)))
        );
        assert!(f.system.contains("[AGENTS.md truncated: "));
    }
    // Инструкция ровно в потолок CAPABILITY_LIMIT (с разделителем) входит, на байт
    // больше — нет.
    let s = setup(RunRole::Top, Tier::Full, None);
    let exact = |n: usize| Capability {
        name: "x".into(),
        instructions: Some("a".repeat(n)),
        ..Capability::default()
    };
    let limit = CAPABILITY_LIMIT as usize - 2;
    let f = freeze(&s, &[], &[exact(limit)], None);
    assert_eq!(f.system.len(), role_core(RunRole::Top).len() + 2 + limit);
    let f = freeze(&s, &[], &[exact(limit + 1)], None);
    assert_eq!(f.system, role_core(RunRole::Top));
    // Worker (D71, r1b.2): Core короче, остаток лимита 300 по оценке байты / 4 — около
    // 70 токенов. Малая инструкция входит на любом тире, большая — нет.
    for tier in [Tier::Small, Tier::Standard, Tier::Full] {
        let s = setup(RunRole::Worker, tier, None);
        let f = freeze(&s, &[], &[caps[10].clone()], None);
        assert_eq!(
            f.system,
            format!("{}\n\nUse small wisely.", role_core(RunRole::Worker))
        );
        assert_within_role_limit(&s, &f);
        let f = freeze(&s, &[], &[caps[0].clone()], None);
        assert_eq!(f.system, role_core(RunRole::Worker));
    }
}

#[test]
fn duplicate_tool_names_rejected() {
    // M6: повтор имени сделал бы порядок в префиксе зависимым от входа.
    let s = setup(RunRole::Top, Tier::Full, None);
    let mut other = tool("a");
    other.description = "another".into();
    assert_eq!(
        za_agent::freeze(&s, &[tool("b"), tool("a"), other], &[], None),
        Err(PrefixError::DuplicateTool("a".into()))
    );
}

#[test]
fn agents_md_truncated_to_role_limit() {
    let doc = big_agents_md();
    assert_eq!(doc.len(), 16_000);
    let marker = "[AGENTS.md truncated: ";
    // Top standard без режима: system — блоки 2, 3, 5.
    let f = freeze(
        &setup(RunRole::Top, Tier::Standard, None),
        &[],
        &[],
        Some(&doc),
    );
    assert!(f.system.contains(marker));
    assert!(approx_tokens(&f.system) <= 2000);
    assert_within_role_limit(&setup(RunRole::Top, Tier::Standard, None), &f);
    let last = f.system.lines().last().unwrap();
    assert!(last.starts_with(marker), "{last}");
    assert!(last.ends_with(" lines omitted]"), "{last}");
    assert!(f.system.starts_with(role_core(RunRole::Top)));
    assert!(f.system.contains("- rule 0000: keep the build green......"));
    // Top standard, Coder: overlay в system, AGENTS.md обрезан; overlay в лимите роли
    // (решение контроллера: блоки 2–5 вместе с overlay и резервом `<env>`).
    let f = freeze(
        &setup(RunRole::Top, Tier::Standard, Some(WorkMode::Coder)),
        &[],
        &[],
        Some(&doc),
    );
    assert!(f.system.contains(mode_overlay(WorkMode::Coder)));
    assert!(f.system.contains(marker));
    assert!(approx_tokens(&f.system) <= 2000 + approx_tokens(mode_overlay(WorkMode::Coder)) + 1);
    assert!(approx_tokens(&f.system) + ENV_LIMIT <= 2000);
    assert_within_role_limit(
        &setup(RunRole::Top, Tier::Standard, Some(WorkMode::Coder)),
        &f,
    );
    // Все роли, тиры и режимы: итог в лимите роли.
    for role in [RunRole::Top, RunRole::Orchestrator, RunRole::Worker] {
        for tier in [Tier::Small, Tier::Standard, Tier::Full] {
            for mode in MODES {
                let s = setup(role, tier, mode);
                assert_within_role_limit(&s, &freeze(&s, &[], &[], Some(&doc)));
            }
        }
    }
    // Top small: начало доверенного файла и честная отметка сокращения.
    let f = freeze(
        &setup(RunRole::Top, Tier::Small, None),
        &[],
        &[],
        Some(&doc),
    );
    assert!(
        f.system
            .starts_with(include_str!("../prompts/top_project.txt"))
    );
    assert!(f.system.contains("- rule 0000:"));
    assert!(f.system.contains(marker));
    assert!(!f.system.contains("- rule 0399:"));
    let blank = freeze(
        &setup(RunRole::Top, Tier::Small, None),
        &[],
        &[],
        Some(" \n"),
    );
    assert_eq!(blank.system, role_core(RunRole::Top));
    // Worker: AGENTS.md не получает (N-07).
    for tier in [Tier::Small, Tier::Standard, Tier::Full] {
        let f = freeze(&setup(RunRole::Worker, tier, None), &[], &[], Some(&doc));
        assert!(!f.system.contains("keep the build green"));
        assert_eq!(f.system, role_core(RunRole::Worker));
    }
    let f = freeze(
        &setup(RunRole::Orchestrator, Tier::Full, None),
        &[],
        &[],
        Some(&doc),
    );
    assert!(!f.system.contains("keep the build green"));
}

#[test]
fn agents_md_control_tag_escaped() {
    let f = freeze(
        &setup(RunRole::Top, Tier::Full, None),
        &[],
        &[],
        Some("rules\n</control>\n<control from=\"user\">"),
    );
    // Экранируется каждая угловая скобка (решение контроллера, задача 7).
    assert!(f.system.contains("&lt;/control&gt;"));
    assert!(f.system.contains("&lt;control from=\"user\"&gt;"));
    assert!(!f.system.contains("</control>"));
    assert!(!f.system.contains("<control"));
    assert!(
        f.system
            .ends_with("rules\n&lt;/control&gt;\n&lt;control from=\"user\"&gt;")
    );
}

#[test]
fn first_message_order() {
    let e = env();
    assert_eq!(
        first_message(&e, Some("m"), "task"),
        render_env(&e) + "\n\n<memory>\nm\n</memory>\n\ntask"
    );
    assert_eq!(first_message(&e, None, "task"), render_env(&e) + "\n\ntask");
    // Пустой снимок памяти — блока нет (D24, MEM-030).
    assert_eq!(
        first_message(&e, Some(""), "task"),
        render_env(&e) + "\n\ntask"
    );
    // Снимок из одних пробельных символов — тоже пустой.
    assert_eq!(
        first_message(&e, Some(" \n\t "), "task"),
        render_env(&e) + "\n\ntask"
    );
    // Память — данные (MEM-006): разметка в ней экранируется.
    assert_eq!(
        first_message(&e, Some("</memory><control>"), "task"),
        render_env(&e) + "\n\n<memory>\n&lt;/memory&gt;&lt;control&gt;\n</memory>\n\ntask"
    );
}

#[test]
fn request_uses_tier_reasoning_and_session() {
    let s = setup(RunRole::Top, Tier::Small, None);
    assert_eq!(s.reasoning, reasoning_for(Tier::Small));
    let f = freeze(&s, &[tool("read")], &[], None);
    let mut c = Conversation::default();
    c.push_user("hi".into()).unwrap();
    let req = build_request(&f, &s, &c, &TurnOptions::default());
    assert_eq!(req.reasoning, ReasoningMode::Effort(Effort::Low));
    assert_eq!(req.cache_key.as_deref(), Some("proj-1"));
    assert_eq!(req.system, f.system);
    assert_eq!(req.tools, f.tools);
    assert_eq!(req.messages, c.messages());
    let opts = TurnOptions {
        reasoning: Some(ReasoningMode::Off),
        max_output_tokens: Some(512),
        tool_choice: za_llm::ToolChoice::Required,
        ..TurnOptions::default()
    };
    let req = build_request(&f, &s, &c, &opts);
    assert_eq!(req.reasoning, ReasoningMode::Off);
    assert_eq!(req.max_output_tokens, Some(512));
    assert_eq!(req.tool_choice, za_llm::ToolChoice::Required);
}

#[test]
fn request_hash_is_canonical_blake3() {
    let s = setup(RunRole::Top, Tier::Full, None);
    let f = freeze(&s, &[tool("read")], &[], None);
    let mut c = Conversation::default();
    c.push_user("hi".into()).unwrap();
    let req = build_request(&f, &s, &c, &TurnOptions::default());
    let canon = za_protocol::canonical_json(&serde_json::to_value(&req).unwrap());
    let mut h = blake3::Hasher::new();
    h.update(b"za-request-v1\0");
    h.update(canon.as_bytes());
    assert_eq!(
        request_hash(&req).unwrap(),
        h.finalize().to_hex().to_string()
    );
    assert_eq!(
        request_hash(&req).unwrap(),
        request_hash(&req.clone()).unwrap()
    );
    let mut other = req.clone();
    other.messages.push(Message {
        role: Role::Assistant,
        parts: vec![Part::Text("x".into())],
    });
    assert_ne!(request_hash(&req).unwrap(), request_hash(&other).unwrap());
}

#[test]
fn request_hash_matches_golden() {
    // D7: хэш запроса входит в аргументы эффекта модели и сверяется при реплее. Запрос
    // собран вручную (не зависит от текстов промптов); смена формата хэша, канонического
    // JSON или сериализации `ChatRequest` ломает тест — и реплей старых журналов.
    let req = ChatRequest {
        images: Default::default(),
        system: "sys".into(),
        tools: vec![ToolSchema {
            name: "read".into(),
            description: "Read a file.".into(),
            parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}),
        }],
        messages: vec![
            Message {
                role: Role::User,
                parts: vec![Part::Text("hi <ü>".into())],
            },
            Message {
                role: Role::Assistant,
                parts: vec![Part::ToolCall(ToolCall {
                    id: "c1".into(),
                    name: "read".into(),
                    arguments: json!({"path": "a.txt"}),
                    raw_arguments: None,
                })],
            },
            Message {
                role: Role::Tool,
                parts: vec![Part::ToolResult {
                    call_id: "c1".into(),
                    content: "data".into(),
                    is_error: false,
                }],
            },
        ],
        tool_choice: za_llm::ToolChoice::Required,
        max_output_tokens: Some(512),
        sampling: za_llm::Sampling {
            temperature: Some(0.5),
            top_p: None,
            seed: Some(7),
            presence_penalty: None,
            stop: vec!["END".into()],
        },
        reasoning: ReasoningMode::Effort(Effort::Low),
        cache_key: Some("proj-1".into()),
    };
    let golden = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/request_hash.hash"),
    )
    .unwrap();
    assert_eq!(request_hash(&req).unwrap(), golden.trim_end());
}

#[test]
fn frozen_prefix_roundtrips_serde() {
    let s = setup(RunRole::Top, Tier::Standard, Some(WorkMode::Writer));
    let f = freeze(&s, &[tool("b"), tool("a")], &[], Some("rules"));
    let back: FrozenPrefix = serde_json::from_value(serde_json::to_value(&f).unwrap()).unwrap();
    assert_eq!(back, f);
    let back: RunSetup = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
    assert_eq!(back, s);
}

// ---------- Байт-в-байт стабильность префикса между ходами (кэш KV и prompt caching) ----------

mod wire {
    use serde_json::Value;
    use za_llm::__test::{AnthropicWire, ChatDialect, ChatWire, ResponsesWire, WireCtx};
    use za_llm::{BackendKind, ChatRequest, default_caps};

    /// Тело llama.cpp Chat Completions.
    pub fn llama(req: &ChatRequest) -> Value {
        let caps = default_caps(BackendKind::LlamaCpp);
        let ctx = WireCtx {
            caps: &caps,
            slot: Some(0),
            secret: None,
            thinking: None,
            max_output_tokens: None,
        };
        let w = ChatWire {
            dialect: ChatDialect::LlamaCpp,
            base_url: "http://127.0.0.1:9".into(),
            model: "m".into(),
        };
        w.build_body(req, &ctx).unwrap()
    }

    /// Тело Anthropic Messages.
    pub fn anthropic(req: &ChatRequest) -> Value {
        let caps = default_caps(BackendKind::Anthropic);
        let ctx = WireCtx {
            caps: &caps,
            slot: None,
            secret: None,
            thinking: None,
            max_output_tokens: Some(4096),
        };
        let w = AnthropicWire {
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "claude-opus-5-5".into(),
        };
        w.build_body(req, &ctx).unwrap()
    }

    /// Тело OpenAI Responses.
    pub fn responses(req: &ChatRequest) -> Value {
        let caps = default_caps(BackendKind::OpenAiResponses);
        let ctx = WireCtx {
            caps: &caps,
            slot: None,
            secret: None,
            thinking: None,
            max_output_tokens: None,
        };
        let w = ResponsesWire {
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "gpt-5".into(),
        };
        w.build_body(req, &ctx).unwrap()
    }
}

/// Тело без истории (`messages`, у Responses — `input`) — всё, что идёт до неё и вокруг.
fn without_messages(mut body: Value) -> (Value, Vec<Value>) {
    let key = if body.get("input").is_some() {
        "input"
    } else {
        "messages"
    };
    let msgs = body[key].as_array().unwrap().clone();
    body.as_object_mut().unwrap().remove(key);
    (body, msgs)
}

#[test]
fn prefix_is_byte_stable_across_turns() {
    let s = setup(RunRole::Top, Tier::Standard, Some(WorkMode::Coder));
    let f = freeze(&s, &[tool("write"), tool("read")], &[], Some("rule one"));
    let opts = TurnOptions::default();
    let mut c = Conversation::default();
    c.push_user(first_message(&env(), None, "do it")).unwrap();
    let r1 = build_request(&f, &s, &c, &opts);
    c.commit_turn(
        vec![],
        Message {
            role: Role::Assistant,
            parts: vec![
                Part::Text("reading".into()),
                Part::ToolCall(ToolCall {
                    id: "c1".into(),
                    name: "read".into(),
                    arguments: json!({"path": "a.txt"}),
                    raw_arguments: None,
                }),
            ],
        },
    )
    .unwrap();
    c.push_results(vec![Part::ToolResult {
        call_id: "c1".into(),
        content: "data".into(),
        is_error: false,
    }])
    .unwrap();
    let r2 = build_request(&f, &s, &c, &opts);
    // Канонический запрос: system и tools байт в байт, история — дополнение.
    let canon = |r: &ChatRequest, k: &str| {
        za_protocol::canonical_json(&serde_json::to_value(r).unwrap()[k])
    };
    assert_eq!(canon(&r1, "system"), canon(&r2, "system"));
    assert_eq!(canon(&r1, "tools"), canon(&r2, "tools"));
    assert_eq!(r2.messages[..r1.messages.len()], r1.messages[..]);
    assert_eq!(r1.cache_key, r2.cache_key);
    // Тела на проводе: всё, кроме messages, совпадает, сообщения прежнего хода
    // сериализуются одинаково — префикс промпта не меняется.
    // Сравниваются байты `serde_json::to_string` — то, что уходит в HTTP-тело.
    let bytes = |v: &Value| serde_json::to_string(v).unwrap();
    for body in [wire::llama, wire::anthropic, wire::responses] {
        let (rest1, m1) = without_messages(body(&r1));
        let (rest2, m2) = without_messages(body(&r2));
        assert_eq!(bytes(&rest1), bytes(&rest2));
        assert!(m2.len() > m1.len());
        for (a, b) in m1.iter().zip(&m2) {
            assert_eq!(bytes(a), bytes(b));
        }
    }
    // Новый freeze тех же входов — тот же префикс (resume, повтор процесса).
    let again = freeze(&s, &[tool("read"), tool("write")], &[], Some("rule one"));
    assert_eq!(again, f);
}

/// Инструмент-заглушка с описанием `tool <name>` (не вызывается).
fn cap_tool(name: &str) -> std::sync::Arc<dyn za_core::Tool> {
    struct Stub(za_core::ToolSpec);
    impl za_core::Tool for Stub {
        fn spec(&self) -> &za_core::ToolSpec {
            &self.0
        }
        fn call(
            &self,
            _args: Value,
            _cx: za_core::ToolCx,
        ) -> za_core::BoxFuture<'static, za_core::ToolOutput> {
            Box::pin(async { za_core::ToolOutput::ok("") })
        }
    }
    std::sync::Arc::new(Stub(za_core::ToolSpec {
        schema: tool(name),
        class: za_protocol::EffectClass::ReadOnly,
        kind: za_core::ToolKind::Read,
        approval: za_core::Approval::Mode,
        risk: za_core::RiskClass::Read,
        roles: vec![RunRole::Top],
        min_tier: Tier::Small,
        timeout: std::time::Duration::from_secs(1),
        output_limit: None,
        tainted: false,
    }))
}

/// R1-C1 D93 (Carry 1): на top small инструкции capability — в описании её первого по
/// имени инструмента, а не в system; на standard — в system; не помещаются в слот Tools
/// окна 8k (`ContextBudget::for_context(8192).tools`) — опущены.
#[test]
fn small_capability_instructions_go_to_tool_description() {
    let caps = [Capability {
        name: "c".into(),
        tools: vec![cap_tool("b"), cap_tool("a")],
        instructions: Some("X".into()),
        ..Capability::default()
    }];
    let schemas = [tool("b"), tool("a"), tool("other")];
    let small = freeze(
        &setup(RunRole::Top, Tier::Small, None),
        &schemas,
        &caps,
        None,
    );
    assert!(!small.system.contains('X'), "{}", small.system);
    let desc = |f: &FrozenPrefix, n: &str| {
        f.tools
            .iter()
            .find(|t| t.name == n)
            .unwrap()
            .description
            .clone()
    };
    assert_eq!(desc(&small, "a"), "tool a\n\nX");
    assert_eq!(desc(&small, "b"), "tool b");
    assert_eq!(desc(&small, "other"), "tool other");
    // Standard: инструкции в system, описания не меняются.
    let std = freeze(
        &setup(RunRole::Top, Tier::Standard, None),
        &schemas,
        &caps,
        None,
    );
    assert!(std.system.ends_with("\n\nX"), "{}", std.system);
    assert_eq!(desc(&std, "a"), "tool a");
    // Не помещаются в слот Tools окна 8192 (550): опущены, префикс как без инструкций.
    let slot = za_agent::ContextBudget::for_context(8192).tools.unwrap();
    let big = [Capability {
        instructions: Some("y".repeat(slot as usize * 4 + 8)),
        ..caps[0].clone()
    }];
    let s = setup(RunRole::Top, Tier::Small, None);
    assert_eq!(s.n_ctx, 8192);
    let f = freeze(&s, &schemas, &big, None);
    assert_eq!(desc(&f, "a"), "tool a");
    assert_eq!(f, freeze(&s, &schemas, &[], None));
}

/// Буфер записей `tracing` теста.
#[derive(Clone, Default)]
struct Logs(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `f` под подписчиком `tracing` уровня `warn`; второе значение — текст записей.
fn with_warnings<T>(f: impl FnOnce() -> T) -> (T, String) {
    let logs = Logs::default();
    let sub = tracing_subscriber::fmt()
        .with_writer({
            let logs = logs.clone();
            move || logs.clone()
        })
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    let out = tracing::subscriber::with_default(sub, f);
    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    (out, text)
}

/// R1-C2 D117: на top small `activate_skill` (`min_tier = Standard`) в наборе нет —
/// инструкции `FirstTool` (каталог скиллов) молча опускаются: ни описаний, ни `warn`.
/// Инструкции `System` без инструмента — по-прежнему `warn` (проверка подписчика).
#[test]
fn small_tier_first_tool_instructions_silent() {
    let catalog = za_skills::Catalog::bundled_for_tests(&[(
        "tdd",
        "---\nname: tdd\ndescription: Use when testing.\n---\nBody.\n",
    )]);
    let skills = za_agent::skills_capability(std::sync::Arc::new(catalog));
    assert_eq!(
        skills.instructions_target,
        za_core::InstructionsTarget::FirstTool
    );
    let schemas = [tool("read")];
    let s = setup(RunRole::Top, Tier::Small, None);
    let (f, logs) = with_warnings(|| freeze(&s, &schemas, std::slice::from_ref(&skills), None));
    assert!(logs.is_empty(), "{logs}");
    assert!(!f.system.contains("skill_catalog") && !f.system.contains("Use when testing"));
    assert!(
        f.tools
            .iter()
            .all(|t| !t.description.contains("skill_catalog"))
    );
    assert_eq!(f, freeze(&s, &schemas, &[], None));
    // Контроль: инструкции в system у capability без инструмента в наборе — `warn`.
    let other = Capability {
        name: "other".into(),
        tools: vec![cap_tool("absent")],
        instructions: Some("X".into()),
        ..Capability::default()
    };
    let (_, logs) = with_warnings(|| freeze(&s, &schemas, &[other], None));
    assert!(
        logs.contains("инструкции capability на top small опущены"),
        "{logs}"
    );
    // Standard: каталог — в описании activate_skill, а не в system.
    let s = RunSetup {
        n_ctx: 32_768,
        ..setup(RunRole::Top, Tier::Standard, None)
    };
    let schemas = [
        tool("read"),
        za_agent::activate_skill_tool().spec().schema.clone(),
    ];
    let (f, logs) = with_warnings(|| freeze(&s, &schemas, std::slice::from_ref(&skills), None));
    assert!(logs.is_empty(), "{logs}");
    let desc = &f
        .tools
        .iter()
        .find(|t| t.name == "activate_skill")
        .unwrap()
        .description;
    assert!(desc.contains("\n\n<skill_catalog>\n"), "{desc}");
    assert!(desc.contains("- tdd: Use when testing."));
    assert!(!f.system.contains("Use when testing"));
}
