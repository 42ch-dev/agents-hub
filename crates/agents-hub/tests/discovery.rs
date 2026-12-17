use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agents_hub::discovery::{Discovered, Discovery, PathEnrichment, ProbeEnv, ShellAnswer};
use agents_hub::manifest::Manifest;
use agents_hub::supervise::Supervisor;
use agents_hub::{RuntimeRegistry, Transport};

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
                format!("{{\"id\":\"{command}\",\"command\":\"{command}\",\"transport\":{{\"acp\":{{\"args\":[]}}}}}}")
            })
            .collect::<Vec<_>>()
            .join(",");
        Manifest::parse(&format!("{{\"version\":1,\"entries\":[{entries}]}}"))
            .expect("fixture manifest")
    }

    fn env(&self, shell: &str) -> ProbeEnv {
        ProbeEnv {
            shell: PathBuf::from(shell),
            home: self.home.clone(),
            uid: current_uid(),
            deadline: Duration::from_secs(5),
            env: HashMap::new(),
        }
    }
}

unsafe extern "C" {
    fn geteuid() -> u32;
}

fn current_uid() -> u32 {
    unsafe { geteuid() }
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
    let report = Discovery::run(
        &manifest,
        &fixture.env("/bin/zsh"),
        &Supervisor::new(),
        &RuntimeRegistry::new(),
    )
    .await;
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

#[tokio::test]
async fn failed_probe_is_distinct_from_not_installed_and_untrusted() {
    let fixture = Fixture::new();
    let writable = fixture.executable("ke-bucket-untrusted", "exit 0");
    set_mode(&writable, 0o777);
    let manifest = fixture.manifest(&["ke-bucket-missing", "ke-bucket-untrusted"]);
    let env = fixture.env("/bin/zsh");

    let missing =
        Discovery::run(&manifest, &env, &Supervisor::new(), &RuntimeRegistry::new()).await;
    assert_eq!(
        answer(&missing, "ke-bucket-missing"),
        &Discovered::NotInstalled
    );
    assert!(matches!(
        answer(&missing, "ke-bucket-untrusted"),
        Discovered::UntrustedFile(_)
    ));

    let failing_manifest = Manifest::parse(
        r#"{"version":1,"entries":[
            {"id":"ke-bucket-missing","command":"ke-bucket-missing","transport":{"acp":{"args":[]}}},
            {"id":"ke-bucket-untrusted","command":"ke-bucket-untrusted","transport":{"acp":{"args":[]}}},
            {"id":"ke-bucket-poison","command":"\u0000","transport":{"acp":{"args":[]}}}
        ]}"#,
    )
    .expect("failing fixture manifest");
    let failed = Discovery::run(
        &failing_manifest,
        &env,
        &Supervisor::new(),
        &RuntimeRegistry::new(),
    )
    .await;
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
        &Supervisor::new(),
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
        &Supervisor::new(),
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

#[tokio::test]
async fn detection_only_commands_have_an_explicit_detected_verdict() {
    let fixture = Fixture::new();
    fixture.executable("ke-detected", "exit 0");
    fixture.executable("ke-detected-alias", "exit 0");
    let manifest = Manifest::parse(
        r#"{"version":1,"entries":[{"id":"detected","command":"ke-detected","aliases":["ke-detected-alias"]},{"id":"missing","command":"ke-absent-detection"},{"id":"headless","command":"ke-absent-headless","transport":{"acp":{"args":[]}}}]}"#,
    )
    .expect("manifest");
    let report = Discovery::run(
        &manifest,
        &fixture.env("/bin/zsh"),
        &Supervisor::new(),
        &RuntimeRegistry::new(),
    )
    .await;
    assert_eq!(report.candidates.len(), 4, "{report:#?}");
    assert_eq!(answer(&report, "ke-detected"), &Discovered::Detected);
    assert_eq!(answer(&report, "ke-detected-alias"), &Discovered::Detected);
    assert_eq!(
        answer(&report, "ke-absent-detection"),
        &Discovered::NotInstalled
    );
    assert_eq!(
        answer(&report, "ke-absent-headless"),
        &Discovered::NotInstalled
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
async fn verified_runtime_is_registered_and_alias_reuses_it() {
    let fixture = Fixture::new();
    fixture.executable("ke-fixture", "exit 0");
    fixture.executable("ke-fixture-alias", "exit 0");
    let manifest = Manifest::parse(
        r#"{"version":1,"entries":[{"id":"fixture","command":"ke-fixture","aliases":["ke-fixture-alias"],"transport":{"acp":{"args":[]}}}]}"#,
    )
    .expect("manifest");
    fs::create_dir_all(fixture.home.join(".local/bin")).expect("local bin");
    let alias = fixture.home.join(".local/bin/ke-fixture-alias");
    fs::copy(fixture.bin.join("ke-fixture"), &alias).expect("alias executable");
    let registry = RuntimeRegistry::new();
    let report = Discovery::run(
        &manifest,
        &fixture.env("/bin/zsh"),
        &Supervisor::new(),
        &registry,
    )
    .await;
    let (Some((_, Discovered::Verified(handle))), Some((_, Discovered::Verified(alias)))) =
        (report.candidates.first(), report.candidates.get(1))
    else {
        panic!("expected verified runtime and alias: {report:#?}");
    };
    assert_eq!(handle, alias);
    assert_eq!(registry.list(), vec![handle.clone()]);
    let runtime = registry.resolve(handle).expect("registered runtime");
    assert_eq!(runtime.entry_id, "fixture");
    assert!(matches!(runtime.transport, Transport::Acp { .. }));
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
        &Supervisor::new(),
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
async fn missing_fish_records_gap_and_uses_fallback() {
    let fixture = Fixture::new();
    let report = Discovery::run(
        &fixture.manifest(&["ke-never-installed"]),
        &fixture.env("/bin/zsh"),
        &Supervisor::new(),
        &RuntimeRegistry::new(),
    )
    .await;
    if !Path::new("/usr/bin/fish").exists() {
        assert!(report.answers.iter().any(|answer| matches!(
            answer,
            agents_hub::discovery::ShellAnswer::Failed(agents_hub::discovery::ProbeFailure {
                shell: agents_hub::discovery::ProbeShell::Fish,
                ..
            })
        )));
        assert!(report.answers.iter().any(|answer| matches!(
            answer,
            agents_hub::discovery::ShellAnswer::Clean(batch) if batch.fallback
        )));
    }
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
    assert_eq!(entries.first(), Some(&fixture.bin));
    assert_eq!(entries.last(), Some(&PathBuf::from("/usr/bin")));
    assert!(
        entries
            .iter()
            .any(|entry| entry == &PathBuf::from("/caller/bin"))
    );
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
    let report = Discovery::run(&manifest, &env, &Supervisor::new(), &RuntimeRegistry::new()).await;
    for name in ["ke-volta-tool", "ke-nvm-tool"] {
        assert!(
            matches!(answer(&report, name), Discovered::Verified(_)),
            "{report:#?}"
        );
    }
}

#[tokio::test]
async fn tui_only_and_model_server_entries_stay_detected_without_verification() {
    let fixture = Fixture::new();
    fixture.executable("crush", "exit 0");
    fixture.executable("ollama", "exit 0");
    let builtin = Discovery::builtin_manifest().expect("builtin manifest");
    for (id, command) in [("crush", "crush"), ("ollama", "ollama")] {
        let entry = builtin
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .unwrap_or_else(|| panic!("missing classification entry {id}"));
        assert_eq!(entry.command.as_deref(), Some(command), "{id}");
        assert_eq!(entry.transport, None, "{id} must remain detection-only");
    }
    let manifest = Manifest::parse(
        r#"{"version":1,"entries":[
            {"id":"crush","command":"crush","transport":null},
            {"id":"ollama","command":"ollama","transport":null}
        ]}"#,
    )
    .expect("manifest");
    let registry = RuntimeRegistry::new();
    let report = Discovery::run(
        &manifest,
        &fixture.env("/bin/zsh"),
        &Supervisor::new(),
        &registry,
    )
    .await;
    assert_eq!(
        answer(&report, "crush"),
        &Discovered::Detected,
        "{report:#?}"
    );
    assert_eq!(
        answer(&report, "ollama"),
        &Discovered::Detected,
        "{report:#?}"
    );
    assert!(
        report
            .candidates
            .iter()
            .all(|(_, verdict)| matches!(verdict, Discovered::Detected)),
        "{report:#?}"
    );
    assert!(
        registry.list().is_empty(),
        "detection-only entries must not register executable runtimes"
    );
}

#[test]
fn builtin_manifest_matches_step0_candidate_count() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    assert_eq!(manifest.entries.len(), 38);
    assert!(
        manifest
            .entries
            .iter()
            .filter(|entry| entry.transport.is_some())
            .count()
            >= 26
    );
}
