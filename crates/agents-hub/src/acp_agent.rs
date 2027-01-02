//! Custom ACP agent registration types and input validation.

use crate::contracts::{McpServer, McpTransport, mcp_header_parts};
use crate::manifest::Manifest;
use crate::refusal::{FailureStage, Refusal, Refused};
use crate::supervise::env::reserved_env_key;

const MAX_RESUME_BYTES: usize = 512;
const MAX_PROGRAM_BYTES: usize = 1024;
const MAX_MCP_SERVERS: usize = 16;
const MAX_MCP_ARGS: usize = 64;
const MAX_MCP_ARG_BYTES: usize = 4096;
const MAX_MCP_ENV_KEYS: usize = 32;
const MAX_MCP_URL_BYTES: usize = 2048;

/// Optional ACP client identity sent in the `initialize` handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClientInfo {
    /// Client implementation name.
    pub name: String,
    /// Client implementation version.
    pub version: String,
}

impl ClientInfo {
    /// Creates an ACP client identity.
    #[must_use]
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
        }
    }

    /// Replaces the client implementation name.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Replaces the client implementation version.
    #[must_use]
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }
}

/// A custom ACP agent subprocess registration request.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AcpAgentSpec {
    /// Entry identifier; unique within one hub.
    pub id: String,
    /// Bare executable name resolved on the caller `PATH`, or a trusted absolute program path.
    /// See docs/quickstart-rust.md.
    pub program: String,
    /// Argument vector passed to the agent process.
    pub argv: Vec<String>,
    /// Optional ACP client identity for the handshake.
    pub client_info: Option<ClientInfo>,
}

impl AcpAgentSpec {
    /// Creates a custom ACP agent registration.
    #[must_use]
    pub fn new(id: impl Into<String>, program: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            program: program.into(),
            argv: Vec::new(),
            client_info: None,
        }
    }

    /// Replaces the stable entry identifier.
    #[must_use]
    pub fn with_id(mut self, id: String) -> Self {
        self.id = id;
        self
    }

    /// Replaces the agent program.
    #[must_use]
    pub fn with_program(mut self, program: String) -> Self {
        self.program = program;
        self
    }

    /// Replaces the argument vector.
    #[must_use]
    pub fn with_argv(mut self, argv: Vec<String>) -> Self {
        self.argv = argv;
        self
    }

    /// Replaces the optional client identity.
    #[must_use]
    pub fn with_client_info(mut self, client_info: Option<ClientInfo>) -> Self {
        self.client_info = client_info;
        self
    }
}

pub(crate) fn refusal(code: Refusal, id: &str, rule: &str) -> Refused {
    Refused {
        code,
        message: format!("entry `{id}`: {rule}"),
        source: None,
        prompt_dispatched: false,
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
        prompt_dispatched: false,
    }
}

fn normalize_spelling(name: &str) -> String {
    name.trim().to_lowercase()
}

pub(crate) fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && matches!(bytes[0], b'a'..=b'z' | b'0'..=b'9')
        && bytes[1..]
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

#[cfg(not(windows))]
pub(crate) fn valid_program(program: &str) -> bool {
    if program.is_empty()
        || program.len() > MAX_PROGRAM_BYTES
        || program == "."
        || program == ".."
        || program.contains('\0')
        || program.contains('\\')
    {
        return false;
    }
    if std::path::Path::new(program).is_absolute() {
        return !program.ends_with('/')
            && program
                .split('/')
                .skip(1)
                .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    }
    !program.contains('/')
}

#[cfg(windows)]
pub(crate) fn valid_program(program: &str) -> bool {
    if program.is_empty()
        || program.len() > MAX_PROGRAM_BYTES
        || program == "."
        || program == ".."
        || program.contains('\0')
        || program.chars().any(char::is_control)
    {
        return false;
    }
    let bytes = program.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        if bytes[2] != b'\\' && bytes[2] != b'/' {
            return false;
        }
        return program[3..]
            .split(['\\', '/'])
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    }
    !program.contains(['/', '\\', ':'])
}

fn check_trusted_absolute_program(program: &str) -> Result<(), crate::handles::TrustFailureReason> {
    if !std::path::Path::new(program).is_absolute() {
        return Ok(());
    }
    let uid = crate::handles::current_uid();
    crate::handles::trusted_file_chain(std::path::Path::new(program), uid).map(|_| ())
}

fn valid_client_field(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

pub(crate) fn valid_env_key(key: &str) -> bool {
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
            "program must be a bare name or a trusted absolute file of at most 1024 bytes",
        ));
    }
    if let Err(reason) = check_trusted_absolute_program(&spec.program) {
        return Err(Refused {
            code: Refusal::UntrustedFile,
            message: format!(
                "entry `{}`: program or shebang interpreter is not a trusted file: {reason}",
                spec.id
            ),
            source: Some(Box::new(reason)),
            prompt_dispatched: false,
        }
        .with_stage(FailureStage::Trust));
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
    Ok(())
}

fn invalid_value(rule: &str) -> Refused {
    Refused {
        code: Refusal::InvalidInput,
        message: format!("mcp_servers: {rule}"),
        source: None,
        prompt_dispatched: false,
    }
}

/// Validates a resume token as 1..=512 ASCII graphic bytes.
pub(crate) fn validate_resume(token: &str) -> Result<(), Refused> {
    if token.is_empty()
        || token.len() > MAX_RESUME_BYTES
        || !token.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
    {
        return Err(Refused {
            code: Refusal::InvalidInput,
            message: "resume must be 1 to 512 ASCII graphic bytes".to_owned(),
            source: None,
            prompt_dispatched: false,
        });
    }
    Ok(())
}

/// Validates MCP server request limits, names and transport fields in pinned order.
pub(crate) fn validate_mcp_servers(servers: &[McpServer]) -> Result<(), Refused> {
    if servers.len() > MAX_MCP_SERVERS {
        return Err(invalid_value("at most 16 servers are allowed"));
    }
    for (index, server) in servers.iter().enumerate() {
        if !valid_id(&server.name) {
            return Err(invalid_value(
                "names must be non-empty, at most 64 bytes, and match [a-z0-9][a-z0-9-_]*",
            ));
        }
        if servers[..index]
            .iter()
            .any(|prior| prior.name == server.name)
        {
            return Err(invalid_input(
                &server.name,
                "mcp server names must be unique",
            ));
        }
    }
    for server in servers {
        validate_mcp_transport(server)?;
    }
    Ok(())
}

/// Validates one MCP server name and transport.
///
/// # Errors
///
/// Returns `INVALID_INPUT` when the name, program, arguments, environment keys
/// or URL violate the MCP server limits, or `UNTRUSTED_FILE` when the program
/// is not a trusted executable; errors name the server, never a value.
/// See docs/quickstart-rust.md.
pub fn validate_mcp_server(server: &McpServer) -> Result<(), Refused> {
    if !valid_id(&server.name) {
        return Err(invalid_value(
            "names must be non-empty, at most 64 bytes, and match [a-z0-9][a-z0-9-_]*",
        ));
    }
    validate_mcp_transport(server)
}

fn validate_mcp_transport(server: &McpServer) -> Result<(), Refused> {
    match &server.transport {
        McpTransport::Stdio {
            command,
            args,
            env_keys,
        } => validate_mcp_stdio(&server.name, command, args, env_keys),
        McpTransport::Http {
            url,
            header_env_keys,
        }
        | McpTransport::Sse {
            url,
            header_env_keys,
        } => {
            validate_mcp_url(&server.name, url)?;
            validate_header_env_keys(&server.name, header_env_keys)
        }
    }
}

fn validate_header_env_keys(name: &str, keys: &[String]) -> Result<(), Refused> {
    if keys.len() > MAX_MCP_ENV_KEYS {
        return Err(invalid_input(
            name,
            "header_env_keys must contain at most 32 entries",
        ));
    }
    let mut seen_headers: Vec<String> = Vec::with_capacity(keys.len());
    for entry in keys {
        let (header, key) = mcp_header_parts(entry);
        if !valid_env_key(key) {
            return Err(invalid_input(
                name,
                "header_env_keys entries must match [A-Z_][A-Z0-9_]* and be at most 128 bytes",
            ));
        }
        if key.starts_with('_') || key.ends_with('_') {
            return Err(invalid_input(
                name,
                "header_env_keys entries must not start or end with an underscore",
            ));
        }
        if !valid_mcp_header_name(&header) {
            return Err(invalid_input(
                name,
                "header_env_keys header names must be non-empty HTTP header tokens of at most 128 bytes",
            ));
        }
        let normalized = header.to_ascii_lowercase();
        if seen_headers.contains(&normalized) {
            return Err(invalid_input(
                name,
                "header_env_keys must not contain duplicate names",
            ));
        }
        seen_headers.push(normalized);
        if reserved_env_key(key) {
            return Err(invalid_input(
                name,
                "header_env_keys must not name loader, fixture, or base host variables",
            ));
        }
    }
    Ok(())
}

fn valid_mcp_header_name(header: &str) -> bool {
    let bytes = header.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && bytes.iter().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn validate_mcp_stdio(
    name: &str,
    program: &str,
    args: &[String],
    env_keys: &[String],
) -> Result<(), Refused> {
    if !valid_program(program) {
        return Err(invalid_input(
            name,
            "program must be a bare name or a trusted absolute file of at most 1024 bytes",
        ));
    }
    if let Err(reason) = check_trusted_absolute_program(program) {
        return Err(Refused {
            code: Refusal::UntrustedFile,
            message: format!("mcp_servers: {name}: program is not a trusted executable: {reason}"),
            source: Some(Box::new(reason)),
            prompt_dispatched: false,
        }
        .with_stage(FailureStage::Trust));
    }
    if program.contains('\0') {
        return Err(invalid_input(name, "program must not contain NUL bytes"));
    }
    if args.len() > MAX_MCP_ARGS {
        return Err(invalid_input(name, "args must contain at most 64 entries"));
    }
    for arg in args {
        if arg.len() > MAX_MCP_ARG_BYTES {
            return Err(invalid_input(
                name,
                "args entries must be at most 4096 bytes",
            ));
        }
        if arg.contains('\0') {
            return Err(invalid_input(
                name,
                "args entries must not contain NUL bytes",
            ));
        }
    }
    if env_keys.len() > MAX_MCP_ENV_KEYS {
        return Err(invalid_input(
            name,
            "env_keys must contain at most 32 entries",
        ));
    }
    for (index, key) in env_keys.iter().enumerate() {
        if !valid_env_key(key) {
            return Err(invalid_input(
                name,
                "env_keys entries must match [A-Z_][A-Z0-9_]* and be at most 128 bytes",
            ));
        }
        if env_keys[..index].contains(key) {
            return Err(invalid_input(
                name,
                "env_keys must not contain duplicate names",
            ));
        }
        if reserved_env_key(key) {
            return Err(invalid_input(
                name,
                "env_keys must not name loader, fixture, or base host variables",
            ));
        }
    }
    Ok(())
}

fn validate_mcp_url(name: &str, url: &str) -> Result<(), Refused> {
    if url.is_empty() || url.len() > MAX_MCP_URL_BYTES {
        return Err(invalid_input(name, "url must be 1 to 2048 bytes"));
    }
    if url
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(invalid_input(
            name,
            "url must not contain control characters or whitespace",
        ));
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(invalid_input(name, "url must use http or https"));
    };
    if !matches!(scheme, "http" | "https") {
        return Err(invalid_input(name, "url must use http or https"));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || !authority_has_host(authority) {
        return Err(invalid_input(name, "url must contain a host"));
    }
    if authority.contains('@') {
        return Err(invalid_input(name, "url must not contain userinfo"));
    }
    if url.contains('#') {
        return Err(invalid_input(name, "url must not contain a fragment"));
    }
    Ok(())
}

fn authority_has_host(authority: &str) -> bool {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((host, suffix)) = bracketed.split_once(']') else {
            return false;
        };
        return !host.is_empty() && (suffix.is_empty() || suffix.starts_with(':'));
    }
    !authority
        .split_once(':')
        .map_or(authority, |(host, _)| host)
        .is_empty()
}
