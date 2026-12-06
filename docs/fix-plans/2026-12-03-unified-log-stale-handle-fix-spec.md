# Unified log stale-handle fix spec v4 (2026-12-03)

## Background and evidence

The user asked to fix the logging gap after the manual-compaction observation: “怎么又有日志缺口” followed by “那就修”.

Root cause is already identified:

- Multiple qidi processes append to the same `~/.qidi/logs/unified.jsonl`.
- The file is trimmed at 5 MB with `trim_file` + `ReplaceFileW` (`crates/codegen/cf-telemetry/src/unified_log.rs:102`, `:668-682`, `:705-738`).
- Only the process that performs the trim reopens its handle (`LogWriterCore::trim_now`, `:423-440`). Other processes keep their old handle and continue writing to the replaced/deleted file.
- Live evidence: the current `unified.jsonl` contains only PID 5132 from `2026-12-03T02:27:51.979Z` onward, while PID 13000 has no rows after `2026-12-03T02:11:16.300Z` even though session events continue.
- The earlier U-1/U-3 fixes covered reopen failure in the trimming process and the Windows path-missing window, but not stale handles in other processes.

Out of scope: the manual compaction path’s `elapsed_ms=None` is a separate existing observation gap. The user’s “那就修” is applied here only to the unified-log loss; no `cf-shell` compaction file is changed.

## T1 — Serialize unified-log rotation and never write through a stale handle

### Change scope

Modify only:

- `crates/codegen/cf-telemetry/src/unified_log.rs`
- `crates/codegen/cf-telemetry/src/unified_log_tests.rs`

Do not modify:

- `Cargo.toml` / `Cargo.lock`
- public log wire structs or event names
- `cf-shell` compaction behavior
- any unrelated logging, telemetry, or session code

### Functional specification

1. Use the standard library’s cross-process file lock (`std::fs::File::try_lock` / `unlock`, stable since Rust 1.89; current toolchain is 1.98.1). Do not add a dependency.
2. Add a sidecar lock file next to the log, `unified.jsonl.lock`, opened with read + write + create. The lock file is persistent; the OS releases the lock when the local lock handle closes or the process exits.
3. `LogWriterCore` must not retain a log-file handle across batches. It retains only bookkeeping: path, bytes written, next trim threshold, max size, health counters, and an internal lock-wait timeout (default 2 seconds). Removing the persistent handle makes the stale-handle bug structurally impossible.
4. Every `write_batch` performs this sequence:
   1. Open a fresh local `unified.jsonl.lock` handle. Failure increments `write_errors` once and returns `false`.
   2. Acquire the exclusive lock with `try_lock`, retrying every 2 ms until the internal deadline. Timeout or non-`WouldBlock` error increments `write_errors` once and returns `false`.
   3. Under the lock, open a fresh local append handle to `unified.jsonl`. Failure increments `write_errors` once and returns `false`.
   4. Write the batch. On success, immediately update `written` and `health.written_bytes` before any flush. Failure increments `write_errors` once and returns `false`.
   5. If the caller requested a flush, flush the log handle. Failure increments `write_errors` once and returns `false`.
   6. If the trim threshold is reached, flush before trimming even when the caller did not request a flush; flush failure increments `write_errors` once and returns `false` without trimming.
   7. Call `trim_file`. On failure increment `trim_errors`, keep the current file, and advance `next_trim_at = written + max_size` to preserve backoff. Trim failure alone does not make the batch fail: if unlock succeeds, the batch returns `true`. On trim success set `written = file_size(path)` and `next_trim_at = written + max_size`.
   8. On the success path, explicitly unlock. Unlock failure increments `write_errors` once and returns `false`; dropping the local handle still releases the OS lock.
5. Early-failure paths use an RAII guard that attempts to unlock on drop. If the path is already returning `false`, an unlock failure during guard drop does not add a second counter; dropping the handle releases the lock and the next batch opens a fresh sidecar handle.
6. Initial `LogWriterCore::open` only creates the parent directory, reads the current file size, and performs a best-effort locked trim if the file is already at/over the limit:
   - parent-directory creation failure returns `None`;
   - initial sidecar open/lock/trim failure increments `trim_errors`, keeps the on-disk size, and sets `next_trim_at = size + max_size` to preserve the existing backoff;
   - if the initial locked trim succeeds but unlock fails, increment `trim_errors`, drop the local lock handle, keep the successful trim bookkeeping, and continue returning the core; initial open never increments `write_errors`;
   - otherwise use the same trim bookkeeping as `write_batch`.
   - `writer_loop` remains the single place that counts one `write_error` per failed batch when `core` is `None`; initial open does not also increment `write_errors`.
7. Preserve existing behavior:
   - bounded channel and drop counters,
   - batch size and flush acknowledgements,
   - 5 MB trim threshold and “keep recent half” policy,
   - `writer_health` field names and meanings,
   - public `LogEntry` / `ClientLogEntry` / `LogNotificationParams` shapes.
8. The lock must be process-wide safe: two independent new-version processes writing the same path must not lose rows when one process trims.

### Mixed-version boundary

Old qidi processes do not use the sidecar lock. The code fix cannot make mixed-version operation safe. After the new release is built, all qidi processes that write `unified.jsonl` must be restarted before expecting the fix to hold. Do not kill unknown or user-owned processes automatically; record this as an operational requirement.

### Problem classification

- Class problem: cross-process shared-file rotation race.
- Generalization: one bounded cross-process lock helper plus a no-persistent-log-handle rule in the writer core.
- Extension cost: another in-tree writer only needs to use the same lock sidecar and local-handle batch pattern; no per-caller special cases.

### Rejected alternatives

- Identity check only: rejects the persistent stale-handle bug but leaves a race between the check and the write.
- Keep a persistent log handle and refresh it: works, but still needs reopen-failure state handling; a local handle per batch is simpler and removes the failure mode entirely.
- Per-process/per-session segments: correct long-term direction already documented in `docs/logging/2026-11-24-log-module-upgrade.md`, but it is a larger storage/query migration and is out of scope for this fix.
- Add `fs2`: unnecessary because stable `std::fs::File::try_lock/unlock` is available; also `Cargo.toml` is denied by current permission policy.

### Acceptance criteria

- [ ] A deterministic control test holds a raw append handle across another writer’s trim, proves a direct write through that stale handle is absent from the live path, then proves `LogWriterCore::write_batch` uses a fresh local handle and the row is present. Trace: user reported “怎么又有日志缺口” and requested “那就修”; this test reproduces the exact stale-handle mechanism.
- [ ] A real two-process regression test spawns child A, lets child B replace/trim the same log through the same `LogWriterCore` lock protocol, then verifies child A’s post-trim row is present in the live `unified.jsonl`. Trace: user’s “那就修” requires fixing the observed multi-process log loss, not only a single-process simulation.
- [ ] The two-process test re-invokes the current test binary with an exact ignored child-entry test, uses ready/go/done marker files, bounded polling deadlines, checks child exit status, and kills only its own spawned children on timeout. Trace: derived from “那就修”; the regression must be reproducible and must not hang the suite.
- [ ] Deterministic failure-path tests cover lock timeout, sidecar open failure, log open failure, write failure, caller-requested flush failure, pre-trim flush failure with no trim, trim failure, and success-path unlock failure, asserting the specified `write_errors` / `trim_errors` counters and batch return values. Trace: derived from “那就修”; the fix must fail closed without double-counting or panicking.
- [ ] Initial-open tests cover parent-directory failure, sidecar open/lock/trim/unlock failure, assert `write_errors` is not incremented by `open`, and verify `writer_loop` remains the single per-batch counter when `core` is `None`. Trace: derived from “那就修”; initialization must not double-count or silently disable the writer.
- [ ] An early-failure test combines log-open failure with guard-drop unlock failure and asserts exactly one `write_error`. Trace: derived from “那就修”; failure paths must not double-count.
- [ ] `cargo test -p cf-telemetry unified_log` passes with zero failures. Trace: derived from “那就修” for the unified-log writer.
- [ ] `cargo test -p cf-telemetry --lib` passes with zero failures. Trace: derived from “那就修”; the change is in `cf-telemetry`.
- [ ] `cargo check -p cf-telemetry` reports zero errors. Trace: derived from “那就修”.
- [ ] No public log schema, event name, health-counter field, dependency, or configuration surface changes. Trace: user asked to fix the gap, not to change the logging contract.
- [ ] No `cf-shell` compaction file is modified. Trace: the manual `elapsed_ms` issue is a separate observation gap and is not part of the user’s unified-log fix request.

## Constraints

- Follow `AGENTS.md` §9 orchestra discipline; coding hand does not commit.
- Use `RUSTC_WRAPPER=''` for builds/tests.
- Keep changes minimal and rustfmt-clean.
- Do not bypass permission policy; do not edit `Cargo.toml`, `Cargo.lock`, or `AGENTS.md`.
- Do not push, deploy, or commit.
- Do not kill old qidi processes; mixed-version remediation requires a user-approved restart.
