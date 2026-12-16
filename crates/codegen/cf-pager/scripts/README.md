# Installer scripts

## Public installation (GitHub Releases)

Public releases are published on GitHub Releases:
<https://github.com/qidiai/qidicode/releases>

Release assets are named `qidi-<version>-<platform>` (`qidi-<version>-linux-x86_64`,
`qidi-<version>-linux-aarch64`, `qidi-<version>-windows-x86_64.exe`,
`qidi-<version>-macos-aarch64`), each with a raw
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

> **Migration status (enterprise):** complete. Both enterprise
> scripts now install `qidi` from GitHub Releases into `~/.qidi/bin`
> and speak the same `QIDI_*` / `~/.qidi` contract as the public
> installers. Enterprise deployment config uses
> `QIDI_DEPLOYMENT_KEY` (optional; when unset the binary installs but
> managed config is not applied).

The installer scripts speak the `QIDI_*` environment-variable
domain. **Do not mix installer and runtime variables.**

| Domain | Prefix | Read by | Variables |
|---|---|---|---|
| Installer | `QIDI_*` | install scripts only | `QIDI_BIN_DIR` (install-location override), `QIDI_CHANNEL` (stable\|alpha), `QIDI_PROXY_URL` (deployment-config proxy override), `QIDI_DEPLOYMENT_KEY` (enterprise deployment-key auth) |
| Runtime | `QIDI_*` | the installed CLI | `QIDI_DEPLOYMENT_KEY` (enterprise auth), plus the CLI's own runtime env |

### Enterprise deployment config

When `QIDI_DEPLOYMENT_KEY` is set, `install-enterprise.sh` /
`install-enterprise.ps1` request
`${QIDI_PROXY_URL:-https://api.qidiai.ltd/v1}/deployment/config`
with Bearer auth and write the returned `managed_config` /
`requirements` to `~/.qidi/managed_config.toml` and
`~/.qidi/requirements.toml`. The key is never printed; the Unix
installer passes it via a mode-600 temp header file that is
cleared and removed after the request. Without a key the install
still completes from GitHub Releases, with an explicit note that
enterprise configuration was not applied.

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
