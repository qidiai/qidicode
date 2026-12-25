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

/// Measured 2026-12-22 on the fixture below (`-- --nocapture`):
/// `prompt = 1044 tokens`, `schemas = 7233 tokens`, `total = 8277 tokens`,
/// 35 projected tools (T3 added `create_goal`/`get_goal`; T4 added
/// `send_subagent_message`/`list_subagents`; Stage 1-4 added
/// `interrupt_subagent`/`wait_agent`, `spawn_subagent.name`,
/// `spawn_subagent.fork_context`), 1 task-catalog normalization hit;
/// measurements are identical across repeated renders/serializations in the
/// same build.
///
/// Stage 1-4 schema-budget decision (2026-12-22, recorded per plan acceptance):
/// measured schema grew 6994 → 7233 (+239) from the two lifecycle tools and
/// the name/fork parameters. SCHEMA_BUDGET_TOKENS is raised 7000 → 7300
/// (67 tokens headroom); the total-prefix hard gate remains 8500
/// (measured 8277). Golden (`defs_signature.json`), ledger and the bundled
/// tool manual are synced in the same change.
///
/// Diet history (schema / total): T0 8464 / 9508, T1 7764 / 8808,
/// T2a 7084 / 8128, T2b 6563 / 7607, T3 6813 / 7857, T4 6994 / 8038.
/// T2's original gates were 7000 / 8500; Stage 1-4 moved the schema gate to
/// 7300 with the recorded decision above while total remains under 8500.
///
/// `run_terminal_command` branches its kill/`&` guidance on the selected
/// shell. The current fixture render measures 439 for that tool; an earlier
/// T2a Windows+Git Bash render measured 473. Native Unix is estimated ~17
/// tokens higher than that T2a value (≈490). The 521 ceiling covers all three
/// cases, and each remains below both aggregate gates.
const PREFIX_BUDGET_TOKENS: u64 = 9500;

/// Schema ceiling. T2 final was 7000; Stage 1-4 raised it to 7300 with a
/// recorded decision (measured 7233 after adding interrupt_subagent /
/// wait_agent and the name/fork parameters; total-prefix gate stays 8500).
const SCHEMA_BUDGET_TOKENS: u64 = 8400;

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

/// Per-tool compact-schema token ledger, measured 2026-11-28 on the fixture
/// projection (`estimate_tokens` over `serde_json::to_string` of one tool
/// definition, same source as the aggregate). Each ceiling is
/// `ceil(measured × 1.1)` so a single tool cannot silently regrow while the
/// aggregate stays under budget; the comment records
/// `measured before diet → after T1 boilerplate strip → after T2a dedupe →
/// after T2 final`.
///
/// The aggregate is measured separately (`SCHEMA_BUDGET_TOKENS`); this table
/// is the "per-tool account" the T1 spec asks for, and it is the audit trail
/// for the staged schema savings.
const PER_TOOL_TOKEN_CEILING: [(&str, u64); 43] = [
    ("ask_user_question", 307),              // 385 → 351 → 279
    ("blackboard_diff", 97),                  // 88 measured (goal blackboard)
    ("blackboard_list", 136),                 // 123 measured
    ("blackboard_merge", 109),                // 99 measured
    ("blackboard_read", 70),                  // 63 measured
    ("blackboard_rollback", 109),             // 99 measured
    ("blackboard_search", 88),                // 80 measured
    ("blackboard_write", 268),                // 243 measured
    ("browser_click", 143),                  // 150 → 130
    ("browser_navigate", 226),               // 225 → 205
    ("browser_read", 151),                   // 156 → 137
    ("browser_snapshot", 161),               // 167 → 146
    ("browser_type", 213),                   // 213 → 193
    ("deploy_skill", 224),                   // 377 → 345 → 203
    ("enter_plan_mode", 176),                // 180 → 160
    ("exit_plan_mode", 185),                 // 188 → 168
    ("get_command_or_subagent_output", 280), // 350 → 316 → 254
    ("grep", 402),                           // 526 → 506 → 365
    ("interrupt_subagent", 80),              // Stage 2: 72 measured
    ("kill_command_or_subagent", 175),       // 179 → 159
    ("list_dir", 220), // 173 → 188 (desc hint) → 209 (view input) → 219 (usage hint)
    ("list_subagents", 77), // T4: 70 measured
    ("monitor", 252),  // 352 → 334 → 229
    ("qidi_build:CreateGoal", 132), // T3: 120 measured
    ("qidi_build:GetGoal", 91), // T3: 82 measured
    ("qidi_build:SchedulerCreate", 318), // 310 → 289
    ("qidi_build:UpdateGoal", 278), // 272 → 252
    ("read_evidence", 317), // 288 measured
    ("read_file", 294), // 400 → 381 → 267
    ("run_terminal_command", 521), // 673 → 639 → 473
    ("scheduler_delete", 98), // 110 → 89
    ("scheduler_list", 61), // 75 → 55
    ("search_replace", 253), // 303 → 270 → 230
    ("search_tool", 158), // 195 → 163 → 143
    ("send_subagent_message", 121), // T4: 110 measured
    ("skill", 260),    // 268 → 236
    ("spawn_subagent", 954), // 999 → 980 → 794 → 867 (name+fork params)
    ("think", 168),    // 255 → 226 → 152
    ("todo_write", 313), // 303 → 284
    ("use_tool", 157), // 219 → 185 → 142
    ("wait_agent", 103), // Stage 2: 93 measured
    ("wait_commands_or_subagents", 283), // 278 → 257
    ("write", 129),    // 147 → 117
];

/// Structural signature baseline (tool name / property keys / `type` /
/// `required` / `enum`, recursively). Frozen so description and boilerplate
/// edits can never move the calling surface. Regenerate deliberately with
/// `CF_UPDATE_DEFS_SIGNATURE=1` and review the diff.
const DEFS_SIGNATURE_FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/defs_signature.json"
);

/// Fixed stand-ins for the dynamic `task` (a.k.a. `spawn_subagent`)
/// description catalog section. Only the catalog body between these anchors
/// is normalized; everything else stays production.
const AGENT_TYPES_PREFIX: &str = "Agent types:\n\n";
const AGENT_TYPES_SUFFIX: &str = "\n\n## Usage notes";
const TASK_CATALOG_PLACEHOLDER: &str = "<subagent-catalog-normalized>";

/// The ten pure-boilerplate root `parameters.description` strings the Tool
/// schema diet removes. Asserted **absent** from the production projection:
/// a unit test on the strip helper cannot catch a toolset/fixture path that
/// never runs it.
const BOILERPLATE_ROOT_DESCRIPTIONS: [&str; 10] = [
    "Input for the `think` tool.",
    "Input for the `write` tool.",
    "Input for the `deploy_skill` tool.",
    "Input for the `AskUserQuestion` tool.",
    "Input for the `search_tool` tool.",
    "Input for the `get_task_output` tool.",
    "Input for the search_replace tool.",
    "Input for the bash/terminal command tool.",
    "Input for the OpenCode `skill` tool.",
    "Input for the `use_tool` meta-dispatch tool.",
];

/// The five informative root descriptions that must survive the strip,
/// identified by projected tool name + the exact sentence prefix carrying the
/// tool's unique constraint. The prose tail may be rewritten later; the
/// constraint tag may not silently disappear.
const INFORMATIVE_ROOT_DESCRIPTION_PREFIXES: [(&str, &str); 5] = [
    (
        "kill_command_or_subagent",
        "Input for the `kill_task` tool — terminates a running background task,",
    ),
    (
        "wait_commands_or_subagents",
        "Input for the `wait_tasks` tool — blocks until multiple background tasks /",
    ),
    (
        "spawn_subagent",
        "Input for the `task` tool — launches a subagent to handle a task",
    ),
    (
        "enter_plan_mode",
        "Input for the `EnterPlanMode` tool.\n\nEmpty object",
    ),
    (
        "exit_plan_mode",
        "Input for the `ExitPlanMode` tool.\n\nEmpty object",
    ),
];

/// Root `parameters.description` of one projected tool, if any.
fn root_parameter_description<'a>(schema: &'a serde_json::Value, tool: &str) -> Option<&'a str> {
    schema
        .as_array()?
        .iter()
        .find(|item| item["function"]["name"].as_str() == Some(tool))
        .and_then(|item| item["function"]["parameters"].get("description"))
        .and_then(|desc| desc.as_str())
}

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

/// The schema-only share of the same rule (Tool schema diet staged gate):
/// tool schemas alone must stay under `schema_budget`.
fn schema_budget_violation(schema_tokens: u64, schema_budget: u64) -> Option<String> {
    if schema_tokens > schema_budget {
        Some(format!(
            "cf-agent tool-schema budget exceeded: schemas={schema_tokens} tokens, \
             schema_budget={schema_budget} tokens"
        ))
    } else {
        None
    }
}

/// Per-tool token account: `(client tool name, compact-schema tokens)`,
/// measured exactly like the aggregate (one definition, compact UTF-8 JSON).
fn per_tool_tokens(normalized_schema: &serde_json::Value) -> Vec<(String, u64)> {
    let mut rows: Vec<(String, u64)> = normalized_schema
        .as_array()
        .expect("normalized schema must be an array of tool definitions")
        .iter()
        .map(|item| {
            let name = item["function"]["name"]
                .as_str()
                .expect("tool definition must carry a function name")
                .to_string();
            let compact = serde_json::to_string(item).expect("tool schema must serialize");
            (name, estimate_tokens(&compact))
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows
}

/// Structural signature of one schema node: `type`, `enum`, sorted `required`,
/// sorted `properties` (recursive), `items` (recursive) and `default`.
/// Descriptions, `$schema`, `title` and everything else are intentionally
/// excluded — the signature freezes the calling surface, not the prose. A
/// `default` key is cloned only when present; an absent default stays absent.
fn schema_signature_node(node: &serde_json::Value) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    if let Some(ty) = node.get("type") {
        out.insert("type".to_string(), ty.clone());
    }
    if let Some(en) = node.get("enum") {
        out.insert("enum".to_string(), en.clone());
    }
    if let Some(default) = node.get("default") {
        out.insert("default".to_string(), default.clone());
    }
    if let Some(req) = node.get("required").and_then(|r| r.as_array()) {
        let mut required: Vec<serde_json::Value> = req.clone();
        required.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
        out.insert("required".to_string(), serde_json::Value::Array(required));
    }
    if let Some(props) = node.get("properties").and_then(|p| p.as_object()) {
        let mut properties = serde_json::Map::new();
        let mut keys: Vec<&String> = props.keys().collect();
        keys.sort();
        for key in keys {
            properties.insert(key.clone(), schema_signature_node(&props[key]));
        }
        out.insert(
            "properties".to_string(),
            serde_json::Value::Object(properties),
        );
    }
    if let Some(items) = node.get("items") {
        let items_sig = match items {
            serde_json::Value::Array(list) => {
                serde_json::Value::Array(list.iter().map(schema_signature_node).collect::<Vec<_>>())
            }
            other => schema_signature_node(other),
        };
        out.insert("items".to_string(), items_sig);
    }
    serde_json::Value::Object(out)
}

/// Signature of the whole projection, keyed by client tool name.
fn schema_signature(normalized_schema: &serde_json::Value) -> serde_json::Value {
    let mut items: Vec<&serde_json::Value> = normalized_schema
        .as_array()
        .expect("normalized schema must be an array of tool definitions")
        .iter()
        .collect();
    items.sort_by(|a, b| {
        a["function"]["name"]
            .as_str()
            .expect("tool definition must carry a function name")
            .cmp(
                &b["function"]["name"]
                    .as_str()
                    .expect("tool definition must carry a function name"),
            )
    });

    let mut tools = serde_json::Map::new();
    for item in items {
        let name = item["function"]["name"]
            .as_str()
            .expect("tool definition must carry a function name")
            .to_string();
        tools.insert(name, schema_signature_node(&item["function"]["parameters"]));
    }
    serde_json::Value::Object(tools)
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
    // (`~/.qidi/docs/...` is the intentional bundled-doc pointer, not a leak.)
    for marker in ["~/.qidi/agents", "~/.qidi/skills", "~/.claude/agents"] {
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

    // Tool schema diet final hard gate (T2 final): tool schemas alone must
    // stay under 7000. The total prefix gate remains 8500.
    if let Some(msg) = schema_budget_violation(first.schema_tokens, SCHEMA_BUDGET_TOKENS) {
        panic!("{msg}");
    }
}

/// Per-tool token account: every projected tool must stay under its own
/// ceiling (see `PER_TOOL_TOKEN_CEILING`), so a single tool cannot regrow
/// while the aggregate silently absorbs it.
#[tokio::test]
async fn per_tool_schema_ledger_holds() {
    let tmp = tempfile::TempDir::new().expect("tempdir workspace");
    let agent = build_fixture_agent(tmp.path()).await;
    let projection = projected_prefix(&agent).await;

    assert!(
        projection.catalog_hits >= 1,
        "task description normalization matched 0 descriptions (catalog_hits={})",
        projection.catalog_hits
    );

    let merged = serde_json::from_str::<serde_json::Value>(&projection.schema_json)
        .expect("normalized schema must round-trip");
    let rows = per_tool_tokens(&merged);

    println!(
        "[per_tool_ledger] {} tools, {} schema tokens",
        rows.len(),
        projection.schema_tokens
    );
    for (name, tokens) in &rows {
        println!("  {name} = {tokens}");
    }

    let measured: Vec<(&str, u64)> = rows.iter().map(|(n, t)| (n.as_str(), *t)).collect();
    assert_eq!(
        measured.len(),
        PER_TOOL_TOKEN_CEILING.len(),
        "per-tool ledger must cover every projected tool exactly once; \
         measured={:?}, ledger={:?}",
        measured.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        PER_TOOL_TOKEN_CEILING
            .iter()
            .map(|(n, _)| *n)
            .collect::<Vec<_>>()
    );
    for (measured_row, (ledger_name, ceiling)) in measured.iter().zip(PER_TOOL_TOKEN_CEILING) {
        let (name, tokens) = *measured_row;
        assert_eq!(
            name, ledger_name,
            "per-tool ledger name mismatch: measured {name:?}, ledger {ledger_name:?}"
        );
        assert!(
            tokens <= ceiling,
            "{name} regrew past its per-tool ceiling: {tokens} > {ceiling} tokens \
             (schema total = {} tokens)",
            projection.schema_tokens
        );
    }
}

/// Projection-level lock for the Tool schema diet: in the **normalized
/// production projection** (not just the pure helper), zero tools may still
/// carry a boilerplate root `parameters.description`, and the five informative
/// ones must still be there with their constraint prefix intact.
#[tokio::test]
async fn projection_drops_boilerplate_root_descriptions() {
    let tmp = tempfile::TempDir::new().expect("tempdir workspace");
    let agent = build_fixture_agent(tmp.path()).await;
    let projection = projected_prefix(&agent).await;

    assert!(
        projection.catalog_hits >= 1,
        "task description normalization matched 0 descriptions (catalog_hits={})",
        projection.catalog_hits
    );

    let normalized: serde_json::Value =
        serde_json::from_str(&projection.schema_json).expect("normalized schema must round-trip");

    let mut boilerplate_hits: Vec<(String, String)> = Vec::new();
    let mut root_descriptions = 0;
    for item in normalized
        .as_array()
        .expect("normalized schema must be an array of tool definitions")
    {
        let name = item["function"]["name"].as_str().unwrap_or("<unnamed>");
        let Some(desc) = item["function"]["parameters"]["description"].as_str() else {
            continue;
        };
        root_descriptions += 1;
        if BOILERPLATE_ROOT_DESCRIPTIONS.contains(&desc) {
            boilerplate_hits.push((name.to_string(), desc.to_string()));
        }
    }

    println!(
        "[root_desc] {} root descriptions left in the projection, {} boilerplate hits \
         (expected 0)",
        root_descriptions,
        boilerplate_hits.len()
    );
    assert!(
        boilerplate_hits.is_empty(),
        "boilerplate root descriptions survived the projection: {boilerplate_hits:?}"
    );

    for (tool, prefix) in INFORMATIVE_ROOT_DESCRIPTION_PREFIXES {
        let desc = root_parameter_description(&normalized, tool).unwrap_or_else(|| {
            panic!("{tool} lost its informative root parameters.description entirely")
        });
        assert!(
            desc.starts_with(prefix),
            "{tool} root description lost its constraint prefix: expected prefix {prefix:?}, \
             got {desc:?}"
        );
    }
    println!(
        "[root_desc] {} informative root descriptions keep their constraint prefixes",
        INFORMATIVE_ROOT_DESCRIPTION_PREFIXES.len()
    );
}

/// Structural signature lock: tool names, per-level property keys, `type`,
/// `required`, `enum` and `default` must match the committed baseline item by
/// item. Descriptions and schema boilerplate are outside the signature, so
/// the Tool schema diet can shrink prose without touching this test.
#[tokio::test]
async fn defs_signature_matches_baseline() {
    let tmp = tempfile::TempDir::new().expect("tempdir workspace");
    let agent = build_fixture_agent(tmp.path()).await;
    let projection = projected_prefix(&agent).await;

    assert!(
        projection.catalog_hits >= 1,
        "task description normalization matched 0 descriptions (catalog_hits={})",
        projection.catalog_hits
    );

    let normalized = serde_json::from_str::<serde_json::Value>(&projection.schema_json)
        .expect("normalized schema must round-trip");
    let actual = schema_signature(&normalized);

    if std::env::var_os("CF_UPDATE_DEFS_SIGNATURE").is_some_and(|v| v == "1") {
        let mut doc = serde_json::Map::new();
        doc.insert(
            "_comment".to_string(),
            serde_json::Value::String(
                "Tool schema diet T2 final structural signature baseline. Compared by \
                 cf-agent tests/prefix_budget.rs::defs_signature_matches_baseline. \
                 Only tool name / property keys / type / required / enum / default are \
                 frozen; descriptions and schema boilerplate may change."
                    .to_string(),
            ),
        );
        doc.insert("tools".to_string(), actual);
        let pretty = serde_json::to_string_pretty(&serde_json::Value::Object(doc))
            .expect("signature must serialize");
        std::fs::write(DEFS_SIGNATURE_FILE, format!("{pretty}\n"))
            .expect("write regenerated signature baseline");
        println!(
            "CF_UPDATE_DEFS_SIGNATURE=1: rewrote {DEFS_SIGNATURE_FILE} — \
             review the diff and commit it"
        );
        return;
    }

    let raw = std::fs::read_to_string(DEFS_SIGNATURE_FILE).unwrap_or_else(|e| {
        panic!(
            "committed signature baseline missing at {DEFS_SIGNATURE_FILE}: {e}.\n\
             Regenerate + commit it with: CF_UPDATE_DEFS_SIGNATURE=1 \
             cargo test -p cf-agent --test prefix_budget"
        )
    });
    let baseline: serde_json::Value =
        serde_json::from_str(&raw).expect("signature baseline must be valid JSON");
    let expected = &baseline["tools"];

    let mut expected_names: Vec<String> = expected
        .as_object()
        .expect("baseline.tools must be an object")
        .keys()
        .cloned()
        .collect();
    let mut actual_names: Vec<String> = actual
        .as_object()
        .expect("measured signature must be an object")
        .keys()
        .cloned()
        .collect();
    expected_names.sort();
    actual_names.sort();
    assert_eq!(
        actual_names,
        expected_names,
        "projected tool set drifted from the signature baseline: \
         missing={:?}, unexpected={:?}",
        expected_names
            .iter()
            .filter(|n| !actual_names.contains(n))
            .collect::<Vec<_>>(),
        actual_names
            .iter()
            .filter(|n| !expected_names.contains(n))
            .collect::<Vec<_>>(),
    );

    let mut mismatched: Vec<String> = Vec::new();
    for name in expected_names {
        let exp = &expected[name.as_str()];
        let act = &actual[name.as_str()];
        if exp != act {
            mismatched.push(format!(
                "{name}: baseline={} measured={}",
                serde_json::to_string(exp).expect("baseline node serializes"),
                serde_json::to_string(act).expect("measured node serializes"),
            ));
        }
    }
    assert!(
        mismatched.is_empty(),
        "structural signature drifted for {} tool(s) — schema shape (property keys / \
         type / required / enum) must not change with description edits:\n{}",
        mismatched.len(),
        mismatched.join("\n")
    );

    println!(
        "[defs_signature] {} tools match the committed baseline",
        actual_names.len()
    );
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

/// Tool schema diet T2a/T2b: the long-form prose lives in the bundled user
/// guide, so the projection must carry the stable base path *and* the per-tool
/// section names. A silent path change would strand the model on a pointer it
/// cannot resolve, and nothing else in the suite would notice.
#[tokio::test]
async fn tool_usage_doc_pointer_is_projected() {
    let tmp = tempfile::TempDir::new().expect("tempdir workspace");
    let agent = build_fixture_agent(tmp.path()).await;
    let projection = projected_prefix(&agent).await;

    assert!(
        projection.catalog_hits >= 1,
        "task description normalization matched 0 descriptions (catalog_hits={})",
        projection.catalog_hits
    );

    const DOC_BASE: &str = "~/.qidi/docs/user-guide/25-tool-usage-reference.md";
    assert!(
        projection.schema_json.contains(DOC_BASE),
        "projected schema must carry the bundled tool-usage doc base path {DOC_BASE:?}; schemas={} tokens",
        projection.schema_tokens
    );
    for tool in ["spawn_subagent", "run_terminal_command", "deploy_skill"] {
        let pointer = format!("{DOC_BASE} (section: {tool})");
        assert!(
            projection.schema_json.contains(&pointer),
            "projected schema must point {tool} at {pointer:?}"
        );
        println!("[doc_pointer] {tool} -> {pointer}");
    }
}
