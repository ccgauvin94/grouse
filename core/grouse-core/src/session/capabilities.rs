// SPDX-License-Identifier: AGPL-3.0-or-later

//! Normalized ACP initialization capabilities.
//!
//! The main wire carries JSON and Roam carries the SDK's typed response. Keep
//! the conversion here so both transports expose the same per-connection view.
//! Unknown or malformed capabilities degrade to `Default`; they never fail a
//! successful initialize handshake.

use agent_client_protocol::schema::v1::InitializeResponse;
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ServerCapabilities {
    pub protocol_version: u16,
    pub load_session: bool,
    pub prompt_image: bool,
    pub prompt_audio: bool,
    pub prompt_embedded_context: bool,
    pub mcp_http: bool,
    pub mcp_sse: bool,
    pub session_list: bool,
    pub session_delete: bool,
    pub session_additional_directories: bool,
    pub session_resume: bool,
    pub session_close: bool,
    pub auth_logout: bool,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
}

impl ServerCapabilities {
    pub(crate) fn from_typed(response: &InitializeResponse) -> Self {
        let capabilities = &response.agent_capabilities;
        let prompt = &capabilities.prompt_capabilities;
        let mcp = &capabilities.mcp_capabilities;
        let sessions = &capabilities.session_capabilities;
        Self {
            protocol_version: response.protocol_version.as_u16(),
            load_session: capabilities.load_session,
            prompt_image: prompt.image,
            prompt_audio: prompt.audio,
            prompt_embedded_context: prompt.embedded_context,
            mcp_http: mcp.http,
            mcp_sse: mcp.sse,
            session_list: sessions.list.is_some(),
            session_delete: sessions.delete.is_some(),
            session_additional_directories: sessions.additional_directories.is_some(),
            session_resume: sessions.resume.is_some(),
            session_close: sessions.close.is_some(),
            auth_logout: capabilities.auth.logout.is_some(),
            agent_name: response.agent_info.as_ref().map(|info| info.name.clone()),
            agent_version: response
                .agent_info
                .as_ref()
                .map(|info| info.version.clone()),
        }
    }

    pub(crate) fn from_value(value: &Value) -> Self {
        match serde_json::from_value::<InitializeResponse>(value.clone()) {
            Ok(response) => Self::from_typed(&response),
            Err(error) => {
                eprintln!("grouse-core: could not parse initialize capabilities: {error}");
                Self::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_full_capabilities_and_agent_identity() {
        let value = json!({
            "protocolVersion": 1,
            "agentInfo": {"name": "goose", "version": "1.64.0"},
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": {
                    "image": true,
                    "audio": false,
                    "embeddedContext": true
                },
                "mcpCapabilities": {"http": true, "sse": false},
                "sessionCapabilities": {
                    "list": {},
                    "delete": {},
                    "additionalDirectories": {},
                    "resume": {},
                    "close": {}
                },
                "auth": {"logout": {}}
            }
        });
        let capabilities = ServerCapabilities::from_value(&value);
        assert_eq!(capabilities.protocol_version, 1);
        assert!(capabilities.load_session);
        assert!(capabilities.prompt_image);
        assert!(!capabilities.prompt_audio);
        assert!(capabilities.prompt_embedded_context);
        assert!(capabilities.mcp_http);
        assert!(!capabilities.mcp_sse);
        assert!(capabilities.session_list);
        assert!(capabilities.session_delete);
        assert!(capabilities.session_additional_directories);
        assert!(capabilities.session_resume);
        assert!(capabilities.session_close);
        assert!(capabilities.auth_logout);
        assert_eq!(capabilities.agent_name.as_deref(), Some("goose"));
        assert_eq!(capabilities.agent_version.as_deref(), Some("1.64.0"));

        let typed: InitializeResponse = serde_json::from_value(value).unwrap();
        assert_eq!(capabilities, ServerCapabilities::from_typed(&typed));
    }

    #[test]
    fn minimal_response_and_null_subcapabilities_are_not_supported() {
        let minimal = ServerCapabilities::from_value(&json!({"protocolVersion": 1}));
        assert_eq!(minimal.protocol_version, 1);
        assert_eq!(
            minimal,
            ServerCapabilities {
                protocol_version: 1,
                ..ServerCapabilities::default()
            }
        );

        let nulls = ServerCapabilities::from_value(&json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "sessionCapabilities": {"list": null, "delete": null}
            }
        }));
        assert!(!nulls.session_list);
        assert!(!nulls.session_delete);

        let empty_objects = ServerCapabilities::from_value(&json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "sessionCapabilities": {"list": {}, "delete": {}}
            }
        }));
        assert!(empty_objects.session_list);
        assert!(empty_objects.session_delete);
    }

    #[test]
    fn malformed_capabilities_fall_back_without_losing_protocol_version() {
        let capabilities = ServerCapabilities::from_value(&json!({
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": "not-a-boolean"}
        }));
        assert_eq!(capabilities.protocol_version, 1);
        assert!(!capabilities.load_session);
    }
}
