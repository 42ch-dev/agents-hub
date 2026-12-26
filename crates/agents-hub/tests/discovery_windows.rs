#![cfg(windows)]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agents_hub::RuntimeRegistry;
use agents_hub::discovery::{
    Discovered, Discovery, DiscoveryReport, PathEnrichment, ProbeEnv, ShellAnswer,
};
use agents_hub::manifest::Manifest;

fn manifest(commands: &[&str]) -> Manifest {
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

fn env(home: &Path, path: &Path, extra: &[(&str, &str)]) -> ProbeEnv {
    let mut vars = HashMap::from([("PATH".to_owned(), path.to_string_lossy().into_owned())]);
    for (key, value) in extra {
        vars.insert((*key).to_owned(), (*value).to_owned());
    }
    ProbeEnv::new(
        "cmd.exe",
        home,
        ProbeEnv::current().uid,
        Duration::from_secs(5),
        vars,
    )
}

fn answer<'a>(report: &'a DiscoveryReport, name: &str) -> &'a Discovered {
    &report
        .candidates
        .iter()
        .find(|(command, _)| command == name)
        .expect("candidate answer")
        .1
}

fn found_path(report: &DiscoveryReport, name: &str) -> Option<PathBuf> {
    report.answers.iter().find_map(|answer| match answer {
        ShellAnswer::Clean(batch) => batch
            .found
            .iter()
            .find(|(command, _)| command == name)
            .map(|(_, path)| path.clone()),
        _ => None,
    })
}

#[tokio::test]
async fn pathext_discovers_cmd_prefers_exe_and_ignores_unlisted_extensions() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let home = temp.path().join("home");
    let bin = temp.path().join("bin");
    fs::create_dir_all(&home).expect("home");
    fs::create_dir_all(&bin).expect("bin");
    for name in ["foo.cmd", "dual.exe", "dual.cmd", "script.ps1", "plain"] {
        fs::write(bin.join(name), b"fixture").expect("fixture file");
    }
    let manifest = manifest(&["foo", "dual", "script", "plain"]);
    let env = env(&home, &bin, &[]);
    let report = Discovery::run(&manifest, &env, &RuntimeRegistry::new()).await;

    assert_eq!(found_path(&report, "foo"), Some(bin.join("foo.cmd")));
    assert!(matches!(answer(&report, "foo"), Discovered::Verified(_)));
    assert_eq!(found_path(&report, "dual"), Some(bin.join("dual.exe")));
    assert!(matches!(answer(&report, "dual"), Discovered::Verified(_)));
    assert_eq!(answer(&report, "script"), &Discovered::NotInstalled);
    assert_eq!(answer(&report, "plain"), &Discovered::NotInstalled);
}

#[tokio::test]
async fn pathext_is_case_insensitive_and_bare_extension_commands_are_tried() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let home = temp.path().join("home");
    let bin = temp.path().join("bin");
    fs::create_dir_all(&home).expect("home");
    fs::create_dir_all(&bin).expect("bin");
    fs::write(bin.join("solo.cmd"), b"fixture").expect("cmd fixture");
    let manifest = manifest(&["solo", "solo.cmd"]);
    let env = env(&home, &bin, &[("PathExt", "CMD")]);
    let report = Discovery::run(&manifest, &env, &RuntimeRegistry::new()).await;

    assert_eq!(found_path(&report, "solo"), Some(bin.join("solo.cmd")));
    assert_eq!(found_path(&report, "solo.cmd"), Some(bin.join("solo.cmd")));
    assert!(matches!(answer(&report, "solo"), Discovered::Verified(_)));
}

#[tokio::test]
async fn pathext_discovers_cmd_from_enriched_npm_directory() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let home = temp.path().join("home");
    let app_data = temp.path().join("roaming");
    let npm = app_data.join("npm");
    fs::create_dir_all(&home).expect("home");
    fs::create_dir_all(&npm).expect("npm dir");
    fs::write(npm.join("ke-npm-tool.cmd"), b"fixture").expect("npm cmd fixture");
    let empty_path = temp.path().join("empty-path");
    fs::create_dir_all(&empty_path).expect("empty path dir");
    let app_data_value = app_data.to_string_lossy().into_owned();
    let env = env(&home, &empty_path, &[("APPDATA", &app_data_value)]);
    let report = Discovery::run(&manifest(&["ke-npm-tool"]), &env, &RuntimeRegistry::new()).await;

    assert_eq!(
        found_path(&report, "ke-npm-tool"),
        Some(npm.join("ke-npm-tool.cmd"))
    );
    assert!(matches!(
        answer(&report, "ke-npm-tool"),
        Discovered::Verified(_)
    ));
}

#[test]
fn windows_path_enrichment_adds_only_existing_standard_directories() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let home = temp.path().join("home");
    let profile = temp.path().join("profile");
    let app_data = temp.path().join("roaming");
    let local_app_data = temp.path().join("local");
    let expected = [
        app_data.join("npm"),
        local_app_data.join("Programs"),
        local_app_data.join("Microsoft/WinGet/Links"),
        profile.join("scoop/shims"),
    ];
    for dir in &expected {
        fs::create_dir_all(dir).expect("candidate directory");
    }
    let missing = local_app_data.join("pnpm");
    let env = HashMap::from([
        (
            "APPDATA".to_owned(),
            app_data.to_string_lossy().into_owned(),
        ),
        (
            "LOCALAPPDATA".to_owned(),
            local_app_data.to_string_lossy().into_owned(),
        ),
        (
            "USERPROFILE".to_owned(),
            profile.to_string_lossy().into_owned(),
        ),
    ]);
    let enrichment = PathEnrichment::detect(&home, &env);
    for dir in &expected {
        assert!(enrichment.dirs.contains(dir), "missing {dir:?}");
    }
    assert!(!enrichment.dirs.contains(&missing));
    assert!(
        enrichment
            .dirs
            .iter()
            .all(|dir| dir.is_dir() && dir.is_absolute())
    );
}
