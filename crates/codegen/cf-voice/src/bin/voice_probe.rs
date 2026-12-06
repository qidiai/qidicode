//! Standalone voice debug harness: mic → STT → transcript.
//!
//! ```bash
//! # remote xAI STT (needs XAI_API_KEY)
//! export XAI_API_KEY=...
//! cargo run -p cf-voice --bin voice-probe -- --seconds 5
//!
//! # local offline engine (no API key, no network)
//! cargo run -p cf-voice --bin voice-probe -- \
//!     --backend local --engine whisper-cpp \
//!     --binary ./whisper-cli --model-dir ./models --seconds 5
//! ```

use std::path::{Path, PathBuf};
use std::time::Duration;

use cf_voice::config::{LocalSttEngine, VoiceBackend};
use cf_voice::{
    StaticVoiceAuth, VoiceCommand, VoiceConfig, VoiceEvent, VoiceProbeOptions, format_probe_report,
    run_streaming_probe,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Standalone binary: install the process-level rustls provider (the pager
    // does this in its own main), or the first TLS/WSS connect panics with
    // "Could not automatically determine the process-level CryptoProvider".
    let _ = rustls::crypto::ring::default_provider().install_default();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,cf_voice=debug".into()),
        )
        .init();

    let args = parse_args(std::env::args().skip(1).collect())?;

    let (mut config, loaded_path) = load_config(args.config_path.as_deref());
    match &loaded_path {
        Some(path) => eprintln!("Voice probe: config={}", path.display()),
        None => eprintln!("Voice probe: config=<defaults; no config.toml found>"),
    }

    // `--mic-only` is a hardware check: it must work without XAI_API_KEY and
    // without any STT backend configuration.
    if args.mic_only {
        eprintln!(
            "Voice probe: mic-only {}s (sample_rate={})",
            args.seconds, config.sample_rate
        );
        #[cfg(feature = "audio")]
        {
            let (bytes, chunks) = cf_voice::run_mic_only_probe(config.sample_rate, args.seconds)?;
            println!("Mic-only OK: {bytes} bytes in {chunks} chunks");
            if bytes == 0 {
                println!("WARNING: no audio — grant mic access to the terminal");
            }
            return Ok(());
        }
        #[cfg(not(feature = "audio"))]
        anyhow::bail!("built without `audio` feature");
    }

    if let Some(backend) = args.backend {
        config.backend = backend;
    }
    if let Some(engine) = args.engine {
        config.local.engine = engine;
    }
    if let Some(binary) = args.binary {
        config.local.binary_path = binary;
    }
    if let Some(model_dir) = args.model_dir {
        config.local.model_dir = model_dir;
    }
    // For local, `--seconds` is the capture window; never let the cap clip it.
    config.local.max_capture_secs = config.local.max_capture_secs.max(u64::from(args.seconds));

    // `--wav-file` reuses the local engine over an existing recording; it has
    // no meaning for the remote WebSocket backend.
    if let Some(wav) = args.wav_file.as_deref() {
        if config.backend != VoiceBackend::Local {
            anyhow::bail!("--wav-file is only supported with --backend local");
        }
        eprintln!(
            "Voice probe: local WAV file {} (engine={:?}, language={})",
            wav.display(),
            config.local.engine,
            config.language
        );
        let text = cf_voice::stt::local::transcribe_local_wav(&config.local, &config.language, wav)
            .await?;
        println!("Transcript:\n  {text}");
        return Ok(());
    }

    match config.backend {
        VoiceBackend::Remote => run_remote_probe(config, args.seconds).await,
        VoiceBackend::Local => run_local_probe(config, args.seconds).await,
    }
}

async fn run_remote_probe(config: VoiceConfig, seconds: u32) -> anyhow::Result<()> {
    let auth = std::env::var("XAI_API_KEY")
        .ok()
        .and_then(StaticVoiceAuth::shared)
        .ok_or_else(|| {
            anyhow::anyhow!("set XAI_API_KEY (standalone probe has no login session)")
        })?;

    eprintln!(
        "Voice probe: listening {}s (sample_rate={})",
        seconds, config.sample_rate
    );
    eprintln!("Speak now...\n");

    let report = run_streaming_probe(VoiceProbeOptions {
        config,
        auth,
        capture_secs: seconds,
    })
    .await?;

    print!("{}", format_probe_report(&report));
    if report
        .transcript
        .as_ref()
        .is_none_or(|t| t.trim().is_empty())
    {
        std::process::exit(1);
    }
    Ok(())
}

async fn run_local_probe(config: VoiceConfig, seconds: u32) -> anyhow::Result<()> {
    use tokio::sync::mpsc;

    eprintln!(
        "Voice probe: local backend, capturing {}s (sample_rate={}, engine={:?}, binary={:?})",
        seconds, config.sample_rate, config.local.engine, config.local.binary_path
    );
    eprintln!("Speak now...\n");

    // Local mode never resolves a bearer; the pipeline API still needs a
    // provider, so hand it an inert placeholder.
    let auth = StaticVoiceAuth::shared("local-offline")
        .ok_or_else(|| anyhow::anyhow!("failed to build local placeholder auth"))?;
    let wait_budget = Duration::from_secs(
        u64::from(seconds)
            .saturating_add(config.local.timeout_secs)
            .saturating_add(15),
    );

    let (cmd_tx, cmd_rx) = mpsc::channel(4);
    let (event_tx, mut event_rx) = mpsc::channel(8);
    let pipeline = tokio::spawn(cf_voice::run_voice_pipeline(config, auth, cmd_rx, event_tx));

    cmd_tx.send(VoiceCommand::PttPress).await?;
    tokio::time::sleep(Duration::from_secs(u64::from(seconds))).await;
    cmd_tx.send(VoiceCommand::PttRelease).await?;

    let mut final_text: Option<String> = None;
    let mut error: Option<String> = None;
    loop {
        match tokio::time::timeout(wait_budget, event_rx.recv()).await {
            Ok(Some(VoiceEvent::UtteranceFinal { text })) => {
                final_text = Some(text);
                break;
            }
            Ok(Some(VoiceEvent::Error { message })) => {
                error = Some(message);
                break;
            }
            Ok(Some(_)) => continue,
            Ok(None) => break,
            Err(_) => {
                error = Some(format!("timed out after {}s", wait_budget.as_secs()));
                break;
            }
        }
    }

    let _ = cmd_tx.send(VoiceCommand::Shutdown).await;
    let _ = pipeline.await;

    match (final_text, error) {
        (Some(text), _) => {
            println!("Transcript:\n  {text}");
            Ok(())
        }
        (None, Some(message)) => anyhow::bail!("local STT failed: {message}"),
        (None, None) => anyhow::bail!("local STT produced no result"),
    }
}

struct Args {
    seconds: u32,
    config_path: Option<PathBuf>,
    mic_only: bool,
    backend: Option<VoiceBackend>,
    engine: Option<LocalSttEngine>,
    binary: Option<PathBuf>,
    model_dir: Option<PathBuf>,
    wav_file: Option<PathBuf>,
}

fn parse_args(argv: Vec<String>) -> anyhow::Result<Args> {
    let mut out = Args {
        seconds: 5,
        config_path: None,
        mic_only: false,
        backend: None,
        engine: None,
        binary: None,
        model_dir: None,
        wav_file: None,
    };
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--seconds" | "-s" => {
                i += 1;
                if i < argv.len() {
                    out.seconds = argv[i].parse().unwrap_or(5);
                }
            }
            "--config" => {
                i += 1;
                if i < argv.len() {
                    out.config_path = Some(PathBuf::from(&argv[i]));
                }
            }
            "--backend" => {
                i += 1;
                let value = argv.get(i).map(String::as_str).unwrap_or_default();
                out.backend = Some(match value.to_ascii_lowercase().as_str() {
                    "remote" => VoiceBackend::Remote,
                    "local" => VoiceBackend::Local,
                    other => {
                        anyhow::bail!("--backend must be `remote` or `local` (got {other:?})")
                    }
                });
            }
            "--engine" => {
                i += 1;
                let value = argv.get(i).map(String::as_str).unwrap_or_default();
                out.engine = Some(match value.to_ascii_lowercase().as_str() {
                    "sensevoice" => LocalSttEngine::SenseVoice,
                    "whisper-cpp" => LocalSttEngine::WhisperCpp,
                    "faster-whisper" => LocalSttEngine::FasterWhisper,
                    other => anyhow::bail!(
                        "--engine must be `sensevoice`, `whisper-cpp`, or `faster-whisper` \
                         (got {other:?})"
                    ),
                });
            }
            "--binary" => {
                i += 1;
                if i < argv.len() {
                    out.binary = Some(PathBuf::from(&argv[i]));
                }
            }
            "--model-dir" => {
                i += 1;
                if i < argv.len() {
                    out.model_dir = Some(PathBuf::from(&argv[i]));
                }
            }
            "--wav-file" => {
                i += 1;
                if i < argv.len() {
                    out.wav_file = Some(PathBuf::from(&argv[i]));
                }
            }
            "--mic-only" => out.mic_only = true,
            "--help" | "-h" => {
                print_help();
                std::process::exit(0);
            }
            other if !other.starts_with('-') => {}
            other => eprintln!("unknown arg: {other}"),
        }
        i += 1;
    }
    Ok(out)
}

/// Windows-safe home directory: `USERPROFILE` first (Git Bash's `HOME` may be a
/// POSIX path like `/c/Users/...` that `std::fs` cannot resolve), then `HOME`.
fn user_home() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(profile));
        }
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn read_config_table(path: &Path) -> Option<toml::Table> {
    let raw = std::fs::read_to_string(path).ok()?;
    toml::from_str::<toml::Table>(&raw).ok()
}

/// Load `[voice]` from the first readable config, returning the path actually
/// used (`None` when falling back to defaults).
fn load_config(explicit: Option<&Path>) -> (VoiceConfig, Option<PathBuf>) {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(path) = explicit {
        candidates.push(path.to_path_buf());
    }
    if let Some(home) = std::env::var_os("QIDI_HOME").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(home).join("config.toml"));
    }
    if let Some(home) = user_home() {
        candidates.push(home.join(".qidi").join("config.toml"));
    }

    for path in candidates {
        if let Some(table) = read_config_table(&path) {
            return (VoiceConfig::from_config_table(&table), Some(path));
        }
    }
    (VoiceConfig::default(), None)
}

fn print_help() {
    eprintln!(
        r#"voice-probe — debug mic + STT outside the pager

Usage:
  voice-probe [--seconds 5] [--mic-only] [--config PATH]
  voice-probe --backend local --engine sensevoice|whisper-cpp|faster-whisper \
              --binary PATH --model-dir PATH [--seconds 5]
  voice-probe --backend local --engine faster-whisper \
              --binary <python.exe> --model-dir PATH --wav-file PATH
  voice-probe --backend remote [--seconds 5]

Options:
  --seconds N       capture window in seconds (default 5)
  --mic-only        record the mic only (no STT); does not need XAI_API_KEY
  --backend NAME    remote (default) | local
  --engine NAME     sensevoice (default) | whisper-cpp | faster-whisper
  --binary PATH     local engine executable (faster-whisper: python.exe)
  --model-dir PATH  directory holding the engine model files
  --wav-file PATH   transcribe an existing WAV (local backend only; no mic)
  --config PATH     read [voice] from PATH instead of the default location

Environment:
  XAI_API_KEY     required for the remote backend (not for --mic-only/local)
  QIDI_HOME       config dir override (reads $QIDI_HOME/config.toml)
  RUST_LOG        optional (default info,cf_voice=debug)

Reads [voice] from ~/.qidi/config.toml unless --config PATH is set.
"#
    );
}
