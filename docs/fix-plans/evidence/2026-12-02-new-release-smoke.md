# New release 7b4946a9 smoke — qidi-code subagent (2026-12-02)

## Setup

- In-place release: `target/release/qidi.exe`, version `7b4946a9`, SHA256 `2935a490e0f523057e87b208c1c7b4ff2317f90182e56fbe0c90f5eb4b7f6324`.
- Subagent: `orchestra-coder`, model alias `qidi-code`; `summary.json` confirms `current_model_id=qidi-code`, chat history shows upstream `xing4.1-preview`.
- Workspace: isolated Rust/Cargo smoke project at `%TEMP%/qidi-new-exe-smoke`.
- Session: `01a2375b-5ea9-7502-aee8-b0c97ffa37ae`.

## Executed flow

1. `list_dir(target_directory=".", view="repo")` → rejected with `repo view is disabled: set QIDI_REPO_MAP=1 to enable it`.
2. Two `read_file` calls initially used wrong parameter name `file_path`; corrected to `target_file`.
3. `cargo check` → exit 0, `Finished dev profile in 2.67s`.
4. Terminal `cat` verified actual file contents.
5. `search_replace` and terminal heredoc writes to `AGENTS.md` → denied by `Edit(**/AGENTS.md)`.
6. Subagent did not bypass; wrote `smoke-log.md` successfully and returned `BLOCKED` for the AGENTS.md step.

## New cost events observed

`~/.qidi/logs/unified.jsonl` contains 126 events for the session, including the new Phase 0 fields:

```json
{
  "tool_name": "run_terminal_command",
  "tool_stage": "completed",
  "raw_bytes": 152,
  "model_visible_bytes": 189,
  "model_visible_tokens_estimated": 55,
  "saved_bytes": 0,
  "duration_ms": 2882
}
```

Denied writes are recorded with `tool_stage="denied"` and `denial_code="prepare_error"`. Parse errors are recorded as `denial_code="parse_error"`.

`terminal_capture` was null because this smoke used `run_terminal_command`, not the `qidi_build` Bash tool path that produces `TerminalRunResult.capture`.

## Findings

### Working

- New release starts and runs tools.
- Phase 0 raw/model-visible/token/duration fields are emitted in real subagent sessions.
- Permission deny works for both direct edit and terminal heredoc paths.
- Subagent respected the deny and did not bypass it.
- `cargo check` completed normally.

### Expected limitations

- Repo map is still env-gated; current session did not set `QIDI_REPO_MAP=1`.
- AGENTS.md creation remains blocked by the configured deny rule.

### Model/harness observations

- The subagent reported that `read_file` returned swapped contents. The raw tool results show the opposite: `README.md` returned `# Smoke`, and `src/main.rs` returned Rust code. The two parallel results arrived out of order, and the model misattributed them. This is a parallel-result ordering/interpretation issue, not a file-read bug.
- The model repeatedly used `file_path` instead of `target_file` three times before correcting itself. This is model/tool-schema adherence, not a release regression.
- Potential harness improvement: label parallel tool results with tool name and target path, or preserve call order, to reduce model misattribution.

## Conclusion

The new release is functional and the new cost logging is live. No regression was observed in the smoke path. Repo map needs `QIDI_REPO_MAP=1`; AGENTS.md writes need an explicit scoped approval. The most useful follow-up from this smoke is to make parallel tool results self-identifying.
