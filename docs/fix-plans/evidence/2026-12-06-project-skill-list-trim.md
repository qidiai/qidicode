# Project skill-list trim (2026-12-06)

## Decision

The user asked whether qidicode can load only a few skills like private mode. The project-level `.qidi/config.toml` now selects an essential allowlist of six core skills; the global skill library is unchanged and other projects are unaffected.

## Configuration

```toml
[skills]
mode = "essential"
essential_allow = [
  "dev-orchestra",
  "code-review",
  "audit-rubrics",
  "find-skills",
  "check-work",
  "secret-scan",
]
```

Other skills remain discoverable on demand through `find-skills` / `skill`.

## Measurement

| Metric | Before | After |
|---|---:|---:|
| Skill reminder bytes | 10,917 | 2,095 |
| Listed skills | 29 | 6 |
| Reduction | — | 80.8% |

Verification session: `14141414-1414-4414-8414-141414141414` (`deepseek-v4-flash`, `effort=none`, no tools called). The session returned `OK`, exit 0.

Evidence: `target/tmp/skill-list-check.log` and the session `chat_history.jsonl`.

## Scope

- No skill files were deleted or moved.
- No code or release change was required.
- Existing qidi processes must restart to load the project config; new sessions are verified.
