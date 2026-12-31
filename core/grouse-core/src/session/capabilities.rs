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
    /// Authentication method IDs advertised by the agent, retained for
    /// capability-aware clients even when no authentication UI is enabled.
    pub auth_methods: Vec<String>,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    /// Goose unstable-method support: `None` means the initialize identity
    /// suggests Goose but requires a bounded probe; `Some(false)` means the
    /// endpoint is plain or the probe failed; `Some(true)` means verified.
    pub goose_support: Option<bool>,
    /// Client-tag support is independent of Goose identity. `None` means not
    /// yet probed or ambiguous; `Some(false)` means the filter was ignored or
    /// failed; `Some(true)` means a filtered list proved a strict subset.
    pub tags_supported: Option<bool>,
    /// Bounds the read-only tag probe to once per connection.
    pub tag_probe_attempted: bool,
}

impl ServerCapabilities {
    /// Does this endpoint support Goose `_goose/unstable/*` methods?
    pub(crate) fn supports_goose(&self) -> bool {
        self.goose_support.unwrap_or(false)
    }

    /// Only a proven strict subset enables tag-dependent behavior. Unknown and
    /// unsupported endpoints retain the legacy, non-tag path.
    pub(crate) fn supports_tags(&self) -> bool {
        self.tags_supported == Some(true)
    }

    /// Claim the single read-only probe for this connection. The state is
    /// fail-closed while the RPC is in flight: a caller that observes the
    /// claim cannot accidentally write tags before the proof arrives.
    pub(crate) fn claim_tag_probe(&mut self) -> bool {
        if self.tag_probe_attempted || !self.supports_goose() || !self.session_list {
            return false;
        }
        self.tag_probe_attempted = true;
        self.tags_supported = Some(false);
        true
    }

    pub(crate) fn finish_tag_probe(&mut self, supported: bool) {
        self.tags_supported = Some(supported);
    }

    fn is_goose_name(name: &str) -> bool {
        name.split(|c: char| !c.is_alphanumeric())
            .any(|part| part.eq_ignore_ascii_case("goose"))
    }

    /// Detect Goose support from a raw initialize response `Value`.
    fn detect_goose(value: &Value, agent_name: Option<&str>) -> bool {
        // Match the goose identity token, including names such as "goose serve",
        // without treating unrelated names such as "notgoose" as Goose.
        if let Some(name) = agent_name {
            if Self::is_goose_name(name) {
                return true;
            }
        }
        // Or the response carries goose-specific `_meta` (e.g. `_meta.goose`).
        value
            .get("_meta")
            .and_then(|meta| meta.get("goose"))
            .is_some()
    }
}

impl ServerCapabilities {
    pub(crate) fn from_typed(response: &InitializeResponse) -> Self {
        let capabilities = &response.agent_capabilities;
        let prompt = &capabilities.prompt_capabilities;
        let mcp = &capabilities.mcp_capabilities;
        let sessions = &capabilities.session_capabilities;
        let agent_name = response.agent_info.as_ref().map(|info| info.name.clone());
        let goose_support = if Self::detect_goose_raw(response, agent_name.as_deref()) {
            None
        } else {
            Some(false)
        };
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
            auth_methods: response
                .auth_methods
                .iter()
                .map(|method| method.id().to_string())
                .collect(),
            agent_name,
            agent_version: response
                .agent_info
                .as_ref()
                .map(|info| info.version.clone()),
            goose_support,
            tags_supported: None,
            tag_probe_attempted: false,
        }
    }

    /// Goose detection from the typed response: the agent identity names goose,
    /// or the typed `_meta` carries a goose key.
    fn detect_goose_raw(response: &InitializeResponse, agent_name: Option<&str>) -> bool {
        if let Some(name) = agent_name {
            if Self::is_goose_name(name) {
                return true;
            }
        }
        response
            .meta
            .as_ref()
            .and_then(|meta| meta.get("goose"))
            .is_some()
    }

    pub(crate) fn from_value(value: &Value) -> Self {
        let agent_name = value
            .get("agentInfo")
            .and_then(|info| info.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let goose_identity = Self::detect_goose(value, agent_name.as_deref());
        match serde_json::from_value::<InitializeResponse>(value.clone()) {
            Ok(response) => {
                let mut caps = Self::from_typed(&response);
                // The raw-value detection is authoritative when the typed
                // parse lost the `_meta` (unknown fields are dropped by serde).
                caps.goose_support = if goose_identity { None } else { Some(false) };
                caps
            }
            Err(error) => {
                eprintln!("grouse-core: could not parse initialize capabilities: {error}");
                ServerCapabilities {
                    goose_support: if goose_identity { None } else { Some(false) },
                    ..Self::default()
                }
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
        assert!(capabilities.goose_support.is_none());
        let mut probed = capabilities.clone();
        probed.goose_support = Some(true);
        assert!(probed.supports_goose());

        let typed: InitializeResponse = serde_json::from_value(value).unwrap();
        assert_eq!(capabilities, ServerCapabilities::from_typed(&typed));
    }

    #[test]
    fn authentication_methods_are_retained() {
        let capabilities = ServerCapabilities::from_value(&json!({
            "protocolVersion": 1,
            "authMethods": [
                {"type": "agent", "id": "password", "name": "Password"},
                {"type": "agent", "id": "device-code", "name": "Device code"}
            ]
        }));
        assert_eq!(capabilities.auth_methods, ["password", "device-code"]);
    }

    #[test]
    fn minimal_response_and_null_subcapabilities_are_not_supported() {
        let minimal = ServerCapabilities::from_value(&json!({"protocolVersion": 1}));
        assert_eq!(minimal.protocol_version, 1);
        assert!(!minimal.supports_goose());
        let other = ServerCapabilities::from_value(&json!({
            "protocolVersion": 1,
            "agentInfo": {"name": "another-acp-server"}
        }));
        assert!(!other.supports_goose());
        assert_eq!(
            minimal,
            ServerCapabilities {
                protocol_version: 1,
                goose_support: Some(false),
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
    fn goose_identity_matches_token_boundaries_and_requests_a_probe() {
        for name in ["goose", "goose serve", "Goose/1.0", "acp-goose"] {
            let capabilities = ServerCapabilities::from_value(&json!({
                "protocolVersion": 1,
                "agentInfo": {"name": name}
            }));
            assert_eq!(
                capabilities.goose_support, None,
                "{name:?} should require the bounded Goose probe"
            );
        }
        for name in ["notgoose", "goosefish", "another-acp-server"] {
            let capabilities = ServerCapabilities::from_value(&json!({
                "protocolVersion": 1,
                "agentInfo": {"name": name}
            }));
            assert_eq!(
                capabilities.goose_support,
                Some(false),
                "{name:?} must remain a plain ACP endpoint"
            );
        }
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

    #[test]
    fn tag_probe_is_single_shot_and_fail_closed_while_pending() {
        let mut capabilities = ServerCapabilities {
            goose_support: Some(true),
            session_list: true,
            ..ServerCapabilities::default()
        };
        assert!(!capabilities.supports_tags());
        assert!(capabilities.claim_tag_probe());
        assert!(!capabilities.supports_tags());
        assert!(!capabilities.claim_tag_probe());
        capabilities.finish_tag_probe(true);
        assert!(capabilities.supports_tags());
        assert!(!capabilities.claim_tag_probe());
    }
}
