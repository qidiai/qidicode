//! B3/E1-A prefix-budget gate.
//!
//! Pins the deterministic token floor of `(system prompt + builtin tool
//! schemas)` for the **effective** `qidi-build-plan` projection, so silent
//! prompt/schema growth trips a fast unit test long before it burns a model
//! call.
//!
//! Projection source of truth (per B3 spec §三/§四):
//! `AgentDefinition::qidi_build_plan()` → `AgentBuilder::build()`, i.e. the
//! post-builder view with dynamic tool injection/filtering applied — NOT the
//! declared preset and NOT `workspace_qidi_build_toolset()`.
//!
//! Scope: the cf-agent rendering surface only. The shell-injected
//! `<user_info>`, AGENTS.md and skills catalog content are excluded by the
//! fixture (agents_md off, skill discovery off, memory off, no MCP, no
//! optional backends), so the budget is the cf-agent prefix floor.

use std::path::Path;
use std::sync::Arc;

use cf_agent::{Agent, AgentBuilder, AgentDefinition, PromptContext};
use cf_token_estimation::estimate_tokens;
use cf_tools::computer::local::LocalTerminalBackend;
use cf_tools::notification::ToolNotificationHandle;

/// Measured 2026-11-26 on the fixture below (`-- --nocapture`):
/// `prompt = 1044 tokens`, `schemas = 8464 tokens`, `total = 9508 tokens`,
/// 29 projected tools, 1 task-catalog normalization hit; measurements are
/// identical across repeated renders/serializations in the same build.
/// Formula: `ceil(total × 1.1 / 500) × 500` = `ceil(10458.8 / 500) × 500`
/// = `21 × 500` = `10500`.
const PREFIX_BUDGET_TOKENS: u64 = 10500;

/// Anti-degenerate floor for the projected tool set. The measured projection
/// (2026-11-26) exposes 29 builtin tools; 20 leaves headroom for legitimate
/// filtering while still vetoing an empty/near-empty projection.
const MIN_PROJECTED_TOOLS: usize = 20;

/// Invariant tools the projection must always contain (plan-mode trio +
/// `think`; names come from the production schema, asserted as membership —
/// the projection itself is always sourced from the builder, never hand-typed).
const REQUIRED_TOOLS: [&str; 4] = [
    "think",
    "enter_plan_mode",
    "exit_plan_mode",
    "ask_user_question",
];

/// Fixed stand-ins for the dynamic `task` (a.k.a. `spawn_subagent`)
/// description catalog section. Only the catalog body between these anchors
/// is normalized; everything else stays production.
const AGENT_TYPES_PREFIX: &str = "Agent types:\n\n";
const AGENT_TYPES_SUFFIX: &str = "\n\n## Usage notes";
const TASK_CATALOG_PLACEHOLDER: &str = "<subagent-catalog-normalized>";

/// Build the fixture agent through the production pipeline.
///
/// Fixture (B3 spec §["投影口径裁决"]): tempdir workspace, `agents_md=false`,
/// `discover_skills=false`, no preloaded skills, no MCP, memory off, no
/// optional backends, subagents explicitly enabled so the `task` face is
/// included in the projection.
async fn build_fixture_agent(workspace: &Path) -> Agent {
    let mut def = AgentDefinition::qidi_build_plan();
    // Builder defaults would discover AGENTS.md / skills for this `true`
    // pair; the fixture must exclude them (they are shell-injected content).
    def.agents_md = false;
    def.discover_skills = false;
    AgentBuilder::new(
        workspace.to_path_buf(),
        Arc::new(LocalTerminalBackend::new()),
        ToolNotificationHandle::noop(),
    )
    .from_definition(def)
    .with_subagents_enabled(true)
    .build()
    .await
    .expect("fixture agent must build through the production pipeline")
}

/// Clone the production `PromptContext` and pin every dynamic field to a
/// fixture constant. `build_timestamp_utc` is not rendered by
/// `Placeholders`, but pinning it keeps any future serialization stable.
fn fixture_prompt_context(agent: &Agent) -> PromptContext {
    let mut ctx = agent.prompt_context().clone();
    ctx.build_timestamp_utc = "2026-01-01T00:00:00+00:00".to_string();
    ctx.os_name = Some("linux".to_string());
    ctx.shell_path = Some("/bin/bash".to_string());
    ctx.working_directory = Some("/workspace".to_string());
    ctx.current_date = Some("2026-01-01".to_string());
    ctx
}

/// Replace the dynamic subagent catalog inside the `task` tool description
/// with a fixed placeholder.
///
/// Runs on the **deserialized** schema layer (`serde_json::Value`), where
/// string values hold real newlines instead of JSON escape sequences, so the
/// anchors match the production layout literally. Only the catalog body
/// between the anchors is replaced — the rest of the description (usage
/// notes, resume semantics, isolation) is left untouched, and no other tool
/// description is normalized.
///
/// Returns the number of descriptions patched; the caller must assert it is
/// non-zero (zero matches means the anchor layout changed and the fixture is
/// silently under-normalized).
fn normalize_task_catalog(schema: &mut serde_json::Value) -> usize {
    let mut hits = 0;
    let Some(items) = schema.as_array_mut() else {
        return 0;
    };
    for item in items.iter_mut() {
        let Some(desc) = item["function"]["description"].as_str() else {
            continue;
        };
        let Some(start) = desc.find(AGENT_TYPES_PREFIX) else {
            continue;
        };
        let body_start = start + AGENT_TYPES_PREFIX.len();
        let Some(rel_end) = desc[body_start..].find(AGENT_TYPES_SUFFIX) else {
            continue;
        };
        let body_end = body_start + rel_end;
        let mut patched = String::with_capacity(desc.len());
        patched.push_str(&desc[..body_start]);
        patched.push_str(TASK_CATALOG_PLACEHOLDER);
        patched.push_str(&desc[body_end..]);
        item["function"]["description"] = serde_json::Value::String(patched);
        hits += 1;
    }
    hits
}

/// Single budget rule shared by the production assert and the
/// `prefix_budget_gate_fires` reverse test, so the gate cannot drift from
/// the message format.
fn budget_violation(prompt_tokens: u64, schema_tokens: u64, budget: u64) -> Option<String> {
    let total = prompt_tokens + schema_tokens;
    if total > budget {
        Some(format!(
            "cf-agent prefix budget exceeded: prompt={prompt_tokens} tokens, \
             schemas={schema_tokens} tokens, total={total} tokens, budget={budget} tokens"
        ))
    } else {
        None
    }
}

/// One full production projection: render the prompt, fetch the builtin
/// schemas, normalize the task catalog, measure with `estimate_tokens`.
struct Projection {
    prompt: String,
    schema_json: String,
    prompt_tokens: u64,
    schema_tokens: u64,
    tool_names: Vec<String>,
    catalog_hits: usize,
}

async fn projected_prefix(agent: &Agent) -> Projection {
    let ctx = fixture_prompt_context(agent);
    let prompt = ctx
        .render(agent.tool_bridge())
        .await
        .expect("PromptContext::render returned None");

    let defs = agent.tool_definitions_builtins_only().await;
    let tool_names: Vec<String> = defs.iter().map(|d| d.function.name.clone()).collect();
    let mut schema_value = serde_json::to_value(&defs).expect("tool schemas must serialize");
    let catalog_hits = normalize_task_catalog(&mut schema_value);
    // Compact UTF-8 JSON only — pretty printing would inflate the measurement.
    let schema_json = serde_json::to_string(&schema_value).expect("tool schemas must serialize");

    Projection {
        prompt_tokens: estimate_tokens(&prompt),
        schema_tokens: estimate_tokens(&schema_json),
        prompt,
        schema_json,
        tool_names,
        catalog_hits,
    }
}

/// Volatile markers that must not survive the fixture: the real tempdir
/// workspace path, the real user home directory, and today's date. The
/// literal template string `~/.qidi/docs/user-guide/` is intentionally NOT in
/// this list (it is static prompt content); the `~/.qidi` / `~/.claude`
/// catalog-path check applies to the schema only.
fn volatile_markers(workspace: &Path) -> Vec<String> {
    let mut markers = vec![workspace.to_string_lossy().into_owned()];
    if let Some(home) = dirs::home_dir() {
        markers.push(home.to_string_lossy().into_owned());
    }
    markers.push(chrono::Local::now().format("%Y-%m-%d").to_string());
    markers
}

#[tokio::test]
async fn prefix_budget_gate_holds() {
    let tmp = tempfile::TempDir::new().expect("tempdir workspace");
    let agent = build_fixture_agent(tmp.path()).await;

    let first = projected_prefix(&agent).await;
    let second = projected_prefix(&agent).await;

    let total = first.prompt_tokens + first.schema_tokens;
    let total2 = second.prompt_tokens + second.schema_tokens;
    println!(
        "[prefix_budget] prompt={} tokens, schemas={} tokens, total={} tokens, \
         budget={} tokens, tools={}, catalog_hits={}",
        first.prompt_tokens,
        first.schema_tokens,
        total,
        PREFIX_BUDGET_TOKENS,
        first.tool_names.len(),
        first.catalog_hits,
    );

    // Rule 8: the task catalog normalization must actually fire.
    assert!(
        first.catalog_hits >= 1,
        "task description normalization matched 0 descriptions; the \
         'Agent types:' / '## Usage notes' anchor layout may have changed \
         (hits={})",
        first.catalog_hits
    );

    // Rule 7: two renders/serializations in the same test must agree.
    assert_eq!(
        (first.prompt_tokens, first.schema_tokens),
        (second.prompt_tokens, second.schema_tokens),
        "two renders/serializations must produce identical measurements; \
         first(prompt={}, schemas={}), second(prompt={}, schemas={})",
        first.prompt_tokens,
        first.schema_tokens,
        second.prompt_tokens,
        second.schema_tokens,
    );
    assert_eq!(
        total, total2,
        "two renders/serializations must produce identical totals; \
         first total={total}, second total={total2}"
    );

    // Rule 7: no volatile fixtures may survive in prompt or schema.
    for marker in volatile_markers(tmp.path()) {
        assert!(
            !first.prompt.contains(&marker),
            "rendered prompt must not contain volatile marker {marker:?}: \
             prompt={} tokens",
            first.prompt_tokens
        );
        assert!(
            !first.schema_json.contains(&marker),
            "normalized schema must not contain volatile marker {marker:?}: \
             schemas={} tokens",
            first.schema_tokens
        );
    }
    // The catalog is the one place home-directory paths can leak in via
    // discovered user agents; it must be gone after normalization.
    for marker in ["~/.qidi", "~/.claude"] {
        assert!(
            !first.schema_json.contains(marker),
            "normalized schema must not retain agent-catalog home marker \
             {marker:?}: schemas={} tokens",
            first.schema_tokens
        );
    }

    // Rule 9: anti-degenerate invariants on the projection.
    assert!(
        first.tool_names.len() >= MIN_PROJECTED_TOOLS,
        "projected tool count must be >= {MIN_PROJECTED_TOOLS}, got {} (tools={:?}); \
         prompt={} tokens, schemas={} tokens",
        first.tool_names.len(),
        first.tool_names,
        first.prompt_tokens,
        first.schema_tokens,
    );
    for required in REQUIRED_TOOLS {
        assert!(
            first.tool_names.iter().any(|n| n == required),
            "projection must contain {required:?}; got tools={:?}; \
             prompt={} tokens, schemas={} tokens",
            first.tool_names,
            first.prompt_tokens,
            first.schema_tokens,
        );
    }

    // Rules 4-6: budget gate via the shared `budget_violation` rule.
    if let Some(msg) = budget_violation(
        first.prompt_tokens,
        first.schema_tokens,
        PREFIX_BUDGET_TOKENS,
    ) {
        panic!("{msg}");
    }
}

/// Reverse test: lowering the budget below the measured total must make the
/// gate fire with a message carrying all three numbers.
#[tokio::test]
async fn prefix_budget_gate_fires() {
    let tmp = tempfile::TempDir::new().expect("tempdir workspace");
    let agent = build_fixture_agent(tmp.path()).await;
    let projection = projected_prefix(&agent).await;
    let total = projection.prompt_tokens + projection.schema_tokens;

    let msg = budget_violation(
        projection.prompt_tokens,
        projection.schema_tokens,
        total - 1,
    )
    .expect("budget = total - 1 must trip the gate");
    println!(
        "[prefix_budget_fires] prompt={} tokens, schemas={} tokens, total={} tokens; msg={}",
        projection.prompt_tokens, projection.schema_tokens, total, msg
    );

    for needle in [
        format!("prompt={}", projection.prompt_tokens),
        format!("schemas={}", projection.schema_tokens),
        format!("total={total}"),
    ] {
        assert!(
            msg.contains(&needle),
            "violation message must include {needle:?}; got: {msg}"
        );
    }
    assert!(
        budget_violation(projection.prompt_tokens, projection.schema_tokens, total).is_none(),
        "budget equal to total must exactly hold: prompt={} tokens, schemas={} tokens, \
         total={total} tokens",
        projection.prompt_tokens,
        projection.schema_tokens,
    );
}
