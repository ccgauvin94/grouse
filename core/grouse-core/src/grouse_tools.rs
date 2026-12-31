// SPDX-License-Identifier: AGPL-3.0-or-later

//! The client half of the versioned `grouse-tools` contract.
//!
//! Canonical calls always carry the SAME extension in `extensionName` and in the
//! tool-name prefix. Legacy blocks are a migration fallback only; a new server is
//! never required to keep them. Versioned capabilities with no legacy implementation
//! (identity and prepared send) fail closed instead of trying a different send path.

use serde_json::{json, Value};

use crate::spine::AcpError;

pub(crate) const EXTENSION: &str = "grouse-tools";
pub(crate) const EXTENSION_KEY: &str = "grouse-tools";
pub(crate) const CONTRACT_VERSION: u64 = 1;
pub(crate) const INFO_TOOL: &str = "grouse_tools_info";
pub(crate) const PREPARED_SEND_TOOL: &str = "state_prepared_send";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolGroup {
    Identity,
    Attachments,
    Notify,
    State,
    Projects,
    Metadata,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Legacy {
    extension: &'static str,
    key: &'static str,
}

impl ToolGroup {
    pub(crate) fn cache_key(self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Attachments => "attachments",
            Self::Notify => "notify",
            Self::State => "assistantstate",
            Self::Projects => "projects",
            Self::Metadata => "metadata",
        }
    }

    fn legacy(self) -> Option<Legacy> {
        match self {
            Self::Identity => None,
            Self::Attachments => Some(Legacy {
                extension: "Attachments",
                key: "attachments",
            }),
            Self::Notify => Some(Legacy {
                extension: "Notify",
                key: "notify",
            }),
            Self::State => Some(Legacy {
                extension: "Assistant State",
                key: "assistantstate",
            }),
            Self::Projects | Self::Metadata => None,
        }
    }
}

fn split_name(params: &Value) -> Option<&str> {
    params
        .get("name")
        .and_then(Value::as_str)
        .and_then(|name| name.split_once("__"))
        .map(|(_, tool)| tool)
}

pub(crate) fn group_for_tool(tool: &str) -> Option<ToolGroup> {
    match tool {
        INFO_TOOL => Some(ToolGroup::Identity),
        "attachment_begin" | "attachment_chunk" | "attachment_commit" | "attachment_share"
        | "attachment_read" | "attachment_list" | "attachment_extract" => {
            Some(ToolGroup::Attachments)
        }
        "notify" | "thread_note" | "compact_thread" | "tidy_sessions" | "purge_sessions"
        | "now" | "describe_image" => Some(ToolGroup::Notify),
        PREPARED_SEND_TOOL => Some(ToolGroup::State),
        "project_memory_read" | "project_memory_update"
        | "project_instructions_read" | "project_instructions_update" => {
            Some(ToolGroup::Projects)
        }
        "session_tag_set" | "session_tag_delete" => Some(ToolGroup::Metadata),
        _ if tool.starts_with("state_")
            || tool.starts_with("task_")
            || tool.starts_with("thread_") =>
        {
            Some(ToolGroup::State)
        }
        _ => None,
    }
}

/// Build the canonical `<grouse-tools>__<tool>` request, preserving arguments verbatim.
pub(crate) fn params(wire: &str, group: ToolGroup, tool: &str, arguments: Value) -> Value {
    debug_assert_eq!(group_for_tool(tool), Some(group));
    json!({
        "sessionId": wire,
        "extensionName": EXTENSION,
        "name": format!("{EXTENSION_KEY}__{tool}"),
        "arguments": arguments,
    })
}

/// Normalise either a canonical or a legacy request to the canonical pair.
pub(crate) fn canonical_params(params: &Value) -> Option<(Value, ToolGroup)> {
    let tool = split_name(params)?;
    let group = group_for_tool(tool)?;
    let mut out = params.clone();
    out["extensionName"] = Value::String(EXTENSION.to_string());
    out["name"] = Value::String(format!("{EXTENSION_KEY}__{tool}"));
    Some((out, group))
}

/// The complete legacy pair for a canonical request, when that tool has one.
/// New contract capabilities deliberately return None: there is no safe old path.
pub(crate) fn legacy_params(params: &Value, group: ToolGroup) -> Option<Value> {
    let tool = split_name(params)?;
    if tool == INFO_TOOL || tool == PREPARED_SEND_TOOL {
        return None;
    }
    let legacy = group.legacy()?;
    let mut out = params.clone();
    out["extensionName"] = Value::String(legacy.extension.to_string());
    out["name"] = Value::String(format!("{}__{tool}", legacy.key));
    Some(out)
}

pub(crate) fn legacy_key(group: ToolGroup) -> Option<&'static str> {
    group.legacy().map(|legacy| legacy.key)
}

/// Select the canonical extension from a session/config extension-list reply.
///
/// The reply contains complete `GooseExtension` objects, not just names. Keeping
/// the object intact lets a hidden session reproduce the chat's canonical MCP
/// endpoint without inheriting unrelated global extensions.
pub(crate) fn canonical_extension(entries: &[Value]) -> Option<Value> {
    entries.iter().find_map(|entry| {
        let key = entry
            .get("extensionKey")
            .or_else(|| entry.get("configKey"))
            .and_then(Value::as_str);
        let extension = entry.get("extension")?;
        let named = extension
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| extension.pointer("/server/name").and_then(Value::as_str));
        (key == Some(EXTENSION_KEY) || (key.is_none() && named == Some(EXTENSION)))
            .then(|| extension.clone())
    })
}

/// Only an explicit unknown-tool answer permits a fallback. Timeouts, permission
/// failures, session failures, and ambiguous transport outcomes are never retried.
pub(crate) fn is_unknown_tool(reply: &Result<Value, AcpError>) -> bool {
    let text = match reply {
        Err(error) => error.to_string(),
        Ok(value) => {
            if !crate::tasks::is_error(value) {
                return false;
            }
            crate::tasks::content_text(value)
        }
    };
    let text = text.to_lowercase();
    text.contains("unknown tool") || text.contains("tool not found")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_and_legacy_pairs_move_together() {
        let legacy = json!({
            "sessionId": "w", "extensionName": "Assistant State",
            "name": "assistantstate__state_items", "arguments": {"limit": 5}
        });
        let (canonical, group) = canonical_params(&legacy).unwrap();
        assert_eq!(group, ToolGroup::State);
        assert_eq!(canonical["extensionName"], "grouse-tools");
        assert_eq!(canonical["name"], "grouse-tools__state_items");
        assert_eq!(canonical["arguments"], legacy["arguments"]);
        let back = legacy_params(&canonical, group).unwrap();
        assert_eq!(back, legacy);
    }

    #[test]
    fn versioned_capabilities_have_no_legacy_send_path() {
        for tool in [INFO_TOOL, PREPARED_SEND_TOOL] {
            let group = group_for_tool(tool).unwrap();
            let canonical = params("w", group, tool, json!({}));
            assert!(legacy_params(&canonical, group).is_none());
        }
        assert!(group_for_tool("nc_mail_send_message").is_none());
    }

    #[test]
    fn project_tools_are_canonical_and_have_no_legacy_fallback() {
        for tool in [
            "project_memory_read",
            "project_memory_update",
            "project_instructions_read",
            "project_instructions_update",
        ] {
            let group = group_for_tool(tool).unwrap();
            assert_eq!(group, ToolGroup::Projects);
            let canonical = params("w", group, tool, json!({"projectId": "alpha"}));
            assert_eq!(canonical["extensionName"], "grouse-tools");
            assert_eq!(canonical["name"], format!("grouse-tools__{tool}"));
            assert!(legacy_params(&canonical, group).is_none());
        }
    }

    #[test]
    fn canonical_extension_selection_ignores_legacy_and_other_extensions() {
        let canonical = json!({
            "type": "mcp",
            "server": {"type": "http", "name": "grouse-tools", "uri": "http://127.0.0.1:8770/mcp"}
        });
        let entries = vec![
            json!({"extensionKey": "attachments", "extension": {"type": "mcp", "server": {"name": "Attachments"}}}),
            json!({"extensionKey": "ask_user", "extension": {"type": "mcp", "server": {"name": "Ask User"}}}),
            json!({"extensionKey": "grouse-tools", "extension": canonical.clone()}),
        ];
        assert_eq!(canonical_extension(&entries), Some(canonical));
        assert_eq!(canonical_extension(&entries[..2]), None);
    }

    #[test]
    fn only_explicit_unknown_tool_answers_are_retryable() {
        assert!(is_unknown_tool(&Err(
            AcpError::internal_error().data("tool not found")
        )));
        assert!(is_unknown_tool(&Err(
            AcpError::internal_error().data("unknown tool x")
        )));
        assert!(!is_unknown_tool(&Err(
            AcpError::internal_error().data("permission denied")
        )));
        assert!(!is_unknown_tool(&Err(
            AcpError::internal_error().data("session not found")
        )));
        assert!(is_unknown_tool(&Ok(json!({"isError": true, "content": [
            {"type": "text", "text": "unknown tool x"}
        ]}))));
        assert!(!is_unknown_tool(&Ok(json!({"isError": true, "content": [
            {"type": "text", "text": "mail refused"}
        ]}))));
    }
}
