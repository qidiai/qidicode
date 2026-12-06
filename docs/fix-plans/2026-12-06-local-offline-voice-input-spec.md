# Local offline voice input implementation spec (2026-12-06)

## Approved plan

The user approved the v3 plan after GLM-5.4 returned PASS with no remaining blockers. The full plan is in the session plan file; this spec is the implementation contract.

## Scope

Implement a local offline STT backend in `cf-voice`, reusing the existing capture pipeline and pager voice state machine. Remote xAI STT remains the default and behaviorally unchanged.

## Constraints

- No `Cargo.toml` / `Cargo.lock` changes; use existing dependencies and workspace tokio `full`.
- No project `AGENTS.md` changes.
- No model files in the repository.
- No commit or push.
- Follow `AGENTS.md` §9 orchestra discipline.
- Do not implement model download or Phase 0 benchmark in this slice; real-engine validation remains a separate gate.

## T1 — `cf-voice` local backend

### Allowed files

- `crates/codegen/cf-voice/src/config.rs`
- `crates/codegen/cf-voice/src/language.rs`
- `crates/codegen/cf-voice/src/error.rs`
- `crates/codegen/cf-voice/src/pipeline.rs`
- `crates/codegen/cf-voice/src/stt/mod.rs`
- `crates/codegen/cf-voice/src/stt/local.rs` (new)
- `crates/codegen/cf-voice/src/bin/voice_probe.rs`

Do not modify pager files in T1.

### Config and language

Add to `VoiceConfig`:

```rust
pub backend: VoiceBackend,       // default Remote
pub local: LocalVoiceConfig,     // default local config
```

Add serde-friendly enums:

- `VoiceBackend`: `Remote` (default), `Local`, lowercase wire values.
- `LocalSttEngine`: `SenseVoice`, `WhisperCpp`; use explicit serde wire names `sensevoice` and `whisper-cpp`; default `SenseVoice`.

`LocalVoiceConfig` fields:

- `engine: LocalSttEngine`
- `binary_path: PathBuf`
- `model_dir: PathBuf`
- `timeout_secs: u64` (default 30)
- `max_capture_secs: u64` (default 60)

All new fields must have defaults so existing `[voice]` tables and remote behavior remain compatible. Unknown keys remain ignored. Update the `VoiceConfig` doc comment that currently says there is deliberately no local enable/disable knob; `backend` is now the explicit selector.

Add a local-only language canonicalizer:

- accepts `zh` and `en` only (case-insensitive, trimmed);
- rejects `auto`, `yue`, unknown, and blank with a clear `VoiceError::Config`;
- do not modify the existing xAI `STT_LANGUAGES` catalog or its `zh -> en` fallback tests.

### Local reader

Add `stt/local.rs` with a local batch reader that returns the same `ActivePtt` shape as the remote reader. Make `ActivePtt` `pub(crate)` if needed. Gate audio-related local code with `#[cfg(feature = "audio")]`; add a `#[cfg(not(feature = "audio"))]` fallback arm that returns `VoiceError::Config("audio capture disabled")` so no-audio builds compile and fail clearly.

Behavior:

1. Reuse `crate::audio::spawn_pcm_capture(config.sample_rate, tx)`.
2. Collect PCM16 mono chunks into a bounded `Vec<u8>`; cap = `sample_rate * 2 * max_capture_secs`.
3. At 60 seconds (or configured cap), stop accumulating but keep draining/discarding chunks and keep the mic open until `PttRelease`; pager stays in `Recording`.
4. Keep the existing 10-second initial-silence guard: if no PCM bytes arrive, stop the mic and emit `VoiceEvent::Error`.
5. On `PttRelease`, stop capture and drop `mic_rx` so the cpal bridge thread can exit.
6. If captured bytes represent less than 300 ms, do not start an engine; emit `VoiceEvent::Error("no speech detected")`.
7. Write a PCM16 little-endian mono WAV using the actual capture sample rate.
8. Run the configured local engine and emit `VoiceEvent::UtteranceFinal` on non-empty stdout; empty stdout emits `VoiceEvent::Error("no speech detected")`.

The reader must remain cancellable: no local engine child may be moved into `spawn_blocking`.

### WAV and temp files

- Temp directory: `std::env::temp_dir()`.
- File name: `qidi-voice-<pid>-<counter>.wav`, created with `create_new(true)`.
- Unix permissions: `0o600` via `OpenOptionsExt`.
- RAII guard removes the WAV on drop. If Windows deletion fails because the child has not fully exited, spawn a detached std thread that retries every 200 ms for up to 5 seconds.
- At local pipeline start, sweep only `qidi-voice-*.wav` in `temp_dir()` whose mtime is older than 24 hours. Never delete by current pid only.

### Local engine process

Use `tokio::process::Command` (workspace tokio is `full`):

- `stdin(Stdio::null())`
- `stdout(Stdio::piped())`
- `stderr(Stdio::piped())`
- `kill_on_drop(true)`
- no shell, no string interpolation
- `binary_path` is argv[0] for both engines; engine adapters only append arguments.
- Windows: reject `.bat`, `.cmd`, `.ps1`; only `.exe`
- validate existence with `canonicalize`, but pass the original user path to `Command` to avoid `\\?\` prefixes

Engine adapters:

- `WhisperCpp`: append `-nt -m <model_dir>/ggml-small.bin -f <wav> -l <zh|en>` to `binary_path`.
- `SenseVoice`: append `--sensevoice-model=<model_dir>/model.int8.onnx --tokens=<model_dir>/tokens.txt <wav>` to `binary_path`; do not pass a language flag unless Phase 0 proves the binary supports it. `zh|en` is still validated locally.
- Model file names may be overridden in tests; production defaults are as above.

Process handling must keep the `Child` handle: take piped stdout/stderr, spawn drain tasks, and `select!` on `child.wait()` versus the timeout. On timeout, call `child.kill().await` then `child.wait().await`, then join the drain tasks. On normal exit, join the drain tasks and inspect status/stderr. Do not consume the child with `wait_with_output()` before the timeout branch.

### Pipeline dispatch

- `run_voice_pipeline` selects remote vs local from `config.backend`.
- Local path must never call `require_bearer`, create a WebSocket, or read remote auth.
- Remote path remains structurally and behaviorally unchanged.
- `VoiceCommand` and `VoiceEvent` stay unchanged.

### `voice-probe`

Extend `voice-probe` with:

- `--backend remote|local`
- `--engine sensevoice|whisper-cpp`
- `--binary <path>`
- `--model-dir <path>`
- `--seconds <n>`
- `--mic-only`

Fix existing issues:

- `--mic-only` must not require `XAI_API_KEY`.
- Windows config lookup must not depend on `HOME`; use the same home resolution as the pager or `dirs`-equivalent std logic.
- Print the actual loaded config path.
- File-header example uses `cargo run -p cf-voice --bin voice-probe`.

### T1 acceptance

- [ ] `VoiceConfig::default().backend == Remote`; old configs still parse.
- [ ] Local config parses `backend`, `engine`, paths, timeout, and capture cap.
- [ ] Local language accepts only `zh`/`en`; remote catalog tests remain unchanged.
- [ ] WAV header, 300 ms gate, 60 sec cap, temp naming, Unix mode, stale sweep, and cleanup are tested as pure functions; these tests must not open a microphone or audio device.
- [ ] Fake-engine tests use `std::env::current_exe()` re-entry (an `.exe` on Windows) to verify WhisperCpp and SenseVoice argument construction, stdout final, non-zero exit, timeout kill, and no shell; no `.bat/.cmd/.ps1` test engine.
- [ ] A counting `VoiceAuthProvider` proves local never calls `bearer()`.
- [ ] `cargo test -p cf-voice` passes with zero failures.
- [ ] `cargo check -p cf-voice --no-default-features --features default-bazel` passes.
- [ ] `cargo check -p cf-voice` passes with zero errors.
- [ ] No `Cargo.toml` / `Cargo.lock` changes.

## T2 — pager integration (starts after T1 is green)

### Allowed files

- `crates/codegen/cf-pager/src/app/mod.rs`
- `crates/codegen/cf-pager/src/app/app_view.rs`
- `crates/codegen/cf-pager/src/app/event_loop.rs`
- `crates/codegen/cf-pager/src/app/acp_handler/settings.rs`
- `crates/codegen/cf-pager/src/app/dispatch/settings/setters.rs`
- `crates/codegen/cf-pager/src/app/dispatch/voice.rs`
- directly related pager tests

### Gate semantics

Add backend-aware resolution:

- `QIDI_VOICE_MODE=0` is the highest-priority hard kill for both backends.
- `Local`: enabled when audio is compiled in and env is not false; ignore remote `voice_mode_enabled` and tier restrictions.
- `Remote`: preserve existing `env > remote > default on` behavior.

Apply at all four sites:

- startup `event_loop.rs:616-620`
- identity change `app_view.rs:1147-1153`
- remote settings push `acp_handler/settings.rs:128-158`
- API-key force-on helper `app_view.rs:1158-1162`

Startup ordering fix: `voice_config` is loaded later at `event_loop.rs:786`. After loading it, recompute and apply the backend-aware voice gate and tier restrictions, or load `[voice].backend` before the initial gate. The final state before any `/voice` action must reflect local mode.

Requirements:

- `ensure_voice_for_api_key` must not override env=false.
- The `|| app.is_api_key_auth` branch in remote settings push must also be suppressed when env=false.
- Remote settings push must not reset a local recording when `voice_mode_enabled=false`.
- `apply_tier_restrictions` removes `voice` from the deny list in local mode.
- `is_voice_tier_restricted()` returns false in local mode.
- `voice_can_start_pipeline` / `voice_available` account for backend.

### Language guards

- Startup applies `[ui].voice_stt_language` to `voice_config.language` only in remote mode.
- `set_voice_stt_language_inner` and `set_voice_stt_language` return early in local mode: no config mutation, no pipeline shutdown, toast points to `[voice].language`.
- Cover both UI Action and rollback paths.
- Keep the settings row visible; do not build a dynamic enum source.

### UX

- Reuse `/voice`, Ctrl+Space/F8, hold-to-talk, final insertion, and no-auto-send.
- On local stop, show `Transcribing locally…` with the existing toast API; rely on its normal auto-expiry and replacement by later toasts. Do not add a new clear-toast API.
- No new `VoiceEvent` variant.

### T2 acceptance

- [ ] Remote gate tests remain unchanged and green.
- [ ] Local works with free/X Basic tier and remote `voice_mode_enabled=false`.
- [ ] `QIDI_VOICE_MODE=0` wins at every gate site.
- [ ] Remote settings push during local recording does not tear it down.
- [ ] Local language is not overwritten by `[ui]` or settings writes/rollback.
- [ ] Local final still inserts into the bound prompt and never auto-sends.
- [ ] `cargo test -p cf-pager voice` passes with zero failures.
- [ ] `cargo check -p cf-pager-bin` passes with zero errors.
- [ ] No public ACP schema or remote STT behavior changes.

## Final verification

- `RUSTC_WRAPPER='' cargo test -p cf-voice`
- `RUSTC_WRAPPER='' cargo check -p cf-voice --no-default-features --features default-bazel`
- `RUSTC_WRAPPER='' cargo test -p cf-pager voice`
- `RUSTC_WRAPPER='' cargo check -p cf-pager-bin`
- rustfmt and `git diff --check` on changed files
- Independent read-only audit of the final diff

## Out of scope

- Model download/install scripts.
- Real-model Phase 0 benchmark.
- Defaulting local mode on.
- Telemetry for adoption.
- Vosk adapter unless a standalone no-Python Windows binary is verified.
- Commit, push, deploy, or release replacement unless separately requested.
