# Faster-whisper existing-model adapter spec (2026-12-06)

## User decision

The user chose the existing local model: “就用先有的”. This means use the installed faster-whisper small CTranslate2 model and explicitly accept its 483,546,902-byte size as an exception to the earlier 300MB Phase 0 gate. Do not silently rewrite the historical gate; record the user override.

## Scope

Modify only:

- `crates/codegen/cf-voice/src/config.rs`
- `crates/codegen/cf-voice/src/stt/local.rs`
- `crates/codegen/cf-voice/src/bin/voice_probe.rs`
- directly related tests in those files

Do not modify pager code, `Cargo.toml`, `Cargo.lock`, or `AGENTS.md`.

## Functional requirements

1. Add `LocalSttEngine::FasterWhisper` with explicit serde wire name `faster-whisper`.
2. Add `LocalVoiceConfig.threads: u32`, default `6`; clamp to `1..=64` when building args.
3. `binary_path` is the Python executable (for example `C:/Users/ASUS/AppData/Local/Programs/Python/Python312/python.exe`).
4. `model_dir` is the CTranslate2 model directory containing `model.bin` (the existing faster-whisper small snapshot).
5. Embed a Python `-c` script in Rust. The script:
   - calls `sys.stdout.reconfigure(encoding="utf-8")` and `sys.stderr.reconfigure(encoding="utf-8")` before printing;
   - uses `argparse` for `--model-dir`, `--wav`, `--language`, `--threads`;
   - reads PCM WAV with `soundfile` as float32;
   - downmixes to mono and resamples to 16kHz with `scipy.signal.resample_poly` when needed;
   - loads `faster_whisper.WhisperModel(model_dir, device="cpu", compute_type="int8", cpu_threads=threads, num_workers=1)`;
   - transcribes with `beam_size=5`, `vad_filter=False`, `condition_on_previous_text=False`;
   - prints only the final transcript to stdout; errors go to stderr with nonzero exit;
   - does not use PyAV, avoiding the installed faster-whisper/PyAV 19 `metadata_errors` incompatibility.
6. For FasterWhisper only, set child environment `PYTHONIOENCODING=utf-8` and `PYTHONUTF8=1` so Windows Python cannot fall back to cp936. Extend `run_engine_process` with an optional environment/flag parameter or add a FasterWhisper-specific wrapper; update all call sites.
7. `engine_args(FasterWhisper, ...)` returns exactly:
   `-c <embedded-script> --model-dir <model_dir> --wav <wav> --language <zh|en> --threads <threads>`.
8. Add `pub async fn transcribe_local_wav(config: &LocalVoiceConfig, language: &str, wav: &Path) -> Result<String, VoiceError>` in `stt/local.rs`, accessible to `voice-probe` through the existing public `cf_voice::stt::local` module. It validates the local config/language and calls the same engine path. Gate the audio implementation with `#[cfg(feature = "audio")]` and provide a no-audio stub returning `VoiceError::Config("audio capture disabled")`.
9. Extend `voice-probe`:
   - `--engine faster-whisper`;
   - optional `--wav-file <path>` for local file smoke without opening a microphone;
   - `--wav-file` is rejected for remote backend;
   - local file mode calls `transcribe_local_wav` and prints the transcript.
10. Keep remote and existing `sensevoice` / `whisper-cpp` behavior unchanged.

## Tests

- Config parses `engine = "faster-whisper"` and `threads`; defaults remain compatible.
- Exact FasterWhisper argv construction, including embedded script and clamped threads. Update `engine_args` to accept `threads` and update every call site/test and `LocalVoiceConfig` literal.
- Fake-engine end-to-end argv test through `run_local_engine`. Because the embedded `-c` script is multi-line, the fake entrypoint must emit a multiline-safe protocol for this case (for example `ARGV_HEX=<hex>` per argument); the test decodes it and asserts the exact argv. Keep the existing `ARGV=` protocol for the other engines.
- Existing fake engine stdout/fail/timeout/no-shell tests remain green.
- `cargo test -p cf-voice`
- `cargo check -p cf-voice --no-default-features --features default-bazel`
- `cargo check -p cf-voice`
- rustfmt and `git diff --check`

## Real-model acceptance

- Run `voice-probe --backend local --engine faster-whisper --binary <python.exe> --model-dir <existing snapshot> --wav-file <english.wav>`.
- Decode `C:\Users\ASUS\.dsh\whale-live-multi\音频\say-20261201-233351-4844.mp3` to `target/tmp/voice-phase0/chinese.wav` with a temporary manual PyAV script saved at `target/tmp/voice-phase0/decode_audio.py`, then run the same probe against the WAV.
- Confirm offline transcription, expected Chinese/English text, valid UTF-8 output, and no network requirement.
- Record model size exception and measured load/transcribe times.

## Constraints

- No new Rust dependencies; Python packages already exist on this machine.
- No model files in the repository.
- No commit or push.
- Follow orchestra discipline.
