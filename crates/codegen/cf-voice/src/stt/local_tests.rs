use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::engine;
use super::*;
use crate::config::{LocalSttEngine, LocalVoiceConfig};

// ---- WAV / gate / cap / naming / sweep / cleanup (pure, no mic) ----

#[test]
fn wav_header_is_pcm16_mono_at_actual_rate() {
    let pcm = vec![0u8; 640]; // 20 ms @ 16 kHz mono
    let wav = pcm16_wav(&pcm, 16_000);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 640);
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[12..16], b"fmt ");
    assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
    assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1); // PCM
    assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1); // mono
    assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
    assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 32_000); // byte rate
    assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 2); // block align
    assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16); // bits
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 640);
    assert_eq!(wav.len(), 44 + 640);
}

#[test]
fn wav_uses_actual_capture_rate() {
    let wav = pcm16_wav(&[1, 2, 3, 4], 48_000);
    assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 48_000);
    assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 96_000);
}

#[test]
fn min_utterance_gate_is_300ms() {
    assert_eq!(min_utterance_bytes(16_000), 9_600);
    assert_eq!(min_utterance_bytes(48_000), 28_800);
    assert_eq!(min_utterance_bytes(8_000), 4_800);
}

#[test]
fn capture_cap_is_max_seconds_of_pcm() {
    assert_eq!(max_capture_bytes(16_000, 60), 1_920_000);
    assert_eq!(max_capture_bytes(16_000, 20), 640_000);
    // 0 is clamped so the cap is never empty.
    assert_eq!(max_capture_bytes(16_000, 0), 32_000);
}

#[test]
fn append_capped_stops_at_cap_and_discards_rest() {
    let cap = 1_500;
    let mut buf = Vec::new();
    assert!(!append_capped(&mut buf, &[1u8; 1_000], cap));
    assert_eq!(buf.len(), 1_000);
    // Partial chunk that crosses the cap is truncated to fit.
    assert!(append_capped(&mut buf, &[2u8; 1_000], cap));
    assert_eq!(buf.len(), cap);
    // Further chunks are discarded.
    assert!(append_capped(&mut buf, &[3u8; 500], cap));
    assert_eq!(buf.len(), cap);
    assert!(buf.iter().all(|b| *b != 3));
}

#[test]
fn temp_wav_name_matches_spec() {
    assert_eq!(wav_file_name(42, 7), "qidi-voice-42-7.wav");
    assert!(is_temp_wav_name("qidi-voice-1-0.wav"));
    assert!(!is_temp_wav_name("other.wav"));
    assert!(!is_temp_wav_name("qidi-voice-1-0.txt"));
}

fn unique_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "qidi-voice-{tag}-{}-{}",
        std::process::id(),
        WAV_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn sweep_removes_only_stale_qidi_wavs() {
    let dir = unique_test_dir("sweep");
    let stale = dir.join("qidi-voice-11-0.wav");
    let fresh = dir.join("qidi-voice-12-0.wav");
    let other = dir.join("other.wav");
    for path in [&stale, &fresh, &other] {
        std::fs::write(path, b"x").unwrap();
    }
    let now = SystemTime::now();
    let old = now - Duration::from_secs(25 * 60 * 60);
    for path in [&stale, &other] {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(old))
            .unwrap();
    }

    let removed = sweep_stale_wavs(&dir, now);
    assert_eq!(removed, 1, "only the stale qidi-voice wav is swept");
    assert!(!stale.exists(), "stale temp wav removed");
    assert!(fresh.exists(), "fresh temp wav kept");
    assert!(other.exists(), "non-matching file untouched");

    std::fs::remove_dir_all(&dir).ok();
}

/// A future mtime (clock skew, restored snapshot) must never be treated
/// as stale: `duration_since` fails, and the file is kept.
#[test]
fn sweep_keeps_future_mtime_wavs() {
    let dir = unique_test_dir("sweep-future");
    let future = dir.join("qidi-voice-13-0.wav");
    let stale = dir.join("qidi-voice-14-0.wav");
    for path in [&future, &stale] {
        std::fs::write(path, b"x").unwrap();
    }
    let now = SystemTime::now();
    for (path, mtime) in [
        (&future, now + Duration::from_secs(60 * 60)),
        (&stale, now - Duration::from_secs(25 * 60 * 60)),
    ] {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(mtime))
            .unwrap();
    }

    let removed = sweep_stale_wavs(&dir, now);
    assert_eq!(removed, 1, "only the genuinely old wav is swept");
    assert!(
        future.exists(),
        "future-mtime wav must be kept (clock skew is not staleness)"
    );
    assert!(!stale.exists());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn temp_wav_is_created_then_removed_on_drop() {
    let temp = TempWav::create(16_000, &[0u8; 640]).unwrap();
    let path = temp.path().to_path_buf();
    assert!(path.exists(), "temp wav written");
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(is_temp_wav_name(name), "unexpected temp wav name {name}");
    assert!(
        name.starts_with(&format!("qidi-voice-{}-", std::process::id())),
        "temp wav name must carry the pid: {name}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "temp wav must be 0600");
    }
    drop(temp);
    assert!(!path.exists(), "temp wav removed on drop");
}

#[test]
fn temp_wav_is_valid_wav_image() {
    let temp = TempWav::create(8_000, &[0u8; 160]).unwrap();
    let bytes = std::fs::read(temp.path()).unwrap();
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 8_000);
    assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 160);
}

// ---- Engine arguments (pure) ----

#[test]
fn whisper_engine_args_are_exact() {
    let args = engine::engine_args(
        LocalSttEngine::WhisperCpp,
        Path::new("models"),
        Path::new("in.wav"),
        "zh",
        6,
    );
    let expected: Vec<OsString> = vec![
        "-nt".into(),
        "-m".into(),
        Path::new("models").join(engine::WHISPER_MODEL_FILE).into(),
        "-f".into(),
        "in.wav".into(),
        "-l".into(),
        "zh".into(),
    ];
    assert_eq!(args, expected);
}

#[test]
fn sensevoice_engine_args_are_exact_and_language_free() {
    let args = engine::engine_args(
        LocalSttEngine::SenseVoice,
        Path::new("models"),
        Path::new("in.wav"),
        "en",
        6,
    );
    let mut model = OsString::from("--sensevoice-model=");
    model.push(Path::new("models").join(engine::SENSEVOICE_MODEL_FILE));
    let mut tokens = OsString::from("--tokens=");
    tokens.push(Path::new("models").join(engine::SENSEVOICE_TOKENS_FILE));
    let expected: Vec<OsString> = vec![model, tokens, "in.wav".into()];
    assert_eq!(args, expected);
    assert!(
        !args.iter().any(|a| a == "-l"),
        "SenseVoice must not receive a language flag"
    );
}

#[test]
fn faster_whisper_engine_args_are_exact() {
    let args = engine::engine_args(
        LocalSttEngine::FasterWhisper,
        Path::new("models/fw"),
        Path::new("in.wav"),
        "en",
        6,
    );
    let expected: Vec<OsString> = vec![
        "-c".into(),
        engine::FASTER_WHISPER_SCRIPT.into(),
        "--model-dir".into(),
        "models/fw".into(),
        "--audio".into(),
        "in.wav".into(),
        "--language".into(),
        "en".into(),
        "--threads".into(),
        "6".into(),
    ];
    assert_eq!(args, expected);
}

fn faster_whisper_threads_arg(threads: u32) -> OsString {
    let args = engine::engine_args(
        LocalSttEngine::FasterWhisper,
        Path::new("models"),
        Path::new("in.wav"),
        "zh",
        threads,
    );
    let index = args
        .iter()
        .position(|arg| arg == "--threads")
        .expect("faster-whisper argv must carry --threads");
    args[index + 1].clone()
}

#[test]
fn faster_whisper_threads_are_clamped_to_1_64() {
    assert_eq!(faster_whisper_threads_arg(0), OsString::from("1"));
    assert_eq!(faster_whisper_threads_arg(1), OsString::from("1"));
    assert_eq!(faster_whisper_threads_arg(6), OsString::from("6"));
    assert_eq!(faster_whisper_threads_arg(64), OsString::from("64"));
    assert_eq!(faster_whisper_threads_arg(65), OsString::from("64"));
    assert_eq!(faster_whisper_threads_arg(u32::MAX), OsString::from("64"));
}

#[test]
fn windows_rejects_script_engines() {
    #[cfg(windows)]
    {
        for script in ["engine.bat", "engine.cmd", "engine.ps1", "ENGINE.BAT"] {
            let err = engine::validate_binary(Path::new(script)).unwrap_err();
            assert!(
                matches!(err, VoiceError::Config(_)),
                "expected Config error for {script}, got {err:?}"
            );
        }
    }
}

#[test]
fn empty_binary_path_is_a_config_error() {
    let err = engine::validate_binary(Path::new("")).unwrap_err();
    assert!(matches!(err, VoiceError::Config(_)), "got {err:?}");
}

// ---- Engine end-to-end via run_local_engine (fake engine = current_exe) ----

/// Run `run_local_engine` with the test binary as the engine. The test
/// binary re-enters `fake_engine_entrypoint`, which echoes its argv; the
/// engine arguments are whatever `run_local_engine`/`engine_args` built.
async fn e2e_engine_argv(
    engine: LocalSttEngine,
    language: &str,
) -> (String, Vec<String>, PathBuf, PathBuf) {
    let model_dir = unique_test_dir("e2e");
    let wav = model_dir.join("utterance.wav");
    let config = LocalVoiceConfig {
        engine,
        binary_path: current_exe(),
        model_dir: model_dir.clone(),
        timeout_secs: 30,
        max_capture_secs: 60,
        threads: 6,
    };
    let out = engine::run_local_engine(&config, language, &wav)
        .await
        .expect("fake engine end-to-end run should succeed");
    let argv = decode_argv(&out);
    (out, argv, model_dir, wav)
}

/// Decode the fake engine's argv echo. Single-line arguments come back as
/// `ARGV=` lines; the multi-line faster-whisper `-c` script uses the
/// multiline-safe `ARGV_HEX=` (hex-encoded UTF-8) protocol.
fn decode_argv(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|line| {
            if let Some(hex) = line.strip_prefix("ARGV_HEX=") {
                Some(decode_hex(hex))
            } else {
                line.strip_prefix("ARGV=").map(str::to_owned)
            }
        })
        .collect()
}

fn decode_hex(hex: &str) -> String {
    let bytes: Vec<u8> = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).expect("hex must be ascii");
            u8::from_str_radix(pair, 16).expect("hex must be valid")
        })
        .collect();
    String::from_utf8(bytes).expect("argv hex must decode as UTF-8")
}

fn hex_encode(value: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(value.len() * 2);
    for byte in value.as_bytes() {
        write!(out, "{byte:02x}").unwrap();
    }
    out
}

/// Everything after the libtest `--` separator is the engine argv.
fn argv_after_separator(argv: &[String]) -> &[String] {
    let split = argv
        .iter()
        .rposition(|arg| arg == "--")
        .map(|index| index + 1)
        .unwrap_or(0);
    &argv[split..]
}

#[tokio::test]
async fn whisper_engine_end_to_end_argv() {
    let (_out, argv, model_dir, wav) = e2e_engine_argv(LocalSttEngine::WhisperCpp, "zh").await;
    let expected = vec![
        "-nt".to_string(),
        "-m".to_string(),
        model_dir
            .join(engine::WHISPER_MODEL_FILE)
            .display()
            .to_string(),
        "-f".to_string(),
        wav.display().to_string(),
        "-l".to_string(),
        "zh".to_string(),
    ];
    assert_eq!(
        argv_after_separator(&argv),
        expected.as_slice(),
        "whisper.cpp argv mismatch; full argv: {argv:?}"
    );
    std::fs::remove_dir_all(&model_dir).ok();
}

#[tokio::test]
async fn sensevoice_engine_end_to_end_argv() {
    let (_out, argv, model_dir, wav) = e2e_engine_argv(LocalSttEngine::SenseVoice, "en").await;
    let expected = vec![
        format!(
            "--sensevoice-model={}",
            model_dir.join(engine::SENSEVOICE_MODEL_FILE).display()
        ),
        format!(
            "--tokens={}",
            model_dir.join(engine::SENSEVOICE_TOKENS_FILE).display()
        ),
        wav.display().to_string(),
    ];
    let engine_argv = argv_after_separator(&argv);
    assert_eq!(
        engine_argv,
        expected.as_slice(),
        "sensevoice argv mismatch; full argv: {argv:?}"
    );
    assert!(
        !engine_argv.iter().any(|arg| arg == "-l"),
        "SenseVoice must not receive a language flag; argv: {argv:?}"
    );
    std::fs::remove_dir_all(&model_dir).ok();
}

/// faster-whisper runs `python -c <embedded script>`; the multi-line
/// script is echoed with the `ARGV_HEX=` protocol so the test can assert
/// the exact argv (including the clamped thread count) and the UTF-8
/// child environment.
#[tokio::test]
async fn faster_whisper_engine_end_to_end_argv_and_env() {
    let (out, argv, model_dir, wav) = e2e_engine_argv(LocalSttEngine::FasterWhisper, "zh").await;
    let expected = vec![
        "-c".to_string(),
        engine::FASTER_WHISPER_SCRIPT.to_string(),
        "--model-dir".to_string(),
        model_dir.display().to_string(),
        "--audio".to_string(),
        wav.display().to_string(),
        "--language".to_string(),
        "zh".to_string(),
        "--threads".to_string(),
        "6".to_string(),
    ];
    assert_eq!(
        argv_after_separator(&argv),
        expected.as_slice(),
        "faster-whisper argv mismatch; full argv: {argv:?}"
    );
    assert!(
        out.lines().any(|line| line == "ENV_PYTHONIOENCODING=utf-8"),
        "faster-whisper child must get PYTHONIOENCODING=utf-8; output: {out:?}"
    );
    assert!(
        out.lines().any(|line| line == "ENV_PYTHONUTF8=1"),
        "faster-whisper child must get PYTHONUTF8=1; output: {out:?}"
    );
    std::fs::remove_dir_all(&model_dir).ok();
}

/// `transcribe_local_file(..., None, ...)` must pass `--language auto` so
/// faster-whisper auto-detects the language (used by mobile voice messages).
#[tokio::test]
async fn transcribe_local_file_without_language_passes_auto() {
    let model_dir = unique_test_dir("auto");
    let audio = model_dir.join("clip.mp3");
    let config = LocalVoiceConfig {
        engine: LocalSttEngine::FasterWhisper,
        binary_path: current_exe(),
        model_dir: model_dir.clone(),
        timeout_secs: 30,
        max_capture_secs: 60,
        threads: 6,
    };
    let out = crate::stt::local::transcribe_local_file(&config, None, &audio)
        .await
        .expect("fake engine end-to-end run should succeed");
    let argv = decode_argv(&out);
    let expected = vec![
        "-c".to_string(),
        engine::FASTER_WHISPER_SCRIPT.to_string(),
        "--model-dir".to_string(),
        model_dir.display().to_string(),
        "--audio".to_string(),
        audio.display().to_string(),
        "--language".to_string(),
        "auto".to_string(),
        "--threads".to_string(),
        "6".to_string(),
    ];
    assert_eq!(
        argv_after_separator(&argv),
        expected.as_slice(),
        "auto-language argv mismatch; full argv: {argv:?}"
    );
    std::fs::remove_dir_all(&model_dir).ok();
}

// ---- Fake engine: current_exe() re-entry ----

const FAKE_TEST_NAME: &str = "fake_engine_entrypoint";
const FAKE_MODE_PREFIX: &str = "qidi-mode:";
const FAKE_TEXT_PREFIX: &str = "qidi-text:";

/// When this test binary is re-executed it acts as a fake engine. Two modes:
///
/// - the end-to-end tests run it through `run_local_engine`, so its argv
///   carries the engine's own arguments (`-nt` / `--sensevoice-model=…`);
///   it echoes every argument and exits;
/// - the low-level tests pass a `qidi-mode:` token to pick echo / fail /
///   hang behaviour.
///
/// In a normal test run it is a no-op.
#[test]
fn fake_engine_entrypoint() {
    let args: Vec<String> = std::env::args().collect();
    use std::io::Write;

    // End-to-end engine mode: `run_local_engine` invoked us with the
    // engine's argv. Echo it so the parent can assert on the exact args.
    // faster-whisper's `-c` script is multi-line, so that engine uses
    // the hex protocol; the other engines keep plain `ARGV=` lines.
    if args
        .iter()
        .any(|arg| arg == "-nt" || arg.starts_with("--sensevoice-model=") || arg == "-c")
    {
        let hex_protocol = args.iter().any(|arg| arg == "-c");
        for arg in &args {
            if hex_protocol {
                writeln!(std::io::stdout(), "ARGV_HEX={}", hex_encode(arg)).unwrap();
            } else {
                writeln!(std::io::stdout(), "ARGV={arg}").unwrap();
            }
        }
        if hex_protocol {
            for name in ["PYTHONIOENCODING", "PYTHONUTF8"] {
                let value = std::env::var(name).unwrap_or_else(|_| "<unset>".into());
                writeln!(std::io::stdout(), "ENV_{name}={value}").unwrap();
            }
        }
        let _ = std::io::stdout().flush();
        std::process::exit(0);
    }

    let Some(mode) = args
        .iter()
        .find_map(|arg| arg.strip_prefix(FAKE_MODE_PREFIX).map(str::to_owned))
    else {
        return;
    };
    match mode.as_str() {
        "echo" => {
            let text = args
                .iter()
                .find_map(|arg| arg.strip_prefix(FAKE_TEXT_PREFIX))
                .unwrap_or("hello local");
            for arg in &args {
                writeln!(std::io::stdout(), "ARGV={arg}").unwrap();
            }
            writeln!(std::io::stdout(), "{text}").unwrap();
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        }
        "fail" => {
            writeln!(std::io::stderr(), "fake engine failure").unwrap();
            let _ = std::io::stderr().flush();
            std::process::exit(3);
        }
        "hang" => {
            std::thread::sleep(Duration::from_secs(60));
            std::process::exit(0);
        }
        other => {
            writeln!(std::io::stderr(), "unknown fake mode {other}").unwrap();
            std::process::exit(2);
        }
    }
}

fn current_exe() -> PathBuf {
    std::env::current_exe().expect("current_exe")
}

/// Invoke the test binary as the fake engine: filters select only
/// `fake_engine_entrypoint`; `--nocapture` lets its prints reach stdout.
fn fake_args(mode: &str, text: Option<&str>, extra: &[&str]) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "--nocapture".into(),
        FAKE_TEST_NAME.into(),
        format!("{FAKE_MODE_PREFIX}{mode}").into(),
    ];
    if let Some(text) = text {
        args.push(format!("{FAKE_TEXT_PREFIX}{text}").into());
    }
    args.extend(extra.iter().map(OsString::from));
    args
}

#[tokio::test]
async fn fake_engine_stdout_becomes_final_text() {
    let out = engine::run_engine_process(
        &current_exe(),
        &fake_args("echo", Some("local transcript"), &[]),
        Duration::from_secs(30),
        &[],
    )
    .await
    .expect("fake engine should exit 0");
    assert!(
        out.trim_end().ends_with("local transcript"),
        "stdout must be returned as the transcript, got {out:?}"
    );
}

#[tokio::test]
async fn fake_engine_receives_arguments_literally_no_shell() {
    let marker = "semi;colon $HOME `echo x` & pipe|arg";
    let out = engine::run_engine_process(
        &current_exe(),
        &fake_args("echo", Some("ok"), &[marker]),
        Duration::from_secs(30),
        &[],
    )
    .await
    .expect("fake engine should exit 0");
    assert!(
        out.lines().any(|line| line == format!("ARGV={marker}")),
        "metacharacter argument must arrive as one literal argv entry, got {out:?}"
    );
}

#[tokio::test]
async fn fake_engine_nonzero_exit_is_an_error() {
    let err = engine::run_engine_process(
        &current_exe(),
        &fake_args("fail", None, &[]),
        Duration::from_secs(30),
        &[],
    )
    .await
    .expect_err("non-zero exit must fail");
    let message = err.to_string();
    assert!(message.contains("exited"), "got {message:?}");
    assert!(message.contains("fake engine failure"), "got {message:?}");
}

#[tokio::test]
async fn fake_engine_timeout_is_killed() {
    let start = std::time::Instant::now();
    let err = engine::run_engine_process(
        &current_exe(),
        &fake_args("hang", None, &[]),
        Duration::from_millis(500),
        &[],
    )
    .await
    .expect_err("hanging engine must time out");
    assert!(err.to_string().contains("timed out"), "got {err:?}");
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "timeout path must not wait for the engine"
    );
}

#[test]
fn missing_binary_is_rejected_before_spawn() {
    let config = crate::config::LocalVoiceConfig {
        binary_path: unique_test_dir("missing").join("does-not-exist.exe"),
        ..Default::default()
    };
    let err = engine::validate_engine_config(&config).unwrap_err();
    assert!(matches!(err, VoiceError::Config(_)), "got {err:?}");
}

/// `transcribe_local_wav` validates the language before touching the
/// engine, so an unsupported code is a config error, not a spawn attempt.
#[tokio::test]
async fn transcribe_local_wav_rejects_unsupported_language() {
    let config = LocalVoiceConfig::default();
    let err = crate::stt::local::transcribe_local_wav(&config, "ja", Path::new("in.wav"))
        .await
        .unwrap_err();
    assert!(matches!(err, VoiceError::Config(_)), "got {err:?}");
}
