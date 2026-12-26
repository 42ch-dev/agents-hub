#![cfg(windows)]

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;
use std::ptr;

use agents_hub::{
    McpServer, McpTransport, ProfileBinding, Refusal, SessionProfile, Transport, VerifiedRuntime,
    validate_mcp_server,
};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW,
    TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACL, CreateWellKnownSid, DACL_SECURITY_INFORMATION, NO_INHERITANCE, SECURITY_MAX_SID_SIZE,
    WELL_KNOWN_SID_TYPE, WinBuiltinUsersSid, WinWorldSid,
};

fn bindings() -> Vec<ProfileBinding> {
    vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Rpc {
            protocol: "fixture".to_owned(),
            args: Vec::new(),
        },
    )]
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn grant_write(path: &Path, kind: WELL_KNOWN_SID_TYPE) {
    let mut sid_buffer = [0_u64; 12];
    let mut sid_len = SECURITY_MAX_SID_SIZE;
    assert_ne!(
        unsafe {
            CreateWellKnownSid(
                kind,
                ptr::null_mut(),
                sid_buffer.as_mut_ptr().cast::<c_void>(),
                &mut sid_len,
            )
        },
        0,
        "create well-known sid"
    );
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: 0x0000_0002 | 0x0000_0004 | 0x0000_0100,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: ptr::null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: sid_buffer.as_mut_ptr().cast::<u16>(),
        },
    };
    let mut new_acl: *mut ACL = ptr::null_mut();
    let result = unsafe { SetEntriesInAclW(1, &entry, ptr::null(), &mut new_acl) };
    assert_eq!(result, 0, "build explicit dacl");
    let path_wide = wide(path);
    let result = unsafe {
        SetNamedSecurityInfoW(
            path_wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            new_acl,
            ptr::null(),
        )
    };
    unsafe {
        LocalFree(new_acl.cast());
    }
    assert_eq!(result, 0, "apply explicit dacl");
}

#[test]
fn verify_accepts_a_regular_file_with_a_default_dacl() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = directory.path().join("claude.exe");
    std::fs::write(&program, b"fixture").expect("write fixture");
    let verified = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
        .expect("default user file verifies");
    assert_eq!(verified.entry_id, "custom");
    assert_eq!(verified.bindings.len(), 1);
}

#[test]
fn verify_rejects_a_dacl_writable_by_everyone_or_users() {
    for kind in [WinWorldSid, WinBuiltinUsersSid] {
        let directory = tempfile::tempdir().expect("temporary directory");
        let program = directory.path().join("claude.exe");
        std::fs::write(&program, b"fixture").expect("write fixture");
        grant_write(&program, kind);
        let error = VerifiedRuntime::verify("custom".to_owned(), bindings(), None, &program)
            .expect_err("broad writable dacl is untrusted");
        assert_eq!(error.code, Refusal::UntrustedFile);
    }
}

fn stdio(command: &str) -> McpServer {
    McpServer::new(
        "tools".to_owned(),
        McpTransport::Stdio {
            command: command.to_owned(),
            args: Vec::new(),
            env_keys: Vec::new(),
        },
    )
}

#[test]
fn validate_mcp_server_accepts_windows_absolute_program_paths() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let program = directory.path().join("claude.exe");
    std::fs::write(&program, b"fixture").expect("write fixture");
    let path = program.to_string_lossy().into_owned();
    assert!(
        validate_mcp_server(&stdio(&path)).is_ok(),
        "backslash absolute path is trusted"
    );
    let forward = path.replace('\\', "/");
    assert!(
        validate_mcp_server(&stdio(&forward)).is_ok(),
        "forward slash absolute path is trusted"
    );
    let error = validate_mcp_server(&stdio("C:\\Tools\\claude.exe"))
        .expect_err("nonexistent path passes syntax and fails trust");
    assert_eq!(error.code, Refusal::UntrustedFile);
}

#[test]
fn validate_mcp_server_rejects_windows_relative_traversal_and_nul_programs() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let traversal = format!("{}\\..\\claude.exe", directory.path().display());
    for program in [
        "Tools\\claude.exe",
        "C:Tools\\claude.exe",
        "\\Tools\\claude.exe",
        "\\\\server\\share\\claude.exe",
        "C:\\Tools\\..\\claude.exe",
        "C:\\Tools\\",
        "C:\\Tools\\\\claude.exe",
        "C:\\Tools\\claude.exe\0",
        "C:\\Tools\\bad\nname.exe",
        traversal.as_str(),
    ] {
        let error = validate_mcp_server(&stdio(program))
            .expect_err("invalid windows program path is rejected");
        assert_eq!(error.code, Refusal::InvalidInput, "{program:?}");
    }
}
