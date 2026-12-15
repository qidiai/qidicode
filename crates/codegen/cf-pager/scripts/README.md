# Installer scripts

## Public installation (GitHub Releases)

Public releases are published on GitHub Releases:
<https://github.com/qidiai/qidicode/releases>

Release assets are named `qidi-<version>-<platform>` (`qidi-<version>-linux-x86_64`,
`qidi-<version>-windows-x86_64.exe`, `qidi-<version>-macos-aarch64`), each with a raw
64-byte Ed25519 detached signature asset `<asset>.sig`, plus a release `SHA256SUMS`
covering all `qidi-*` binaries.

Run the installer from this directory (it resolves the release and downloads assets
from GitHub Releases):

- Linux / macOS / Git Bash:
  `curl -fsSL https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.sh | bash`
- Windows PowerShell:
  `irm https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.ps1 | iex`

An explicit version can be passed (`bash install.sh 0.2.0`, `.\install.ps1 -Version 0.2.0`).
The installer places the binary in `~/.qidi/bin` (Windows: `%USERPROFILE%\.qidi\bin`)
and installs the `qidi` command only. `QIDI_BIN_DIR` overrides the binary directory.

Integrity: when the release publishes `SHA256SUMS`, the installer verifies the
downloaded asset against it before promoting the binary. Ed25519 signatures
(`<asset>.sig`) are verified by `qidi update` using the trusted public key compiled
into the CLI; a missing or invalid signature makes `qidi update` refuse the replacement.

## Installer scripts

| Script | Channel | Platforms |
|---|---|---|
| `install.sh` | stable / alpha | POSIX bash; Git for Windows / MSYS2 bash |
| `install-enterprise.sh` | enterprise (standalone copy) | POSIX bash; Git for Windows / MSYS2 bash |
| `install.ps1` | stable / alpha | Windows PowerShell |
| `install-enterprise.ps1` | enterprise (standalone copy) | Windows PowerShell |

The two enterprise scripts are intentionally full copies (not
wrappers) so changes to the stable installer cannot break
enterprise deployments. Keep the four scripts in sync when
touching shared logic (version gate, download/promote, config
persistence).

## Environment variable naming domains

> **Migration status (enterprise):** the legacy `GROK_*` / `~/.grok`
> environment and runtime-home entries below are retained for the
> enterprise scripts and are still pending migration to the public
> `QIDI_*` / `~/.qidi` contract. They are not part of the public
> installation flow above.

The installer scripts and the installed CLI speak two disjoint
environment-variable domains. **Do not mix them**: an installer
ignores runtime variables and the CLI ignores installer
variables. The few crossings listed below are deliberate,
retained contract points.

| Domain | Prefix | Read by | Variables |
|---|---|---|---|
| Installer | `QIDI_*` | install scripts only | `QIDI_BIN_DIR` (install-location override), `QIDI_CHANNEL` (stable\|alpha, install.sh/install.ps1 only), `QIDI_PROXY_URL` (deployment-config proxy override) |
| Runtime | `GROK_*` | the installed CLI | `GROK_DEPLOYMENT_KEY` (enterprise auth), `GROK_VERSION` (ps1 `-Version` alternative), plus the CLI's own runtime env |

### Retained contract points (crossings)

- **`GROK_DEPLOYMENT_KEY`** — consumed by the *enterprise
  installers* for deployment-key auth. The runtime contract name
  is kept so existing deployment scripts keep working.
- **`GROK_VERSION`** — consumed by `install.ps1` /
  `install-enterprise.ps1` as an alternative to the `-Version`
  parameter. The runtime contract name is kept.
- **`~/.grok`** — the runtime home directory (`auth.json`,
  `config.toml`, `downloads/`, `completions/`). `QIDI_BIN_DIR`
  overrides only the *binary* location; the runtime home stays
  `~/.grok`.

Old installer-side names (`GROK_BIN_DIR` and friends) are **not**
read by any installer — setting them has no effect.

## Version gate and atomic promote

All four installers:

1. validate an explicit version argument against
   `^[0-9]+\.[0-9]+\.[0-9]+(-suffix)?$` and re-validate the
   resolved (channel-probed) version before downloading;
2. download into a sibling `.tmp` file and promote atomically
   (`mv` / `Move-Item`) — a failed fetch never destroys the
   previous install;
3. on POSIX, execute the downloaded binary once (`--version`)
   before promotion, so a corrupt or truncated artifact is
   rejected while the existing install stays active.

## Tests

`cf-update/tests/test_install_sh.rs` runs the real scripts under
WSL/CI with a fake `curl`: the version-format gate, the
corruption blitz (full/truncate/garbage download matrix) for
both channels, and the shell-rc rewrite matrix (stow
absolute/relative/`..`, plain, first-create, enterprise).
