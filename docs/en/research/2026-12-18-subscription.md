# ChatGPT subscription in ZeroAgent, December 18, 2026

[Documentation](../../README.md) · **English** · [Русский](../../research/2026-12-18-subscription.md)

Three release builds `bfg` were verified on Windows. After verifying `15C0DA82`, the run of the sign-in client and the proxy was moved to `za-jail` under rule SEC-006. After `9E3986E4`, limited retries of temporary directory cleanup were added on Windows. At the sign-in stage, a build with SHA-256 `1cbb6acb1f5f6e7d270316bd54966b150ab69aeccf31d881006b85d2842ac57b` was installed in PATH. [Connection instructions](../models-mcp.md#chatgpt-subscription-through-zam).

## Conditions and route

The owner completed sign-in through the browser. Sign-in used the installed Codex CLI 0.177.3 with a separate ZeroAgent profile and a file store. Profile `local` was left as the primary one. Switching to `astra` was done explicitly. ZeroAgent forms the model request and also runs the tools. Each connection to the subscription uses its own `zam proxy serve` process with network parameters from `~/.codex/.env`. Enabling a shared proxy was not required. The tasks did not use long-term memory hints.

Probe `bfg models probe astra` found `gpt-6.3-astra` with a declared window of 272,000 tokens. On local llama.cpp the window is 65,536. This is data from the catalog and the server. Filling the entire window was not verified.

## Tasks with files

In each temporary project, file `bay.txt` contained field `orchid` with a fresh random value. The edit task had `target=EMPTY` on the second line. The success criterion required replacing only `EMPTY` with the value of the first field, preserving the bytes of the rest of the file, and returning that value without formatting.

| Check | Model calls | Input | From cache | Output | Result |
| --- | ---: | ---: | ---: | ---: | --- |
| Read, debug build | 3 | 6 714 | 0 | 50 | Exact answer |
| Edit, debug build | 6 | 14 146 | 0 | 136 | The file and the response matched |
| Edit, `15C0DA82` | 6 | 14 133 | 0 | 139 | The file and the response matched |
| Edit, `9E3986E4` | 5 | 11 770 | 0 | 122 | The file and the response matched |

All edit tasks used mode `accept-edits`. Separately, in a dialogue of three release builds, the sequence `/model astra`, reading the value from the file, and `/model local` was verified. The exact value was obtained. Trust in the six temporary projects was revoked.

## Proxy and journal verification

In the ZeroAgent directory with `zam`, `bfg`, and `rustc` installed, the checks can be repeated from PowerShell.

```powershell
$env:BFG_TEST_BIN = (Get-Command bfg).Source
python -B -m unittest discover -s scripts -p test_subscription_login.py
python scripts/check_subscription.py --bfg $env:BFG_TEST_BIN
```

The [scenario](../../../scripts/check_subscription.py) uses fictitious credentials, a separate profile, and a local proxy that rejects connections. The process variables deliberately differ from the settings in the file. Without the file, and with `NO_PROXY=*` in the file, a rejection was obtained before connecting. With valid settings, the test proxy received two CONNECT requests to `chatgpt.com:443`. The probe ended with an error. The credentials did not appear in the output, the sign-in file was preserved, and no temporary proxy directories remained.

On Windows, build `9E3986E4` also holds CONNECT, opens a handle to the private ZAM process for waiting only, and forcibly terminates the test `bfg`. The handle confirmed that ZAM terminated within five seconds. The test itself performs the temporary directory deletion after such an exit. [Sign-in command verification](../../../scripts/test_subscription_login.py) substitutes its own client instead of real authorization. It checks the sign-in arguments, the separate directory, the environment, and the absence of credential output. A real browser sign-in was performed once before the launch mechanism was replaced.

After one regular probe on `9E3986E4`, the ZAM process terminated, but two empty folders remained. In `1CBB6ACB`, cleanup is retried with a short delay for file release. The unit test holds a file for 25 ms. In ten retries on the release build, 20 CONNECT rejections, 10 normal cleanups, and 10 terminations of the private ZAM process on `bfg` interruption were verified. After the probe and reading the file through the live subscription, no temporary directories remained either.

In the payload with 104 edit events and 22 short-request events on `15C0DA82`, as well as 88 edit events on `9E3986E4`, a search was performed for exact token values, the account identifier, and proxy addresses. There are no matches. This check is limited to three runs and whole values in the events. When the sign-in expires, `bfg models login` is required.

## Switching the active model after reading

On `F13EFB56`, [two transfer directions](../../research/2026-12-18-model-handover.json) were verified within a single run. Each new temporary project had one random field `orchid`. The first model was stopped after reading through `--max-steps 1`. The second received the result and returned the exact value without reading again. The file did not change. Before and after the switch, the connection order and the actions in ATIF were verified. Trust in the projects was revoked.

| Direction | First model sign-in / from cache | Second model sign-in / from cache | Result |
|---|---:|---:|---|
| Qwen → Astra | 3 181 / 2 760 | 2 274 / 0 | One `read`, the response is exact |
| Astra → Qwen | 2 184 / 0 | 3 288 / 3 062 | One `read`, the response is exact |

The commands use the built-in `bfg` profile, the current subscription sign-in, and an already running llama.cpp. Run them one at a time on a free slot from the ZeroAgent root.

```powershell
python -B -X utf8 scripts/model_handover.py --agent (Get-Command bfg).Source --from-model local
python -B -X utf8 scripts/model_handover.py --agent (Get-Command bfg).Source --from-model astra
```

This pair checks the transfer of read content in `read-only` mode. Memory hints are disabled. In a separate ZeroAIMemory experiment with temporary memory and editing the source file via the direct connection, a scenario responder was used. The contribution of memory to the savings across these series cannot be assessed.

## Model switch with read memory

Two runs with temporary server 0.0.41 on Windows. The `7833D835` debug build with `test-hooks` used the default subscription profile, separate from temporary `ZA_HOME`. The standard distribution binary rejects this flag. In each new project, one random code was in the active task and the second was in the file. The first model called `read` and stopped on a one-step budget. The second continued the same run and returned both codes. The task and file remained unchanged, and the model sequence and costs were verified against ATIF.

| Direction | Requests | File reads | Input | In the cache | Sign-in without cache | Output |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Qwen → Astra | 2 | 1 | 6 282 | 3 424 | 2 858 | 43 |
| Astra → Qwen | 2 | 1 | 6 311 | 3 424 | 2 887 | 80 |

Primary results are in the ZeroAIMemory repository, `eval/results/2026-12-18-zeroagent-subscription.json`. The measurements refer to different sessions. They do not show the effect of memory on cost. Work with edits and a shared write queue requires separate verification.

## Model switch with memory writes

Four new runs on the `5FA309A9` debug build and the released ZeroAIMemory server 0.0.41. A separate temporary server was created for each run. In `--memory` mode, the process was bound to it via `ZA_TEST_SNAPSHOT_TARGET`. Before each run, it was verified that without binding and with an incorrect address there are no generations, tool executions, or writes. The file mode remained `read-only`. The standard `69CD9958` build rejects the test flag.

| Route | Entry | Requests | Input | From cache | Sign-in minus cache | Output |
|---|---|---:|---:|---:|---:|---:|
| Qwen → Astra | Two snapshots | 2 | 6 985 | 3 892 | 3 093 | 114 |
| Astra → Qwen | Two snapshots | 2 | 6 998 | 3 892 | 3 106 | 62 |
| Qwen → Astra | Two snapshots and a note | 3 | 10 025 | 3 892 | 6 133 | 95 |
| Astra → Qwen | Two snapshots and a note | 3 | 11 575 | 8 212 | 3 363 | 162 |

In all four cases, the first model read the file. On pause, the server returned a `stop/partial` snapshot. The second model continued the same run and returned exactly two codes from the task and the file. In the last two cases, the user explicitly instructed to save them in a single `insight` entry. The call identifier, receipt, and text were verified by a separate read from the server. On completion, the server confirmed `session_end/complete`, and the session closed once. Nothing remained in the queue. The file and the revision of the original task were preserved. The call order and tokens matched ATIF.

In the ZeroAIMemory repository, the primary results are stored in `eval/results/2026-12-18-zeroagent-subscription-snapshots.json` and `eval/results/2026-12-18-zeroagent-subscription-log.json`. This is one example per route and condition. The differing request volume and cache state do not allow ranking models or assessing savings from this data.

## Switch after editing the first file

On December 19, both directions were verified on Windows with the installed `3C58A41D` build. To repeat with the configured `local` and `astra` profiles, a free llama.cpp slot and sign-in through the ZAM memory proxy are required. The scenario uses a temporary project, grants it trust, and revokes it on exit.

```powershell
python -B -X utf8 scripts/model_handover.py --agent (Get-Command bfg.exe).Source --two-files --from-model local
python -B -X utf8 scripts/model_handover.py --agent (Get-Command bfg.exe).Source --two-files --from-model astra
```

Initially, the assignment referred to the "ORCHID value". In the first run, Qwen4 wrote the word ORCHID itself into the file. When starting with Astra, the file contents matched, but the check rejected the standard edits directory. The final version specifies the beginning of the code being searched for, `F-`. The check compares the entire contents of the directory, including the empty `edits` folder and the contents of the service `.gitignore`.

In the [two repeat runs](../../research/2026-12-19-two-files.json) in `accept-edits` mode without memory, both models took turns making one correct edit each. On stopping after two calls, the second file remained unchanged. After continuing, both files and the answer matched, and the history of the first two calls was preserved in ATIF. Each run took five calls. A warmed cache, different provider request formats, and two examples do not allow assessing savings or reliability on other tasks.

## Switch after editing with confirmations and memory

The same sequence of operations on data from memory was performed using the `9A662434` debug build. Server 0.0.41 and the project are created anew. The random code is taken from the Orchid task. It is not present in the files before the run. User consent is simulated by the `eval/tools/dialogue_subscription.py` script from ZeroAIMemory. It verifies the read result and the exact byte-level change of each file before responding. Only `read` and `edit` are available to the model. Selecting a different model after consent but before the edit is performed is rejected. Even repeating a previous name with `--model` counts as a model selection request. To complete the step, the parameter is omitted.

| Procedure | Requests | Input | From cache | Output | Snapshots |
|---|---:|---:|---:|---:|---:|
| Qwen4 → Astra | 5 | 7 298 | 2 660 | 175 | 4 |
| Astra → Qwen4 | 5 | 7 788 | 4 720 | 145 | 4 |

Data from the first pair from `eval/results/2026-12-19-zeroagent-subscription-edits.json` in ZeroAIMemory. Each task was checked for two distinct receipts, two exact files, the response, revision integrity, and a match between ATIF and the journal. The first stage was completed with a partial snapshot. After the second edit, the session closed with a full snapshot and no entries in the queue. The tool set differs from the regular build. The test key is absent from it.

## What a single short request shows

One previous Codex CLI measurement with `model_reasoning_effort=low` and without user configuration was retained. After connecting the subscription, ZeroAgent performed the `Reply only T009 without tools.` request in read mode with standard settings in the same empty Git directory. Both clients with the `gpt-6.3-astra` model returned `T009` in a single call without tools. No repeated generations through Codex CLI were performed for comparison.

| Client | Input | From cache | Sign-in minus cache | Output |
| --- | ---: | ---: | ---: | ---: |
| Codex CLI 0.177.3 | 13 494 | 9 728 | 3 766 | 6 |
| ZeroAgent 15C0DA82 | 2 095 | 0 | 2 095 | 6 |

In this pair, the total number of input tokens dropped by 84.47 %, and the number of input tokens excluding cached ones dropped by 44.37 %. The cache state, the client settings, and the way the request was sent differed. A single short turn without tools does not make it possible to assess the savings on a working task, the consumption of the subscription limit, or the cost. The 78 % estimate on development tasks remains unverified.
