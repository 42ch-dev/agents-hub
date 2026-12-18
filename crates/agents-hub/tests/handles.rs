#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use agents_hub::{ClientInfo, Refusal, RuntimeRegistry, Transport, VerifiedRuntime};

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
    let verified = VerifiedRuntime::verify("custom".to_owned(), rpc(), &program, Vec::new())
        .expect("trusted shebang chain verifies");
    assert_eq!(verified.entry_id, "custom");
    assert!(verified.client_info.is_none());
    assert!(verified.env_keys.is_empty());
}

#[test]
fn verify_rejects_a_group_writable_shebang_interpreter() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o775);
    let error = VerifiedRuntime::verify("custom".to_owned(), rpc(), &program, Vec::new())
        .expect_err("group-writable interpreter is untrusted");
    assert_eq!(error.code, Refusal::UntrustedFile);
}

#[test]
fn revalidate_rejects_a_tampered_shebang_interpreter() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let registry = RuntimeRegistry::new();
    let handle = registry.issue(
        VerifiedRuntime::verify("custom".to_owned(), rpc(), &program, Vec::new())
            .expect("trusted shebang chain verifies"),
    );
    registry.revalidate(&handle).expect("unchanged chain");
    set_mode(&directory.path().join("interpreter"), 0o775);
    let error = registry
        .revalidate(&handle)
        .expect_err("tampered interpreter fails revalidation");
    assert_eq!(error.code, Refusal::UntrustedFile);
}

#[test]
fn with_launch_attaches_client_info_and_env_keys() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = shebang_chain(directory.path(), 0o755);
    let info = ClientInfo {
        name: "custom-client".to_owned(),
        version: "1.0.0".to_owned(),
    };
    let verified = VerifiedRuntime::verify("custom".to_owned(), rpc(), &program, Vec::new())
        .expect("trusted shebang chain verifies")
        .with_launch(Some(info.clone()), vec!["CUSTOM_TOKEN".to_owned()]);
    assert_eq!(verified.client_info, Some(info));
    assert_eq!(verified.env_keys, vec!["CUSTOM_TOKEN".to_owned()]);
}
