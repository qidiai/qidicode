use std::sync::{Arc, RwLock};

use agent_client_protocol as acp;
use serde_json::Value;

/// Optional capabilities advertised by a phone client during `initialize`.
///
/// Missing or malformed capability declarations are represented by `None` at
/// the connection level so legacy clients keep the pre-negotiation behaviour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MobileClientCapabilities {
    pub plan_mode: bool,
    pub ask_user_question: bool,
    pub interject: bool,
    pub model_switch: bool,
    pub session_list: bool,
}

/// Per-connection capability state shared by the WS reader and ACP gateway.
pub type MobileClientCapabilitiesState = Arc<RwLock<Option<MobileClientCapabilities>>>;

impl MobileClientCapabilities {
    /// Read `_meta.qidiMobile.capabilities` from an ACP initialize request.
    ///
    /// Only an object counts as a declaration. Individual absent or non-boolean
    /// fields default to `false`; unknown methods remain allowed for forward
    /// compatibility.
    pub fn from_initialize_params(params: &acp::InitializeRequest) -> Option<Self> {
        let capabilities = params
            .meta
            .as_ref()?
            .get("qidiMobile")?
            .get("capabilities")?;
        if !capabilities.is_object() {
            return None;
        }

        Some(Self {
            plan_mode: capabilities
                .get("planMode")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ask_user_question: capabilities
                .get("askUserQuestion")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            interject: capabilities
                .get("interject")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            model_switch: capabilities
                .get("modelSwitch")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            session_list: capabilities
                .get("sessionList")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// Whether the client can receive the given agent-to-client method.
    pub fn allows_method(&self, method: &str) -> bool {
        match method {
            "x.ai/exit_plan_mode" => self.plan_mode,
            "x.ai/ask_user_question" => self.ask_user_question,
            "x.ai/session/interjection" => self.interject,
            "x.ai/session/list" | "x.ai/session/search" => self.session_list,
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn capabilities(meta: Value) -> Option<MobileClientCapabilities> {
        let params = serde_json::from_value(json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "_meta": meta,
        }))
        .expect("initialize params should deserialize");
        MobileClientCapabilities::from_initialize_params(&params)
    }

    #[test]
    fn missing_meta_means_legacy_client() {
        let params = acp::InitializeRequest::new(1.into());
        assert_eq!(
            MobileClientCapabilities::from_initialize_params(&params),
            None
        );
    }

    #[test]
    fn missing_or_non_object_capabilities_means_legacy_client() {
        assert_eq!(capabilities(json!({})), None);
        assert_eq!(capabilities(json!({ "qidiMobile": {} })), None);
        assert_eq!(
            capabilities(json!({ "qidiMobile": { "capabilities": true } })),
            None
        );
    }

    #[test]
    fn full_declaration_is_read_from_camel_case_fields() {
        assert_eq!(
            capabilities(json!({
                "qidiMobile": {
                    "capabilities": {
                        "planMode": true,
                        "askUserQuestion": true,
                        "interject": true,
                        "modelSwitch": true,
                        "sessionList": true
                    }
                }
            })),
            Some(MobileClientCapabilities {
                plan_mode: true,
                ask_user_question: true,
                interject: true,
                model_switch: true,
                session_list: true,
            })
        );
    }

    #[test]
    fn partial_declaration_defaults_missing_fields_to_false() {
        assert_eq!(
            capabilities(json!({
                "qidiMobile": {
                    "capabilities": {
                        "planMode": true,
                        "interject": false
                    }
                }
            })),
            Some(MobileClientCapabilities {
                plan_mode: true,
                ..MobileClientCapabilities::default()
            })
        );
    }

    #[test]
    fn session_list_capability_gates_list_and_search() {
        let disabled = MobileClientCapabilities::default();
        assert!(!disabled.allows_method("x.ai/session/list"));
        assert!(!disabled.allows_method("x.ai/session/search"));

        let enabled = MobileClientCapabilities {
            session_list: true,
            ..MobileClientCapabilities::default()
        };
        assert!(enabled.allows_method("x.ai/session/list"));
        assert!(enabled.allows_method("x.ai/session/search"));
    }

    #[test]
    fn method_gating_covers_mobile_extensions_only() {
        let capabilities = MobileClientCapabilities {
            plan_mode: false,
            ask_user_question: true,
            interject: false,
            ..MobileClientCapabilities::default()
        };

        assert!(!capabilities.allows_method("x.ai/exit_plan_mode"));
        assert!(capabilities.allows_method("x.ai/ask_user_question"));
        assert!(!capabilities.allows_method("x.ai/session/interjection"));
        assert!(capabilities.allows_method("session/request_permission"));
        assert!(capabilities.allows_method("session/update"));
        assert!(capabilities.allows_method("x.ai/future_method"));
    }
}
