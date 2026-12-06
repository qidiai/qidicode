# Local offline voice input implementation (2026-12-06)

## Goal

Add a fully local, offline STT backend to qidicode while reusing the existing `cf-voice` microphone capture, `/voice` / Ctrl+Space / F8 controls, recording state, and prompt insertion. Remote xAI STT remains the default and behaviorally unchanged.

## Model research

The plan was audited by GLM-5.4 (`glm-5-4-222`) and revised to PASS. Current shortlist:

- **SenseVoiceSmall int8**: first benchmark candidate for Chinese/English.
- **Whisper small q5_0**: second candidate and mature comparison.
- **Vosk small**: conditional candidate only if a standalone no-Python Windows binary is verified.

Moonshine and FireRedASR2 were removed from this round. Real models were not downloaded because GitHub DNS/proxy was unavailable; model size and latency remain Phase 0 measurements, not established facts.

## T1 — `cf-voice` local backend

Changed files:

- `crates/codegen/cf-voice/src/config.rs`
- `crates/codegen/cf-voice/src/language.rs`
- `crates/codegen/cf-voice/src/pipeline.rs`
- `crates/codegen/cf-voice/src/stt/mod.rs`
- `crates/codegen/cf-voice/src/stt/local.rs` (new)
- `crates/codegen/cf-voice/src/bin/voice_probe.rs`

Implemented:

- `VoiceConfig.backend = remote|local`; default remote.
- Local engine config: `sensevoice|whisper-cpp`, binary path, model directory, timeout, capture cap.
- Local language catalog accepts only `zh` / `en`; remote xAI catalog is unchanged.
- Local reader reuses cpal capture, buffers PCM16 mono, caps at 60 seconds while keeping the mic open until release, enforces a 300 ms minimum, and retains the 10-second initial-silence guard.
- WAV writer produces PCM16 LE mono at the actual capture rate; temp files use `create_new`, Unix `0600`, RAII cleanup, Windows delete retry, and a 24-hour stale sweep at pipeline startup.
- Local engine process uses `tokio::process::Command`, `stdin=null`, piped stdout/stderr, `kill_on_drop`, no shell, Windows `.exe` enforcement, bounded wait, kill/reap on timeout, and bounded drain joins.
- Local path never resolves a bearer or opens a WebSocket.
- `voice-probe` supports local backend/engine/binary/model-dir; `--mic-only` no longer requires `XAI_API_KEY`; Windows config lookup no longer depends on `HOME`.

## T2 — pager integration

Changed files:

- `crates/codegen/cf-pager/src/app/mod.rs`
- `crates/codegen/cf-pager/src/app/app_view.rs`
- `crates/codegen/cf-pager/src/app/event_loop.rs`
- `crates/codegen/cf-pager/src/app/acp_handler/settings.rs`
- `crates/codegen/cf-pager/src/app/dispatch/settings/setters.rs`
- `crates/codegen/cf-pager/src/app/dispatch/voice.rs`
- directly related pager tests

Implemented:

- Backend-aware voice gate: `QIDI_VOICE_MODE=0` is the highest-priority hard kill; local ignores remote `voice_mode_enabled` and tier restrictions; remote keeps legacy precedence.
- Local mode removes only `voice` from the tier deny list; all other restricted commands remain restricted.
- Gate is recomputed after `voice_config` loads and at identity/remote-settings sites.
- Local recording survives remote `voice_mode_enabled=false`; env=false still tears it down.
- Local language is not overwritten by `[ui].voice_stt_language` or settings writes/rollback; the settings row points users to `[voice].language`.
- Local stop shows `Transcribing locally…`; submit/discard paths do not.
- No new `VoiceEvent` variant or ACP schema change.

## Configuration

```toml
[voice]
backend = "local"
language = "zh"

[voice.local]
engine = "sensevoice"
binary_path = "C:/tools/voice/sherpa-onnx-offline-sense-voice.exe"
model_dir = "C:/models/voice/sensevoice-int8"
timeout_secs = 30
max_capture_secs = 60
```

`QIDI_VOICE_MODE=0` disables both backends. Local mode still requires a build with audio support.

## Verification

| Gate | Result |
|---|---|
| `cargo test -p cf-voice` | 59 passed / 0 failed |
| `cargo check -p cf-voice --no-default-features --features default-bazel` | 0 errors |
| `cargo check -p cf-voice` | 0 errors |
| `cargo check -p cf-pager` | 0 errors |
| `cargo test -p cf-pager --lib voice` | 89 passed / 0 failed |
| `cargo test -p cf-pager --lib local_` | 93 passed / 0 failed |
| exact remote-drop / env-push / env-identity / API-key-env tests | 4 passed / 0 failed |
| `cargo check -p cf-pager-bin` | 0 errors |
| `git diff --check` | passed |
| rustfmt on `cf-voice` changed files | passed |
| rustfmt on pager changed files | changed hunks clean; whole-file drift matches HEAD |

Logs:

- `target/tmp/voice-t1-commander/`
- `target/tmp/voice-t2-r1/`

## Audit

- Implementation spec independent review: PASS after one revision.
- T1 audit: ACCEPT after R1 closed future-mtime cleanup, end-to-end engine argv tests, startup-only sweep, drain timeout, and config warning.
- T2 audit: ACCEPT after fixing the tier deny-list scope and adding explicit execution evidence for all key gate tests.
- GLM-5.4 plan audit: PASS after v3 revisions.

Private audit report:

- `G:\qidiwork-docs-working-tree\审计评审\2026-12-06-local-offline-voice-审计.md`

## Known limitations / pending work

- faster-whisper small has been downloaded and benchmarked locally; SenseVoice remains untested because no sherpa-onnx engine is installed.
- Local batch STT has no interim transcript; the UI shows a transcribing toast after stop.
- A pager crash may briefly orphan the engine child; normal cancel/timeout/shutdown paths kill and reap.
- Code defaults to remote; this machine’s global config now selects local/faster-whisper/zh.
- No commit or push was made.

## Local model smoke (2026-12-06)

Local files found:

- SenseVoice int8: `C:\Users\ASUS\.dsh\speech-to-text\sensevoice\models\sensevoice-onnx\model.int8.onnx` — 239,233,841 bytes; `tokens.txt` — 315,894 bytes.
- faster-whisper small: `C:\Users\ASUS\.cache\huggingface\hub\models--Systran--faster-whisper-small\snapshots\536b0662742c02347bc0e980a01041f333bce120\model.bin` — 483,546,902 bytes.
- faster-whisper large-v3 / large-v3-turbo caches are incomplete (no `model.bin`) and were not used.

Real offline faster-whisper small run (`device=cpu`, `compute_type=int8`, 6 threads):

| Sample | Audio | Transcription time | Result |
|---|---:|---:|---|
| English TTS, known phrase | 5.969s | 2.612s | exact text, WER 0.0 |
| Chinese mp3 | 4.920s | 2.767s | `余宝舞台联通测试,现在可以一边直播,一边说话了。` |

Model load time: 3.402s. Evidence: `target/tmp/voice-phase0/faster-whisper-small-smoke.json`.

Notes:

- The installed faster-whisper 1.2.1 is incompatible with PyAV 19's `av.open(metadata_errors=...)`; the smoke decoded audio manually. qidicode supplies PCM16 WAV, so a future adapter can use `soundfile` and avoid this PyAV path.
- SenseVoice model files are present, but neither `sherpa_onnx` nor a standalone sherpa-onnx executable is installed, so SenseVoice was not run.
- faster-whisper small works but exceeds the plan's 300MB model-size hard gate. This requires an explicit decision: accept the larger model or run SenseVoice after installing a verified engine. The threshold was not lowered silently.

## Faster-whisper existing-model adapter (2026-12-06)

The user chose the installed model (“就用先有的”). The 483,546,902-byte faster-whisper small model is accepted as an explicit exception to the earlier 300MB gate.

Implemented:

- `LocalSttEngine::FasterWhisper` (`faster-whisper` wire value).
- `LocalVoiceConfig.threads`, default 6, clamped to 1..=64.
- Embedded Python `-c` script using `soundfile`, `scipy.signal.resample_poly`, and `faster_whisper.WhisperModel` on CPU int8.
- Windows Python UTF-8 enforcement via `sys.stdout/stderr.reconfigure` plus `PYTHONIOENCODING=utf-8` and `PYTHONUTF8=1`.
- `voice-probe --engine faster-whisper --wav-file PATH` for deterministic offline file smoke.
- Public `transcribe_local_wav` entry with no-audio fallback.

Configuration for this machine was written to `C:\Users\ASUS\.qidi\config.toml` (backup: `config.toml.bak-before-faster-whisper-20261206`):

```toml
[voice]
backend = "local"
language = "zh"

[voice.local]
engine = "faster-whisper"
binary_path = "C:/Users/ASUS/AppData/Local/Programs/Python/Python312/python.exe"
model_dir = "C:/Users/ASUS/.cache/huggingface/hub/models--Systran--faster-whisper-small/snapshots/536b0662742c02347bc0e980a01041f333bce120"
threads = 6
```

Commander verification:

- `cargo test -p cf-voice`: 64 passed / 0 failed.
- no-audio and default `cargo check`: 0 errors.
- English WAV through `voice-probe`: 8s wall, exact known phrase.
- Chinese PCM16 WAV through `voice-probe`: 6s wall, `余宝舞台联通测试,现在可以一边直播,一边说话了。` The earlier FLOAT WAV smoke also passed; the final acceptance sample is 16kHz mono PCM16.
- Global-config-only probe (no engine CLI overrides): 9s wall, correct English transcript, proving the written `[voice]` config is loaded.
- Evidence: `target/tmp/faster-whisper-commander/`, including `format-diff-check.log`, `probe-en.log`, `probe-zh-pcm16.log`, and `probe-global-config.log`.

Required local Python packages: `faster_whisper`, `soundfile`, `scipy`, `numpy`. No new Rust dependency was added.

## Release

- Built: 2026-12-06
- Binary: `target/release/qidi.exe`
- SHA256: `660ea9489a388e947cb3647fb0dd31077fd2c7703600847c2bf86cc88b9d87e6`
- Version: `qidi 0.1.220-alpha.4 (7b4946a9) [alpha]`
- Build time: 3m46s
- `--version` / `--help`: passed
- Previous binary: `target/release/qidi.exe.pre-faster-whisper-20261206`
- Previous SHA256: `c532f7b82ea804b67c2867de0b4e9d6b805ea1755cfa29843fe943d817c1c600`
- Build log: `target/tmp/release-build-20261206-faster-whisper.log`

Running processes must be restarted to load the faster-whisper adapter. The global `[voice]` config already selects local/faster-whisper/zh.
