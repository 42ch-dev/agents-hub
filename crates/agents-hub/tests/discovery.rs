#![cfg(unix)]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agents_hub::discovery::{
    Discovered, Discovery, DiscoveryOptions, PathEnrichment, ProbeEnv, ProbeShell, ShellAnswer,
};
use agents_hub::manifest::Manifest;
use agents_hub::{CatalogSource, RuntimeRegistry, SessionProfile, Transport, TrustFailureReason};

struct Fixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    bin: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary fixture");
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("fixture bin");
        fs::write(
            home.join(".zshrc"),
            "export PATH=\"$HOME/bin:/usr/bin:/bin\"\nalias ke-never-installed='printf alias'\n",
        )
        .expect("zshrc");
        fs::write(
            home.join(".bashrc"),
            "export PATH=\"$HOME/bin:/usr/bin:/bin\"\nalias ke-never-installed='printf alias'\n",
        )
        .expect("bashrc");
        fs::write(home.join(".bash_profile"), ". \"$HOME/.bashrc\"\n").expect("bash profile");
        fs::write(home.join(".profile"), ". \"$HOME/.bashrc\"\n").expect("profile");
        fs::create_dir_all(home.join(".config/fish")).expect("fish config dir");
        fs::write(
            home.join(".config/fish/config.fish"),
            "set -gx PATH \"$HOME/bin\" /usr/bin /bin $PATH\nalias ke-never-installed 'printf alias'\n",
        )
        .expect("fish config");
        Self {
            _root: root,
            home,
            bin,
        }
    }

    fn executable(&self, name: &str, body: &str) -> PathBuf {
        let path = self.bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("fixture executable");
        set_mode(&path, 0o755);
        path
    }

    fn manifest(&self, commands: &[&str]) -> Manifest {
        let entries = commands
            .iter()
            .map(|command| {
                format!("{{\"id\":\"{command}\",\"command\":\"{command}\",\"bindings\":[{{\"id\":\"agentic\",\"profiles\":[\"agentic\"],\"transport\":{{\"acp\":{{\"args\":[]}}}}}}]}}")
            })
            .collect::<Vec<_>>()
            .join(",");
        Manifest::parse(&format!("{{\"version\":2,\"entries\":[{entries}]}}"))
            .expect("fixture manifest")
    }

    fn env(&self, shell: &str) -> ProbeEnv {
        ProbeEnv::new(
            PathBuf::from(shell),
            self.home.clone(),
            current_uid(),
            Duration::from_secs(5),
            HashMap::new(),
        )
    }
}

fn current_uid() -> u32 {
    ProbeEnv::current().uid
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("fixture permissions");
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

fn answer<'a>(report: &'a agents_hub::discovery::DiscoveryReport, name: &str) -> &'a Discovered {
    &report
        .candidates
        .iter()
        .find(|(command, _)| command == name)
        .expect("candidate answer")
        .1
}

#[tokio::test]
async fn alias_false_positive_and_missing_candidate_are_not_installed() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest(&["ke-never-installed", "ke-also-missing"]);
    let report = Discovery::run(&manifest, &fixture.env("/bin/zsh"), &RuntimeRegistry::new()).await;
    assert_eq!(
        answer(&report, "ke-never-installed"),
        &Discovered::NotInstalled
    );
    assert_eq!(
        answer(&report, "ke-also-missing"),
        &Discovered::NotInstalled
    );
    assert!(
        report
            .candidates
            .iter()
            .all(|(_, verdict)| *verdict != Discovered::ProbeFailed("".to_owned()))
    );
}

#[test]
fn untrusted_verdict_round_trips_all_trust_failure_reasons_without_paths() {
    let variants = [
        TrustFailureReason::Unreadable,
        TrustFailureReason::NotRegularFile,
        TrustFailureReason::NotExecutable,
        TrustFailureReason::WorldWritable,
        TrustFailureReason::ForeignOwner,
        TrustFailureReason::IdentityUnobservable,
        TrustFailureReason::IdentityChanged,
        TrustFailureReason::ShebangChainTooDeep,
        TrustFailureReason::ShebangLineTooLong,
        TrustFailureReason::ShebangNotUtf8,
        TrustFailureReason::EmptyShebang,
        TrustFailureReason::ShebangNotAbsolute,
        TrustFailureReason::DaclUnreadable,
        TrustFailureReason::UntrustedDacl,
        TrustFailureReason::UntrustedOwner,
        TrustFailureReason::UnsupportedPlatform,
    ];
    for reason in variants {
        let literal = reason.as_str();
        assert!(
            !literal.contains('/') && !literal.contains('\\'),
            "{literal}"
        );
        let verdict = Discovered::UntrustedFile(literal.to_owned());
        assert_eq!(verdict.trust_failure_reason(), Some(reason));
    }
    assert_eq!(
        Discovered::UntrustedFile("unknown_reason".to_owned()).trust_failure_reason(),
        None
    );
    assert_eq!(
        Discovered::UntrustedFile("/tmp/secret is not a trusted executable".to_owned())
            .trust_failure_reason(),
        None
    );
    assert_eq!(
        Discovered::UntrustedFile("untrusted".to_owned()).trust_failure_reason(),
        None
    );
    assert_eq!(Discovered::NotInstalled.trust_failure_reason(), None);
}

#[tokio::test]
async fn failed_probe_is_distinct_from_not_installed_and_untrusted() {
    let fixture = Fixture::new();
    let writable = fixture.executable("ke-bucket-untrusted", "exit 0");
    set_mode(&writable, 0o777);
    let manifest = fixture.manifest(&["ke-bucket-missing", "ke-bucket-untrusted"]);
    let env = fixture.env("/bin/zsh");

    let missing = Discovery::run(&manifest, &env, &RuntimeRegistry::new()).await;
    assert_eq!(
        answer(&missing, "ke-bucket-missing"),
        &Discovered::NotInstalled
    );
    assert!(matches!(
        answer(&missing, "ke-bucket-untrusted"),
        Discovered::UntrustedFile(_)
    ));

    let failing_manifest = Manifest::parse(
        r#"{"version":2,"entries":[
            {"id":"ke-bucket-missing","command":"ke-bucket-missing","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]},
            {"id":"ke-bucket-untrusted","command":"ke-bucket-untrusted","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]},
            {"id":"ke-bucket-poison","command":"\u0000","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}
        ]}"#,
    )
    .expect("failing fixture manifest");
    let failed = Discovery::run(&failing_manifest, &env, &RuntimeRegistry::new()).await;
    assert!(
        failed
            .answers
            .iter()
            .all(|answer| matches!(answer, ShellAnswer::Failed(_))),
        "deterministic manifest failure must fail every shell batch: {failed:#?}"
    );
    for expected in ["ke-bucket-missing", "ke-bucket-untrusted"] {
        assert!(
            matches!(answer(&failed, expected), Discovered::ProbeFailed(_)),
            "expected ProbeFailed for {expected}: {failed:#?}"
        );
    }
    assert!(!failed.candidates.iter().any(|(_, verdict)| matches!(
        verdict,
        Discovered::NotInstalled | Discovered::UntrustedFile(_)
    )));
}

#[tokio::test]
async fn same_name_in_another_path_does_not_verify_the_requested_command() {
    let fixture = Fixture::new();
    let unrelated = fixture.home.join("unrelated");
    fs::create_dir(&unrelated).expect("unrelated directory");
    let other = unrelated.join("ke-same-name");
    fs::write(&other, "#!/bin/sh\nexit 0\n").expect("unrelated executable");
    set_mode(&other, 0o755);
    let report = Discovery::run(
        &fixture.manifest(&["ke-same-name"]),
        &fixture.env("/bin/zsh"),
        &RuntimeRegistry::new(),
    )
    .await;
    assert_eq!(answer(&report, "ke-same-name"), &Discovered::NotInstalled);
    assert_eq!(
        report
            .candidates
            .iter()
            .filter(|(_, verdict)| matches!(verdict, Discovered::Verified(_)))
            .count(),
        0
    );
}

#[tokio::test]
async fn discovery_does_not_write_to_caller_home() {
    let fixture = Fixture::new();
    let empty_home = fixture._root.path().join("empty-home");
    fs::create_dir(&empty_home).expect("empty caller home");
    let mut env = fixture.env("/bin/zsh");
    env.home = empty_home.clone();
    let report = Discovery::run(
        &fixture.manifest(&["ke-missing-after-isolation"]),
        &env,
        &RuntimeRegistry::new(),
    )
    .await;
    assert_eq!(
        answer(&report, "ke-missing-after-isolation"),
        &Discovered::NotInstalled
    );
    assert_eq!(
        snapshot(&empty_home),
        vec![(PathBuf::new(), None)],
        "caller HOME was modified"
    );
}

fn snapshot(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    fn visit(root: &Path, path: &Path, entries: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
        let Ok(metadata) = fs::symlink_metadata(path) else {
            return;
        };
        let relative = path.strip_prefix(root).expect("fixture path").to_path_buf();
        if metadata.is_dir() {
            entries.push((relative, None));
            for entry in fs::read_dir(path).expect("read fixture dir") {
                visit(root, &entry.expect("fixture entry").path(), entries);
            }
        } else {
            entries.push((relative, Some(fs::read(path).expect("read fixture file"))));
        }
    }
    let mut entries = Vec::new();
    visit(root, root, &mut entries);
    entries.sort();
    entries
}

#[tokio::test]
async fn default_discovery_never_executes_shells() {
    let fixture = Fixture::new();
    let marker = fixture._root.path().join("shell-ran");
    for name in ["zsh", "bash", "fish", "sh"] {
        let shell = fixture.executable(name, &format!("printf ran > '{}'", marker.display()));
        assert_eq!(shell, fixture.bin.join(name));
    }
    let mut env = fixture.env("/bin/zsh");
    env.shell = fixture.bin.join("zsh");
    env.env
        .insert("PATH".to_owned(), fixture.bin.display().to_string());
    let report = Discovery::run(
        &fixture.manifest(&["ke-never-installed"]),
        &env,
        &RuntimeRegistry::new(),
    )
    .await;
    assert!(!marker.exists(), "default discovery executed a shell");
    assert!(matches!(
        &report.answers[..],
        [ShellAnswer::Clean(batch)] if !batch.fallback && batch.shell == agents_hub::discovery::ProbeShell::Sh
    ));
}

#[tokio::test]
async fn default_discovery_uses_caller_path_override() {
    let fixture = Fixture::new();
    let caller_bin = fixture._root.path().join("caller-bin");
    fs::create_dir(&caller_bin).expect("caller bin");
    let executable = caller_bin.join("ke-caller-path");
    fs::write(&executable, "#!/bin/sh\nexit 0\n").expect("caller executable");
    set_mode(&executable, 0o755);
    let mut env = fixture.env("/bin/zsh");
    env.env
        .insert("PATH".to_owned(), caller_bin.display().to_string());
    let report = Discovery::run(
        &fixture.manifest(&["ke-caller-path"]),
        &env,
        &RuntimeRegistry::new(),
    )
    .await;
    assert!(matches!(
        answer(&report, "ke-caller-path"),
        Discovered::Verified(_)
    ));
}

#[tokio::test]
async fn non_executable_shadow_does_not_hide_a_later_path_entry() {
    let fixture = Fixture::new();
    let first = fixture._root.path().join("first");
    let second = fixture._root.path().join("second");
    fs::create_dir(&first).expect("first bin");
    fs::create_dir(&second).expect("second bin");
    let shadow = first.join("ke-path-shadow");
    fs::write(&shadow, "#!/bin/sh\nexit 0\n").expect("shadow file");
    set_mode(&shadow, 0o644);
    let executable = second.join("ke-path-shadow");
    fs::write(&executable, "#!/bin/sh\nexit 0\n").expect("executable");
    set_mode(&executable, 0o755);
    let mut env = fixture.env("/bin/zsh");
    env.env.insert(
        "PATH".to_owned(),
        format!("{}:{}", first.display(), second.display()),
    );
    let report = Discovery::run(
        &fixture.manifest(&["ke-path-shadow"]),
        &env,
        &RuntimeRegistry::new(),
    )
    .await;
    assert!(matches!(
        answer(&report, "ke-path-shadow"),
        Discovered::Verified(_)
    ));
}

#[tokio::test]
async fn verified_runtime_is_registered_and_alias_reuses_it() {
    let fixture = Fixture::new();
    fixture.executable("ke-fixture", "exit 0");
    fixture.executable("ke-fixture-alias", "exit 0");
    let manifest = Manifest::parse(
        r#"{"version":2,"entries":[{"id":"fixture","command":"ke-fixture","aliases":["ke-fixture-alias"],"bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
    )
    .expect("manifest");
    fs::create_dir_all(fixture.home.join(".local/bin")).expect("local bin");
    let alias = fixture.home.join(".local/bin/ke-fixture-alias");
    fs::copy(fixture.bin.join("ke-fixture"), &alias).expect("alias executable");
    let registry = RuntimeRegistry::new();
    let report = Discovery::run(&manifest, &fixture.env("/bin/zsh"), &registry).await;
    let (Some((_, Discovered::Verified(handle))), Some((_, Discovered::Verified(alias)))) =
        (report.candidates.first(), report.candidates.get(1))
    else {
        panic!("expected verified runtime and alias: {report:#?}");
    };
    assert_eq!(handle, alias);
    assert_eq!(registry.list(), vec![handle.clone()]);
    let runtime = registry.resolve(handle).expect("registered runtime");
    assert_eq!(runtime.entry_id, "fixture");
    assert_eq!(runtime.bindings.len(), 1);
    assert_eq!(runtime.bindings[0].id, "agentic");
    assert_eq!(runtime.bindings[0].profiles, vec![SessionProfile::Agentic]);
    assert!(matches!(
        runtime.bindings[0].transport,
        Transport::Acp { .. }
    ));
}

#[tokio::test]
async fn one_executable_issues_one_handle_for_a_multi_binding_host() {
    let fixture = Fixture::new();
    fixture.executable("ke-multi-host", "exit 0");
    let manifest = Manifest::parse(
        r#"{"version":2,"entries":[{
            "id":"omp",
            "command":"ke-multi-host",
            "bindings":[
                {"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":["--mode","acp"]}}},
                {"id":"pure_reasoning","profiles":["pure_reasoning"],"transport":{"rpc":{"protocol":"omp-rpc"}}}
            ],
            "catalog":{"binding":"pure_reasoning","source":"omp_rpc_available_models"}
        }]}"#,
    )
    .expect("multi-binding manifest");
    let registry = RuntimeRegistry::new();
    let report = Discovery::run(&manifest, &fixture.env("/bin/zsh"), &registry).await;
    let verified: Vec<&Discovered> = report
        .candidates
        .iter()
        .map(|(_, verdict)| verdict)
        .collect();
    assert_eq!(verified.len(), 1);
    let Discovered::Verified(handle) = verified[0] else {
        panic!("expected one verified host: {report:#?}");
    };
    assert_eq!(registry.list(), vec![handle.clone()]);
    let runtime = registry.resolve(handle).expect("registered runtime");
    assert_eq!(runtime.entry_id, "omp");
    assert_eq!(runtime.bindings.len(), 2);
    assert_eq!(runtime.bindings[0].id, "acp");
    assert_eq!(runtime.bindings[0].profiles, vec![SessionProfile::Agentic]);
    assert_eq!(
        runtime.bindings[0].transport,
        Transport::Acp {
            args: vec!["--mode".to_owned(), "acp".to_owned()],
        }
    );
    assert_eq!(runtime.bindings[1].id, "pure_reasoning");
    assert_eq!(
        runtime.bindings[1].profiles,
        vec![SessionProfile::PureReasoning]
    );
    assert_eq!(
        runtime.bindings[1].transport,
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        }
    );
    let catalog = runtime.catalog_binding().expect("catalog binding");
    assert_eq!(catalog.binding, "pure_reasoning");
    assert_eq!(catalog.source, CatalogSource::OmpRpcAvailableModels);
    assert_eq!(catalog.transport, runtime.bindings[1].transport);
}

#[tokio::test]
async fn untrusted_and_non_executable_files_are_rejected() {
    let fixture = Fixture::new();
    let non_executable = fixture.bin.join("ke-not-executable");
    fs::write(&non_executable, "#!/bin/sh\nexit 0\n").expect("non executable");
    set_mode(&non_executable, 0o644);
    let writable = fixture.executable("ke-world-writable", "exit 0");
    set_mode(&writable, 0o777);
    let wrapper = fixture.executable("ke-non-executable-wrapper", "exit 0");
    fs::write(&wrapper, "#!/not/an/interpreter\nexit 0\n").expect("invalid shebang");
    let report = Discovery::run(
        &fixture.manifest(&[
            "ke-world-writable",
            "ke-non-executable-wrapper",
            "ke-not-executable",
        ]),
        &fixture.env("/bin/zsh"),
        &RuntimeRegistry::new(),
    )
    .await;
    assert!(
        matches!(
            answer(&report, "ke-world-writable"),
            Discovered::UntrustedFile(_)
        ),
        "{report:#?}"
    );
    assert_eq!(
        answer(&report, "ke-world-writable").trust_failure_reason(),
        Some(TrustFailureReason::WorldWritable)
    );
    assert!(
        matches!(
            answer(&report, "ke-non-executable-wrapper").trust_failure_reason(),
            Some(TrustFailureReason::Unreadable)
        ),
        "{report:#?}"
    );
    for (_, verdict) in &report.candidates {
        if let Discovered::UntrustedFile(detail) = verdict {
            assert!(
                !detail.contains(&fixture.home.display().to_string()),
                "untrusted detail leaked fixture path: {detail}"
            );
        }
    }
    // Command lookup differs by platform/shell (e.g. zsh on Linux may still
    // classify the file as untrusted rather than not installed); either is
    // acceptable, but it must never be verified or fail the probe.
    assert!(
        matches!(
            answer(&report, "ke-not-executable"),
            Discovered::NotInstalled | Discovered::UntrustedFile(_)
        ),
        "{report:#?}"
    );
    assert!(
        !report
            .candidates
            .iter()
            .any(|(_, verdict)| matches!(verdict, Discovered::ProbeFailed(_)))
    );
    assert!(
        !report
            .candidates
            .iter()
            .any(|(name, verdict)| name == "ke-not-executable"
                && matches!(verdict, Discovered::Verified(_)))
    );
    assert!(
        matches!(
            answer(&report, "ke-non-executable-wrapper"),
            Discovered::UntrustedFile(_)
        ),
        "{report:#?}"
    );
}

#[tokio::test]
async fn login_shell_probe_rejects_option_like_manifest_commands() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest(&["-ke-option"]);
    let report = Discovery::run_with_login_shell(
        &manifest,
        &fixture.env("/bin/zsh"),
        &RuntimeRegistry::new(),
    )
    .await;
    assert_eq!(report.answers.len(), 1, "{report:#?}");
    assert!(
        matches!(
            &report.answers[0],
            ShellAnswer::Failed(failure) if failure.detail.contains("invalid manifest command")
        ),
        "{report:#?}"
    );
    assert!(matches!(
        answer(&report, "-ke-option"),
        Discovered::ProbeFailed(_)
    ));
}

#[tokio::test]
async fn login_shell_probe_uses_only_the_configured_shell_or_sh_fallback() {
    let fixture = Fixture::new();
    let report = Discovery::run_with_login_shell(
        &fixture.manifest(&["ke-never-installed"]),
        &fixture.env("/bin/zsh"),
        &RuntimeRegistry::new(),
    )
    .await;
    if Path::new("/bin/zsh").is_file() {
        assert_eq!(report.answers.len(), 1, "{report:#?}");
        assert!(
            matches!(
                &report.answers[0],
                ShellAnswer::Clean(batch)
                    if batch.shell == ProbeShell::Zsh && !batch.fallback
            ),
            "{report:#?}"
        );
    } else {
        assert!(report.answers.iter().any(|answer| matches!(
            answer,
            ShellAnswer::Failed(failure) if failure.shell == ProbeShell::Zsh
        )));
        assert!(report.answers.iter().any(|answer| matches!(
            answer,
            ShellAnswer::Clean(batch) if batch.fallback
        )));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn login_shell_probe_runs_the_configured_shell_under_the_real_home() {
    let fixture = Fixture::new();
    let shell = fixture._root.path().join("sh");
    let marker = fixture._root.path().join("shell-marker");
    fs::write(
        &shell,
        format!(
            "#!/bin/sh\nprintf '%s\\n%s\\n' \"$HOME\" \"$PWD\" > '{}'\nexec /bin/sh \"$@\"\n",
            marker.display()
        ),
    )
    .expect("write custom shell");
    set_mode(&shell, 0o755);
    let report = Discovery::run_with_login_shell(
        &fixture.manifest(&["ke-never-installed"]),
        &fixture.env(shell.to_string_lossy().as_ref()),
        &RuntimeRegistry::new(),
    )
    .await;
    assert_eq!(report.answers.len(), 1, "{report:#?}");
    assert!(matches!(
        &report.answers[0],
        ShellAnswer::Clean(batch) if batch.shell == ProbeShell::Sh && !batch.fallback
    ));
    let recorded = fs::read_to_string(&marker).expect("shell marker");
    let lines: Vec<&str> = recorded.lines().collect();
    assert_eq!(
        lines,
        vec![
            fixture.home.to_string_lossy().as_ref(),
            fs::canonicalize(&fixture.home)
                .expect("canonical home")
                .to_string_lossy()
                .as_ref(),
        ]
    );
}

#[test]
fn path_enrichment_keeps_only_existing_directories_and_preserves_order() {
    let fixture = Fixture::new();
    let enrichment = PathEnrichment::detect(&fixture.home, &HashMap::new());
    assert_eq!(enrichment.dirs.first(), Some(&fixture.home.join("bin")));
    assert!(
        enrichment
            .dirs
            .iter()
            .all(|dir| dir.is_dir() && dir.is_absolute())
    );
    let merged = enrichment
        .merge_path(std::ffi::OsStr::new("/caller/bin:/usr/bin"))
        .expect("path");
    let entries = std::env::split_paths(&merged).collect::<Vec<_>>();
    assert_eq!(
        entries.get(..2),
        Some(&[PathBuf::from("/caller/bin"), PathBuf::from("/usr/bin")][..])
    );
    assert_eq!(entries.get(2), Some(&fixture.bin));
}

#[tokio::test]
async fn discover_with_options_accepts_extra_dirs_and_keeps_default_discovery() {
    let directory = tempfile::tempdir().expect("cwd");
    let hub = agents_hub::AgentsHub::with_drivers(Vec::new(), directory.path());
    let options = DiscoveryOptions::new()
        .with_extra_dirs(vec![directory.path().to_path_buf()])
        .with_login_shell(false);
    let report = hub
        .discover_with_options(options)
        .await
        .expect("discover with options");
    assert!(!report.candidates.is_empty());
    assert!(matches!(
        report.answers.first(),
        Some(ShellAnswer::Clean(_))
    ));
    assert!(hub.discover_default().await.is_ok());
}

#[tokio::test]
async fn discovery_finds_tools_under_env_override_directories() {
    let fixture = Fixture::new();
    let root = fixture._root.path();
    let volta = root.join("volta");
    let volta_bin = volta.join("bin");
    let nvm = root.join("nvm");
    let nvm_bin = nvm.join("versions/node/v22.0.0/bin");
    for (dir, name) in [(&volta_bin, "ke-volta-tool"), (&nvm_bin, "ke-nvm-tool")] {
        fs::create_dir_all(dir).expect("override bin directory");
        let path = dir.join(name);
        fs::write(&path, "#!/bin/sh\nexit 0\n").expect("override tool");
        set_mode(&path, 0o755);
    }
    let mut env = fixture.env("/bin/zsh");
    env.env = HashMap::from([
        (
            "VOLTA_HOME".to_owned(),
            volta.to_string_lossy().into_owned(),
        ),
        ("NVM_DIR".to_owned(), nvm.to_string_lossy().into_owned()),
    ]);
    let manifest = fixture.manifest(&["ke-volta-tool", "ke-nvm-tool"]);
    let report = Discovery::run(&manifest, &env, &RuntimeRegistry::new()).await;
    for name in ["ke-volta-tool", "ke-nvm-tool"] {
        assert!(
            matches!(answer(&report, name), Discovered::Verified(_)),
            "{report:#?}"
        );
    }
}

#[tokio::test]
async fn discovery_report_classify_and_hub_discover_classified_bucket_entries() {
    let fixture = Fixture::new();
    fixture.executable("ke-present", "exit 0");
    let manifest = fixture.manifest(&["ke-present", "ke-missing"]);
    let mut env = fixture.env("/bin/zsh");
    env.env = HashMap::from([(
        "PATH".to_owned(),
        fixture.bin.to_string_lossy().into_owned(),
    )]);
    let report = Discovery::run(&manifest, &env, &RuntimeRegistry::new()).await;
    let classified = report.classify(&manifest);
    assert_eq!(
        classified
            .entries
            .iter()
            .map(|(entry, _)| entry.as_str())
            .collect::<Vec<_>>(),
        vec!["ke-present", "ke-missing"]
    );
    assert_eq!(classified.verified.len(), 1);
    assert_eq!(classified.verified[0].0, "ke-present");
    assert_eq!(classified.not_installed, vec!["ke-missing".to_owned()]);
    assert!(classified.probe_failed.is_empty());
    assert!(classified.untrusted.is_empty());

    let fixture = Fixture::new();
    fixture.executable("codex", "exit 0");
    let mut env = fixture.env("/bin/zsh");
    env.env = HashMap::from([(
        "PATH".to_owned(),
        fixture.bin.to_string_lossy().into_owned(),
    )]);
    let cwd = tempfile::tempdir().expect("cwd");
    let hub = agents_hub::AgentsHub::with_drivers(Vec::new(), cwd.path());
    let classified = hub
        .discover_classified(&env)
        .await
        .expect("classified discovery");
    assert_eq!(
        classified.entries.len(),
        Discovery::builtin_manifest()
            .expect("builtin manifest")
            .entries
            .len()
    );
    assert!(
        classified
            .entries
            .iter()
            .any(|(entry, verdict)| entry == "codex" && matches!(verdict, Discovered::Verified(_)))
    );
}

#[tokio::test]
async fn lookup_resolves_canonical_alias_and_rejects_untrusted_missing_and_unknown() {
    let fixture = Fixture::new();
    fixture.executable("ke-lookup-canonical", "exit 0");
    let writable = fixture.executable("ke-lookup-untrusted", "exit 0");
    set_mode(&writable, 0o777);
    let manifest = Manifest::parse(
        r#"{"version":2,"entries":[
            {"id":"ke-lookup","command":"ke-lookup-canonical","aliases":["ke-lookup-alias"],"bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]},
            {"id":"ke-lookup-missing","command":"ke-lookup-missing","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]},
            {"id":"ke-lookup-untrusted","command":"ke-lookup-untrusted","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}
        ]}"#,
    )
    .expect("lookup manifest");
    let mut env = fixture.env("/bin/zsh");
    env.env = HashMap::from([(
        "PATH".to_owned(),
        fixture.bin.to_string_lossy().into_owned(),
    )]);
    let report = Discovery::run(&manifest, &env, &RuntimeRegistry::new()).await;
    let classification = report.classify(&manifest);

    let handle = report
        .verified(&manifest, "ke-lookup")
        .expect("canonical id resolves");
    assert_eq!(
        classification.verified_runtime(" ke-lookup "),
        Some(&handle)
    );
    assert_eq!(
        report.verified(&manifest, "KE-LOOKUP-ALIAS"),
        Some(handle.clone())
    );
    assert_eq!(
        classification.verified_runtime("ke-lookup-alias"),
        Some(&handle)
    );
    assert_eq!(report.verified(&manifest, "ke-lookup-missing"), None);
    assert_eq!(classification.verified_runtime("ke-lookup-missing"), None);
    assert_eq!(report.verified(&manifest, "ke-lookup-untrusted"), None);
    assert_eq!(classification.verified_runtime("ke-lookup-untrusted"), None);
    assert_eq!(report.verified(&manifest, "ke-unknown"), None);
    assert_eq!(classification.verified_runtime("ke-unknown"), None);
}

#[test]
fn builtin_manifest_is_cached_and_returns_equal_manifests() {
    let first = Discovery::builtin_manifest().expect("builtin manifest");
    let second = Discovery::builtin_manifest().expect("builtin manifest");
    assert_eq!(first, second);
}

#[tokio::test]
async fn run_for_entry_reports_only_the_requested_entry() {
    let fixture = Fixture::new();
    fixture.executable("ke-entry-one", "exit 0");
    fixture.executable("ke-entry-two", "exit 0");
    let manifest = fixture.manifest(&["ke-entry-one", "ke-entry-two"]);
    let env = fixture.env("/bin/zsh");
    let report = Discovery::run_for_entry(
        &manifest,
        &env,
        &RuntimeRegistry::new(),
        "ke-entry-one",
    )
    .await;
    assert_eq!(report.candidates.len(), 1);
    assert_eq!(report.candidates[0].0, "ke-entry-one");
    assert!(
        matches!(report.candidates[0].1, Discovered::Verified(_)),
        "{report:#?}"
    );

    let unknown =
        Discovery::run_for_entry(&manifest, &env, &RuntimeRegistry::new(), "ke-unknown").await;
    assert!(unknown.candidates.is_empty());
}

#[tokio::test]
async fn discovery_skips_missing_and_duplicate_path_directories() {
    let fixture = Fixture::new();
    fixture.executable("ke-path-tool", "exit 0");
    let missing = fixture._root.path().join("missing-dir");
    let mut env = fixture.env("/bin/zsh");
    env.env = HashMap::from([(
        "PATH".to_owned(),
        std::env::join_paths([
            missing.as_os_str(),
            fixture.bin.as_os_str(),
            fixture.bin.as_os_str(),
            missing.as_os_str(),
        ])
        .expect("joined PATH")
        .to_string_lossy()
        .into_owned(),
    )]);
    let report = Discovery::run(
        &fixture.manifest(&["ke-path-tool"]),
        &env,
        &RuntimeRegistry::new(),
    )
    .await;
    assert!(
        matches!(answer(&report, "ke-path-tool"), Discovered::Verified(_)),
        "{report:#?}"
    );
}
