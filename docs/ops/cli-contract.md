# QIDI Code CLI Contract

Status: P0 CLI contract

Audit baseline: QIDI Code full-test audit, 2026-11-29

Companion contracts: [Release contract](release-contract.md), [PWA offline contract](../mobile/pwa-offline.md)

This contract defines the CLI behavior that release gate G4 must verify. It does not assert that the current binary already implements every requirement.

## Decisions frozen by user approval on 2026-11-29

- `--version`, `-v`, `-V`, `version`, and `v` are equivalent version actions.
- `--version --json` uses exactly the same JSON schema as `version --json`; unknown trailing options are usage errors.
- Version and channel come from the same compiled release source.
- Reasoning effort accepts canonical IDs, built-in aliases, and model-catalog remapped IDs; headless validation occurs after catalog resolution.
- `mcp status` is a read-only configured inventory and never starts or contacts an MCP server.
- Completions register `qidi` by default and retain `grok` compatibility registration for one cycle.

## 1. Common CLI rules

- The product name in help and diagnostics is **QIDI Code**.
- Exit code `0` means success.
- Exit code `2` means invalid command-line usage, including unknown options, missing values, unexpected positional arguments, and invalid option values.
- Exit code `1` means a valid command could not complete because of an operational or configuration failure.
- Machine-readable output is written to stdout as a single JSON value. Diagnostics and deprecation warnings go to stderr.
- Usage errors produce no partial stdout payload.

## 2. Version actions

### 2.1 Accepted forms

| Form | Behavior |
|---|---|
| `qidi --version` | Human-readable version |
| `qidi -v` | Same as `--version` |
| `qidi -V` | Same as `--version` |
| `qidi version` | Same as `--version` |
| `qidi v` | Same as `--version` |
| `qidi --version --json` | Same JSON as `version --json` |
| `qidi -v --json` | Same JSON as `version --json` |
| `qidi -V --json` | Same JSON as `version --json` |
| `qidi version --json` | Canonical JSON version output |
| `qidi v --json` | Same JSON as `version --json` |

All forms for a given build must be byte-for-byte identical for the same output mode.

### 2.2 JSON schema

The JSON form is a single object with exactly these fields:

```json
{
  "currentVersion": "0.1.220-alpha.4 (9bb9b6d)",
  "channel": "alpha"
}
```

| Field | Type | Meaning |
|---|---|---|
| `currentVersion` | string | Compiled `cf-version` display version, including the compiled commit suffix when present |
| `channel` | string | Compiled release channel; `unknown` is permitted only for non-release development builds |

No additional keys are part of this P0 schema. Provenance fields such as full SHA, target, features, and toolchain belong in the release provenance manifest, not in `version --json`.

### 2.3 Trailing-argument validation

The parser must validate the complete argument list before executing a version action.

- Unknown options after any version form exit `2`.
- Unexpected positional arguments after any version form exit `2`.
- Missing or invalid values exit `2`.
- A version action must not short-circuit parsing and silently ignore trailing input.

Examples:

```text
qidi --version --definitely-invalid   -> exit 2, no stdout
qidi version --json extra             -> exit 2, no stdout
qidi -V --json                        -> exit 0, canonical JSON
```

## 3. Compiled version and channel identity

- `cf-version` is the single compiled source for version identity.
- The channel is compiled from the same release metadata as the version. It is not read from `~/.qidi/version.json`, a network pointer, the current directory, or a runtime environment override.
- `qidi --version`, `qidi version --json`, and `qidi inspect --json` must agree on the running binary's version. In particular, `inspect.qidiVersion` must not retain an independent stale constant.
- npm and release-crate Cargo package versions are release-packaging concerns and must match the same `cf-version` value as required by the release contract.

## 4. Reasoning effort

### 4.1 Accepted identifiers

Canonical IDs are:

```text
none, minimal, low, medium, high, xhigh
```

Built-in CLI/UX aliases are remapped before use:

| Alias | Canonical value |
|---|---|
| `max` | `xhigh` |

Canonical IDs and built-in aliases are case-insensitive. A model catalog may publish additional remapped IDs; those IDs are matched exactly as published and mapped to their canonical `value`. For example, a catalog entry with `id = "deep"` and `value = "xhigh"` makes `deep` valid for that model and sends `xhigh` on the wire.

### 4.2 Resolution order

Reasoning-effort resolution follows this order:

1. Parse the command line far enough to detect a missing value.
2. Resolve the selected model and its effective catalog entry, including configured and remotely supplied `reasoning_efforts` metadata.
3. Match the supplied token against canonical IDs, built-in aliases, and that model's remapped IDs.
4. Validate that the resolved model supports the requested effort.
5. Pass only the canonical value to the agent/sampling layer.

Catalog-specific IDs must not be rejected before the catalog is available. Conversely, an unknown token must not be deferred into TUI startup.

### 4.3 Headless and non-TTY behavior

- Headless commands validate reasoning effort after catalog resolution and before starting an agent turn or model request.
- An invalid or unsupported effort exits `2` with an `invalid value` diagnostic that names the token, the resolved model, and the accepted IDs.
- Argument and catalog validation occurs before any attempt to acquire a terminal.
- Therefore a bare non-TTY invocation with an invalid effort reports the real effort error, not `No such device or address` or another TTY initialization error.
- If all arguments are valid but an interactive UI is impossible because no TTY exists, the CLI reports that separate requirement explicitly.

## 5. `mcp status`

### 5.1 Purpose and side effects

```text
qidi mcp status [--json]
```

`mcp status` reports the effective configured MCP inventory for the current directory. It is configuration inspection, not health checking.

The command must:

- load the same user/project configuration layers and precedence used by `mcp list`;
- include disabled entries;
- report the effective winning definition for each server name;
- produce deterministic output sorted by server name;
- avoid printing environment values, header values, tokens, passwords, or secret-bearing URL components.

The command must never:

- spawn a stdio server;
- perform an MCP initialize handshake;
- make an HTTP, SSE, or other network request;
- invoke `mcp doctor` behavior;
- create, update, or delete configuration, cache, lock, or log files.

### 5.2 JSON schema

`qidi mcp status --json` emits one object with exactly one top-level field, `servers`:

```json
{
  "servers": [
    {
      "name": "chrome-devtools",
      "scope": "user",
      "source": "/home/user/.qidi/config.toml",
      "enabled": true,
      "transport": "stdio",
      "target": "npx"
    },
    {
      "name": "remote-docs",
      "scope": "project",
      "source": "/work/project/.qidi/config.toml",
      "enabled": false,
      "transport": "http",
      "target": "https://mcp.example.test/mcp"
    }
  ]
}
```

| Field | Type | Meaning |
|---|---|---|
| `servers` | array | Effective configured servers; empty array when none are configured |
| `servers[].name` | string | Configured server name |
| `servers[].scope` | `"user"` \| `"project"` | Winning configuration layer |
| `servers[].source` | string | Absolute path to the winning configuration file |
| `servers[].enabled` | boolean | Whether the configured entry is enabled |
| `servers[].transport` | `"stdio"` \| `"http"` \| `"sse"` | Configured transport |
| `servers[].target` | string \| `null` | Sanitized display target; see below |

`target` is the executable name/path for stdio without arguments or environment, or the remote URL with userinfo, query, and fragment removed. It is `null` when no safe display target exists. It is never a command line containing arguments.

The schema intentionally has no `running`, `healthy`, `latency`, or `lastError` fields because `mcp status` does not probe servers.

### 5.3 Exit codes

| Exit | Meaning |
|---|---|
| `0` | Inventory loaded successfully, including zero servers or disabled servers |
| `1` | Configuration could not be read or parsed; no partial inventory is reported as success |
| `2` | Invalid `mcp status` command-line usage |

An unavailable or disabled server is not an error for this command. Operational probing remains the responsibility of `mcp doctor`.

## 6. Shell completions

Generated completions must register `qidi` as the primary command for every supported shell: bash, zsh, fish, PowerShell, and Elvish.

For one compatibility cycle, the same generated script must also retain a `grok` registration so existing shell setups continue to work. Requirements:

- `qidi` registration is always present and is the documented default.
- `grok` is compatibility-only and does not appear in product prose as the product name.
- Both registrations complete the same canonical command tree.
- Installation instructions source or install the `qidi` registration by default.
- The release that removes `grok` registration must be announced; removal cannot be silent.

## 7. Compatibility and branding references

The one-cycle rules for `agent`/`grok` executable aliases, `GROK_*` variables, legacy home fallback, and the branding allowlist are defined in the [release contract](release-contract.md#6-command-and-environment-compatibility). The CLI must follow those rules without creating a second version or configuration source.

## 8. Minimum acceptance checks

Release gate G4 must include automated coverage for:

- all five version action forms in human and JSON modes;
- `--version --json` equality with `version --json`;
- unknown trailing options and positional arguments exiting `2` with empty stdout;
- version/channel consistency across version output and `inspect --json`;
- canonical, `max`, catalog-remapped, unknown, and unsupported reasoning-effort values;
- invalid reasoning effort in headless and bare non-TTY invocations;
- `mcp status --json` schema, ordering, redaction, disabled entries, and empty inventory;
- proof that `mcp status` does not spawn a sentinel server or perform network I/O;
- completion registration for both `qidi` and compatibility `grok` in all five shells;
- QIDI Code branding outside the explicit compatibility allowlist.

## Non-goals

- This contract does not change model IDs, provider names, wire protocols, auth scopes, headers, or telemetry event names.
- It does not add fields to the existing version JSON schema.
- It does not turn `mcp status` into a health check or replace `mcp doctor`.
- It does not remove compatibility aliases before the approved cycle ends.
- It does not implement TUI features or change prompt/agent execution semantics.
