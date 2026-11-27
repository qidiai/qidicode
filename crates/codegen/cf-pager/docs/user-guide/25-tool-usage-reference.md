# Tool Usage Reference

Long-form usage notes for individual tools. Each tool's schema keeps the
binding constraints and points here with a `Details:` line naming the section
below; read the section named in that pointer with `read_file` when you need the
full behaviour instead of the one-line summary.

Sections are named after the projected tool name.

## spawn_subagent

Launches a subagent that works on the task independently and reports back. The
subagent runs with its own context; the parent gets a single final message plus
an agent ID that can be reused to resume it.

### Background behaviour

`background: true` (the default) returns a `subagent_id` immediately and the
child keeps running in the parent session's background task list. Retrieve its
output and status with `get_command_or_subagent_output`. Use a foreground
subagent only when the parent must block until the child finishes; the tool
still returns a single result message either way.

### Resuming a previous agent (`resume_from`)

`resume_from` continues a previously completed subagent instead of starting a
fresh one.

- Pass the `subagent_id` returned by an earlier `spawn_subagent` call.
- The resumed agent keeps its full transcript and tool state, so describe only
  what changed since the last run — do not re-explain the original task.
- The source must be a completed subagent (not running, not unknown) in the same
  parent session.
- The resumed agent must use the same `subagent_type` as the source.
- The system prompt and tool configuration are re-rendered from the current
  agent definition; the new task prompt is appended as the next user message.
- `cwd` and `model` are ignored on resume: the resumed child inherits the
  source's working directory, worktree and model.

### Isolation mode (`isolation`)

`isolation` controls the child's execution environment.

- `none` (default): the child shares the parent workspace; its edits are
  visible immediately.
- `worktree`: the child runs in an isolated git worktree, so its edits do not
  affect the parent workspace until they are merged explicitly. The worktree is
  preserved after completion and its path is returned in the output, so a later
  merge or a resumed run can reuse it.

`isolation: "worktree"` and an explicit `cwd` both set the child's effective
working directory and are therefore mutually exclusive.

### Capability and model

- `capability_mode` limits which tool classes the child may use:
  `read-only`, `read-write` (file edits, no shell), `execute`, or `all`. The
  default depends on the role, so state it explicitly whenever the task needs
  shell commands.
- `model` picks the child's model slug. Pass it only when the user explicitly
  asks for a particular model; otherwise omit it and the child inherits the
  parent model. Slugs must come from the list advertised in the tool
  description. Do not pass `model` together with `resume_from`.

### Task prompt hygiene

Subagents receive a compacted version of the project instructions (AGENTS.md).
If the task depends on conventions that compaction can drop — build commands,
test invocations, review rules, naming — restate them directly in the prompt.

## run_terminal_command

Runs a shell command in the session workspace and returns its output.

### Timeout and kill semantics

- `timeout` is in milliseconds, bounded by the configured maximum (default
  300000).
- Foreground: when the timeout fires, the wrapper kills the child.
  - Windows: the child's Job Object is terminated, which kills every descendant
    process immediately (no graceful-termination grace period).
  - Unix: the child process group receives `SIGTERM`, escalated to `SIGKILL`
    after a ~1s grace period. Descendants that did not detach via `setsid` /
    `nohup` are killed too.
- `timeout: 0` in background mode disables the wrapper timeout entirely; the
  task then runs until it exits or is cancelled with `kill_command_or_subagent`.
- Background tasks also have a maximum runtime; when it is exceeded the task is
  terminated and its final status reports the reason.

### Background execution

Set `background: true` for long-running commands (dev servers, long builds). It
returns a `task_id` immediately while the command keeps running; collect output
with `get_command_or_subagent_output` and cancel with `kill_command_or_subagent`.
Completion notifications arrive without polling, so do not sleep-wait on a
background task.

On shells with a real `&` operator, do not append `&` when using
`background: true`: the tool already detaches the process, and a trailing `&`
creates a shell background job that the wrapper cannot track (it is rejected).

### `deny_patterns` threat model

`deny_patterns` is an opt-in deny-list of regex patterns matched against
`command` before execution.

- `None` (the default) disables deny-list checking entirely — legacy behaviour,
  no false positives.
- `Some(patterns)` checks the command against the union of the operator-provided
  patterns and a small built-in set of destructive shell one-liners
  (pipe-to-shell download-exec, raw block-device writes, `mkfs`, fork bombs);
  any match rejects the call with an error before it reaches the shell.
- `Some([])` enables checking with only the built-in patterns.

The deny-list is a guardrail against catastrophic one-liners, not a sandbox:
use the sandbox and permission layers for real isolation.

### Shell constraints

The command runs in the session's configured shell, so shell syntax is not
portable:

- When the shell uses `;` as its separator (PowerShell, cmd.exe), `&&` is not
  supported — chain sequential commands with `;`.
- When the shell lacks the Unix utilities, `grep`, `head`, `tail`, `sed`, `awk`
  and `find` fail with `'<name>' is not recognized`. Use the dedicated `grep`,
  `read_file`, `list_dir` tools instead of invoking them.
- Output above the configured byte limit is truncated before it is returned;
  stream large outputs to a file and read it in windows instead.

## deploy_skill

Installs a staged skill into `<grok_home>/skills/user-<name>/`. It is the
sanctioned channel for installing a user skill: direct `Edit`-class writes into
the skills tree are separately gated to `Ask`, so this tool is the only
supported path and the only one that emits a structured deployment audit event.

`staging_dir` must be a directory containing a `SKILL.md` (optionally with
`scripts/`, tests, and other files). The name (`name`) must match
`^[a-z0-9][a-z0-9-]{0,63}$`.

### Bounds

At most 200 files, each at most 1 MiB, with a total of at most 10 MiB. Exceeding
any bound rejects the call before anything is written.

### Staging validation

Every staged member is validated so none escapes the staging root: a member with
`..`, an absolute/drive path, or a symlink is rejected. A staging directory
without `SKILL.md` is rejected.

### Existing skill / `force`

If a skill with the same name already exists:

- An identical `SKILL.md` (same SHA-256) makes the call a no-op — no writes.
- Different content is an error unless `force: true`, in which case the existing
  directory is first moved to `<grok_home>/evolution/backups/<ts>-<name>/` and
  then vetted content is installed. The publish step is all-or-nothing, so a
  half-written tree is never observed by a later redeploy.

### Approval model (`approval_note`)

`approval_note` is required and must be non-empty. It is a *declarative* record
written into the session event log; it is **not** a cryptographic token. The
actual approval gate is the path-level `Ask` permission rule, which forces a
user prompt before the tool ever runs.

## monitor

Starts a background monitor that streams events from a long-running script. Each
stdout line becomes an event, so you can keep working while notifications arrive
in the chat; the process exiting ends the watch.

### Output volume

Every stdout line becomes a message in the conversation, so write selective
filters. In pipes use `grep --line-buffered` — plain `grep` buffers its output
and delays events by minutes.

### Lifecycle

- `persistent: true` runs for the lifetime of the session (no timeout); stop it
  with `kill_command_or_subagent`. Use it for session-length watches such as PR
  monitoring or log tails.
- Otherwise the monitor stops at `timeout_ms` (default 10h / 36000000 ms). A
  `timeout_ms` above the maximum is rejected unless `persistent` is set.

Stdout lines stream as events while the process is alive; completion wakes you
via the task-completed notification, so do not poll or sleep-wait on a monitor.