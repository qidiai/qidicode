# ADM TUI runtime monitor — 2026-12-01

## Method

- Passive observation only; no input was sent to ADM and no workspace files were changed by this monitor.
- Process: `admAgent.exe`, PID 25484, started 2026-12-01 14:05:01 local time.
- Log: `%LOCALAPPDATA%\admAgent\cache\admAgent.log`.
- Aggregation script read JSON lines and retained only counters, numeric metrics, tool names, and generic skill path patterns. Tool inputs, tool outputs, prompts, credentials, and file contents were not copied.

## Observed loop metrics

| Metric | Value |
|---|---:|
| Loop step requests | 40 |
| Loop step responses | 37 |
| Tool results | 47 |
| Provider retries | 16 |
| Terminal errors | 3 |
| Skill frontmatter parse failures | 336 |
| Undo snapshot failures | 9 |
| Completed turns | 5 |
| Failed turns | 2 |

### Request envelope

- First request: step 1, `est_input_tokens=19633`, `messages=3`, `tools=26`, `max_output_tokens=65536`, `prefix_sha=e0a4d776533c`.
- First-turn peak: step 13, `est_input_tokens=69155`, `messages=43`.
- Second turn: 11 steps, input grew from `69679` to `89188`, messages `45 → 65`.
- Third turn: 1 step, `est_input_tokens=89804`, `messages=67`, no tool calls, `finish_reason=stop`.
- Fourth turn: 6 steps, input grew from `90493` to `110450`, messages `69 → 79`; five tool results totaled `16850` tokens.
- Fifth turn: 6 requested steps, input grew from `111543` to `119292`, messages `81 → 91`; five tool results totaled `6601` tokens; step 6 failed after 429 retries at 1s/2s/4s.
- Sixth turn: 1 step, `est_input_tokens=117610`, `messages=92`; after 429 retries at 1s/2s/4s it completed, but cache hit collapsed to 17%.
- Seventh turn: 1 requested step, `est_input_tokens=120686`, `messages=94`; failed with `safety check failed` before a response.
- The prefix hash stayed byte-stable across all 40 observed requests.
- Estimated input grew 6.15× from the first request to the seventh turn while the tool catalogue and prefix hash stayed unchanged, isolating conversation/tool-result growth as the driver.

### Response and cache

- Step 1: `input_tokens=21081`, `cache_read_tokens=0`, `cache_hit_pct=0`, `output_tokens=150`, `tool_calls=3`.
- Step 2: `input_tokens=489`, `cache_read_tokens=20992`, `cache_hit_pct=97`, `output_tokens=259`, `tool_calls=2`.
- Step 3: `input_tokens=3567`, `cache_read_tokens=21248`, `cache_hit_pct=85`, `output_tokens=254`, `tool_calls=3`.
- Steps 4–13 cache hit percentages: `96, 68, 95, 87, 85, 90, 94, 93, 92, 99`.
- Second-turn cache hit percentages: `29, 98, 99, 99, 96, 95, 95, 98, 95, 97, 98`.
- Third-turn cache hit: 75%.
- Fourth-turn cache hit percentages: `97, 97, 95, 92, 96, 97`.
- Fifth-turn cache hit percentages: `80, 98, 98, 97, 99`.
- Sixth-turn cache hit: 17%, despite the same `prefix_sha`; this is consistent with backend/cache-state change rather than prefix drift.
- Total observed tool-result token estimate: 76609; largest single result: 7371 tokens.
- Tool durations (ms): `0, 27, 0, 12289, 529, 4, 535, 2, 6, 2, 19, 1004, 540, 560, 2, 1295, 303, 302, 316, 659, 540, 302, 2, 9, 317, 441, 0, 1, 0, 47, 48, 46, 321, 36, 302, 317, 26418, 318, 47, 49, 52, 316, 1, 1, 314, 38, 303`.

### Failures and stalls

- One provider failure sequence retried a 429 after 1s, 2s, and 4s, then surfaced `inference exceeds tpm/rpm limit`.
- A later 429 sequence retried after 1s and 2s and then succeeded, showing that transient rate limiting can recover within a short bounded backoff.
- The fifth turn accumulated 119.3k estimated input tokens, then failed at step 6 after 429 retries at 1s, 2s, and 4s; no compaction was triggered before the failure.
- The sixth turn completed after the same 1s/2s/4s 429 sequence, but cache hit fell to 17%; the seventh turn then failed with `safety check failed` at 120.7k estimated input.
- Step 4 started at 14:10:51, retried a 500 after 1s at 14:20:54, and completed at 14:21:00 with 96% cache hit. The observation shows why an idle timeout and retry classification matter.
- Five turns completed normally and two failed; no compaction was triggered through an estimated 120.7k-token request.
- All 336 skill parse failures were nested YAML maps being unmarshalled into a string (`line 5/6/8: cannot unmarshal !!map into string`), concentrated in `%USERPROFILE%\.agents\skills\lark-*\SKILL.md`.
- Undo snapshot failures came from `git add -A .`; the log contained extensive LF/CRLF warnings and finally failed while indexing the Windows reserved `nul` path.

## qidicode comparison

- qidicode already tolerates per-field frontmatter type errors and falls back to body-derived descriptions; it does not drop an entire skill for a nested metadata map.
- qidicode already has stable-prefix segment hashes, cross-round prefix change detection, and tool order/set invariants in `payload_accounting` (default off, sampled or full when explicitly enabled).
- qidicode already has a 300s sampler idle timeout and a separate retry classifier; it should not copy ADM's 64K output budget or unbounded wait.
- Candidate follow-up (not implemented in this observation-only task): request envelope facts, response tool-call count, tool-result token estimates, cache-hit ratio, tool latency shape, and TTLB in the existing cost events and `/usage session` report.
