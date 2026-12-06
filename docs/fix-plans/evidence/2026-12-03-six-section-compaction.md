# Six-section compaction summary (2026-12-03)

## Change

Replaced the previous nine-section compaction prompt with a six-section action structure for both full-replace and two-pass compaction:

1. Fixed Goal and Constraints
2. Confirmed Facts and Decisions
3. Dynamic State and Recent Actions
4. Checks, Errors, and Open Risks
5. Dead Ends and Do-Not-Repeat
6. Single Next Step

The prompt now explicitly forbids full code snippets and `All User Messages`, requires path/symbol references instead, and tells the model to output only the `<summary>` block without thinking or tool calls.

## Files

- `crates/common/cf-compaction/src/code_compaction/templates/full_replace_summary_prompt.txt`
- `crates/common/cf-compaction/src/code_compaction/prompt.rs`
- `crates/codegen/cf-shell/src/session/helpers/session_compact.rs`

## Verification

| Gate | Result |
|---|---|
| `cargo test -p cf-compaction` | 131 passed / 0 failed |
| `cargo test -p cf-shell --lib session_compact` | 31 passed / 0 failed |
| `cargo test -p cf-shell --lib` | 5760 passed / 0 failed / 7 ignored / 19 filtered |
| `cargo check -p cf-shell` | 0 errors |
| rustfmt + diff check | passed |

The full cf-shell run skips the known environment families and `test_pool_fill_creates_worktrees`, which was separately verified in isolation during Phase 0.

## Release

- In-place binary: `target/release/qidi.exe`
- Version string: `qidi 0.1.220-alpha.4 (7b4946a9)` (unchanged because changes are not committed)
- SHA256: `903f396bcaf91f62e1a8c57befa65d1823b6c32fc555f4d07bbb4ccf9d7c801f`
- Previous binary backup: `target/release/qidi.exe.pre-compaction-20261203`
- `--version` and `--help` smoke passed.
- User restarted qidicode; current session PID 13000 started at 2026-12-03 09:50:37, after the 09:16 build, confirming the new binary is loaded.
- Manual compaction observation completed; see the measured results below.

## Manual observation (2026-12-03)

- Session: `01a20801-0ace-72e1-a7d6-ff3c311a0da4`, PID `13000`, model `qidi-long`, agent `qidi-build-plan`.
- Manual trigger: `2026-12-03T02:11:16.409744200Z`; request `bb19a835-f10e-4bc5-8988-d4e6ee6a4144`.
- Checkpoint: `4a1f1c01-0f33-4577-ad48-71681e60523f`, created at `2026-12-03T02:12:20.976903100Z`; request-to-checkpoint wall time was about 64.6 seconds.
- The checkpoint retained six messages: system prompt, user/session metadata, original user query, project instructions, the six-section summary, and the skills reminder. `reread_file_paths` was empty.

### Structure and size

| Metric | Previous nine-section summary | New six-section summary | Change |
|---|---:|---:|---:|
| Headings | 9 | 6 | -3 |
| Lines | 457 | 57 | -87.5% |
| Characters | 22,657 | 8,130 | -64.1% |
| UTF-8 bytes | 27,431 | 8,149 | -70.3% |
| Code fences | present | none | removed |
| `All User Messages` section | present | none | removed |

The literal text `All User Messages` appears once in the new summary only to record that the old section was removed; it is not a section or a message dump. Mechanical checks passed for the `<summary>` wrapper, all six fixed headings, one `Single Next Step`, no code fence, and no thinking prefix.

### Context tokens

The `auto_compact_completed` update recorded:

- `tokens_before`: 507,932
- `tokens_after`: 13,253
- Drop: 494,679 tokens (-97.39%)

The first post-compaction update-stream snapshot was `totalTokens=13,270`, consistent with the event's post-compaction context size. These are harness context-token counts, not provider billing usage.

The previous compaction event reported `tokens_after=22,383`; the new value is 40.8% lower. The tasks and pre-compaction contexts differ, so this is a historical reference, not a controlled A/B result.

### State retention and continuation

The summary retained the current uncommitted worktree, release path and SHA256, PID 13000, repo-map disabled state, verification results, permission P0 risk, coding-channel failures, do-not-repeat rules, and the single next step. After compaction, the successor located the correct session and checkpoint, performed this comparison, and continued without replaying the discarded history or changing code.

### Observability gaps

1. **Manual compaction event semantics.** The manual path still emits `auto_compact_completed` and explicitly sets `elapsed_ms=None` (`crates/codegen/cf-shell/src/session/compaction.rs:733-737`). The auto path records `Some(elapsed_ms)` (`compaction.rs:2103-2107`). This is existing manual-path behavior, not a six-section-summary regression.

2. **Multi-process unified-log rotation bug (root cause identified).** The missing current-session rows are not caused by compaction. `unified.jsonl` is shared by multiple processes and is trimmed at 5 MB using `trim_file` + `ReplaceFileW` (`crates/codegen/cf-telemetry/src/unified_log.rs:102`, `:668-682`, `:705-738`). Only the process that performs the trim reopens its handle (`LogWriterCore::trim_now`, `:423-440`). Other processes keep their old handle and continue writing to the replaced/deleted file, so their rows silently disappear from the live path.

   Current evidence: the live `unified.jsonl` contains only PID 5132 from `2026-12-03T02:27:51.979Z` onward, while PID 13000 has no rows after `2026-12-03T02:11:16.300Z` even though session events continue. The earlier U-1/U-3 fixes covered reopen failure in the trimming process and the Windows path-missing window, but not stale handles in other processes.

   Fix direction: move to per-process/per-session segments as already proposed in `docs/logging/2026-11-24-log-module-upgrade.md`, or detect file identity changes and reopen before writing. A multi-process rotation regression test is required.

   Status: fixed in the working tree and built into `target/release/qidi.exe` on 2026-12-04 with a per-batch local handle plus sidecar lock; see `docs/fix-plans/evidence/2026-12-03-unified-log-stale-handle-fix.md`. Not yet restarted across all writer processes or validated against the live log.

These gaps do not invalidate the observed six-section structure, state retention, context-token drop, or continuation quality.

### Evidence pointers

- `~/.qidi/sessions/G%3A%5Cqidicode/01a20801-0ace-72e1-a7d6-ff3c311a0da4/compaction_requests/bb19a835-f10e-4bc5-8988-d4e6ee6a4144.json`
- `~/.qidi/sessions/G%3A%5Cqidicode/01a20801-0ace-72e1-a7d6-ff3c311a0da4/compaction_checkpoints/4a1f1c01-0f33-4577-ad48-71681e60523f.json`
- `~/.qidi/sessions/G%3A%5Cqidicode/01a20801-0ace-72e1-a7d6-ff3c311a0da4/updates.jsonl`
- `~/.qidi/logs/unified.jsonl`

## Notes

- `qidi-code` stalled on repeated tool-parameter errors; GLM-5.4 returned 402; Spark returned 403; DeepSeek ModelScope returned 429 insufficient balance. `qidi-vision` completed the implementation.
- No commit or push was made.
