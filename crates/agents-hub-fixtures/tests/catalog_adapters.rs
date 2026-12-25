#![cfg(unix)]
// Tests serialize environment mutations with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use agents_hub::{
    AcpDriver, CatalogBinding, CatalogSource, Driver, ModelCatalog, ModelInfo, ProfileBinding,
    ProviderInfo, Refusal, Refused, RuntimeRegistry, SessionProfile, Transport, VerifiedRuntime,
    readonly_reason,
};

static ENV_LOCK: Mutex<()> = Mutex::new(());

const SENTINEL_ENV: &[(&str, &str)] = &[
    ("OPENAI_API_KEY", "sk-proj-sentinel-openai-key-000000"),
    ("ANTHROPIC_API_KEY", "sk-ant-sentinel-anthropic-key-000"),
    ("TEST_TOKEN", "sentinel-test-token"),
    ("SOME_SECRET", "sentinel-some-secret"),
];

struct EnvSentinels {
    _guard: MutexGuard<'static, ()>,
}

impl EnvSentinels {
    fn install() -> Self {
        let guard = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (key, value) in SENTINEL_ENV {
            // SAFETY: every test in this binary holds ENV_LOCK while these variables exist.
            unsafe {
                std::env::set_var(key, value);
            }
        }
        Self { _guard: guard }
    }
}

impl Drop for EnvSentinels {
    fn drop(&mut self) {
        for (key, _) in SENTINEL_ENV {
            // SAFETY: every test in this binary holds ENV_LOCK while these variables exist.
            unsafe {
                std::env::remove_var(key);
            }
        }
    }
}

struct EnvOverride {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvOverride {
    fn set(key: &'static str, value: &str) -> Self {
        let previous = std::env::var_os(key);
        // SAFETY: every test in this binary holds ENV_LOCK while this variable exists.
        unsafe {
            std::env::set_var(key, value);
        }
        Self { key, previous }
    }
}

impl Drop for EnvOverride {
    fn drop(&mut self) {
        // SAFETY: every test in this binary holds ENV_LOCK while this variable exists.
        unsafe {
            match &self.previous {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

fn write_script(root: &Path, name: &str, body: &str) -> PathBuf {
    let path = root.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}")).expect("script");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("permissions");
    path
}

fn record_body(record: &Path, output: &str) -> String {
    format!(
        "printf 'cwd=%s\\n' \"$PWD\" > '{record}'\n\
         printf 'argc=%s\\n' \"$#\" >> '{record}'\n\
         for arg in \"$@\"; do printf 'arg=%s\\n' \"$arg\" >> '{record}'; done\n\
         env | sort >> '{record}'\n\
         {output}\n",
        record = record.display(),
        output = output,
    )
}

fn record_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .expect("record file")
        .lines()
        .map(str::to_owned)
        .collect()
}

fn recorded_args(lines: &[String]) -> Vec<&str> {
    lines
        .iter()
        .filter_map(|line| line.strip_prefix("arg="))
        .collect()
}

fn assert_catalog_cwd(lines: &[String]) {
    let cwd = lines
        .iter()
        .find_map(|line| line.strip_prefix("cwd="))
        .expect("recorded cwd");
    let name = Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    assert!(
        name.starts_with("agents-hub-catalog-"),
        "unexpected catalog cwd: {cwd}"
    );
    assert!(
        !Path::new(cwd).exists(),
        "catalog cwd must be removed after the call"
    );
}

fn assert_sentinel_env_inherited(lines: &[String]) {
    for (key, value) in SENTINEL_ENV {
        assert!(
            lines.iter().any(|line| line == &format!("{key}={value}")),
            "caller env var {key} was not inherited"
        );
    }
    assert!(
        lines.iter().any(|line| line.starts_with("PATH=")),
        "caller PATH must be forwarded when present"
    );
}

async fn list_models(
    entry_id: &str,
    transport: Transport,
    source: CatalogSource,
    script: &Path,
) -> Result<ModelCatalog, Refused> {
    let registry = RuntimeRegistry::new();
    let bindings = vec![ProfileBinding::new(
        "catalog".to_owned(),
        vec![SessionProfile::Agentic],
        transport,
    )];
    let catalog = Some(CatalogBinding::new("catalog".to_owned(), source));
    let verified = VerifiedRuntime::verify(entry_id.to_owned(), bindings, catalog, script)
        .expect("verify fixture script");
    let runtime = registry.issue(verified);
    AcpDriver::new().list_models(&runtime, &registry).await
}

fn acp_transport() -> Transport {
    Transport::Acp {
        args: vec!["acp".to_owned()],
    }
}

const KIMI_JSON: &str = r#"{
  "providers": {
    "managed:kimi-code": {
      "baseUrl": "https://api.kimi.example/v1",
      "type": "managed",
      "apiKey": "secret-key-sentinel",
      "oauth": {"token": "oauth-token-sentinel"}
    },
    "other": {
      "baseUrl": "http://user@host/v1",
      "apiKey": "secret-key-sentinel"
    },
    "at-path": {
      "baseUrl": "https://example.test/v1@ghp_x"
    },
    "unsafe-query": {
      "baseUrl": "https://example.test/v1?api-version=sk-proj-abcdef"
    }
  },
  "models": {
    "managed:kimi-code/kimi-k2": {
      "provider": "managed:kimi-code",
      "model": "kimi-k2",
      "maxContextSize": 128000,
      "capabilities": ["chat"],
      "supportEfforts": ["low", "high"],
      "defaultEffort": "high",
      "displayName": "Kimi K2"
    },
    "managed:kimi-code/kimi-k2-duplicate": {
      "provider": "managed:kimi-code",
      "model": "kimi-k2"
    },
    "managed:kimi-code/kimi-k2.5": {
      "provider": "managed:kimi-code",
      "model": "kimi-k2.5"
    },
    "managed:kimi-code/bad-model": {
      "provider": "managed:kimi-code",
      "model": "bad model",
      "apiKey": "secret-key-sentinel"
    },
    "sk-proj-abcdef/model-y": {
      "provider": "sk-proj-abcdef",
      "model": "model-y"
    },
    "other/model-x": {
      "provider": "other",
      "model": "model-x"
    },
    "at-path/model-p": {
      "provider": "at-path",
      "model": "model-p"
    },
    "unsafe-query/model-q": {
      "provider": "unsafe-query",
      "model": "model-q"
    }
  }
}"#;

#[tokio::test]
async fn kimi_adapter_projects_sanitized_catalog_without_secrets() {
    let _env = EnvSentinels::install();
    let root = tempfile::tempdir().expect("temp root");
    let record = root.path().join("kimi-record");
    let output = format!("cat <<'KIMI_JSON'\n{KIMI_JSON}\nKIMI_JSON");
    let script = write_script(
        root.path(),
        "not-kimi-binary",
        &record_body(&record, &output),
    );

    let catalog = list_models(
        "kimi",
        acp_transport(),
        CatalogSource::KimiProviderList,
        &script,
    )
    .await
    .expect("kimi catalog");
    assert_eq!(catalog.source, CatalogSource::KimiProviderList);
    assert!(!catalog.customizable);
    assert_eq!(
        catalog.readonly_reason.as_deref(),
        Some(readonly_reason::RUNTIME_MANAGED_DESTINATION)
    );
    assert_eq!(catalog.dropped_count, 3);
    assert_eq!(
        catalog.providers,
        vec![
            ProviderInfo::new(
                "at-path".to_owned(),
                vec![ModelInfo::new("model-p".to_owned(), None, None)]
            ),
            ProviderInfo::new(
                "managed:kimi-code".to_owned(),
                vec![
                    ModelInfo::new(
                        "kimi-k2".to_owned(),
                        None,
                        Some("https://api.kimi.example/v1".to_owned())
                    )
                    .with_display_name(Some("Kimi K2".to_owned()))
                    .with_context_window(Some(128_000))
                    .with_capabilities(vec!["chat".to_owned()])
                    .with_reasoning_efforts(vec!["low".to_owned(), "high".to_owned()])
                    .with_default_reasoning_effort(Some("high".to_owned())),
                    ModelInfo::new(
                        "kimi-k2.5".to_owned(),
                        None,
                        Some("https://api.kimi.example/v1".to_owned())
                    ),
                ]
            )
            .with_provider_type(Some("managed".to_owned()))
            .with_base_url(Some("https://api.kimi.example/v1".to_owned())),
            ProviderInfo::new(
                "other".to_owned(),
                vec![ModelInfo::new("model-x".to_owned(), None, None)]
            ),
            ProviderInfo::new(
                "unsafe-query".to_owned(),
                vec![ModelInfo::new("model-q".to_owned(), None, None)]
            ),
        ]
    );
    let managed = catalog
        .providers
        .iter()
        .find(|provider| provider.id == "managed:kimi-code")
        .expect("real host provider id preserved");
    assert_eq!(managed.provider_type.as_deref(), Some("managed"));
    assert_eq!(
        managed.models[0].reasoning_efforts,
        vec!["low".to_owned(), "high".to_owned()]
    );
    assert_eq!(
        managed.models[0].default_reasoning_effort.as_deref(),
        Some("high")
    );
    let encoded = serde_json::to_string(&catalog).expect("serialize catalog");
    assert!(!encoded.contains("secret-key-sentinel"));
    assert!(!encoded.contains("oauth-token-sentinel"));

    let lines = record_lines(&record);
    assert_eq!(recorded_args(&lines), vec!["provider", "list", "--json"]);
    assert_catalog_cwd(&lines);
    assert_sentinel_env_inherited(&lines);
}

#[tokio::test]
async fn kimi_adapter_refuses_nonzero_exit_and_malformed_json() {
    let _env = EnvSentinels::install();
    let root = tempfile::tempdir().expect("temp root");

    let nonzero_record = root.path().join("kimi-nonzero-record");
    let nonzero = write_script(
        root.path(),
        "kimi-nonzero",
        &record_body(
            &nonzero_record,
            "printf '{\"providers\":{},\"models\":{}}'\nexit 3",
        ),
    );
    let refused = list_models(
        "kimi",
        acp_transport(),
        CatalogSource::KimiProviderList,
        &nonzero,
    )
    .await
    .expect_err("non-zero exit refuses");
    assert_eq!(refused.code, Refusal::ProtocolError);
    assert_eq!(
        recorded_args(&record_lines(&nonzero_record)),
        vec!["provider", "list", "--json"]
    );

    let malformed = write_script(root.path(), "kimi-malformed", "printf 'not-json'\n");
    let refused = list_models(
        "kimi",
        acp_transport(),
        CatalogSource::KimiProviderList,
        &malformed,
    )
    .await
    .expect_err("malformed JSON refuses");
    assert_eq!(refused.code, Refusal::ProtocolError);
}

const OPENCODE_OUTPUT: &str = "\
openai/gpt-5.4
alibaba-cn/antdigital/Ling-3.1-flash

openai/gpt-5.4-mini
openai/gpt-5.4
provider:scoped/model@latest
openai/access:token
openai/auth@key
bad
openai/bad model
sk-proj-abcdef/model-y
openai/a/b/c
 openai/trimmed";

#[tokio::test]
async fn opencode_adapter_parses_and_sanitizes_lines_without_secrets() {
    let _env = EnvSentinels::install();
    let root = tempfile::tempdir().expect("temp root");
    let record = root.path().join("opencode-record");
    let output = format!("cat <<'OPENCODE_OUTPUT'\n{OPENCODE_OUTPUT}\nOPENCODE_OUTPUT");
    let script = write_script(
        root.path(),
        "not-opencode-binary",
        &record_body(&record, &output),
    );

    let catalog = list_models(
        "opencode",
        acp_transport(),
        CatalogSource::OpencodeModels,
        &script,
    )
    .await
    .expect("opencode catalog");
    assert_eq!(catalog.source, CatalogSource::OpencodeModels);
    assert!(!catalog.customizable);
    assert_eq!(
        catalog.readonly_reason.as_deref(),
        Some(readonly_reason::RUNTIME_MANAGED_DESTINATION)
    );
    assert_eq!(catalog.dropped_count, 7);
    assert_eq!(
        catalog.providers,
        vec![
            ProviderInfo::new(
                "openai".to_owned(),
                vec![
                    ModelInfo::new("openai/gpt-5.4".to_owned(), None, None),
                    ModelInfo::new("openai/gpt-5.4-mini".to_owned(), None, None),
                ]
            ),
            ProviderInfo::new(
                "alibaba-cn".to_owned(),
                vec![ModelInfo::new(
                    "alibaba-cn/antdigital/Ling-3.1-flash".to_owned(),
                    None,
                    None
                )]
            ),
            ProviderInfo::new(
                "provider:scoped".to_owned(),
                vec![ModelInfo::new(
                    "provider:scoped/model@latest".to_owned(),
                    None,
                    None
                )]
            ),
        ]
    );

    let lines = record_lines(&record);
    assert_eq!(recorded_args(&lines), vec!["models"]);
    assert_catalog_cwd(&lines);
    assert_sentinel_env_inherited(&lines);
}

#[tokio::test]
async fn opencode_adapter_refuses_malformed_only_and_accepts_blank_output() {
    let _env = EnvSentinels::install();
    let root = tempfile::tempdir().expect("temp root");

    let malformed = write_script(
        root.path(),
        "opencode-malformed-only",
        "printf 'Usage: opencode models\\n'\n",
    );
    let refused = list_models(
        "opencode",
        acp_transport(),
        CatalogSource::OpencodeModels,
        &malformed,
    )
    .await
    .expect_err("malformed-only output refuses");
    assert_eq!(refused.code, Refusal::ProtocolError);
    assert!(!refused.message.contains("Usage"), "{}", refused.message);
    assert!(
        !refused.message.contains("opencode models"),
        "{}",
        refused.message
    );

    for (name, body) in [
        ("opencode-empty", ":\n"),
        ("opencode-blank", "printf '\\n   \\n'\n"),
        ("opencode-unsafe-only", "printf 'openai/access:token\\n'\n"),
    ] {
        let script = write_script(root.path(), name, body);
        let catalog = list_models(
            "opencode",
            acp_transport(),
            CatalogSource::OpencodeModels,
            &script,
        )
        .await
        .expect("blank or filtered-only output is an empty catalog");
        assert_eq!(catalog.source, CatalogSource::OpencodeModels);
        assert!(catalog.providers.is_empty());
        assert_eq!(
            catalog.dropped_count,
            usize::from(name == "opencode-unsafe-only") * 2
        );
    }
}

#[tokio::test]
async fn opencode_adapter_classifies_host_auth_failure_from_stderr() {
    let _env = EnvSentinels::install();
    let root = tempfile::tempdir().expect("temp root");
    let script = write_script(
        root.path(),
        "opencode-auth",
        "printf 'Error: not logged in at /secret/path\\n' >&2\nexit 1\n",
    );
    let refused = list_models(
        "opencode",
        acp_transport(),
        CatalogSource::OpencodeModels,
        &script,
    )
    .await
    .expect_err("auth failure refuses");
    assert_eq!(refused.code, Refusal::HostAuthUnavailable);
    assert!(!refused.message.contains("/secret/path"));
    assert!(!refused.message.contains("not logged in"));
}

#[tokio::test]
async fn opencode_adapter_refuses_nonzero_exit_and_oversized_output() {
    let _env = EnvSentinels::install();
    let root = tempfile::tempdir().expect("temp root");

    let nonzero = write_script(
        root.path(),
        "opencode-nonzero",
        "printf 'openai/gpt-5.4\\n'\nexit 4\n",
    );
    let refused = list_models(
        "opencode",
        acp_transport(),
        CatalogSource::OpencodeModels,
        &nonzero,
    )
    .await
    .expect_err("non-zero exit refuses");
    assert_eq!(refused.code, Refusal::ProtocolError);

    let oversized = write_script(
        root.path(),
        "opencode-oversized",
        "yes aaaaaaaa | head -c 5000000\n",
    );
    let refused = list_models(
        "opencode",
        acp_transport(),
        CatalogSource::OpencodeModels,
        &oversized,
    )
    .await
    .expect_err("oversized output refuses");
    assert_eq!(refused.code, Refusal::ProtocolError);
}

#[tokio::test]
async fn adapter_deadline_refuses_with_timeout() {
    let _env = EnvSentinels::install();
    let _budget = EnvOverride::set("AGENTS_HUB_CATALOG_CLI_BUDGET_MS", "250");
    let root = tempfile::tempdir().expect("temp root");
    let slow = write_script(root.path(), "kimi-slow", "exec sleep 60\n");
    let started = std::time::Instant::now();
    let refused = list_models(
        "kimi",
        acp_transport(),
        CatalogSource::KimiProviderList,
        &slow,
    )
    .await
    .expect_err("deadline refuses");
    assert_eq!(refused.code, Refusal::Timeout);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "injected deadline budget was not honored: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn acp_dispatch_requires_acp_transport_and_uses_catalog_source() {
    let _env = EnvSentinels::install();
    let root = tempfile::tempdir().expect("temp root");

    let driver = AcpDriver::new();
    assert!(driver.supports_catalog(CatalogSource::KimiProviderList));
    assert!(driver.supports_catalog(CatalogSource::OpencodeModels));
    assert!(!driver.supports_catalog(CatalogSource::CodexModelList));

    let non_acp_marker = root.path().join("non-acp-spawned");
    let non_acp = write_script(
        root.path(),
        "kimi",
        &format!(
            "printf spawned > '{}'\ncat <<'KIMI_JSON'\n{KIMI_JSON}\nKIMI_JSON\n",
            non_acp_marker.display()
        ),
    );
    let refused = list_models(
        "kimi",
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        },
        CatalogSource::KimiProviderList,
        &non_acp,
    )
    .await
    .expect_err("non-ACP transport refuses");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(!non_acp_marker.exists(), "non-ACP transport must not spawn");

    let other_record = root.path().join("other-record");
    let output = format!("cat <<'KIMI_JSON'\n{KIMI_JSON}\nKIMI_JSON");
    let other = write_script(root.path(), "kimi", &record_body(&other_record, &output));
    let catalog = list_models(
        "acp-other",
        acp_transport(),
        CatalogSource::KimiProviderList,
        &other,
    )
    .await
    .expect("declared catalog recipe does not depend on entry id");
    assert_eq!(catalog.source, CatalogSource::KimiProviderList);
    assert_eq!(
        recorded_args(&record_lines(&other_record)),
        vec!["provider", "list", "--json"]
    );

    let unsupported_marker = root.path().join("unsupported-spawned");
    let unsupported = write_script(
        root.path(),
        "acp-other-unsupported",
        &format!(
            "printf spawned > '{}'\ncat <<'KIMI_JSON'\n{KIMI_JSON}\nKIMI_JSON\n",
            unsupported_marker.display()
        ),
    );
    let refused = list_models(
        "acp-other",
        acp_transport(),
        CatalogSource::CodexModelList,
        &unsupported,
    )
    .await
    .expect_err("undeclared ACP catalog recipe refuses");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(
        !unsupported_marker.exists(),
        "unsupported catalog recipe must not spawn"
    );
}
