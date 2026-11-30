# Phase 1 final audit-fix validation

- `cargo test -p cf-shell --lib` with AGENTS.md §12 skip list: 5756 passed / 0 failed / 7 ignored / 18 filtered.
- `cargo test -p cf-shell --test phase1_live_probe -- --ignored --nocapture`: 1 passed / 0 failed.
- `cargo check --workspace --tests`: 0 errors.
- `git diff --check`: passed.
- Binary: `qidi 0.1.220-alpha.4 (c692f6f7)`, SHA256 `38690f529b23d66e53221c8c969e5873e84d3f32e07b48ed34b4e57c0147d03c`.
- Live summary: interaction_rounds=1, provider 10/5/15, ledger 15, attempts 1, includes_subagents=false, phase=system, outcome=ok; prompt text absent.

## Final audit-fix release

- Binary: `qidi 0.1.220-alpha.4 (a9850fd3)`.
- SHA256: `835ae52c9685be6016ef0b3bc6978a33deadf2a15299a2bece815a6e5e3b1c2c`.
- Release rebuild: 12m02s.
- Committed ACP live probe rerun: 1 passed / 0 failed.
- Raw outputs: `binary-a9850fd3.log`, `live-probe-a9850fd3.log`.
