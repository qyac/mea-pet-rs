//! Unified `CapabilityRegistry` shared by Agent Link v1 and Companion MCP.
//!
//! Per `docs/agent-link-v1.md` §10 and `docs/backend-and-control.md` §8.3:
//! MeaPet registers each executable capability once in a single registry.
//! Both Companion MCP (`tools/list`, `tools/call`) and Agent Link (`tools.snapshot`,
//! `tool.call`) project from the exact same definitions, schemas, validation, and error codes.
//! The Agent Link projection hides transport-level `request_id` so models cannot override
//! the WebSocket idempotency key (`tool.call.id`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// Stable tool error codes per `docs/agent-link-v1.md` §6.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ToolErrorCode {
    ToolUnavailable,
    InvalidArguments,
    InvalidResult,
    ExecutionFailed,
    Cancelled,
}

impl ToolErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            ToolErrorCode::ToolUnavailable => "TOOL_UNAVAILABLE",
            ToolErrorCode::InvalidArguments => "INVALID_ARGUMENTS",
            ToolErrorCode::InvalidResult => "INVALID_RESULT",
            ToolErrorCode::ExecutionFailed => "EXECUTION_FAILED",
            ToolErrorCode::Cancelled => "CANCELLED",
        }
    }
}

/// Structured tool execution failure returned to MCP / Agent Link callers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolExecutionError {
    pub code: ToolErrorCode,
    pub safe_message: String,
    pub retryable: bool,
}

impl ToolExecutionError {
    pub fn new(code: ToolErrorCode, safe_message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code,
            safe_message: safe_message.into(),
            retryable,
        }
    }
}

/// JSON Schema + metadata describing one MeaPet capability tool.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub result_modalities: Vec<String>,
}

impl ToolDefinition {
    /// Returns a copy with transport-level `request_id` stripped from `input_schema`
    /// for Agent Link `tools.snapshot` projection.
    pub fn for_agent_link(&self) -> Self {
        let mut cloned = self.clone();
        if let Value::Object(ref mut schema) = cloned.input_schema {
            if let Some(Value::Object(ref mut props)) = schema.get_mut("properties") {
                props.remove("request_id");
            }
            if let Some(Value::Array(ref mut req)) = schema.get_mut("required") {
                req.retain(|v| v.as_str() != Some("request_id"));
            }
        }
        cloned
    }

    /// Returns a copy for Companion MCP `tools/list` (includes optional `request_id` for idempotency).
    pub fn for_mcp(&self) -> Self {
        self.clone()
    }
}

/// Context passed into a registered capability handler.
#[derive(Clone, Debug)]
pub struct ToolInvocation {
    pub name: String,
    pub request_id: String,
    pub arguments: Map<String, Value>,
}

/// Synchronous capability handler trait (returns JSON-serializable result object or structured error).
pub type ToolHandler =
    Arc<dyn Fn(ToolInvocation) -> Result<Value, ToolExecutionError> + Send + Sync>;

struct RegisteredTool {
    definition: ToolDefinition,
    handler: ToolHandler,
}

/// Single source of truth for MeaPet tools shared by Agent Link v1 and Companion MCP.
pub struct CapabilityRegistry {
    revision: AtomicU64,
    tools: RwLock<BTreeMap<String, RegisteredTool>>,
}

impl Default for CapabilityRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl CapabilityRegistry {
    pub fn new() -> Self {
        Self {
            revision: AtomicU64::new(1),
            tools: RwLock::new(BTreeMap::new()),
        }
    }

    /// Current monotonic snapshot revision (bumped whenever tools are added/removed).
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// Registers or replaces a tool and bumps the snapshot revision.
    ///
    /// Tool names must not contain `.` (per `docs/agent-link-v1.md` §5: underscore `meapet_<action>` only).
    pub fn register(
        &self,
        definition: ToolDefinition,
        handler: ToolHandler,
    ) -> Result<u64, String> {
        validate_tool_name(&definition.name)?;
        let mut guard = self.tools.write().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            definition.name.clone(),
            RegisteredTool {
                definition,
                handler,
            },
        );
        Ok(self.revision.fetch_add(1, Ordering::AcqRel) + 1)
    }

    /// Removes a tool by name and bumps revision if present.
    pub fn unregister(&self, name: &str) -> bool {
        let mut guard = self.tools.write().unwrap_or_else(|e| e.into_inner());
        let removed = guard.remove(name).is_some();
        if removed {
            self.revision.fetch_add(1, Ordering::AcqRel);
        }
        removed
    }

    /// Returns `(revision, definitions)` projected for Agent Link `tools.snapshot` (`request_id` hidden).
    pub fn agent_link_snapshot(&self) -> (u64, Vec<ToolDefinition>) {
        let guard = self.tools.read().unwrap_or_else(|e| e.into_inner());
        let rev = self.revision.load(Ordering::Acquire);
        let defs = guard
            .values()
            .map(|entry| entry.definition.for_agent_link())
            .collect();
        (rev, defs)
    }

    /// Returns definitions projected for Companion MCP `tools/list`.
    pub fn mcp_tools(&self) -> Vec<ToolDefinition> {
        let guard = self.tools.read().unwrap_or_else(|e| e.into_inner());
        guard
            .values()
            .map(|entry| entry.definition.for_mcp())
            .collect()
    }

    /// Validates arguments against the registered schema and executes the tool handler.
    pub fn invoke(
        &self,
        name: &str,
        request_id: impl Into<String>,
        arguments: Value,
    ) -> Result<Value, ToolExecutionError> {
        let (definition, handler) = {
            let guard = self.tools.read().unwrap_or_else(|e| e.into_inner());
            match guard.get(name) {
                Some(entry) => (entry.definition.clone(), Arc::clone(&entry.handler)),
                None => {
                    return Err(ToolExecutionError::new(
                        ToolErrorCode::ToolUnavailable,
                        format!("工具 '{name}' 在当前能力快照中不可用。"),
                        false,
                    ))
                }
            }
        };

        let arg_map = match arguments {
            Value::Object(map) => map,
            Value::Null => Map::new(),
            _ => {
                return Err(ToolExecutionError::new(
                    ToolErrorCode::InvalidArguments,
                    "工具参数必须是 JSON 对象。",
                    false,
                ))
            }
        };

        validate_arguments_against_schema(&definition.input_schema, &arg_map)?;

        let result = handler(ToolInvocation {
            name: name.to_string(),
            request_id: request_id.into(),
            arguments: arg_map,
        })?;

        if !result.is_object() {
            return Err(ToolExecutionError::new(
                ToolErrorCode::InvalidResult,
                "工具返回的结果不是合法的 JSON 对象。",
                false,
            ));
        }
        Ok(result)
    }
}

/// Validates a tool name: ASCII lowercase/digits/underscore/hyphen, no dots.
pub fn validate_tool_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 64 {
        return Err("tool name must be 1..=64 chars".to_string());
    }
    if name.contains('.') {
        return Err(format!(
            "tool name '{name}' must not contain '.' (use meapet_<action>)"
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err(format!("tool name '{name}' contains invalid characters"));
    }
    Ok(())
}

fn validate_arguments_against_schema(
    schema: &Value,
    args: &Map<String, Value>,
) -> Result<(), ToolExecutionError> {
    if let Some(Value::Array(required)) = schema.get("required") {
        for req in required {
            if let Some(key) = req.as_str() {
                if !args.contains_key(key) {
                    return Err(ToolExecutionError::new(
                        ToolErrorCode::InvalidArguments,
                        format!("缺少必需参数: {key}"),
                        false,
                    ));
                }
            }
        }
    }

    if let Some(Value::Object(props)) = schema.get("properties") {
        for (key, val) in args {
            if let Some(prop_schema) = props.get(key) {
                if let Some(expected_type) = prop_schema.get("type").and_then(Value::as_str) {
                    let ok = match expected_type {
                        "string" => val.is_string(),
                        "array" => val.is_array(),
                        "object" => val.is_object(),
                        "boolean" => val.is_boolean(),
                        "integer" => val.is_i64() || val.is_u64(),
                        "number" => val.is_number(),
                        _ => true,
                    };
                    if !ok {
                        return Err(ToolExecutionError::new(
                            ToolErrorCode::InvalidArguments,
                            format!("参数 '{key}' 类型不符合 Schema（期望 {expected_type}）。"),
                            false,
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Returns the canonical built-in tool definitions for the 4 Phase 1 MeaPet capabilities:
/// `meapet_say`, `meapet_express`, `meapet_get_state`, and `meapet_capture_screen`.
pub fn builtin_tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "meapet_say".to_string(),
            description: "排队一到多个完整回复分段，用于 Agent 主动向用户说话。".to_string(),
            input_schema: json!({
                "type": "object",
                "required": ["segments"],
                "properties": {
                    "segments": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "required": ["display_text", "voice_text", "voice_language", "mood", "tts_style"],
                            "properties": {
                                "display_text": {"type": "string"},
                                "voice_text": {"type": "string"},
                                "voice_language": {"type": "string"},
                                "mood": {"type": "string"},
                                "tts_style": {"type": "string"}
                            }
                        }
                    },
                    "request_id": {"type": "string", "default": ""}
                }
            }),
            output_schema: Some(json!({"type": "object"})),
            result_modalities: Vec::new(),
        },
        ToolDefinition {
            name: "meapet_express".to_string(),
            description: "请求当前前端明确支持的 mood 或 motion。".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "mood": {"type": "string", "default": ""},
                    "motion": {"type": "string", "default": ""},
                    "request_id": {"type": "string", "default": ""}
                }
            }),
            output_schema: Some(json!({"type": "object"})),
            result_modalities: Vec::new(),
        },
        ToolDefinition {
            name: "meapet_get_state".to_string(),
            description: "读取不含路径、密钥、记忆和全文的前端能力与状态摘要。".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "request_id": {"type": "string", "default": ""}
                }
            }),
            output_schema: Some(json!({"type": "object"})),
            result_modalities: Vec::new(),
        },
        ToolDefinition {
            name: "meapet_capture_screen".to_string(),
            description: "请求一次本机确认后的截图；授权不复用，截图不落盘。".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "scope": {"type": "string", "default": "full_screen"},
                    "region": {
                        "anyOf": [{"type": "object"}, {"type": "null"}],
                        "default": null
                    },
                    "application": {"type": "string", "default": ""},
                    "request_id": {"type": "string", "default": ""}
                }
            }),
            output_schema: Some(json!({"type": "object"})),
            result_modalities: vec!["image".to_string()],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_link_projection_hides_request_id_while_mcp_keeps_it() {
        let reg = CapabilityRegistry::new();
        for def in builtin_tool_definitions() {
            reg.register(def, Arc::new(|_| Ok(json!({"status": "ok"}))))
                .expect("register builtin");
        }

        let (rev, al_tools) = reg.agent_link_snapshot();
        assert_eq!(rev, 5); // initial 1 + 4 registrations
        assert_eq!(al_tools.len(), 4);
        for tool in &al_tools {
            assert!(!tool.name.contains('.'));
            let props = tool.input_schema["properties"].as_object().unwrap();
            assert!(!props.contains_key("request_id"));
        }

        let mcp_tools = reg.mcp_tools();
        assert_eq!(mcp_tools.len(), 4);
        for tool in &mcp_tools {
            let props = tool.input_schema["properties"].as_object().unwrap();
            assert!(props.contains_key("request_id"));
        }
    }

    #[test]
    fn registry_rejects_dotted_names_and_validates_arguments() {
        let reg = CapabilityRegistry::new();
        let bad = ToolDefinition {
            name: "meapet.bad".to_string(),
            description: "invalid".to_string(),
            input_schema: json!({"type": "object"}),
            output_schema: None,
            result_modalities: Vec::new(),
        };
        assert!(reg.register(bad, Arc::new(|_| Ok(json!({})))).is_err());

        for def in builtin_tool_definitions() {
            reg.register(
                def,
                Arc::new(|inv| Ok(json!({"tool": inv.name, "req": inv.request_id}))),
            )
            .unwrap();
        }

        let missing = reg.invoke("meapet_say", "req-1", json!({}));
        assert_eq!(missing.unwrap_err().code, ToolErrorCode::InvalidArguments);

        let wrong_type = reg.invoke("meapet_say", "req-2", json!({"segments": "not-an-array"}));
        assert_eq!(
            wrong_type.unwrap_err().code,
            ToolErrorCode::InvalidArguments
        );

        let unknown = reg.invoke("meapet_nonexistent", "req-3", json!({}));
        assert_eq!(unknown.unwrap_err().code, ToolErrorCode::ToolUnavailable);

        let ok = reg
            .invoke("meapet_get_state", "req-4", json!({}))
            .expect("ok");
        assert_eq!(ok["tool"], "meapet_get_state");
    }
}
