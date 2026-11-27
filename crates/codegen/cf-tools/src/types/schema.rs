//! Helper schema types for JSON Schema generation.
use serde::Deserialize;
/// Schema helper for integers - produces clean integer schema without extra fields.
/// By default schemars adds "format": "uint" and "minimum": 0.0 which we don't want.
///
/// Use with `#[schemars(with = "GrokIntegerSchema")]` on `Option<usize>` fields.
pub struct GrokIntegerSchema;
impl schemars::JsonSchema for GrokIntegerSchema {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "grok_integer_schema".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type" : "integer" })
    }
}
/// Largest whole value exactly representable as `f64` (2^53). JSON floats above this
/// cannot be converted to integers without rounding ambiguity.
const F64_EXACT_INTEGER_LIMIT: f64 = 9_007_199_254_740_992.0;
/// Parse a string as `f64`, producing a uniform error message on failure.
fn parse_string_to_f64(s: &str) -> Result<f64, String> {
    s.parse()
        .map_err(|_| format!("expected number, got string \"{s}\""))
}
/// Parse a whole `f64` (positive or negative) into `i64`. Rejects non-finite,
/// fractional, and values outside the exact-integer precision range.
fn parse_lenient_whole_f64(f: f64) -> Result<i64, String> {
    if !f.is_finite() {
        return Err("expected finite number".into());
    }
    if f == 0.0 {
        return Ok(0);
    }
    if f.fract() != 0.0 {
        return Err(format!("expected whole number, got {f}"));
    }
    if f.abs() > F64_EXACT_INTEGER_LIMIT {
        return Err(format!(
            "number {f} exceeds f64 integer precision (whole floats above {F64_EXACT_INTEGER_LIMIT} may be inaccurate)"
        ));
    }
    if f > i64::MAX as f64 || f < i64::MIN as f64 {
        return Err("number out of range for i64".into());
    }
    Ok(f as i64)
}
fn parse_lenient_u64_value(value: &serde_json::Value) -> Result<u64, String> {
    match value {
        serde_json::Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                return Ok(u);
            }
            if let Some(i) = n.as_i64() {
                if i < 0 {
                    return Err("expected non-negative number".into());
                }
                return u64::try_from(i).map_err(|_| "number out of range for u64".into());
            }
            if let Some(f) = n.as_f64() {
                let i = parse_lenient_whole_f64(f)?;
                return u64::try_from(i).map_err(|_| "expected non-negative number".to_string());
            }
            Err("expected number, got invalid numeric representation".into())
        }
        serde_json::Value::String(s) => {
            let i = parse_lenient_whole_f64(parse_string_to_f64(s)?)?;
            u64::try_from(i).map_err(|_| "expected non-negative number".to_string())
        }
        other => Err(format!("expected number, got {other}")),
    }
}
fn deserialize_lenient_option_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => parse_lenient_u64_value(&v)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}
/// Deserialize `Option<u32>` from a JSON number or numeric string (integers or whole floats).
pub fn deserialize_lenient_u32<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_lenient_option_u64(deserializer)?
        .map(|u| {
            u32::try_from(u).map_err(|_| serde::de::Error::custom("number out of range for u32"))
        })
        .transpose()
}
/// Deserialize `Option<u64>` from a JSON number or numeric string (integers or whole floats).
pub fn deserialize_lenient_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_lenient_option_u64(deserializer)
}
/// Deserialize required `usize` from a JSON number or numeric string (integers or whole floats).
pub fn deserialize_lenient_usize<'de, D>(deserializer: D) -> Result<usize, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let u = parse_lenient_u64_value(&value).map_err(serde::de::Error::custom)?;
    usize::try_from(u)
        .map_err(|_| serde::de::Error::custom(format!("number out of range for usize: {u}")))
}
/// Parse a JSON value as a signed `i64`, accepting numbers, whole floats, and string forms.
///
/// Unlike [`parse_lenient_u64_value`], this allows negative values.
fn parse_lenient_i64_value(value: &serde_json::Value) -> Result<i64, String> {
    match value {
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Ok(i);
            }
            if let Some(f) = n.as_f64() {
                return parse_lenient_whole_f64(f);
            }
            Err("expected number, got invalid numeric representation".into())
        }
        serde_json::Value::String(s) => parse_lenient_whole_f64(parse_string_to_f64(s)?),
        other => Err(format!("expected number, got {other}")),
    }
}
/// Deserialize `Option<i64>` from a JSON number or numeric string (integers, whole floats, or string forms).
pub fn deserialize_lenient_i64<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => parse_lenient_i64_value(&v)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}
/// Lenient boolean deserializers (shared via `xai-tool-types`), re-exported so
/// fields reference them under the same `crate::types::schema::` path as above.
pub use cf_tool_types::{deserialize_lenient_bool, deserialize_lenient_option_bool};

/// Remove zero-semantics boilerplate from a **builtin** tool's rendered
/// `function.parameters` schema.
///
/// This runs on the model-facing `ToolDefinition` of every **native/builtin**
/// tool finalized through `FinalizedToolset::finalize_with_trunc_config`,
/// after `render_schema_descriptions`. The stored `input_schema` (read by
/// requirements evaluation and parameter enums) stays untouched, and MCP tools
/// never reach this path — their schemas remain external and unslimmed.
///
/// Removed:
/// - `$schema` — the draft-07 declaration is meaningless to the model and
///   repeated on all 29 builtin schemas.
/// - root `title` — schemars' auto-derived struct name, no calling semantics.
/// - root `description` **only** when it is one of the ten exact boilerplate
///   sentences in `BOILERPLATE_INPUT_DESCRIPTIONS`.
///
/// Nested `description`s and root descriptions carrying real constraints
/// (`kill_task` / `wait_tasks` / `task` / `EnterPlanMode` / `ExitPlanMode`)
/// are deliberately left intact.
pub fn strip_schema_boilerplate(schema: &mut serde_json::Value) {
    let Some(map) = schema.as_object_mut() else {
        return;
    };
    let drop_description = map
        .get("description")
        .and_then(|d| d.as_str())
        .is_some_and(is_boilerplate_input_description);
    if !map.contains_key("$schema") && !map.contains_key("title") && !drop_description {
        return;
    }
    // Rebuild instead of `Map::remove`: with `preserve_order` (indexmap)
    // enabled by feature unification, `remove` is a swap-remove and would
    // reorder the surviving keys, producing spurious snapshot churn.
    let mut kept = serde_json::Map::with_capacity(map.len());
    for (key, value) in std::mem::take(map) {
        let drop = match key.as_str() {
            "$schema" | "title" => true,
            "description" => drop_description,
            _ => false,
        };
        if !drop {
            kept.insert(key, value);
        }
    }
    *map = kept;
}

/// The exact, measured zero-information root `parameters.description`
/// sentences of the builtin projection — 10 of 29 tools, 2026-11-27, copied
/// verbatim from the Tool schema diet spec (`get_task_output` /
/// `bash/terminal command` / `OpenCode skill` are the model-facing client
/// strings, not the registry ids).
///
/// This is an **exact allowlist**, not a prefix/suffix heuristic: any other
/// sentence — including middle-constrained variants such as
/// `Input for the foo (only bar) tool.` — is treated as information and kept.
const BOILERPLATE_INPUT_DESCRIPTIONS: [&str; 10] = [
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

/// True only for one of the ten exact boilerplate sentences in
/// [`BOILERPLATE_INPUT_DESCRIPTIONS`], compared after trimming surrounding
/// whitespace. No prefix/suffix inference and no tool-name synthesis: an
/// unknown tool, a second sentence, an extra constraint or a multi-line
/// description never matches.
fn is_boilerplate_input_description(desc: &str) -> bool {
    BOILERPLATE_INPUT_DESCRIPTIONS.contains(&desc.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn deserialize_u32(json: &str) -> Result<Option<u32>, serde_json::Error> {
        #[derive(Deserialize)]
        struct Wrapper {
            #[serde(default, deserialize_with = "deserialize_lenient_u32")]
            value: Option<u32>,
        }
        let w: Wrapper = serde_json::from_str(json)?;
        Ok(w.value)
    }
    fn deserialize_u64(json: &str) -> Result<Option<u64>, serde_json::Error> {
        #[derive(Deserialize)]
        struct Wrapper {
            #[serde(default, deserialize_with = "deserialize_lenient_u64")]
            value: Option<u64>,
        }
        let w: Wrapper = serde_json::from_str(json)?;
        Ok(w.value)
    }
    fn deserialize_usize(json: &str) -> Result<usize, serde_json::Error> {
        #[derive(Deserialize)]
        struct Wrapper {
            #[serde(deserialize_with = "deserialize_lenient_usize")]
            value: usize,
        }
        let w: Wrapper = serde_json::from_str(json)?;
        Ok(w.value)
    }
    #[test]
    fn u32_accepts_whole_float() {
        assert_eq!(deserialize_u32(r#"{"value":80.0}"#).unwrap(), Some(80));
    }
    #[test]
    fn u32_accepts_integer() {
        assert_eq!(deserialize_u32(r#"{"value":80}"#).unwrap(), Some(80));
    }
    #[test]
    fn u32_null_is_none() {
        assert_eq!(deserialize_u32(r#"{"value":null}"#).unwrap(), None);
    }
    #[test]
    fn u32_missing_is_none() {
        assert_eq!(deserialize_u32(r#"{}"#).unwrap(), None);
    }
    #[test]
    fn u32_rejects_fractional_float() {
        let err = deserialize_u32(r#"{"value":80.5}"#).unwrap_err();
        assert!(err.to_string().contains("whole number"));
    }
    #[test]
    fn u32_rejects_negative() {
        let err = deserialize_u32(r#"{"value":-1}"#).unwrap_err();
        assert!(err.to_string().contains("non-negative"));
    }
    #[test]
    fn u32_rejects_above_max() {
        let err = deserialize_u32(&format!(r#"{{"value":{}}}"#, u32::MAX as u64 + 1)).unwrap_err();
        assert!(err.to_string().contains("out of range for u32"));
    }
    #[test]
    fn u64_accepts_whole_float() {
        assert_eq!(
            deserialize_u64(r#"{"value":30000.0}"#).unwrap(),
            Some(30_000)
        );
    }
    #[test]
    fn u64_accepts_integer() {
        assert_eq!(deserialize_u64(r#"{"value":5000}"#).unwrap(), Some(5000));
    }
    #[test]
    fn u64_null_is_none() {
        assert_eq!(deserialize_u64(r#"{"value":null}"#).unwrap(), None);
    }
    #[test]
    fn u64_missing_is_none() {
        assert_eq!(deserialize_u64(r#"{}"#).unwrap(), None);
    }
    #[test]
    fn u64_rejects_fractional_float() {
        let err = deserialize_u64(r#"{"value":30000.5}"#).unwrap_err();
        assert!(err.to_string().contains("whole number"));
    }
    #[test]
    fn u64_rejects_negative() {
        let err = deserialize_u64(r#"{"value":-1}"#).unwrap_err();
        assert!(err.to_string().contains("non-negative"));
    }
    #[test]
    fn u64_rejects_above_max() {
        let err = deserialize_u64(r#"{"value":1e20}"#).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("out of range for u64") || msg.contains("f64 integer precision"),
            "unexpected error: {msg}"
        );
    }
    #[test]
    fn u32_rejects_negative_float() {
        let err = deserialize_u32(r#"{"value":-1.0}"#).unwrap_err();
        assert!(err.to_string().contains("non-negative"));
    }
    #[test]
    fn u64_rejects_negative_float() {
        let err = deserialize_u64(r#"{"value":-1.0}"#).unwrap_err();
        assert!(err.to_string().contains("non-negative"));
    }
    #[test]
    fn u32_accepts_string_integer() {
        assert_eq!(deserialize_u32(r#"{"value":"80"}"#).unwrap(), Some(80));
    }
    #[test]
    fn u32_accepts_string_whole_float() {
        assert_eq!(deserialize_u32(r#"{"value":"120.0"}"#).unwrap(), Some(120));
    }
    #[test]
    fn u32_rejects_non_numeric_string() {
        let err = deserialize_u32(r#"{"value":"abc"}"#).unwrap_err();
        assert!(err.to_string().contains("expected number"));
    }
    #[test]
    fn u64_accepts_string_whole_float() {
        assert_eq!(
            deserialize_u64(r#"{"value":"30000.0"}"#).unwrap(),
            Some(30_000)
        );
    }
    #[test]
    fn u32_rejects_string_fractional_float() {
        let err = deserialize_u32(r#"{"value":"80.5"}"#).unwrap_err();
        assert!(err.to_string().contains("whole number"));
    }
    #[test]
    fn u32_rejects_string_negative() {
        let err = deserialize_u32(r#"{"value":"-1"}"#).unwrap_err();
        assert!(err.to_string().contains("non-negative"));
    }
    #[test]
    fn rejects_non_finite_float() {
        assert!(
            parse_lenient_whole_f64(f64::NAN)
                .unwrap_err()
                .contains("finite")
        );
        assert!(
            parse_lenient_whole_f64(f64::INFINITY)
                .unwrap_err()
                .contains("finite")
        );
    }
    #[test]
    fn u32_rejects_float_above_f64_integer_precision() {
        let err = deserialize_u32(r#"{"value":10000000000000000.0}"#).unwrap_err();
        assert!(err.to_string().contains("f64 integer precision"));
    }
    #[test]
    fn usize_rejects_negative() {
        let err = deserialize_usize(r#"{"value":-1}"#).unwrap_err();
        assert!(err.to_string().contains("non-negative"));
    }
    #[test]
    fn usize_rejects_fractional() {
        let err = deserialize_usize(r#"{"value":2.5}"#).unwrap_err();
        assert!(err.to_string().contains("whole number"));
    }
    #[test]
    fn usize_accepts_negative_zero_float() {
        assert_eq!(deserialize_usize(r#"{"value":-0.0}"#).unwrap(), 0);
    }
    fn deserialize_i64(json: &str) -> Result<Option<i64>, serde_json::Error> {
        #[derive(Deserialize)]
        struct Wrapper {
            #[serde(default, deserialize_with = "deserialize_lenient_i64")]
            value: Option<i64>,
        }
        let w: Wrapper = serde_json::from_str(json)?;
        Ok(w.value)
    }
    #[test]
    fn i64_accepts_positive_integer() {
        assert_eq!(deserialize_i64(r#"{"value":42}"#).unwrap(), Some(42));
    }
    #[test]
    fn i64_accepts_negative_integer() {
        assert_eq!(deserialize_i64(r#"{"value":-3}"#).unwrap(), Some(-3));
    }
    #[test]
    fn i64_accepts_whole_float() {
        assert_eq!(deserialize_i64(r#"{"value":100.0}"#).unwrap(), Some(100));
    }
    #[test]
    fn i64_accepts_negative_whole_float() {
        assert_eq!(deserialize_i64(r#"{"value":-10.0}"#).unwrap(), Some(-10));
    }
    #[test]
    fn i64_accepts_string_integer() {
        assert_eq!(deserialize_i64(r#"{"value":"42"}"#).unwrap(), Some(42));
    }
    #[test]
    fn i64_accepts_string_negative() {
        assert_eq!(deserialize_i64(r#"{"value":"-3"}"#).unwrap(), Some(-3));
    }
    #[test]
    fn i64_accepts_string_whole_float() {
        assert_eq!(deserialize_i64(r#"{"value":"120.0"}"#).unwrap(), Some(120));
    }
    #[test]
    fn i64_null_is_none() {
        assert_eq!(deserialize_i64(r#"{"value":null}"#).unwrap(), None);
    }
    #[test]
    fn i64_missing_is_none() {
        assert_eq!(deserialize_i64(r#"{}"#).unwrap(), None);
    }
    #[test]
    fn i64_rejects_fractional_float() {
        let err = deserialize_i64(r#"{"value":2.5}"#).unwrap_err();
        assert!(err.to_string().contains("whole number"));
    }
    #[test]
    fn i64_rejects_non_numeric_string() {
        let err = deserialize_i64(r#"{"value":"abc"}"#).unwrap_err();
        assert!(err.to_string().contains("expected number"));
    }

    // ── strip_schema_boilerplate (Tool schema diet T1) ──────────────────────

    /// The ten real boilerplate root descriptions in the builtin projection
    /// (measured 2026-11-27); `get_task_output` / `bash` / `OpenCode skill` are
    /// the model-facing client names, not the registry ids. Kept as an
    /// independent literal copy so production-allowlist edits are caught.
    const BOILERPLATE_DESCRIPTIONS: [&str; 10] = [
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

    /// The five root descriptions that carry real calling constraints and must
    /// survive the strip (copied verbatim from the builtin projection).
    const INFORMATIVE_DESCRIPTIONS: [&str; 5] = [
        "Input for the `kill_task` tool — terminates a running background task,\nmonitor, or subagent by id.",
        "Input for the `wait_tasks` tool — blocks until multiple background tasks /\nsub-agents reach a terminal state.",
        "Input for the `task` tool — launches a subagent to handle a task\nautonomously.",
        "Input for the `EnterPlanMode` tool.\n\nEmpty object — no parameters. The decision to enter plan mode is a binary\ngate. All configuration (workflow variant, explore agent count, etc.) comes\nfrom feature flags and environment variables, not from the tool call.",
        "Input for the `ExitPlanMode` tool.\n\nEmpty object — the plan is read from the plan file on disk, NOT passed as\na parameter. This ensures the user sees exactly what was written to disk,\npreventing divergence between the model's in-context plan and the actual\nfile content.",
    ];

    #[test]
    fn strip_schema_boilerplate_removes_schema_and_title_only() {
        let mut schema = serde_json::json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "title": "UpdateGoalInput",
            "type": "object",
            "properties": { "message": { "type": ["string", "null"] } },
            "required": [],
        });
        strip_schema_boilerplate(&mut schema);
        assert!(schema.get("$schema").is_none());
        assert!(schema.get("title").is_none());
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["required"], serde_json::json!([]));
        assert_eq!(
            schema["properties"]["message"]["type"],
            serde_json::json!(["string", "null"])
        );
    }

    #[test]
    fn boilerplate_allowlist_matches_production_list() {
        // The literal list above must equal the production allowlist; if
        // either side gains/loses an entry, this fails before the behavioural
        // tests below can silently drift.
        assert_eq!(
            BOILERPLATE_DESCRIPTIONS,
            super::BOILERPLATE_INPUT_DESCRIPTIONS,
            "test literal list drifted from the production boilerplate allowlist"
        );
        for desc in BOILERPLATE_DESCRIPTIONS {
            assert!(
                is_boilerplate_input_description(desc),
                "allowlist entry must classify as boilerplate: {desc:?}"
            );
            // Surrounding whitespace does not rescue a non-entry.
            assert!(
                is_boilerplate_input_description(&format!("  {desc}\n")),
                "whitespace-padded allowlist entry must still classify: {desc:?}"
            );
        }
    }

    #[test]
    fn strip_schema_boilerplate_removes_all_ten_boilerplate_descriptions() {
        for desc in BOILERPLATE_DESCRIPTIONS {
            let mut schema = serde_json::json!({
                "$schema": "http://json-schema.org/draft-07/schema#",
                "title": "XInput",
                "description": desc,
                "type": "object",
                "properties": {},
            });
            strip_schema_boilerplate(&mut schema);
            assert!(
                schema.get("description").is_none(),
                "boilerplate description must be dropped: {desc:?}"
            );
            assert_eq!(schema["type"], "object");
            assert!(schema["properties"].is_object());
        }
    }

    #[test]
    fn strip_schema_boilerplate_keeps_five_informative_descriptions() {
        for desc in INFORMATIVE_DESCRIPTIONS {
            assert!(
                !is_boilerplate_input_description(desc),
                "informative description must not classify as boilerplate: {desc:?}"
            );
            let mut schema = serde_json::json!({ "description": desc, "type": "object" });
            strip_schema_boilerplate(&mut schema);
            assert_eq!(
                schema["description"], desc,
                "informative description must survive: {desc:?}"
            );
        }
    }

    #[test]
    fn strip_schema_boilerplate_keeps_middle_constrained_description() {
        // Single sentence, exact prefix/suffix shape — but the middle carries
        // a real constraint, so the exact-allowlist predicate must keep it.
        let desc = "Input for the foo (only bar) tool.";
        assert!(
            !is_boilerplate_input_description(desc),
            "middle-constrained description must not classify as boilerplate"
        );
        let mut schema = serde_json::json!({ "description": desc, "type": "object" });
        strip_schema_boilerplate(&mut schema);
        assert_eq!(
            schema["description"], desc,
            "middle-constrained description must survive the strip"
        );
    }

    #[test]
    fn strip_schema_boilerplate_keeps_unknown_tool_and_multi_sentence_descriptions() {
        // Exact `Input for the <x> tool.` shape with a tool name outside the
        // measured allowlist: no tool-name synthesis, so it survives.
        for desc in [
            "Input for the `x` tool.",
            "Input for the search_replace tool. Must be set when resuming.",
            "Input for the `think` tool.\nSecond line.",
            "Input for the `think` tool.\n\nEmpty object — no parameters.",
            "Input for the  tool.",
        ] {
            assert!(
                !is_boilerplate_input_description(desc),
                "non-allowlist description must not classify as boilerplate: {desc:?}"
            );
            let mut schema = serde_json::json!({ "description": desc, "type": "object" });
            strip_schema_boilerplate(&mut schema);
            assert_eq!(
                schema["description"], desc,
                "non-allowlist description must survive the strip: {desc:?}"
            );
        }
    }

    #[test]
    fn strip_schema_boilerplate_leaves_nested_descriptions_untouched() {
        let mut schema = serde_json::json!({
            "title": "XInput",
            "type": "object",
            "properties": {
                "outer": {
                    "title": "Nested",
                    "type": "object",
                    "properties": {
                        "inner": { "description": "Input for the `inner` tool.", "type": "string" }
                    }
                }
            }
        });
        strip_schema_boilerplate(&mut schema);
        assert_eq!(
            schema["properties"]["outer"]["properties"]["inner"]["description"],
            "Input for the `inner` tool."
        );
        // Nested `title` is out of scope for T1 as well.
        assert_eq!(schema["properties"]["outer"]["title"], "Nested");
    }

    #[test]
    fn strip_schema_boilerplate_non_object_is_noop() {
        let mut schema = serde_json::json!([1, 2, 3]);
        strip_schema_boilerplate(&mut schema);
        assert_eq!(schema, serde_json::json!([1, 2, 3]));
    }
}
