#!/usr/bin/env bash
# Build once, discover Rust test executables from Cargo JSON, then run each
# binary directly with a scrubbed environment and an execution-only timeout.
set -Eeuo pipefail

umask 077

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/../.." && pwd -P)
HELPER="$SCRIPT_DIR/suite_json.py"
INVOCATION_DIR=$PWD

TEST_THREADS=2
TIMEOUT_SECS=300
PACKAGE_FILTER=""
PACKAGE_FILTER_SET=false
TEST_FILTER=""
TEST_FILTER_SET=false
OUTPUT_ARG=""
SMOKE=false
LIST_ONLY=false
ALLOW_DIRTY=false

usage() {
    cat <<'EOF'
Usage: tools/test/run-rust-suite.sh [options]

Build all workspace Rust test targets once, discover the resulting executables
from Cargo JSON, and run them serially in isolated environments.

Options:
  --package <crate>          Run only this Cargo package (execution filter).
  --test <substring>         Match a target name or "package --kind target" label.
  --test-threads <N>         Libtest threads per binary (default: 2).
  --test-threads=<N>         Same as --test-threads <N>.
  --timeout <seconds>        Per-binary execution timeout (default: 300).
  --timeout=<seconds>        Same as --timeout <seconds>.
  --list                     List discovered targets without running them.
  --smoke                    Run cf-version and cf-crash-handler with hostile
                             ambient secrets and verify real-home metadata.
  --output <dir>             Empty output directory (default:
                             target/tmp/qidi-test-results/<UTC timestamp>).
  --allow-dirty              Permit a dirty Git working tree (recorded in JSON).
  -h, --help                 Show this help.

The workspace prebuild is never wrapped in the per-target timeout.  Filters do
not reduce the prebuild.  Test binaries are invoked directly under `env -i`.
EOF
}

die() {
    printf 'error: %s\n' "$*" >&2
    exit 2
}

require_command() {
    command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

cleanup_tree() {
    local path=${1:-}
    if [[ -n $path && -d $path ]]; then
        # AGENTS.md requires listing a directory before removal.  This path is
        # always created by this script (mktemp or a per-target child thereof).
        ls -la -- "$path" >/dev/null 2>&1 || true
        rm -rf -- "$path"
    fi
}

cleanup() {
    cleanup_tree "${TEMP_ROOT:-}"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

helper() {
    python3 "$HELPER" "$@"
}

make_case_dirs() {
    local root=$1
    mkdir -p \
        "$root/home" \
        "$root/config" \
        "$root/data" \
        "$root/cache" \
        "$root/state" \
        "$root/tmp" \
        "$root/qidi-home" \
        "$root/cwd"
}

build_test_env() {
    local root=$1
    ENV_ARGS=(
        "PATH=$TEST_PATH"
        "HOME=$root/home"
        "XDG_CONFIG_HOME=$root/config"
        "XDG_DATA_HOME=$root/data"
        "XDG_CACHE_HOME=$root/cache"
        "XDG_STATE_HOME=$root/state"
        "TMPDIR=$root/tmp"
        "LANG=$LANG"
        "LC_ALL=C"
        "SHELL=$SHELL"
        "TERM=$TERM"
        "USER=$USER"
        "CARGO_TARGET_DIR=$TARGET_DIR"
        "CARGO_TERM_COLOR=$CARGO_TERM_COLOR"
        "NO_COLOR=$NO_COLOR"
        "RG_BIN_PATH=$RG_BIN_PATH"
        "PAGER_BINARY=$PAGER_BINARY"
        "QIDI_HOME=$root/qidi-home"
        "RUST_TEST_THREADS=$TEST_THREADS"
    )
    if [[ -n ${CARGO_HOME:-} ]]; then
        ENV_ARGS+=("CARGO_HOME=$CARGO_HOME")
    fi
    if [[ -n ${RUSTUP_HOME:-} ]]; then
        ENV_ARGS+=("RUSTUP_HOME=$RUSTUP_HOME")
    fi
    if [[ -n ${CARGO_PROFILE_DEV_DEBUG:-} ]]; then
        ENV_ARGS+=("CARGO_PROFILE_DEV_DEBUG=$CARGO_PROFILE_DEV_DEBUG")
    fi
    return 0
}

probe_environment() {
    local report=$1
    local probe_file rc=0
    probe_file=$(mktemp "$TEMP_ROOT/env.XXXXXX")
    "$ENV_BIN" -i "${ENV_ARGS[@]}" "$ENV_BIN" -0 >"$probe_file" || rc=$?
    if ((rc == 0)); then
        local -a check_args=(check-env "$probe_file" "$report")
        [[ $SMOKE == true ]] && check_args+=(--smoke)
        helper "${check_args[@]}" || rc=$?
    fi
    # The raw NUL-delimited dump contains values.  It is never evidence and is
    # removed immediately after name-only validation, including failure paths.
    rm -f -- "$probe_file"
    return "$rc"
}

while (($# > 0)); do
    case $1 in
        --package)
            (($# >= 2)) || die "--package requires a value"
            PACKAGE_FILTER=$2
            PACKAGE_FILTER_SET=true
            shift 2
            ;;
        --package=*)
            PACKAGE_FILTER=${1#*=}
            PACKAGE_FILTER_SET=true
            shift
            ;;
        --test)
            (($# >= 2)) || die "--test requires a value"
            TEST_FILTER=$2
            TEST_FILTER_SET=true
            shift 2
            ;;
        --test=*)
            TEST_FILTER=${1#*=}
            TEST_FILTER_SET=true
            shift
            ;;
        --test-threads)
            (($# >= 2)) || die "--test-threads requires a value"
            TEST_THREADS=$2
            shift 2
            ;;
        --test-threads=*)
            TEST_THREADS=${1#*=}
            shift
            ;;
        --timeout|--timeout-secs)
            (($# >= 2)) || die "$1 requires a value"
            TIMEOUT_SECS=$2
            shift 2
            ;;
        --timeout=*|--timeout-secs=*)
            TIMEOUT_SECS=${1#*=}
            shift
            ;;
        --list)
            LIST_ONLY=true
            shift
            ;;
        --smoke)
            SMOKE=true
            shift
            ;;
        --output)
            (($# >= 2)) || die "--output requires a value"
            OUTPUT_ARG=$2
            shift 2
            ;;
        --output=*)
            OUTPUT_ARG=${1#*=}
            shift
            ;;
        --allow-dirty)
            ALLOW_DIRTY=true
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "unknown argument: $1 (use --help)"
            ;;
    esac
done

[[ $TEST_THREADS =~ ^[1-9][0-9]*$ ]] || die "--test-threads must be a positive integer"
[[ $TIMEOUT_SECS =~ ^[1-9][0-9]*$ ]] || die "--timeout must be a positive integer"

for command_name in cargo rustc git python3 timeout env mktemp date sha256sum find grep dirname mkdir ls rm id; do
    require_command "$command_name"
done
[[ -f $HELPER ]] || die "helper not found: $HELPER"

filter_args=(validate-filters)
[[ $PACKAGE_FILTER_SET == true ]] && filter_args+=(--package "$PACKAGE_FILTER")
[[ $TEST_FILTER_SET == true ]] && filter_args+=(--test "$TEST_FILTER")
[[ $SMOKE == true ]] && filter_args+=(--smoke)
helper "${filter_args[@]}"

CARGO_BIN=$(command -v cargo)
GIT_BIN=$(command -v git)
ENV_BIN=$(command -v env)
TIMEOUT_BIN=$(command -v timeout)

ORIGINAL_HOME=${HOME:-}
[[ -n $ORIGINAL_HOME && -d $ORIGINAL_HOME ]] || die "HOME must point to an existing directory"
ORIGINAL_HOME=$(cd -- "$ORIGINAL_HOME" && pwd -P)
ORIGINAL_QIDI_HOME=${QIDI_HOME:-}

# Keep the real toolchain reachable while HOME itself is replaced per target.
if [[ -z ${CARGO_HOME:-} && -d $ORIGINAL_HOME/.cargo ]]; then
    CARGO_HOME="$ORIGINAL_HOME/.cargo"
    export CARGO_HOME
fi
if [[ -z ${RUSTUP_HOME:-} && -d $ORIGINAL_HOME/.rustup ]]; then
    RUSTUP_HOME="$ORIGINAL_HOME/.rustup"
    export RUSTUP_HOME
fi
if [[ -n ${CARGO_HOME:-} && -d $CARGO_HOME/bin ]]; then
    PATH="$CARGO_HOME/bin:${PATH:-/usr/local/bin:/usr/bin:/bin}"
    export PATH
fi
TEST_PATH=${PATH:-/usr/local/bin:/usr/bin:/bin}

if [[ -n ${CARGO_TARGET_DIR:-} ]]; then
    case $CARGO_TARGET_DIR in
        /*) TARGET_DIR=$CARGO_TARGET_DIR ;;
        *) TARGET_DIR="$REPO_ROOT/$CARGO_TARGET_DIR" ;;
    esac
else
    TARGET_DIR="$REPO_ROOT/target"
fi
mkdir -p -- "$TARGET_DIR"
TARGET_DIR=$(cd -- "$TARGET_DIR" && pwd -P)
export CARGO_TARGET_DIR="$TARGET_DIR"
PAGER_BINARY="$TARGET_DIR/debug/qidi"

if [[ -x /home/qidi/vendor/rg-15.0.0/rg ]]; then
    RG_BIN_PATH=/home/qidi/vendor/rg-15.0.0/rg
else
    RG_BIN_PATH=$(command -v rg || true)
    [[ -n $RG_BIN_PATH && -x $RG_BIN_PATH ]] || die "rg not found on PATH and vendored rg is unavailable"
fi

export LC_ALL=C
export RUST_TEST_THREADS="$TEST_THREADS"
export CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-never}"
export NO_COLOR=1
LANG=${LANG:-C}
SHELL=${SHELL:-/bin/bash}
TERM=${TERM:-xterm-256color}
USER=${USER:-$(id -un)}
export LANG SHELL TERM USER

STARTED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
STARTED_NS=$(date +%s%N)
GIT_HEAD=$("$GIT_BIN" -C "$REPO_ROOT" rev-parse HEAD)
GIT_SHORT_HEAD=$("$GIT_BIN" -C "$REPO_ROOT" rev-parse --short HEAD)
GIT_STATUS=$("$GIT_BIN" -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)
GIT_DIRTY=false
if [[ -n $GIT_STATUS ]]; then
    GIT_DIRTY=true
fi
CARGO_VERSION=$("$CARGO_BIN" --version)
RUSTC_VERSION=$(rustc --version)

if [[ -n $OUTPUT_ARG ]]; then
    case $OUTPUT_ARG in
        /*) OUTPUT_DIR=$OUTPUT_ARG ;;
        *) OUTPUT_DIR="$INVOCATION_DIR/$OUTPUT_ARG" ;;
    esac
else
    stamp=$(date -u +%Y%m%dT%H%M%SZ)
    OUTPUT_DIR="$REPO_ROOT/target/tmp/qidi-test-results/$stamp"
    if [[ -e $OUTPUT_DIR ]]; then
        OUTPUT_DIR="$OUTPUT_DIR-$$"
    fi
fi
mkdir -p -- "$OUTPUT_DIR"
if [[ -n $(find "$OUTPUT_DIR" -mindepth 1 -maxdepth 1 -print -quit) ]]; then
    die "output directory is not empty: $OUTPUT_DIR"
fi
OUTPUT_DIR=$(cd -- "$OUTPUT_DIR" && pwd -P)

TEMP_ROOT=$(mktemp -d /tmp/qidi-t.XXXXXX)
RECORDS_DIR="$OUTPUT_DIR/targets"
BUILD_JSON="$OUTPUT_DIR/cargo-test.json"
BUILD_LOG="$OUTPUT_DIR/cargo-test.stderr.log"
BUILD_RESULT="$OUTPUT_DIR/build-result.json"
PAGER_JSON="$OUTPUT_DIR/cargo-build-qidi.json"
PAGER_LOG="$OUTPUT_DIR/cargo-build-qidi.stderr.log"
PAGER_ARTIFACT="$OUTPUT_DIR/pager-artifact.json"
PAGER_RESULT="$OUTPUT_DIR/pager-result.json"
PAGER_VERSION_LOG="$OUTPUT_DIR/pager-version.log"
INFRA_RESULT="$OUTPUT_DIR/infra-result.json"
TARGETS_TSV="$OUTPUT_DIR/targets.tsv"
RUN_METADATA="$OUTPUT_DIR/run-metadata.json"
SUMMARY="$OUTPUT_DIR/summary.json"
mkdir -p -- "$RECORDS_DIR" "$OUTPUT_DIR/logs" "$OUTPUT_DIR/environment"

HOSTILE_SECRET_NAMES=(
    QIDI_PROXY_API_KEY
    OPENAI_API_KEY
    ANTHROPIC_API_KEY
    XAI_API_KEY
    GEMINI_API_KEY
    GOOGLE_API_KEY
    AZURE_OPENAI_API_KEY
    GROQ_API_KEY
    MISTRAL_API_KEY
    AWS_ACCESS_KEY_ID
    AWS_SECRET_ACCESS_KEY
    AWS_SESSION_TOKEN
    GITHUB_TOKEN
    GH_TOKEN
    GITLAB_TOKEN
    HF_TOKEN
    QIDI_AGENT_SECRET
    QIDI_DEPLOYMENT_KEY
    DATABASE_PASSWORD
)
HOSTILE_VARS_CSV=""
if [[ $SMOKE == true ]]; then
    HOSTILE_VARS_CSV=$(IFS=,; printf '%s' "${HOSTILE_SECRET_NAMES[*]}")
fi

helper init "$RUN_METADATA" \
    "repo_root=$REPO_ROOT" \
    "started_at=$STARTED_AT" \
    "started_ns=$STARTED_NS" \
    "git_head=$GIT_HEAD" \
    "git_short_head=$GIT_SHORT_HEAD" \
    "git_dirty=$GIT_DIRTY" \
    "allow_dirty=$ALLOW_DIRTY" \
    "cargo_version=$CARGO_VERSION" \
    "rustc_version=$RUSTC_VERSION" \
    "target_dir=$TARGET_DIR" \
    "temp_root=$TEMP_ROOT" \
    "output_dir=$OUTPUT_DIR" \
    "test_threads=$TEST_THREADS" \
    "timeout_secs=$TIMEOUT_SECS" \
    "package=$PACKAGE_FILTER" \
    "test_filter=$TEST_FILTER" \
    "smoke=$SMOKE" \
    "list=$LIST_ONLY" \
    "hostile_variables=$HOSTILE_VARS_CSV"

SMOKE_REPORTS=()
ENV_REPORTS=()

finalize_summary() {
    local status=$1
    local exit_code=$2
    local -a args=(
        --summary "$SUMMARY"
        --metadata "$RUN_METADATA"
        --records-dir "$RECORDS_DIR"
        --targets-tsv "$TARGETS_TSV"
        --status "$status"
        --exit-code "$exit_code"
        --finished-at "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
        --finished-ns "$(date +%s%N)"
    )
    [[ -f $BUILD_RESULT ]] && args+=(--build-result "$BUILD_RESULT")
    [[ -f $PAGER_RESULT ]] && args+=(--pager-result "$PAGER_RESULT")
    [[ -f $INFRA_RESULT ]] && args+=(--infra-result "$INFRA_RESULT")
    local report
    for report in "${SMOKE_REPORTS[@]}"; do
        args+=(--smoke-report "$report")
    done
    for report in "${ENV_REPORTS[@]}"; do
        args+=(--environment-report "$report")
    done
    helper finalize "${args[@]}"
}

if [[ $GIT_DIRTY == true && $ALLOW_DIRTY == false ]]; then
    helper result "$INFRA_RESULT" \
        "status=failed" \
        "error=Git working tree is dirty; pass --allow-dirty to override"
    printf '[git] FAILED: working tree is dirty (use --allow-dirty to override)\n' >&2
    finalize_summary infra_failed 2
    exit 2
fi

# Arm deliberately invalid secrets before any child process.  Cargo builds and
# tests all run under env -i, so these values must not reach either one.
if [[ $SMOKE == true && $LIST_ONLY == false ]]; then
    for secret_name in "${HOSTILE_SECRET_NAMES[@]}"; do
        export "$secret_name=qidi-test-hostile-${secret_name}-not-a-real-secret"
    done
fi

BUILD_ROOT="$TEMP_ROOT/build"
make_case_dirs "$BUILD_ROOT"
build_test_env "$BUILD_ROOT"
BUILD_ENV_REPORT="$OUTPUT_DIR/environment/build.json"
if ! probe_environment "$BUILD_ENV_REPORT"; then
    helper result "$INFRA_RESULT" "status=failed" "error=build environment failed allowlist validation"
    finalize_summary infra_failed 2
    exit 2
fi
ENV_REPORTS+=("$BUILD_ENV_REPORT")

printf '[build] cargo test --workspace --lib --tests --no-run --locked\n'
BUILD_CMD=("$CARGO_BIN" test --workspace --lib --tests --no-run --locked --message-format=json)
printf -v BUILD_CMD_STR '%q ' "${BUILD_CMD[@]}"
build_started_ns=$(date +%s%N)
build_started_seconds=$SECONDS
set +e
(
    cd -- "$REPO_ROOT"
    "$ENV_BIN" -i "${ENV_ARGS[@]}" "${BUILD_CMD[@]}"
) >"$BUILD_JSON" 2>"$BUILD_LOG"
build_rc=$?
set -e
build_finished_ns=$(date +%s%N)
if ((build_rc == 0)); then
    build_status=passed
else
    build_status=failed
fi
helper result "$BUILD_RESULT" \
    "status=$build_status" \
    "exit_code=$build_rc" \
    "started_ns=$build_started_ns" \
    "finished_ns=$build_finished_ns" \
    "command=$BUILD_CMD_STR" \
    "environment_policy=strict-allowlist" \
    "env_report=$BUILD_ENV_REPORT" \
    "log=$BUILD_LOG" \
    "json=$BUILD_JSON"
if ((build_rc != 0)); then
    printf '[build] FAILED (exit %d); full output: %s\n' "$build_rc" "$BUILD_JSON" >&2
    finalize_summary build_failed 2
    exit 2
fi
printf '[build] ok (%ds)\n' "$((SECONDS - build_started_seconds))"

discover_args=(discover "$BUILD_JSON" "$REPO_ROOT" "$TARGETS_TSV")
[[ -n $PACKAGE_FILTER ]] && discover_args+=(--package "$PACKAGE_FILTER")
[[ -n $TEST_FILTER ]] && discover_args+=(--test "$TEST_FILTER")
[[ $SMOKE == true ]] && discover_args+=(--smoke)
if ! discovered_count=$(helper "${discover_args[@]}"); then
    helper result "$INFRA_RESULT" "status=failed" "error=failed to discover test executables from Cargo JSON"
    finalize_summary infra_failed 2
    exit 2
fi
helper update "$RUN_METADATA" "discovered_count=$discovered_count"
if ((discovered_count == 0)); then
    helper result "$INFRA_RESULT" "status=failed" "error=no test executables matched the requested filters"
    printf '[discover] no matching test executables\n' >&2
    finalize_summary infra_failed 2
    exit 2
fi
printf '[discover] %d test executable(s)\n' "$discovered_count"

PAGER_BUILD_ROOT="$TEMP_ROOT/pager-build"
make_case_dirs "$PAGER_BUILD_ROOT"
build_test_env "$PAGER_BUILD_ROOT"
PAGER_BUILD_ENV_REPORT="$OUTPUT_DIR/environment/pager-build.json"
if ! probe_environment "$PAGER_BUILD_ENV_REPORT"; then
    helper result "$INFRA_RESULT" "status=failed" "error=pager build environment failed allowlist validation"
    finalize_summary infra_failed 2
    exit 2
fi
ENV_REPORTS+=("$PAGER_BUILD_ENV_REPORT")

printf '[pager] cargo build --locked -p cf-pager-bin --bin qidi\n'
PAGER_CMD=("$CARGO_BIN" build --locked -p cf-pager-bin --bin qidi --message-format=json)
printf -v PAGER_CMD_STR '%q ' "${PAGER_CMD[@]}"
pager_started_ns=$(date +%s%N)
pager_started_seconds=$SECONDS
set +e
(
    cd -- "$REPO_ROOT"
    "$ENV_BIN" -i "${ENV_ARGS[@]}" "${PAGER_CMD[@]}"
) >"$PAGER_JSON" 2>"$PAGER_LOG"
pager_rc=$?
set -e
pager_finished_ns=$(date +%s%N)
if ((pager_rc != 0)); then
    helper result "$PAGER_RESULT" \
        "status=failed" \
        "exit_code=$pager_rc" \
        "started_ns=$pager_started_ns" \
        "finished_ns=$pager_finished_ns" \
        "command=$PAGER_CMD_STR" \
        "environment_policy=strict-allowlist" \
        "env_report=$PAGER_BUILD_ENV_REPORT" \
        "log=$PAGER_LOG" \
        "json=$PAGER_JSON" \
        "error=qidi build failed"
    printf '[pager] FAILED (exit %d); full output: %s\n' "$pager_rc" "$PAGER_JSON" >&2
    finalize_summary infra_failed 2
    exit 2
fi

if ! pager_error=$(helper pager-artifact "$PAGER_JSON" "$REPO_ROOT" "$PAGER_BINARY" "$PAGER_ARTIFACT" 2>&1); then
    helper result "$PAGER_RESULT" \
        "status=failed" \
        "started_ns=$pager_started_ns" \
        "finished_ns=$pager_finished_ns" \
        "command=$PAGER_CMD_STR" \
        "environment_policy=strict-allowlist" \
        "env_report=$PAGER_BUILD_ENV_REPORT" \
        "log=$PAGER_LOG" \
        "json=$PAGER_JSON" \
        "error=$pager_error"
    printf '[pager] FAILED: %s\n' "$pager_error" >&2
    finalize_summary infra_failed 2
    exit 2
fi

current_head=$("$GIT_BIN" -C "$REPO_ROOT" rev-parse HEAD)
if [[ $current_head != "$GIT_HEAD" ]]; then
    helper result "$PAGER_RESULT" \
        "status=failed" \
        "command=$PAGER_CMD_STR" \
        "environment_policy=strict-allowlist" \
        "env_report=$PAGER_BUILD_ENV_REPORT" \
        "log=$PAGER_LOG" \
        "json=$PAGER_JSON" \
        "artifact=$PAGER_ARTIFACT" \
        "expected_commit=$GIT_SHORT_HEAD" \
        "error=Git HEAD changed during the build"
    printf '[pager] FAILED: Git HEAD changed during the build\n' >&2
    finalize_summary infra_failed 2
    exit 2
fi

PROBE_ROOT="$TEMP_ROOT/probe"
make_case_dirs "$PROBE_ROOT"
build_test_env "$PROBE_ROOT"
PROBE_ENV_REPORT="$OUTPUT_DIR/environment/probe.json"
if ! probe_environment "$PROBE_ENV_REPORT"; then
    ENV_REPORTS+=("$PROBE_ENV_REPORT")
    helper result "$INFRA_RESULT" "status=failed" "error=scrubbed environment failed allowlist validation"
    finalize_summary infra_failed 2
    exit 2
fi
ENV_REPORTS+=("$PROBE_ENV_REPORT")

set +e
(
    cd -- "$PROBE_ROOT/cwd"
    "$TIMEOUT_BIN" --kill-after=2s 30s "$ENV_BIN" -i "${ENV_ARGS[@]}" "$PAGER_BINARY" --version
) >"$PAGER_VERSION_LOG" 2>&1
pager_probe_rc=$?
set -e
PAGER_VERSION=$(<"$PAGER_VERSION_LOG")
ACTUAL_COMMIT=""
if [[ $PAGER_VERSION =~ \(([0-9a-fA-F]+)\) ]]; then
    ACTUAL_COMMIT=${BASH_REMATCH[1]}
fi
pager_probe_error=""
if ((pager_probe_rc != 0)); then
    pager_probe_error="qidi --version exited $pager_probe_rc"
elif [[ $PAGER_VERSION != qidi\ * ]]; then
    pager_probe_error="qidi --version returned unexpected output"
elif [[ -z $ACTUAL_COMMIT || $ACTUAL_COMMIT != "$GIT_SHORT_HEAD" ]]; then
    pager_probe_error="qidi commit provenance mismatch: expected $GIT_SHORT_HEAD, got ${ACTUAL_COMMIT:-none}"
fi
if [[ -n $pager_probe_error ]]; then
    helper result "$PAGER_RESULT" \
        "status=failed" \
        "started_ns=$pager_started_ns" \
        "finished_ns=$pager_finished_ns" \
        "command=$PAGER_CMD_STR" \
        "log=$PAGER_LOG" \
        "json=$PAGER_JSON" \
        "artifact=$PAGER_ARTIFACT" \
        "version=$PAGER_VERSION" \
        "expected_commit=$GIT_SHORT_HEAD" \
        "actual_commit=$ACTUAL_COMMIT" \
        "probe_log=$PAGER_VERSION_LOG" \
        "probe_exit_code=$pager_probe_rc" \
        "error=$pager_probe_error"
    printf '[pager] FAILED: %s\n' "$pager_probe_error" >&2
    finalize_summary infra_failed 2
    exit 2
fi
read -r PAGER_SHA256 _ < <(sha256sum "$PAGER_BINARY")
helper result "$PAGER_RESULT" \
    "status=passed" \
    "started_ns=$pager_started_ns" \
    "finished_ns=$pager_finished_ns" \
    "command=$PAGER_CMD_STR" \
    "log=$PAGER_LOG" \
    "json=$PAGER_JSON" \
    "artifact=$PAGER_ARTIFACT" \
    "version=$PAGER_VERSION" \
    "expected_commit=$GIT_SHORT_HEAD" \
    "actual_commit=$ACTUAL_COMMIT" \
    "sha256=$PAGER_SHA256" \
    "probe_log=$PAGER_VERSION_LOG" \
    "probe_exit_code=$pager_probe_rc"
printf '[pager] ok (%ds): %s\n' "$((SECONDS - pager_started_seconds))" "$PAGER_VERSION"

if [[ $LIST_ONLY == true ]]; then
    while IFS=$'\t' read -r slug _package _target _kinds executable label; do
        [[ -n $slug ]] || continue
        printf '%s\t%s\n' "$label" "$executable"
    done <"$TARGETS_TSV"
    finalize_summary listed 0
    printf '[list] summary: %s\n' "$SUMMARY"
    exit 0
fi

SMOKE_BEFORE=()
SMOKE_AFTER=()
SMOKE_COMPARE=()
if [[ $SMOKE == true ]]; then
    smoke_roots=("$ORIGINAL_HOME")
    if [[ -n $ORIGINAL_QIDI_HOME && -d $ORIGINAL_QIDI_HOME ]]; then
        case $ORIGINAL_QIDI_HOME in
            "$ORIGINAL_HOME"|"$ORIGINAL_HOME"/*) ;;
            *) smoke_roots+=("$ORIGINAL_QIDI_HOME") ;;
        esac
    fi
    smoke_snapshot_excludes=("$OUTPUT_DIR" "$TEMP_ROOT")
    # Hosted runners continuously touch agent/toolchain state under $HOME
    # (`actions-runner/_diag`, cargo/rustup caches). Those are runner-owned
    # mutable paths, not test output; exclude them so the isolation check only
    # reports real test side effects.
    for relative in actions-runner .cargo .rustup .cache; do
        candidate="$ORIGINAL_HOME/$relative"
        [[ -e $candidate ]] && smoke_snapshot_excludes+=("$candidate")
    done
    for root in "${smoke_roots[@]}"; do
        before="$OUTPUT_DIR/smoke-home-before-${#SMOKE_BEFORE[@]}.json"
        if ! helper snapshot "$root" "$before" "${smoke_snapshot_excludes[@]}"; then
            helper result "$INFRA_RESULT" "status=failed" "error=real-home snapshot failed for $root"
            finalize_summary infra_failed 2
            exit 2
        fi
        SMOKE_BEFORE+=("$before")
        SMOKE_AFTER+=("$OUTPUT_DIR/smoke-home-after-${#SMOKE_AFTER[@]}.json")
        SMOKE_COMPARE+=("$OUTPUT_DIR/smoke-home-compare-${#SMOKE_COMPARE[@]}.json")
    done
    printf '[smoke] real-home baseline captured (%d root(s))\n' "${#smoke_roots[@]}"
fi

failed_targets=0
timed_out_targets=0
target_index=0
while IFS=$'\t' read -r slug package target kinds executable label; do
    [[ -n $slug ]] || continue
    target_index=$((target_index + 1))
    # Keep TMPDIR/socket paths short; the descriptive slug belongs in logs and
    # result records, not in filesystem paths used by PTY/IPC tests.
    case_root="$TEMP_ROOT/$target_index"
    make_case_dirs "$case_root"
    build_test_env "$case_root"

    target_env_report="$OUTPUT_DIR/environment/$slug.json"
    if ! probe_environment "$target_env_report"; then
        ENV_REPORTS+=("$target_env_report")
        helper result "$INFRA_RESULT" "status=failed" "error=environment allowlist validation failed for $label"
        finalize_summary infra_failed 2
        exit 2
    fi

    log="$OUTPUT_DIR/logs/$slug.log"
    test_cmd=(
        "$TIMEOUT_BIN" --verbose --kill-after=5s "${TIMEOUT_SECS}s"
        "$ENV_BIN" -i "${ENV_ARGS[@]}" "$executable"
    )
    # Persist only a redacted command shape.  ENV_ARGS contains values and must
    # never be written into targets/*.json or summary.json.
    printf -v test_cmd_str '%q ' \
        "$TIMEOUT_BIN" --verbose --kill-after=5s "${TIMEOUT_SECS}s" \
        "$ENV_BIN" -i '[redacted allowlisted environment]' "$executable"
    target_started_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)
    target_started_ns=$(date +%s%N)
    set +e
    (
        cd -- "$case_root/cwd"
        "${test_cmd[@]}"
    ) >"$log" 2>&1
    target_rc=$?
    set -e
    target_finished_ns=$(date +%s%N)
    target_finished_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)

    timeout_kill_observed=false
    if grep -Fq 'timeout: sending signal KILL' "$log"; then
        timeout_kill_observed=true
    fi

    target_status=failed
    timed_out=false
    termination=exit
    if ((target_rc == 0)); then
        target_status=passed
    elif ((target_rc == 124)); then
        target_status=timed_out
        timed_out=true
        termination=timeout
        timed_out_targets=$((timed_out_targets + 1))
    elif ((target_rc == 137)) && [[ $timeout_kill_observed == true ]]; then
        target_status=timed_out
        timed_out=true
        termination=timeout_sigkill
        timed_out_targets=$((timed_out_targets + 1))
    elif ((target_rc == 137)); then
        # SIGKILL may come from the OOM killer, an external actor, or the test
        # itself.  Without timeout's verbose KILL marker it is not a timeout.
        termination=sigkill_or_oom
        failed_targets=$((failed_targets + 1))
    else
        failed_targets=$((failed_targets + 1))
    fi

    duration_display=$(helper record "$RECORDS_DIR" \
        "index=$target_index" \
        "slug=$slug" \
        "package=$package" \
        "target=$target" \
        "kinds=$kinds" \
        "label=$label" \
        "executable=$executable" \
        "status=$target_status" \
        "exit_code=$target_rc" \
        "timed_out=$timed_out" \
        "termination=$termination" \
        "timeout_kill_observed=$timeout_kill_observed" \
        "environment_policy=strict-allowlist" \
        "started_at=$target_started_at" \
        "finished_at=$target_finished_at" \
        "started_ns=$target_started_ns" \
        "finished_ns=$target_finished_ns" \
        "log=$log" \
        "env_report=$target_env_report" \
        "env_dir=$case_root" \
        "cwd=$case_root/cwd" \
        "command=$test_cmd_str")
    printf '[%s] %s (%ss)\n' "$target_status" "$label" "$duration_display"
    cleanup_tree "$case_root"
done <"$TARGETS_TSV"

smoke_failed=false
if [[ $SMOKE == true ]]; then
    for index in "${!SMOKE_BEFORE[@]}"; do
        root=${smoke_roots[$index]}
        after=${SMOKE_AFTER[$index]}
        compare=${SMOKE_COMPARE[$index]}
        if ! helper snapshot "$root" "$after" "${smoke_snapshot_excludes[@]}"; then
            smoke_failed=true
            SMOKE_REPORTS+=("$after")
            continue
        fi
        if helper compare "${SMOKE_BEFORE[$index]}" "$after" "$compare"; then
            :
        else
            smoke_failed=true
        fi
        SMOKE_REPORTS+=("$compare")
    done
    if [[ $smoke_failed == true ]]; then
        printf '[smoke] FAILED: real-home metadata changed or could not be verified\n' >&2
    else
        printf '[smoke] real-home metadata unchanged\n'
    fi
fi

overall_rc=0
if ((failed_targets > 0 || timed_out_targets > 0)); then
    overall_rc=1
fi
if [[ $smoke_failed == true ]]; then
    overall_rc=1
fi
if ((overall_rc == 0)); then
    final_status=passed
else
    final_status=failed
fi
finalize_summary "$final_status" "$overall_rc"

printf '\nRust suite: %s\n' "$final_status"
printf '  targets: %d total, %d passed, %d failed, %d timed out\n' \
    "$target_index" "$((target_index - failed_targets - timed_out_targets))" \
    "$failed_targets" "$timed_out_targets"
printf '  summary: %s\n' "$SUMMARY"
exit "$overall_rc"
