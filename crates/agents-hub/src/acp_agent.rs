//! Custom ACP agent registration types and input validation.

use crate::manifest::Manifest;
use crate::refusal::{Refusal, Refused};
use crate::supervise::env::{
    acp_registration_env_key_allowed, credential_shaped_env_key, reserved_env_key,
};

/// Optional ACP client identity sent in the `initialize` handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    /// Client implementation name.
    pub name: String,
    /// Client implementation version.
    pub version: String,
}

/// A custom ACP agent subprocess registration request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpAgentSpec {
    /// Entry identifier; unique within one hub.
    pub id: String,
    /// Bare executable name resolved on the login `PATH`.
    pub program: String,
    /// Argument vector passed to the agent process.
    pub argv: Vec<String>,
    /// Optional ACP client identity for the handshake.
    pub client_info: Option<ClientInfo>,
    /// Host environment variable names forwarded to the agent process.
    pub env_keys: Vec<String>,
}

pub(crate) fn refusal(code: Refusal, id: &str, rule: &str) -> Refused {
    Refused {
        code,
        message: format!("entry `{id}`: {rule}"),
        source: None,
    }
}

fn invalid_input(id: &str, rule: &str) -> Refused {
    refusal(Refusal::InvalidInput, id, rule)
}

fn invalid_id(rule: &str) -> Refused {
    Refused {
        code: Refusal::InvalidInput,
        message: format!("entry id: {rule}"),
        source: None,
    }
}

fn normalize_spelling(name: &str) -> String {
    name.trim().to_lowercase()
}

fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && matches!(bytes[0], b'a'..=b'z' | b'0'..=b'9')
        && bytes[1..]
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

fn valid_program(program: &str) -> bool {
    !program.is_empty()
        && program.len() <= 256
        && program != "."
        && program != ".."
        && !program.contains('/')
}

fn valid_client_field(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

fn valid_env_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && matches!(bytes[0], b'A'..=b'Z' | b'_')
        && bytes[1..]
            .iter()
            .all(|byte| matches!(byte, b'A'..=b'Z' | b'0'..=b'9' | b'_'))
}

/// Validates the non-discovery registration rules in pinned order.
pub(crate) fn validate_acp_agent_spec(
    spec: &AcpAgentSpec,
    builtin: &Manifest,
) -> Result<(), Refused> {
    if !valid_id(&spec.id) {
        return Err(invalid_id(
            "id must be non-empty, at most 64 bytes, and match [a-z0-9][a-z0-9-_]*",
        ));
    }
    let spelling = normalize_spelling(&spec.id);
    if builtin.entries.iter().any(|entry| {
        normalize_spelling(&entry.id) == spelling
            || entry
                .command
                .iter()
                .chain(&entry.aliases)
                .any(|name| normalize_spelling(name) == spelling)
    }) {
        return Err(invalid_input(
            &spec.id,
            "id collides with a built-in entry or spelling",
        ));
    }
    if !valid_program(&spec.program) {
        return Err(invalid_input(
            &spec.id,
            "program must be a bare name of at most 256 bytes",
        ));
    }
    if spec.argv.iter().any(|arg| arg.contains('\0')) {
        return Err(invalid_input(
            &spec.id,
            "argv entries must not contain NUL bytes",
        ));
    }
    if let Some(info) = &spec.client_info {
        if !valid_client_field(&info.name) {
            return Err(invalid_input(
                &spec.id,
                "client_info name must be non-empty, at most 128 bytes, and free of control characters",
            ));
        }
        if !valid_client_field(&info.version) {
            return Err(invalid_input(
                &spec.id,
                "client_info version must be non-empty, at most 128 bytes, and free of control characters",
            ));
        }
    }
    for (index, key) in spec.env_keys.iter().enumerate() {
        if !valid_env_key(key) {
            return Err(invalid_input(
                &spec.id,
                "env_keys entries must match [A-Z_][A-Z0-9_]* and be at most 128 bytes",
            ));
        }
        if spec.env_keys[..index].contains(key) {
            return Err(invalid_input(
                &spec.id,
                "env_keys must not contain duplicate names",
            ));
        }
        if credential_shaped_env_key(key) {
            return Err(invalid_input(
                &spec.id,
                "env_keys are not permitted; use approved extension names",
            ));
        }
        if reserved_env_key(key) {
            return Err(invalid_input(
                &spec.id,
                "env_keys must not name loader, fixture, or base host variables",
            ));
        }
        if !acp_registration_env_key_allowed(key) {
            return Err(invalid_input(
                &spec.id,
                "env_keys must name only explicitly approved non-secret extension variables outside reserved namespaces",
            ));
        }
    }
    Ok(())
}
