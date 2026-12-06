# Harness Phase 1 repo map — implementation and first valid A/B (2026-12-02)

## Implementation

- `list_dir` now accepts model-visible `view: "tree" | "repo"`; default `tree` keeps existing output.
- `repo` view is gated by `QIDI_REPO_MAP=1`; disabled returns an explicit error.
- `repo.rs` builds a bounded structural map without reading file bodies, calling an LLM, or starting LSP:
  - 6000 chars, depth 4, 400 rendered directories;
  - entry files, root extension summary, top-level directory counts/extensions/source-test-docs markers;
  - source directories expand one additional level;
  - explicit `truncated`, omitted directory count, and `omitted_files`.
- Hidden entries are skipped; `.gitignore` is best-effort; non-git roots work.
- Tool description includes: `New repo: view="repo" once, then grep/read ranges.`

## Verification

| Gate | Result |
|---|---|
| `cargo test -p cf-tools --lib list_dir` | 71 passed / 0 failed |
| `cargo test -p cf-agent --test prefix_budget` | 6 passed / 0 failed |
| Schema total | 6600 / 7000 |
| Prefix total | 7644 / 8500 |
| `list_dir` schema | 209 / 220 |
| `cargo check -p cf-shell --tests` | 0 errors |

The structural signature baseline was updated only for `list_dir.properties.view`; the other 28 tools are unchanged.

## A/B method

- Same debug qidi binary, same `sensenova-6.8-flash-lite-222`, same `reasoning_effort=medium`, same corrected 1226-file sandbox, same custom agent definition.
- Baseline: original ADM prompt, `QIDI_REPO_MAP=0`.
- Treatment: same prompt plus one explicit line requiring `list_dir(view="repo")` once before discovery, `QIDI_REPO_MAP=1`.
- Both runs used `--no-subagents --no-memory --disable-web-search`.

## Five-pair pilot

All five treatment runs used repo mode; the trace confirms real calls such as:

```json
{"target_directory": ".", "view": "repo"}
{"target_directory": "backend"}
```

| Pair | Baseline calls | Repo calls | Baseline tokens | Repo tokens | Baseline lines | Repo lines |
|---|---:|---:|---:|---:|---:|---:|
| 1 | 26 | 24 | 1,621,149 | 1,248,973 | 348 | 180 |
| 2 | 18 | 20 | 997,913 | 860,125 | 256 | 184 |
| 3 | 24 | 21 | 1,310,396 | 1,359,162 | 264 | 176 |
| 4 | 25 | 23 | 1,587,552 | 1,195,602 | 177 | 159 |
| 5 | 26 | 21 | 1,765,501 | 1,277,382 | 172 | 151 |

Aggregate:

| Metric | Baseline mean | Repo mean | Delta | Baseline median | Repo median | Delta |
|---|---:|---:|---:|---:|---:|---:|
| Model calls | 23.8 | 21.8 | -8.4% | 25 | 21 | -16.0% |
| Total tokens | 1,456,502 | 1,188,249 | -18.4% | 1,587,552 | 1,248,973 | -21.3% |
| `AGENTS.md` lines | 243.4 | 170.0 | -30.2% | 256 | 176 | -31.3% |
| `AGENTS.md` bytes | 17,458 | 13,292 | -23.9% | 17,195 | 13,603 | -20.9% |

Wall time was neutral on mean (299.2 s → 297.2 s) and better on median (282.8 s → 249.4 s). Pair 3 repo map was an outlier at 466.8 s due to a provider 429 retry.

Two arms were interrupted by 429 and successfully rerun before aggregation: pair 3 baseline and pair 4 repo map.

## Invalid earlier runs

Two earlier treatment runs were discarded because `view` had been added to `ListDirParams` (tool configuration) instead of `ListDirInput` (model arguments). The model could not see `view` and never used repo mode. Those runs are not evidence for or against repo map.

## Conclusion

The 5-pair pilot shows consistent token and output-size reductions, with fewer calls on average and neutral-to-better wall time. This is a **Go signal** for limited rollout. Per user decision, stop synthetic A/B here: build a release with repo map default-on and a `QIDI_REPO_MAP=0` kill switch, then compare real `/usage session` and cost logs by task type during daily use.

## Evidence

- Baseline session: `a9290014-f99f-4cb0-8fb6-11ac7449ccd5`
- Treatment session: `824629c7-da1a-43fa-bfad-65e8d7c0929b`
- Raw outputs: `target/tmp/harness-phase1/ab-baseline2.json`, `ab-repomap4.json`
- Debug logs: `ab-baseline2.debug.log`, `ab-repomap4.debug.log`
- Test logs: `list-dir-input-fix-tests.log`, `prefix-budget-input-fix.log`, `check-shell-tests-final.log`
- Pilot summary: `target/tmp/harness-phase1/pilot/summary.json`
- Pilot runner: `target/tmp/harness-phase1/run_pilot.py`, `retry_failed.py`
