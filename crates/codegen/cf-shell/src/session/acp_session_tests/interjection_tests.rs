//! Mid-turn interjection tests: formatting, broadcast, and the drain path.
use super::support::*;
use super::*;

/// Draining a mid-turn interjection pushes a standalone synthetic user
/// message tagged [`SyntheticReason::Interjection`] — even when the
/// conversation tail is a `ToolResult`. The tool result content must be
/// left untouched (interjections are never appended to tool results).
#[tokio::test]
async fn drain_interjections_pushes_synthetic_user_message_after_tool_result() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _gateway_rx) = build_actor().await;

            const TOOL_RESULT_CONTENT: &str = "file contents: fn main() {}";
            actor
                .chat_state_handle
                .push_tool_result(ConversationItem::tool_result("call-1", TOOL_RESULT_CONTENT));
            actor.pending_interjections.push(PendingInterjection {
                text: "please also add tests".to_string(),
                attachments: vec![],
                source: PendingInterjectionSource::User,
            });

            assert!(
                actor.drain_pending_interjections().await,
                "drain must report that an interjection was consumed"
            );
            assert!(
                actor.pending_interjections.is_empty(),
                "buffer must be empty after drain"
            );

            let conversation = actor.chat_state_handle.get_conversation().await;

            // The tool result is untouched — no interjection text bundled in.
            let tool_result = conversation
                .iter()
                .find_map(|item| match item {
                    ConversationItem::ToolResult(tr) => Some(tr),
                    _ => None,
                })
                .expect("seeded tool result must still be in the conversation");
            assert_eq!(
                tool_result.content.as_ref(),
                TOOL_RESULT_CONTENT,
                "tool result content must not be mutated by an interjection"
            );

            // The interjection landed as a standalone synthetic user message
            // after the tool result.
            let user_item = match conversation.last() {
                Some(ConversationItem::User(u)) => u,
                other => panic!("conversation tail must be a user item, got: {other:?}"),
            };
            assert_eq!(
                user_item.synthetic_reason,
                Some(SyntheticReason::Interjection),
                "interjection must be tagged SyntheticReason::Interjection"
            );
            let text = conversation
                .last()
                .expect("non-empty conversation")
                .text_content();
            assert!(
                text.contains("<user_query>") && text.contains("please also add tests"),
                "interjection must carry the wrapped user text, got: {text}"
            );
        })
        .await;
}

/// Multiple buffered interjections drain as one standalone synthetic user
/// message EACH, in FIFO order (Ctrl+Enter twice = two tagged user rows).
/// None of them may touch the tool result at the conversation tail.
#[tokio::test]
async fn drain_multiple_interjections_pushes_one_user_message_each_in_order() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _gateway_rx) = build_actor().await;

            const TOOL_RESULT_CONTENT: &str = "tool output";
            actor
                .chat_state_handle
                .push_tool_result(ConversationItem::tool_result("call-1", TOOL_RESULT_CONTENT));
            actor.pending_interjections.push(PendingInterjection {
                text: "first steer".to_string(),
                attachments: vec![],
                source: PendingInterjectionSource::User,
            });
            actor.pending_interjections.push(PendingInterjection {
                text: "second steer".to_string(),
                attachments: vec![],
                source: PendingInterjectionSource::User,
            });
            actor.pending_interjections.push(PendingInterjection {
                text: "third steer".to_string(),
                attachments: vec![],
                source: PendingInterjectionSource::User,
            });

            assert!(actor.drain_pending_interjections().await);
            assert!(actor.pending_interjections.is_empty());

            let conversation = actor.chat_state_handle.get_conversation().await;

            let tool_result = conversation
                .iter()
                .find_map(|item| match item {
                    ConversationItem::ToolResult(tr) => Some(tr),
                    _ => None,
                })
                .expect("seeded tool result must still be in the conversation");
            assert_eq!(
                tool_result.content.as_ref(),
                TOOL_RESULT_CONTENT,
                "tool result must not absorb any of the interjections"
            );

            // Exactly one tagged user row per interjection, in send order.
            let ij_texts: Vec<String> = conversation
                .iter()
                .filter_map(|item| match item {
                    ConversationItem::User(u)
                        if u.synthetic_reason == Some(SyntheticReason::Interjection) =>
                    {
                        Some(item.text_content())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                ij_texts.len(),
                3,
                "each interjection must land as its own user row, got: {ij_texts:?}"
            );
            for (text, expected) in
                ij_texts
                    .iter()
                    .zip(["first steer", "second steer", "third steer"])
            {
                assert!(
                    text.contains(expected) && text.contains("<user_query>"),
                    "interjection rows must keep FIFO order; expected {expected:?} in {text:?}"
                );
            }
        })
        .await;
}

/// Draining with an empty buffer reports false and leaves the conversation
/// untouched. The turn loop's checkpoint gates rely on this.
#[tokio::test]
async fn drain_with_empty_buffer_is_a_noop() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _gateway_rx) = build_actor().await;
            let before = actor.chat_state_handle.get_conversation().await.len();
            assert!(!actor.drain_pending_interjections().await);
            let after = actor.chat_state_handle.get_conversation().await.len();
            assert_eq!(before, after, "empty drain must not touch the conversation");
        })
        .await;
}

mod interjection_format_tests {
    use super::format_interjection;

    #[test]
    fn interjection_wraps_text_in_user_query() {
        let wrapped = format_interjection("please also add tests".to_string());
        assert!(
            wrapped.contains("<user_query>\nplease also add tests\n</user_query>"),
            "interjection should wrap the user's message in <user_query> tags, got: {wrapped}"
        );
    }

    /// The interjection is a real user message: no deferral instruction
    /// telling the model to finish its current task first (the model weighs
    /// the steering itself, like common mid-turn injection semantics). The
    /// wrapped query must be the final content of the message.
    #[test]
    fn interjection_has_no_deferral_instruction() {
        let wrapped = format_interjection("please also add tests".to_string());
        assert!(
            !wrapped.contains("After completing your current task"),
            "interjection must not defer the user's message, got: {wrapped}"
        );
        assert!(
            wrapped.trim_end().ends_with("</user_query>"),
            "nothing may follow the wrapped user query, got: {wrapped}"
        );
    }
}

mod interjection_broadcast_tests {
    use super::support::create_test_actor;
    use super::*;

    /// Multi-client fix: a mid-turn interjection must be broadcast to every
    /// attached client (not just the originator) so all panes viewing the same
    /// session render it. This locks the wire contract the pager's
    /// `handle_interjection` depends on: method `x.ai/session/interjection`
    /// carrying `sessionId` + `text`.
    #[tokio::test]
    async fn broadcast_interjection_emits_sessionid_and_text() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (gateway_tx, mut gateway_rx) =
                    tokio::sync::mpsc::unbounded_channel::<cf_acp_lib::AcpClientMessage>();
                let (persistence_tx, _prx) =
                    tokio::sync::mpsc::unbounded_channel::<PersistenceMsg>();
                let actor = create_test_actor(0, 256_000, 85, gateway_tx, persistence_tx).await;

                actor.broadcast_interjection("please also add tests", Some("ij-1"));

                let mut payload = None;
                while let Ok(msg) = gateway_rx.try_recv() {
                    if let cf_acp_lib::AcpClientMessage::ExtNotification(args) = msg
                        && args.request.method.as_ref() == "x.ai/session/interjection"
                    {
                        payload =
                            serde_json::from_str::<serde_json::Value>(args.request.params.get())
                                .ok();
                    }
                }
                let payload = payload.expect("an x.ai/session/interjection broadcast");
                assert_eq!(
                    payload.get("sessionId").and_then(|v| v.as_str()),
                    Some("test-actor"),
                    "broadcast must carry the session id"
                );
                assert_eq!(
                    payload.get("text").and_then(|v| v.as_str()),
                    Some("please also add tests"),
                    "broadcast must carry the interjection text verbatim"
                );
                assert_eq!(
                    payload.get("interjectionId").and_then(|v| v.as_str()),
                    Some("ij-1"),
                    "broadcast must echo the interjection id for originator dedup"
                );
            })
            .await;
    }
}


/// T4: an agent-authored mid-turn message drains with the `Agent <sender>
/// sent a message:` frame and never with the human `The user sent...` wording.
#[tokio::test]
async fn drain_agent_message_frames_sender_not_user() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _gateway_rx) = build_actor().await;
            actor.pending_interjections.push(PendingInterjection {
                text: "请先补齐测试".to_string(),
                attachments: vec![],
                source: PendingInterjectionSource::AgentMessage {
                    sender_name: "main".to_string(),
                },
            });

            assert!(actor.drain_pending_interjections().await);
            let conversation = actor.chat_state_handle.get_conversation().await;
            let text = conversation
                .last()
                .expect("non-empty conversation")
                .text_content();
            assert!(
                text.contains("Agent main sent a message:"),
                "agent frame missing: {text}"
            );
            assert!(
                text.contains("请先补齐测试"),
                "agent text must be preserved: {text}"
            );
            assert!(
                !text.contains("The user sent a message while you were working:"),
                "agent message must not be framed as a human interjection: {text}"
            );
        })
        .await;
}

/// T4: idle fallback for an agent message uses the `agent-message-fallback-`
/// prompt id, `PromptOrigin::AgentMessage`, and the framed agent text.
#[tokio::test]
async fn agent_message_fallback_prompt_uses_agent_origin_and_prefix() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _gateway_rx) = build_actor().await;
            actor
                .queue_agent_message_fallback_prompt("main".to_string(), "请补测试".to_string(), true)
                .await;
            let state = actor.state.lock().await;
            let front = state.pending_inputs.front().expect("front item");
            assert!(
                front.prompt_id.starts_with("agent-message-fallback-"),
                "got {}",
                front.prompt_id
            );
            assert_eq!(front.origin, crate::session::PromptOrigin::AgentMessage);
            let text = match front.prompt_blocks.first() {
                Some(acp::ContentBlock::Text(t)) => t.text.clone(),
                other => panic!("expected text block, got {other:?}"),
            };
            assert!(text.starts_with("Agent main sent a message:\n"), "got: {text}");
            assert!(text.contains("请补测试"), "got: {text}");
            assert!(!text.contains("The user sent a message while you were working:"));
        })
        .await;
}


/// T4 real dispatch: `SessionCommand::AgentMessage` sent through the shipped
/// `run_session` loop while a turn is running must buffer an AgentMessage
/// source (not User), keep the running turn/state untouched, emit no human
/// interjection broadcast, and drain as the agent-authored frame.
#[tokio::test]
async fn agent_message_command_via_run_session_running_path_buffers_agent_source() {
    use std::sync::Arc;
    use tokio::sync::mpsc;
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, mut gateway_rx) =
                mpsc::unbounded_channel::<cf_acp_lib::AcpClientMessage>();
            let (persistence_tx, _persistence_rx) = mpsc::unbounded_channel::<PersistenceMsg>();
            let (actor, event_rx) =
                create_test_actor_ex(0, 256_000, 85, gateway_tx, persistence_tx).await;
            let actor = Arc::new(actor);
            {
                let mut state = actor.state.lock().await;
                state.running_task = Some(running_task_stub("running"));
                *actor
                    .current_prompt_id
                    .lock()
                    .expect("current_prompt_id mutex poisoned") = Some("running".to_string());
            }
            while gateway_rx.try_recv().is_ok() {}

            let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<SessionCommand>();
            let (_chat_tx, chat_rx) = mpsc::unbounded_channel::<cf_chat_state::ChatStateEvent>();
            let codebase_indexes = Arc::new(parking_lot::Mutex::new(
                cf_workspace::file_system::CodebaseIndexManager::new(),
            ));
            let run_handle = tokio::task::spawn_local(super::run_session(
                actor.clone(),
                cmd_rx,
                chat_rx,
                event_rx,
                None,
                codebase_indexes,
                std::path::PathBuf::from("/tmp"),
                crate::session::fs_watch::FsWatchCapabilities::none(),
            ));
            cmd_tx
                .send(SessionCommand::AgentMessage {
                    sender_name: "main".to_string(),
                    text: "请先补测试".to_string(),
                    message_id: "msg-run-1".to_string(),
                })
                .expect("send AgentMessage");

            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                if !actor.pending_interjections.snapshot().is_empty() {
                    break;
                }
                if tokio::time::Instant::now() > deadline {
                    panic!("AgentMessage was not buffered through run_session");
                }
                tokio::task::yield_now().await;
            }
            let entries = actor.pending_interjections.snapshot();
            assert_eq!(entries.len(), 1, "exactly one buffered agent message");
            assert_eq!(
                entries[0].source,
                PendingInterjectionSource::AgentMessage {
                    sender_name: "main".to_string()
                },
                "dispatch must tag the agent source (not User)"
            );
            assert_eq!(entries[0].text, "请先补测试");
            assert!(
                actor
                    .current_prompt_id
                    .lock()
                    .expect("current_prompt_id")
                    .as_deref()
                    == Some("running"),
                "steer must not cancel/end the running turn"
            );
            assert!(
                actor.state.lock().await.running_task.is_some(),
                "running task must stay active"
            );
            while let Ok(msg) = gateway_rx.try_recv() {
                let dbg = format!("{msg:?}");
                assert!(
                    !dbg.contains("x.ai/session/interjection"),
                    "agent message must not emit a human interjection broadcast: {dbg}"
                );
                assert!(
                    !dbg.contains("请先补测试"),
                    "agent message text must not leak into a broadcast: {dbg}"
                );
            }

            assert!(actor.drain_pending_interjections().await);
            let conversation = actor.chat_state_handle.get_conversation().await;
            let text = conversation
                .last()
                .expect("non-empty conversation")
                .text_content();
            assert!(
                text.contains("Agent main sent a message:"),
                "drained agent frame missing: {text}"
            );
            assert!(
                !text.contains("The user sent a message while you were working:"),
                "agent message must not be framed as human interjection: {text}"
            );

            run_handle.abort();
        })
        .await;
}

/// T4 real dispatch: an idle `SessionCommand::AgentMessage` through the shipped
/// `run_session` loop must queue an agent-origin fallback prompt, start a new
/// turn (turn_count increments + persisted user echo with agent frame), and
/// persist that echo only (no live user broadcast).
#[tokio::test]
async fn agent_message_command_via_run_session_idle_path_starts_agent_turn() {
    use std::sync::Arc;
    use tokio::sync::mpsc;
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, mut gateway_rx) =
                mpsc::unbounded_channel::<cf_acp_lib::AcpClientMessage>();
            let (persistence_tx, mut persistence_rx) =
                mpsc::unbounded_channel::<PersistenceMsg>();
            let (actor, event_rx) =
                create_test_actor_ex(0, 256_000, 85, gateway_tx, persistence_tx).await;
            let actor = Arc::new(actor);
            while gateway_rx.try_recv().is_ok() {}

            let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<SessionCommand>();
            let (_chat_tx, chat_rx) = mpsc::unbounded_channel::<cf_chat_state::ChatStateEvent>();
            let codebase_indexes = Arc::new(parking_lot::Mutex::new(
                cf_workspace::file_system::CodebaseIndexManager::new(),
            ));
            let run_handle = tokio::task::spawn_local(super::run_session(
                actor.clone(),
                cmd_rx,
                chat_rx,
                event_rx,
                None,
                codebase_indexes,
                std::path::PathBuf::from("/tmp"),
                crate::session::fs_watch::FsWatchCapabilities::none(),
            ));
            assert!(
                actor
                    .current_prompt_id
                    .lock()
                    .expect("current_prompt_id")
                    .is_none(),
                "session must start idle"
            );
            cmd_tx
                .send(SessionCommand::AgentMessage {
                    sender_name: "main".to_string(),
                    text: "请补测试".to_string(),
                    message_id: "msg-idle-1".to_string(),
                })
                .expect("send AgentMessage");

            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            let mut found_agent_echo = false;
            let mut saw_hidden_meta = false;
            let mut saw_human_broadcast = false;
            while tokio::time::Instant::now() < deadline {
                while let Ok(msg) = persistence_rx.try_recv() {
                    if let PersistenceMsg::Update(crate::session::storage::SessionUpdate::Acp(
                        notification,
                    )) = msg
                        && let acp::SessionUpdate::UserMessageChunk(chunk) = &notification.update
                        && let acp::ContentBlock::Text(t) = &chunk.content
                    {
                        if t.text.contains("Agent main sent a message:")
                            && t.text.contains("请补测试")
                        {
                            found_agent_echo = true;
                            let value = serde_json::to_value(chunk).expect("chunk json");
                            saw_hidden_meta = value
                                .get("_meta")
                                .and_then(|m| m.get("hideFromScrollback"))
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                        }
                        if t.text.contains("The user sent a message while you were working:") {
                            saw_human_broadcast = true;
                        }
                    }
                }
                while let Ok(msg) = gateway_rx.try_recv() {
                    if let cf_acp_lib::AcpClientMessage::SessionNotification(args) = msg
                        && let acp::SessionUpdate::UserMessageChunk(chunk) = &args.request.update
                        && let acp::ContentBlock::Text(t) = &chunk.content
                        && t.text.contains("Agent main sent a message:")
                    {
                        saw_human_broadcast = true;
                    }
                }
                if found_agent_echo {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(
                found_agent_echo,
                "idle AgentMessage must start a turn that persists the agent-framed user echo"
            );
            assert!(
                saw_hidden_meta,
                "agent-origin fallback echo must carry hideFromScrollback meta"
            );
            assert!(
                !saw_human_broadcast,
                "agent message must not be echoed/broadcast as a human interjection"
            );
            let signals = actor
                .signals_handle()
                .snapshot()
                .await
                .expect("signals snapshot");
            assert!(
                signals.turn_count >= 1,
                "idle AgentMessage must start a turn (turn_count={})",
                signals.turn_count
            );
            run_handle.abort();
        })
        .await;
}

/// Stage 2: `SessionCommand::InterruptTurn` through the real `run_session`
/// loop must cancel only the current turn, preserve pending_interjections,
/// and arm the park gate so the turn-end branch does not auto-start a new turn.
#[tokio::test]
async fn interrupt_turn_command_via_run_session_preserves_inbox_and_parks() {
    use std::sync::Arc;
    use tokio::sync::mpsc;
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, _gateway_rx) =
                mpsc::unbounded_channel::<cf_acp_lib::AcpClientMessage>();
            let (persistence_tx, _persistence_rx) = mpsc::unbounded_channel::<PersistenceMsg>();
            let (actor, event_rx) =
                create_test_actor_ex(0, 256_000, 85, gateway_tx, persistence_tx).await;
            let actor = Arc::new(actor);
            {
                let mut state = actor.state.lock().await;
                state.running_task = Some(running_task_stub("running"));
                *actor
                    .current_prompt_id
                    .lock()
                    .expect("current_prompt_id") = Some("running".to_string());
            }
            actor.pending_interjections.push(PendingInterjection {
                text: "keep me".to_string(),
                attachments: vec![],
                source: PendingInterjectionSource::User,
            });
            let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<SessionCommand>();
            let (_chat_tx, chat_rx) = mpsc::unbounded_channel::<cf_chat_state::ChatStateEvent>();
            let codebase_indexes = Arc::new(parking_lot::Mutex::new(
                cf_workspace::file_system::CodebaseIndexManager::new(),
            ));
            let run_handle = tokio::task::spawn_local(super::run_session(
                actor.clone(),
                cmd_rx,
                chat_rx,
                event_rx,
                None,
                codebase_indexes,
                std::path::PathBuf::from("/tmp"),
                crate::session::fs_watch::FsWatchCapabilities::none(),
            ));
            cmd_tx
                .send(SessionCommand::InterruptTurn {
                    trigger: Some("interrupt_turn".to_string()),
                })
                .expect("send InterruptTurn");
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                if actor
                    .tool_context
                    .parked_after_interrupt
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    break;
                }
                if tokio::time::Instant::now() > deadline {
                    panic!("InterruptTurn did not arm park gate through run_session");
                }
                tokio::task::yield_now().await;
            }
            let entries = actor.pending_interjections.snapshot();
            assert_eq!(
                entries.len(),
                1,
                "InterruptTurn must preserve pending_interjections (unlike Cancel)"
            );
            assert_eq!(entries[0].text, "keep me");
            run_handle.abort();
        })
        .await;
}
