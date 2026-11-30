# Phase 1 ACP live probe

- Probe binary: `qidi 0.1.220-alpha.4 (90a996f2)`
- Final release binary after visibility-only rebuild: `qidi 0.1.220-alpha.4 (c692f6f7)`
- Final SHA256: `38690f529b23d66e53221c8c969e5873e84d3f32e07b48ed34b4e57c0147d03c`
- SHA256: `58a23b6a33d260fc454c01bd76fe4b17fba08f5a38064740058374fc50cc7a5b`
- Harness: real `qidi agent stdio` + repository `GrokStdioClient` + mock inference server.
- Flow: initialize → authenticate → session/new → session/prompt → ext_method `x.ai/session/cost_summary`.
- Result: 1 passed / 0 failed.
- Summary observed: interaction_rounds=1, provider input=10/output=5/wire total=15, ledger=15, attempts=1, includes_subagents=false, phase=system, outcome=ok.
- Privacy: prompt text `say hello` absent from summary.
