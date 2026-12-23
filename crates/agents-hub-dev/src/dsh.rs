use agents_hub::{
    Capabilities, CapabilitySupportSet, Driver, DriverId, ModelSelection, ProbeReport,
    PureReasoningSupport, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions,
    SessionProfile, StructuredShotSupport, Transport,
};
use async_trait::async_trait;

use crate::launcher::{GuardedSession, refused, shell_quote, wrapper_registry, write_wrapper};

/// Supported provider protocols for a loopback-only DSH profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DshApi {
    OpenAiCompletions,
    OpenAiResponses,
    AnthropicMessages,
}

impl DshApi {
    fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiCompletions => "openai-completions",
            Self::OpenAiResponses => "openai-responses",
            Self::AnthropicMessages => "anthropic-messages",
        }
    }
}

/// Explicit provider selection for a credential-free, loopback-only DSH profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DshModelConfig {
    pub provider: String,
    pub model: String,
    pub api: DshApi,
    pub base_url: String,
}

fn invalid_input(message: &str) -> Refused {
    Refused {
        code: agents_hub::Refusal::InvalidInput,
        message: message.to_owned(),
        source: None,
    }
}

fn validate_loopback_config(config: &DshModelConfig) -> Result<(), Refused> {
    if config.provider.trim().is_empty() || config.model.trim().is_empty() {
        return Err(invalid_input("DSH provider and model must be nonempty"));
    }
    if config.provider != config.provider.trim() || config.model != config.model.trim() {
        return Err(invalid_input(
            "DSH provider and model must not have surrounding whitespace",
        ));
    }
    let invalid_url = || {
        invalid_input(
            "DSH base URL must be an absolute HTTP(S) loopback URL with an explicit port and no userinfo, query, fragment or unsupported path",
        )
    };
    if config
        .base_url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(invalid_url());
    }
    let Some((scheme, rest)) = config.base_url.split_once("://") else {
        return Err(invalid_url());
    };
    if !matches!(scheme, "http" | "https") {
        return Err(invalid_url());
    }
    let (authority, path) = rest
        .split_once('/')
        .map_or((rest, ""), |(authority, path)| (authority, path));
    if !matches!(path, "" | "v1") {
        return Err(invalid_url());
    }
    let port_text = if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, suffix)) = rest.split_once(']') else {
            return Err(invalid_url());
        };
        if host != "::1" {
            return Err(invalid_url());
        }
        let Some(port) = suffix.strip_prefix(':') else {
            return Err(invalid_url());
        };
        port
    } else {
        let Some((host, port)) = authority.rsplit_once(':') else {
            return Err(invalid_url());
        };
        if !host.eq_ignore_ascii_case("127.0.0.1") && !host.eq_ignore_ascii_case("localhost") {
            return Err(invalid_url());
        }
        port
    };
    let Ok(port) = port_text.parse::<u16>() else {
        return Err(invalid_url());
    };
    if port == 0 {
        return Err(invalid_url());
    }
    Ok(())
}

fn render_profile(config: &DshModelConfig) -> String {
    let mut models = serde_json::Map::new();
    models.insert(
        config.model.clone(),
        serde_json::json!({"contextWindow": 8192, "maxTokens": 256}),
    );
    let patch = serde_json::json!([
        {
            "id": "llm",
            "config": {
                "allowLoopbackHttp": true,
                "providers": {
                    &config.provider: {
                        "api": config.api.as_str(),
                        "baseURL": &config.base_url,
                        "models": models,
                    }
                }
            }
        },
        {
            "id": "agent-default-model",
            "config": {"provider": &config.provider, "model": &config.model}
        }
    ]);
    serde_json::to_string_pretty(&patch).unwrap_or_else(|_| "[]".to_owned())
}

fn render_dump_config(config: &DshModelConfig) -> String {
    let provider = serde_json::to_string(&config.provider).unwrap_or_else(|_| "\"\"".to_owned());
    let model = serde_json::to_string(&config.model).unwrap_or_else(|_| "\"\"".to_owned());
    format!(
        "- id: agent-default-model\n  name: '@deepseek-ai/dsh-agent-default-model'\n  config:\n    provider: {provider}\n    model: {model}"
    )
}

const PRIVATE_HOME_DIR: &str = "dsh-home";

fn dsh_wrapper_script(
    real: &std::path::Path,
    root: &std::path::Path,
    profile: &str,
    dump_config: &str,
) -> String {
    let real = shell_quote(&real.to_string_lossy());
    let dir = shell_quote(&root.join(PRIVATE_HOME_DIR).to_string_lossy());
    let dump_config = shell_quote(dump_config);
    format!(
        "#!/bin/sh\nset -e\npath=\"$PATH\"\ndir={dir}\nfor arg in \"$@\"; do\n  if [ \"$arg\" = \"--dump-config\" ]; then\n    printf '%s\\n' {dump_config}\n    exit 0\n  fi\n  if [ \"$arg\" = \"--version\" ] || [ \"$arg\" = \"-v\" ]; then\n    exec /usr/bin/env -i HOME=\"$dir\" DSH_HOME=\"$dir\" PATH=\"$path\" {real} \"$@\"\n  fi\ndone\numask 077\nmkdir -p \"$dir/profiles/sdk\"\nchmod 700 \"$dir\" \"$dir/profiles\" \"$dir/profiles/sdk\"\ncat > \"$dir/profiles/sdk/cordis.patch.yml\" <<'__AGENTS_HUB_DEV_PROFILE_EOF__'\n{profile}\n__AGENTS_HUB_DEV_PROFILE_EOF__\nchmod 600 \"$dir/profiles/sdk/cordis.patch.yml\"\nexec /usr/bin/env -i HOME=\"$dir\" DSH_HOME=\"$dir\" PATH=\"$path\" {real} \"$@\"\n"
    )
}

/// Development driver that owns the removed loopback profile and HOME isolation.
#[derive(Debug, Clone)]
pub struct DshLoopbackDriver {
    config: DshModelConfig,
    driver: agents_hub::DshDriver,
}

impl DshLoopbackDriver {
    /// Creates a driver with one validated credential-free loopback provider.
    ///
    /// # Errors
    /// Returns [`agents_hub::Refusal::InvalidInput`] for an invalid loopback endpoint.
    pub fn with_model_config(config: DshModelConfig) -> Result<Self, Refused> {
        validate_loopback_config(&config)?;
        Ok(Self {
            config,
            driver: agents_hub::DshDriver::new(),
        })
    }

    /// Creates a driver with explicit request budgets.
    pub fn with_timeouts(
        config: DshModelConfig,
        timeouts: agents_hub::DshTimeouts,
    ) -> Result<Self, Refused> {
        validate_loopback_config(&config)?;
        Ok(Self {
            config,
            driver: agents_hub::DshDriver::with_timeouts(timeouts),
        })
    }
}

#[async_trait]
impl Driver for DshLoopbackDriver {
    fn id(&self) -> DriverId {
        self.driver.id()
    }

    fn transport(&self) -> Transport {
        self.driver.transport()
    }

    fn declared(&self) -> Capabilities {
        self.driver.declared()
    }

    fn support(&self) -> CapabilitySupportSet {
        self.driver.support()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        self.driver.supported_profiles()
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        self.driver.pure_reasoning_support()
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        self.driver.structured_shot_support()
    }

    fn supports_model_selection(&self) -> bool {
        true
    }

    fn supports_model_provider(&self) -> bool {
        true
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        let original = registry.resolve(runtime)?;
        let dir = tempfile::tempdir().map_err(|_| refused("DSH wrapper directory failed"))?;
        let script = dsh_wrapper_script(
            &original.canonical,
            dir.path(),
            &render_profile(&self.config),
            &render_dump_config(&self.config),
        );
        let program = write_wrapper(dir.path(), &script)?;
        let (wrapped, handle) = wrapper_registry(&original, &program)?;
        self.driver.probe(&handle, &wrapped, profile).await
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let original = registry.resolve(runtime)?;
        let dir = tempfile::tempdir().map_err(|_| refused("DSH wrapper directory failed"))?;
        let script = dsh_wrapper_script(
            &original.canonical,
            dir.path(),
            &render_profile(&self.config),
            &render_dump_config(&self.config),
        );
        let program = write_wrapper(dir.path(), &script)?;
        let (wrapped, handle) = wrapper_registry(&original, &program)?;
        let mut options = options;
        options.model = Some(
            ModelSelection::new(self.config.model.clone())
                .with_provider(Some(self.config.provider.clone())),
        );
        let inner = self.driver.open(&handle, &wrapped, options).await?;
        Ok(Box::new(GuardedSession::new(inner, dir)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loopback_config(base_url: &str) -> DshModelConfig {
        DshModelConfig {
            provider: "loopback".to_owned(),
            model: "loopback-model".to_owned(),
            api: DshApi::OpenAiCompletions,
            base_url: base_url.to_owned(),
        }
    }

    #[test]
    fn loopback_validation_rejects_invalid_or_non_loopback_inputs() {
        for base_url in [
            "",
            "example.com",
            "ftp://127.0.0.1:8080/v1",
            "http://example.com:8080/v1",
            "http://127.0.0.1/v1",
            "http://127.0.0.1:0/v1",
            "http://127.0.0.1:65536/v1",
            "http://user@127.0.0.1:8080/v1",
            "http://127.0.0.1:8080/v1?key=x",
            "http://127.0.0.1:8080/v1#x",
            "http://127.0.0.1:8080/v2",
            "http://[::1]/v1",
            "http://localhost:8080/v1/",
            " http://localhost:8080/v1",
        ] {
            assert_eq!(
                DshLoopbackDriver::with_model_config(loopback_config(base_url))
                    .err()
                    .map(|error| error.code),
                Some(agents_hub::Refusal::InvalidInput),
                "{base_url:?}"
            );
        }
        for base_url in [
            "https://localhost:443",
            "http://[::1]:8080/v1",
            "http://127.0.0.1:8080",
        ] {
            DshLoopbackDriver::with_model_config(loopback_config(base_url))
                .expect("valid loopback config");
        }
    }

    #[test]
    fn generated_profile_contains_only_the_selected_provider_and_no_credentials() {
        let mut config = loopback_config("http://127.0.0.1:8080/v1");
        config.provider = "loopback:\"quoted\"".to_owned();
        config.api = DshApi::AnthropicMessages;
        let text = render_profile(&config);
        let patch: serde_json::Value = serde_json::from_str(&text).expect("profile JSON");
        assert_eq!(patch.as_array().expect("patch list").len(), 2);
        let providers = patch[0]["config"]["providers"]
            .as_object()
            .expect("providers");
        assert_eq!(providers.len(), 1);
        let provider = &providers[&config.provider];
        assert_eq!(provider["api"], "anthropic-messages");
        assert_eq!(provider["baseURL"], config.base_url);
        assert!(provider["models"].get(&config.model).is_some());
        assert_eq!(
            patch[1]["config"],
            serde_json::json!({"provider": config.provider, "model": config.model})
        );
        let lower = text.to_ascii_lowercase();
        for forbidden in ["apikey", "apikeyenv", "credential", "fallback", "deepseek"] {
            assert!(!lower.contains(forbidden), "profile contains {forbidden}");
        }
    }

    #[test]
    fn generated_wrapper_uses_approved_private_home_without_attempt_env() {
        let root = tempfile::tempdir().expect("wrapper root");
        let real = std::path::Path::new("/opt/agents-hub/bin/dsh");
        let script = dsh_wrapper_script(real, root.path(), "profile-body", "dump-body");
        for forbidden in ["DSH_ATTEMPT_DIR", "DSH_ATTEMPT_ID"] {
            assert!(!script.contains(forbidden), "wrapper contains {forbidden}");
        }
        let home = shell_quote(&root.path().join("dsh-home").to_string_lossy());
        assert!(script.contains(&format!("dir={home}")));
        assert!(script.contains("umask 077"));
        assert!(script.contains("mkdir -p \"$dir/profiles/sdk\""));
        assert!(script.contains("chmod 700 \"$dir\" \"$dir/profiles\" \"$dir/profiles/sdk\""));
        assert!(script.contains("chmod 600 \"$dir/profiles/sdk/cordis.patch.yml\""));
        assert!(script.contains(
            "exec /usr/bin/env -i HOME=\"$dir\" DSH_HOME=\"$dir\" PATH=\"$path\" '/opt/agents-hub/bin/dsh' \"$@\""
        ));
    }

    #[cfg(unix)]
    #[test]
    fn generated_wrapper_writes_private_profile_and_scrubs_environment() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let root = tempfile::tempdir().expect("wrapper root");
        let config = loopback_config("http://127.0.0.1:8080/v1");
        let profile = render_profile(&config);
        let dump_config = render_dump_config(&config);
        let script = dsh_wrapper_script(
            std::path::Path::new("/usr/bin/env"),
            root.path(),
            &profile,
            &dump_config,
        );
        let program = write_wrapper(root.path(), &script).expect("wrapper program");
        let output = Command::new(&program)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("DSH_ATTEMPT_DIR", "/tmp/forbidden-attempt")
            .env("DSH_ATTEMPT_ID", "forbidden-attempt-id")
            .output()
            .expect("run wrapper");
        assert!(
            output.status.success(),
            "wrapper failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let home = root.path().join("dsh-home");
        assert_eq!(
            std::fs::metadata(&home)
                .expect("private home")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let profile_path = home.join("profiles/sdk/cordis.patch.yml");
        assert_eq!(
            std::fs::metadata(&profile_path)
                .expect("profile")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read_to_string(&profile_path).expect("profile text"),
            format!("{profile}\n")
        );
        let env: std::collections::BTreeMap<String, String> =
            String::from_utf8(output.stdout)
                .expect("utf8 env")
                .lines()
                .filter_map(|line| {
                    line.split_once('=')
                        .map(|(key, value)| (key.to_owned(), value.to_owned()))
                })
                .collect();
        let home_text = home.to_string_lossy().into_owned();
        assert_eq!(
            env,
            std::collections::BTreeMap::from([
                ("HOME".to_owned(), home_text.clone()),
                ("DSH_HOME".to_owned(), home_text),
                ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            ])
        );
    }
}
