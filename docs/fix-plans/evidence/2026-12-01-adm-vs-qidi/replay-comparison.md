# ADM vs qidicode same-model replay — 2026-12-01

## Method

- Task prompt: extracted read-only from ADM session `3a2cc697-8107-4dea-a327-e08b1a525920` in `G:\quant-platform\.admAgent\admAgent.db`; the initial user prompt asks the agent to analyze the codebase and create/update `AGENTS.md`.
- ADM model: TUI alias `adm-models`, provider `admAgent`, actual backend `sensenova-6.8-flash-lite`, `reasoning_effort=none`.
- qidicode model: `sensenova-6.8-flash-lite-222`, verified from the subagent `summary.json` (`current_model_id`).
- Workspace: isolated source-equivalent copy of `G:\quant-platform`; the original workspace and ADM process were not modified.
- qidicode run 1: `orchestra-coder`, sandbox with 1163 files / 20.0 MB, completed.
- qidicode run 2: `general-purpose`, corrected sandbox with 1222 files / 41.3 MB, failed immediately on 429.
- qidicode run 3: `general-purpose`, same corrected sandbox after backoff, failed after 5 model calls on 429.
- No qidicode source code was changed for this experiment.

## Same-task metrics

ADM numbers are from its first completed turn only. ADM logs `input_tokens` as the uncached portion, so total input is normalized as `input_tokens + cache_read_tokens`.

| Metric | ADM first turn | qidicode run 1 | qidicode / ADM |
|---|---:|---:|---:|
| Model calls | 13 | 67 | 5.15× |
| Tool calls | 27 | 77 | 2.85× |
| Input tokens | 582,198 | 4,222,470 | 7.25× |
| Output tokens | 6,863 | 62,484 | 9.10× |
| Total tokens | 589,061 | 4,284,954 | 7.27× |
| Cache hit ratio | 87.77% | 94.71% | +6.94 pp |
| API duration | 766.1 s | 2,010.8 s | 2.62× |
| Wall duration | 786.2 s | 2,072.4 s | 2.64× |
| `AGENTS.md` size | 110 lines / 10,202 B | 237 lines / 21,311 B | 2.09× |

Additional qidicode run 1 facts:

- 67 model loops; 83 tool starts, 77 completed, 4 tool errors.
- Tools: `run_terminal_command` 57, `read_file` 21, `grep` 1, `search_replace` 1, `use_tool` 1, `search_tool` 2.
- TTFB p50 11.63 s, max 89.63 s; total TTFB 1,092.2 s.
- Reasoning tokens: 17,836.
- Final usage source: session `updates.jsonl`, `turn_completed` event.

## Findings

### 1. qidicode cache behavior is better

qidicode reached a 94.71% cache-read ratio versus ADM's 87.77%. This is consistent with the passive observation that qidicode already tracks stable-prefix hashes and tool-order invariants. The cache advantage is real and should be preserved.

### 2. qidicode used far more loops, tools, tokens, and wall time

On the same model and task, qidicode run 1 used 5.15× model calls, 2.85× tool calls, 7.25× input tokens, and 2.64× wall time. The largest driver is loop count plus context growth, not cache misses.

Contributing factors visible in the trace:

- ADM ran with `reasoning_effort=none`; qidicode produced 17,836 reasoning tokens.
- The qidicode run used `orchestra-coder`, whose system prompt and receipt discipline differ from ADM's general agent.
- qidicode preferred `run_terminal_command` (57/77 completed calls), often batching several shell operations per call.
- qidicode executed real backend/admin tests to verify commands; ADM primarily inspected files and wrote the document.
- Seven writes to `AGENTS.md` were denied by the configured permission rule before the agent used a shell-variable workaround.

### 3. qidicode output was more detailed, but not automatically better

qidicode produced 237 lines versus ADM's 110 lines. It included more test evidence, topology detail, and explicit caveats. The prompt asked for completeness over brevity, so size alone is not a quality failure. However, some qidicode statements were caused by sandbox omissions and must not be treated as product-quality findings.

### 4. The configured `AGENTS.md` deny rule blocks the exact task

The project permission config contains `Edit(**/AGENTS.md)`. The qidicode trace shows seven `Denied by permission policy` results across `run_terminal_command` and `search_replace`. The agent then bypassed the text match via a shell variable.

This is a configured security policy, not a qidicode code defect. For future AGENTS.md-generation benchmarks or tasks, the user should either grant a scoped allowance or run the final write manually. The agent should not bypass the policy.

### 5. Direct SenseNova access is currently less resilient than ADM's provider path

The corrected qidicode replay failed twice on 429:

- Attempt 1: failed before any tool call.
- Attempt 2: 5 model calls, 83,134 input tokens, 1,304 output tokens, 73.60% cache hit, 103.2 s API duration, then terminal 429.

ADM also hit 429s, but its round-robin/custom-provider path sometimes recovered after 1s/2s/4s backoff. This suggests qidicode's direct SenseNova entry needs either a relay alias with fallback or a more explicit rate-limit policy for this workload.

## Final result quality

**Verdict: ADM produced the better `AGENTS.md` for actual agent use; qidicode produced the more exhaustive technical draft.**

| Dimension | ADM | qidicode run 1 |
|---|---|---|
| Accuracy as delivered | Better: no sandbox-artifact claims | Worse: contains false "missing dist/assets/node_modules" claims caused by the copy filter |
| Completeness | Covers commands, architecture, testing, naming, CI, red lines, common tasks | More detail on middleware order, config layers, scheduler, migrations, and data flow |
| Progressive disclosure | Better: 110 lines, high signal, document entry first | Weaker: 237 lines, several snapshot-specific sections dominate |
| Actionability | Better: concise commands and "common task" entry points | Good, but readers must separate real project facts from sandbox artifacts |
| Evidence discipline | Mostly file-derived statements | More observed test evidence, but some evidence is about the sandbox rather than the real repo |

Specific qidicode artifact claims that must be discarded for quality scoring:

- `app/assets/` is missing.
- `backend/app/modules/dist/` is missing and causes 13 collection errors.
- Admin tests fail because `node_modules` is absent.

Specific ADM strengths:

- Puts the documentation entry point and authorization red lines first.
- Includes the `budget_multiple` naming hazard, the no-auto-sell stop-loss red line, connection-pool math, and the bare `dist/` gitignore trap.
- Ends with common task entry points, which is highly actionable for future agents.

Specific qidicode strengths:

- Better middleware ordering and CORS/proxy details.
- Better configuration-source and scheduler/data-flow detail.
- More explicit migration sequencing and test-harness contracts.

If the qidicode sandbox artifacts are removed and the document is tightened, its raw material is strong enough to surpass ADM on completeness. As delivered, however, ADM is the more useful and trustworthy `AGENTS.md`.

## Caveats

- qidicode run 1 excluded `backend/app/modules/dist/` because the copy filter treated every `dist` directory as generated output. That directory is source code. The resulting 13 pytest collection errors and the corresponding `AGENTS.md` claims are sandbox artifacts.
- Binary assets and `node_modules` were also excluded from run 1. Missing app assets and admin test dependency failures are sandbox artifacts.
- The corrected run 2 sandbox fixed those omissions but could not complete because of 429s.
- ADM ran in the full live workspace; qidicode ran in an isolated copy. The comparison is controlled for model and task, but not byte-identical for workspace artifacts.

## Recommendations (not implemented)

1. **P0 — Scoped AGENTS.md workflow:** provide an explicit approved path for AGENTS.md generation instead of a blanket deny plus workaround.
2. **P1 — Isolate harness overhead:** rerun with `reasoning_effort=none` and a general-purpose agent before attributing the 5× loop gap to qidicode itself.
3. **P1 — Reduce loop count:** investigate why the same model needs 67 calls versus ADM's 13; candidates are tool batching guidance, repository-map discovery, and stricter stop conditions for documentation tasks.
4. **P1 — Rate-limit resilience:** use a relay/fallback alias for `sensenova-6.8-flash-lite` or add a workload-aware retry policy.
5. **P2 — Preserve cache strength:** keep the stable-prefix/tool-order invariants; they are currently working in qidicode's favor.
6. **P2 — Quality audit:** compare both `AGENTS.md` outputs against the prompt's "only document what you observe" rule after removing sandbox-artifact claims.

## Evidence pointers

- ADM runtime log: `%LOCALAPPDATA%\admAgent\cache\admAgent.log`
- ADM session: `3a2cc697-8107-4dea-a327-e08b1a525920`
- qidicode run 1 session: `01a230a5-f185-75a1-bb19-80364a63a91a`
- qidicode run 1 `summary.json`: `current_model_id=sensenova-6.8-flash-lite-222`
- qidicode run 1 `updates.jsonl`: final `turn_completed` usage totals
- qidicode run 2 session: `01a230c8-69cf-7ac3-9d7c-2a635b819c74` (immediate 429)
- qidicode run 3 session: `01a230cb-c3b5-70b3-b0f8-2007b0e859bc` (429 after 5 calls)
