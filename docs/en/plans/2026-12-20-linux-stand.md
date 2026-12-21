# Dedicated Linux test host

[Documentation](../../README.md) · **English** · [Русский](../../plans/2026-12-20-linux-stand.md)

The owner requested this check on 20 December 2026. A test memory server runs on the host and must remain available. Use temporary directories and synthetic data for the comparison.

- [x] Verify the SSH key, available resources and bfg checksum. Test enrollment, redelivery after restart and revocation.
- [x] Register a separate Linux node from the Windows UI. Test a weekly task, receipt of results, baseline acceptance, cancellation and rejection after revocation.
- [x] Test Docker with a separate container and install Harbor 0.30.0 in an isolated Python environment.
- [x] Prepare 50 verifiable reading tasks using the same data as the local test environment. Check every expected number against its source task and ensure the image contains no separate answer key.
- [x] Run a pilot paired comparison in Docker. Verify the output, metrics, trajectories and reproducibility of the report. Keep single-build infrastructure checks separate from comparisons across builds. Both runs with the same build produced the correct answer. In the first pair with different builds and llama.cpp, both solved `config-active`. The report passed validation. The runs used 3,240 and 3,246 fresh input tokens. One pair is insufficient to compare quality.
- [x] Compare two builds and verify every pair, the interval estimate, token usage and links to discrepancies. Save only an anonymized summary. Check that the memory service is available and no test containers remain running.

## Docker test results for 20 December 2026

Across 50 tasks with three repetitions each, Harbor scored B1679690 at 149/150 and 338B0E59 at 147/150. All pairs qualified for analysis. The interval for the difference in success rates ranged from −4.67 to +1.33 percentage points and included zero. Total input and output usage was 1,066,000 and 1,039,689 tokens respectively. Fresh input rose from 83,625 to 84,488 tokens. Agent runtimes were 335.625 and 333.576 seconds. Including container setup, the full run took 5,718.5 seconds. Memory was disabled for these tasks.

The [anonymized report](../../research/2026-12-20-harbor-linux.json) contains checksums, four pairs with different scores and the validation result. The `python -B scripts/harbor_recheck.py КАТАЛОГ --docker` command rechecks the trajectories, token counts, final answer and read receipt. Usage matched for all 300 trajectories. In 0102-candidate, the last line was correct, but the log contained `</think>` before the tool call. The grader reads all of stdout. We kept the original score. This experiment validates the Docker adapter. Full arena acceptance tracks the remaining datasets and A/A runs separately.

The revised adapter requests `--final-only` from builds that support the flag. Linux build 69ED8E1D passed five scripted checks. Both sides completed a separate Docker pair on `source-switch`. Each used 6,481 input and 33 output tokens across two model calls. This check covers the new output format. The original scores stand.
