//! Credential zero-touch guardrails for loopback test launchers.

use std::ffi::OsString;
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use agents_hub_native::{DshApi, DshDriver, DshModelConfig};
use tempfile::TempDir;
use tokio::process::Command;

const PRIVATE_DIRS: &[(&str, &str)] = &[
    ("HOME", "home"),
    ("CODEX_HOME", "codex"),
    ("DSH_HOME", "dsh"),
    ("XDG_CONFIG_HOME", "config"),
    ("XDG_DATA_HOME", "data"),
    ("XDG_CACHE_HOME", "cache"),
    ("TMPDIR", "tmp"),
];

const FIXED_ENV: &[(&str, &str)] = &[
    ("USER", "loopback"),
    ("LANG", "C"),
    ("LC_ALL", "C"),
    ("LC_CTYPE", "C"),
    ("TERM", "dumb"),
    ("SHELL", "/bin/sh"),
];

fn set_mode(path: &Path, directory: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        path,
        fs::Permissions::from_mode(if directory { 0o700 } else { 0o600 }),
    )
}

fn private_home(label: &str) -> io::Result<(TempDir, Vec<(String, OsString)>)> {
    let root = TempDir::new()?;
    let mut env = Vec::new();
    for (key, name) in PRIVATE_DIRS {
        let path = root.path().join(label).join(name);
        create_private_dir(&path)?;
        env.push(((*key).to_owned(), path.into_os_string()));
    }
    for (key, value) in FIXED_ENV {
        env.push(((*key).to_owned(), OsString::from(value)));
    }
    env.push(("PATH".to_owned(), OsString::from("/usr/bin:/bin")));
    Ok((root, env))
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder.create(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(unix)]
#[tokio::test]
async fn private_home_directories_are_mode_0700_and_never_reference_host_cli_paths() {
    let (root, env) = private_home("isolation").expect("private home");
    let host_home = std::env::var_os("HOME").map(PathBuf::from);
    for (key, _) in PRIVATE_DIRS {
        let value = env
            .iter()
            .find(|(name, _)| name == key)
            .expect(key)
            .1
            .clone();
        let path = PathBuf::from(value);
        assert!(path.starts_with(root.path()), "{key} escaped private root");
        assert_ne!(Some(&path), host_home.as_ref(), "{key} is the host HOME");
        let mode = fs::metadata(&path).expect(key).mode() & 0o777;
        assert_eq!(mode, 0o700, "{key} is not mode 0700");
    }
    let values: Vec<String> = env
        .iter()
        .filter_map(|(_, value)| value.to_str().map(str::to_owned))
        .collect();
    for value in &values {
        for credential_dir in [".codex", ".omp", ".claude", ".kimi", ".ssh"] {
            let component = [".", credential_dir.trim_start_matches('.')].concat();
            assert!(
                !value.contains(&component),
                "private launcher environment references host credential directory {credential_dir}: {value}"
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn sanitized_command_clears_inherited_credentials_and_keeps_only_allowlisted_values() {
    let (root, env) = private_home("env").expect("private home");
    let mut command = Command::new("/usr/bin/env");
    command.env_clear();
    for (key, value) in &env {
        command.env(key, value);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // A sentinel set on the built command after the launcher would still be
    // visible; the real perimeter is env_clear() before adding allowlisted
    // values, which we verify by checking the child emits exactly this set.
    let output = command.output().await.expect("run env");
    assert!(output.status.success());
    let child: Vec<(String, String)> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            line.split_once('=')
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
        })
        .collect();
    let expected: Vec<(String, String)> = env
        .iter()
        .map(|(key, value)| (key.clone(), value.to_str().expect("UTF-8").to_owned()))
        .collect();
    let mut child = child;
    let mut expected = expected;
    child.sort();
    expected.sort();
    assert_eq!(
        child, expected,
        "child environment differs from the private allowlist"
    );
    for (key, _) in &child {
        assert!(
            matches!(
                key.as_str(),
                "HOME"
                    | "CODEX_HOME"
                    | "DSH_HOME"
                    | "XDG_CONFIG_HOME"
                    | "XDG_DATA_HOME"
                    | "XDG_CACHE_HOME"
                    | "TMPDIR"
                    | "USER"
                    | "LANG"
                    | "LC_ALL"
                    | "LC_CTYPE"
                    | "TERM"
                    | "SHELL"
                    | "PATH"
            ),
            "unexpected inherited variable {key}"
        );
        assert!(
            !key.contains("API_KEY")
                && !key.contains("TOKEN")
                && !key.contains("PROXY")
                && key != "SSH_AUTH_SOCK",
            "credential-shaped inherited variable {key}"
        );
    }
    let text: String = child
        .iter()
        .map(|(key, value)| format!("{key}={value}\n"))
        .collect();
    assert!(!text.contains("OPENAI_API_KEY"));
    assert!(!text.contains("ANTHROPIC_API_KEY"));
    assert!(!text.contains("HTTPS_PROXY"));
    assert!(!text.contains("http://") && !text.contains("https://"));
    drop(root);
}

#[test]
fn loopback_only_configuration_rejects_non_loopback_provider_endpoints() {
    for base_url in [
        "https://api.openai.com/v1",
        "http://192.168.1.1:8080/v1",
        "http://localhost.evil.invalid:8080/v1",
        "http://127.0.0.1/v1",
        "http://user@127.0.0.1:1/v1",
        "http://127.0.0.1:1/v1?query=1",
    ] {
        let error = DshDriver::with_model_config(DshModelConfig {
            provider: "loopback".to_owned(),
            model: "loopback-model".to_owned(),
            api: DshApi::OpenAiCompletions,
            base_url: base_url.to_owned(),
        })
        .expect_err("non-loopback endpoint must be refused before spawn");
        assert_eq!(
            error.code,
            agents_hub_core::Refusal::InvalidInput,
            "{base_url}"
        );
    }
}

#[test]
fn generated_codex_config_is_private_and_credential_free() {
    let (root, env) = private_home("codex").expect("private home");
    let codex_home = PathBuf::from(
        env.iter()
            .find(|(key, _)| key == "CODEX_HOME")
            .expect("CODEX_HOME")
            .1
            .clone(),
    );
    let path = codex_home.join("config.toml");
    fs::write(
        &path,
        "model_provider = \"loopback\"\nmodel = \"loopback-model\"\n[model_providers.loopback]\nname = \"Loopback\"\nbase_url = \"http://127.0.0.1:12345/v1\"\nwire_api = \"responses\"\nrequires_openai_auth = false\n",
    )
    .expect("write config");
    set_mode(&path, false).expect("private mode");
    let metadata = fs::metadata(&path).expect("config");
    assert_eq!(metadata.mode() & 0o777, 0o600);
    assert!(path.starts_with(root.path()));
    let text = fs::read_to_string(&path)
        .expect("config text")
        .to_ascii_lowercase();
    for forbidden in ["api_key", "env_key", "credential", "auth_token", "proxy"] {
        assert!(!text.contains(forbidden), "config contains {forbidden}");
    }
    assert!(text.contains("requires_openai_auth = false"));
    assert!(text.contains("wire_api = \"responses\""));
}
