//! Unattended (overnight / unattended) policy profile — pure functions and
//! the Chinese unattended rules prompt (spec
//! `docs/fix-plans/2026-12-21-p1-unattended-impl-spec.md` T1 §2).
//!
//! All functions here are deterministic and dependency-free so they can be
//! unit-tested and prefix-cached verbatim in the system prompt.

/// Default decisions-log path (relative; resolved against the session cwd by
/// the caller when not absolute). Mirrors `[unattended] decisions_log`'s
/// default in `Config::resolve_unattended_decisions_log`.
pub const DEFAULT_DECISIONS_LOG: &str = ".qidi/unattended-decisions.md";

/// 中文无人值守规程正文（不含标签包装）。固定文本，便于系统提示前缀缓存。
pub fn render_unattended_rules(decisions_log: &std::path::Path) -> String {
    let log_display = decisions_log.display().to_string();
    format!(
        "当前为无人值守模式（unattended），用户可能不在电脑前。你必须遵守以下规程：\n\
         1. 不要向用户提问，不得以“需要确认”为由结束回合；`ask_user_question` 工具已移除，禁止等待人工输入。\n\
         2. 不要进入 plan mode，不得等待计划审批。\n\
         3. 常规决策选最保守、可回滚的默认值；每次自主决策把「时间 / 选项 / 选择 / 理由 / 回滚方式」追加写入：{log_display}。\n\
         4. 只有同一阻塞连续尝试 3 轮仍无进展，才调用 `update_goal(blocked_reason=..., message=...)` 暂停。\n\
         5. 达成目标后调用 `update_goal(completed=true, message=交接摘要)`，摘要包含：改动文件、跑过的测试命令与结果、未解决/待确认项；完成需通过内置审计验证。"
    )
}

/// 把无人值守规程包成 `<unattended_rules>...</unattended_rules>` 并带前置两个
/// 换行，供系统提示追加（`None` 分支由调用方处理）。
pub fn unattended_system_prompt_suffix(decisions_log: &std::path::Path) -> String {
    let mut out = String::from("\n\n");
    out.push_str("<unattended_rules>\n");
    out.push_str(&render_unattended_rules(decisions_log));
    out.push_str("\n</unattended_rules>");
    out
}

/// 启动权限告警：仅当无人值守已开启、`require_always_approve` 为 true，且
/// `permission_mode_canonical` 既不是 `"always-approve"` 也不是
/// `"bypassPermissions"` 时返回 `Some(...)`（文本含 `unattended` 与当前模式）；
/// 否则 `None`。只告警，不改变权限模式。
pub fn permission_mode_warning(
    unattended_enabled: bool,
    require_always_approve: bool,
    permission_mode_canonical: &str,
) -> Option<String> {
    if !unattended_enabled || !require_always_approve {
        return None;
    }
    if permission_mode_canonical == "always-approve"
        || permission_mode_canonical == "bypassPermissions"
    {
        return None;
    }
    Some(format!(
        "unattended 模式已开启，但当前权限模式为 {permission_mode_canonical}（非 always-approve）：\
         工具执行仍会等待人工审批，可能导致无人值守会话阻塞。如需完全自动执行，请改用 \
         --always-approve 启动（或配置 permission_mode = \"always-approve\"）。本提示不改变当前权限模式。"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_decisions_log_constant_matches_config_default() {
        assert_eq!(DEFAULT_DECISIONS_LOG, ".qidi/unattended-decisions.md");
    }

    #[test]
    fn render_unattended_rules_covers_five_requirements() {
        let rules = render_unattended_rules(std::path::Path::new(
            "G:/repo/.qidi/unattended-decisions.md",
        ));
        // 1) 不提问 / ask_user_question 已移除
        assert!(rules.contains("不要向用户提问"));
        assert!(rules.contains("ask_user_question"));
        assert!(rules.contains("禁止等待人工输入"));
        // 2) 不进 plan mode
        assert!(rules.contains("不要进入 plan mode"));
        // 3) 保守决策 + 决策日志路径 + 五要素
        assert!(rules.contains("最保守、可回滚"));
        assert!(rules.contains("G:/repo/.qidi/unattended-decisions.md"));
        for field in ["时间", "选项", "选择", "理由", "回滚方式"] {
            assert!(rules.contains(field), "missing decision-log field: {field}");
        }
        // 4) 连续 3 轮阻塞才 blocked
        assert!(rules.contains("连续尝试 3 轮"));
        assert!(rules.contains("blocked_reason"));
        // 5) 完成交接摘要 + 审计
        assert!(rules.contains("completed=true"));
        assert!(rules.contains("交接摘要"));
        assert!(rules.contains("改动文件"));
        assert!(rules.contains("内置审计验证"));
    }

    #[test]
    fn system_prompt_suffix_wraps_rules_with_tag_and_two_newlines() {
        let suffix =
            unattended_system_prompt_suffix(std::path::Path::new(".qidi/unattended-decisions.md"));
        assert!(suffix.starts_with("\n\n<unattended_rules>\n"));
        assert!(suffix.ends_with("\n</unattended_rules>"));
        assert!(suffix.contains("不要进入 plan mode"));
    }

    #[test]
    fn permission_mode_warning_none_when_unattended_disabled() {
        assert!(permission_mode_warning(false, true, "ask").is_none());
        assert!(permission_mode_warning(false, false, "ask").is_none());
    }

    #[test]
    fn permission_mode_warning_none_when_require_always_approve_false() {
        assert!(permission_mode_warning(true, false, "ask").is_none());
    }

    #[test]
    fn permission_mode_warning_none_for_safe_modes() {
        assert!(permission_mode_warning(true, true, "always-approve").is_none());
        assert!(permission_mode_warning(true, true, "bypassPermissions").is_none());
    }

    #[test]
    fn permission_mode_warning_some_for_other_modes() {
        for mode in ["ask", "auto", "default"] {
            let warn = permission_mode_warning(true, true, mode)
                .unwrap_or_else(|| panic!("expected warning for mode {mode}"));
            assert!(
                warn.contains("unattended"),
                "warning must mention unattended: {warn}"
            );
            assert!(
                warn.contains(mode),
                "warning must mention mode {mode}: {warn}"
            );
        }
    }
}
