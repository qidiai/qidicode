> Pre-rework snapshot (f8e592eb); final counts see audit-fix-summary.md.

# Phase 1 cost observability validation

- `cargo test -p cf-shell --lib tool_dispatch`: 2 passed / 0 failed.
- `cargo test -p cf-pager --lib slash::commands::usage`: 6 passed / 0 failed.
- `cargo test -p cf-log`: 0 lib + 24 contract / 0 failed.
- `cargo test -p cf-shell --lib session::acp_session::cost_events`: 82 passed / 0 failed.
- `cargo test -p cf-shell --lib` with AGENTS.md §12 skip list: 5752 passed / 0 failed / 7 ignored / 18 filtered.
- `cargo check --workspace --tests`: 0 errors.
