# Rust suite runner

`run-rust-suite.sh` is the Linux test-infrastructure entry point for the Rust
workspace. It separates compilation from test execution so a slow build cannot
be mistaken for a hanging test.

The runner is intentionally limited to test infrastructure:

- it does not modify product source;
- it does not change CI;
- it does not run doc tests, benches, or examples;
- it does not commit anything.

## Requirements

- Linux and Bash 4.4 or newer;
- Python 3.10 or newer (standard library only);
- Cargo and `rustc` on `PATH`;
- Git, GNU coreutils, and `timeout`;
- `rg` on `PATH`, or the vendored binary at
  `/home/qidiai/vendor/rg-15.0.0/rg`.

## Usage

```bash
# Fast syntax/lint gates, when shellcheck is installed.
bash -n tools/test/run-rust-suite.sh
shellcheck tools/test/run-rust-suite.sh

# Small infrastructure smoke suite on a clean CI checkout.
./tools/test/run-rust-suite.sh --smoke

# The same suite from a local dirty checkout.
./tools/test/run-rust-suite.sh --smoke --allow-dirty

# Full workspace suite.
./tools/test/run-rust-suite.sh

# Filter execution and use one libtest thread with a longer limit.
./tools/test/run-rust-suite.sh \
  --package cf-shell \
  --test leader \
  --test-threads=1 \
  --timeout 600

# Inspect the discovered targets without executing them.
./tools/test/run-rust-suite.sh --list

# Keep evidence in a specific empty directory.
./tools/test/run-rust-suite.sh --output target/tmp/my-suite-run
```

`--package` is an exact Cargo package-name filter. `--test` is a case-sensitive
substring matched against both the Cargo target name and the display label
`package --kind target`. Empty values (`--package=`, `--test=`, or an empty
separate argument) are rejected rather than broadening execution. Both filters
apply only to execution/discovery after the build; they do **not** reduce the
workspace prebuild.

`--smoke` selects every test executable reported by Cargo for `cf-version` and
`cf-crash-handler`. It cannot be combined with `--package` or `--test`.
`--smoke --list` lists that subset without running it.

## Helper unit tests

The helper has standard-library `unittest` coverage for Cargo package IDs,
filter validation, snapshot root matching, environment-value redaction,
multi-result libtest aggregation, and summary aggregation. These tests do not
invoke Cargo or prebuild the workspace:

```bash
python3 -m unittest discover -s tools/test -p 'test_*.py' -v
```

The test file can also be run directly:

```bash
python3 tools/test/test_suite_json.py -v
```

## Build and discovery model

Every invocation first runs the following command from the repository root,
without a timeout:

```bash
cargo test --workspace --lib --tests --no-run --locked --message-format=json
```

The JSON stream is the sole source of test executables. The runner selects
Cargo `compiler-artifact` records where `profile.test` is true and
`executable` is present, verifies that each path is executable, and deduplicates
by path. It never scans `target/debug/deps` for guessed or stale filenames.

After the test prebuild, the runner also builds the pager binary without a
timeout:

```bash
cargo build --locked -p cf-pager-bin --bin qidi --message-format=json
```

Both Cargo commands run under the same `env -i` allowlist as test binaries,
with fresh temporary `HOME`, XDG, `TMPDIR`, and `QIDI_HOME` directories and the
real `CARGO_HOME`/`RUSTUP_HOME` when available. Ambient API keys and secrets are
not passed to build scripts.

Before building, the runner records the full Git SHA and whether the working
tree is dirty. A dirty tree fails by default; `--allow-dirty` explicitly
records and permits that state. A clean CI checkout therefore takes the
default path.

`PAGER_BINARY` is set to the Cargo-reported `qidi` artifact, which is
`$CARGO_TARGET_DIR/debug/qidi` (`target/debug/qidi` by default). Before any test
runs, the runner invokes `qidi --version` in a scrubbed environment and requires
the embedded short Git commit to match `git rev-parse --short HEAD`. Cargo may
report the artifact as `fresh`; that is accepted only because Cargo emitted the
artifact for this invocation and the independent commit-provenance check
passed. A missing artifact, version-probe failure, or commit mismatch aborts the
suite.

The configurable `--timeout` starts only after the test binary is about to run.
Compilation, discovery, and pager provenance probing are outside that timeout.
The pager version probe has its own fixed 30-second infrastructure guard.

## Isolation and environment policy

A short-lived root is created with:

```bash
mktemp -d /tmp/qidi-t.XXXXXX
```

Each test binary gets a fresh child directory containing isolated:

- `HOME`;
- `XDG_CONFIG_HOME`;
- `XDG_DATA_HOME`;
- `XDG_CACHE_HOME`;
- `XDG_STATE_HOME`;
- `TMPDIR`;
- `QIDI_HOME`;
- working directory.

The test working directory is also under this temporary root, preventing the
repository's project-level `.qidi` configuration from becoming ambient test
state. Per-target directories are removed after their logs and result record
have been written. The temporary root is removed on exit.

Test binaries are executed directly, not through Cargo:

```bash
timeout --verbose --kill-after=5s 300s \
  env -i <allowlisted-assignments> <cargo-reported-test-executable>
```

The child environment starts empty and receives only:

```text
PATH HOME XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME
TMPDIR LANG LC_ALL SHELL TERM USER
CARGO_HOME RUSTUP_HOME CARGO_TARGET_DIR CARGO_PROFILE_DEV_DEBUG
CARGO_TERM_COLOR NO_COLOR RG_BIN_PATH PAGER_BINARY QIDI_HOME
RUST_TEST_THREADS
```

`RUST_TEST_THREADS` is included because it is the runner's libtest concurrency
control. `LC_ALL=C` is always set. The default thread count is 2;
`--test-threads=1` changes it for every target.

Because `env -i` is used, every ambient variable not named above is removed.
This includes all ambient API keys and secrets, including
`CODELY_PROXY_API_KEY`, cloud credentials, Git/GitHub tokens, and proxy secrets.
For each build/test environment, the runner writes `env -0` output only to a
short-lived file under `TEMP_ROOT`, validates variable names against the
allowlist, and immediately deletes the file. No raw environment dump is kept
in `OUTPUT_DIR`. Evidence stores variable names only, never values, and command
records replace the environment assignment list with a redacted placeholder.

`CARGO_HOME` and `RUSTUP_HOME` are inherited when set. When unset, the runner
uses `$HOME/.cargo` and `$HOME/.rustup` from the real home if those directories
exist, so tests that spawn Cargo or rustc can still find the installed
toolchain. These toolchain directories are shared rather than copied.

## Smoke-mode hostile environment

Before any Cargo build or test child process starts, `--smoke` exports
deliberately invalid values for common secret variables, including:

```text
CODELY_PROXY_API_KEY OPENAI_API_KEY ANTHROPIC_API_KEY XAI_API_KEY
GEMINI_API_KEY GOOGLE_API_KEY AZURE_OPENAI_API_KEY GROQ_API_KEY
MISTRAL_API_KEY AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN
GITHUB_TOKEN GH_TOKEN GITLAB_TOKEN HF_TOKEN QIDI_AGENT_SECRET
QIDI_DEPLOYMENT_KEY DATABASE_PASSWORD
```

The subsequent `env -i` probes must show that none survived. Build scripts and
test binaries do not see these hostile values.

Smoke mode also snapshots metadata for the real `HOME` and, when it is outside
`HOME`, the original `QIDI_HOME`. Each after-snapshot uses the same root as its
paired before-snapshot, and the comparator rejects mismatched roots. The
comparison includes path existence, inode, mode, ownership, size, mtime, and
ctime. A difference fails the smoke run and is written to a
`smoke-home-compare-*.json` evidence file. The suite output directory and
temporary root are excluded from the snapshot.

This is a metadata-level guard, not a syscall audit. Unrelated processes
writing to the real home during the run can cause a false positive; writes
that preserve all recorded metadata are outside its detection model.

## Output and exit codes

The default output directory is:

```text
target/tmp/qidi-test-results/<UTC timestamp>/
```

A timestamp collision gets a `-<pid>` suffix. An explicit `--output` directory
must be empty. Important files are:

- `summary.json` — machine-readable run, build, pager, environment, smoke, and
  per-target results;
- `targets.tsv` — the exact Cargo-discovered execution list;
- `cargo-test.json` — full Cargo JSON, including rendered compiler diagnostics;
- `cargo-test.stderr.log` — Cargo's stderr stream;
- `cargo-build-qidi.json` / `cargo-build-qidi.stderr.log` — pager build evidence;
- `pager-version.log` — version/commit probe output;
- `logs/<target>.log` — complete combined stdout/stderr for each target;
- `environment/*.json` — allowlist validation evidence;
- `smoke-home-*.json` — real-home before/after snapshots and comparisons;
- `targets/*.json` — one machine-readable record per executed target.

The console prints only build/discovery/pager status, one line per target, and
final totals. Full test output remains in the logs.

Tests run as direct child processes. The runner captures each process's combined
stdout/stderr into `logs/<target>.log`; libtest additionally captures individual
test output by default because the runner does not pass `--nocapture`. Output
written directly to an inherited terminal, `/dev/tty`, or a detached descendant
may escape this process-level capture, so the logs are not a PTY or syscall
audit.

`summary.json` sums every libtest `test result:` line in each target log before
aggregating targets. Snapshot comparison reports use `ok: true` only when the
metadata is unchanged.

Exit codes:

- `0`: all selected targets passed, or `--list` completed;
- `1`: at least one target failed/timed out, or smoke real-home verification
  failed;
- `2`: invalid usage, build failure, discovery failure, environment-policy
  failure, or pager provenance failure.

GNU `timeout` runs with `--verbose`. Exit 124 is reported as target status
`timed_out`. Exit 137 is reported as `timed_out` only when the log contains
timeout's `sending signal KILL` evidence; otherwise it remains `failed` with
`timed_out: false` and `termination: "sigkill_or_oom"`.

## Operational limitations

- The workspace prebuild is intentionally comprehensive and can take a long
  time or consume substantial disk space, even for `--smoke`, `--package`, or
  `--list`.
- Targets run serially; only libtest threads inside one binary run in parallel.
- Tests marked `#[ignore]` remain ignored because the runner does not pass
  `--ignored`.
- The environment policy is not network isolation. A test can still access the
  network if its code does so explicitly.
- Real-home verification is smoke-only and metadata-based; see the caveat
  above.
- Dirty-state detection records the checkout at startup; it does not prove that
  tests left the tree unchanged.
- Exit 137 is inherently ambiguous. Timeout's verbose KILL marker distinguishes
  the normal kill-after path, but it is textual evidence that a test could
  spoof, and an external SIGKILL or OOM event can still coincide with a timeout
  or produce incomplete evidence.
- Process-level stdout/stderr capture does not include output sent directly to
  a terminal or detached descendants.
- Temporary per-target homes are ephemeral. Full logs and machine-readable
  records are retained, but isolated filesystem state is not archived.
