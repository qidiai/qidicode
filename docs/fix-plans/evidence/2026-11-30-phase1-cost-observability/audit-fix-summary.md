# Phase 1 audit-fix regression

- `cargo test -p cf-log`: 24 passed / 0 failed (contract).
- `cargo test -p cf-pager --lib cost_summary`: 6 passed / 0 failed.
- `cargo test -p cf-pager --lib slash::commands::usage`: 6 passed / 0 failed.
- `cargo test -p cf-shell --lib tool_dispatch`: 2 passed / 0 failed.
- `cargo test -p cf-shell --lib session::acp_session::cost_events`: 84 passed / 0 failed.
- `cargo test -p cf-shell --lib ext_method_session_cost_summary_reaches_session_admin`: passed.
- `cargo test -p cf-shell --lib denial_codes_reject_free_form_reason_text`: passed.
- `cargo test -p cf-shell --lib summary_event_key_set_is_closed`: passed.
- `cargo test -p cf-shell --lib ledger_reconciliation_reports_divergence_when_sampler_detail_is_skipped`: passed.
- `cargo check --workspace --tests`: 0 errors.
- `cargo test -p cf-shell --lib` with AGENTS.md §12 skip list: 5755 passed / 0 failed / 7 ignored / 18 filtered.
- Raw logs: `target/tmp/phase1-fix-verify/`
