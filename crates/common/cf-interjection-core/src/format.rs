/// Truncation threshold, matching the shell's large-prompt limit.
pub const LARGE_PROMPT_THRESHOLD: usize = 25_000;

/// Wrap a user message in the canonical `<user_query>` envelope.
pub fn user_query(user_message: &str) -> String {
    format!(
        r#"<user_query>
{user_message}
</user_query>"#
    )
}

/// Truncate oversized text at a UTF-8 boundary for model delivery.
fn truncate_for_model(text: String) -> String {
    if text.len() > LARGE_PROMPT_THRESHOLD {
        let end = text
            .char_indices()
            .take_while(|(i, _)| *i < LARGE_PROMPT_THRESHOLD)
            .last()
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(text.len());
        format!("{}... [truncated]", &text[..end])
    } else {
        text
    }
}

/// Wrap interjection text as a synthetic user message with a mid-turn note.
/// No deferral instruction: the model decides how to weigh it against
/// in-flight work. Output is byte-identical to the shell's historical format.
pub fn format_interjection(text: String) -> String {
    let truncated = truncate_for_model(text);
    format!(
        "The user sent a message while you were working:\n{}",
        user_query(&truncated)
    )
}

/// Canonical model-facing header for a message authored by another agent.
pub fn agent_message_header(sender_name: &str) -> String {
    format!("Agent {sender_name} sent a message:\n")
}

/// Frame a message authored by another agent (parent -> subagent steer or
/// initial task). Kept distinct from [`format_interjection`] so the model
/// never mistakes an agent message for a human interjection.
pub fn format_agent_message(sender_name: &str, text: String) -> String {
    let truncated = truncate_for_model(text);
    format!(
        "{}{}",
        agent_message_header(sender_name),
        user_query(&truncated)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_in_user_query_with_midturn_note() {
        let out = format_interjection("stop and fix the test first".into());
        assert!(out.starts_with("The user sent a message while you were working:\n<user_query>\n"));
        assert!(out.ends_with("\n</user_query>"));
        assert!(out.contains("stop and fix the test first"));
    }

    #[test]
    fn truncates_at_utf8_boundary() {
        let s = "é".repeat(LARGE_PROMPT_THRESHOLD);
        let out = format_interjection(s);
        assert!(out.contains("... [truncated]"));
        assert!(out.len() < LARGE_PROMPT_THRESHOLD + 200);
    }

    #[test]
    fn short_text_untouched() {
        let out = format_interjection("hi".into());
        assert!(!out.contains("[truncated]"));
    }

    #[test]
    fn agent_message_uses_agent_prefix_not_user_wording() {
        let out = format_agent_message("main", "请先补测试".into());
        assert!(
            out.starts_with("Agent main sent a message:\n<user_query>\n"),
            "got: {out}"
        );
        assert!(out.ends_with("\n</user_query>"), "got: {out}");
        assert!(out.contains("请先补测试"), "got: {out}");
        assert!(
            !out.contains("The user sent a message"),
            "agent message must not be framed as a human interjection: {out}"
        );
    }

    #[test]
    fn agent_message_truncates_large_text_at_utf8_boundary() {
        let s = "é".repeat(LARGE_PROMPT_THRESHOLD);
        let out = format_agent_message("main", s);
        assert!(out.contains("... [truncated]"), "got: {out}");
        assert!(out.len() < LARGE_PROMPT_THRESHOLD + 200);
    }
}
