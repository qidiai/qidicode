# Global repo-map guidance spec (2026-12-06)

## User decision

The user confirmed the guidance must be global: “那肯定是全局呀” followed by “确认”. Do not put it in `G:\qidicode\AGENTS.md` or `qidicode --help`.

## T1 — Model-visible `list_dir` guidance

### Scope

Modify only:

- `crates/codegen/cf-tools/src/implementations/qidi_build/list_dir/mod.rs`
- `crates/codegen/cf-agent/tests/prefix_budget.rs` only if the measured budget/comment must be updated

Do not modify behavior, defaults, environment gating, project `AGENTS.md`, CLI help, or public wire shapes.

### Exact change

In `ListDirInput`:

```rust
#[schemars(
    description = "Directory path, relative to the workspace root or absolute."
)]
pub target_directory: String,

#[schemars(
    description = "Output view: tree (default) for known subdirectories; repo for first-pass workspace exploration."
)]
pub view: Option<String>,
```

Update the existing schema test to assert the new exact `view` description. Keep `view` optional and keep the existing `ListDirParams` rejection test.

### Acceptance

- [ ] `view` description explicitly distinguishes known subdirectories (`tree`) from first-pass workspace exploration (`repo`).
- [ ] `cargo test -p cf-tools list_dir` passes with zero failures.
- [ ] `cargo test -p cf-agent --test prefix_budget` passes with zero failures; `list_dir` remains within its per-tool ceiling and the aggregate remains within budget.
- [ ] `cargo check -p cf-tools` reports zero errors.
- [ ] No project `AGENTS.md`, CLI help, runtime behavior, or public wire shape changes.

## T2 — Global memory note

The commander created a valid UTF-8 global memory file at:

```text
C:\Users\ASUS\.qidi\memory\REPO_MAP.md
```

Text:

```markdown
# Repository Exploration

- 仓库级/首次工作区探索优先使用 `list_dir(view="repo")`（需 `QIDI_REPO_MAP=1`），再用 `grep` / `read_file` 下钻；已知子目录用默认 `tree`。
```

`MEMORY.md` was not modified in the final state because it contains pre-existing invalid UTF-8 bytes and `memory_get` fails on it. A binary append was tested, restored from backup, and the rule was moved to `REPO_MAP.md`. `memory_search` now returns `REPO_MAP.md` as a global source with score 1.00.

This file is outside the repository and is not committed.

## Out of scope

- Changing root-directory default behavior.
- Building or replacing the release exe.
- Fixing `opencode-go` reliability.
- Editing project `AGENTS.md` or CLI help.

## Constraints

- Follow `AGENTS.md` §9 orchestra discipline; coding hand does not commit.
- Use `RUSTC_WRAPPER=''` for tests/checks.
- Do not bypass permission policy.
- Do not push, deploy, or commit.
