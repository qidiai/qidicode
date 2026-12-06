//! Voice pipeline: mic → streaming STT → pager events.
//!
//! The pager drives capture with press/release commands. They back both a
//! toggle (`/voice`, `Ctrl+Shift+M`) and true push-to-talk (F12 hold) — hence
//! the `Ptt*` names — so a press may be followed by a release after a long hold
//! or, for a toggle, a later stop.

#[cfg(feature = "audio")]
use std::collections::VecDeque;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::auth::SharedVoiceAuth;
use crate::config::{VoiceBackend, VoiceConfig};
use crate::error::VoiceError;
use crate::event::VoiceEvent;
#[cfg(feature = "audio")]
use crate::stt::{StreamingSttEvent, StreamingSttSession};

/// Commands from the pager event loop (toggle start/stop, or F12 push-to-talk).
#[derive(Debug)]
pub enum VoiceCommand {
    /// Begin streaming audio to STT (mic open until [`VoiceCommand::PttRelease`]).
    PttPress,
    /// End the current capture session (`audio.done`, release mic).
    PttRelease,
    /// Tear down the pipeline task.
    Shutdown,
}

/// A live capture session: `finish_tx` tells the reader to end the utterance;
/// aborting `reader` tears the whole session down (mic + backend).
pub(crate) struct ActivePtt {
    pub(crate) finish_tx: mpsc::Sender<()>,
    pub(crate) reader: JoinHandle<()>,
}

/// Run until [`VoiceCommand::Shutdown`].
pub async fn run_voice_pipeline(
    config: VoiceConfig,
    auth: SharedVoiceAuth,
    mut cmd_rx: mpsc::Receiver<VoiceCommand>,
    event_tx: mpsc::Sender<VoiceEvent>,
) {
    // Local backend: sweep stale temp WAVs once per pipeline start (not per
    // push-to-talk press), so a crashed prior session cannot leave files behind
    // without adding a directory scan to the recording hot path.
    if config.backend == VoiceBackend::Local {
        crate::stt::local::sweep_stale_wavs_at_startup();
    }

    let mut active: Option<ActivePtt> = None;

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            VoiceCommand::Shutdown => break,
            VoiceCommand::PttPress => {
                // Supersede any prior session — including one still draining its
                // trailing final after a `PttRelease` — rather than ignoring the
                // press. A rapid stop→start would otherwise be dropped here while
                // the pager already flipped to "listening", leaving a dead mic
                // behind a recording UI and letting the old session's final land
                // on the new target. Aborting drops the old reader's capture +
                // STT session, releasing the mic and socket at once. (The pager
                // always sends a `PttRelease` between presses, so an `active`
                // session here is one that's stopping, never a live duplicate.)
                // We don't join the old reader, so its stream may still be
                // releasing as the new one opens — a brief overlap cpal handles.
                if let Some(prev) = active.take() {
                    prev.reader.abort();
                }

                // Connect + device-open take hundreds of ms. Race them against
                // the next command so a release/stop (or shutdown) arriving
                // mid-connect cancels the start — otherwise a quick tap-and-
                // release would open a hot mic and append a spurious final after
                // the user already let go. `biased` polls the start first so a
                // just-completed session is always kept (dropping it would leak
                // its reader). Dropping an unfinished start cancels the connect;
                // the concurrent mic-open still completes but its handle is then
                // dropped, releasing the device right away.
                tokio::select! {
                    biased;
                    session = open_session(&config, &auth, &event_tx) => {
                        active = session;
                    }
                    next = cmd_rx.recv() => match next {
                        // Released before capture was ready → cancel the start.
                        Some(VoiceCommand::PttRelease) => {}
                        Some(VoiceCommand::Shutdown) | None => break,
                        // Unreachable per the release-between-presses contract;
                        // start fresh defensively.
                        Some(VoiceCommand::PttPress) => {
                            active = open_session(&config, &auth, &event_tx).await;
                        }
                    },
                }
            }
            VoiceCommand::PttRelease => {
                let Some(session) = active.as_ref() else {
                    continue;
                };
                // The reader task owns the capture handle; signalling it lets the
                // reader stop the mic and send `audio.done` in a single place,
                // matching the silence-guard teardown below.
                let _ = session.finish_tx.send(()).await;
            }
        }
    }

    if let Some(session) = active {
        session.reader.abort();
    }
}

/// Open a capture session for the configured backend, emitting a
/// `VoiceEvent::Error` (and returning `None`) on failure. Extracted so the
/// `PttPress` start can be raced against an incoming release in `select!` and
/// reused for the defensive restart path.
///
/// Backend dispatch lives here: the local path never touches `auth` (no bearer,
/// no WebSocket); the remote path is unchanged.
async fn open_session(
    config: &VoiceConfig,
    auth: &SharedVoiceAuth,
    event_tx: &mpsc::Sender<VoiceEvent>,
) -> Option<ActivePtt> {
    // Fail closed: a `[voice]` table that failed to parse disables voice. The
    // pager already gates voice off in that case; this is the last line of
    // defence, and it guarantees no backend — the remote upload path in
    // particular — starts from a config the user never successfully specified.
    if let Some(error) = config.config_error.as_deref() {
        let _ = event_tx
            .send(VoiceEvent::Error {
                message: format!("voice disabled: {error}"),
            })
            .await;
        return None;
    }
    let started = match config.backend {
        VoiceBackend::Local => {
            crate::stt::local::start_local_capture_session(config, event_tx).await
        }
        VoiceBackend::Remote => start_capture_session(config, auth, event_tx).await,
    };
    match started {
        Ok(session) => Some(session),
        Err(e) => {
            let _ = event_tx
                .send(VoiceEvent::Error {
                    message: e.to_string(),
                })
                .await;
            None
        }
    }
}

#[cfg(not(feature = "audio"))]
async fn start_capture_session(
    _config: &VoiceConfig,
    _auth: &SharedVoiceAuth,
    _event_tx: &mpsc::Sender<VoiceEvent>,
) -> Result<ActivePtt, VoiceError> {
    Err(VoiceError::Config(
        "voice audio capture disabled (build without `audio` feature)".into(),
    ))
}

/// Hard cap on the pre-connect PCM backlog (memory safety). Sized far above any
/// real connect — the STT connect timeout aborts long before this is reached, so
/// in practice it never drops; it only bounds a pathological hang.
#[cfg(feature = "audio")]
const BACKLOG_MAX_CHUNKS: usize = 1024;

/// Bridge mic PCM into the STT socket across the connect handshake.
///
/// Until `audio_tx_rx` yields the live STT sender, captured chunks accumulate in
/// a bounded backlog (so the mic never backpressures while the socket connects);
/// once it arrives the backlog is flushed in order and capture streams live.
/// Holding the sender also defers the writer's `audio.done` until the backlog is
/// drained on teardown. Returns when the mic stops (`mic_rx` closed), the socket
/// goes away (`audio_tx` closed), or connect fails (`audio_tx_rx` dropped).
#[cfg(feature = "audio")]
async fn forward_pcm(
    mut mic_rx: mpsc::Receiver<Vec<u8>>,
    mut audio_tx_rx: tokio::sync::oneshot::Receiver<mpsc::Sender<Vec<u8>>>,
) {
    let mut backlog: VecDeque<Vec<u8>> = VecDeque::new();
    let audio_tx = loop {
        tokio::select! {
            chunk = mic_rx.recv() => match chunk {
                // A normal connect stays well under the cap, so the lead-in is
                // kept intact; only a pathologically slow connect (which the
                // connect timeout aborts anyway) drops its oldest chunks rather
                // than letting the buffer grow unbounded.
                Some(c) => {
                    if backlog.len() == BACKLOG_MAX_CHUNKS {
                        backlog.pop_front();
                    }
                    backlog.push_back(c);
                }
                None => return, // mic stopped before the socket was ready
            },
            tx = &mut audio_tx_rx => match tx {
                Ok(tx) => break tx,
                Err(_) => return, // connect failed → sender dropped
            },
        }
    };
    for chunk in backlog {
        if audio_tx.send(chunk).await.is_err() {
            return;
        }
    }
    while let Some(chunk) = mic_rx.recv().await {
        if audio_tx.send(chunk).await.is_err() {
            break;
        }
    }
}

/// Per-session streaming-transcript state for the reader loop.
///
/// Two responsibilities:
///
/// - stitch locked chunk finals (`is_final && !speech_final` deltas) into the
///   live preview so a long pauseless utterance keeps accumulating on screen
///   instead of resetting to the latest ~3s chunk;
/// - remember that a final was already committed to the pager in this session.
///   The server can report the end of a turn twice — a `speech_final` partial
///   (a clean one-pass re-transcription) followed by `transcript.done` carrying
///   the same sentence — and without the marker the pager submits the prompt
///   text twice.
#[cfg(feature = "audio")]
#[derive(Debug, Default)]
struct SessionTranscript {
    /// Locked `is_final && !speech_final` deltas, stitched for the preview.
    locked_prefix: String,
    /// A `UtteranceFinal` was already emitted for this session.
    final_committed: bool,
}

#[cfg(feature = "audio")]
impl SessionTranscript {
    /// Map one streaming event to the pager event it should produce.
    ///
    /// `None` means "emit nothing": empty text, or a `transcript.done` after
    /// this session already committed a final (it duplicates that sentence).
    fn on_event(&mut self, event: StreamingSttEvent) -> Option<VoiceEvent> {
        match event {
            StreamingSttEvent::Partial(p) => {
                let text = p.text.trim();
                if text.is_empty() {
                    return None;
                }
                if p.speech_final {
                    self.locked_prefix.clear();
                    self.final_committed = true;
                    Some(VoiceEvent::UtteranceFinal { text: p.text })
                } else if p.is_final {
                    // Lock this chunk's delta into the running preview.
                    if !self.locked_prefix.is_empty() {
                        self.locked_prefix.push(' ');
                    }
                    self.locked_prefix.push_str(text);
                    Some(VoiceEvent::InterimTranscript {
                        text: self.locked_prefix.clone(),
                    })
                } else if self.locked_prefix.is_empty() {
                    Some(VoiceEvent::InterimTranscript {
                        text: text.to_owned(),
                    })
                } else {
                    Some(VoiceEvent::InterimTranscript {
                        text: format!("{} {text}", self.locked_prefix),
                    })
                }
            }
            StreamingSttEvent::Done { text } => {
                self.locked_prefix.clear();
                if text.trim().is_empty() {
                    return None;
                }
                if self.final_committed {
                    // `speech_final` already submitted this turn; `done` is the
                    // same sentence again, so emitting it would double-submit.
                    return None;
                }
                self.final_committed = true;
                Some(VoiceEvent::UtteranceFinal { text })
            }
            StreamingSttEvent::Ready | StreamingSttEvent::Error { .. } => None,
        }
    }
}

#[cfg(feature = "audio")]
async fn start_capture_session(
    config: &VoiceConfig,
    auth: &SharedVoiceAuth,
    event_tx: &mpsc::Sender<VoiceEvent>,
) -> Result<ActivePtt, VoiceError> {
    // Open the mic concurrently with the bearer + connect handshake (TLS +
    // WebSocket + `transcript.created`). Both legs take hundreds of ms and used
    // to run in series before any capture, clipping the first word of a hold.
    let (mic_tx, mic_rx) = mpsc::channel::<Vec<u8>>(64);
    let sample_rate = config.sample_rate;
    // `spawn_pcm_capture` blocks until the device opens; keep it off the runtime.
    let capture_task =
        tokio::task::spawn_blocking(move || crate::audio::spawn_pcm_capture(sample_rate, mic_tx));

    // Start draining the mic *now* — before connect resolves — so the capture
    // chain never backpressures (and cpal never drops chunks) while the socket
    // comes up. `forward_pcm` buffers until the STT sender arrives, then flushes
    // and streams live.
    let (audio_tx_tx, audio_tx_rx) = tokio::sync::oneshot::channel::<mpsc::Sender<Vec<u8>>>();
    tokio::spawn(forward_pcm(mic_rx, audio_tx_rx));

    let connect = async {
        let bearer = crate::auth::require_bearer(auth).await?;
        StreamingSttSession::connect(config, &bearer).await
    };
    let (connect_res, capture_res) = tokio::join!(connect, capture_task);

    // Resolve the mic first so a device/permission failure wins over a socket
    // error; the `?` on `connect_res` then drops `capture`, releasing the mic.
    let capture = match capture_res {
        Ok(Ok(handle)) => handle,
        Ok(Err(e)) => return Err(e),
        Err(join_err) => {
            return Err(VoiceError::Config(format!(
                "voice capture task failed: {join_err}"
            )));
        }
    };
    let mut stt = connect_res?;

    // Hand the live sender to the forwarder; it flushes the backlog then streams.
    let audio_tx = stt
        .audio_sender()
        .ok_or_else(|| VoiceError::Stt("STT audio sender unavailable".into()))?;
    let _ = audio_tx_tx.send(audio_tx);

    let (finish_tx, mut finish_rx) = mpsc::channel::<()>(1);

    let mut capture = Some(capture);
    let out = event_tx.clone();
    let reader = tokio::spawn(async move {
        // Stop the mic (releasing the device and dropping the capture thread's
        // clone of the audio sender) before signalling end-of-utterance, so no
        // stray PCM is queued after `audio.done`. Idempotent via `Option::take`.
        let stop_capture = |capture: &mut Option<crate::audio::CaptureHandle>| {
            if let Some(handle) = capture.take() {
                handle.stop();
            }
        };
        // Surface a hint if nothing is transcribed within the first 10s of a
        // session — the usual sign of a denied mic permission, a muted mic, or
        // the wrong input device (on macOS a "healthy" stream still delivers
        // silence until access is granted). The check applies only before the
        // first transcript: once the user starts talking, pauses can be as long
        // as they like.
        let silence_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut silence_check = true;
        // Chunk-final (`is_final && !speech_final`) text is locked: the server
        // sends it as a delta of the turn. Stitch those deltas into the live
        // preview so a long pauseless utterance keeps accumulating on screen
        // instead of resetting to the latest ~3s chunk. The committed prompt
        // text never comes from here — only from `speech_final`, which the
        // server produces as a clean one-pass re-transcription of the whole
        // turn (better than stitched deltas). Reset on each `speech_final`.
        // `SessionTranscript` also remembers that a final was committed, so the
        // trailing `transcript.done` backstop cannot submit the same sentence.
        let mut transcript = SessionTranscript::default();
        loop {
            tokio::select! {
                msg = finish_rx.recv() => {
                    if msg.is_some() {
                        // User ended the turn; stop watching for initial silence.
                        silence_check = false;
                        stop_capture(&mut capture);
                        stt.finish_audio();
                    } else {
                        return;
                    }
                }
                _ = tokio::time::sleep_until(silence_deadline), if silence_check => {
                    // Give up on this turn: stop the mic and flush `audio.done`
                    // so the session tears down instead of streaming silence
                    // until the pager sends stop (toggle off).
                    stop_capture(&mut capture);
                    stt.finish_audio();
                    let _ = out
                        .send(VoiceEvent::Error {
                            message: "no audio detected in 10s: check that your \
                                      terminal has microphone permission"
                                .into(),
                        })
                        .await;
                    return;
                }
                ev = stt.recv() => {
                    let event = match ev {
                        Some(StreamingSttEvent::Error { message }) => {
                            let _ = out.send(VoiceEvent::Error { message }).await;
                            return;
                        }
                        Some(StreamingSttEvent::Ready) | None => return,
                        Some(other) => other,
                    };
                    // `None` = nothing to emit (empty text, or a `done` that
                    // duplicates a final this session already committed).
                    if let Some(event) = transcript.on_event(event) {
                        // Real speech arrived: disarm the initial-silence guard.
                        silence_check = false;
                        // Receiver gone (pager dropped the channel): tear down.
                        if out.send(event).await.is_err() {
                            return;
                        }
                    }
                }
            }
        }
    });

    Ok(ActivePtt { finish_tx, reader })
}

#[cfg(all(test, feature = "audio"))]
mod tests {
    use super::*;
    use crate::stt::SttTranscriptPartial;

    fn partial(text: &str, is_final: bool, speech_final: bool) -> StreamingSttEvent {
        StreamingSttEvent::Partial(SttTranscriptPartial {
            text: text.into(),
            is_final,
            speech_final,
        })
    }

    /// The server ends a turn twice: `speech_final` (the committed text) and
    /// then `transcript.done` with the same sentence. Only the first may reach
    /// the pager — otherwise the same utterance is submitted twice.
    #[test]
    fn same_text_speech_final_then_done_is_emitted_once() {
        let mut transcript = SessionTranscript::default();
        assert_eq!(
            transcript.on_event(partial("hello world", true, true)),
            Some(VoiceEvent::UtteranceFinal {
                text: "hello world".into()
            })
        );
        assert_eq!(
            transcript.on_event(StreamingSttEvent::Done {
                text: "hello world".into()
            }),
            None,
            "transcript.done must not resubmit the committed final"
        );
    }

    /// `done` is still the backstop when no `speech_final` arrived.
    #[test]
    fn done_without_speech_final_is_the_backstop() {
        let mut transcript = SessionTranscript::default();
        assert_eq!(
            transcript.on_event(StreamingSttEvent::Done {
                text: " only done ".into()
            }),
            Some(VoiceEvent::UtteranceFinal {
                text: " only done ".into()
            })
        );
    }

    /// Two turns in one session both commit: the marker only suppresses the
    /// duplicate `done`, it must not swallow a later `speech_final`.
    #[test]
    fn two_speech_finals_both_commit() {
        let mut transcript = SessionTranscript::default();
        assert!(transcript.on_event(partial("one", true, true)).is_some());
        assert!(transcript.on_event(partial("two", true, true)).is_some());
    }

    /// Empty text emits nothing and does not mark the session as committed.
    #[test]
    fn empty_done_emits_nothing_and_keeps_the_backstop_armed() {
        let mut transcript = SessionTranscript::default();
        assert_eq!(
            transcript.on_event(StreamingSttEvent::Done { text: "   ".into() }),
            None
        );
        assert_eq!(
            transcript.on_event(StreamingSttEvent::Done { text: "hi".into() }),
            Some(VoiceEvent::UtteranceFinal { text: "hi".into() }),
            "an empty done must not consume the backstop"
        );
    }

    /// Interim stitching is unchanged: locked chunk finals (`is_final &&
    /// !speech_final`) accumulate, a plain partial appends to the locked
    /// preview, and `speech_final` resets it.
    #[test]
    fn interim_preview_still_stitches_locked_chunk_finals() {
        let mut transcript = SessionTranscript::default();
        assert_eq!(
            transcript.on_event(partial("hel", false, false)),
            Some(VoiceEvent::InterimTranscript { text: "hel".into() })
        );
        assert_eq!(
            transcript.on_event(partial("hello", true, false)),
            Some(VoiceEvent::InterimTranscript {
                text: "hello".into()
            })
        );
        assert_eq!(
            transcript.on_event(partial("there", true, false)),
            Some(VoiceEvent::InterimTranscript {
                text: "hello there".into()
            })
        );
        assert_eq!(
            transcript.on_event(partial("frien", false, false)),
            Some(VoiceEvent::InterimTranscript {
                text: "hello there frien".into()
            })
        );
        assert_eq!(
            transcript.on_event(partial("hello there friend", true, true)),
            Some(VoiceEvent::UtteranceFinal {
                text: "hello there friend".into()
            })
        );
        assert_eq!(
            transcript.on_event(partial("next", false, false)),
            Some(VoiceEvent::InterimTranscript {
                text: "next".into()
            }),
            "speech_final must reset the locked prefix"
        );
    }

    /// Chunks captured before the STT sender arrives are flushed (in order)
    /// ahead of the live stream, with nothing reordered or dropped across the
    /// handoff.
    #[tokio::test]
    async fn forward_pcm_delivers_buffered_then_live_in_order() {
        let (mic_tx, mic_rx) = mpsc::channel::<Vec<u8>>(8);
        let (tx_tx, tx_rx) = tokio::sync::oneshot::channel();
        let (audio_tx, mut audio_rx) = mpsc::channel::<Vec<u8>>(8);
        let task = tokio::spawn(forward_pcm(mic_rx, tx_rx));

        // Buffered before the live sender is handed over, then flushed once it
        // arrives. (Keep `mic_tx` open across the handoff: a mic that closes
        // before the socket is ready means "abandoned", and discards the
        // backlog — see the separate test.)
        mic_tx.send(vec![1]).await.unwrap();
        mic_tx.send(vec![2]).await.unwrap();
        tx_tx.send(audio_tx).unwrap();
        assert_eq!(audio_rx.recv().await, Some(vec![1]));
        assert_eq!(audio_rx.recv().await, Some(vec![2]));

        // Streamed live afterward, still in order.
        mic_tx.send(vec![3]).await.unwrap();
        assert_eq!(audio_rx.recv().await, Some(vec![3]));

        drop(mic_tx);
        assert_eq!(audio_rx.recv().await, None, "ends when the mic closes");
        task.await.unwrap();
    }

    /// Mic stops before the socket is ready → the forwarder exits cleanly.
    #[tokio::test]
    async fn forward_pcm_returns_when_mic_closes_before_connect() {
        let (mic_tx, mic_rx) = mpsc::channel::<Vec<u8>>(8);
        let (_tx_tx, tx_rx) = tokio::sync::oneshot::channel::<mpsc::Sender<Vec<u8>>>();
        let task = tokio::spawn(forward_pcm(mic_rx, tx_rx));
        drop(mic_tx);
        task.await.unwrap();
    }

    /// Connect fails (oneshot sender dropped without a value) → forwarder exits
    /// and the buffered audio is discarded.
    #[tokio::test]
    async fn forward_pcm_returns_when_connect_fails() {
        let (mic_tx, mic_rx) = mpsc::channel::<Vec<u8>>(8);
        let (tx_tx, tx_rx) = tokio::sync::oneshot::channel::<mpsc::Sender<Vec<u8>>>();
        let task = tokio::spawn(forward_pcm(mic_rx, tx_rx));
        mic_tx.send(vec![1]).await.unwrap();
        drop(tx_tx);
        task.await.unwrap();
    }
}

/// Backend dispatch tests. These do not gate on the `audio` feature: the local
/// failure paths exercised here (unsupported language / capture disabled) are
/// decided before any device is opened.
#[cfg(test)]
mod backend_dispatch_tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use tokio::sync::mpsc;

    use super::*;
    use crate::auth::{SharedVoiceAuth, VoiceAuthProvider};
    use crate::config::VoiceBackend;

    /// Auth provider that records every `bearer()` resolution.
    #[derive(Debug, Default)]
    struct CountingAuth {
        calls: Arc<AtomicUsize>,
    }

    impl VoiceAuthProvider for CountingAuth {
        fn bearer(&self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(None))
        }
    }

    /// Local mode must never resolve a remote bearer, even on the error path.
    /// `language = "auto"` is rejected by the local canonicalizer before the mic
    /// opens, so no audio device is touched here.
    #[tokio::test]
    async fn local_backend_never_resolves_bearer() {
        let calls = Arc::new(AtomicUsize::new(0));
        let auth: SharedVoiceAuth = Arc::new(CountingAuth {
            calls: Arc::clone(&calls),
        });
        let config = VoiceConfig {
            backend: VoiceBackend::Local,
            language: "auto".into(),
            ..VoiceConfig::default()
        };
        let (cmd_tx, cmd_rx) = mpsc::channel(4);
        let (event_tx, mut event_rx) = mpsc::channel(8);
        let pipeline = tokio::spawn(run_voice_pipeline(config, auth, cmd_rx, event_tx));

        cmd_tx.send(VoiceCommand::PttPress).await.unwrap();
        let event = tokio::time::timeout(Duration::from_secs(10), event_rx.recv())
            .await
            .expect("local pipeline should report a config error promptly")
            .expect("event channel must stay open");
        assert!(
            matches!(event, VoiceEvent::Error { .. }),
            "expected VoiceEvent::Error, got {event:?}"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "local backend must not call bearer()"
        );

        let _ = cmd_tx.send(VoiceCommand::Shutdown).await;
        let _ = pipeline.await;
    }

    /// Local default (backend Local, remote defaults otherwise) dispatches away
    /// from the remote session opener: with an empty local binary it fails with
    /// a configuration error rather than an auth/socket error, and still never
    /// resolves a bearer.
    #[tokio::test]
    async fn local_backend_without_binary_does_not_touch_auth() {
        let calls = Arc::new(AtomicUsize::new(0));
        let auth: SharedVoiceAuth = Arc::new(CountingAuth {
            calls: Arc::clone(&calls),
        });
        let config = VoiceConfig {
            backend: VoiceBackend::Local,
            ..VoiceConfig::default()
        };
        let (cmd_tx, cmd_rx) = mpsc::channel(4);
        let (event_tx, mut event_rx) = mpsc::channel(8);
        let pipeline = tokio::spawn(run_voice_pipeline(config, auth, cmd_rx, event_tx));

        cmd_tx.send(VoiceCommand::PttPress).await.unwrap();
        let event = tokio::time::timeout(Duration::from_secs(10), event_rx.recv())
            .await
            .expect("local pipeline should report a config error promptly")
            .expect("event channel must stay open");
        match event {
            VoiceEvent::Error { message } => assert!(
                message.contains("binary_path") || message.contains("audio capture disabled"),
                "unexpected local error: {message}"
            ),
            other => panic!("expected VoiceEvent::Error, got {other:?}"),
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let _ = cmd_tx.send(VoiceCommand::Shutdown).await;
        let _ = pipeline.await;
    }

    /// A config whose `[voice]` table failed to parse is inert: the pipeline
    /// reports the error and opens no backend at all — not even the local one
    /// it is pinned to.
    #[tokio::test]
    async fn unusable_config_never_opens_a_backend() {
        let calls = Arc::new(AtomicUsize::new(0));
        let auth: SharedVoiceAuth = Arc::new(CountingAuth {
            calls: Arc::clone(&calls),
        });
        let config = VoiceConfig::disabled_by_config_error("invalid [voice] config (test)");
        let (cmd_tx, cmd_rx) = mpsc::channel(4);
        let (event_tx, mut event_rx) = mpsc::channel(8);
        let pipeline = tokio::spawn(run_voice_pipeline(config, auth, cmd_rx, event_tx));

        cmd_tx.send(VoiceCommand::PttPress).await.unwrap();
        let event = tokio::time::timeout(Duration::from_secs(10), event_rx.recv())
            .await
            .expect("unusable config must report promptly")
            .expect("event channel must stay open");
        match event {
            VoiceEvent::Error { message } => assert!(
                message.contains("voice disabled") && message.contains("[voice]"),
                "unexpected error: {message}"
            ),
            other => panic!("expected VoiceEvent::Error, got {other:?}"),
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let _ = cmd_tx.send(VoiceCommand::Shutdown).await;
        let _ = pipeline.await;
    }

    /// Defence in depth for the upload path: even a config that still says
    /// `backend = Remote` must not resolve auth or connect while it is marked
    /// unusable (`config_error` set).
    #[tokio::test]
    async fn poisoned_remote_config_never_connects() {
        let calls = Arc::new(AtomicUsize::new(0));
        let auth: SharedVoiceAuth = Arc::new(CountingAuth {
            calls: Arc::clone(&calls),
        });
        let config = VoiceConfig {
            backend: VoiceBackend::Remote,
            config_error: Some("invalid [voice] config (test)".into()),
            ..VoiceConfig::default()
        };
        let (cmd_tx, cmd_rx) = mpsc::channel(4);
        let (event_tx, mut event_rx) = mpsc::channel(8);
        let pipeline = tokio::spawn(run_voice_pipeline(config, auth, cmd_rx, event_tx));

        cmd_tx.send(VoiceCommand::PttPress).await.unwrap();
        let event = tokio::time::timeout(Duration::from_secs(10), event_rx.recv())
            .await
            .expect("poisoned remote config must report promptly")
            .expect("event channel must stay open");
        assert!(
            matches!(event, VoiceEvent::Error { .. }),
            "expected VoiceEvent::Error, got {event:?}"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "a poisoned config must never upload audio to the remote backend"
        );

        let _ = cmd_tx.send(VoiceCommand::Shutdown).await;
        let _ = pipeline.await;
    }
}
