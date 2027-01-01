#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use agents_hub::manifest::{CatalogParser, CliRecipe};
use agents_hub::{
    CatalogBinding, CatalogSource, ClientInfo, FailureStage, FileId, ProfileBinding, Refusal,
    Refused, RuntimeRegistry, SessionProfile, Transport, TrustFailureReason, VerifiedRuntime,
};

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("fixture permissions");
}

fn write(path: &Path, body: &str, mode: u32) {
    fs::write(path, body).expect("write fixture");
    set_mode(path, mode);
}

fn rpc() -> Transport {
    Transport::Rpc {
        protocol: "fixture".to_owned(),
        args: Vec::new(),
    }
}

fn bindings() -> Vec<ProfileBinding> {
    vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        rpc(),
    )]
}

fn shebang_chain(root: &Path, interpreter_mode: u32) -> std::path::PathBuf {
    let interpreter = root.join("interpreter");
    write(&interpreter, "#!/bin/sh\nexit 0\n", interpreter_mode);
    let program = root.join("program");
    write(
        &program,
        &format!("#!{}\nexit 0\n", interpreter.display()),
        0o755,
    );
    program
}

#[test]
fn verify_accepts_a_trusted_shebang_chain() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let verified = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
        .expect("trusted shebang chain verifies");
    assert_eq!(verified.entry_id, "custom");
    assert!(verified.client_info.is_none());
    assert_eq!(verified.bindings.len(), 1);
    assert_eq!(verified.bindings[0].id, "agentic");
    assert_eq!(verified.bindings[0].transport, rpc());
    assert!(verified.catalog.is_none());
}

#[test]
fn verify_rejects_an_empty_first_line_naming_a_trusted_interpreter_second() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let interpreter = directory.path().join("interpreter");
    write(&interpreter, "#!/bin/sh\nexit 0\n", 0o755);
    let program = directory.path().join("program");
    write(
        &program,
        &format!("#!\n{}\nexit 0\n", interpreter.display()),
        0o755,
    );
    let error = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
        .expect_err("empty first line must not fall back to the second line");
    assert_eq!(error.code, Refusal::UntrustedFile);
}

#[test]
fn verify_and_revalidate_accept_a_valid_first_line_before_a_non_utf8_body() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let interpreter = directory.path().join("interpreter");
    write(&interpreter, "#!/bin/sh\nexit 0\n", 0o755);
    let program = directory.path().join("program");
    let mut body = format!("#!{}\n", interpreter.display()).into_bytes();
    body.extend_from_slice(&[0xff, 0xfe, 0x00, 0x0a]);
    fs::write(&program, body).expect("write program");
    set_mode(&program, 0o755);
    let verified = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
        .expect("non-UTF8 body after the first line is ignored");
    let registry = RuntimeRegistry::new();
    let handle = registry.issue(verified);
    registry
        .revalidate(&handle)
        .expect("revalidation uses the same first-line rule");
}

#[test]
fn verify_accepts_group_writable_and_rejects_world_writable_shebang_interpreter() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let group = shebang_chain(directory.path(), 0o775);
    VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &group)
        .expect("group-writable interpreter is allowed for user-private-group setups");
    let world_root = tempfile::tempdir().expect("temporary directory");
    let world = shebang_chain(world_root.path(), 0o777);
    let error = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &world)
        .expect_err("world-writable interpreter is untrusted");
    assert_eq!(error.code, Refusal::UntrustedFile);
}

#[test]
fn revalidate_rejects_a_tampered_shebang_interpreter() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let registry = RuntimeRegistry::new();
    let handle = registry.issue(
        VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
            .expect("trusted shebang chain verifies"),
    );
    registry.revalidate(&handle).expect("unchanged chain");
    set_mode(&directory.path().join("interpreter"), 0o777);
    let error = registry
        .revalidate(&handle)
        .expect_err("tampered interpreter fails revalidation");
    assert_eq!(error.code, Refusal::UntrustedFile);
    set_mode(&directory.path().join("interpreter"), 0o755);
    registry.revalidate(&handle).expect("restored interpreter");
    set_mode(&program, 0o777);
    let error = registry
        .revalidate(&handle)
        .expect_err("tampered executable fails revalidation");
    assert_eq!(error.code, Refusal::UntrustedFile);
}

#[test]
fn verify_validates_the_canonical_symlink_target_and_matches_the_opened_file_identity() {
    use std::os::unix::fs::{MetadataExt as _, symlink};

    let directory = tempfile::tempdir().expect("temporary directory");
    let target = directory.path().join("target");
    write(&target, "#!/bin/sh\nexit 0\n", 0o755);
    let link = directory.path().join("link");
    symlink(&target, &link).expect("runtime symlink");

    let verified = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &link)
        .expect("symlink target verifies");
    let canonical = fs::canonicalize(&target).expect("canonical target");
    assert_eq!(verified.canonical, canonical);
    let metadata = fs::metadata(&canonical).expect("canonical metadata");
    let expected = FileId {
        dev: metadata.dev(),
        ino: metadata.ino(),
        size: metadata.size(),
        mtime_secs: metadata.mtime(),
        mtime_nanos: u32::try_from(metadata.mtime_nsec()).expect("mtime nanoseconds"),
    };
    assert_eq!(verified.file_id, expected);

    let world = directory.path().join("world");
    write(&world, "#!/bin/sh\nexit 0\n", 0o777);
    let world_link = directory.path().join("world-link");
    symlink(&world, &world_link).expect("world-writable symlink");
    let error = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &world_link)
        .expect_err("world-writable symlink target is untrusted");
    assert_eq!(
        trust_reason(&error),
        Some(TrustFailureReason::WorldWritable)
    );
}

#[test]
fn with_launch_attaches_client_info() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let info = ClientInfo::new("custom-client".to_owned(), "0.0.0-fixture".to_owned());
    let verified = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
        .expect("trusted shebang chain verifies")
        .with_launch(Some(info.clone()));
    assert_eq!(verified.client_info, Some(info));
}

#[test]
fn verify_resolves_bindings_and_catalog_binding() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let bindings = vec![
        ProfileBinding::new(
            "acp".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp {
                args: vec!["--mode".to_owned(), "acp".to_owned()],
            },
        ),
        ProfileBinding::new(
            "pure_reasoning".to_owned(),
            vec![SessionProfile::PureReasoning],
            rpc(),
        ),
    ];
    let catalog = Some(
        CatalogBinding::new(
            "pure_reasoning".to_owned(),
            CatalogSource::OmpRpcAvailableModels,
        )
        .with_recipes(vec![CliRecipe::new(
            vec!["--list-models".to_owned()],
            CatalogParser::PiListModels,
        )]),
    );
    let verified = VerifiedRuntime::verify("omp".to_owned(), bindings, catalog, &program)
        .expect("trusted shebang chain verifies");
    assert_eq!(verified.bindings.len(), 2);
    assert_eq!(
        verified
            .binding_for_profile(SessionProfile::Agentic)
            .map(|binding| binding.id.as_str()),
        Some("acp")
    );
    assert_eq!(
        verified
            .binding_for_profile(SessionProfile::PureReasoning)
            .map(|binding| binding.id.as_str()),
        Some("pure_reasoning")
    );
    assert!(
        verified
            .binding_for_profile(SessionProfile::StructuredShot)
            .is_none()
    );
    let bound = verified.catalog_binding().expect("catalog binding");
    assert_eq!(bound.binding, "pure_reasoning");
    assert_eq!(bound.source, CatalogSource::OmpRpcAvailableModels);
    assert_eq!(bound.transport, rpc());
    assert_eq!(bound.recipes.len(), 1);
    assert_eq!(bound.recipes[0].args, vec!["--list-models"]);
}

#[test]
fn verify_rejects_invalid_routes_as_invalid_input() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let invalid_routes = [
        (Vec::new(), None),
        (
            vec![ProfileBinding::new(
                "duplicate".to_owned(),
                vec![SessionProfile::Agentic],
                rpc(),
            )],
            Some(CatalogBinding::new(
                "missing".to_owned(),
                CatalogSource::CodexModelList,
            )),
        ),
        (
            vec![
                ProfileBinding::new("a".to_owned(), vec![SessionProfile::Agentic], rpc()),
                ProfileBinding::new("a".to_owned(), vec![SessionProfile::StructuredShot], rpc()),
            ],
            None,
        ),
        (
            vec![ProfileBinding::new("empty".to_owned(), Vec::new(), rpc())],
            None,
        ),
        (
            vec![ProfileBinding::new(
                "a".to_owned(),
                vec![SessionProfile::Agentic, SessionProfile::Agentic],
                rpc(),
            )],
            None,
        ),
    ];
    for (bindings, catalog) in invalid_routes {
        let error = VerifiedRuntime::verify("custom".to_owned(), bindings, catalog, &program)
            .expect_err("invalid route must fail before trust checks");
        assert_eq!(error.code, Refusal::InvalidInput);
    }
}

#[test]
fn verified_runtime_supports_ordered_multi_binding_lookup() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let primary = Transport::NativeSdk {
        sdk: agents_hub::Sdk::Dsh,
        args: Vec::new(),
    };
    let secondary = Transport::Acp {
        args: vec!["--profile".to_owned(), "acp".to_owned()],
    };
    let bindings = vec![
        ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            primary.clone(),
        ),
        ProfileBinding::new(
            "acp".to_owned(),
            vec![SessionProfile::Agentic],
            secondary.clone(),
        ),
    ];
    let verified = VerifiedRuntime::verify("dsh".to_owned(), bindings, None, &program)
        .expect("multi-binding host verifies");
    let ordered: Vec<&str> = verified
        .bindings_for_profile(SessionProfile::Agentic)
        .into_iter()
        .map(|binding| binding.id.as_str())
        .collect();
    assert_eq!(ordered, vec!["agentic", "acp"]);
    assert_eq!(
        verified
            .binding_matching(SessionProfile::Agentic, None, &secondary)
            .map(|binding| binding.id.as_str()),
        Some("acp")
    );
    assert_eq!(
        verified
            .binding_matching(SessionProfile::Agentic, Some("acp"), &secondary)
            .map(|binding| binding.id.as_str()),
        Some("acp")
    );
    assert!(
        verified
            .binding_matching(SessionProfile::Agentic, Some("agentic"), &secondary)
            .is_none()
    );
    assert!(
        verified
            .binding_matching(SessionProfile::StructuredShot, Some("acp"), &secondary)
            .is_none()
    );
}

fn trust_reason(error: &Refused) -> Option<TrustFailureReason> {
    let mut current: Option<&(dyn std::error::Error + 'static)> = error
        .source
        .as_deref()
        .map(|source| source as &(dyn std::error::Error + 'static));
    while let Some(source) = current {
        if let Some(reason) = source.downcast_ref::<TrustFailureReason>() {
            return Some(*reason);
        }
        current = source.source();
    }
    None
}

#[test]
fn untrusted_file_refusals_retain_concrete_sanitized_trust_reason() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = directory.path().join("program");
    write(&program, "#!/bin/sh\nexit 0\n", 0o644);
    let error = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
        .expect_err("non-executable file is untrusted");
    assert_eq!(error.code, Refusal::UntrustedFile);
    assert_eq!(error.stage(), Some(FailureStage::Trust));
    assert_eq!(
        trust_reason(&error),
        Some(TrustFailureReason::NotExecutable)
    );
    assert_eq!(TrustFailureReason::NotExecutable.as_str(), "not_executable");
    assert!(error.message.contains("not executable"));
    assert!(
        !error
            .message
            .contains(&directory.path().display().to_string()),
        "sanitized refusal must not echo the path: {}",
        error.message
    );

    let world = shebang_chain(directory.path(), 0o777);
    let error = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &world)
        .expect_err("world-writable interpreter is untrusted");
    assert_eq!(
        trust_reason(&error),
        Some(TrustFailureReason::WorldWritable)
    );

    let registry = RuntimeRegistry::new();
    let trusted = shebang_chain(directory.path(), 0o755);
    let handle = registry.issue(
        VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &trusted)
            .expect("trusted chain verifies"),
    );
    fs::write(&trusted, "#!/bin/sh\nexit 7\n").expect("replace program");
    set_mode(&trusted, 0o755);
    let error = registry
        .revalidate(&handle)
        .expect_err("changed file identity fails revalidation");
    assert_eq!(error.code, Refusal::UntrustedFile);
    assert_eq!(
        trust_reason(&error),
        Some(TrustFailureReason::IdentityChanged)
    );
}

#[test]
fn verify_rejects_fifo_without_blocking() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let fifo = directory.path().join("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success(), "mkfifo failed: {status}");

    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let outcome = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &fifo)
            .map(|_| ())
            .map_err(|error| (error.code, trust_reason(&error)));
        let _ = sender.send(outcome);
    });
    let outcome = receiver
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("FIFO verification must not block");
    assert_eq!(
        outcome,
        Err((
            Refusal::UntrustedFile,
            Some(TrustFailureReason::NotRegularFile)
        ))
    );
}

#[test]
fn registry_issue_reuses_identical_runtime_and_issues_new_when_any_field_differs() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let registry = RuntimeRegistry::new();
    let first = registry.issue(
        VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
            .expect("trusted shebang chain verifies"),
    );
    let second = registry.issue(
        VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
            .expect("trusted shebang chain verifies"),
    );
    assert_eq!(first, second);
    assert_eq!(registry.list(), vec![first.clone()]);

    let other_entry = registry.issue(
        VerifiedRuntime::verify("other".to_owned(), bindings(), None, &program)
            .expect("trusted shebang chain verifies"),
    );
    assert_ne!(other_entry, first);

    let other_bindings = registry.issue(
        VerifiedRuntime::verify(
            "custom".to_owned(),
            vec![ProfileBinding::new(
                "agentic".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Acp {
                    args: vec!["--acp".to_owned()],
                },
            )],
            None,
            &program,
        )
        .expect("trusted shebang chain verifies"),
    );
    assert_ne!(other_bindings, first);
    assert_ne!(other_bindings, other_entry);

    let other_catalog = registry.issue(
        VerifiedRuntime::verify(
            "custom".to_owned(),
            bindings(),
            Some(CatalogBinding::new(
                "agentic".to_owned(),
                CatalogSource::OmpRpcAvailableModels,
            )),
            &program,
        )
        .expect("trusted shebang chain verifies"),
    );
    assert_ne!(other_catalog, first);

    let other_client = registry.issue(
        VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
            .expect("trusted shebang chain verifies")
            .with_launch(Some(ClientInfo::new(
                "other-client".to_owned(),
                "0.0.0-fixture".to_owned(),
            ))),
    );
    assert_ne!(other_client, first);

    fs::write(&program, "#!/bin/sh\nexit 3\n").expect("replace program");
    set_mode(&program, 0o755);
    let changed_file = registry.issue(
        VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
            .expect("trusted shebang chain verifies"),
    );
    assert_ne!(changed_file, first);
    assert_ne!(changed_file, other_entry);
    assert_ne!(changed_file, other_bindings);
    assert_eq!(registry.list().len(), 6);
}
