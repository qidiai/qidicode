# AGENTS.md slim (2026-12-07)

## Decision

The user explicitly authorized editing `AGENTS.md` and requested a slimmer version. The project deny entry `Edit(**/AGENTS.md)` was removed from `.qidi/config.toml`; Cargo.toml/Cargo.lock deny entries remain.

## Result

| Metric | Before | After |
|---|---:|---:|
| Lines | 285 | 184 |
| Bytes | 17,122 | 14,549 |
| Line reduction | — | 35.4% |
| Byte reduction | — | 15.0% |

The final text preserves §0–§15, §5.1, §9.1–§9.4, §12.1, and §11 items 1–17. Detailed environment, model, and orchestra material is condensed into rule cards with pointers to the iteration document and runbooks.

## Audit

Independent read-only audit initially REJECTed seven issues: permission-bypass reporting, evidence-supported fix claims, upstream non-merge/read command, §11 numbering, environment pitfalls, and several referenced details. All were restored; final audit is ACCEPT.

## Mechanical checks

- Applied `AGENTS.md` text equals the audited draft (line-ending difference only).
- Sections `0`–`15` all present; §11 items `1`–`17` continuous.
- Control characters: 0.
- upstream UNC prefix: two actual backslashes.
- Key rules present: permission-bypass reporting, evidence-supported claims, no subagent commit, test-per-fix, code-review, audit-rubrics, visibility gate.
- `git diff --check`: passed.

## Backups

- `target/tmp/agents-slim-20261207/AGENTS.md.bak`
- `target/tmp/agents-slim-20261207/config.toml.bak`
- `target/tmp/agents-slim-20261207/AGENTS.slim.md`

No commit or push was made.
