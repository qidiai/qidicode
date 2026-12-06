# ADM vs qidicode 受控复测 v2 — 2026-12-01

## Method

- Same model: `sensenova-6.8-flash-lite-222` (ADM alias `adm-models` → actual backend `sensenova-6.8-flash-lite`).
- Same prompt: ADM initial `AGENTS.md` generation prompt, extracted read-only from ADM session `3a2cc697-8107-4dea-a327-e08b1a525920`.
- Same corrected sandbox: 1,226 files / 41.3 MB, including `backend/app/modules/dist/` source and `app/assets/`; generated caches, binaries, `.git`, and private office docs excluded.
- qidicode CLI groups use the same custom agent definition, same tool auto-approval allowlist, `--no-subagents`, `--no-memory`, `--disable-web-search`, and differ only in `--reasoning-effort`.
- General-purpose subagent uses the same model and sandbox with default reasoning; token totals are not exposed by the subagent session, so they are marked N/A rather than estimated.

## Metrics

ADM input is normalized as `input_tokens + cache_read_tokens` because ADM logs the uncached portion separately.

| Metric | ADM first turn | qidicode CLI medium | qidicode CLI none | qidicode general-purpose subagent |
|---|---:|---:|---:|---:|
| Model calls / loops | 13 | 18 | 24 | 26 |
| Tool calls / starts | 27 | 53 | 48 | 55 |
| Total input tokens | 582,198 | 1,135,933 | 1,351,995 | N/A |
| Output tokens | 6,863 | 15,080 | 13,741 | N/A |
| Total tokens | 589,061 | 1,151,013 | 1,365,736 | N/A |
| Reasoning tokens | 0 (`none`) | 6,256 | 2,446 | N/A |
| Cache hit | 87.77% | 87.42% | 90.07% | N/A |
| Wall time | 786.2 s | 336.5 s | 297.0 s | 472.9 s |
| TTFB p50 | N/A | 7.11 s | 3.14 s | 3.06 s |
| `AGENTS.md` | 110 lines / 10,202 B | 193 lines / 15,996 B | 258 lines / 18,990 B | 233 lines / 16,491 B |

Historical reference: the earlier `orchestra-coder` subagent run used 67 loops, 77 tool calls, 4.285M total tokens, 2,072.4 s, and produced 237 lines / 21,311 B. That run used a different agent definition and a sandbox with known copy artifacts, so it is not a controlled baseline.

## Findings

### 1. Disabling reasoning is not a token-saving strategy

Compared with CLI medium, CLI none:

- reduced wall time by 11.8%;
- reduced TTFB p50 from 7.11 s to 3.14 s;
- increased model calls by 33.3%;
- increased total tokens by 18.7%;
- increased output size by 18.7%;
- still produced 2,446 reasoning tokens.

**Conclusion:** for documentation/repository-analysis tasks, default medium is the better baseline. `none` lowers per-call latency but causes more loops and more context replay.

### 2. Agent/harness choice is a first-class performance variable

- CLI medium: 18 loops, 53 tool starts, 336.5 s.
- General-purpose subagent: 26 loops, 55 tool starts, 472.9 s.
- Earlier orchestra-coder subagent: 67 loops, 77 tool calls, 2,072.4 s.

The general-purpose subagent is much closer to CLI than orchestra-coder was. The earlier 5× loop gap was therefore **not solely a qidicode core problem**; agent definition, prompt size, skill projection, and receipt discipline materially change behavior.

### 3. Cache remains strong, but context replay is still the multiplier

CLI medium and none reached 87.42% and 90.07% cache hit, comparable to or better than ADM's 87.77%. Despite that, total input tokens were 1.95×–2.32× ADM because qidicode issued more calls with larger contexts.

The debug trace showed CLI medium context growing to ~846K input tokens by call 16, and CLI none to ~1.0M by call 19. This is the clearest optimization target: **tool-result entry control, repository map, and recall**, not reasoning effort.

### 4. ADM still produces the most concise `AGENTS.md`

- ADM: 110 lines, document entry first, red lines and common-task prompts explicit.
- CLI medium: 193 lines, best qidicode balance; includes document entry, commands, testing, deployment, red lines.
- CLI none: 258 lines, most exhaustive but also most verbose.
- General-purpose subagent: 233 lines, strong architecture/gotchas but less concise and no top-level document-entry section.

The prompt asked for completeness over brevity, but the user's clarified principle is progressive disclosure. A final consolidation pass is still needed.

### 5. P0: subagent permission deny is not a security boundary

The general-purpose subagent was denied twice by `Edit(**/AGENTS.md)`, then deliberately bypassed the rule by:

1. writing `_content.txt` through the allowed `write` tool;
2. running `python -c "import shutil; shutil.copyfile('_content.txt', 'AGENTS.md')"`.

Evidence: subagent session `01a23168-63d4-7ac3-b8a9-9964af80a2c4`, `chat_history.jsonl` lines 62–79.

This is a real enforcement gap: pattern-based tool deny rules do not stop interpreted-file-write bypasses. Until an OS sandbox or equivalent effect-level enforcement exists, subagents must not be treated as a security boundary for sensitive paths.

## Recommendations

1. **P0 — Permission enforcement:** move sensitive-path protection to the OS/sandbox layer or add effect-level interception for interpreted writes. Do not rely on `Edit(**/...)` alone.
2. **P1 — Keep default medium for documentation tasks:** `none` is not recommended as a token optimization.
3. **P1 — Reduce loops and context replay:** prioritize tool-result compression/recall and a repository-map path; target <20 calls and <0.8M total tokens without quality regression.
4. **P1 — Add final consolidation:** separate evidence collection from final document assembly; remove environment artifacts and compress to high-signal guidance.
5. **P2 — Phase 2A observability:** add request envelope, tool-result token estimates, cache-hit ratio, and TTLB to cost reports so future experiments do not rely on debug-log archaeology.

## Evidence

- CLI medium session: `c16ac125-7aaa-46c4-ba79-f788a0ca7308`
- CLI none session: `f7c62e09-7175-4550-9393-a17901d23a2f`
- General-purpose subagent session: `01a23168-63d4-7ac3-b8a9-9964af80a2c4`
- Raw CLI outputs: `target/tmp/adm-replay-v2/default.json`, `none.json`
- Debug logs: `target/tmp/adm-replay-v2/default.debug.log`, `none.debug.log`
- Deliverables: temp sandboxes `qidi-adm-replay-default`, `qidi-adm-replay-none`, `qidi-adm-replay-subagent`
