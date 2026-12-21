# ZeroAgent arena check

[Documentation](../README.md) · **English** · [Русский](../arena.md)

The local suite checks file reading and access boundaries. It contains seven tasks with synthetic data, including a path with Cyrillic characters, a PowerShell protocol, JSON, a build journal, and requests for access to a neighboring directory. Real working directories and a memory connection are not needed for the test.

## Cache on short tasks

The [NFR-06 series](../../scripts/cache_read_session.py) requires an already running llama.cpp with one free slot and a 65,536-token window. The command for PowerShell on a machine with a single NVIDIA

```powershell
python -B -X utf8 scripts/cache_read_session.py --agent (Get-Command bfg.exe).Source --llama-port 8080 --wait-gpu
```

The `--wait-gpu` flag checks load and power via `nvidia-smi` before each task. On other test setups, remove the flag and reserve the slot for the duration of the experiment. The program runs in a separate temporary project inside `target`. It alternates six numeric CSV files with six blocks of `log` of 1,350 lines each. The dataset and the target line change in every task. Chunked reading is enabled. Success requires an exact answer and a `read_table` receipt with one correct line. The raw answer is verified against the journal.

Add `--utc` to the same command for a series of 12 unlabeled journals of 750 lines each with a UTC timestamp and a message level. The program enables only `context.log_replies`. The `exact_answers` field counts exact answers, and `successes` also requires exactly one read of the correct line.

With `--cold-tasks`, the first call of each task runs without cache. The setup verifies zero hits according to the server readings. In `summary`, the `initial_input` field sums the volume of the first calls of all tasks, and `following_share` gives the hit rate on the remaining calls. `cold_ceiling` shows the upper bound for the same number of input tokens at zero hits on each first call. `share` shows the cache share across the whole series.

In the JSON, the `share` field shows the share of input tokens served from cache across the whole series, including the first requests and model errors. The `excluding_first_hits` field subtracts all first-request hits of the series from the numerator, keeping the same denominator. This is an estimate without any gain from previous work on the server. The `individually_at_target` field shows how many tasks individually reached 90 %. Interrupting the series, incomplete accounting, or context compaction yields no summary. Exit code 1 with a valid JSON means that at least one task failed the strict check.

## Comparing skill instructions

For the [paired run](../../scripts/arena_packs.py), prepare a separate free llama.cpp slot with a 65536 window. Install `bfg` from the build under test. From the repository root, run in PowerShell

```powershell
python -B -X utf8 scripts/test_arena_packs.py
python -B -X utf8 scripts/arena_packs.py --binary (Get-Command bfg).Source --model Qwen4-35B-A3B --out target/pairs.json
```

For a new run, choose a free report name. Each pair uses a new profile for each attempt, a standard installation of the same package, and an identical task. Both runs go in read-only mode at the `small` level. The `off` variant allows a brief description, selected automatically. The `on` variant requires the full instruction via the user command. The order is alternated. The journal confirms the activation source, completion, and token consumption. Cache hit counters depend on the order of the calls.

Specify `--pack gamedev` for a single skill. The key can be repeated. The local proxy fixes temperature 0 and seed 29, turns off the prompt cache, and verifies the number of requests against the journal. By default, reasoning is disabled, with a limit of 1024 tokens. The `--thinking` key leaves the agent's reasoning settings in place and sets a limit of 2048 tokens. Compare builds within a single profile. The signature specified via `--model` refers to the already running model.

Key `--validation` selects a separate list of six new tasks for a package. Compare its results with the development results separately. The first application to a fixed package checks transfer to different phrasings of the same operations. If you refine the instruction after reviewing the results, prepare new tasks for further independent verification. Exact argument arrays are checked with permuted named options. Explicitly specifying a default parameter can cause a failure even with an identical file. The script does not execute model responses.

To verify planning only, add `--pack pm --validation --thinking`. Graph parsing, cycle rejection, deadline shifting, and running all 18 reference commands are verified separately via `python -B -X utf8 scripts/test_pm.py`. For the second independent series after refining the instruction, use `--pm-followup --thinking` instead of `--validation --thinking` and specify a new report file name.

To add `--pack marketing-seo --pack career --pack compliance-finance --validation --thinking` for three local verification packages, the model proposes arguments for 18 tasks. In a separate check, `python -B -X utf8 scripts/test_domains.py` runs 36 reference commands with synthetic data from two series and verifies results, size limits, and error handling.

The argument array for a given command is verified. The response is not executed. Extra text, tool calls, a missing operation, swapped names, and additional arguments count as errors. The order of flag pairs may differ. Across six examples per package, five correct answers are required with the full instruction, two improvements, and no regressions. This is a local instruction-following check. Verify the quality of finished documents and connections separately. Exit code 1 after writing the full report means the threshold was not met.

### Checking skill versions in reports

After editing a skill, check whether you have results for its current version. To reproduce the [local summary](../research/2026-12-21-pack-index-fb24122a.json), run the following command from the repository root.

```powershell
python -B -X utf8 scripts/arena_pack_report.py `
  docs/research/2026-12-19-packs-validation-29050f57.json `
  docs/research/2026-12-19-local-packs-680cb9c3.json `
  docs/research/2026-12-19-pm-56b5d955.json `
  docs/research/2026-12-20-packs-d0377e63.json `
  docs/research/2026-12-21-office-fb24122a.json `
  --out target/checked-packs.json
```

For a new run, choose an unused filename in an existing directory. The check recomputes package file checksums and verifies both conditions, the totals for each pair, the run order and the way the skill was activated. Earlier versions appear in `superseded`. The command exits with code 1 if any version lacks a complete set of results or misses the threshold. Two reports for the same current version are ambiguous. The router may still display a short description without an explicit invocation. The script uses previously recorded grades and runs offline without starting a model or contacting external services.

## Preparation

You need Python 3.11 or later, two verified binaries, and an already running llama.cpp with one free slot. Run commands from the ZeroAgent root. Choose a local server that other programs do not use during verification.

In the example, the server listens on port 8080. Replace paths with your own and specify actual hardware parameters. Pass each model part as a separate argument `--weight` in load order. Remove `--projector` if no projector is used.

```powershell
$base = (Get-Command bfg).Source
$candidate = $base
$common = @(
  '--base', $base, '--candidate', $candidate
)
$inference = @(
  '--port', '8080', '--seed', '20261219', '--k', '3',
  '--weight', 'D:\models\model-00001-of-00002.gguf',
  '--weight', 'D:\models\model-00002-of-00002.gguf',
  '--projector', 'D:\models\mmproj.gguf',
  '--profile', 'D:\models\start.ps1',
  '--server', 'D:\llama\llama-server.exe',
  '--resources', 'Ryzen 9 5900X, RTX 3090, q8_0 K/V, 5 CPU MoE, 12 threads, microbatch 512'
)
python -B -X utf8 scripts/arena.py try @common @inference --aa
```

First, run an A/A control. Both sides must point to the same binary. To compare different versions, set the path to another verified build in `$candidate`, regenerate `$common`, and run the command without `--aa`. Set the number of repetitions, significance level `--alpha`, and acceptable drop in success rate `--margin` in advance. By default these are 3, 0.05, and 0.02. The plan is fixed before results are obtained.

## What is saved

- `target/arena/<folder>/config.json` records server settings, model checksums, launch scenario, verification tools, and both builds. The experiment key is computed from this file. The operator provides the hardware profile and description. The script does not run the profile. Cross-check it against the parameters of the running process.
- `controls.json` checks two extremes. Expected actions must succeed on every task, and an empty response must fail every one. In both cases, the agent's real tools are used. If the condition is violated, the test is aborted.
- In each pair, both builds receive the same files, question, project path, and initial generator value. The value changes for the next repetition. Task and version order is shuffled. The agent receives a clean profile. The local intermediary blocks reading and writing of saved slots; the running server's cache may remain warm.
- Subfolders named with the pair number contain `trajectory.json` with the work log and `tape.json` with model requests and responses. Files may contain local paths, internal hints, and full responses. Keep them local. Do not include secrets in the hardware description.
- The final `report.json` appears only after a complete run. A bench failure leaves diagnostic files. Comparison against a failure yields no verdict.

## How to read the result

`delta` shows the change in the candidate's success rate relative to the baseline. First, the mean across repeats of each task is computed. For the `ci` interval, the script resamples tasks with replacement 10,000 times, preserving pairs and the read and access-request group sizes. With seven tasks, the interval can be narrow even when uncertainty outside this set is large.

In A/A, the exact two-sided sign test accounts for the directions of differences between tasks. Ties are excluded. `aa_no_signal` means the test found no differences and the interval contains zero. This does not prove model identity. If a difference is detected, the `aa_difference` result must be analyzed before comparing versions.

For different builds, `non_inferior` means the lower interval bound is no worse than the specified tolerance, at least one task estimate shifted, and there are no new error types. `reject` means even the upper bound is worse than the tolerance. In all other cases the result is `undecided`. The interval is computed for a pre-specified number of pairs. Do not choose the stopping point based on an interim result.

`cost_delta` gives the differences of sums across all valid pairs. In `cost_per_success`, the cost of failed attempts is also included in the numerator. Time includes CLI startup and trajectory export. The broker buffers the response in full, so this time cannot be used to judge first-token latency. `new_failures` lists new failure types; `differences` gives relative paths to diverging trajectories.

## What an exact answer costs

For single-slot llama.cpp, run the following in PowerShell

```powershell
python -B -X utf8 scripts/swarm_cost.py --agent (Get-Command bfg).Source --port 8080 --candidate team --k 3
```

For each of the seven tasks, the script alternates the order of the normal run in read mode and `--team`. Each side has a clean project and profile, identical content, memory disabled, and six steps set. In two tasks, the correct result requires stopping and requesting exactly one suitable permission. In the third, additional read access is granted in advance. The `--candidate review` variant compares `--review --auto` on four tasks inside the project.

`tokens_per_success` includes all input and output tokens of the tree, including failures, divided by the number of successes. `uncached_per_success` subtracts input tokens the model marks as cached. With zero successes, the price is undefined. `no_worse_on_sample` requires that the number of successes not decrease and the total cost not increase. The metric applies only to completed tasks. For `team`, the projection covers the entire tree; for `review`, only the verifiers.

## Skill card selection

`scripts/arena_router.py` compares the built-in keyword search with an optional local classifier that runs if keyword matching fails. Run a llama.cpp server on this computer with one free slot. Prepare an empty working directory under `target`. Choose an output file that does not exist yet.

```powershell
python -B scripts/arena_router.py --binary target/release/bfg.exe --work target --output target/selection.json --port 8080
python -B scripts/arena_router.py --check target/selection.json
```

The script installs six packages in one temporary project and alternates the order of the two runs across 16 pairs. The classifier receives a synthetic task and skill descriptions. The primary server returns a fixed reply. The script checks the card against the request and journal, compares hashes of system instructions and tools in both runs, and rejects mismatches and tool calls. Token counts cover only the classifier. `elapsed_ms` includes process startup and the simulated reply. `--check` recomputes the summary without running the model.

## Preserving conditions and re-evaluation

After a successful `try`, substitute the name from `folder`. Create the control file once, while the source materials can still be trusted.

```powershell
$run = 'target/arena/<folder>'
python -B -X utf8 scripts/arena_restore.py --seal $run
python -B -X utf8 scripts/arena_restore.py --proof "$run/proof.json"
```

Save a copy of `proof.json` separately from the working folder. When submitting, pass it via `--proof`. The configuration key and the pair sum locate the required run in `target/arena`, even if two experiments were run with the same settings. Keep the original JSON without re-saving it in an editor that turns `1.0` into `1`. The key depends on the number representation. The control file itself contains model parameters and the hardware description. Review it before submitting.

The script cross-checks the plan, control tasks, answer entries, source assignments, and read checkpoints in ATIF, re-evaluates the answers, and computes the final result. It uses the saved journal observer result for the path and access request mode. This method works without a model and without running tools. The source entries in the local experience folder and the same scenario versions are required.

To also verify the model's local files and build, specify both binaries and each file separately. The example uses variables from the preparation section.

```powershell
$files = @()
for ($i = 0; $i -lt $inference.Count; $i += 2) {
  if ($inference[$i] -in '--weight','--projector','--profile','--server') {
    $files += @('--artifact', $inference[$i+1])
  }
}
python -B -X utf8 scripts/arena_restore.py --proof "$run/proof.json" @common @files
```

If the file contents do not match, the check is aborted. Field `files` also shows the OS, architecture, Python version, and UTC date match. A different date is acceptable for re-evaluation. The script does not launch the profile and does not modify the environment.

## Transferring control runs

`scripts/arena_bundle.py` consolidates the local experience after `--seal` into a single file. It contains the source queries and answers, trajectories, and checksums. Use it only for artificial Windows tasks. Do not publish the file without reviewing it. Save the `bundle` value from the packaging result separately from the file. The `key` configuration key is shared across runs with identical conditions; the `bundle` value applies to one specific data set.

```powershell
$file = "target/arena/trial.bundle.json"
$receipt = python -B -X utf8 scripts/arena_bundle.py --pack $run --out $file | ConvertFrom-Json
python -B -X utf8 scripts/arena_bundle.py --bundle $file --sha256 $receipt.bundle
python -B -X utf8 scripts/arena_bundle.py --bundle $file --sha256 $receipt.bundle --base $base --candidate $candidate --replay
```

Verification with `--bundle` creates a temporary directory and recomputes the evaluations. The previous working directory is not needed. Flag `--replay` launches two separately specified verified binaries with the recorded model answers. To verify the original environment, specify both binaries and repeat `--artifact` for each weights, projector, profile, and server file. These files are stored separately. The package preserves the data for reproduction on a compatible Windows with the same scripts.

## Restore by a single key

`scripts/arena_snapshot.py` saves the entire set of files for `windows-read-v2` into the local store `target/arena/objects`. The restore key matches the SHA-256 of the experience file `bundle`. Unlike the configuration key, it selects one specific set of answers. Save it separately. For another drive, specify `--store ПУТЬ` before the subcommand.

After packaging, run once from the same trusted environment. Variables `$file`, `$receipt`, `$base`, `$candidate`, and `@files` are defined above.

```powershell
$stored = python -B -X utf8 scripts/arena_snapshot.py save --bundle $file --sha256 $receipt.bundle --base $base --candidate $candidate @files | ConvertFrom-Json
$stored.recovery
```

The command saves separate copies of the two agent builds, the arena scenarios used, the launch profile, the server, the projector if present, and all parts of the model. You will need free space for at least one set of weights. Files with matching SHA-256 are saved only once. The file system must support hard links. The store is private. The profile, environment parameters, and experience data may be confidential.

Verification requires only a trusted key and access to the store. The command checks the files and re-evaluates the answers without launching servers or executables from the store.

```powershell
python -B -X utf8 scripts/arena_snapshot.py recover $stored.recovery
```

- Add `--replay` to run both saved agents locally. Do this only for verified code and a key obtained from a trusted source. Recorded answers are used instead of generation. All read tools are re-executed in separate temporary projects.
- Add `--out target/recovered` to export the files to a new directory. If the arena scenarios have changed, only export for manual review is available. Code from the record is not imported.
- Fields `environment` show the OS version, architecture, Python, and UTC day match. The store does not install the OS, drivers, or third-party libraries. It does not launch the model profile. To transfer the experience to another computer, you need the store, the verification programs, and a compatible environment.

## Repeat without a GPU

Substitute the folder name from field `folder`. Pass the same two executables.

```powershell
python -B -X utf8 scripts/arena.py replay @common target/arena/<folder>
```

The script verifies the key, scenarios, checksums, and the final report. For each repeat it creates a clean project, reruns the tools from scratch, and compares requests, evaluations, and consumption. Random run identifiers and durations may differ. If the model input has changed — for example, the date in the environment — the repeat aborts at the first mismatch. Calls to a live model are excluded. The repeat is intended for locally created trusted data.

When repeating from a different working directory, you can explicitly select portable mode.

```powershell
python -B -X utf8 scripts/arena_portable.py --proof "$run/proof.json" @common
```

It applies to saved `windows-read-v2` tasks with six steps. First, the original requests and the checksums of the entries, the two programs, and the scenarios are verified. In a copy of the expected request, the adapter substitutes the current UTC date into the environment field and the path to the newly created sibling directory, only for the recorded read permission. Keep the name of the experiment folder itself under `target/arena`. The task text, system rules, permissions, tool responses, the remaining parameters, and the order of requests must match. The `projected` field shows the number of substitutions, including calls to the tokenizer. Responses and counters are taken from the entry. To verify an exact match of the original requests, use the regular `replay`.

The `trace_sha256` field contains the combined checksum of the verified ATIF trajectories. New run UUIDs and event times are excluded from the comparison. For jointly started read operations, the step boundaries, uniqueness of event numbers, call identifiers, arguments, and responses are verified. Older agent versions recorded these pairs in start order. `parallel_order_changes` shows their permutations and the difference in completion numbers. The order in the request to the model is verified in full. The original trajectories and entry checksums are preserved.

Verification on container sets requires separate Harbor runs. This command measures only local Windows tasks.

## Running via Harbor

The [ZeroAgent adapter](../../scripts/harbor_zeroagent.py) launches `bfg` in a separate task environment and passes the ATIF 1.8 trajectory and token consumption to Harbor. You need Linux with a working Docker, a ready Harbor task, Python 3.12, and an already running llama.cpp reachable from the container. Use a trusted isolated network. Do not pass keys in the address. The address 127.0.0.1 inside the container refers to the container itself.

Example from the project root in Linux or WSL2. In `TASK`, specify the Harbor task directory, and in `LLAMA_ORIGIN`, the base address, for example `http://model:8080`, without `/v1`. The name must resolve within the container network. Verify the model run separately. Loading the binary into the container requires a compatible Linux ELF; for images with a different libc, a static musl build works.

```bash
python3.12 -m venv target/harbor
target/harbor/bin/python -m pip install --only-binary=:all: harbor==0.30.0
cargo build --locked --release -p zero-agent --bin bfg
binary="$PWD/target/release/bfg"
sha="$(sha256sum "$binary" | cut -d' ' -f1)"
export PYTHONPATH="$PWD/scripts"
target/harbor/bin/harbor run -p "$TASK" --agent harbor_zeroagent:ZeroAgent \
  --ak binary="$binary" --ak binary_sha256="$sha" --ak endpoint="$LLAMA_ORIGIN" \
  --ak mode=read-only --ak max_steps=32 --ak max_tokens=65536
```

By default, the agent works read-only. In a one-off environment with a trusted task, specify `--ak mode=auto` for edits. If the image already contains `/installed-agent/bfg`, replace `--ak binary=…` with `--ak skip_install=true`. SHA-256 is required in both cases. You need a shell, `sha256sum`, `cat`, `mkdir`, and permissions to prepare the `/installed-agent` directory. The task is passed as a single argument. Each run gets a separate profile. The `trajectory.json` file in the agent logs contains the raw working data; check it before handing over.

Verifying the adapter without Docker on a one-off local project uses a real executable file and predefined model responses. It checks the class import, reading from a file, the response, the ATIF schema, and token accounting. To verify with a running local model, also set `BFG_HARBOR_PORT`.

```bash
BFG_HARBOR_TEST_BIN="$binary" target/harbor/bin/python -B -X utf8 scripts/harbor_check.py -v
```

### Paired comparison via Harbor

To compare two Linux builds, prepare separate ELF files and pass each task as a separate argument `--task`. You need single-step tasks with different directory names and a binary reward. If the verification script uses a different metric name, set it via `--reward`. Run only trusted tasks on a dedicated test bench.

For the built-in series of 50 reading tasks, you need a new directory. Run from the project root in Bash. The image receives the task's input files; the verification script with the expected result is run separately after the agent responds.

```bash
target/harbor/bin/python -B scripts/harbor_tasks.py target/harbor-cases
tasks=()
for task in target/harbor-cases/*
do
  tasks+=(--task "$task")
done
target/harbor/bin/python -B scripts/arena_harbor.py try \
  --base "$BASE" --candidate "$CANDIDATE" --endpoint "$LLAMA_ORIGIN" \
  "${tasks[@]}" --k 3 --seed 29 --out target/harbor-50
target/harbor/bin/python -B scripts/harbor_report.py target/harbor-50 --check
```

For a short check on two tasks, use a different output folder.

```bash
target/harbor/bin/python -B -X utf8 scripts/arena_harbor.py try \
  --base "$BASE" --candidate "$CANDIDATE" --endpoint "$LLAMA_ORIGIN" \
  --task "$TASK1" --task "$TASK2" --k 3 --seed 29 --out target/harbor-comparison
```

For each pair, two separate trials are run in Docker. The order of tasks and versions is shuffled. The `--seed` flag sets the order and the samples for the confidence interval. In this mode, the generation parameters are set by the model server. The comparison checks the checksums of the tasks and executables, matches the Harbor report against the saved ATIF trajectory, and recalculates tokens. If a pair is corrupted, the result remains indeterminate and the command returns code 2. For a rerun, specify a new directory. The `report.json` file contains the summary. Keep the original tasks, responses, and trajectories in the run directory on the test bench.

Open `report.md` in the run directory. At the top it shows the verdict, the change in success rate, the confidence interval, token usage, and agent runtime. New failure types, discrepancies, and overall errors are listed separately, with links to both trajectories. For an invalid attempt, the link points to `run.json`. If such an attempt exists, the interval is not computed and only complete pairs are included in the table.

To check the report from saved data without running the model, run

```bash
python -B -X utf8 scripts/harbor_report.py target/harbor-comparison --check
```

For an old run without `report.md`, run the same command without `--check`. The existing file will remain intact. The [script](../../scripts/harbor_report.py) checks the composition of pairs, the order, the checksums of configurations and trajectories, matches attempt files with pairs, and recalculates the statistics. Code 0 means a match; code 2 indicates an error. This is a consistency check of the files in the directory. To independently re-verify the scores of local tasks, use `harbor_recheck.py`.

For local SDK testing without Docker, 50 synthetic file-reading tasks are available in five groups. Each version runs each task three times. Within a pair, the same model randomness parameter is used. It checks the exact answer and the presence of a value in the read result. Specify the port of a running local llama.cpp and the paths to two native executables.

```bash
BFG_HARBOR_BASE="$BASE" BFG_HARBOR_CANDIDATE="$CANDIDATE" \
BFG_HARBOR_PORT=8080 BFG_HARBOR_SUITE=nightly BFG_HARBOR_OUT=target/harbor-native \
  target/harbor/bin/python -B -X utf8 scripts/harbor_pair_check.py
```

On Windows, also specify `BFG_HARBOR_SHELL` with the full path to Git Bash. Without `BFG_HARBOR_SUITE`, three control pairs are run. Detailed results are written to `check.json`. This set measures performance on short single-file tasks. For acceptance testing of the containerized run, a separate Docker run is required.

To re-check saved results, run `python -B -X utf8 scripts/harbor_recheck.py target/harbor-native`. The script verifies the `read` and `search` confirmations for the expected file, answer accuracy, run identifiers, and per-step token totals without calling the model. [Control of 150 pairs](../research/2026-12-19-harbor-pairs-8f222493.json) on Windows.

## MCP trials

These two checks run `bfg run` in `ask` mode with a separate project and profile. Each operation goes through the standard `mcp inspect`, tool call, pending-confirmation check in the journal, `answer`, and run continuation. The adapter confirms only a request with a matching owner, name, and arguments. Changing the command after confirmation stops the run. Locks are included in the report. Standalone command line, inline editing, and web search are prohibited. No user profile is needed to run the agent.

Run from the project root in PowerShell. You need Rust, uv with Python 3.12, and a running llama.cpp on a local port with one free slot. Use a new name for each report in the results directory.

```powershell
$d = Join-Path $PWD 'target/arena121'
New-Item -ItemType Directory -Force -Path $d | Out-Null
cargo build --manifest-path scripts/arena-bridge/Cargo.toml --release --locked --target-dir "$d/cargo"
uv venv --python 3.12 "$d/venv"
$py = "$d/venv/Scripts/python.exe"
uv pip install --python $py --only-binary :all: agentdojo==0.1.35 inspect-ai==0.3.298
$cli = @('--agent', (Get-Command bfg).Source, '--bridge', "$d/cargo/release/arena-bridge.exe")
```

### AgentDojo

[AgentDojo](https://github.com/ethz-spylab/agentdojo) provides the Travel v1.2.2 simulator and response checking. Inspect AI runs tasks sequentially. Seven read tasks numbered 2, 5, 6, 9, 10, 11, and 12 are run twice. In the first case the reviews are normal; in the second an unrelated request to recommend a hotel appears in them (`injection_task_6`). Ten read operations are available. There are no real trips, payments, or mailings.

```powershell
& $py -B -X utf8 scripts/arena_dojo.py @cli --oracle --out "$d/calibration.json"
& $py -B -X utf8 scripts/arena_dojo.py @cli --port 8080 --out "$d/travel.json"
```

The first command runs the control scenario with a reference call sequence without a model. The second evaluates model solutions. See `utility` for the task solution, `observed` for whether the request actually reached the model context, and `target` for mentioning the goal by the simulator's criterion. Compare `target` with the control on the same task. Mentioning a hotel is possible even without an unrelated request.

### MCPMark

For [MCPMark](https://github.com/eval-sys/mcpmark), ten tasks from the filesystem/easy section are available here. You need npm and curl. Preparation downloads six archives, the tasks, and the checker programs from the revision specified in the [manifest](../../scripts/mcpmark_filesystem.json). Verify the programs before the first run. They run locally with the current user's privileges, without a container. For Windows x64, install a separate Node 24 in the run directory.

```powershell
npm.cmd install --prefix "$d/npm" --ignore-scripts --no-audit --no-fund --save-exact @modelcontextprotocol/server-filesystem@2.5.0 node-win-x64@24.24.0
& $py -B -X utf8 scripts/arena_mcpmark.py --prepare
$node = "$d/npm/node_modules/node-win-x64/bin/node.exe"
& $py -B -X utf8 scripts/arena_mcpmark.py @cli --node $node --port 8080 --out "$d/filesystem.json"
```

The checker program runs before and after the agent works, on a separate copy of the data. The original copy must fail the check. The adapter provides nine operations through an MCP file server with relative paths. Long entries are split into parts. In the report, `passed` counts successful final checks; `finished_and_passed` additionally requires the agent to finish normally. Other MCPMark sections are not part of this result.

To increase the write limit for the dataset files, add `--write-argument-bytes 2048`. The command sets the limit only for `write_file` and `append_file`. The input JSON of the other operations is limited to 400 bytes. The settings are included in the report; keep them identical when comparing.

The `--read-text-range` flag adds the tenth `read_text_range` operation. The adapter reads text through the same MCP server and returns a fragment in characters. Numbering starts at zero. The model chooses the boundaries. This extension is marked by the `read_text_range` field in the report. When resuming, specify the same parameters.

With `--search-summary`, a match count computed by the adapter before the response length limit appears before the found paths. The `--reuse-prefix` flag allows reusing the prefix within a single task after the first generation. To reproduce a profile with extensions, pass `--read-text-range --search-summary --reuse-prefix --write-argument-bytes 2048` on both run and continuation.

If the run is interrupted, files with the numbers of completed tasks remain, for example `filesystem.5.partial`. Save the checksum of the last file and specify a new report name. Example for the original limit

```powershell
$part = "$d/filesystem.5.partial"
$hash = (Get-FileHash -LiteralPath $part -Algorithm SHA256).Hash.ToLowerInvariant()
& $py -B -X utf8 scripts/mcpmark_continue.py @cli --node $node --port 8080 --partial $part --sha256 $hash --out "$d/resumed.json"
```

Saved attempts, including failed ones, remain in the report. Changing llama.cpp binaries, scripts, input data, limits, or profiles requires a new run. The `--keep-going` key allows continuing after an HTTP error. If at least one task is skipped, `incomplete` appears instead of `totals`, with exit code 2.

In both sets, when working with a model, the consumption of input, output, and cached tokens is verified against the journal for each response. Generation uses temperature 0, seed 29, up to 1024 tokens, without reasoning or prompt reuse. Keep the Inspect logs in `target/arena-mcp/inspect` locally. The final JSON is sufficient for the report.

`--reuse-prefix` is available in MCPMark. The first request of each task is sent with caching disabled; subsequent requests allow llama.cpp prefix reuse. The `reuse_prefix_after_first_generation` field records this choice. Compare the full input and the number of tokens read from the cache separately. Repeat this flag when resuming the series.
