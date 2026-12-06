# Repo map default-on spec (2026-12-06)

## Decision

The user asked why repo map was stopped if it works. It was never disabled: `QIDI_REPO_MAP=1` is set at user scope. The user wants it kept on. Make the code default-on as well, with `QIDI_REPO_MAP=0` as the explicit kill switch.

## Scope

Modify only:

- `crates/codegen/cf-tools/src/implementations/qidi_build/list_dir/mod.rs`

Do not change the repo-map output format, limits, schema, or tree default.

## Behavior

- `view="repo"` is enabled when `QIDI_REPO_MAP` is unset or set to `1`.
- `view="repo"` is disabled only when `QIDI_REPO_MAP` is exactly the literal string `0`.
- Any other value—including unset, `1`, empty string, `false`, `no`, or `off`—keeps repo view enabled. This is intentional: `0` is the only supported kill switch.
- Update the same-file doc comments at `ListView::Repo` and the view-selection comment to describe default-on / `QIDI_REPO_MAP=0` kill-switch semantics.
- Update the disabled error to: `repo view is disabled by QIDI_REPO_MAP=0`.

## Tests

- Rename/update `repo_view_errors_when_env_switch_absent` to assert repo view works when the variable is absent.
- Add a test that `QIDI_REPO_MAP=0` returns the disabled error.
- Keep/add a test that `QIDI_REPO_MAP=1` works.
- Because `std::env` is process-global, add a module-level `static Mutex<()>` and an RAII test guard that saves/restores the original value. Every env-mutating test must take the lock; do not add `serial_test` or change dev-dependencies.
- Run `cargo test -p cf-tools list_dir`, `cargo check -p cf-tools`, rustfmt, and diff check.

## Commander follow-up

After the code is green, the commander updates `C:\Users\ASUS\.qidi\memory\REPO_MAP.md` and `docs/ops/qidicode-迭代文档.md` to say repo map is default-on and `QIDI_REPO_MAP=0` is the kill switch. These are not coding-hand files.

## Constraints

- No `Cargo.toml`, `AGENTS.md`, schema, or documentation changes in the coding hand.
- No commit or push.
