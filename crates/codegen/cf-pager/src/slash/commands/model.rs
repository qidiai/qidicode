//! `/model` (alias `/m`) — switch model + (optionally) reasoning effort.
//! Chained autocomplete: pick a reasoning-supported model → trailing space
//! re-opens the dropdown into a `low|medium|high|xhigh` sub-menu.

use agent_client_protocol as acp;
use cf_shell::sampling::types::supports_reasoning_effort_meta;
use indexmap::IndexMap;

use crate::acp::model_state::ModelState;
use crate::app::actions::Action;
use crate::slash::command::{AppCtx, ArgItem, CommandExecCtx, CommandResult, SlashCommand};
use crate::slash::commands::effort_levels::build_effort_arg_items;

/// Switch the active model (and optionally its reasoning effort).
pub struct ModelCommand;

impl SlashCommand for ModelCommand {
    fn name(&self) -> &str {
        "model"
    }

    fn aliases(&self) -> &[&str] {
        &["m"]
    }

    fn description(&self) -> &str {
        "Switch the active model"
    }

    fn session_scoped(&self) -> bool {
        true
    }

    fn offered_when_session_less(&self) -> bool {
        // The dashboard offers `/model` to pick the model for the next
        // spawned agent (intercepted in `dispatch_dashboard_dispatch_slash`).
        true
    }

    fn usage(&self) -> &str {
        "/model <name> [effort]"
    }

    fn takes_args(&self) -> bool {
        true
    }

    fn args_required(&self) -> bool {
        true
    }

    fn arg_placeholder(&self) -> Option<&str> {
        Some("<model> [effort]")
    }

    fn suggest_args(&self, ctx: &AppCtx, args_query: &str) -> Option<Vec<ArgItem>> {
        if ctx.models.is_empty() {
            return None;
        }

        // Effort phase if input is "<reasoning-model> ", else model phase.
        if let Some(model_id) = detect_effort_phase(ctx.models, args_query) {
            return Some(build_effort_items(ctx.models, &model_id));
        }

        // Source-group phase: the query targets a folded group (e.g. after
        // accepting a "<group> N models" row, whose insert_text is
        // "<group> ") - expand into that group's model rows.
        if let Some(items) = detect_group_phase_items(ctx.models, args_query) {
            return Some(items);
        }
        Some(build_model_items(ctx.models))
    }

    fn run(&self, ctx: &mut CommandExecCtx, args: &str) -> CommandResult {
        let trimmed = args.trim();
        if trimmed.is_empty() {
            return CommandResult::Error("Usage: /model <name> [effort]".into());
        }

        // Prefer an exact full-string catalog match first. Model display names
        // often contain spaces ("Grok 4.5"); if we split on the last token
        // first, a shorter catalog entry ("Grok") would steal the prefix and
        // treat "4.5" as an effort level.
        if let Some(id) = ctx.models.resolve_by_name_or_id(trimmed) {
            return CommandResult::Action(Action::SetDefaultModel(id));
        }

        // Trailing effort token + reasoning model → session-scoped switch
        // (not persisted as default). Resolve via the shared gate so a rejected
        // level (e.g. `none` on grok-4.5) surfaces the effort error with the
        // model's offered ids — not "Unknown model: … none".
        if let Some((prefix, token)) = split_trailing_token(trimmed)
            && let Some(id) = resolve_model(ctx.models, prefix)
            && ctx
                .models
                .available
                .get(&id)
                .map(supports_reasoning_effort)
                .unwrap_or(false)
        {
            return match ctx.models.resolve_effort_for_model(&id, token) {
                Ok(effort) => CommandResult::Action(Action::SwitchModel {
                    model_id: id,
                    effort: Some(effort),
                }),
                Err(err) => CommandResult::Error(err.message()),
            };
        }

        // A source-group label typed directly isn't a model - nudge into
        // the picker's group expansion instead of a confusing Unknown error.
        if is_group_phase(ctx.models, trimmed) {
            return CommandResult::Error(format!(
                "'{trimmed}' is a folded group - expand it in the picker and pick a model"
            ));
        }

        CommandResult::Error(format!("Unknown model: {trimmed}"))
    }
}

/// Look up a model by case-insensitive display name OR model id match.
fn resolve_model(models: &ModelState, name: &str) -> Option<acp::ModelId> {
    models.resolve_by_name_or_id(name)
}

fn supports_reasoning_effort(info: &acp::ModelInfo) -> bool {
    supports_reasoning_effort_meta(info.meta.as_ref())
}

/// Split `args` into `(prefix, last_token)` on the final whitespace run.
/// Returns `None` when there is no interior whitespace to split on. The token is
/// resolved to an effort against the picked model's options by the caller.
fn split_trailing_token(args: &str) -> Option<(&str, &str)> {
    let (prefix, last) = args.rsplit_once(char::is_whitespace)?;
    let prefix = prefix.trim_end();
    if prefix.is_empty() || last.is_empty() {
        return None;
    }
    Some((prefix, last))
}

/// Returns the matched model id when `args_query` is `"<reasoning-model> ..."`.
/// Longest-name-first to disambiguate names that share a prefix.
fn detect_effort_phase(models: &ModelState, args_query: &str) -> Option<acp::ModelId> {
    let mut candidates: Vec<(&acp::ModelId, &str)> = models
        .available
        .iter()
        .filter(|(_, info)| supports_reasoning_effort(info))
        .map(|(id, info)| (id, info.name.as_str()))
        .collect();
    candidates.sort_by_key(|(_, name)| std::cmp::Reverse(name.len()));

    for (id, name) in candidates {
        if args_query.len() > name.len()
            && args_query.is_char_boundary(name.len())
            && args_query[..name.len()].eq_ignore_ascii_case(name)
            && args_query[name.len()..].starts_with(char::is_whitespace)
        {
            return Some(id.clone());
        }
    }
    None
}

/// Read the source-group tag from a model's ACP metadata. The tag is set
/// from `group = "..."` in a `[model.<id>]` config entry (relayed through
/// the `group` key in the model's ACP meta) and folds the model into a
/// single expandable group row in the `/model` picker.
fn group_of(info: &acp::ModelInfo) -> Option<String> {
    info.meta
        .as_ref()?
        .get("group")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// One selectable model row (shared by the flat list and expanded groups).
/// Reasoning models get a trailing space in `insert_text` so the prompt
/// widget chains into the effort sub-menu.
fn model_row(
    id: &acp::ModelId,
    info: &acp::ModelInfo,
    current_id: Option<&acp::ModelId>,
) -> ArgItem {
    let is_current = current_id == Some(id);
    let supports = supports_reasoning_effort(info);

    let display = if is_current {
        format!("{} (current)", info.name)
    } else {
        info.name.clone()
    };

    // Trailing space on reasoning models: signals "more input
    // expected" to the prompt widget so Enter advances to effort
    // phase instead of submitting.
    let insert_text = if supports {
        format!("{} ", info.name)
    } else {
        info.name.clone()
    };

    ArgItem {
        display,
        match_text: info.name.clone(),
        insert_text,
        description: info.description.clone().unwrap_or_default(),
    }
}

/// Read the routing slug from a model's ACP metadata. Set from the model's
/// `model` field (relayed through the `model` key in ACP meta). Models that
/// share a routing slug across different providers (渠道商) fold together in
/// the "by model" view.
fn model_slug_of(info: &acp::ModelInfo) -> String {
    info.meta
        .as_ref()
        .and_then(|m| m.get("model"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| info.name.clone())
}

/// Strip the trailing " (provider)" suffix from a display name to recover the
/// bare model label (e.g. "GLM 5.3 (CodeLy Pool)" -> "GLM 5.3").
fn strip_provider_suffix(name: &str) -> String {
    match name.rsplit_once(" (") {
        Some((prefix, _)) if !prefix.is_empty() => prefix.to_string(),
        _ => name.to_string(),
    }
}

/// A collapsed fold row shared by the provider view ("<label> ▸ N models") and
/// the model view ("<label> ▸ N providers"). `trigger` is the text the picker
/// matches to expand the group; `insert_text` ends with a space so every
/// picker surface (prompt dropdown, ArgPicker modal, dashboard dispatch)
/// chains into the expanded member list.
#[allow(clippy::too_many_arguments)]
fn fold_row(
    display_label: &str,
    trigger: &str,
    count: usize,
    unit: &str,
    has_current: bool,
    member_names: &[String],
    expand_hint: &str,
) -> ArgItem {
    // match_text carries the trigger plus every member name so the fold row
    // still surfaces when the user types any member fragment while collapsed.
    let mut match_text = trigger.to_string();
    for name in member_names {
        match_text.push(' ');
        match_text.push_str(name);
    }
    let count_str = if count == 1 {
        format!("1 {unit}")
    } else {
        format!("{count} {unit}s")
    };
    ArgItem {
        display: format!(
            "{display_label} \u{25B8} {count_str}{}",
            if has_current { " (current)" } else { "" },
        ),
        match_text,
        insert_text: format!("{trigger} "),
        description: expand_hint.to_string(),
    }
}

/// The `/model` picker shows BOTH groupings at once:
///   1. 按渠道商 (by provider) — one collapsed row per source group
///      (`<provider> ▸ N models`); expanding lists that provider's models.
///   2. 按模型 (by model) — one row per routing slug. A slug served by a
///      single provider is a plain selectable row; a slug served by several
///      providers folds into `<model> ▸ N providers`, expanding to pick the
///      provider.
fn build_model_items(models: &ModelState) -> Vec<ArgItem> {
    let current_id = models.current.as_ref();
    let mut items: Vec<ArgItem> = Vec::with_capacity(models.available.len() + 8);

    // ── 按渠道商 (by provider): one fold row per source group ──
    // provider -> (member display names, any-member-is-current), first-appearance order.
    let mut providers: IndexMap<String, (Vec<String>, bool)> = IndexMap::new();
    for (id, info) in &models.available {
        if let Some(provider) = group_of(info) {
            let e = providers
                .entry(provider)
                .or_insert_with(|| (Vec::new(), false));
            e.0.push(info.name.clone());
            e.1 |= current_id == Some(id);
        }
    }
    for (provider, (names, has_current)) in &providers {
        items.push(fold_row(
            provider,
            provider,
            names.len(),
            "model",
            *has_current,
            names,
            "渠道商 / provider — Enter to expand its models",
        ));
    }

    // ── 按模型 (by model): one row per routing slug ──
    // slug (lowercased) -> [(id, info)], first-appearance order.
    let mut slugs: IndexMap<String, Vec<(&acp::ModelId, &acp::ModelInfo)>> = IndexMap::new();
    for (id, info) in &models.available {
        let key = model_slug_of(info).to_ascii_lowercase();
        slugs.entry(key).or_default().push((id, info));
    }
    for (key, members) in &slugs {
        if members.len() == 1 {
            let (id, info) = members[0];
            items.push(model_row(id, info, current_id));
        } else {
            let has_current = members.iter().any(|(id, _)| current_id == Some(*id));
            let label = strip_provider_suffix(&members[0].1.name);
            let names: Vec<String> = members.iter().map(|(_, i)| i.name.clone()).collect();
            items.push(fold_row(
                &label,
                key,
                members.len(),
                "provider",
                has_current,
                &names,
                "模型 / model — Enter to pick a provider",
            ));
        }
    }
    items
}

/// Expanded provider rows: one plain row per member of `label`. Member
/// `match_text` gets a `<sort-key> <label> ` prefix so the controller's
/// fuzzy rank matches the full `<label> <fragment>` query and the
/// alphabetical tiebreak preserves catalog order.
fn group_member_items(models: &ModelState, label: &str) -> Vec<ArgItem> {
    let current_id = models.current.as_ref();
    let lower_label = label.to_ascii_lowercase();
    let mut items: Vec<ArgItem> = Vec::new();
    for (id, info) in models.available.iter() {
        let in_group = group_of(info)
            .map(|g| g.eq_ignore_ascii_case(&lower_label))
            .unwrap_or(false);
        if !in_group {
            continue;
        }
        let mut item = model_row(id, info, current_id);
        let sort_prefix = char::from(b'a' + items.len().min(25) as u8);
        item.match_text = format!("{sort_prefix} {label} {}", item.match_text);
        items.push(item);
    }
    items
}

/// Expanded model rows: one plain row per provider serving `slug_key`.
fn model_member_items(models: &ModelState, slug_key: &str) -> Vec<ArgItem> {
    let current_id = models.current.as_ref();
    let lower = slug_key.to_ascii_lowercase();
    let mut items: Vec<ArgItem> = Vec::new();
    for (id, info) in models.available.iter() {
        if !model_slug_of(info).eq_ignore_ascii_case(&lower) {
            continue;
        }
        let mut item = model_row(id, info, current_id);
        let sort_prefix = char::from(b'a' + items.len().min(25) as u8);
        item.match_text = format!("{sort_prefix} {slug_key} {}", item.match_text);
        items.push(item);
    }
    items
}

/// Distinct provider (source-group) labels in first-appearance order,
/// longest first (so a label that prefixes another wins disambiguation).
fn group_labels(models: &ModelState) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for info in models.available.values() {
        if let Some(label) = group_of(info)
            && !labels.iter().any(|l| l.eq_ignore_ascii_case(&label))
        {
            labels.push(label);
        }
    }
    labels.sort_by_key(|l| std::cmp::Reverse(l.len()));
    labels
}

/// Distinct foldable model slugs (routing slug, lowercased, served by more
/// than one provider), longest first.
fn model_slug_labels(models: &ModelState) -> Vec<String> {
    let mut counts: IndexMap<String, usize> = IndexMap::new();
    for info in models.available.values() {
        *counts
            .entry(model_slug_of(info).to_ascii_lowercase())
            .or_insert(0) += 1;
    }
    let mut labels: Vec<String> = counts
        .into_iter()
        .filter(|(_, c)| *c > 1)
        .map(|(k, _)| k)
        .collect();
    labels.sort_by_key(|l| std::cmp::Reverse(l.len()));
    labels
}

/// Which fold phase an args query targets: a provider group or a model
/// (routing-slug) group.
enum GroupPhase {
    Provider(String),
    Model(String),
}

/// The fold phase an args query targets: the query equals the trigger or
/// starts with `<trigger> ` (case-insensitive). Provider labels are checked
/// before model slugs so an owner label never masquerades as a model slug.
/// `None` = not in a fold phase.
fn group_phase(models: &ModelState, args_query: &str) -> Option<GroupPhase> {
    let trimmed = args_query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    for label in group_labels(models) {
        let ll = label.to_ascii_lowercase();
        if lower == ll || lower.starts_with(&format!("{ll} ")) {
            return Some(GroupPhase::Provider(label));
        }
    }
    for key in model_slug_labels(models) {
        if lower == key || lower.starts_with(&format!("{key} ")) {
            return Some(GroupPhase::Model(key));
        }
    }
    None
}

/// Whether the args query targets a folded group (provider or model).
/// Exported for the ArgPicker chain guard (a fold phase always keeps the
/// picker open) and `/model` run (a bare trigger isn't a model).
pub(crate) fn is_group_phase(models: &ModelState, args_query: &str) -> bool {
    group_phase(models, args_query).is_some()
}

/// Expanded member rows for the current fold phase, or `None` when the query
/// doesn't target a fold (or the fold has no members).
fn detect_group_phase_items(models: &ModelState, args_query: &str) -> Option<Vec<ArgItem>> {
    match group_phase(models, args_query)? {
        GroupPhase::Provider(label) => {
            let items = group_member_items(models, &label);
            if items.is_empty() { None } else { Some(items) }
        }
        GroupPhase::Model(key) => {
            let items = model_member_items(models, &key);
            if items.is_empty() { None } else { Some(items) }
        }
    }
}

/// Title for the ArgPicker modal at the current `/model` phase.
pub(crate) fn picker_phase_title(models: &ModelState, args_query: &str) -> String {
    if detect_effort_phase(models, args_query).is_some() {
        "Pick reasoning effort".to_string()
    } else {
        match group_phase(models, args_query) {
            Some(GroupPhase::Provider(label)) => format!("Pick {label} model"),
            Some(GroupPhase::Model(key)) => format!("Pick provider for {key}"),
            None => "Pick model".to_string(),
        }
    }
}

/// One row per effort level for the `/model` chained effort phase.
/// `insert_text` is `"ModelName high"` so selecting a row completes both tokens.
fn build_effort_items(models: &ModelState, model_id: &acp::ModelId) -> Vec<ArgItem> {
    let info = match models.available.get(model_id) {
        Some(info) => info,
        None => return Vec::new(),
    };
    let model_name = info.name.clone();
    let is_current_model = models.current.as_ref() == Some(model_id);
    let options = models.reasoning_effort_options_for(model_id);
    build_effort_arg_items(
        &options,
        models.reasoning_effort,
        is_current_model,
        |option| format!("{model_name} {}", option.id),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use cf_shell::sampling::types::ReasoningEffort;

    fn model_with_reasoning(id: &str, name: &str) -> (acp::ModelId, acp::ModelInfo) {
        let id = acp::ModelId::new(Arc::from(id));
        let mut meta = serde_json::Map::new();
        meta.insert(
            "supportsReasoningEffort".into(),
            serde_json::Value::Bool(true),
        );
        let info = acp::ModelInfo::new(id.clone(), name.to_string())
            .meta(serde_json::Value::Object(meta).as_object().cloned());
        (id, info)
    }

    fn plain_model(id: &str, name: &str) -> (acp::ModelId, acp::ModelInfo) {
        let id = acp::ModelId::new(Arc::from(id));
        let info = acp::ModelInfo::new(id.clone(), name.to_string());
        (id, info)
    }

    static EMPTY_BUNDLE: crate::app::bundle::BundleState = crate::app::bundle::BundleState {
        has_cache: false,
        version: String::new(),
        personas: Vec::new(),
        roles: Vec::new(),
        agents: Vec::new(),
        skills: Vec::new(),
        persona_details: Vec::new(),
        role_details: Vec::new(),
    };

    fn dummy_exec_ctx(models: &ModelState) -> CommandExecCtx<'_> {
        CommandExecCtx {
            models,
            session_id: None,
            bundle_state: &EMPTY_BUNDLE,
            screen_mode: crate::app::ScreenMode::Inline,
            pager_state: crate::settings::PagerLocalSnapshot {
                multiline_mode: false,
                yolo_mode: false,
                ..crate::settings::PagerLocalSnapshot::default()
            },
        }
    }

    #[test]
    fn split_trailing_token_splits_on_final_whitespace() {
        assert_eq!(
            split_trailing_token("Reasoning X high"),
            Some(("Reasoning X", "high"))
        );
        assert_eq!(
            split_trailing_token("reasoning-x  xhigh"),
            Some(("reasoning-x", "xhigh"))
        );
        // No interior whitespace → nothing to split off.
        assert!(split_trailing_token("reasoning-x-pro").is_none());
    }

    #[test]
    fn empty_query_returns_one_row_per_logical_model() {
        let mut state = ModelState::default();
        let (rid, rinfo) = model_with_reasoning("reasoning-x", "Reasoning X");
        let (pid, pinfo) = plain_model("grok-4.5", "Grok 4.5");
        state.available.insert(rid, rinfo);
        state.available.insert(pid, pinfo);

        let cmd = ModelCommand;
        let ctx = AppCtx {
            models: &state,
            cwd: std::path::Path::new("."),
            has_session_announcements: false,
            screen_mode: crate::app::ScreenMode::Fullscreen,
        };
        let items = cmd.suggest_args(&ctx, "").unwrap();
        assert_eq!(items.len(), 2, "model phase: one row per logical model");

        // Reasoning model has trailing space in insert_text -- this is the
        // signal the prompt widget reads to keep the dropdown open after
        // Enter so the effort sub-menu can render.
        let reasoning = items
            .iter()
            .find(|i| i.match_text == "Reasoning X")
            .unwrap();
        assert_eq!(reasoning.insert_text, "Reasoning X ");

        // Plain model has no trailing space -- Enter commits immediately.
        let plain = items.iter().find(|i| i.match_text == "Grok 4.5").unwrap();
        assert_eq!(plain.insert_text, "Grok 4.5");
    }

    #[test]
    fn trailing_space_after_reasoning_model_enters_effort_phase() {
        let mut state = ModelState::default();
        let (id, info) = model_with_reasoning("reasoning-x", "Reasoning X");
        state.available.insert(id, info);

        let cmd = ModelCommand;
        let ctx = AppCtx {
            models: &state,
            cwd: std::path::Path::new("."),
            has_session_announcements: false,
            screen_mode: crate::app::ScreenMode::Fullscreen,
        };
        // Args query has a trailing space -> effort phase. Items come out
        // ordered xhigh -> low (strongest first) per EFFORT_LEVELS.
        let items = cmd.suggest_args(&ctx, "Reasoning X ").unwrap();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].insert_text, "Reasoning X xhigh");
        assert_eq!(items[1].insert_text, "Reasoning X high");
        assert_eq!(items[2].insert_text, "Reasoning X medium");
        assert_eq!(items[3].insert_text, "Reasoning X low");
        // Display is just the level so the user sees a clean column.
        assert_eq!(items[0].display, "xhigh");
        // match_text carries the sort-key prefix that forces the matcher's
        // alphabetical tiebreak to render rows in EFFORT_LEVELS order.
        assert!(items[0].match_text.starts_with("a "));
        assert!(items[3].match_text.starts_with("d "));
    }

    #[test]
    fn partial_effort_query_still_in_effort_phase() {
        let mut state = ModelState::default();
        let (id, info) = model_with_reasoning("reasoning-x", "Reasoning X");
        state.available.insert(id, info);

        let cmd = ModelCommand;
        let ctx = AppCtx {
            models: &state,
            cwd: std::path::Path::new("."),
            has_session_announcements: false,
            screen_mode: crate::app::ScreenMode::Fullscreen,
        };
        // Still in effort phase; matcher upstream narrows to high / xhigh.
        let items = cmd.suggest_args(&ctx, "Reasoning X h").unwrap();
        assert_eq!(items.len(), 4);
    }

    #[test]
    fn partial_model_query_stays_in_model_phase() {
        let mut state = ModelState::default();
        let (id, info) = model_with_reasoning("reasoning-x", "Reasoning X");
        state.available.insert(id, info);

        let cmd = ModelCommand;
        let ctx = AppCtx {
            models: &state,
            cwd: std::path::Path::new("."),
            has_session_announcements: false,
            screen_mode: crate::app::ScreenMode::Fullscreen,
        };
        // No trailing space, user is still typing the model name.
        let items = cmd.suggest_args(&ctx, "Reason").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].insert_text, "Reasoning X ");
    }

    #[test]
    fn run_parses_model_plus_effort_when_supported() {
        let mut state = ModelState::default();
        let (id, info) = model_with_reasoning("reasoning-x", "Reasoning X");
        state.available.insert(id, info);
        let mut ctx = dummy_exec_ctx(&state);
        let result = ModelCommand.run(&mut ctx, "Reasoning X xhigh");
        match result {
            CommandResult::Action(Action::SwitchModel { model_id, effort }) => {
                assert_eq!(model_id.0.as_ref(), "reasoning-x");
                assert_eq!(effort, Some(ReasoningEffort::Xhigh));
            }
            other => panic!("expected SwitchModel with effort, got {other:?}"),
        }
    }

    #[test]
    fn run_rejects_unoffered_effort_with_effort_error_not_unknown_model() {
        // Regression: previously `resolve_effort_token_for` returned None and
        // the handler fell through to `Unknown model: Reasoning X none`.
        let mut state = ModelState::default();
        let (id, info) = model_with_reasoning("reasoning-x", "Reasoning X");
        state.available.insert(id, info);
        let mut ctx = dummy_exec_ctx(&state);
        let result = ModelCommand.run(&mut ctx, "Reasoning X none");
        match result {
            CommandResult::Error(msg) => {
                assert!(
                    msg.contains("unknown effort level 'none'"),
                    "expected effort error, got {msg}"
                );
                assert!(
                    msg.contains("use one of:"),
                    "expected offered levels in message, got {msg}"
                );
                assert!(
                    !msg.to_lowercase().contains("unknown model"),
                    "must not misreport as unknown model: {msg}"
                );
                let offered = msg.split_once("; ").map(|(_, r)| r).unwrap_or("");
                assert!(
                    !offered.contains("none"),
                    "must not list none as offered: {msg}"
                );
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn run_prefers_full_multi_word_model_name_over_prefix_plus_effort() {
        // Catalog has both "Grok" (reasoning) and "Grok 4.5". `/model Grok 4.5`
        // must select the full name, not treat "4.5" as an effort on "Grok".
        let mut state = ModelState::default();
        let (short_id, short_info) = model_with_reasoning("grok", "Grok");
        let (long_id, long_info) = model_with_reasoning("grok-4.5", "Grok 4.5");
        state.available.insert(short_id, short_info);
        state.available.insert(long_id.clone(), long_info);
        let mut ctx = dummy_exec_ctx(&state);
        let result = ModelCommand.run(&mut ctx, "Grok 4.5");
        match result {
            CommandResult::Action(Action::SetDefaultModel(resolved_id)) => {
                assert_eq!(resolved_id, long_id);
            }
            other => panic!("expected SetDefaultModel(Grok 4.5), got {other:?}"),
        }
    }

    #[test]
    fn run_rejects_effort_for_non_reasoning_model() {
        let mut state = ModelState::default();
        let (id, info) = plain_model("grok-4.5", "Grok 4.5");
        state.available.insert(id, info);
        let mut ctx = dummy_exec_ctx(&state);
        let result = ModelCommand.run(&mut ctx, "Grok 4.5 high");
        // Falls through to "is the whole string a model name?" — which
        // it isn't, so we get an Unknown error.
        assert!(matches!(result, CommandResult::Error(_)));
    }

    /// The bare `/model <name>` form dispatches
    /// `Action::SetDefaultModel(<ModelId>)` instead of the legacy
    /// `Action::SwitchModel { effort: None }`. The dispatcher routes
    /// the typed setter through both `Effect::SwitchModel`
    /// (session-level mutation) AND `Effect::PersistSetting`
    /// (next-session default).
    ///
    /// The payload is the typed `acp::ModelId` (resolved at the slash
    /// boundary), not a String.
    #[test]
    fn run_bare_model_name_dispatches_set_default_model() {
        let mut state = ModelState::default();
        let (id, info) = plain_model("grok-4.5", "Grok 4.5");
        state.available.insert(id.clone(), info);
        let mut ctx = dummy_exec_ctx(&state);
        let result = ModelCommand.run(&mut ctx, "Grok 4.5");
        match result {
            CommandResult::Action(Action::SetDefaultModel(resolved_id)) => {
                assert_eq!(resolved_id, id);
            }
            other => panic!("expected Action::SetDefaultModel(<id>), got {other:?}"),
        }
    }

    /// Case-insensitive matching against the catalog: `/model grok 4.5`
    /// resolves to the same `ModelId` as `/model Grok 4.5`.
    #[test]
    fn run_set_default_model_resolves_case_insensitively() {
        let mut state = ModelState::default();
        let (id, info) = plain_model("grok-4.5", "Grok 4.5");
        state.available.insert(id.clone(), info);
        let mut ctx = dummy_exec_ctx(&state);
        let result = ModelCommand.run(&mut ctx, "grok 4.5");
        match result {
            CommandResult::Action(Action::SetDefaultModel(resolved_id)) => {
                assert_eq!(resolved_id, id);
            }
            other => panic!("expected Action::SetDefaultModel(<id>), got {other:?}"),
        }
    }

    fn model_ctx(models: &ModelState) -> AppCtx<'_> {
        AppCtx {
            models,
            cwd: std::path::Path::new("."),
            has_session_announcements: false,
            screen_mode: crate::app::ScreenMode::Fullscreen,
        }
    }

    fn grouped_model(id: &str, name: &str, group: &str) -> (acp::ModelId, acp::ModelInfo) {
        let id = acp::ModelId::new(Arc::from(id));
        let mut meta = serde_json::Map::new();
        meta.insert(
            "group".to_string(),
            serde_json::Value::String(group.to_string()),
        );
        (
            id.clone(),
            acp::ModelInfo::new(id, name.to_string()).meta(Some(meta)),
        )
    }

    /// A model carrying both a routing slug (`model` meta) and a provider
    /// group (`group` meta) — the shape produced for relay/catalog entries.
    fn relay_model(
        id: &str,
        name: &str,
        slug: &str,
        group: &str,
    ) -> (acp::ModelId, acp::ModelInfo) {
        let id = acp::ModelId::new(Arc::from(id));
        let mut meta = serde_json::Map::new();
        meta.insert(
            "model".to_string(),
            serde_json::Value::String(slug.to_string()),
        );
        meta.insert(
            "group".to_string(),
            serde_json::Value::String(group.to_string()),
        );
        (
            id.clone(),
            acp::ModelInfo::new(id, name.to_string()).meta(Some(meta)),
        )
    }

    #[test]
    fn grouped_models_fold_into_one_row() {
        let mut state = ModelState::default();
        let (pid, pinfo) = plain_model("grok-4.5", "Grok 4.5");
        let (w1, w1i) = grouped_model("wb-hy3", "wb-hy3", "workbuddy");
        let (w2, w2i) = grouped_model("wb-glm-5.3", "wb-glm-5.3", "workbuddy");
        state.available.insert(pid, pinfo);
        state.available.insert(w1, w1i);
        state.available.insert(w2, w2i);

        let cmd = ModelCommand;
        let items = cmd.suggest_args(&model_ctx(&state), "").unwrap();
        // 按渠道商 first: one fold row per provider.
        let provider_row = &items[0];
        assert!(
            provider_row.display.contains("workbuddy"),
            "got: {}",
            provider_row.display
        );
        assert!(
            provider_row.display.contains("2 models"),
            "got: {}",
            provider_row.display
        );
        assert_eq!(provider_row.insert_text, "workbuddy ");
        assert!(provider_row.match_text.contains("wb-hy3"));
        assert!(provider_row.match_text.contains("wb-glm-5.3"));
        // 按模型: each single-provider slug renders as a plain selectable row.
        let displays: Vec<&str> = items.iter().map(|i| i.display.as_str()).collect();
        assert!(displays.contains(&"Grok 4.5"), "got: {displays:?}");
        assert!(displays.contains(&"wb-hy3"), "got: {displays:?}");
        assert!(displays.contains(&"wb-glm-5.3"), "got: {displays:?}");
    }

    #[test]
    fn group_query_expands_members() {
        let mut state = ModelState::default();
        let (pid, pinfo) = plain_model("grok-4.5", "Grok 4.5");
        let (w1, w1i) = grouped_model("wb-hy3", "wb-hy3", "workbuddy");
        let (w2, w2i) = grouped_model("wb-kimi-k2.7", "wb-kimi-k2.7", "workbuddy");
        state.available.insert(pid, pinfo);
        state.available.insert(w1, w1i);
        state.available.insert(w2, w2i);

        let cmd = ModelCommand;
        for q in ["workbuddy", "workbuddy ", "workbuddy glm", "WorkBuddy"] {
            let items = cmd
                .suggest_args(&model_ctx(&state), q)
                .unwrap_or_else(|| panic!("query {q:?} should expand the group"));
            assert_eq!(items.len(), 2, "query {q:?}");
            assert!(items.iter().all(|i| i.display.starts_with("wb-")));
            // Prefixed match_text keeps controller ranking working against
            // the full "<label> <fragment>" query.
            assert!(items[0].match_text.starts_with("a workbuddy "));
        }
    }

    #[test]
    fn unrelated_fragment_keeps_group_collapsed() {
        let mut state = ModelState::default();
        let (pid, pinfo) = plain_model("grok-4.5", "Grok 4.5");
        let (wid, winfo) = grouped_model("wb-kimi-k2.7", "wb-kimi-k2.7", "workbuddy");
        state.available.insert(pid, pinfo);
        state.available.insert(wid, winfo);

        // "kimi" is neither a provider label nor a multi-provider slug: still
        // the full collapsed list (caller's matcher surfaces rows via match_text).
        let cmd = ModelCommand;
        let items = cmd.suggest_args(&model_ctx(&state), "kimi").unwrap();
        assert!(
            items[0].display.contains("workbuddy"),
            "got: {}",
            items[0].display
        );
        assert!(
            items[0].display.contains("1 model"),
            "got: {}",
            items[0].display
        );
        assert!(items[0].match_text.contains("wb-kimi-k2.7"));
        let displays: Vec<&str> = items.iter().map(|i| i.display.as_str()).collect();
        assert!(displays.contains(&"Grok 4.5"), "got: {displays:?}");
    }

    #[test]
    fn model_first_folds_multi_provider_slug() {
        // Same routing slug "glm-5.3" served by 3 providers -> one model fold row.
        let mut state = ModelState::default();
        let (a, ai) = relay_model(
            "relay-a-glm",
            "GLM 5.3 (CodeLy Pool)",
            "glm-5.3",
            "CodeLy Pool",
        );
        let (b, bi) = relay_model("relay-b-glm", "GLM 5.3 (ApiGoto)", "glm-5.3", "ApiGoto");
        let (c, ci) = relay_model(
            "lan-glm",
            "CodeLy Glm 5.3 (LAN 222)",
            "glm-5.3",
            "CodeLy LAN 222",
        );
        state.available.insert(a, ai);
        state.available.insert(b, bi);
        state.available.insert(c, ci);

        let cmd = ModelCommand;
        let items = cmd.suggest_args(&model_ctx(&state), "").unwrap();
        let model_row = items
            .iter()
            .find(|i| i.insert_text == "glm-5.3 ")
            .unwrap_or_else(|| panic!("no model fold row in {items:?}"));
        assert!(
            model_row.display.contains("3 providers"),
            "got: {}",
            model_row.display
        );
        assert!(model_row.match_text.contains("GLM 5.3 (CodeLy Pool)"));
        assert!(model_row.match_text.contains("GLM 5.3 (ApiGoto)"));

        // Expanding the slug lists each provider as a selectable row.
        let expanded = cmd
            .suggest_args(&model_ctx(&state), "glm-5.3 ")
            .unwrap_or_else(|| panic!("slug should expand"));
        assert_eq!(expanded.len(), 3, "got: {expanded:?}");
        assert!(
            expanded
                .iter()
                .all(|i| i.display.to_lowercase().contains("glm 5.3")),
            "got: {expanded:?}"
        );

        // run() rejects the bare slug as a folded trigger.
        let mut ctx = dummy_exec_ctx(&state);
        match ModelCommand.run(&mut ctx, "glm-5.3") {
            CommandResult::Error(msg) => assert!(msg.contains("folded group"), "got: {msg}"),
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn provider_label_expands_before_model_slug() {
        // A provider label is matched before any model slug, even when a slug
        // shares the label as a prefix ("amd" provider vs "amd/d3" slug).
        let mut state = ModelState::default();
        let (a, ai) = relay_model("r-a", "D3 (AMD)", "d3", "AMD");
        let (b, bi) = relay_model("r-b", "D3 Prefixed (AMD)", "amd/d3", "AMD");
        state.available.insert(a, ai);
        state.available.insert(b, bi);

        let cmd = ModelCommand;
        let items = cmd.suggest_args(&model_ctx(&state), "AMD").unwrap();
        assert_eq!(items.len(), 2, "got: {items:?}");
        assert!(items.iter().all(|i| i.display.contains("D3")));
    }

    #[test]
    fn group_row_marks_current_and_run_rejects_bare_label() {
        let mut state = ModelState::default();
        let (pid, pinfo) = plain_model("grok-4.5", "Grok 4.5");
        let (wid, winfo) = grouped_model("wb-hy3", "wb-hy3", "workbuddy");
        state.available.insert(pid, pinfo);
        state.available.insert(wid.clone(), winfo);
        state.current = Some(wid);

        let cmd = ModelCommand;
        let items = cmd.suggest_args(&model_ctx(&state), "").unwrap();
        let provider_row = items
            .iter()
            .find(|i| i.display.contains("workbuddy"))
            .expect("provider fold row");
        assert!(
            provider_row.display.contains("(current)"),
            "got: {}",
            provider_row.display
        );

        let mut ctx = dummy_exec_ctx(&state);
        match ModelCommand.run(&mut ctx, "workbuddy") {
            CommandResult::Error(msg) => assert!(msg.contains("folded group"), "got: {msg}"),
            other => panic!("expected Error, got {other:?}"),
        }
    }
}
