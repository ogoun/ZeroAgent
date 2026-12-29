# A more usable ZeroAgent terminal

[Русский](../../research/2026-12-29-codex-terminal.md) · Research, 29 December 2026. The proposals below are for a subsequent stage and are outside the 0.0.17 release.

We compared [Codex at cfbdbdcc](https://github.com/openai/codex/tree/cfbdbdcc4a6308425c91e70d30fca332f1bdd530) with ZeroAgent at `49df0a3` by reading source and testing `bfg` in a Windows pseudoterminal. This study measures neither Codex latency nor its search quality. The design takes ideas only. It imports no source, binaries, forks or dependencies from that repository.

## First problem to solve

Someone is typing a correction while the agent works. An approval request for a file edit arrives mid-sentence. No text, space or Enter from the ongoing edit should grant or deny access. The user sees the request, explicitly focuses it, makes a decision and returns to the same draft and cursor. The project, model, mode, memory activity and actual operation status remain visible.

### Reproducing the baseline

Use a fresh project and `ZA_HOME`, Windows ConPTY, `ZA_OPERATOR_LISTEN=off` and a debug build. No local model is required. The commands below do not persist a mode change. The input went through the pseudoterminal without the OS clipboard.

| Steps | Observed result |
|---|---|
| `/mode ask`, Enter, ↑ on an empty line | The input recalled `/mode ask`. |
| `/mode`, Enter, ↑ in the mode picker | The numeric field recalled `/mode`. |
| Clear the field with Esc, select `1`, Enter, ↑ at the task prompt | The task input recalled the form answer `1`. |
| Send `/mode ask<CR>/mode ask<CR>` in one write | Two separate mode changes were reported. |

[Terminal input](../../../crates/zero-agent/src/interactive.rs#L178-L226) reads through the newline and trims whitespace, including at `[y/N]` prompts. The terminal handled arrow keys in this experiment. Keep this line protocol for redirected input used by [scripts and tests](../../../crates/zero-agent/tests/r1c_tools.rs). The browser already has [message history](../../../web/composerHistory.js) scoped by project and general chat. Its [tests](../../../web/composerHistory.spec.js) provide a starting point for terminal parity.

## What Codex does

| Source observation | Application to ZeroAgent |
|---|---|
| The [session client](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tui/src/app_server_session.rs) exchanges typed messages. The [terminal](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tui/src/tui.rs) handles keys, paste, resizing and drawing separately. | One owner of terminal input and output. Send regular messages, commands and addressed replies to the agent. Starting `bfg` should require no HTTP server. |
| The [composer](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tui/src/bottom_pane/chat_composer.rs) distinguishes text, popups, commands, attachments and queues. [Default bindings](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tui/src/keymap.rs#L2205-L2206) use Enter to submit and Tab to queue. The [dispatcher](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tui/src/chatwidget/input_flow.rs#L144-L210) accounts for busy state, active menus and session readiness. | Give completion priority over queueing. Label what Enter and Tab will do during a run. Show whether the agent has actually accepted a correction. |
| [History](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tui/src/bottom_pane/chat_composer_history.rs) combines local entries and lazily loaded records with a separate search cursor. [Paste handling](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tui/src/bottom_pane/paste_burst.rs) addresses terminals that send individual events for pasted newlines. | Arrows and Ctrl+R recall user messages. Exclude forms, secrets and access decisions. Preserve pasted indentation. |
| [Approvals](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tui/src/bottom_pane/approval_overlay.rs) have a separate UI. The [activation guard](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tui/src/activation_key_guard.rs) accounts for repeats and terminals without repeat reporting. | Check focus transitions and request IDs. A timer alone is insufficient. |
| [Streaming](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tui/src/streaming/controller.rs) divides the response into stable content and a mutable tail. An extra table row can change every column width. | Commit finished blocks once. Until a table or code block is complete, update the active area while preserving scroll position and cursor. |

## Proposed bfg behavior

Keep command parsing and task launch in the shared [main loop](../../../crates/zero-agent/src/interactive.rs#L1579-L1597). Extract a transport-independent command channel from the [UI session](../../../crates/zero-agent/src/ui/dialog.rs#L1297-L1333). The same [executor](../../../crates/zero-agent/src/run.rs) governs mode, history, steering, stopping and tools. Keep the terminal independent of browser mode, which has its own Operator listener ownership and restart behavior. Keep the terminal buffer, keystrokes and redraws out of ZeroAIMemory.

| State | Action | Expected outcome |
|---|---|---|
| Idle | Enter, Alt+Enter, ↑/↓, Ctrl+R | Submit, insert a newline, recall messages at a text boundary, search history. Esc cancels search and restores the draft. |
| Task running | Enter / Tab | Steer this run / queue a separate message. Address a correction to a specific run. If it ends before acceptance, return the text with an explanation. |
| `/` or `@` completion | ↑/↓, Tab, Esc | Select, complete, close. Offer commands and paths available in this project. Apply normal path and access checks. |
| Request arrives | Visible panel with a dedicated focus action | Show the operation, affected paths or nodes and possible consequences. Preserve the draft. Switching focus alone never answers. |
| Focused approval | `[y/N]` | Accept a separate response only after display and explicit focus. Ignore paste, held keys and events for an earlier request. Default to denial. |
| Inspect progress | Expand a call, show plan, sources or history | Show target, action, result, failure reason and wait state. Distinguish queued, accepted, running, unknown outcome and completed. |
| Stop | Esc dismisses the top view. A separate command interrupts the run | Wait for executor acknowledgement. Track dispatched Operator jobs separately. |
| Script or redirected output | Plain lines, EOF | Preserve stdout and stderr routing, exit codes and scripts without control sequences. |

Scope editor state by project and conversation, and form replies by request ID as well. Keep history in memory initially. After restart, load only permitted user messages from the same project. Browsing history and suggestions creates no memory tasks. Restart, event gaps and project switches never submit a draft or queue. Keep an unacknowledged message visible after disconnect until reconciled with the journal.

## How Codex searches and what to adopt

* [Access modes](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/protocol/src/config_types.rs#L389-L406) control the [hosted tool specification](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/core/src/tools/hosted_spec.rs#L14-L40). The tool is absent in `disabled`. With `cached`, external web access is off. `indexed` requests index access and `live` permits network access. A cached search can still contact the service.
* The [standalone extension](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/ext/web-search/src/extension.rs#L133-L192) depends on provider capabilities and step settings. Its [handler](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/ext/web-search/src/tool.rs#L144-L190) invokes a [network client](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/codex-api/src/endpoint/search.rs). In this path the [history selector](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/ext/web-search/src/history.rs#L10-L28) keeps up to two user text messages and up to 1,000 assistant tokens between them. Other Codex providers may behave differently.
* The [schema](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/ext/web-search/src/schema.rs) and [action presentation](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/core/src/web_search.rs#L18-L30) distinguish searching, opening a page and finding text in it. The clients do not reveal index composition, internal ranking algorithms or a way around DuckDuckGo limits.

For [built-in search](../adr/0008-native-search.md), prioritize the transition from results to reading a page. Give each result a short, run-scoped reference. Recheck the address, redirects, access policy and budget on open. Show a text match with the URL, retrieval time and a way to move to the next excerpt. Distinguish sources that replied, hit limits or returned no hits. Label saved excerpts, live responses and memory records separately. Send only the explicit search query to providers. Keep conversation context, Operator data and memory excerpts out of the request.

## Implementation and verification order

1. **Editor.** Exercise Cyrillic, combining and wide characters, deleting one grapheme, multiline navigation, Ctrl+R and project changes in ConPTY and Linux PTY. Paste 50 lines with tabs, `/exit` and `y`. Expect zero actions before explicit submission. Verify cursor, echo and terminal modes on exit, error and interruption.
2. **During a run.** With a deterministic model, inject a request between keys, a mode change during generation, a late acknowledgement and a turn ending as a correction arrives. Deliver each action once. Compare recipient, journal and memory state in browser and terminal. Exercise a helper, parallel projects and Operator disconnect.
3. **Rendering.** Replay one stream character by character and in large chunks. Resize from 120 to 40 columns and back mid-table. Final text must match without duplicate lines. Tool output containing control sequences must not affect terminal settings or clipboard. While reading older messages, incoming events preserve the viewport.
4. **Search.** With recorded responses compare network requests, input tokens and the fraction of answers with verifiable excerpts. Check an expired reference, a forbidden redirect, an exhausted budget, a closed project and another run. Repeat live comparisons on different days.
