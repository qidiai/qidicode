# Phase 1 ACP live probe

- Probe command (in-repo probe, `crates/codegen/cf-shell/tests/phase1_live_probe.rs`; binary resolved via `cf_test_support::grok_binary()`): `QIDI_BINARY=<path-to-qidi> cargo test -p cf-shell --test phase1_live_probe -- --ignored --nocapture`
- In-repo probe re-run (2026-12-01, binary `qidi 0.1.220-alpha.4 (c692f6f7)`): `CARGO_TARGET_DIR=C:/qidi-cfshell-test RUSTC_WRAPPER='' CARGO_PROFILE_TEST_DEBUG=0 QIDI_BINARY=G:/qidicode/target/release/qidi.exe cargo test -p cf-shell --test phase1_live_probe -j 4 -- --ignored --nocapture` → 1 passed / 0 failed (8.05s); same summary shape (interaction_rounds=1, provider 10/5/15, ledger=15, attempts=1, includes_subagents=false, phase=system, outcome=ok); prompt text absent.
- Probe binary: `qidi 0.1.220-alpha.4 (90a996f2)`
- Previous release binary after visibility-only rebuild (superseded by `a9850fd3`): `qidi 0.1.220-alpha.4 (c692f6f7)`
- Previous SHA256 (superseded): `38690f529b23d66e53221c8c969e5873e84d3f32e07b48ed34b4e57c0147d03c`
- SHA256: `58a23b6a33d260fc454c01bd76fe4b17fba08f5a38064740058374fc50cc7a5b`
- Harness: real `qidi agent stdio` + repository `GrokStdioClient` + mock inference server.
- Flow: initialize → authenticate → session/new → session/prompt → ext_method `x.ai/session/cost_summary`.
- Result: 1 passed / 0 failed.
- Summary observed: interaction_rounds=1, provider input=10/output=5/wire total=15, ledger=15, attempts=1, includes_subagents=false, phase=system, outcome=ok.
- Privacy: prompt text `say hello` absent from summary.

## Final audit-fix release rerun

- Binary: `qidi 0.1.220-alpha.4 (a9850fd3)`.
- SHA256: `835ae52c9685be6016ef0b3bc6978a33deadf2a15299a2bece815a6e5e3b1c2c`.
- The committed `phase1_live_probe.rs` was rerun against this binary: 1 passed / 0 failed.
