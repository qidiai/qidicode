//! Deterministic Chinese heuristic for auto-entering goal mode from an
//! ordinary user prompt (spec 2026-12-21 T2 §2). Pure function — no
//! network, no model — so every rule is unit-testable.

/// 显式中文目标前缀：命中即视为目标消息（objective 取 trim 后原文）。
const EXPLICIT_PREFIXES: &[&str] = &[
    "目标：",
    "目标:",
    "目标是",
    "我的目标",
    "今日目标",
    "今晚目标",
    "本晚目标",
];

/// 多步任务启发式的动作动词（至少命中一个）。
const ACTION_VERBS: &[&str] = &[
    "完成", "推进", "修复", "实现", "重构", "优化", "补齐", "开发", "迁移", "排查", "处理", "搞定",
    "做完", "解决", "新增", "升级",
];

/// 多步/验收/持续信号（至少命中一个）。
const MULTI_STEP_SIGNALS: &[&str] = &[
    "并",
    "然后",
    "直到",
    "全部",
    "所有",
    "测试",
    "验证",
    "验收",
    "文档",
    "不要问",
    "不许问",
    "自动",
    "持续",
    "完成前",
    "回到",
    "通过后",
];

/// 多步任务启发式的最小字符数（`chars().count()`，非字节数）。
const MIN_CHARS: usize = 24;

/// 判断普通用户消息是否应自动进入目标模式；命中返回 objective 原文
/// （trim 后），否则 `None`。规则（spec T2 §2，全部可单测）：
/// 1. 空串或 `/` 开头（slash 命令）→ `None`；
/// 2. 显式中文前缀（`目标：` 等）→ `Some(原文)`；
/// 3. 否则需同时满足：字符数 ≥ 24、含至少一个动作动词、含至少一个
///    多步/验收/持续信号 → `Some(原文)`；
/// 4. 其他 → `None`。
pub fn detect_goal_objective(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return None;
    }
    if EXPLICIT_PREFIXES.iter().any(|p| trimmed.starts_with(p)) {
        return Some(trimmed.to_string());
    }
    let has_verb = ACTION_VERBS.iter().any(|v| trimmed.contains(v));
    let has_signal = MULTI_STEP_SIGNALS.iter().any(|s| trimmed.contains(s));
    if trimmed.chars().count() >= MIN_CHARS && has_verb && has_signal {
        return Some(trimmed.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_prefix_hits() {
        for prefix in [
            "目标：今晚把 quant-platform 的后端测试全部跑绿并更新交接文档",
            "目标:修 A",
            "目标是把发布流水线跑通",
            "我的目标：升级依赖",
            "今日目标：完成回归",
            "今晚目标：修复登录",
            "本晚目标：补齐文档",
        ] {
            assert!(
                detect_goal_objective(prefix).is_some(),
                "explicit prefix must hit: {prefix}"
            );
        }
        // 返回 trim 后原文。
        assert_eq!(
            detect_goal_objective(
                "  目标：今晚把 quant-platform 的后端测试全部跑绿并更新交接文档\n"
            )
            .as_deref(),
            Some("目标：今晚把 quant-platform 的后端测试全部跑绿并更新交接文档")
        );
    }

    #[test]
    fn multi_step_heuristic_hits() {
        // 39 字 ≥ 24，含动作动词「修复/补齐」+ 信号「并/直到/测试/全部」。
        let text = "帮我把 quant-platform 的订单模块修复，并补齐测试，直到全部通过";
        assert!(
            text.chars().count() >= 24,
            "spec pins this example at >=24 chars"
        );
        assert_eq!(
            detect_goal_objective(text).as_deref(),
            Some(text),
            "39-char multi-step task must hit (修复 + 并/直到/测试/全部)"
        );
    }

    #[test]
    fn short_qa_misses() {
        assert!(detect_goal_objective("这个函数干嘛用的").is_none());
        assert!(detect_goal_objective("帮我看看这个 bug").is_none());
        assert!(detect_goal_objective("你好").is_none());
        assert!(detect_goal_objective("").is_none());
        assert!(detect_goal_objective("   ").is_none());
    }

    #[test]
    fn slash_command_misses() {
        assert!(detect_goal_objective("/goal 修 X").is_none());
        assert!(detect_goal_objective("/").is_none());
    }

    #[test]
    fn long_chitchat_without_verb_or_signal_misses() {
        // ≥24 字但既无动作动词也无多步信号 → 不触发（措辞同时避开
        // 「并/全部/自动」等单字信号）。
        let chitchat = "我昨天去了一家很不错的餐厅吃饭，感觉环境和服务态度都很好，下次还会再去";
        assert!(chitchat.chars().count() >= 24);
        assert!(
            !ACTION_VERBS.iter().any(|v| chitchat.contains(v)),
            "test fixture must not contain any action verb"
        );
        assert!(
            !MULTI_STEP_SIGNALS.iter().any(|s| chitchat.contains(s)),
            "test fixture must not contain any multi-step signal"
        );
        assert!(
            detect_goal_objective(chitchat).is_none(),
            "long chitchat without verb/signal must not hit"
        );
        // 有动词但无信号（短句）→ 不触发（长度不足）。
        assert!(detect_goal_objective("修复").is_none());
        // 有信号但无动词（短句）→ 不触发。
        assert!(detect_goal_objective("全部").is_none());
    }

    #[test]
    fn heuristic_requires_both_verb_and_signal_when_long() {
        // ≥24 字 + 动词「修复」，但信号列表（并/然后/直到/全部/所有/测试/…）
        // 一个都不含 → None。注意避开「做完」中的「完」（同时是动作动词
        // 与信号「完成前」的子串风险），用不含任何信号的措辞。
        let no_signal = "我已经把 quant-platform 的订单模块修复好了明天再检查一遍行不行";
        assert!(no_signal.chars().count() >= 24);
        assert!(ACTION_VERBS.iter().any(|v| no_signal.contains(v)));
        assert!(
            !MULTI_STEP_SIGNALS.iter().any(|s| no_signal.contains(s)),
            "test fixture must not contain any multi-step signal"
        );
        assert!(
            detect_goal_objective(no_signal).is_none(),
            "long text with verb but no multi-step signal must not hit"
        );
    }
}
