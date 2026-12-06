//! Tests for voice mode enable, toggle, and stop dispatchers.

use super::*;

/// Plan mode must not gate voice: typing `/voice` + Enter through the real
/// input path (prompt keys → slash registry → dispatch) starts recording
/// with `plan_mode_active` set, exactly like normal mode.
#[test]
fn voice_slash_submit_starts_recording_in_plan_mode() {
    use crate::app::app_view::InputOutcome;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    app.voice_cmd_tx = Some(tx);
    // Production reveal path: flips the flag AND the per-surface `/voice`
    // registry visibility together.
    app.apply_voice_mode_enabled(true);
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    agent.plan_mode_active = true;
    agent.set_active_pane(crate::views::agent::ActivePane::Prompt, false);

    for ch in "/voice".chars() {
        app.handle_input(&Event::Key(KeyEvent::new(
            KeyCode::Char(ch),
            KeyModifiers::NONE,
        )));
    }
    let out = app.handle_input(&Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    let InputOutcome::Action(action) = out else {
        panic!("Enter on /voice must produce a submit action, got {out:?}");
    };
    dispatch(action, &mut app);
    assert!(
        app.voice_listening(),
        "typed /voice + Enter must start recording in plan mode"
    );
}

#[test]
fn voice_on_welcome_noop_when_startup_gated() {
    // Auth/folder-trust unresolved: voice must not create a session (that would
    // bypass the startup gate) — it stays a silent no-op on welcome.
    let mut app = test_app();
    app.auth_state = AuthState::Pending { error: None };
    app.voice_mode_enabled = true;
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    app.voice_cmd_tx = Some(tx);

    dispatch(Action::EnableVoiceMode, &mut app);

    assert!(app.agents.is_empty(), "no session created while gated");
    assert!(matches!(app.active_view, ActiveView::Welcome));
    assert!(!app.voice_listening());
}

#[test]
fn voice_final_appends_to_prompt_with_single_space() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.voice_state = VoiceState::Stopping {
        target: VoiceTarget::Agent(id),
        interim: None,
    };
    app.agents.get_mut(&id).unwrap().prompt.set_text("hello");
    let redraw = crate::voice::handle_voice_event(
        &mut app,
        cf_voice::VoiceEvent::UtteranceFinal {
            text: "world".into(),
        },
    );
    assert!(redraw);
    assert_eq!(app.agents.get(&id).unwrap().prompt.text(), "hello world");
}

#[test]
fn voice_final_into_empty_prompt_has_no_leading_space() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.voice_state = VoiceState::Stopping {
        target: VoiceTarget::Agent(id),
        interim: None,
    };
    crate::voice::handle_voice_event(
        &mut app,
        cf_voice::VoiceEvent::UtteranceFinal {
            text: "hi there".into(),
        },
    );
    assert_eq!(app.agents.get(&id).unwrap().prompt.text(), "hi there");
}

#[test]
fn voice_final_preserves_trailing_newline() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.voice_state = VoiceState::Stopping {
        target: VoiceTarget::Agent(id),
        interim: None,
    };
    app.agents
        .get_mut(&id)
        .unwrap()
        .prompt
        .set_text("line one\n");
    crate::voice::handle_voice_event(
        &mut app,
        cf_voice::VoiceEvent::UtteranceFinal {
            text: "line two".into(),
        },
    );
    // Newline preserved: dictation lands on the new line.
    assert_eq!(
        app.agents.get(&id).unwrap().prompt.text(),
        "line one\nline two"
    );
}

/// A Ctrl+Space release ends only a session an Ctrl+Space hold started. A recording from
/// `/voice` / Ctrl+Space (toggle) is left running — its release isn't ours.
#[test]
fn voice_ctrl_space_release_leaves_toggle_recording_running() {
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    app.voice_mode_enabled = true;
    app.voice_cmd_tx = Some(tx);

    // Ctrl+Space starts a toggle recording (no hold-ownership).
    dispatch(Action::VoiceToggle, &mut app);
    assert!(app.voice_listening());
    assert!(!app.voice_state.hold());
    let _ = rx.try_recv(); // drain the PttPress

    // A stray Ctrl+Space release must not stop it.
    dispatch(Action::VoiceStop, &mut app);
    assert!(
        app.voice_listening(),
        "Ctrl+Space release must not stop a toggle session"
    );
    assert!(
        rx.try_recv().is_err(),
        "no PttRelease for a non-hold session"
    );
}

/// A free-tier user hitting the voice keybinding gets nothing: the tier
/// gate still intercepts (voice must never start on a restricted tier),
/// but the SuperGrok upsell modal is disabled by the QIDI local patch
/// (self-hosted endpoints), so no question view may appear either.
#[test]
fn voice_keybinding_on_restricted_tier_blocked_without_upsell() {
    if !cf_voice::AUDIO_SUPPORTED {
        return; // The tier check runs after the AUDIO_SUPPORTED gate.
    }
    let mut app = test_app_with_agent();
    app.voice_mode_enabled = true;
    // Personal login without a subscription tier = free tier = voice restricted.
    app.apply_auth_meta(&cf_shell::auth::AuthMeta::default());
    assert!(app.is_voice_tier_restricted());

    dispatch(Action::EnableVoiceMode, &mut app);

    assert!(
        !app.voice_listening(),
        "voice must not start on a restricted tier"
    );
    assert!(
        app.agents.get(&AgentId(0)).unwrap().question_view.is_none(),
        "no upsell modal under the QIDI patch"
    );
}
/// A paid-tier user's voice keybinding is not intercepted by the tier gate.
#[test]
fn voice_keybinding_on_paid_tier_not_gated() {
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    app.voice_mode_enabled = true;
    let meta = cf_shell::auth::AuthMeta {
        subscription_tier: Some("SuperGrok".into()),
        ..Default::default()
    };
    app.apply_auth_meta(&meta);
    assert!(!app.is_voice_tier_restricted());

    dispatch(Action::EnableVoiceMode, &mut app);

    // No upsell modal — the paid user proceeds down the normal voice path.
    assert!(
        app.agents.get(&AgentId(0)).unwrap().question_view.is_none(),
        "paid-tier voice must not be intercepted by the tier gate"
    );
}

#[test]
fn voice_interim_sets_then_error_clears_state() {
    let mut app = test_app_with_agent();
    app.voice_state = VoiceState::Recording {
        hold: false,
        target: VoiceTarget::Agent(AgentId(0)),
        interim: None,
    };
    crate::voice::handle_voice_event(
        &mut app,
        cf_voice::VoiceEvent::InterimTranscript {
            text: "partial".into(),
        },
    );
    assert_eq!(app.voice_interim(), Some("partial"));

    crate::voice::handle_voice_event(
        &mut app,
        cf_voice::VoiceEvent::Error {
            message: "boom".into(),
        },
    );
    assert!(!app.voice_listening());
    assert!(app.voice_interim().is_none());
}

#[test]
fn voice_interim_ignored_after_stop() {
    // Late interim events that arrive after recording stopped must not
    // repopulate the overlay ("Interim shown after stop").
    let mut app = test_app_with_agent();
    app.voice_state = VoiceState::Idle; // not recording → interim is None
    let redraw = crate::voice::handle_voice_event(
        &mut app,
        cf_voice::VoiceEvent::InterimTranscript {
            text: "late".into(),
        },
    );
    assert!(!redraw, "stale interim event must not request a redraw");
    assert!(
        app.voice_interim().is_none(),
        "stale interim event must not set voice_interim"
    );
}

#[test]
fn voice_interim_kept_on_stop_then_cleared_by_final() {
    // An explicit stop keeps the last interim on screen (no flicker) until
    // the trailing final commits it; the final then clears the interim.
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.voice_state = VoiceState::Recording {
        hold: false,
        target: VoiceTarget::Agent(id),
        interim: Some("partial".into()),
    };

    app.voice_stop_keeping_final();
    assert!(!app.voice_listening());
    assert_eq!(
        app.voice_interim(),
        Some("partial"),
        "stop keeps the interim"
    );

    crate::voice::handle_voice_event(
        &mut app,
        cf_voice::VoiceEvent::UtteranceFinal {
            text: "partial".into(),
        },
    );
    assert_eq!(app.voice_interim(), None, "final clears the interim");
    assert_eq!(app.agents.get(&id).unwrap().prompt.text(), "partial");
}

#[test]
fn voice_toggle_starts_and_stops() {
    // Starting routes through the `/voice` gate, which requires compiled-in
    // audio capture; skip on builds without a `cpal` backend.
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    app.voice_mode_enabled = true;
    app.voice_ui_active = true;
    app.voice_cmd_tx = Some(tx);

    dispatch(Action::VoiceToggle, &mut app);
    assert!(app.voice_listening());
    assert!(matches!(
        rx.try_recv(),
        Ok(cf_voice::VoiceCommand::PttPress)
    ));

    dispatch(Action::VoiceToggle, &mut app);
    assert!(!app.voice_listening());
    assert!(matches!(
        rx.try_recv(),
        Ok(cf_voice::VoiceCommand::PttRelease)
    ));
}

#[test]
fn voice_toggle_silent_no_op_when_flag_disabled() {
    // With the voice gate off (kill switch / env force-off), the voice key is
    // a silent no-op — no recording, and no toast.
    let mut app = test_app_with_agent();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    app.voice_mode_enabled = false;
    app.voice_cmd_tx = Some(tx);
    dispatch(Action::VoiceToggle, &mut app);
    assert!(
        !app.voice_listening(),
        "must not start recording when the flag is off"
    );
    assert!(
        !app.voice_ui_active,
        "voice mode must not arm with flag off"
    );
    assert!(rx.try_recv().is_err(), "no PttPress with flag off");
}

#[test]
fn voice_toggle_starts_without_voice_mode_prereq() {
    // Ctrl+Space is a direct start — it no longer requires `/voice` first.
    // Skip when audio capture isn't compiled in (see sibling test).
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    app.voice_mode_enabled = true;
    app.voice_ui_active = false;
    app.voice_cmd_tx = Some(tx);
    dispatch(Action::VoiceToggle, &mut app);
    assert!(app.voice_ui_active, "Ctrl+Space enables voice mode");
    assert!(
        app.voice_listening(),
        "Ctrl+Space starts recording without a /voice prerequisite"
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(cf_voice::VoiceCommand::PttPress)
    ));
}

#[test]
fn voice_mode_enable_starts_recording_and_stays_on() {
    // `/voice` gates on compiled-in audio capture; skip when the build has
    // no `cpal` backend (e.g. Bazel/headless), where enabling is a no-op.
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    app.voice_mode_enabled = true;
    app.voice_cmd_tx = Some(tx);

    // `EnableVoiceMode` (the Ctrl+Space hold-press start) begins recording when the
    // pipeline is already up.
    dispatch(Action::EnableVoiceMode, &mut app);
    assert!(app.voice_ui_active);
    assert!(app.voice_listening(), "start begins recording");
    assert!(
        !app.voice_state.pending_cold_start(),
        "pipeline already up — no re-request"
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(cf_voice::VoiceCommand::PttPress)
    ));

    // `EnableVoiceMode` is start-only (not a toggle): running it again while
    // already recording is idempotent — no stop, no second PttPress.
    dispatch(Action::EnableVoiceMode, &mut app);
    assert!(app.voice_ui_active, "start never turns voice mode off");
    assert!(app.voice_listening());
    assert!(
        rx.try_recv().is_err(),
        "no second PttPress while already recording"
    );
}

#[test]
fn voice_mode_on_requests_lazy_pipeline_when_missing() {
    // Skip when audio capture isn't compiled in (see sibling test).
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    app.voice_mode_enabled = true;
    // No voice_cmd_tx — first /voice should ask the event loop to spawn.
    dispatch(Action::EnableVoiceMode, &mut app);
    assert!(app.voice_ui_active);
    assert!(
        app.voice_state.pending_cold_start(),
        "event loop should spawn the pipeline and auto-start capture"
    );
}

#[test]
fn voice_toggle_while_spawn_pending_keeps_start_armed() {
    // A second Ctrl+Space while the pipeline is still spawning re-affirms
    // the queued start rather than cancelling it (there's no visible recording
    // yet to toggle off).
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    app.voice_mode_enabled = true;
    app.voice_state = VoiceState::ColdStart {
        hold: false,
        target: VoiceTarget::Agent(AgentId(0)),
    };

    dispatch(Action::VoiceToggle, &mut app);
    assert!(
        app.voice_state.pending_cold_start(),
        "Ctrl+Space re-affirms the queued auto-start (does not cancel it)"
    );
    assert!(!app.voice_listening());
}

#[test]
fn voice_toggle_preserves_pending_ctrl_space_hold_cancel() {
    // A Ctrl+Space quick-tap queues a hold-owned cold-start; a Ctrl+Space toggle
    // arriving before the pipeline spawns must re-affirm it without clearing
    // hold-ownership, so the matching Ctrl+Space release still cancels the tap.
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    app.voice_mode_enabled = true;
    app.voice_state = VoiceState::ColdStart {
        hold: true,
        target: VoiceTarget::Agent(AgentId(0)),
    };

    dispatch(Action::VoiceToggle, &mut app);
    assert!(
        app.voice_state.hold(),
        "toggle must not clear the Ctrl+Space hold-ownership"
    );

    dispatch(Action::VoiceStop, &mut app);
    assert!(
        !app.voice_state.pending_cold_start(),
        "the matching Ctrl+Space release still cancels the queued tap"
    );
}

#[test]
fn voice_toggle_can_always_stop_even_with_flag_disabled() {
    let mut app = test_app_with_agent();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    // Recording was started while the flag was on, then it flipped off.
    app.voice_cmd_tx = Some(tx);
    app.voice_state = VoiceState::Recording {
        hold: false,
        target: VoiceTarget::Agent(AgentId(0)),
        interim: None,
    };
    app.voice_mode_enabled = false;
    app.voice_ui_active = false;

    dispatch(Action::VoiceToggle, &mut app);
    assert!(
        !app.voice_listening(),
        "must stop an active recording even with the flag off"
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(cf_voice::VoiceCommand::PttRelease)
    ));
}

#[test]
fn voice_stop_stops_and_drops_pending_cold_start() {
    // The Ctrl+Space hold release stops capture and cancels a queued cold-start, so
    // a release that arrives while the pipeline is still spawning can't leave
    // a hot mic running after the key is up.
    let mut app = test_app_with_agent();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    app.voice_cmd_tx = Some(tx);
    // A live recording started by an Ctrl+Space hold-press.
    app.voice_state = VoiceState::Recording {
        hold: true,
        target: VoiceTarget::Agent(AgentId(0)),
        interim: None,
    };

    dispatch(Action::VoiceStop, &mut app);
    assert!(!app.voice_listening());
    assert!(!app.voice_state.pending_cold_start());
    assert!(!app.voice_state.hold());
    assert!(matches!(
        rx.try_recv(),
        Ok(cf_voice::VoiceCommand::PttRelease)
    ));
}

/// A stray Ctrl+Space release must NOT cancel a cold-start queued by `/voice` /
/// Ctrl+Space (`hold` is false for those).
#[test]
fn voice_stop_leaves_non_hold_cold_start_armed() {
    let mut app = test_app_with_agent();
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    app.voice_cmd_tx = Some(tx);
    // Queued by /voice, not Ctrl+Space (hold inactive).
    app.voice_state = VoiceState::ColdStart {
        hold: false,
        target: VoiceTarget::Agent(AgentId(0)),
    };

    dispatch(Action::VoiceStop, &mut app);
    assert!(
        app.voice_state.pending_cold_start(),
        "a /voice cold-start must survive an unrelated Ctrl+Space release"
    );
}

/// Changing the STT language shuts down a running pipeline (it holds the
/// VoiceConfig it was spawned with) so the next capture cold-starts one
/// with the new language, and persists the preference. A mid-recording change
/// also ends the in-flight session so the mic indicator clears at once rather
/// than lingering until the dead pipeline's channel-close is misreported.
#[test]
fn voice_stt_language_change_recycles_pipeline() {
    let mut app = test_app_with_agent();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    app.voice_cmd_tx = Some(tx);
    app.voice_state = VoiceState::Recording {
        hold: false,
        target: VoiceTarget::Agent(AgentId(0)),
        interim: Some("hola".to_string()),
    };

    let effects = dispatch(Action::SetVoiceSttLanguage("es".to_string()), &mut app);

    assert_eq!(app.voice_config.language, "es");
    assert_eq!(app.current_ui.voice_stt_language.as_deref(), Some("es"));
    assert!(
        app.voice_cmd_tx.is_none(),
        "handle must drop so the event loop respawns with the new config"
    );
    assert!(
        !app.voice_listening(),
        "recycling the pipeline must end the in-flight session (no lingering hot mic)"
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(cf_voice::VoiceCommand::Shutdown)
    ));
    assert!(matches!(
        effects.as_slice(),
        [Effect::PersistSetting {
            key: "voice_stt_language",
            ..
        }]
    ));
}

/// With the UI key unset and a `[voice].language` in effect, selecting the
/// UI default (English) must still commit — and roll back to the language
/// actually in effect, not the unset-UI default.
#[test]
fn voice_stt_language_english_commits_over_voice_config_language() {
    let mut app = test_app_with_agent();
    app.voice_config.language = "es".into(); // [voice].language; UI key unset

    let effects = dispatch(Action::SetVoiceSttLanguage("en".to_string()), &mut app);

    assert_eq!(app.voice_config.language, "en");
    assert_eq!(app.current_ui.voice_stt_language.as_deref(), Some("en"));
    assert!(matches!(
        effects.as_slice(),
        [Effect::PersistSetting {
            key: "voice_stt_language",
            value: crate::settings::SettingValue::Enum("en"),
            rollback_value: crate::settings::SettingValue::Enum("es"),
        }]
    ));
}

/// Re-selecting the persisted language is a no-op: no persist, and the
/// running pipeline is left alone. An unset UI key never no-ops — the first
/// explicit selection always commits (pins the choice to `[ui]`).
#[test]
fn voice_stt_language_noop_keeps_pipeline() {
    let mut app = test_app_with_agent();
    app.current_ui.voice_stt_language = Some("es".to_string());
    app.voice_config.language = "es".into();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    app.voice_cmd_tx = Some(tx);

    let effects = dispatch(Action::SetVoiceSttLanguage("es".to_string()), &mut app);

    assert!(effects.is_empty());
    assert!(app.voice_cmd_tx.is_some(), "pipeline must survive a no-op");
    assert!(rx.try_recv().is_err());

    // Unset UI key + matching live value still commits (pins the choice) — but
    // the language is unchanged, so the pipeline must NOT be recycled.
    app.current_ui.voice_stt_language = None;
    let effects = dispatch(Action::SetVoiceSttLanguage("es".to_string()), &mut app);
    assert!(!effects.is_empty(), "explicit pick must persist when unset");
    assert_eq!(app.current_ui.voice_stt_language.as_deref(), Some("es"));
    assert!(
        app.voice_cmd_tx.is_some(),
        "re-pinning the same language must not cut off dictation"
    );
    assert!(
        rx.try_recv().is_err(),
        "no Shutdown when language is unchanged"
    );

    // A non-canonical stored value (hand-edited/invalid on disk) re-commits
    // so the clean canonical is rewritten — still no language change, so the
    // pipeline survives.
    app.current_ui.voice_stt_language = Some("ES!".to_string());
    let effects = dispatch(Action::SetVoiceSttLanguage("es".to_string()), &mut app);
    assert!(
        !effects.is_empty(),
        "invalid stored value must be rewritten"
    );
    assert_eq!(app.current_ui.voice_stt_language.as_deref(), Some("es"));
    assert!(
        app.voice_cmd_tx.is_some(),
        "rewriting a non-canonical mirror must not recycle the pipeline"
    );
    assert!(
        rx.try_recv().is_err(),
        "no Shutdown when language is unchanged"
    );
}

/// `auto` is stored as the preference (not a resolved locale code) so the
/// voice crate re-resolves it from the locale on each STT connect.
#[test]
fn voice_stt_language_auto_stored_unresolved() {
    let mut app = test_app_with_agent();

    let _ = dispatch(Action::SetVoiceSttLanguage("auto".to_string()), &mut app);

    assert_eq!(app.voice_config.language, "auto");
    assert_eq!(app.current_ui.voice_stt_language.as_deref(), Some("auto"));
}

// --- Local (offline) backend: gate, tier, language, toast ------------------

use cf_voice::config::VoiceBackend;

/// Local backend resolves its gate from the environment only: a free / X Basic
/// tier and a remote `voice_mode_enabled=false` push must not block `/voice`.
#[test]
fn local_voice_enabled_on_restricted_tier_despite_remote_false() {
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    app.voice_config.backend = VoiceBackend::Local;
    app.subscription_tier = Some("Free".into());
    app.apply_tier_restrictions();
    let enabled =
        crate::app::resolve_voice_mode_enabled_for_backend(VoiceBackend::Local, None, Some(false));
    app.apply_voice_mode_enabled(enabled);
    assert!(
        !app.is_voice_tier_restricted(),
        "local voice is never tier-restricted"
    );
    assert!(
        !app.tier_restricted_commands.iter().any(|c| c == "voice"),
        "local mode lifts only the /voice denial"
    );
    for name in crate::app::app_view::TIER_RESTRICTED_COMMANDS
        .iter()
        .filter(|n| **n != "voice")
    {
        assert!(
            app.tier_restricted_commands.iter().any(|c| c == name),
            "/{name} must stay restricted in local mode"
        );
    }
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    app.voice_cmd_tx = Some(tx);

    dispatch(Action::EnableVoiceMode, &mut app);

    assert!(
        app.voice_listening(),
        "local free-tier session must start recording with remote gate false"
    );
}

/// Remote backend keeps the tier upsell: the same setup with the default
/// backend must not start recording.
#[test]
fn remote_voice_on_restricted_tier_still_blocked() {
    if !cf_voice::AUDIO_SUPPORTED {
        return;
    }
    let mut app = test_app_with_agent();
    assert_eq!(app.voice_config.backend, VoiceBackend::Remote);
    app.subscription_tier = Some("Free".into());
    app.apply_tier_restrictions();
    app.apply_voice_mode_enabled(true);
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    app.voice_cmd_tx = Some(tx);

    dispatch(Action::EnableVoiceMode, &mut app);

    assert!(
        !app.voice_listening(),
        "remote free-tier session must stay blocked by the tier gate"
    );
}

/// Stub channel so the toast assertions don't depend on the audio feature: the
/// stop paths are what's under test, not the capture device.
fn local_app_recording() -> AppView {
    let mut app = test_app_with_agent();
    app.voice_config.backend = VoiceBackend::Local;
    app.apply_voice_mode_enabled(true);
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    app.voice_cmd_tx = Some(tx);
    app.voice_ui_active = true;
    app.voice_state = VoiceState::Recording {
        hold: false,
        target: VoiceTarget::Agent(AgentId(0)),
        interim: None,
    };
    app
}

#[test]
fn local_toggle_stop_shows_transcribing_toast() {
    let mut app = local_app_recording();

    dispatch(Action::VoiceToggle, &mut app);

    assert!(matches!(app.voice_state, VoiceState::Stopping { .. }));
    let toast = app
        .agents
        .get(&AgentId(0))
        .and_then(|a| a.toast.as_ref().map(|(m, _)| m.as_str()));
    assert_eq!(toast, Some("Transcribing locally\u{2026}"));
}

#[test]
fn local_hold_release_stop_shows_transcribing_toast() {
    let mut app = local_app_recording();
    app.voice_state = VoiceState::Recording {
        hold: true,
        target: VoiceTarget::Agent(AgentId(0)),
        interim: None,
    };

    dispatch(Action::VoiceStop, &mut app);

    assert!(matches!(app.voice_state, VoiceState::Stopping { .. }));
    let toast = app
        .agents
        .get(&AgentId(0))
        .and_then(|a| a.toast.as_ref().map(|(m, _)| m.as_str()));
    assert_eq!(toast, Some("Transcribing locally\u{2026}"));
}

/// A Ctrl+Space release over a non-hold (toggle) session stops nothing and must
/// not claim to be transcribing.
#[test]
fn local_non_hold_release_shows_no_transcribing_toast() {
    let mut app = local_app_recording();

    dispatch(Action::VoiceStop, &mut app);

    assert!(app.voice_listening());
    let toast = app
        .agents
        .get(&AgentId(0))
        .and_then(|a| a.toast.as_ref().map(|(m, _)| m.as_str()));
    assert_ne!(toast, Some("Transcribing locally\u{2026}"));
}

/// Submit / discard teardown is not a transcription: no toast.
#[test]
fn local_discard_reset_shows_no_transcribing_toast() {
    let mut app = local_app_recording();

    app.voice_reset();

    assert!(!app.voice_listening());
    let toast = app
        .agents
        .get(&AgentId(0))
        .and_then(|a| a.toast.as_ref().map(|(m, _)| m.as_str()));
    assert_ne!(toast, Some("Transcribing locally\u{2026}"));
}

/// Remote backend keeps the old stop UX: no "Transcribing locally" toast.
#[test]
fn remote_stop_shows_no_local_transcribing_toast() {
    let mut app = local_app_recording();
    app.voice_config.backend = VoiceBackend::Remote;

    dispatch(Action::VoiceToggle, &mut app);

    let toast = app
        .agents
        .get(&AgentId(0))
        .and_then(|a| a.toast.as_ref().map(|(m, _)| m.as_str()));
    assert_ne!(toast, Some("Transcribing locally\u{2026}"));
}

/// Local backend: `[ui]`/settings writes never touch `voice_config.language`
/// (the offline engine reads `[voice].language`) and never recycle the pipeline.
#[test]
fn local_voice_language_setter_is_inert() {
    let mut app = test_app_with_agent();
    app.voice_config.backend = VoiceBackend::Local;
    app.voice_config.language = "zh".into();
    app.current_ui.voice_stt_language = Some("en".into());
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    app.voice_cmd_tx = Some(tx);

    let effects = dispatch(Action::SetVoiceSttLanguage("en".to_string()), &mut app);

    assert!(effects.is_empty(), "no PersistSetting in local mode");
    assert_eq!(app.voice_config.language, "zh", "[voice].language wins");
    assert_eq!(app.current_ui.voice_stt_language.as_deref(), Some("en"));
    assert!(app.voice_cmd_tx.is_some(), "pipeline stays up");
    assert!(rx.try_recv().is_err(), "no Shutdown in local mode");
    let toast = app
        .agents
        .get(&AgentId(0))
        .and_then(|a| a.toast.as_ref().map(|(m, _)| m.as_str()));
    assert!(
        toast.is_some_and(|t| t.contains("[voice].language")),
        "toast must point at [voice].language, got {toast:?}"
    );
}

/// The rollback path (failed persist) must not clobber the local language
/// either — it routes through the same inner setter.
#[test]
fn local_voice_language_rollback_is_inert() {
    let mut app = test_app_with_agent();
    app.voice_config.backend = VoiceBackend::Local;
    app.voice_config.language = "zh".into();
    app.current_ui.voice_stt_language = Some("en".into());

    let effects = apply_setting_rollback(
        &mut app,
        "voice_stt_language",
        &crate::settings::SettingValue::Enum("en"),
    );

    assert!(effects.is_empty());
    assert_eq!(app.voice_config.language, "zh");
    assert_eq!(app.current_ui.voice_stt_language.as_deref(), Some("en"));
}

/// Local final still inserts into the bound prompt and never auto-sends.
#[test]
fn local_final_inserts_without_sending() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.voice_config.backend = VoiceBackend::Local;
    app.voice_state = VoiceState::Stopping {
        target: VoiceTarget::Agent(id),
        interim: None,
    };
    app.agents.get_mut(&id).unwrap().prompt.set_text("hello");

    crate::voice::handle_voice_event(
        &mut app,
        cf_voice::VoiceEvent::UtteranceFinal {
            text: "world".into(),
        },
    );

    let agent = app.agents.get(&id).unwrap();
    assert_eq!(agent.prompt.text(), "hello world");
    assert!(
        agent.session.pending_prompts.is_empty(),
        "dictation must never auto-send"
    );
    assert!(matches!(agent.session.state, AgentState::Idle));
}
