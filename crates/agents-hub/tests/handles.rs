#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use agents_hub::{
    CatalogBinding, CatalogSource, ClientInfo, ProfileBinding, Refusal, RuntimeRegistry,
    SessionProfile, Transport, VerifiedRuntime,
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
    vec![ProfileBinding {
        id: "agentic".to_owned(),
        profiles: vec![SessionProfile::Agentic],
        transport: rpc(),
    }]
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
}

#[test]
fn with_launch_attaches_client_info() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let info = ClientInfo {
        name: "custom-client".to_owned(),
        version: "1.0.0".to_owned(),
    };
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
        ProfileBinding {
            id: "acp".to_owned(),
            profiles: vec![SessionProfile::Agentic],
            transport: Transport::Acp {
                args: vec!["--mode".to_owned(), "acp".to_owned()],
            },
        },
        ProfileBinding {
            id: "pure_reasoning".to_owned(),
            profiles: vec![SessionProfile::PureReasoning],
            transport: rpc(),
        },
    ];
    let catalog = Some(CatalogBinding {
        binding: "pure_reasoning".to_owned(),
        source: CatalogSource::OmpRpcAvailableModels,
    });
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
}

#[test]
fn verify_rejects_invalid_routes_as_invalid_input() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let invalid_routes = [
        (Vec::new(), None),
        (
            vec![ProfileBinding {
                id: "duplicate".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: rpc(),
            }],
            Some(CatalogBinding {
                binding: "missing".to_owned(),
                source: CatalogSource::CodexModelList,
            }),
        ),
        (
            vec![
                ProfileBinding {
                    id: "a".to_owned(),
                    profiles: vec![SessionProfile::Agentic],
                    transport: rpc(),
                },
                ProfileBinding {
                    id: "a".to_owned(),
                    profiles: vec![SessionProfile::StructuredShot],
                    transport: rpc(),
                },
            ],
            None,
        ),
        (
            vec![ProfileBinding {
                id: "empty".to_owned(),
                profiles: Vec::new(),
                transport: rpc(),
            }],
            None,
        ),
        (
            vec![
                ProfileBinding {
                    id: "a".to_owned(),
                    profiles: vec![SessionProfile::Agentic],
                    transport: rpc(),
                },
                ProfileBinding {
                    id: "b".to_owned(),
                    profiles: vec![SessionProfile::Agentic],
                    transport: rpc(),
                },
            ],
            None,
        ),
    ];
    for (bindings, catalog) in invalid_routes {
        let error = VerifiedRuntime::verify("custom".to_owned(), bindings, catalog, &program)
            .expect_err("invalid route must fail before trust checks");
        assert_eq!(error.code, Refusal::InvalidInput);
    }
}
