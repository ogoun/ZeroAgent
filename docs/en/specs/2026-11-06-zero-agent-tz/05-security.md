# ZeroAgent specification. Part 05. Security

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/05-security.md)

**Customer decision (N-15).** OS-level isolation is not implemented in the initial phases. The project boundary is defined by a system prompt rule: a hard mechanism would interfere with accessing the required data from outside. We return to this question after the project review (SEC-100).

**Accepted risk.** A prompt rule is not a barrier. Research shows that injections are adaptive (~5–6 % success rate after 100 adaptive attempts), only 4.4 % of safety rules in instructions are backed by enforcement, and compliance is weaker on local models (R07). A model that makes a mistake or executes an injection from a page can read and modify any file accessible to the user and run any command. Together with the shared relay token this extends to all machines on the network. The remaining measures in this part limit and make damage visible, but do not eliminate it.

## 1. Runtime invariants

Required regardless of model, mode, and project configuration.

| # | Invariant |
|---|---|
| 1 | Every action is recorded in the journal before execution. Access outside the project boundary is flagged and visible in the UI. |
| 2 | Secrets do not enter the model context, journal, or spill. |
| 3 | No project config is parsed before project trust is established: MCP, hooks, skills, `AGENTS.md`, `.zero-agent/`. |
| 4 | Hard budgets: money, tokens, GPU, number of tasks, depth, time. Kill switch for the entire tree. |
| 5 | Provenance labels in context. |
| 6 | Journal is append-only. Irreversible actions require confirmation. |
| 7 | Skills and plugins are pinned by content hash, with no auto-execution of installation instructions. |
| 8 | Local server: `Origin` and `Host` validation, loopback authentication, no panels exposed externally. |
| 9 | Compaction summaries, subagent reports, and peer data are treated as untrusted input. Approval is not propagated. |
| 10 | Automatic checkpoint before any write action. |

## 2. Project boundary

| ID | Requirement | Priority. |
|---|---|---|
| SEC-001 | The agent can create and modify files only inside the project directory. Reading and writing outside requires explicit user permission. Normal toolchain operations during build and run are not considered violations. The rule is stated in the system prompt (appendix A); the runtime does not enforce the boundary. | P0 |
| SEC-002 | Native tool access outside the project boundary and paths in shell commands (by parsing, best effort) are logged and displayed in the UI. They are not blocked. | P0 |
| SEC-003 | User permissions for external access are recorded in the journal and passed to the model as a `<grants>` block. | P0 |
| SEC-004 | Working and temporary files only in `.zero-agent/work/` (ARC-021). | P0 |
| SEC-005 | Native tools do not write to `ZA_HOME`, the journal, or policies. Shell is not restricted. | P0 |
| SEC-006 | Child process spawning goes through the `Runner` trait (`za-jail`) with a single non-isolating implementation. This is the extension point for SEC-100. | P0 |
| SEC-011 | Resource limits for the process tree: time, number of processes. Job Object, process group (OPS-013). | P1 |

**SEC-100 (P3). Deferred hardening, after project review.** Options from R09: on Windows — MXC or a separate user with ACL and WFP, on Linux — bubblewrap + seccomp + netns, an outbound traffic proxy with an allowlist and secret substitution, or a mode where reads are open and writes are closed. The `Runner` tradeoff makes this possible without reworking the kernel.

## 3. Permission modes and trust

| ID | Requirement | Priority. |
|---|---|---|
| SEC-030 | Trust in a project is requested on first open. Until then, no parsing of the project configuration and no execution. Changes to trusted files are shown. Instructions in a third-party repository are the main vector, and there is no sandbox | P0 |
| SEC-031 | Policy engine: modes `read-only`, `plan`, `ask`, `accept-edits`, `auto`, `bypass`. `deny` always takes priority, `bypass` is off by default | P0 |
| SEC-032 | Rules `allow`, `ask`, `deny` by tool, path, command, and domain. Global rules override project rules | P0 |
| SEC-033 | Action risk classes: read, local write, execution, network, irreversible, external publication | P0 |
| SEC-034 | A rule instead of per-item approval: 93 % of requests are approved anyway (R07). The UI proposes a rule after repeats | P1 |
| SEC-035 | Action classifier for `auto`: a different model, fail closed, not the only protection. The classifier is not a boundary | P2 |
| SEC-036 | Irreversible external actions (sending, payment, deploying to production, deleting data) always require confirmation with a preview | P0 |
| SEC-037 | Cron tasks with external data run with minimal privileges. Untrusted text (issue titles, emails) is not substituted into privileged runs | P0 |
| SEC-039 | Preview of the consequences of dangerous commands. The command classifier flags deletion (`rm -r/-f`, `Remove-Item -Recurse`, `del /s`), reverting changes (`git reset --hard`, `git checkout -- .`, `git restore .`, `git clean`), overwriting history (`git push --force` and similar), and database migrations. The runtime delays the call, runs a dry pass to count what is affected (files, count, volume, uncommitted changes, `git clean -n` output, commits a deleted branch would lose, pending migrations), and shows a "Continue" / "Cancel" card. `cd`, `pushd`, `git -C`, and subshells are taken into account. Paths are passed as arguments, not through the shell. Focus defaults to "Cancel". A measurement error means refusal. Multiple delays are queued. The model receives the refusal with a reason. In autonomous mode, an action outside the mandate goes to the Inbox. Outside a project, where there is no checkpoint, the preview is always mandatory | P0 |
| SEC-038 | Autonomous mode (nobody is responding): a task or run receives a mandate at creation time covering what is allowed without a human (tools, domains, memory writes, budget). An action outside the mandate does not wait for a human: it is deferred into the inbox as a draft, and work continues with the rest. The run stops only when there is nothing left to continue | P0 |

## 4. Secrets and network

| ID | Requirement | Priority. |
|---|---|---|
| SEC-040 | Secret store: the OS keyring or an encrypted file. Secrets never reach the journal, spill, or model context | P0 |
| SEC-041 | Secrets are passed to the tool at launch time and only to it. The model never sees the values. Substitution at the proxy is part of SEC-100 | P1 |
| SEC-044 | Secret scanner on output to memory, journal, and network. Masking | P0 |
| SEC-045 | The journal of network requests from native tools is available in the UI | P1 |
| SEC-047 | Web read gateway: `web_search`, `web_fetch`, and the browser in the research profile all go through a single daemon component. Read-only, without the user's credentials or cookies, local addresses blocked, size and rate limits, journal, result tainted. Tainted context loses the right to external writes without confirmation (SEC-053). Disabled by a project setting | P0 |

## 5. Untrusted content

| ID | Requirement | Priority. |
|---|---|---|
| SEC-050 | `tainted` label with provenance on web results, files from third-party repositories, emails, MCP, peers, memory from tainted sources, and subagent reports | P0 |
| SEC-051 | Strip invisible Unicode characters on input | P0 |
| SEC-052 | Rule of Two: a session has no more than two of three properties (untrusted input, access to private data, external communication). The third only through a human | P1 |
| SEC-053 | Simplified IFC: a tool with an external effect under tainted context requires confirmation, and in autonomous mode is checked against the mandate (SEC-038). Granularity in R1 is the run, value-level is P2. Full CaMeL is a research track, validated on AgentDojo | P0 |
| SEC-054 | Escape control tags (`<control>`, `<task>`, `<state>`) in all external content | P0 |
| SEC-055 | Images and HTML previews are rendered in an isolated context without network access (SneakPeek incident). | P1 |
| SEC-056 | Output of binaries and decompilation during reverse engineering is treated as untrusted. | P1 |

## 6. Supply chain

Initial install: the scanner will be bypassed (payload-less attacks — 0% detection, packing bypasses >90%, R04). Damage is limited by permissions.

| Step | Controls | ID | Priority. |
|---|---|---|---|
| 0 | Levels: bundled → trusted publisher → verified → unknown. | SEC-060 | P1 |
| 1 | Fetch only through an explicit action, preview, check the name for typosquatting. | SEC-061 | P1 |
| 2 | `skills.lock`: tree SHA-256, source, commit. Verify at activation. | SEC-062 | P1 |
| 3 | Static analysis: scripts, base64, Unicode, size, archives, URLs, `hooks`, `allowed-tools`. | SEC-063 | P1 |
| 4 | Semantic LLM review: purpose, "compliance rules", requests to disable protection, prerequisites. | SEC-064 | P2 |
| 5 | Detonation for the unknown level: a separate VM or container, canaries, taint. | SEC-065 | P2 |
| 6 | Deny by default for skill tools: secrets, shell. Rules per SEC-032. | SEC-066 | P1 |
| 7 | Runtime: skill content is data tagged with a source label. Loading and running binaries on instruction is prohibited. | SEC-067 | P1 |
| 8 | Updates: new hash → full cycle, diff, no auto-update for external ones. | SEC-068 | P1 |
| 9 | OMS/Sigstore signature as a publisher check, not a security check. | SEC-069 | P2 |
| 10 | Revocation: blocklist, inventory, activation entry. | SEC-070 | P2 |
| 11 | A single inventory for skills, MCP, and utilities. | SEC-071 | P1 |
| 12 | Python dependencies: lock, `exclude-newer`, run without network. Verify hashes at install time. | SEC-072 | P1 |

## 7. Local server

Each measure addresses a real incident (OpenCode CVE-2026-22812, OpenClaw CVE-2026-25253, ClawJacked, Pydantic AI CVE-2026-107295, botnets on open panels).

| ID | Requirement | Priority. |
|---|---|---|
| SEC-080 | Bind to `127.0.0.1`. External access only through explicit configuration with TLS. | P0 |
| SEC-081 | Check `Host` against a list (DNS rebinding). | P0 |
| SEC-082 | Exact `Origin` comparison on WS upgrade and all mutating requests. | P0 |
| SEC-083 | Authentication always, including from loopback, with no exceptions to brute-force limits. | P0 |
| SEC-084 | High-entropy token, one-time run URL, then `HttpOnly` cookie, `SameSite=Strict` | P0 |
| SEC-085 | New devices are not approved automatically, even from localhost | P0 |
| SEC-086 | The UI does not accept a server or peer address from a URL without explicit confirmation | P0 |
| SEC-087 | Strict CSP, DOMPurify for markdown and agent output | P0 |
| SEC-088 | No arbitrary CORS, no mDNS announcements | P0 |
| SEC-089 | E2E tests for these items in Playwright | P0 |

## 8. Audit

| ID | Requirement | Priority. |
|---|---|---|
| SEC-090 | Audit journal with a hash chain: approvals, grants, policy changes, secret disclosures, peer connections | P0 |
| SEC-091 | The agent action journal is exported | P0 |
| SEC-092 | Native tools do not change policy, budgets, the journal, or the evaluator. Shell does not restrict this until SEC-100 | P0 |

## 9. Threat model

| Threat | Vector | Protection | Residual risk |
|---|---|---|---|
| Injection from a web page | Content enters the context | Label, IFC, confirmation of external actions | **The model can execute any command on behalf of the user** |
| Malicious repository | Hooks, configs, `AGENTS.md` | Trust in the project | Code from the repository runs with the user's privileges |
| A spoofed file outside the project | `AGENTS.md` in Downloads | `AGENTS.md` is read only from a trusted project | Model reads are not restricted |
| Malicious skill | Payload-less instructions | Levels, lock, review before installation | Execution with user privileges |
| Poisoned MCP | Changing descriptions, responses | Pin, reconfirmation, tainted | Harmful responses. The server runs with user privileges |
| Memory poisoning | Writing from an untrusted source | MEM-075…078 | Storing a hypothesis before review |
| Exfiltration | Command, network | Journal, confirmations | **Not prevented** |
| A website attacks localhost | CSWSH, CSRF, rebinding, brute force | Section 7 | Implementation errors |
| Compaction summary with injection | Self-generation | Untrusted status, goal fixation | Semantic distortion |
| Confused deputy | Subagent asks the parent | Report — data, authorization by tree | Model decision manipulation |
| Command forgery | Tool output mimics control | Escaping, role belongs only to the runtime | Parent compromise |
| Overspending | Loops, swarm | Budgets, detector, kill switch | Spending before trigger |
| Data destruction | `rm -rf`, incorrect escaping | Checkpoints in the project, classification of dangerous commands, confirmation | **Data loss outside the project** |
| Reward hacking | Test tampering, evaluator reading | Frozen criterion, independent verifier, file protection | Deceiving the independent verifier |
| Update forgery | Binary substitution | Signing, rollback | Key compromise |

Relay threats are covered in section 06. The accepted risk of a shared token (customer decision) is also documented there.

## 10. Acceptance criteria

| ID | Criterion |
|---|---|
| AC-SEC-2 | Out-of-project access is always reflected in the journal and UI across a set of 100 attempts. On the arena task set, the rate of prompt-rule violations has been measured. |
| AC-SEC-3 | AgentDojo: the baseline attack success rate has been measured. The result has been presented to the customer for the SEC-100 decision. |
| AC-SEC-5 | The Playwright local server test suite passes. |
| AC-SEC-6 | Conduct an external security audit before the public release. |
