use serde::{Deserialize, Serialize};

use crate::events::EventQueue;
use crate::format::{format_agent_message, format_interjection};

/// Who authored a buffered interjection. Distinct axis from
/// `cf-file-utils::InterjectionSource` (`Direct`/`Queue`), which classifies
/// *how* a human interjection entered the session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PendingInterjectionSource {
    /// Human mid-turn interjection / queued-prompt send-now.
    #[default]
    User,
    /// Another agent (e.g. the parent agent steering a subagent).
    AgentMessage { sender_name: String },
}

/// A buffered mid-turn interjection awaiting the next safe drain point.
/// `Attachment` is host-defined (inline images, asset IDs); core never reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingInterjection<Attachment> {
    pub text: String,
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub source: PendingInterjectionSource,
}

/// A drained entry, wrapped and ready to emit as a synthetic user message.
#[derive(Debug, Clone, PartialEq)]
pub struct FormattedInterjection<Attachment> {
    pub text: String,
    pub attachments: Vec<Attachment>,
}

/// A queue of pending interjections — just an [`EventQueue`] of
/// [`PendingInterjection`]. Use [`drain_formatted`] to drain + frame them as
/// synthetic user messages.
pub type InterjectionBuffer<Attachment> = EventQueue<PendingInterjection<Attachment>>;

/// Drain `buffer`, framing each entry as a synthetic user message (FIFO, one
/// message per entry, never merged). `sanitize_text` runs on the raw text first
/// (hosts strip artifacts like image placeholder paths; pass
/// `std::convert::identity` if none).
pub fn drain_formatted<Attachment>(
    buffer: &InterjectionBuffer<Attachment>,
    sanitize_text: impl Fn(String) -> String,
) -> Vec<FormattedInterjection<Attachment>> {
    buffer
        .drain_all()
        .into_iter()
        .map(|entry| {
            let sanitized = sanitize_text(entry.text);
            let text = match entry.source {
                PendingInterjectionSource::User => format_interjection(sanitized),
                PendingInterjectionSource::AgentMessage { sender_name } => {
                    format_agent_message(&sender_name, sanitized)
                }
            };
            FormattedInterjection {
                text,
                attachments: entry.attachments,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_formatted_sanitizes_wraps_and_preserves_order() {
        let buf: InterjectionBuffer<()> = InterjectionBuffer::new();
        buf.push(PendingInterjection {
            text: "look at [SECRET] one".into(),
            attachments: vec![],
            source: PendingInterjectionSource::User,
        });
        buf.push(PendingInterjection {
            text: "two".into(),
            attachments: vec![],
            source: PendingInterjectionSource::User,
        });

        let out = drain_formatted(&buf, |t| t.replace("[SECRET] ", ""));
        assert!(buf.is_empty());
        assert_eq!(out.len(), 2, "one message per entry, never merged");
        assert!(
            out[0]
                .text
                .contains("<user_query>\nlook at one\n</user_query>")
        );
        assert!(out[1].text.contains("<user_query>\ntwo\n</user_query>"));
        assert!(
            out[0]
                .text
                .starts_with("The user sent a message while you were working:")
        );
    }

    #[test]
    fn drain_formatted_frames_agent_message_with_sender() {
        let buf: InterjectionBuffer<()> = InterjectionBuffer::new();
        buf.push(PendingInterjection {
            text: "请补测试".into(),
            attachments: vec![],
            source: PendingInterjectionSource::AgentMessage {
                sender_name: "main".into(),
            },
        });
        let out = drain_formatted(&buf, std::convert::identity);
        assert_eq!(out.len(), 1);
        assert!(
            out[0].text.starts_with("Agent main sent a message:\n"),
            "got: {}",
            out[0].text
        );
        assert!(!out[0].text.contains("The user sent a message"));
        assert!(out[0].text.contains("请补测试"));
    }
}
