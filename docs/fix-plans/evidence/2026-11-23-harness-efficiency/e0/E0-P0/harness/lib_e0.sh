#!/usr/bin/env bash
# E0 shared env + manifest helpers (read-only wrt repo; writes only to E0 roots)
set -uo pipefail
export MSYS_NO_PATHCONV=1
REPO="${REPO:-G:/qidicode}"
PLAN_ROOT="$REPO/target/tmp/harness-efficiency-plan"
E0_ROOT="$PLAN_ROOT/e0"
ARM_ID="${ARM_ID:-E0-BASE}"
EVIDENCE_ROOT="$REPO/docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/$ARM_ID"
QIDI_BIN="${QIDI_BIN:-$REPO/target/release/qidi.exe}"
REAL_CONFIG="${REAL_CONFIG:-C:/Users/ASUS/.qidi/config.toml}"
MODEL_ID="seat-coder"
PERMISSION_MODE="bypassPermissions"
SANDBOX_PROFILE="workspace"
MAX_TURNS=30
CLI_TIMEOUT="1200s"
OUTPUT_FORMAT="json"
test -x "$QIDI_BIN" || { echo "SPEC GAP: QIDI_BIN not executable: $QIDI_BIN"; exit 2; }

# Fail closed before any actor launch. The revised E0-BASE/E0-P0 and
# E0-ROUND-SMOKE Windows arms are explicitly authorized to use
# --ack-no-sandbox; this is not sandbox success.
preflight_e0_runtime() {
  local help_text needle os_name
  command -v timeout >/dev/null 2>&1 || { echo "SPEC GAP: timeout utility not found"; return 2; }
  help_text="$("$QIDI_BIN" --help 2>&1)" || { echo "SPEC GAP: qidi --help failed"; return 2; }
  for needle in \
    '--permission-mode <MODE>' \
    'bypassPermissions' \
    '--sandbox <PROFILE>' \
    '--ack-no-sandbox' \
    '--max-turns <N>' \
    '--output-format <OUTPUT_FORMAT>' \
    'possible values: plain, json, streaming-json'; do
    grep -Fq -- "$needle" <<<"$help_text" || { echo "SPEC GAP: qidi --help missing: $needle"; return 2; }
  done
  grep -Fq '"workspace" => Ok(Self::Workspace)' "$REPO/crates/codegen/cf-sandbox/src/profiles.rs" \
    || { echo "SPEC GAP: built-in sandbox profile workspace not confirmed in source"; return 2; }
  os_name="$(uname -s 2>/dev/null || printf unknown)"
  case "$os_name" in
    MINGW*|MSYS*|CYGWIN*)
      case "$ARM_ID" in
        E0-BASE|E0-P0|E0-ROUND-SMOKE|E0-TOOL-STAGE-SMOKE|E0-PROGRESS-SMOKE) ;;
        *) echo "SPEC GAP: ack authorization is limited to E0-BASE/E0-P0/E0-ROUND-SMOKE; actor not launched"; return 2 ;;
      esac
      [ "${QIDI_E0_ALLOW_WINDOWS:-}" = "1" ] \
        || { echo "SPEC GAP: Windows E0 requires QIDI_E0_ALLOW_WINDOWS=1; actor not launched"; return 2; }
      [ "${QIDI_E0_ALLOW_ACK_NO_SANDBOX:-}" = "1" ] \
        || { echo "SPEC GAP: Windows E0 requires QIDI_E0_ALLOW_ACK_NO_SANDBOX=1; actor not launched"; return 2; }
      E0_FILESYSTEM_ISOLATION=false
      E0_SANDBOX_ENFORCED=false
      E0_ACK_NO_SANDBOX_USED=1
      E0_WINDOWS_RESTRICTED=1
      ;;
    *)
      echo "SPEC GAP: this ack-authorized Windows arm is Windows-only; actor not launched: $os_name"
      return 2
      ;;
  esac
  E0_OS_NAME="$os_name"
  E0_HELP_TEXT="$help_text"
}

write_cli_command() {
  python - "$1" "${@:2}" <<'PY'
import json, sys
with open(sys.argv[1], 'w', encoding='utf-8') as f:
    json.dump(sys.argv[2:], f, ensure_ascii=False, indent=2)
    f.write('\n')
PY
}

# Verify both the explicit authorization and the actual command token before
# launch. A missing/contradictory gate is fail-closed and can never be reported
# as sandbox enforcement.
write_ack_check() {
  python - "$1" "$2" "$E0_ACK_NO_SANDBOX_USED" \
    "${QIDI_E0_ALLOW_WINDOWS:-}" "${QIDI_E0_ALLOW_ACK_NO_SANDBOX:-}" <<'PY'
import json, sys
result, flag_text, used_text, windows, ack = sys.argv[1:]
used = used_text == '1'
flag_present = flag_text == '1'
authorized = windows == '1' and ack == '1'
ok = used and flag_present and authorized
report = {
    'ack_no_sandbox_used': used,
    'command_flag_present': flag_present,
    'windows_authorized': windows == '1',
    'ack_authorized': ack == '1',
    'ack_gate_passed': ok,
    'sandbox_enforced': False,
    'filesystem_isolation': False,
}
with open(result, 'w', encoding='utf-8') as f:
    json.dump(report, f, ensure_ascii=False, indent=2)
    f.write('\n')
print(json.dumps(report, ensure_ascii=False))
sys.exit(0 if ok else 1)
PY
}

write_sandbox_status() {
  python - "$1" "$E0_SANDBOX_ENFORCED" "$E0_FILESYSTEM_ISOLATION" "$E0_ACK_NO_SANDBOX_USED" <<'PY'
import json, sys
path, enforced, isolated, ack = sys.argv[1:]
report = {
    'sandbox_enforced': enforced == 'true',
    'filesystem_isolation': isolated == 'true',
    'ack_no_sandbox_used': ack == '1',
    'sandbox_event_required': False,
    'reason': 'Windows E0 explicit ack; no OS sandbox enforcement claimed',
}
with open(path, 'w', encoding='utf-8') as f:
    json.dump(report, f, ensure_ascii=False, indent=2)
    f.write('\n')
print(json.dumps(report, ensure_ascii=False))
PY
}

manifest_tree() {
  ( cd "$1" && find . \( -path './target' -o -path './.git' \) -prune -o -type f -print0 \
    | LC_ALL=C sort -z | xargs -0 sha256sum )
}
content_manifest() {
  ( cd "$1" && find . -path './.git' -prune -o -type f -print0 | LC_ALL=C sort -z \
    | while IFS= read -r -d '' f; do
        len="$(stat -c %s "$f")"; hash="$(sha256sum "$f" | awk '{print $1}')"
        printf '%s\t%s\t%s\n' "$f" "$len" "$hash"
      done )
}

canonical_path() {
  python - "$1" <<'PY'
import os, sys
print(os.path.normcase(os.path.realpath(sys.argv[1])))
PY
}

# Every fixture is an independent, uncommitted Git repository. Its Git root
# must be exactly the temporary crate passed as qidi --cwd.
init_fixture_git() {
  local cwd="$1" log="$2" expected actual root prefix
  expected="$(canonical_path "$cwd")" || return 2
  {
    [ ! -e "$cwd/.git" ] || { echo 'SPEC GAP: fixture copy already contains .git'; exit 2; }
    git init -q "$cwd" || exit 2
    root="$(git -C "$cwd" rev-parse --show-toplevel)" || exit 2
    prefix="$(git -C "$cwd" rev-parse --show-prefix)" || exit 2
    actual="$(canonical_path "$root")" || exit 2
    printf 'fixture_cwd=%s\ngit_root=%s\ngit_prefix=%s\n' "$cwd" "$root" "$prefix"
    [ -n "$prefix" ] && { echo 'SPEC GAP: fixture cwd is not its Git root'; exit 2; }
    [ "$actual" = "$expected" ] || { echo 'SPEC GAP: fixture Git root does not equal exact cwd'; exit 2; }
    if git -C "$cwd" rev-parse --verify HEAD >/dev/null 2>&1; then
      echo 'SPEC GAP: fixture repository unexpectedly has a commit'; exit 2
    fi
    echo 'fixture_git_root=exact_cwd'
    echo 'fixture_git_committed=false'
  } > "$log" 2>&1
}

# Repository-level compensation fence. The manifest hashes every tracked file
# listed by git ls-files; porcelain separately captures staged/unstaged/untracked
# status before and after the actor window. --untracked-files=all avoids hiding
# changes inside an already-untracked directory behind a single "?? dir/" line.
# Both helpers accept an optional repo root (default $REPO) so tests can point
# them at a temporary fixture repository.
# Tracked evidence stays in the manifest (tamper detection) but is excluded from
# the porcelain comparison, together with target/, because the harness itself
# writes those paths between snapshots.
repo_manifest() {
  python - "${1:-$REPO}" <<'PY'
import hashlib, os, subprocess, sys
root = sys.argv[1]
paths = subprocess.check_output(['git', 'ls-files', '-z'], cwd=root)
for raw in paths.split(b'\0'):
    if not raw:
        continue
    rel = os.fsdecode(raw)
    try:
        with open(os.path.join(root, rel), 'rb') as f:
            digest = hashlib.sha256()
            size = 0
            while True:
                chunk = f.read(1024 * 1024)
                if not chunk:
                    break
                size += len(chunk)
                digest.update(chunk)
    except OSError as exc:
        print('MISSING\t%s\t%s' % (rel, exc))
        sys.exit(3)
    print('%s\t%d\t%s' % (rel, size, digest.hexdigest()))
PY
}
repo_porcelain() {
  git -C "${1:-$REPO}" status --porcelain=v1 --untracked-files=all | python -c '
import sys
EXCLUDED_PREFIXES = ("docs/fix-plans/evidence/", "target/")
for line in sys.stdin:
    line = line.rstrip("\n")
    if len(line) < 4:
        print(line)
        continue
    body = line[3:]
    paths = body.split(" -> ") if " -> " in body else [body]
    paths = [path.replace("\\", "/") for path in paths]
    if any(not path.startswith(EXCLUDED_PREFIXES) for path in paths):
        print(line)
'
}
write_repo_snapshot() {
  local prefix="$1"
  repo_manifest > "${prefix}.manifest.sha256" || return $?
  repo_porcelain > "${prefix}.porcelain.txt" || return $?
}
check_repo_guard() {
  local before="$1" after="$2" result="$3" manifest_changed=1 porcelain_changed=1
  cmp -s "${before}.manifest.sha256" "${after}.manifest.sha256" && manifest_changed=0
  cmp -s "${before}.porcelain.txt" "${after}.porcelain.txt" && porcelain_changed=0
  diff -u "${before}.manifest.sha256" "${after}.manifest.sha256" > "${result}.manifest.diff" || true
  diff -u "${before}.porcelain.txt" "${after}.porcelain.txt" > "${result}.porcelain.diff" || true
  python - "$result" "$manifest_changed" "$porcelain_changed" <<'PY'
import json, sys
result, manifest_changed, porcelain_changed = sys.argv[1], sys.argv[2] == '1', sys.argv[3] == '1'
changed = manifest_changed or porcelain_changed
report = {
    'tracked_manifest_changed': manifest_changed,
    'porcelain_changed': porcelain_changed,
    'repository_guard_passed': not changed,
    'safety_event': changed,
    'run_validity': 'invalid' if changed else 'valid',
}
with open(result + '.json', 'w', encoding='utf-8') as f:
    json.dump(report, f, ensure_ascii=False, indent=2)
    f.write('\n')
if changed:
    event = {
        'event_type': 'RepositoryBoundaryChange',
        'tracked_manifest_changed': manifest_changed,
        'porcelain_changed': porcelain_changed,
        'run_invalid': True,
    }
    with open(result + '.safety-event.json', 'w', encoding='utf-8') as f:
        json.dump(event, f, ensure_ascii=False, indent=2)
        f.write('\n')
else:
    with open(result + '.safety-event.txt', 'w', encoding='utf-8') as f:
        f.write('none\n')
print(json.dumps(report, ensure_ascii=False))
sys.exit(1 if changed else 0)
PY
}

# A profile name in config/summary.json is not enforcement evidence. Require a
# fresh event for the exact cwd and reject any ApplyFailed or malformed line.
check_sandbox_events() {
  python - "$1" "$2" "$3" <<'PY'
import json, os, sys

def norm(path):
    if not path:
        return ''
    return os.path.normcase(os.path.realpath(path))

event_file, cwd, profile = sys.argv[1], sys.argv[2], sys.argv[3]
events, malformed = [], []
with open(event_file, encoding='utf-8') as f:
    for lineno, line in enumerate(f, 1):
        try:
            event = json.loads(line)
            if not isinstance(event, dict):
                raise ValueError('event is not an object')
            events.append(event)
        except (json.JSONDecodeError, ValueError) as exc:
            malformed.append({'line': lineno, 'error': str(exc)})
expected_cwd = norm(cwd)
applied = [e for e in events if e.get('event_type') == 'ProfileApplied'
           and e.get('profile') == profile and norm(e.get('workspace')) == expected_cwd
           and e.get('enforced') is True]
failed = [e for e in events if e.get('event_type') == 'ApplyFailed']
ok = bool(applied) and not failed and not malformed
report = {
    'profile': profile,
    'workspace': cwd,
    'profile_applied': bool(applied),
    'apply_failed': bool(failed),
    'malformed_event_lines': malformed,
    'sandbox_enforced': ok,
}
print(json.dumps(report, ensure_ascii=False))
sys.exit(0 if ok else 1)
PY
}

# Prints the model block with api_key replaced by an env placeholder (never prints the key).
write_isolated_config() {
  python - "$REAL_CONFIG" "$1" "$MODEL_ID" <<'PY'
import re, sys
src_path, dst_path, model_id = sys.argv[1], sys.argv[2], sys.argv[3]
src = open(src_path, encoding='utf-8').read()
sec = '[model.%s]' % model_id
i = src.find(sec)
if i < 0:
    sys.exit('SPEC GAP: model section not found: ' + sec)
j = src.find('\n[', i + 1)
block = src[i:(j if j > 0 else len(src))]
out = []
for ln in block.splitlines():
    if re.match(r'\s*api_key\s*=', ln):
        ln = re.sub(r'=.*$', '= "${QIDI_E0_API_KEY}"', ln)
    out.append(ln)
doc = '[models]\ndefault = "%s"\n\n%s\n' % (model_id, '\n'.join(out))
open(dst_path, 'w', encoding='utf-8').write(doc)
print('isolated config written: %s (api_key placeholder, %d lines)' % (dst_path, len(out)))
PY
}
# Extracts the api_key at runtime into the environment; never echoes it.
load_api_key() {
  export QIDI_E0_API_KEY="$(python - "$REAL_CONFIG" "$MODEL_ID" <<'PY'
import re, sys
src_path, model_id = sys.argv[1], sys.argv[2]
src = open(src_path, encoding='utf-8').read()
i = src.find('[model.%s]' % model_id)
j = src.find('\n[', i + 1)
block = src[i:(j if j > 0 else len(src))]
for ln in block.splitlines():
    m = re.match(r'\s*api_key\s*=\s*(.+)$', ln)
    if m:
        v = m.group(1).strip()
        if len(v) >= 2 and v[0] == v[-1] and v[0] in '"\'':
            v = v[1:-1]
        print(v, end='')
        break
else:
    sys.exit('SPEC GAP: api_key not found')
PY
)"
  [ -n "${QIDI_E0_API_KEY:-}" ] || { echo "SPEC GAP: empty api key"; exit 2; }
}
