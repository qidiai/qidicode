# QIDI Code Release Contract

Status: P0 release contract

Audit baseline: QIDI Code full-test audit, 2026-11-29

Companion contracts: [CLI contract](cli-contract.md), [PWA offline contract](../mobile/pwa-offline.md)

This document defines the release boundary that must be satisfied before a QIDI Code build is published. It is a contract, not a claim that the current tree already satisfies every gate.

## Decisions frozen by user approval on 2026-11-29

- The product is **QIDI Code** and the canonical command is `qidi`.
- Release repositories, hosting, update pointers, and npm packages are QIDI-owned; upstream distribution hosts are not part of QIDI Code release artifacts.
- `cf-version` is the single version source. Release builds require `QIDI_VERSION` from the release tag.
- Release artifacts use the canonical `qidi-<version>-<os>-<arch>` naming scheme and are protected by SHA-256 and Ed25519 signatures.
- `~/.qidi` is canonical. Read-only `~/.grok` fallback, `agent`/`grok` command aliases, and `GROK_*` environment variables remain for one compatibility cycle with deprecation mapping.
- Release gates G0–G5 are blocking.

## 1. Product and distribution boundary

QIDI Code is distributed only through QIDI-owned accounts and namespaces:

- source repositories: `github.com/qidiai/qidicode` and the QIDI-controlled Gitee mirror;
- release hosting: QIDI-controlled release endpoints and mirrors, including QIDI-owned GitHub/Gitee releases when configured;
- npm: a QIDI-owned scope and packages;
- update metadata: QIDI-controlled pointers that resolve only to the canonical assets in this contract.

Release artifacts, installers, updater defaults, npm metadata, provenance, and release documentation must not direct users to an upstream project's repository, release host, bucket, package scope, or update endpoint. Provider and model service endpoints used at runtime are not distribution hosts and are outside this restriction.

The exact production hostnames and npm scope are deployment-owned values. They must be confirmed as QIDI-owned before G3 can pass; until then, release publication is blocked.

## 2. Version source and build provenance

### 2.1 Single version source

`cf-version` is the only authoritative compiled version source.

- A release tag has the form `v<semver>`.
- The release job sets `QIDI_VERSION` to `<semver>` from that tag.
- A release build fails if `QIDI_VERSION` is absent, empty, not valid semver, or inconsistent with the tag.
- Release-crate Cargo metadata, npm manifests, lockfiles, installers, updater metadata, and generated documentation must be generated from or checked against that same resolved version. A second hand-maintained release version is forbidden.
- Development builds may use the existing local fallback, but they must not be published as release artifacts.

Version and channel are compiled together from the same release metadata. A release artifact must not derive its channel from a user's cache, current working directory, environment override, or network response. Development-only builds may report `unknown` when no release channel was compiled.

### 2.2 Required provenance

Every release has a `provenance.json` manifest. Build-level fields are:

| Field | Requirement |
|---|---|
| `product` | `QIDI Code` |
| `version` | Resolved `cf-version` semver |
| `channel` | Compiled release channel |
| `gitCommit` | Full Git commit SHA, not an abbreviated SHA |
| `dirty` | Boolean; release artifacts require `false` |
| `toolchain` | Rust compiler, Cargo, and linker versions |

The manifest also contains an `artifacts` array with one entry per payload:

| Field | Requirement |
|---|---|
| `artifact` | Canonical artifact filename |
| `target` | Rust target triple |
| `features` | Sorted, explicit Cargo feature list |
| `sha256` | SHA-256 of the exact artifact bytes |
| `signingKeyId` | Stable identifier of the Ed25519 signing key |

The manifest must describe the bytes that were actually built and published. Rebuilding after provenance generation invalidates the manifest and requires regeneration.

`provenance.json` is integrity-critical and is not trusted on its own. Its exact bytes must be covered by the signed `release-manifest.json` described in §3, and that signature must verify before any provenance field or artifact checksum is trusted.

## 3. Canonical assets

Let:

```text
<base> = qidi-<version>-<os>-<arch>
```

`<version>` is the semver from `cf-version`. `<os>` is one of `linux`, `macos`, or `windows`; `<arch>` is one of `x86_64` or `aarch64`. The release matrix declares which combinations are shipped.

| Asset | Contract |
|---|---|
| `<base>` | Canonical executable payload for one target |
| `<base>.sha256` | SHA-256 sidecar for exactly `<base>` |
| `<base>.sig` | Detached Ed25519 signature over exactly the `<base>` bytes |
| `SHA256SUMS` | SHA-256 entries for every payload artifact in the release |
| `provenance.json` | Build provenance described in §2.2 |
| `release-manifest.json` | Signed release manifest covering payloads, checksums, signatures, `SHA256SUMS`, and `provenance.json` |
| `release-manifest.json.sig` | Detached Ed25519 signature over exactly the `release-manifest.json` bytes |

A `.sha256` line uses the form `<64 lowercase hex characters>  <filename>`. `SHA256SUMS` uses the same format and is sorted by filename. Sidecars must not checksum themselves.

`SHA256SUMS` is not self-authenticating and does not cover `provenance.json`. The release therefore includes `release-manifest.json` with `product`, `version`, `signingKeyId`, and an `artifacts` array sorted by filename. Each array entry contains `artifact` and `sha256`. The array must include every published payload, every `.sha256` and `.sig` sidecar, `SHA256SUMS`, and `provenance.json`; it excludes only `release-manifest.json` and `release-manifest.json.sig`. The manifest signature covers the exact downloaded bytes: verification must not parse, reserialize, normalize whitespace, or change line endings before checking the signature.

Unversioned names such as `qidi-aarch64`, platform aliases such as `qidi-macos-arm64` in place of the canonical target tokens, and legacy `grok-*` release names are not canonical release assets. Container or installer wrappers may add format-specific extensions, but they must retain the canonical base identity and bind their contained payload to the same checksum, signature, and provenance.

## 4. Signing and verification

### 4.1 Signing policy

- Release signatures use Ed25519. Every `.sig` file, including `release-manifest.json.sig`, is exactly 64 raw bytes containing the detached Ed25519 signature. Base64, hexadecimal, PEM/armor, textual wrappers, and extra bytes such as an appended newline are forbidden; any other length is malformed. A signature covers the exact bytes of the file whose name has the `.sig` suffix removed.
- The signing job runs in a protected GitHub Environment and reads the private key from the Environment secret `QIDI_RELEASE_SIGNING_KEY`. The key must not be a repository-wide secret, a checked-in file, or a CI log value.
- Each signature is identified by a stable, case-sensitive `signingKeyId`. The key ID is recorded in `provenance.json` for each payload and in `release-manifest.json` for the manifest signature.
- The canonical key-ID trust store is `crates/codegen/cf-update/trusted-keys.json`, compiled into the updater and shipped with installers. It contains a `keys` array; each entry has `keyId`, `publicKeyHex` (exactly 64 lowercase hex characters encoding a raw 32-byte Ed25519 public key), `validFrom`, `validUntil` (RFC 3339 UTC timestamps), and `isDefault`. Exactly one entry has `isDefault: true`. PEM, DER, base64, and all-zero public keys are invalid.
- `crates/codegen/cf-update/trusted_pubkey.bin` remains the raw single-key form of the default trust entry: it contains exactly the 32 raw public-key bytes and must be generated from the `isDefault: true` entry. It is not a replacement for the key-ID mapping.
- Key rotation overlap is represented by keeping both the predecessor and successor entries in `trusted-keys.json` with overlapping `validFrom`/`validUntil` windows. Both key IDs are trusted during that window, and the overlap must cover at least one published release so users can update to a build that trusts the successor key before the predecessor is removed. The predecessor entry is removed only after the overlap release has shipped and its validity window has closed.
- Trusted public keys are shipped with the verifier and are never downloaded from the release being verified. Placeholder, all-zero, missing, expired, not-yet-valid, or otherwise inactive public keys are invalid.

### 4.2 Fail-closed behavior

Installers and updaters must refuse to install or execute an artifact when any of the following occurs:

- the artifact, checksum sidecar, `SHA256SUMS` entry, signature, `provenance.json`, `release-manifest.json`, or `release-manifest.json.sig` is missing;
- the signed release manifest does not cover the payload, its sidecars, `SHA256SUMS`, or `provenance.json`;
- the computed SHA-256 differs from the sidecar, `SHA256SUMS`, provenance, or signed release manifest;
- the Ed25519 signature is malformed, invalid, or made by an untrusted key;
- the signature key ID is unknown or outside its approved validity/rotation-overlap window;
- the provenance version, target, artifact name, or SHA-256 does not match the downloaded payload or signed release manifest;
- the trusted public key is absent, all zero, or otherwise uninitialized.

Verification order is mandatory: first verify `release-manifest.json.sig` over the exact manifest bytes using the trusted key selected by the manifest's declared `signingKeyId`; then verify manifest coverage and hashes for `provenance.json`, `SHA256SUMS`, sidecars, and payloads; then verify each payload signature and its provenance binding. The key ID read from an unsigned manifest is used only to select a trust entry and is not trusted until the manifest signature verifies. All verification happens before atomic promotion and before the downloaded artifact is executed. A failed verification leaves the currently installed version untouched.

### 4.3 Test verifier seam

Signature verification must expose an injectable verifier or equivalent test seam so tests can supply temporary Ed25519 keypairs and trust stores without production secrets. The production path must not expose an environment variable or hidden flag that disables verification.

| Acceptance case | Required mutation/setup | Required result |
|---|---|---|
| Valid signed release | Sign the manifest and payload with a trusted test key and provide matching hashes | Verification succeeds |
| Tampered provenance | Change `version`, `gitCommit`, an artifact hash, or `signingKeyId` in `provenance.json` after manifest signing | Reject before promotion or execution |
| Tampered checksum | Change a byte in `SHA256SUMS` or a `.sha256` sidecar after manifest signing | Reject before promotion or execution |
| Tampered signature | Flip a byte in `release-manifest.json.sig` and, separately, in a payload `.sig` | Reject before promotion or execution |
| Wrong key | Sign the manifest or payload with a valid but untrusted key, or use a trusted key outside its validity/overlap window | Reject before promotion or execution |
| Malformed or missing signature | Use a `.sig` length other than 64 raw bytes, or omit either required signature | Reject before promotion or execution |
| Unknown key ID | Use a key ID absent from the test trust store | Reject before promotion or execution |
| Rotation overlap | Trust predecessor and successor with overlapping validity windows | Accept either valid key during overlap; reject both after removal/expiry |

Every negative case must also assert that no atomic promotion occurred, no downloaded artifact was executed, and the previously installed version remains unchanged.

## 5. Home directory migration

- `~/.qidi` is the canonical user home.
- An explicit `QIDI_HOME` override remains authoritative.
- For one release cycle, a missing canonical resource may be read from `~/.grok` as a legacy fallback.
- Canonical resources take precedence per resource. If both a canonical file and a legacy file exist, the canonical file is used exclusively; the two files are not merged.
- The legacy tree is read-only. Writes, new sessions, caches, locks, logs, and migrated preferences go only to the canonical home.
- Fallback use emits a deprecation warning on stderr identifying the replacement path. It must not contaminate JSON stdout or print secret values.
- QIDI Code does not delete or rewrite `~/.grok` during the compatibility cycle.
- The last release supporting fallback must be named in release notes. Removal occurs no earlier than the following release and must not be silent.

## 6. Command and environment compatibility

- `qidi` is the canonical executable and the name shown in help, errors, completions, and documentation.
- `agent` and `grok` executable aliases may dispatch to the same CLI for one compatibility cycle. They do not change the product name or version output.
- `GROK_*` environment variables are accepted for one compatibility cycle and mapped to their `QIDI_*` successors.
- If both forms are set, the canonical `QIDI_*` value wins. A deprecation warning may be emitted once per invocation on stderr; values must never be printed.
- Compatibility aliases and variables are migration aids, not a second branding or configuration system.

## 7. Branding boundary

User-visible product strings use **QIDI Code**. This includes help, runtime errors, authentication and billing flows, update and installer messages, npm metadata, release notes, and generated completions.

The following literal compatibility or third-party identifiers may remain:

| Allowlisted class | Examples | Boundary |
|---|---|---|
| Provider/model names | `Grok`, `xAI`, `grok-4`, `SuperGrok` | Only when identifying the actual provider, model, or plan |
| Protocol identifiers | `x.ai/*` method names | Wire compatibility only |
| Legacy relay flags | `--grok-ws-url`, `--grok-ws-origin` | Accepted as hidden compatibility inputs |
| Auth scopes | Existing scope strings | Protocol compatibility only |
| Wire headers | Existing header names | Protocol compatibility only |
| Telemetry event names | Existing event identifiers | Event-schema compatibility only |
| Compatibility surfaces | `grok` executable/completion registration, `GROK_*`, `~/.grok` | Only for the approved one-cycle migration |

Allowlisting an identifier does not allow prose such as “Sign in to Grok”, “Updating Grok”, “Grok WebSocket relay”, or “Bring Grok into your terminal” in QIDI Code product surfaces.

## 8. Blocking release gates

All gates must pass against the same fixed release commit and the exact bytes to be published.

| Gate | Required result | Audit findings addressed |
|---|---|---|
| **G0 — Source and provenance** | Release tag resolves to a clean, fixed commit; `QIDI_VERSION` is set from the tag; full SHA, dirty state, target, features, and toolchain are recorded; provenance matches the published bytes. | Stale binary provenance and dirty/moving checkout |
| **G1 — Version and artifact consistency** | `cf-version`, release-crate Cargo metadata, npm main/platform manifests, lockfile, installers, updater, and artifact names agree on one version and the canonical `qidi-<version>-<os>-<arch>` scheme. | Artifact-name mismatch and npm platform version drift |
| **G2 — Integrity and signing** | A real Ed25519 key-ID trust store is shipped; every payload has valid `.sha256` and raw 64-byte `.sig`; the signed release manifest covers payloads, `SHA256SUMS`, and `provenance.json`; installers and updater verify before execution; provenance/checksum/signature tamper, wrong-key, fail-closed, and rotation tests pass. | All-zero update key, unprotected provenance/checksums, and unverified shell installers |
| **G3 — CI and distribution** | Workflows are non-empty and semantically linted; referenced paths exist; install/update smoke tests pass; all release URLs, repositories, update pointers, and npm scopes are QIDI-owned; no upstream distribution host appears in release metadata. | Empty/invalid workflow, broken `PROTOC` path, missing Actions lint, upstream distribution risk |
| **G4 — CLI, compatibility, and branding** | The CLI contract tests pass, including version JSON/trailing-option handling, reasoning-effort validation, read-only `mcp status`, and completions; encrypted templates are current; branding complies with the allowlist. | CLI black-box failures, Grok branding residuals, stale encrypted templates |
| **G5 — Regression and offline readiness** | The full Rust workspace and serial reruns pass with no release-blocking failure or timeout; PWA service-worker/offline tests pass; Android WebView and mobile remote acceptance remain unaffected; a clean fixed-commit release build is validated. | Full-suite failures/timeouts and missing PWA service worker |

A gate is not satisfied by a partial run, a dirty-tree build, a snapshot from a different commit, or a test that was blocked by missing tooling. Bit-for-bit reproducibility is not required by this P0 contract, but provenance and clean-source requirements are mandatory.

## 9. External ownership TBDs

The following cannot be resolved by documentation and require the named external owners:

| Item | Owner | Why it is external |
|---|---|---|
| Additional production release hostnames/mirrors and exact QIDI npm scope | Release operations / namespace owner | Requires control of QIDI-owned infrastructure and registry accounts |
| GitHub Environment protection and `QIDI_RELEASE_SIGNING_KEY` provisioning | Security / repository administrator | Requires secret storage and access policy |
| Initial Ed25519 public key, key ID, and rotation-overlap dates | Security / release operations | Requires key generation, custody, and publication |

Until these values are supplied and verified as QIDI-owned, G2/G3 remain blocked.

## Non-goals

- This document does not implement release workflows, signing, installers, updater changes, or product-code fixes.
- It does not provision keys, create npm packages, select production hosts, or publish a release.
- It does not permit upstream distribution mirrors or upstream package scopes.
- It does not rename provider/model identifiers, protocol methods, auth scopes, wire headers, or telemetry events.
- It does not automatically migrate or delete `~/.grok`.
- It does not promise bit-for-bit reproducible builds.
- It does not define native Android or offline model execution; see the PWA contract for the web offline shell.
