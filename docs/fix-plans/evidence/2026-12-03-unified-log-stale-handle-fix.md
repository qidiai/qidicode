# Unified log stale-handle fix (2026-12-03)

## Problem

Multiple qidi processes append to the same `~/.qidi/logs/unified.jsonl`. When one process reached the 5 MB limit, it trimmed the file with `trim_file` + `ReplaceFileW`. Only that process reopened its handle. Other processes kept their old handle and continued writing to the replaced/deleted file, so their rows silently disappeared from the live path.

Observed evidence before the fix:

- The live `unified.jsonl` contained only PID 5132 from `2026-12-03T02:27:51.979Z` onward.
- PID 13000 had no rows after `2026-12-03T02:11:16.300Z`, although its session events continued.
- The earlier U-1/U-3 fixes covered reopen failure in the trimming process and the Windows path-missing window, but not stale handles in other processes.

This was not caused by six-section compaction; the manual compaction timing merely exposed the existing multi-process rotation bug.

## Implementation

Changed files:

- `crates/codegen/cf-telemetry/src/unified_log.rs`
- `crates/codegen/cf-telemetry/src/unified_log_tests.rs`

Key changes:

- `LogWriterCore` no longer retains a log-file handle across batches.
- Each batch opens a fresh local append handle while holding a persistent sidecar lock at `unified.jsonl.lock`.
- The lock uses stable `std::fs::File::try_lock/unlock`, with a 2-second deadline and 2 ms retry interval.
- RAII releases the lock on early returns; success-path unlock failure is counted and fails the batch.
- `write_all` success updates byte counters before any flush.
- Pre-trim flush failure skips trimming.
- Trim failure increments `trim_errors` and backs off without failing the batch.
- Initial open never increments `write_errors`; `writer_loop` remains the single per-batch counter when the core is unavailable.
- Public log wire structs, event names, health-counter fields, dependencies, and configuration surfaces are unchanged.

## Tests

| Gate | Result |
|---|---|
| `cargo test -p cf-telemetry unified_log` | 48 passed / 0 failed / 1 ignored |
| `cargo test -p cf-telemetry --lib` | 188 passed / 0 failed / 1 ignored |
| `cargo check -p cf-telemetry` | 0 errors |
| `cargo check -p cf-shell` | 0 errors; 1 pre-existing unused-import warning |
| two-process regression before R1, 3 runs | 3 passed / 0 failed |
| two-process regression after R1 | 1 passed / 0 failed |
| rustfmt check on both changed files | passed |
| `git diff --check` on both changed files | passed |

The real two-process test re-invokes the current test binary as peer and trimmer processes, synchronizes with ready/GO/done marker files, asserts distinct PIDs, and verifies that the peer's post-trim row is present in the live file.

Failure-path tests cover lock timeout, sidecar open failure, log open failure, write failure, caller-requested flush failure, pre-trim flush failure with no trim, trim failure, success-path unlock failure, initial-open paths, and no-double-count behavior.

## Audit

- Spec v4 independent review: PASS.
- First code audit: WARN, no core blocker.
  - The required log-open + guard-drop unlock test initially used write failure.
  - The two-process test could briefly leave the peer child running after a trimmer failure.
  - Health-counter comments were stale.
- R1 rework closed all three findings.
- R1 independent re-audit: **ACCEPT**.

Private audit report:

- `G:\qidiwork-docs-working-tree\审计评审\2026-12-03-unified-log-stale-handle-审计.md`

## Release

- Built: 2026-12-04
- In-place binary: `target/release/qidi.exe`
- SHA256: `c71c0b0d40949336ad0e6201c0ac8c8fa64649d2be4ff43e061c761fea97b8d8`
- Version string: `qidi 0.1.220-alpha.4 (7b4946a9) [alpha]` (unchanged because changes are not committed)
- Previous binary backup: `target/release/qidi.exe.pre-unified-log-20261204`
- Previous SHA256: `903f396bcaf91f62e1a8c57befa65d1823b6c32fc555f4d07bbb4ccf9d7c801f`
- Build time: 15m54s
- `--version` and `--help` smoke: passed
- Build log: `target/tmp/release-build-20261204.log`

## Live smoke (2026-12-04)

All smoke runs used the new `target/release/qidi.exe` with an isolated `QIDI_HOME` and temporary workspace. Copied credential/config files were removed after the test.

- Single-process prompt: `deepseek-v4-flash` returned `OK`, exit 0.
- Two concurrent prompts: `ALPHA` and `BETA`, both exit 0. Each session produced 14 unified-log rows and a completed inference event; no error-level rows for either session.
- Real rotation smoke: the isolated `unified.jsonl` was grown from 42,310 to 6,366,754 bytes, then a new `GAMMA` session was run through the new exe. The log trimmed to 3,192,644 bytes, the `GAMMA` session retained all 14 expected rows, `unified.jsonl.lock` existed, and the session had no error-level rows.
- The earlier failed `kimi-k3` attempt remained visible as one expected `shell.turn.inference_failed` row in the isolated log; it was not produced by the passing `deepseek-v4-flash` sessions.

Evidence: `target/tmp/qidi-live-smoke-20261204/`.

## Operational boundary

Old qidi processes do not use the sidecar lock. After upgrading, all qidi processes that write `unified.jsonl` must be restarted before expecting the fix to hold. Do not kill unknown or user-owned processes automatically.

The new release binary has been built and smoke-tested, but the fix has not yet been validated against the real live `~/.qidi/logs/unified.jsonl`; all writer processes still need to be restarted. No commit or push was made.

## Evidence

- Spec: `docs/fix-plans/2026-12-03-unified-log-stale-handle-fix-spec.md`
- Commander logs: `target/tmp/unilog-t1-commander/`
- Coding-hand logs: `target/tmp/unilog-t1/`
