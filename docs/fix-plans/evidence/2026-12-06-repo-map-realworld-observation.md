# Repo map real-world observation (2026-12-05 to 2026-12-06)

## Scope and method

- Source: `~/.qidi/logs/unified.jsonl`, window `2026-12-05T14:17:46.768Z` to `2026-12-06T03:16:33.325Z`.
- Six sessions appear in the window. The current observation session (`01a20801...`) is excluded from task aggregates because it is the measurement session itself.
- Metrics are computed from `shell.turn.inference_done`, `shell.turn.inference_failed`, `shell.turn.inference_retry`, and `harness.task.cost.detail` events.
- Repo-map adoption is checked from actual `list_dir` tool-call arguments in each session’s `chat_history.jsonl`, not from summary text.
- Reproducible script and snapshots: `target/tmp/repo-map-realworld/analyze.py`, `summary.json`, `summary.md`.

## Task aggregate (five non-observation sessions)

| Metric | Value |
|---|---:|
| Successful model calls | 395 |
| Failed model calls | 4 |
| Retry events | 37 |
| Completed tools | 436 |
| Tool errors | 8 (1.8%) |
| Prompt tokens | 122,696,894 |
| Cached prompt tokens | 108,425,472 |
| Completion tokens | 244,062 |
| Total tokens | 122,940,956 |
| Cache hit ratio | 88.37% |
| Permission denials | 0 |

Total tokens are not equivalent to billed cost because the cache-hit ratio is high.

## Per-session view

| Session | Project | Calls ok/fail | Tools | Total tokens | Cache | Wall window | list_dir repo/tree |
|---|---|---:|---:|---:|---:|---:|---:|
| `01a24690` | quant-platform | 46/0 | 64 | 3,215,836 | 45.94% | 863.5s | 0/0 |
| `01a24572` | qidicode | 12/0 | 14 | 1,470,131 | 64.44% | 523.8s | 0/0 |
| `01a23999` | quant-platform | 108/3 | 102 | 65,309,183 | 87.72% | 40,009.1s | 0/1 |
| `01a24464` | qidiwork | 86/1 | 97 | 30,888,757 | 87.86% | 44,382.9s | 0/0 |
| `01a248fd` | quant-platform | 143/0 | 159 | 22,057,049 | 98.76% | 1,678.3s | 0/2 |

The two long sessions are partial windows over multi-hour work, not single-task durations.

## Repo-map adoption

- User environment `QIDI_REPO_MAP=1` is set, and current qidi processes started after the setting.
- Manual verification from the current session succeeded: `list_dir(view="repo")` returned a compact map in **1,397 bytes / 410 estimated tokens / 270 ms**.
- Organic adoption in the five task sessions: **0 repo calls / 3 list_dir calls**. All three were default tree listings of narrow subdirectories.
- The repository-exploration session `01a248fd` used 56 `grep`, 50 `run_terminal_command`, 29 `read_file`, and 2 tree `list_dir` calls, but no repo map.
- The current tool schema description is only `Output view: tree (default) or repo.` It does not explain when repo view is preferable. This is a plausible adoption barrier, not yet a proven root cause.

Conclusion: the switch works, but real-world benefit cannot be measured until the model actually uses repo view.

## Reliability and failure signals

- 36 of 37 non-observation retries were `opencode-go` HTTP 503 `no usable credential`; the remaining retry was an `opencode-go` HTTP 502.
- Four terminal inference failures: two user/request cancellations and two `opencode-go` 503 failures.
- Eight tool errors: two `search_replace` “string not found” misses and six terminal `exit: 1` results from process/hash checks. No permission denial was recorded.
- The dominant reliability problem is therefore the `opencode-go` channel, not repo map or the unified-log writer.

## Context and compaction

- No compaction checkpoints were created in the five task sessions during the observed window.
- Context peaks were approximately 615k tokens (`01a23999`), 410k (`01a24464`), and 276k (`01a248fd`), with reported window usage of 60%, 33%, and 27% respectively. They had not reached the observed compaction threshold.

## Global guidance update (2026-12-06)

The user confirmed the guidance must be global. The model-visible `list_dir` parameter description now says:

```text
Directory path, relative to the workspace root or absolute.
Output view: tree (default) for known subdirectories; repo for first-pass workspace exploration.
```

Validation:

- `cargo test -p cf-tools list_dir`: 71 passed / 0 failed.
- `cargo test -p cf-agent --test prefix_budget`: 6 passed / 0 failed.
- `list_dir` schema ledger: 219 / 220 tokens.
- `cargo check -p cf-tools`: 0 errors.
- rustfmt and `git diff --check`: passed.

Global memory:

- `C:\Users\ASUS\.qidi\memory\REPO_MAP.md` contains the cross-project repository-exploration preference.
- `memory_search` returns it as a global source with score 1.00.
- The existing `MEMORY.md` has pre-existing invalid UTF-8 bytes; a test append was restored from backup, and the final rule lives in the valid `REPO_MAP.md` instead.

No project `AGENTS.md` or CLI help was changed. The release was built and smoke-tested on 2026-12-06:

- Binary: `target/release/qidi.exe`
- SHA256: `834d0eff4e7be9a19a75071b05bab4656c6de851da7fdc13bf232a8e00a9fb64`
- Version: `qidi 0.1.220-alpha.4 (7b4946a9) [alpha]`
- Build time: 14m36s
- `--version` / `--help`: passed
- Previous binary: `target/release/qidi.exe.pre-global-repo-map-20261206`

Running processes must be restarted to load the new tool description.

## Correction (2026-12-06 21:22)

The earlier “0 organic repo calls” conclusion was incomplete: the first scan only covered qidicode session directories and missed Temp/model-agent-probe and competition-repo sessions.

A fresh cross-project scan of the `2026-12-06T12:15:45Z`–`2026-12-06T13:19:42Z` unified-log window found:

- 42 completed `list_dir` calls: **10 repo / 32 tree**.
- 7 of 9 sessions used repo at least once.
- All 10 repo calls succeeded; 2 tree calls errored.
- Repo output averaged 797.9 model-visible bytes (median 997, range 229–1174).
- Tree output averaged 2,097.7 bytes (median 492.5, range 117–10,078); tree includes many narrow subdirectory listings, so this is not a controlled benefit comparison.

Examples include `target_directory="."`, `view="repo"` and repository-root `view="repo"` calls in the model-agent-probe and competition sessions.

Conclusion: adoption is real and non-zero. The remaining question is task-level benefit, not whether the feature is used.

## Task-level evaluation (2026-12-06)

A fresh evaluation covered nine sessions in the latest unified-log window:

- 253 successful model calls, 0 failed model calls, 507 completed tools, 14,336,876 total tokens.
- 7/9 sessions used repo; 10 repo calls all succeeded.
- Repo was the first tool call in all seven adopting sessions, followed by tree/grep/read on known subdirectories.
- Root-tree comparison: one root `tree` call returned 10,078 model-visible bytes; repo calls returned 229–1,174 bytes (average 797.9). For root orientation, repo is about 92% smaller than that tree listing.
- Final outputs were detailed, file-cited reports; no quality regression or repo-caused failure was observed.

Representative sessions:

| Session | Task | Repo/tree | Model calls | Tools | Total tokens | Result |
|---|---|---:|---:|---:|---:|---|
| `01a24b4e-cfea` | MoFix intent/router audit | 1/2 | 28 | 48 | 1.32M | detailed gap report |
| `01a24b4e-cfec` | workflow/checkpoint audit | 1/4 | 31 | 60 | 1.04M | detailed failure-mode report |
| `01a24b6a-e2d` | competition plan review | 4/7 | 17 | 81 | 1.00M | upgraded plan |
| `01a24b6a-e384` | competition plan review | 1/6 | 14 | 50 | 0.63M | scored plan |
| `01a24b79` | coding-spec audit, no repo | 0/3 | 23 | 42 | 0.87M | detailed audit |

Limitations: these are observational sessions with different tasks/models, not a controlled A/B. Total session tokens cannot be attributed to repo map alone. The direct root-output comparison and the consistent root→subdirectory usage pattern support keeping the feature enabled, but do not establish an exact global token-saving percentage.

Verdict: **keep repo map enabled; stop adding adoption prompts for now.** On 2026-12-06 the code default was also changed to on: unset/`1`/empty/`false`/`no`/`off` enable repo view; only literal `QIDI_REPO_MAP=0` disables it. The next optimization should be chosen from the remaining bottleneck (Phase 2 reducer/evidence archive or opencode-go reliability), not from repo-map adoption.

Evidence: `target/tmp/repo-map-eval-20261206/summary.json`, `summary.md`, `analyze.py`.

## Local Qwen4 verification (2026-12-06)

- Added `qwen4-local` to the global model catalog: `http://127.0.0.1:18080/v1`, alias `qwen4`, backing model `Qwen4-35B-A3B-UD-IQ3_XXS` via llama.cpp.
- Ran the default-on release (`24e87a42...`) with `QIDI_REPO_MAP` explicitly unset, `effort=none`, and only the `list_dir` tool against a minimal fixture workspace.
- Actual tool sequence: `list_dir(view="repo")` on the workspace root, then `list_dir(view="tree")` on `src/`.
- Result: correctly reported `src/tools/list_dir.rs`; exit 0.
- A second run with `list_dir,grep,read_file` and default reasoning also passed in 347.2s: repo root → tree/grep → `read_file` → tree/read, with the same correct path and content-level confirmation.
- Wall time: 338.8s for the single-tool `effort=none` run and 347.2s for the three-tool run. The request carried about 7,583–9,023 prompt tokens; a direct 26-token API probe completed in 1.48s, so the qidicode harness prefix—not repo map—is the main local-model latency burden.
- Conclusion: default-on repo map works with local Qwen4. For practical local use, keep `effort=none` and a concise toolset; a future local-model prefix diet is warranted.

Evidence: `target/tmp/repo-map-qwen4-test/run-local-none.log` and session `eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee`.

### Existing private-mode shortcut (2026-12-06)

The desktop shortcut `QIDI 私密模式（本地 Qwen4）.lnk` launches `G:\ai-models\qwen4-private\qidi-private.cmd`. It already provides:

- isolated `QIDI_HOME=G:\ai-models\qwen4-private`;
- `qwen4-local`, `reasoning-effort=none`, web search disabled;
- `cf-tools-concise` / `use_concise=true`;
- fixed tools `read_file,list_dir,grep,write,Task`;
- short local-private system prompt;
- telemetry/remote fetch disabled and a reduced skills surface.

A clean workspace outside qidicode (so no repository `AGENTS.md` inheritance) completed the same repo-map task in **65.89s** with four model calls. Prompt tokens were **3,291 → 3,961**; tool sequence was repo root → tree/grep → read_file, and the correct path was reported. Evidence: `target/tmp/repo-map-qwen4-test/run-private-mode-clean.log`, private session `13131313-1313-4313-8313-131313131313`.

The earlier 5–6 minute runs were under `G:\qidicode` and inherited the large project `AGENTS.md`; they are not representative of the private profile. A standalone `--agent cf-tools-concise` run also passed in 209.8s with 3,363→3,790 prompt tokens, but its first cold call took 176.6s; the isolated private home/skills profile remains faster and more predictable. The existing private mode already meets the practical prefix-diet goal. Reuse it instead of building a duplicate profile; an optional later trim can target the remaining ~291 tokens above the original 3k target.

## Default-on release (2026-12-06)

- Binary: `target/release/qidi.exe`
- SHA256: `24e87a424256bc635b2796e7af7c0e02241f15e083c6b2fc88ce2bb8dea7d63e`
- Version: `qidi 0.1.220-alpha.4 (7b4946a9) [alpha]`
- Build time: 14m55s
- `--version` / `--help`: passed
- Previous binary: `target/release/qidi.exe.pre-repo-map-default-on-20261206`
- Tests: `cargo test -p cf-tools list_dir` 73/0; `cargo check -p cf-tools` 0; rustfmt/diff check 0.
- Independent audit: ACCEPT.

## Decision

1. Keep repo map default-on; real adoption and root-output savings are confirmed.
2. Reuse the existing desktop private-mode profile for local Qwen4 instead of building a duplicate concise profile.
3. Repair or switch the `opencode-go` channel; its 503 retry storm remains the largest cloud reliability issue.
4. Continue using real logs by task type; the next core optimization is Phase 2 reducer/evidence work, not more repo-map adoption prompts.

No code was changed for this observation.
