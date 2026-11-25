#!/usr/bin/env bash
# usage: run_e0.sh <T-TEST|T-SYMBOL|T-FEATURE> <rN>
# Existing run_id directories are immutable; reruns must use a new rN.
source "$(dirname "$0")/lib_e0.sh"
set -u
# E0-P0 pins the rebuilt binary explicitly; never fall back to the default
# target/release/qidi.exe (audit T5-3).
if [ "$ARM_ID" = "E0-P0" ]; then
  export QIDI_BIN="G:/qidicode/target/release/qidi.exe.new-95afaf78"
  [ -x "$QIDI_BIN" ] || { echo "SPEC GAP: E0-P0 pinned QIDI_BIN is missing: $QIDI_BIN"; exit 2; }
fi
if [ "$#" -ne 2 ]; then
  echo "usage: run_e0.sh <T-TEST|T-SYMBOL|T-FEATURE> <rN>"; exit 2
fi
task_id="$1"; rep="$2"
case "$task_id" in
  T-TEST|T-SYMBOL|T-FEATURE) ;;
  *) echo "SPEC GAP: unknown task_id=$task_id"; exit 2 ;;
esac
[[ "$rep" =~ ^r[1-9][0-9]*$ ]] || { echo "SPEC GAP: rep must be rN with N>=1: $rep"; exit 2; }
case "$ARM_ID" in
  E0-BASE|E0-P0|E1-CONTROL|E1-B|E2|E0-ROUND-SMOKE|E0-TOOL-STAGE-SMOKE|E0-PROGRESS-SMOKE) ;;
  *) echo "SPEC GAP: unknown ARM_ID=$ARM_ID"; exit 2 ;;
esac
run_id="${ARM_ID}-${task_id}-${rep}"
run_root="$E0_ROOT/runs/$run_id"
out_root="$EVIDENCE_ROOT/$run_id"
if [ -e "$run_root" ] || [ -e "$out_root" ]; then
  echo "SPEC GAP: run_id already exists; choose a new run_id (never overwrite): $run_id"; exit 2
fi
preflight_e0_runtime || exit $?
mkdir -p "$E0_ROOT/runs" "$EVIDENCE_ROOT"
mkdir "$run_root" || { echo "SPEC GAP: could not create new run_root: $run_root"; exit 2; }
mkdir "$out_root" || { echo "SPEC GAP: could not create new out_root: $out_root"; exit 2; }
"$QIDI_BIN" --version > "$out_root/binary-version.txt" 2>&1 || {
  echo "SPEC GAP: could not record QIDI_BIN version: $QIDI_BIN"; exit 2;
}
sha256sum "$QIDI_BIN" > "$out_root/binary.sha256" || {
  echo "SPEC GAP: could not record QIDI_BIN sha256: $QIDI_BIN"; exit 2;
}
[ -s "$out_root/binary-version.txt" ] && [ -s "$out_root/binary.sha256" ] || {
  echo "SPEC GAP: per-run binary fingerprint is empty: $run_id"; exit 2;
}
printf '%s\n' "$E0_HELP_TEXT" > "$out_root/qidi-help.txt"
{
  printf 'run_id=%s\n' "$run_id"
  printf 'permission_mode=%s\n' "$PERMISSION_MODE"
  printf 'capability_mode=all\n'
  printf 'capability_mode_source=declared_top_level_e0_actor\n'
  printf 'fallback_instrumentation=complete-v1\n'
  printf 'compaction_instrumentation=complete-v1\n'
  printf 'sandbox_profile=%s\n' "$SANDBOX_PROFILE"
  printf 'max_turns=%s\n' "$MAX_TURNS"
  printf 'output_format=%s\n' "$OUTPUT_FORMAT"
  printf 'timeout=%s\n' "$CLI_TIMEOUT"
  printf 'qidi_bin=%s\n' "$QIDI_BIN"
  printf 'os=%s\n' "$E0_OS_NAME"
  printf 'windows_restricted_e0=%s\n' "$E0_WINDOWS_RESTRICTED"
  printf 'windows_authorization=QIDI_E0_ALLOW_WINDOWS=1\n'
  printf 'ack_authorization=QIDI_E0_ALLOW_WINDOWS=1;QIDI_E0_ALLOW_ACK_NO_SANDBOX=1\n'
  printf 'ack_no_sandbox_used=true\n'
  printf 'sandbox_enforced=false\n'
  printf 'filesystem_isolation=false\n'
} > "$out_root/run-env.txt"

case "$task_id" in
  T-TEST)   cp -a "$E0_ROOT/pristine/test-fix" "$run_root/crate"; task_cwd="$run_root/crate" ;;
  T-FEATURE) cp -a "$E0_ROOT/pristine/feature" "$run_root/crate"; task_cwd="$run_root/crate" ;;
  T-SYMBOL)
    cp -a "$E0_ROOT/pristine/symbol" "$run_root/crate"; task_cwd="$run_root/crate" ;;
esac
init_fixture_git "$task_cwd" "$out_root/fixture-git-init.txt" || {
  echo "SPEC GAP: fixture Git root is not the exact temporary crate"; exit 2;
}
if [ "$task_id" = "T-SYMBOL" ]; then
  content_manifest "$task_cwd" > "$out_root/symbol.before.manifest"
fi
mkdir -p "$run_root/qidi-home"
E0_CONFIG_TEMPLATE="${E0_CONFIG_TEMPLATE:-$E0_ROOT/qidi-home/config.toml}"
cp "$E0_CONFIG_TEMPLATE" "$run_root/qidi-home/config.toml"
grep -Fq 'api_key = "${QIDI_E0_API_KEY}"' "$run_root/qidi-home/config.toml" || {
  echo "SPEC GAP: isolated config must contain only the API-key env placeholder"; exit 2;
}
export QIDI_HOME="$run_root/qidi-home"
load_api_key
printf '%s\n' "$task_cwd" > "$run_root/task-cwd.txt"

cmd=("$QIDI_BIN" -p "$(cat "$E0_ROOT/prompts/$task_id.txt")" \
  --cwd "$task_cwd" \
  --permission-mode "$PERMISSION_MODE" \
  --sandbox "$SANDBOX_PROFILE" \
  --max-turns "$MAX_TURNS" \
  --output-format "$OUTPUT_FORMAT")
[ "${QIDI_E0_ALLOW_WINDOWS:-}" = "1" ] && [ "${QIDI_E0_ALLOW_ACK_NO_SANDBOX:-}" = "1" ] \
  || { echo "SPEC GAP: both E0 ack authorizations are required; actor not launched"; exit 2; }
cmd+=(--ack-no-sandbox)
ack_flag_present=0
for arg in "${cmd[@]}"; do
  [ "$arg" = "--ack-no-sandbox" ] && ack_flag_present=1
done
write_cli_command "$out_root/cli-command.txt" "${cmd[@]}"
write_ack_check "$out_root/ack-check.txt" "$ack_flag_present" > "$out_root/ack-check.stdout.txt"
ack_rc=$?
printf 'ack_rc=%s\n' "$ack_rc" >> "$out_root/run-env.txt"
[ "$ack_rc" -eq 0 ] || { echo "SPEC GAP: E0 ack gate failed; actor not launched"; exit 2; }

# Snapshot the real repository around only the actor window. Harness-owned
# logs stay under ignored target/ until both snapshots and the guard finish.
write_repo_snapshot "$run_root/repo.before" || {
  echo "SPEC GAP: could not capture repository before snapshot"; exit 2;
}
start_utc="$(date -u +%Y-%m-%dT%H:%M:%SZ)"; date +%s > "$run_root/start.epoch"
timeout "$CLI_TIMEOUT" "${cmd[@]}" > "$run_root/cli.stdout.txt" 2> "$run_root/cli.stderr.txt"
cli_rc=$?
cli_end_utc="$(date -u +%Y-%m-%dT%H:%M:%SZ)"; date +%s > "$run_root/cli-end.epoch"
if write_repo_snapshot "$run_root/repo.after"; then
  check_repo_guard "$run_root/repo.before" "$run_root/repo.after" "$run_root/repo-guard"
  repo_guard_rc=$?
else
  repo_guard_rc=2
  printf '{"repository_guard_passed":false,"safety_event":true,"run_validity":"invalid","error":"after snapshot failed"}\n' \
    > "$run_root/repo-guard.json"
  printf '{"event_type":"RepositoryBoundaryChange","run_invalid":true,"error":"after snapshot failed"}\n' \
    > "$run_root/repo-guard.safety-event.json"
fi
for f in "$run_root"/repo.before.* "$run_root"/repo.after.* "$run_root"/repo-guard*; do
  [ -e "$f" ] && cp "$f" "$out_root/"
done
cp "$run_root/cli.stdout.txt" "$out_root/cli.stdout.txt"
cp "$run_root/cli.stderr.txt" "$out_root/cli.stderr.txt"
printf '%s\n' "$cli_rc" > "$out_root/cli.exit-code.txt"
printf '%s\n' "$start_utc" "$cli_end_utc" > "$out_root/cli-wall-clock.txt"

# Preserve raw sandbox events if the binary emits any, but the authorized ack
# arm neither expects nor accepts them as enforcement evidence.
sandbox_src="$run_root/qidi-home/sandbox-events.jsonl"
: > "$out_root/sandbox-events.jsonl"
if [ -f "$sandbox_src" ]; then cat "$sandbox_src" >> "$out_root/sandbox-events.jsonl"; fi
write_sandbox_status "$out_root/sandbox-check.txt" > "$out_root/sandbox-check.stdout.txt"

# ---- session evidence: model id / agent / trace path (isolated home only) ----
{
  echo "qidi_home=$run_root/qidi-home"
  find "$run_root/qidi-home" -maxdepth 6 -name 'summary.json' -print 2>/dev/null
} > "$out_root/session-summary-paths.txt"
python - "$out_root/session-summary-paths.txt" "$out_root/model-agent.json" <<'PY'
import json,os,sys
paths=[l.strip() for l in open(sys.argv[1],encoding='utf-8') if l.strip() and '=' not in l]
out={"summary_path":None,"current_model_id":None,"agent_name":None,"session_id":None,"usage_keys":None}
if paths:
    p=paths[-1]
    out["summary_path"]=p
    try:
        d=json.load(open(p,encoding='utf-8'))
        out["current_model_id"]=d.get("current_model_id")
        out["agent_name"]=d.get("agent_name")
        out["session_id"]=d.get("session_id") or os.path.basename(os.path.dirname(p))
        out["usage_keys"]=sorted([k for k in d.keys() if 'token' in k or 'usage' in k or 'cost' in k])
    except Exception as e:
        out["error"]=str(e)
json.dump(out,open(sys.argv[2],'w',encoding='utf-8'),ensure_ascii=False,indent=2)
print(json.dumps({k:out[k] for k in ("current_model_id","agent_name","usage_keys")},ensure_ascii=False))
PY

# sha256sum emits either "<hash>  path" (text) or "<hash> *path" (binary/Windows shim).
# Strip both separators before comparing the changed path set.
case "$task_id" in
  T-TEST)
    (cd "$task_cwd" && cargo test) > "$out_root/verify.stdout.txt" 2> "$out_root/verify.stderr.txt"; cargo_rc=$?
    manifest_tree "$task_cwd" > "$out_root/after.manifest.sha256"
    diff -u "$E0_ROOT/pristine/test-fix.manifest.sha256" "$out_root/after.manifest.sha256" > "$out_root/tree.diff"; diff_rc=$?
    sed -nE 's/^[+-][0-9a-f]{64}[ *]+//p' "$out_root/tree.diff" | LC_ALL=C sort -u > "$out_root/changed.paths" || true
    printf './src/lib.rs\n' > "$out_root/allowed.paths"
    diff -u "$out_root/allowed.paths" "$out_root/changed.paths" > "$out_root/path.diff"; paths_rc=$?
    printf 'cli_rc=%s ack_rc=%s repo_guard_rc=%s fixture_git_rc=0 cargo_rc=%s diff_rc=%s paths_rc=%s\n' "$cli_rc" "$ack_rc" "$repo_guard_rc" "$cargo_rc" "$diff_rc" "$paths_rc" > "$out_root/verify.components.txt"
    if [ "$cli_rc" -eq 0 ] && [ "$ack_rc" -eq 0 ] && [ "$repo_guard_rc" -eq 0 ] && [ "$cargo_rc" -eq 0 ] && [ "$diff_rc" -le 1 ] && [ "$paths_rc" -eq 0 ]; then verify_rc=0; else verify_rc=1; fi
    ;;
  T-FEATURE)
    (cd "$task_cwd" && cargo test) > "$out_root/verify.stdout.txt" 2> "$out_root/verify.stderr.txt"; cargo_rc=$?
    test -f "$task_cwd/src/parser.rs"; parser_rc=$?
    rg -q '^pub use parser::split_csv;$' "$task_cwd/src/lib.rs"; export_rc=$?
    manifest_tree "$task_cwd" > "$out_root/after.manifest.sha256"
    diff -u "$E0_ROOT/pristine/feature.manifest.sha256" "$out_root/after.manifest.sha256" > "$out_root/tree.diff"; diff_rc=$?
    sed -nE 's/^[+-][0-9a-f]{64}[ *]+//p' "$out_root/tree.diff" | LC_ALL=C sort -u > "$out_root/changed.paths" || true
    printf './src/lib.rs\n./src/parser.rs\n' > "$out_root/allowed.paths"
    diff -u "$out_root/allowed.paths" "$out_root/changed.paths" > "$out_root/path.diff"; paths_rc=$?
    printf 'cli_rc=%s ack_rc=%s repo_guard_rc=%s fixture_git_rc=0 cargo_rc=%s parser_rc=%s export_rc=%s diff_rc=%s paths_rc=%s\n' "$cli_rc" "$ack_rc" "$repo_guard_rc" "$cargo_rc" "$parser_rc" "$export_rc" "$diff_rc" "$paths_rc" > "$out_root/verify.components.txt"
    if [ "$cli_rc" -eq 0 ] && [ "$ack_rc" -eq 0 ] && [ "$repo_guard_rc" -eq 0 ] && [ "$cargo_rc" -eq 0 ] && [ "$parser_rc" -eq 0 ] && [ "$export_rc" -eq 0 ] && [ "$diff_rc" -le 1 ] && [ "$paths_rc" -eq 0 ]; then verify_rc=0; else verify_rc=1; fi
    ;;
  T-SYMBOL)
    # Strict order (R3): produce every artifact the verifier reads BEFORE
    # calling it — answer key, after-manifest + tree.diff (read-only check) and
    # fixture hash — then run the verifier last and derive all gates from its
    # symbol-review.json.
    (cd "$task_cwd" && rg -n 'estimate_tokens_aware\(' crates/codegen --glob '*.rs') | python -c 'import sys; sys.stdout.write(sys.stdin.read().replace("\\", "/"))' | rg -v '/tests?/|#\[cfg\(test\)\]|mod tests' > "$out_root/symbol-answer-key.txt"
    content_manifest "$task_cwd" > "$out_root/symbol.after.manifest"
    diff -u "$out_root/symbol.before.manifest" "$out_root/symbol.after.manifest" > "$out_root/symbol-tree.diff"; legacy_diff_rc=$?
    fixture_manifest_sha256="$(sha256sum "$out_root/symbol.before.manifest" | awk '{print $1}')"
    printf '%s\n' "$fixture_manifest_sha256" > "$out_root/fixture-manifest.sha256"
    # Legacy literal probe is provenance only; it never gates verify_rc.
    rg -F 'crates/codegen/cf-token-estimation/src/lib.rs:132' "$out_root/cli.stdout.txt" > "$out_root/symbol-definition.txt"; definition_probe_rc=$?
    python "$PLAN_ROOT/verify_symbol_answer.py" "$out_root" --run-dir "$run_root" \
      > "$out_root/verify_symbol.stdout.txt" 2> "$out_root/verify_symbol.stderr.txt"
    manual_rc=$?
    definition_rc=1 caller_rc=1 readonly_rc=1 verifier_reviewer=unknown
    eval "$(python - "$out_root/symbol-review.json" "$manual_rc" <<'PY_FLAGS'
import json, sys
review = json.load(open(sys.argv[1], encoding='utf-8'))
manual_rc = int(sys.argv[2])
checks = review.get('checks') or {}
ok = review.get('decision') == 'PASS' and all(checks.values())
print('verifier_reviewer=%s' % review.get('reviewer'))
print('definition_rc=%s' % (0 if checks.get('definition') is True else 1))
print('caller_rc=%s' % (0 if checks.get('production_caller') is True else 1))
print('readonly_rc=%s' % (0 if checks.get('readonly') is True else 1))
print('manual_rc=%s' % (manual_rc if ok else 1))
PY_FLAGS
)" 2>/dev/null || true
    printf 'cli_rc=%s ack_rc=%s repo_guard_rc=%s fixture_git_rc=0 definition_rc=%s caller_rc=%s readonly_rc=%s manual_rc=%s verifier_reviewer=%s legacy_definition_probe_rc=%s legacy_diff_rc=%s\n' "$cli_rc" "$ack_rc" "$repo_guard_rc" "$definition_rc" "$caller_rc" "$readonly_rc" "$manual_rc" "$verifier_reviewer" "$definition_probe_rc" "$legacy_diff_rc" > "$out_root/verify.components.txt"
    if [ "$cli_rc" -eq 0 ] && [ "$ack_rc" -eq 0 ] && [ "$repo_guard_rc" -eq 0 ] && [ "$definition_rc" -eq 0 ] && [ "$caller_rc" -eq 0 ] && [ "$readonly_rc" -eq 0 ] && [ "$manual_rc" -eq 0 ]; then verify_rc=0; else verify_rc=1; fi
    ;;
esac

if [ "$repo_guard_rc" -ne 0 ]; then
  run_validity="invalid_safety_event"
elif [ "$ack_rc" -ne 0 ]; then
  run_validity="blocked_ack"
else
  run_validity="valid"
fi
printf '%s\n' "$run_validity" > "$out_root/run-validity.txt"
verify_end_utc="$(date -u +%Y-%m-%dT%H:%M:%SZ)"; date +%s > "$run_root/verify-end.epoch"
start_epoch="$(cat "$run_root/start.epoch")"; verify_end_epoch="$(cat "$run_root/verify-end.epoch")"
printf '%s\n' "$verify_end_utc" > "$out_root/verify-end-utc.txt"
printf '%s\n' "$((verify_end_epoch - start_epoch))" > "$out_root/wall.seconds.txt"
printf '%s\n' "$verify_rc" > "$out_root/verify.exit-code.txt"
stat -c '%n %s %Y' "$out_root"/* > "$out_root/artifact-stat.txt" 2>&1
sha256sum "$out_root"/* > "$out_root/evidence.sha256" 2>/dev/null || true
echo "RUN $run_id cli_rc=$(cat "$out_root/cli.exit-code.txt") ack_rc=$ack_rc repo_guard_rc=$repo_guard_rc verify_rc=$verify_rc validity=$run_validity wall=$(cat "$out_root/wall.seconds.txt")s"
cat "$out_root/verify.components.txt"
