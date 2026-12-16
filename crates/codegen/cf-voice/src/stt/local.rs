//! Local offline STT backend: mic → PCM16 WAV → engine process → text.
//!
//! Mirrors the remote reader's contract ([`crate::pipeline::ActivePtt`]):
//! [`crate::pipeline::VoiceCommand::PttPress`] opens the mic, audio accumulates
//! up to `max_capture_secs`, and on push-to-talk release the batch engine runs
//! once over a temporary WAV. There is no WebSocket, no bearer, and no auth.
//!
//! Everything below the dispatch function is `audio`-feature gated; a build
//! without audio returns a clear [`VoiceError::Config`] instead.

use std::path::{Path, PathBuf};

#[cfg(not(feature = "audio"))]
use tokio::sync::mpsc;

use crate::config::LocalVoiceConfig;
#[cfg(not(feature = "audio"))]
use crate::config::VoiceConfig;
use crate::error::VoiceError;
#[cfg(not(feature = "audio"))]
use crate::event::VoiceEvent;
#[cfg(not(feature = "audio"))]
use crate::pipeline::ActivePtt;

#[cfg(not(feature = "audio"))]
pub(crate) async fn start_local_capture_session(
    _config: &VoiceConfig,
    _event_tx: &mpsc::Sender<VoiceEvent>,
) -> Result<ActivePtt, VoiceError> {
    Err(VoiceError::Config("audio capture disabled".into()))
}

/// Transcribe an existing WAV file with the configured local engine.
///
/// Used by `voice-probe --wav-file` so a local smoke test needs no microphone.
/// Validates the language and engine configuration exactly like the capture
/// path, then runs the same engine invocation.
#[cfg(feature = "audio")]
pub async fn transcribe_local_wav(
    config: &LocalVoiceConfig,
    language: &str,
    wav: &Path,
) -> Result<String, VoiceError> {
    let language = crate::language::canonicalize_local_stt_language(Some(language))?;
    audio_impl::transcribe_wav(config, language, wav).await
}

/// Without the `audio` feature the local engine is not compiled in at all.
#[cfg(not(feature = "audio"))]
pub async fn transcribe_local_wav(
    _config: &LocalVoiceConfig,
    _language: &str,
    _wav: &Path,
) -> Result<String, VoiceError> {
    Err(VoiceError::Config("audio capture disabled".into()))
}

/// Transcribe an existing audio file (WAV or any container faster-whisper can
/// decode) with the configured local engine.
///
/// `language = None` requests automatic language detection (`auto`); when
/// `Some`, only `zh`/`en` are accepted, matching the local-engine contract.
/// Used by cf-shell for mobile voice-message `AudioContent` blocks as well as
/// by local file probes.
#[cfg(feature = "audio")]
pub async fn transcribe_local_file(
    config: &LocalVoiceConfig,
    language: Option<&str>,
    audio: &Path,
) -> Result<String, VoiceError> {
    let language = match language {
        Some(value) => crate::language::canonicalize_local_stt_language(Some(value))?,
        None => "auto",
    };
    audio_impl::transcribe_wav(config, language, audio).await
}

/// Without the `audio` feature the local engine is not compiled in at all.
#[cfg(not(feature = "audio"))]
pub async fn transcribe_local_file(
    _config: &LocalVoiceConfig,
    _language: Option<&str>,
    _audio: &Path,
) -> Result<String, VoiceError> {
    Err(VoiceError::Config("audio capture disabled".into()))
}

/// Locate an already-downloaded faster-whisper model directory.
///
/// Checks, in order:
/// 1. `QIDI_VOICE_LOCAL_MODEL` (explicit model directory containing `model.bin`)
/// 2. matching snapshots under the Hugging Face cache
///    (`~/.cache/huggingface/hub/models--*faster-whisper-small*/snapshots/*`)
///
/// Callers use this only as a fallback when `[voice.local].model_dir` is empty;
/// when nothing is found the embedded script falls back to the model name
/// `"small"` (which may download from the Hub on first use).
pub fn find_faster_whisper_model_dir() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("QIDI_VOICE_LOCAL_MODEL").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(explicit);
        if path.join("model.bin").is_file() {
            return Some(path);
        }
    }
    let hub = std::env::var_os("HF_HUB_CACHE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HF_HOME")
                .filter(|v| !v.is_empty())
                .map(|home| PathBuf::from(home).join("hub"))
        })
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|home| {
                    PathBuf::from(home)
                        .join(".cache")
                        .join("huggingface")
                        .join("hub")
                })
        })?;
    let entries = std::fs::read_dir(&hub).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("models--") || !name.contains("faster-whisper-small") {
            continue;
        }
        let snapshots = entry.path().join("snapshots");
        let Ok(snapshots) = std::fs::read_dir(snapshots) else {
            continue;
        };
        for snapshot in snapshots.flatten() {
            let path = snapshot.path();
            if path.join("model.bin").is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// Standard Python executable locations for the faster-whisper engine.
///
/// Returns the first existing interpreter from:
/// 1. `QIDI_VOICE_LOCAL_PYTHON` (explicit override)
/// 2. `QIDI_WHISPER_VENV` (`<venv>/bin/python` or `Scripts/python.exe`)
/// 3. `~/.venvs/qidi-whisper` (the path created by `tools/deploy/whisper/install.sh`)
///
/// Callers use this only as a fallback when `[voice.local].binary_path` is
/// empty; explicit config always wins.
pub fn find_faster_whisper_python() -> Option<PathBuf> {
    fn venv_python(venv: &Path) -> PathBuf {
        if cfg!(windows) {
            venv.join("Scripts").join("python.exe")
        } else {
            venv.join("bin").join("python")
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(explicit) = std::env::var_os("QIDI_VOICE_LOCAL_PYTHON").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(explicit));
    }
    if let Some(venv) = std::env::var_os("QIDI_WHISPER_VENV").filter(|v| !v.is_empty()) {
        candidates.push(venv_python(&PathBuf::from(venv)));
    }
    if let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
    {
        candidates.push(venv_python(
            &PathBuf::from(home).join(".venvs").join("qidi-whisper"),
        ));
    }
    candidates.into_iter().find(|path| path.is_file())
}

#[cfg(feature = "audio")]
pub(crate) use audio_impl::start_local_capture_session;
#[cfg(feature = "audio")]
pub(crate) use audio_impl::sweep_stale_wavs_at_startup;

/// Without `audio` there are no local captures, hence no temp WAVs to sweep.
#[cfg(not(feature = "audio"))]
pub(crate) fn sweep_stale_wavs_at_startup() {}

#[cfg(feature = "audio")]
mod audio_impl {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, SystemTime};

    use tokio::sync::mpsc;

    use crate::config::{LocalVoiceConfig, VoiceConfig};
    use crate::error::VoiceError;
    use crate::event::VoiceEvent;
    use crate::pipeline::ActivePtt;

    /// Initial-silence guard: give up if no PCM arrives within this window
    /// (mirrors the remote reader's 10s mic-permission hint).
    const INITIAL_SILENCE_SECS: u64 = 10;

    /// Anything shorter than this is treated as "no speech" (no engine spawn).
    const MIN_UTTERANCE_MS: u64 = 300;

    /// Age after which a leftover `qidi-voice-*.wav` is swept at startup.
    const STALE_WAV_AGE: Duration = Duration::from_secs(24 * 60 * 60);

    const WAV_PREFIX: &str = "qidi-voice-";
    const WAV_SUFFIX: &str = ".wav";

    /// Monotonic per-process counter for temp file names.
    static WAV_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Bytes of PCM16 mono that `seconds` of audio at `sample_rate` occupies.
    fn pcm_bytes_for_secs(sample_rate: u32, seconds: u64) -> usize {
        (u64::from(sample_rate) * 2 * seconds) as usize
    }

    /// Accumulation cap (`max_capture_secs`) in bytes.
    fn max_capture_bytes(sample_rate: u32, max_capture_secs: u64) -> usize {
        pcm_bytes_for_secs(sample_rate, max_capture_secs.max(1))
    }

    /// Minimum bytes for a non-empty utterance (the 300 ms gate).
    fn min_utterance_bytes(sample_rate: u32) -> usize {
        // `sample_rate * 2 bytes * 0.3 s`, rounded down.
        (u64::from(sample_rate) * 2 * MIN_UTTERANCE_MS / 1000) as usize
    }

    /// Append `chunk` to `buffer` up to `cap` bytes. Returns `true` once the
    /// buffer is at the cap (the caller keeps draining but stops accumulating).
    fn append_capped(buffer: &mut Vec<u8>, chunk: &[u8], cap: usize) -> bool {
        let remaining = cap.saturating_sub(buffer.len());
        if remaining == 0 {
            return true;
        }
        if chunk.len() <= remaining {
            buffer.extend_from_slice(chunk);
        } else {
            buffer.extend_from_slice(&chunk[..remaining]);
        }
        buffer.len() >= cap
    }

    /// Build a PCM16 little-endian, mono WAV file image (44-byte header).
    fn pcm16_wav(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
        let data_len = pcm.len() as u32;
        let channels: u16 = 1;
        let bits_per_sample: u16 = 16;
        let block_align: u16 = channels * bits_per_sample / 8;
        let byte_rate: u32 = sample_rate * u32::from(block_align);
        let mut out = Vec::with_capacity(44 + pcm.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits_per_sample.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(pcm);
        out
    }

    fn wav_file_name(pid: u32, counter: u64) -> String {
        format!("{WAV_PREFIX}{pid}-{counter}{WAV_SUFFIX}")
    }

    fn is_temp_wav_name(name: &str) -> bool {
        name.starts_with(WAV_PREFIX) && name.ends_with(WAV_SUFFIX)
    }

    /// Remove `qidi-voice-*.wav` files in `dir` older than [`STALE_WAV_AGE`].
    ///
    /// Deliberately mtime-based rather than pid-based: a crashed session from any
    /// process leaves a stale WAV behind, and only age tells a leftover from a
    /// live capture. A file whose mtime is in the future (`duration_since` fails)
    /// is kept rather than deleted: clock skew must never turn a fresh capture
    /// into a sweep victim. Returns the number of files removed.
    fn sweep_stale_wavs(dir: &Path, now: SystemTime) -> usize {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if !is_temp_wav_name(name) {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let Ok(modified) = metadata.modified() else {
                continue;
            };
            // `Err` means "mtime in the future" → not stale; keep it.
            let stale = now
                .duration_since(modified)
                .map(|age| age > STALE_WAV_AGE)
                .unwrap_or(false);
            if stale && std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    /// One-shot stale-WAV sweep for local pipeline startup.
    ///
    /// Called from [`crate::pipeline::run_voice_pipeline`] when the backend is
    /// local, not on every push-to-talk press: sweeping per press adds a
    /// `read_dir` + `stat` per file to the hot path and could race a sibling
    /// session's just-created WAV.
    pub(crate) fn sweep_stale_wavs_at_startup() {
        sweep_stale_wavs(&std::env::temp_dir(), SystemTime::now());
    }

    fn create_new_wav_file(path: &Path) -> std::io::Result<std::fs::File> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)
    }

    /// RAII temporary WAV. Dropping it removes the file; on Windows a failed
    /// delete (engine child still exiting) is retried on a detached thread.
    struct TempWav {
        path: PathBuf,
    }

    impl TempWav {
        fn create(sample_rate: u32, pcm: &[u8]) -> Result<Self, VoiceError> {
            let dir = std::env::temp_dir();
            let image = pcm16_wav(pcm, sample_rate);
            for _ in 0..100u32 {
                let counter = WAV_COUNTER.fetch_add(1, Ordering::Relaxed);
                let path = dir.join(wav_file_name(std::process::id(), counter));
                match create_new_wav_file(&path) {
                    Ok(mut file) => {
                        if let Err(e) = file.write_all(&image) {
                            let _ = std::fs::remove_file(&path);
                            return Err(VoiceError::Config(format!(
                                "write local STT wav {:?}: {e}",
                                path.display()
                            )));
                        }
                        return Ok(Self { path });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        return Err(VoiceError::Config(format!(
                            "create local STT wav {:?}: {e}",
                            path.display()
                        )));
                    }
                }
            }
            Err(VoiceError::Config(
                "could not allocate a unique local STT temp wav".into(),
            ))
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempWav {
        fn drop(&mut self) {
            if std::fs::remove_file(&self.path).is_ok() {
                return;
            }
            #[cfg(windows)]
            {
                // The engine child may still hold the handle for a moment after
                // exit; retry off-thread rather than blocking the reader.
                let path = self.path.clone();
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        std::thread::sleep(Duration::from_millis(200));
                        if std::fs::remove_file(&path).is_ok() {
                            return;
                        }
                    }
                    tracing::warn!(path = %path.display(), "failed to delete local STT temp wav");
                });
            }
            #[cfg(not(windows))]
            tracing::warn!(path = %self.path.display(), "failed to delete local STT temp wav");
        }
    }

    /// Open the mic, accumulate PCM until release, then transcribe locally.
    pub(crate) async fn start_local_capture_session(
        config: &VoiceConfig,
        event_tx: &mpsc::Sender<VoiceEvent>,
    ) -> Result<ActivePtt, VoiceError> {
        // Fail before touching the mic: unsupported language, then engine config.
        let language = crate::language::canonicalize_local_stt_language(Some(&config.language))?;
        engine::validate_engine_config(&config.local)?;

        let (mic_tx, mut mic_rx) = mpsc::channel::<Vec<u8>>(64);
        let sample_rate = config.sample_rate;
        // `spawn_pcm_capture` blocks until the device opens; keep it off the runtime.
        let capture = tokio::task::spawn_blocking(move || {
            crate::audio::spawn_pcm_capture(sample_rate, mic_tx)
        })
        .await
        .map_err(|e| VoiceError::Config(format!("local voice capture task failed: {e}")))??;

        let (finish_tx, mut finish_rx) = mpsc::channel::<()>(1);
        let out = event_tx.clone();
        let local_config = config.local.clone();
        let language = language.to_owned();
        let cap_bytes = max_capture_bytes(sample_rate, local_config.max_capture_secs);
        let min_bytes = min_utterance_bytes(sample_rate);

        let reader = tokio::spawn(async move {
            let mut capture = Some(capture);
            let stop_capture = |capture: &mut Option<crate::audio::CaptureHandle>| {
                if let Some(handle) = capture.take() {
                    handle.stop();
                }
            };

            let mut pcm: Vec<u8> = Vec::new();
            let mut capped = false;
            let mut silence_check = true;
            let silence_deadline =
                tokio::time::Instant::now() + Duration::from_secs(INITIAL_SILENCE_SECS);

            loop {
                tokio::select! {
                    msg = finish_rx.recv() => {
                        if msg.is_none() {
                            return;
                        }
                        break;
                    }
                    _ = tokio::time::sleep_until(silence_deadline), if silence_check => {
                        stop_capture(&mut capture);
                        let _ = out
                            .send(VoiceEvent::Error {
                                message: "no audio detected in 10s: check that your \
                                          terminal has microphone permission"
                                    .into(),
                            })
                            .await;
                        return;
                    }
                    chunk = mic_rx.recv() => match chunk {
                        Some(chunk) => {
                            // First PCM arrived: disarm the initial-silence guard.
                            silence_check = false;
                            if !capped {
                                capped = append_capped(&mut pcm, &chunk, cap_bytes);
                            }
                            // Past the cap: keep draining so the mic stays open
                            // until release, but discard (bounded memory).
                        }
                        None => break, // mic stopped (device error / stream end)
                    },
                }
            }

            // Stop the mic and drop the receiver so the cpal bridge thread exits
            // before we hand the WAV to the engine.
            stop_capture(&mut capture);
            drop(mic_rx);

            if pcm.len() < min_bytes {
                let _ = out
                    .send(VoiceEvent::Error {
                        message: "no speech detected".into(),
                    })
                    .await;
                return;
            }

            let temp = match TempWav::create(sample_rate, &pcm) {
                Ok(temp) => temp,
                Err(e) => {
                    let _ = out
                        .send(VoiceEvent::Error {
                            message: e.to_string(),
                        })
                        .await;
                    return;
                }
            };

            let result = engine::run_local_engine(&local_config, &language, temp.path()).await;
            // Remove the WAV before publishing the result (RAII; Windows may
            // defer deletion to the retry thread).
            drop(temp);

            match result {
                Ok(text) if !text.is_empty() => {
                    let _ = out.send(VoiceEvent::UtteranceFinal { text }).await;
                }
                Ok(_) => {
                    let _ = out
                        .send(VoiceEvent::Error {
                            message: "no speech detected".into(),
                        })
                        .await;
                }
                Err(e) => {
                    let _ = out
                        .send(VoiceEvent::Error {
                            message: e.to_string(),
                        })
                        .await;
                }
            }
        });

        Ok(ActivePtt { finish_tx, reader })
    }

    /// Transcribe one existing WAV file through the same engine path the
    /// push-to-talk capture uses (`voice-probe --wav-file`).
    pub(crate) async fn transcribe_wav(
        config: &LocalVoiceConfig,
        language: &str,
        wav: &Path,
    ) -> Result<String, VoiceError> {
        engine::validate_engine_config(config)?;
        engine::run_local_engine(config, language, wav).await
    }

    /// Local engine process adapter: argument construction + bounded execution.
    mod engine {
        use std::ffi::OsString;
        use std::path::Path;
        use std::process::Stdio;
        use std::time::Duration;

        use tokio::io::AsyncReadExt;
        use tokio::process::Command;

        use crate::config::{LocalSttEngine, LocalVoiceConfig};
        use crate::error::VoiceError;

        pub(super) const WHISPER_MODEL_FILE: &str = "ggml-small.bin";
        pub(super) const SENSEVOICE_MODEL_FILE: &str = "model.int8.onnx";
        pub(super) const SENSEVOICE_TOKENS_FILE: &str = "tokens.txt";

        /// Embedded Python program run with `python -c`.
        ///
        /// faster-whisper's installed PyAV 19 build raises `metadata_errors` on
        /// normal audio inputs, so this script avoids PyAV entirely: `soundfile`
        /// reads the WAV, `scipy.signal.resample_poly` converts it to 16 kHz,
        /// and faster-whisper (CTranslate2) transcribes the float32 array.
        /// stdout carries only the final transcript; errors go to stderr with a
        /// nonzero exit. The broad `except` keeps unexpected failures readable.
        pub(super) const FASTER_WHISPER_SCRIPT: &str = r#"import argparse
import sys
import wave

sys.stdout.reconfigure(encoding="utf-8")
sys.stderr.reconfigure(encoding="utf-8")


def load_wav_16k_mono(path):
    import numpy as np

    with wave.open(path, "rb") as wf:
        channels = wf.getnchannels()
        width = wf.getsampwidth()
        rate = wf.getframerate()
        frames = wf.readframes(wf.getnframes())
    if width == 1:
        audio = (np.frombuffer(frames, dtype=np.uint8).astype(np.float32) - 128.0) / 128.0
    elif width == 2:
        audio = np.frombuffer(frames, dtype="<i2").astype(np.float32) / 32768.0
    elif width == 4:
        audio = np.frombuffer(frames, dtype="<i4").astype(np.float32) / 2147483648.0
    else:
        raise ValueError("unsupported wav sample width: %d" % width)
    if channels > 1:
        audio = audio.reshape(-1, channels).mean(axis=1)
    if rate != 16000 and len(audio) > 1:
        duration = len(audio) / float(rate)
        target_len = max(1, int(round(duration * 16000)))
        src_x = np.linspace(0.0, duration, num=len(audio), endpoint=False)
        dst_x = np.linspace(0.0, duration, num=target_len, endpoint=False)
        audio = np.interp(dst_x, src_x, audio).astype(np.float32)
    return np.ascontiguousarray(audio, dtype=np.float32)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--model-dir", default="")
    parser.add_argument("--audio", required=True)
    parser.add_argument("--language", default="auto")
    parser.add_argument("--threads", type=int, default=6)
    args = parser.parse_args()

    model_ref = args.model_dir.strip() or "small"
    language = args.language.strip()
    if language.lower() in ("", "auto"):
        language = None

    audio_input = None
    try:
        with open(args.audio, "rb") as fh:
            header = fh.read(4)
        if header == b"RIFF":
            audio_input = load_wav_16k_mono(args.audio)
    except Exception:
        audio_input = None

    from faster_whisper import WhisperModel

    model = WhisperModel(
        model_ref,
        device="cpu",
        compute_type="int8",
        cpu_threads=args.threads,
        num_workers=1,
    )
    segments, _info = model.transcribe(
        audio_input if audio_input is not None else args.audio,
        language=language,
        beam_size=5,
        vad_filter=False,
        condition_on_previous_text=False,
    )
    text = " ".join(segment.text.strip() for segment in segments).strip()
    print(text)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as error:
        print("faster-whisper error: " + repr(error), file=sys.stderr)
        sys.exit(1)
"#;

        /// Secondary bound on joining the stdout/stderr drain tasks after the
        /// child itself is gone. A surviving grandchild can inherit the pipes
        /// and keep them open forever, which would otherwise hang the reader.
        const DRAIN_JOIN_TIMEOUT: Duration = Duration::from_secs(2);

        /// Cheap up-front checks so a misconfigured local backend fails before
        /// the mic opens (empty binary, Windows script instead of exe, missing
        /// executable). Only the binary is validated; model files are passed
        /// through and surface as engine errors if absent.
        pub(super) fn validate_engine_config(config: &LocalVoiceConfig) -> Result<(), VoiceError> {
            validate_binary(&config.binary_path)
        }

        pub(super) fn validate_binary(binary: &Path) -> Result<(), VoiceError> {
            if binary.as_os_str().is_empty() {
                return Err(VoiceError::Config(
                    "local STT binary_path is not configured (set [voice.local].binary_path)"
                        .into(),
                ));
            }
            #[cfg(windows)]
            {
                let ext = binary
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(ext.as_str(), "bat" | "cmd" | "ps1") {
                    return Err(VoiceError::Config(format!(
                        "refusing to run script {:?} as a local STT engine on Windows",
                        binary.display()
                    )));
                }
                if ext != "exe" {
                    return Err(VoiceError::Config(format!(
                        "local STT binary must be a .exe on Windows: {:?}",
                        binary.display()
                    )));
                }
            }
            // `canonicalize` only proves the file exists / is reachable; the
            // original path is what gets passed to `Command` (no `\?\` prefix).
            std::fs::canonicalize(binary).map_err(|e| {
                VoiceError::Config(format!(
                    "local STT binary {:?} is not accessible: {e}",
                    binary.display()
                ))
            })?;
            Ok(())
        }

        /// Build the engine arguments. `binary_path` is always `argv[0]`; engine
        /// adapters only append arguments (no shell, no string interpolation).
        /// `threads` is clamped to `1..=64` here.
        pub(super) fn engine_args(
            engine: LocalSttEngine,
            model_dir: &Path,
            wav: &Path,
            language: &str,
            threads: u32,
        ) -> Vec<OsString> {
            match engine {
                LocalSttEngine::WhisperCpp => vec![
                    OsString::from("-nt"),
                    OsString::from("-m"),
                    model_dir.join(WHISPER_MODEL_FILE).into_os_string(),
                    OsString::from("-f"),
                    wav.as_os_str().to_owned(),
                    OsString::from("-l"),
                    OsString::from(language),
                ],
                LocalSttEngine::SenseVoice => {
                    let mut model = OsString::from("--sensevoice-model=");
                    model.push(model_dir.join(SENSEVOICE_MODEL_FILE));
                    let mut tokens = OsString::from("--tokens=");
                    tokens.push(model_dir.join(SENSEVOICE_TOKENS_FILE));
                    // SenseVoice takes no language flag (validated locally instead).
                    vec![model, tokens, wav.as_os_str().to_owned()]
                }
                LocalSttEngine::FasterWhisper => vec![
                    OsString::from("-c"),
                    OsString::from(FASTER_WHISPER_SCRIPT),
                    OsString::from("--model-dir"),
                    model_dir.as_os_str().to_owned(),
                    OsString::from("--audio"),
                    wav.as_os_str().to_owned(),
                    OsString::from("--language"),
                    OsString::from(language),
                    OsString::from("--threads"),
                    OsString::from(threads.clamp(1, 64).to_string()),
                ],
            }
        }

        pub(super) async fn run_local_engine(
            config: &LocalVoiceConfig,
            language: &str,
            wav: &Path,
        ) -> Result<String, VoiceError> {
            validate_binary(&config.binary_path)?;
            #[cfg(test)]
            let args = {
                // End-to-end tests point `binary_path` at the test binary; the
                // fake entrypoint then needs libtest's own flags ahead of the
                // engine args (see `fake_harness_prefix`).
                let mut prefixed = fake_harness_prefix(&config.binary_path);
                prefixed.extend(engine_args(
                    config.engine,
                    &config.model_dir,
                    wav,
                    language,
                    config.threads,
                ));
                prefixed
            };
            #[cfg(not(test))]
            let args = engine_args(
                config.engine,
                &config.model_dir,
                wav,
                language,
                config.threads,
            );
            // faster-whisper runs inside a Python child: force UTF-8 mode so
            // Windows Python cannot fall back to the cp936 console code page.
            let extra_env: &[(&str, &str)] = match config.engine {
                LocalSttEngine::FasterWhisper => {
                    &[("PYTHONIOENCODING", "utf-8"), ("PYTHONUTF8", "1")]
                }
                LocalSttEngine::SenseVoice | LocalSttEngine::WhisperCpp => &[],
            };
            run_engine_process(
                &config.binary_path,
                &args,
                Duration::from_secs(config.timeout_secs.max(1)),
                extra_env,
            )
            .await
        }

        /// Full libtest path of the fake-engine entrypoint in this file.
        #[cfg(test)]
        pub(super) const FAKE_TEST_FULL_NAME: &str =
            "stt::local::audio_impl::tests::fake_engine_entrypoint";

        /// When the program under test *is* this test binary, prepend the libtest
        /// flags that select the fake entrypoint and make it stop parsing options
        /// (`--`) so the engine arguments are treated as (non-matching) filters
        /// instead of unknown options. Production builds never take this path.
        #[cfg(test)]
        fn fake_harness_prefix(program: &Path) -> Vec<OsString> {
            let same_binary = match (std::env::current_exe(), std::fs::canonicalize(program)) {
                (Ok(current), Ok(program)) => std::fs::canonicalize(current)
                    .map(|current| current == program)
                    .unwrap_or(false),
                _ => false,
            };
            if !same_binary {
                return Vec::new();
            }
            vec![
                OsString::from("--nocapture"),
                OsString::from("--exact"),
                OsString::from(FAKE_TEST_FULL_NAME),
                OsString::from("--"),
            ]
        }

        /// Join one drain task, bounded by [`DRAIN_JOIN_TIMEOUT`]. On timeout the
        /// task is aborted and a clear error is returned instead of hanging on a
        /// pipe a grandchild still holds open.
        async fn join_drain(
            task: tokio::task::JoinHandle<Vec<u8>>,
            stream: &str,
        ) -> Result<Vec<u8>, VoiceError> {
            let mut task = task;
            match tokio::time::timeout(DRAIN_JOIN_TIMEOUT, &mut task).await {
                Ok(Ok(bytes)) => Ok(bytes),
                Ok(Err(join_error)) => Err(VoiceError::Stt(format!(
                    "local STT engine {stream} drain task failed: {join_error}"
                ))),
                Err(_) => {
                    // Dropping the handle would only detach; abort so the task
                    // does not linger for as long as the inherited pipe is open.
                    task.abort();
                    Err(VoiceError::Stt(format!(
                        "local STT engine {stream} pipe did not close within {}s \
                         (a grandchild process is still holding it open)",
                        DRAIN_JOIN_TIMEOUT.as_secs()
                    )))
                }
            }
        }

        /// Run one engine process, bounded by `timeout`, returning trimmed stdout.
        ///
        /// The `Child` stays owned here (never `wait_with_output`): stdout/stderr
        /// are drained by tasks while `select!` races `child.wait()` against the
        /// timeout. On timeout the child is killed, reaped, and the drains joined
        /// under a second bound so an inherited pipe cannot wedge the reader.
        pub(super) async fn run_engine_process(
            program: &Path,
            args: &[OsString],
            timeout: Duration,
            extra_env: &[(&str, &str)],
        ) -> Result<String, VoiceError> {
            let mut command = Command::new(program);
            command
                .args(args)
                .envs(extra_env.iter().copied())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let mut child = command.spawn().map_err(|e| {
                VoiceError::Stt(format!(
                    "failed to start local STT engine {:?}: {e}",
                    program.display()
                ))
            })?;
            let mut stdout = child
                .stdout
                .take()
                .ok_or_else(|| VoiceError::Stt("local STT engine stdout unavailable".into()))?;
            let mut stderr = child
                .stderr
                .take()
                .ok_or_else(|| VoiceError::Stt("local STT engine stderr unavailable".into()))?;

            let stdout_task = tokio::spawn(async move {
                let mut buf = Vec::new();
                let _ = stdout.read_to_end(&mut buf).await;
                buf
            });
            let stderr_task = tokio::spawn(async move {
                let mut buf = Vec::new();
                let _ = stderr.read_to_end(&mut buf).await;
                buf
            });

            let status = tokio::select! {
                status = child.wait() => status.map_err(|e| {
                    VoiceError::Stt(format!("wait for local STT engine: {e}"))
                })?,
                _ = tokio::time::sleep(timeout) => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    // Join the drains under a second bound; a drain timeout is
                    // reported as its own clear error, not swallowed. Join both
                    // before returning so neither task is left detached.
                    let stdout_drain = join_drain(stdout_task, "stdout").await;
                    let stderr_drain = join_drain(stderr_task, "stderr").await;
                    stdout_drain?;
                    stderr_drain?;
                    return Err(VoiceError::Stt(format!(
                        "local STT engine timed out after {}s",
                        timeout.as_secs()
                    )));
                }
            };

            let stdout_drain = join_drain(stdout_task, "stdout").await;
            let stderr_drain = join_drain(stderr_task, "stderr").await;
            let stdout_bytes = stdout_drain?;
            let stderr_bytes = stderr_drain?;
            if !status.success() {
                let stderr_text = String::from_utf8_lossy(&stderr_bytes);
                return Err(VoiceError::Stt(format!(
                    "local STT engine exited with {status}: {}",
                    stderr_text.trim()
                )));
            }
            Ok(String::from_utf8_lossy(&stdout_bytes).trim().to_string())
        }
    }

    /// Tests live in a sibling file so this production module stays well under
    /// the 1000-line budget. `include!` keeps them in
    /// `stt::local::audio_impl::tests` (so `super::*` still reaches the private
    /// helpers and the fake-engine entrypoint keeps its full libtest name);
    /// `#[path]` cannot be used here because rustc resolves it against the
    /// inline module's directory while rustfmt resolves it against this file's.
    #[cfg(test)]
    mod tests {
        include!("local_tests.rs");
    }
}
