//! Opaque handles and the kernel-private registry of verified runtimes.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::acp_agent::ClientInfo;
use super::capability::HostAuthStatus;
use super::contracts::{CatalogSource, SessionProfile, Transport};
use super::manifest::{CatalogBinding, CliRecipe, ProfileBinding, validate_routes};
use super::refusal::{Refusal, Refused};

macro_rules! opaque_handle {
    ($name:ident, $prefix:literal, $description:literal) => {
        #[doc = $description]
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub struct $name(String);

        impl $name {
            /// Returns the opaque token without exposing its underlying runtime.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub fn mint() -> Self {
                let mut bytes = [0_u8; 16];
                getrandom::fill(&mut bytes)
                    .expect("operating system randomness is required for opaque handles");
                let mut token = String::with_capacity($prefix.len() + 32);
                token.push_str($prefix);
                for byte in bytes {
                    use std::fmt::Write as _;
                    write!(token, "{byte:02x}").expect("writing to a string cannot fail");
                }
                Self(token)
            }
        }
    };
}

opaque_handle!(
    RuntimeHandle,
    "rt_",
    "An opaque runtime token issued by discovery."
);
opaque_handle!(
    SessionHandle,
    "ses_",
    "An opaque session token bound to one runtime."
);

/// Concrete sanitized reason an executable failed trust validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TrustFailureReason {
    /// File metadata could not be read.
    Unreadable,
    /// The path is not a regular file.
    NotRegularFile,
    /// The file has no executable permission bit.
    NotExecutable,
    /// The file is world writable.
    WorldWritable,
    /// The file is owned by neither root nor the caller.
    ForeignOwner,
    /// File identity could not be observed after canonicalization.
    IdentityUnobservable,
    /// File identity no longer matches verification.
    IdentityChanged,
    /// A shebang interpreter chain exceeds four files.
    ShebangChainTooDeep,
    /// A shebang line exceeds 4096 bytes.
    ShebangLineTooLong,
    /// A shebang line is not valid UTF-8.
    ShebangNotUtf8,
    /// A shebang line has no interpreter.
    EmptyShebang,
    /// A shebang interpreter path is not absolute.
    ShebangNotAbsolute,
    /// The Windows security descriptor or DACL could not be read.
    DaclUnreadable,
    /// The Windows DACL grants write access to an untrusted trustee.
    UntrustedDacl,
    /// The Windows file owner is not a trusted owner.
    UntrustedOwner,
    /// This platform cannot evaluate executable trust.
    UnsupportedPlatform,
}

impl TrustFailureReason {
    /// Returns the stable snake_case literal for this reason.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::NotRegularFile => "not_regular_file",
            Self::NotExecutable => "not_executable",
            Self::WorldWritable => "world_writable",
            Self::ForeignOwner => "foreign_owner",
            Self::IdentityUnobservable => "identity_unobservable",
            Self::IdentityChanged => "identity_changed",
            Self::ShebangChainTooDeep => "shebang_chain_too_deep",
            Self::ShebangLineTooLong => "shebang_line_too_long",
            Self::ShebangNotUtf8 => "shebang_not_utf8",
            Self::EmptyShebang => "empty_shebang",
            Self::ShebangNotAbsolute => "shebang_not_absolute",
            Self::DaclUnreadable => "dacl_unreadable",
            Self::UntrustedDacl => "untrusted_dacl",
            Self::UntrustedOwner => "untrusted_owner",
            Self::UnsupportedPlatform => "unsupported_platform",
        }
    }

    pub(crate) fn from_literal(literal: &str) -> Option<Self> {
        match literal {
            "unreadable" => Some(Self::Unreadable),
            "not_regular_file" => Some(Self::NotRegularFile),
            "not_executable" => Some(Self::NotExecutable),
            "world_writable" => Some(Self::WorldWritable),
            "foreign_owner" => Some(Self::ForeignOwner),
            "identity_unobservable" => Some(Self::IdentityUnobservable),
            "identity_changed" => Some(Self::IdentityChanged),
            "shebang_chain_too_deep" => Some(Self::ShebangChainTooDeep),
            "shebang_line_too_long" => Some(Self::ShebangLineTooLong),
            "shebang_not_utf8" => Some(Self::ShebangNotUtf8),
            "empty_shebang" => Some(Self::EmptyShebang),
            "shebang_not_absolute" => Some(Self::ShebangNotAbsolute),
            "dacl_unreadable" => Some(Self::DaclUnreadable),
            "untrusted_dacl" => Some(Self::UntrustedDacl),
            "untrusted_owner" => Some(Self::UntrustedOwner),
            "unsupported_platform" => Some(Self::UnsupportedPlatform),
            _ => None,
        }
    }
}

impl fmt::Display for TrustFailureReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unreadable => "cannot inspect executable metadata",
            Self::NotRegularFile => "not a regular file",
            Self::NotExecutable => "not executable",
            Self::WorldWritable => "world writable",
            Self::ForeignOwner => "foreign owner",
            Self::IdentityUnobservable => "cannot observe file identity",
            Self::IdentityChanged => "file identity changed since verification",
            Self::ShebangChainTooDeep => "shebang interpreter chain exceeds four files",
            Self::ShebangLineTooLong => "shebang line exceeds 4096 bytes",
            Self::ShebangNotUtf8 => "shebang line is not UTF-8",
            Self::EmptyShebang => "empty shebang",
            Self::ShebangNotAbsolute => "shebang interpreter is not absolute",
            Self::DaclUnreadable => "cannot read file dacl",
            Self::UntrustedDacl => "untrusted writable dacl",
            Self::UntrustedOwner => "untrusted file owner",
            Self::UnsupportedPlatform => "unsupported executable trust on this platform",
        })
    }
}

impl std::error::Error for TrustFailureReason {}

/// The file identity observed when a runtime was verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileId {
    /// Device identifier of the filesystem containing the file.
    pub dev: u64,
    /// Inode identifier within the device.
    pub ino: u64,
    /// File size in bytes.
    pub size: u64,
    /// Modification time in whole seconds since the Unix epoch.
    pub mtime_secs: i64,
    /// Nanosecond component of the modification time.
    pub mtime_nanos: u32,
}

impl FileId {
    #[cfg(unix)]
    fn from_metadata(metadata: &fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;

        Some(Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.size(),
            mtime_secs: metadata.mtime(),
            mtime_nanos: u32::try_from(metadata.mtime_nsec()).ok()?,
        })
    }

    #[cfg(not(unix))]
    fn from_metadata(metadata: &fs::Metadata) -> Option<Self> {
        let modified = metadata.modified().ok()?;
        let duration = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(Self {
            dev: 0,
            ino: 0,
            size: metadata.len(),
            mtime_secs: i64::try_from(duration.as_secs()).unwrap_or(i64::MAX),
            mtime_nanos: duration.subsec_nanos(),
        })
    }

    #[cfg(all(test, unix))]
    fn observe(path: &Path) -> Option<Self> {
        Self::from_metadata(&fs::metadata(path).ok()?)
    }
}

/// One verified execution-profile binding.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VerifiedBinding {
    /// Binding identifier.
    pub id: String,
    /// Execution profiles owned by this binding.
    pub profiles: Vec<SessionProfile>,
    /// Verified transport recipe for these profiles.
    pub transport: Transport,
}

impl VerifiedBinding {
    /// Creates one verified execution-profile binding.
    #[must_use]
    pub fn new(id: String, profiles: Vec<SessionProfile>, transport: Transport) -> Self {
        Self {
            id,
            profiles,
            transport,
        }
    }
}

/// One verified host-level read-only catalog binding.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VerifiedCatalogBinding {
    /// Binding identifier whose transport launches the catalog recipe.
    pub binding: String,
    /// Closed catalog recipe vocabulary.
    pub source: CatalogSource,
    /// Transport copied from the matching host binding.
    pub transport: Transport,
    /// Declarative CLI recipes copied from the manifest catalog binding.
    pub recipes: Vec<CliRecipe>,
}

impl VerifiedCatalogBinding {
    /// Creates one verified catalog binding.
    #[must_use]
    pub fn new(binding: String, source: CatalogSource, transport: Transport) -> Self {
        Self {
            binding,
            source,
            transport,
            recipes: Vec::new(),
        }
    }

    /// Replaces the declarative CLI recipes.
    #[must_use]
    pub fn with_recipes(mut self, recipes: Vec<CliRecipe>) -> Self {
        self.recipes = recipes;
        self
    }
}

/// A verified executable with metadata readable by the Rust driver boundary.
///
/// The canonical path is never exposed over the NSHM/JS boundary, where only
/// opaque handles cross; Rust drivers read verified metadata from the registry.
/// External crates cannot construct this type: verification is the only source.
#[non_exhaustive]
pub struct VerifiedRuntime {
    /// The opaque token issued to callers.
    pub handle: RuntimeHandle,
    /// The manifest entry identifier.
    pub entry_id: String,
    /// The verified canonical path, readable only within the Rust driver boundary.
    pub canonical: PathBuf,
    /// The executable identity observed during verification.
    pub file_id: FileId,
    /// Optional ACP client identity applied at the initialize handshake.
    pub client_info: Option<ClientInfo>,
    /// Verified execution-profile bindings in manifest order.
    pub bindings: Vec<VerifiedBinding>,
    /// Verified host-level read-only catalog binding, when declared.
    pub catalog: Option<VerifiedCatalogBinding>,
}

struct TrustedFile {
    canonical: PathBuf,
    identity: FileId,
    #[cfg(not(windows))]
    file: fs::File,
}

#[cfg(unix)]
fn open_trust_candidate(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    const O_NONBLOCK: i32 = 0o4000;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const O_NONBLOCK: i32 = 0x0004;

    fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
}

fn trusted_canonical_file(path: &Path, uid: u32) -> Result<TrustedFile, TrustFailureReason> {
    let canonical = fs::canonicalize(path).map_err(|_| TrustFailureReason::Unreadable)?;
    #[cfg(unix)]
    let file = open_trust_candidate(&canonical).map_err(|_| TrustFailureReason::Unreadable)?;
    #[cfg(not(unix))]
    let file = fs::File::open(&canonical).map_err(|_| TrustFailureReason::Unreadable)?;
    let metadata = file
        .metadata()
        .map_err(|_| TrustFailureReason::Unreadable)?;
    validate_mode(&file, &metadata, uid)?;
    let identity =
        FileId::from_metadata(&metadata).ok_or(TrustFailureReason::IdentityUnobservable)?;
    Ok(TrustedFile {
        canonical,
        identity,
        #[cfg(not(windows))]
        file,
    })
}

fn untrusted_refusal(reason: TrustFailureReason) -> Refused {
    Refused {
        code: Refusal::UntrustedFile,
        message: format!("file is not trusted: {reason}"),
        source: Some(Box::new(reason)),
        prompt_dispatched: false,
    }
    .with_stage(crate::refusal::FailureStage::Trust)
}

/// Applies the executable trust rules and bounded shebang chain validation.
pub(crate) fn trusted_file_chain(
    path: &Path,
    uid: u32,
) -> Result<(PathBuf, FileId), TrustFailureReason> {
    #[cfg(windows)]
    {
        // Windows verifies one canonical file and does not follow shebang lines.
        let trusted = trusted_canonical_file(path, uid)?;
        Ok((trusted.canonical, trusted.identity))
    }
    #[cfg(not(windows))]
    {
        let mut current = path.to_path_buf();
        let mut root: Option<(PathBuf, FileId)> = None;
        for depth in 0..4 {
            let mut trusted = trusted_canonical_file(&current, uid)?;
            let canonical = trusted.canonical;
            let entry = match &root {
                Some(entry) => entry.clone(),
                None => {
                    let entry = (canonical.clone(), trusted.identity);
                    root = Some(entry.clone());
                    entry
                }
            };
            let Some(interpreter) = shebang_interpreter(&mut trusted.file)? else {
                return Ok(entry);
            };
            if depth == 3 {
                return Err(TrustFailureReason::ShebangChainTooDeep);
            }
            current = interpreter;
        }
        Err(TrustFailureReason::ShebangChainTooDeep)
    }
}

#[cfg(unix)]
fn validate_mode(
    _file: &fs::File,
    metadata: &fs::Metadata,
    uid: u32,
) -> Result<(), TrustFailureReason> {
    use std::os::unix::fs::MetadataExt;
    if !metadata.is_file() {
        return Err(TrustFailureReason::NotRegularFile);
    }
    if metadata.mode() & 0o111 == 0 {
        return Err(TrustFailureReason::NotExecutable);
    }
    if metadata.mode() & 0o002 != 0 {
        return Err(TrustFailureReason::WorldWritable);
    }
    validate_owner(metadata.uid(), uid)
}

#[cfg(windows)]
fn validate_mode(
    file: &fs::File,
    metadata: &fs::Metadata,
    _uid: u32,
) -> Result<(), TrustFailureReason> {
    use std::os::windows::io::AsRawHandle as _;

    if !metadata.is_file() {
        return Err(TrustFailureReason::NotRegularFile);
    }
    windows_acl::validate_dacl(file.as_raw_handle()).map_err(|detail| match detail.as_str() {
        "untrusted writable dacl" => TrustFailureReason::UntrustedDacl,
        "untrusted file owner" => TrustFailureReason::UntrustedOwner,
        _ => TrustFailureReason::DaclUnreadable,
    })
}

#[cfg(not(any(unix, windows)))]
fn validate_mode(
    _file: &fs::File,
    metadata: &fs::Metadata,
    _uid: u32,
) -> Result<(), TrustFailureReason> {
    if !metadata.is_file() {
        return Err(TrustFailureReason::NotRegularFile);
    }
    // Unsupported platforms fail closed instead of trusting unknown file modes.
    Err(TrustFailureReason::UnsupportedPlatform)
}

#[cfg(unix)]
pub(crate) fn validate_owner(owner: u32, caller: u32) -> Result<(), TrustFailureReason> {
    if owner != 0 && owner != caller {
        return Err(TrustFailureReason::ForeignOwner);
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn current_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

// Non-Unix platforms have no euid; validate_mode does not consult it.
#[cfg(not(unix))]
pub(crate) fn current_uid() -> u32 {
    0
}

#[cfg(not(windows))]
const SHEBANG_LINE_LIMIT: usize = 4096;

#[cfg(not(windows))]
fn shebang_interpreter(file: &mut fs::File) -> Result<Option<PathBuf>, TrustFailureReason> {
    use std::io::Read as _;

    let mut prefix = [0_u8; 2];
    let mut filled = 0;
    while filled < prefix.len() {
        let count = file
            .read(&mut prefix[filled..])
            .map_err(|_| TrustFailureReason::Unreadable)?;
        if count == 0 {
            break;
        }
        filled += count;
    }
    if filled < 2 || prefix != *b"#!" {
        return Ok(None);
    }
    let mut line = Vec::new();
    let mut chunk = [0_u8; 512];
    loop {
        let count = file
            .read(&mut chunk)
            .map_err(|_| TrustFailureReason::Unreadable)?;
        if count == 0 {
            break;
        }
        let bytes = &chunk[..count];
        if let Some(index) = bytes.iter().position(|byte| *byte == b'\n') {
            if line.len() + index > SHEBANG_LINE_LIMIT {
                return Err(TrustFailureReason::ShebangLineTooLong);
            }
            line.extend_from_slice(&bytes[..index]);
            break;
        }
        if line.len() + count > SHEBANG_LINE_LIMIT {
            return Err(TrustFailureReason::ShebangLineTooLong);
        }
        line.extend_from_slice(bytes);
    }
    let text = std::str::from_utf8(&line).map_err(|_| TrustFailureReason::ShebangNotUtf8)?;
    let trimmed = text.trim_end_matches('\r').trim_start_matches([' ', '\t']);
    let interpreter = trimmed.split([' ', '\t']).next().unwrap_or("");
    if interpreter.is_empty() {
        return Err(TrustFailureReason::EmptyShebang);
    }
    if !Path::new(interpreter).is_absolute() {
        return Err(TrustFailureReason::ShebangNotAbsolute);
    }
    Ok(Some(PathBuf::from(interpreter)))
}

#[cfg(windows)]
mod windows_acl {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr;
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
        CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation,
        GetLengthSid, GetSecurityDescriptorDacl, GetTokenInformation, IsValidSid,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
        WELL_KNOWN_SID_TYPE, WinBuiltinAdministratorsSid, WinLocalSystemSid,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // Win32 ACE type values; object and callback ACEs share allow/deny semantics.
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;
    const ACCESS_ALLOWED_OBJECT_ACE_TYPE: u8 = 5;
    const ACCESS_DENIED_OBJECT_ACE_TYPE: u8 = 6;
    const ACCESS_ALLOWED_CALLBACK_ACE_TYPE: u8 = 9;
    const ACCESS_ALLOWED_CALLBACK_OBJECT_ACE_TYPE: u8 = 11;
    // Well-known NT SERVICE\TrustedInstaller service SID (S-1-5-80-...).
    const TRUSTED_INSTALLER_SID: &str =
        "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
    // Access mask bits that let a trustee modify, replace or delete the file.
    const WRITE_ACCESS_MASK: u32 = 0x0000_0002 // FILE_WRITE_DATA
        | 0x0000_0004 // FILE_APPEND_DATA
        | 0x0000_0010 // FILE_WRITE_EA
        | 0x0000_0100 // FILE_WRITE_ATTRIBUTES
        | 0x0001_0000 // DELETE
        | 0x0004_0000 // WRITE_DAC
        | 0x0008_0000 // WRITE_OWNER
        | 0x1000_0000 // GENERIC_ALL
        | 0x4000_0000; // GENERIC_WRITE

    struct LocalDescriptor(PSECURITY_DESCRIPTOR);

    impl Drop for LocalDescriptor {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: GetNamedSecurityInfoW allocates the descriptor with LocalAlloc.
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: token handles returned by OpenProcessToken are owned.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    struct OwnedSid {
        buffer: Vec<usize>,
    }

    impl OwnedSid {
        fn copy_from(sid: PSID) -> Result<Self, String> {
            if sid.is_null() {
                return Err("missing sid".to_owned());
            }
            // SAFETY: sid comes from an OS security descriptor or token.
            if unsafe { IsValidSid(sid) } == 0 {
                return Err("invalid sid".to_owned());
            }
            // SAFETY: IsValidSid accepted the SID before reading its length.
            let len = unsafe { GetLengthSid(sid) } as usize;
            if len == 0 {
                return Err("invalid sid".to_owned());
            }
            let mut buffer = vec![0_usize; len.div_ceil(size_of::<usize>())];
            // SAFETY: buffer holds at least len bytes and is pointer-aligned.
            unsafe {
                ptr::copy_nonoverlapping(sid.cast::<u8>(), buffer.as_mut_ptr().cast::<u8>(), len);
            }
            Ok(Self { buffer })
        }

        fn as_ptr(&self) -> PSID {
            self.buffer.as_ptr().cast_mut().cast::<c_void>()
        }
    }

    fn current_user_sid() -> Result<OwnedSid, String> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: OpenProcessToken writes an owned token handle on success.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err("cannot read process token".to_owned());
        }
        let token = OwnedHandle(token);
        let mut needed = 0_u32;
        // SAFETY: a null buffer query reports the required byte length in needed.
        unsafe {
            GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &mut needed);
        }
        if needed == 0 {
            return Err("cannot read token user".to_owned());
        }
        let mut buffer = vec![0_usize; (needed as usize).div_ceil(size_of::<usize>())];
        // SAFETY: buffer is aligned and holds at least needed bytes.
        if unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast::<c_void>(),
                needed,
                &mut needed,
            )
        } == 0
        {
            return Err("cannot read token user".to_owned());
        }
        // SAFETY: a successful TokenUser query starts the buffer with TOKEN_USER.
        let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
        OwnedSid::copy_from(user.User.Sid)
    }

    fn well_known_sid(kind: WELL_KNOWN_SID_TYPE) -> Result<OwnedSid, String> {
        let mut buffer = [0_u64; 12];
        let mut len = (buffer.len() * size_of::<u64>()) as u32;
        // SAFETY: buffer is aligned and larger than SECURITY_MAX_SID_SIZE.
        if unsafe {
            CreateWellKnownSid(
                kind,
                ptr::null_mut(),
                buffer.as_mut_ptr().cast::<c_void>(),
                &mut len,
            )
        } == 0
        {
            return Err("cannot resolve well-known sid".to_owned());
        }
        // SAFETY: CreateWellKnownSid wrote a valid SID into buffer.
        OwnedSid::copy_from(buffer.as_mut_ptr().cast::<c_void>())
    }

    fn service_sid(text: &str) -> Result<OwnedSid, String> {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sid: PSID = ptr::null_mut();
        // SAFETY: wide is NUL-terminated and sid receives a LocalAlloc'd SID on success.
        if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 || sid.is_null() {
            return Err("cannot resolve service sid".to_owned());
        }
        struct LocalSid(PSID);

        impl Drop for LocalSid {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: ConvertStringSidToSidW allocates the SID with LocalAlloc.
                    unsafe {
                        LocalFree(self.0);
                    }
                }
            }
        }

        let sid = LocalSid(sid);
        OwnedSid::copy_from(sid.0)
    }

    struct TrustedSids {
        current: OwnedSid,
        system: OwnedSid,
        admins: OwnedSid,
        trusted_installer: OwnedSid,
    }

    fn process_sids() -> Result<&'static TrustedSids, String> {
        static SIDS: OnceLock<Result<TrustedSids, String>> = OnceLock::new();
        SIDS.get_or_init(|| {
            Ok(TrustedSids {
                current: current_user_sid()?,
                system: well_known_sid(WinLocalSystemSid)?,
                admins: well_known_sid(WinBuiltinAdministratorsSid)?,
                trusted_installer: service_sid(TRUSTED_INSTALLER_SID)?,
            })
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    fn ace_sid_and_mask(ace: *const c_void) -> Result<Option<(PSID, u32)>, String> {
        // SAFETY: GetAce returned a pointer to a complete ACE inside the ACL.
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        let ace_type = header.AceType;
        if ace_type == ACCESS_DENIED_ACE_TYPE || ace_type == ACCESS_DENIED_OBJECT_ACE_TYPE {
            return Ok(None);
        }
        let is_standard_allow =
            ace_type == ACCESS_ALLOWED_ACE_TYPE || ace_type == ACCESS_ALLOWED_CALLBACK_ACE_TYPE;
        let is_object_allow = ace_type == ACCESS_ALLOWED_OBJECT_ACE_TYPE
            || ace_type == ACCESS_ALLOWED_CALLBACK_OBJECT_ACE_TYPE;
        if !is_standard_allow && !is_object_allow {
            // Audit and unknown ACE types grant no access; skip them.
            return Ok(None);
        }
        let ace_size = usize::from(header.AceSize);
        if ace_size < size_of::<ACCESS_ALLOWED_ACE>() {
            return Err("malformed dacl entry".to_owned());
        }
        // SAFETY: ace_size covers the fixed header and access mask.
        let mask = unsafe { ptr::read_unaligned(ace.cast::<u8>().add(4).cast::<u32>()) };
        let sid_offset = if is_standard_allow {
            8
        } else {
            // Object ACEs add flags and optional GUIDs before the trustee SID.
            // SAFETY: ace_size covers the flags field at offset 8.
            let flags = unsafe { ptr::read_unaligned(ace.cast::<u8>().add(8).cast::<u32>()) };
            let mut offset = 12;
            if flags & 1 != 0 {
                offset += 16;
            }
            if flags & 2 != 0 {
                offset += 16;
            }
            offset
        };
        if sid_offset >= ace_size || ace_size - sid_offset < 8 {
            return Err("malformed dacl entry".to_owned());
        }
        let sid_bytes = ace.cast::<u8>();
        // SAFETY: sid_offset is inside the ACE and the SID header fits.
        let sub_authority_count = unsafe { *sid_bytes.add(sid_offset + 1) } as usize;
        if ace_size - sid_offset < 8 + sub_authority_count * 4 {
            return Err("malformed dacl entry".to_owned());
        }
        // SAFETY: sid_offset is inside the ACE allocation.
        let sid = unsafe { sid_bytes.add(sid_offset).cast_mut().cast::<c_void>() };
        Ok(Some((sid, mask)))
    }

    pub(super) fn validate_dacl(handle: HANDLE) -> Result<(), String> {
        let mut owner: PSID = ptr::null_mut();
        let mut dacl: *mut ACL = ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: handle is an open file handle and every out pointer is valid.
        let result = unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if result != ERROR_SUCCESS {
            return Err("cannot read file security descriptor".to_owned());
        }
        let descriptor = LocalDescriptor(descriptor);
        let mut present = 0_i32;
        let mut checked_dacl: *mut ACL = ptr::null_mut();
        let mut defaulted = 0_i32;
        // SAFETY: descriptor stays alive until the end of this function.
        if unsafe {
            GetSecurityDescriptorDacl(
                descriptor.0,
                &mut present,
                &mut checked_dacl,
                &mut defaulted,
            )
        } == 0
            || present == 0
            || checked_dacl.is_null()
        {
            return Err("missing file dacl".to_owned());
        }
        if owner.is_null() {
            return Err("missing file owner".to_owned());
        }
        let owner = OwnedSid::copy_from(owner)?;
        let sids = process_sids()?;
        let trusted_owners = [
            &sids.current,
            &sids.system,
            &sids.admins,
            &sids.trusted_installer,
        ];
        // SAFETY: every SID is a valid owned copy alive for this comparison.
        if !trusted_owners
            .iter()
            .any(|trusted| unsafe { EqualSid(owner.as_ptr(), trusted.as_ptr()) } != 0)
        {
            return Err("untrusted file owner".to_owned());
        }
        let mut info = ACL_SIZE_INFORMATION::default();
        // SAFETY: checked_dacl is a valid ACL and info has the matching layout.
        if unsafe {
            GetAclInformation(
                checked_dacl,
                (&mut info as *mut ACL_SIZE_INFORMATION).cast::<c_void>(),
                size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        } == 0
        {
            return Err("cannot read file dacl".to_owned());
        }
        let trusted_sids = [
            &owner,
            &sids.current,
            &sids.system,
            &sids.admins,
            &sids.trusted_installer,
        ];
        for index in 0..info.AceCount {
            let mut ace: *mut c_void = ptr::null_mut();
            // SAFETY: index is below AceCount and ace receives an ACL entry pointer.
            if unsafe { GetAce(checked_dacl, index, &mut ace) } == 0 || ace.is_null() {
                return Err("cannot read file dacl".to_owned());
            }
            let Some((sid, mask)) = ace_sid_and_mask(ace)? else {
                continue;
            };
            if mask & WRITE_ACCESS_MASK == 0 {
                continue;
            }
            // SAFETY: sid points inside the ACE and trusted SIDs stay alive.
            let trustee_trusted = trusted_sids
                .iter()
                .any(|trusted| unsafe { EqualSid(sid, trusted.as_ptr()) } != 0);
            if !trustee_trusted {
                return Err("untrusted writable dacl".to_owned());
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;

        #[test]
        fn trusted_installer_service_sid_round_trips() {
            let sid = service_sid(TRUSTED_INSTALLER_SID).expect("trusted installer sid");
            let mut text = ptr::null_mut();
            // SAFETY: sid is a valid SID and text receives a LocalAlloc'd string on success.
            if unsafe { ConvertSidToStringSidW(sid.as_ptr(), &mut text) } == 0 || text.is_null() {
                panic!("cannot format trusted installer sid");
            }
            // SAFETY: text is a NUL-terminated wide string allocated by the OS.
            let len = unsafe { (0..).take_while(|&index| *text.add(index) != 0).count() };
            // SAFETY: text holds len initialized u16 values before it is freed.
            let formatted =
                unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(text, len)) };
            // SAFETY: text was allocated by ConvertSidToStringSidW with LocalAlloc.
            unsafe {
                LocalFree(text.cast());
            }
            assert_eq!(formatted, TRUSTED_INSTALLER_SID);
        }
    }
}

impl VerifiedRuntime {
    /// Verifies an executable and returns sealed runtime metadata.
    ///
    /// # Errors
    ///
    /// Returns `INVALID_INPUT` for malformed or missing route bindings and
    /// `UNTRUSTED_FILE` when the path cannot be canonicalized or is not a trusted
    /// regular executable.
    pub fn verify(
        entry_id: String,
        bindings: Vec<ProfileBinding>,
        catalog: Option<CatalogBinding>,
        path: &Path,
    ) -> Result<Self, Refused> {
        let (bindings, catalog) = Self::prepare_verified_bindings(&entry_id, bindings, catalog)?;
        let uid = current_uid();
        let (canonical, file_id) = trusted_file_chain(path, uid).map_err(untrusted_refusal)?;
        Ok(Self::seal(entry_id, bindings, catalog, canonical, file_id))
    }

    /// Seals runtime metadata from evidence already checked by `trusted_file_chain`.
    pub(crate) fn from_trusted(
        entry_id: String,
        bindings: Vec<ProfileBinding>,
        catalog: Option<CatalogBinding>,
        canonical: PathBuf,
        file_id: FileId,
    ) -> Result<Self, Refused> {
        let (bindings, catalog) = Self::prepare_verified_bindings(&entry_id, bindings, catalog)?;
        Ok(Self::seal(entry_id, bindings, catalog, canonical, file_id))
    }

    fn seal(
        entry_id: String,
        bindings: Vec<VerifiedBinding>,
        catalog: Option<VerifiedCatalogBinding>,
        canonical: PathBuf,
        file_id: FileId,
    ) -> Self {
        Self {
            handle: RuntimeHandle::mint(),
            entry_id,
            canonical,
            file_id,
            client_info: None,
            bindings,
            catalog,
        }
    }

    /// Validates routes and converts manifest bindings into verified bindings.
    fn prepare_verified_bindings(
        entry_id: &str,
        bindings: Vec<ProfileBinding>,
        catalog: Option<CatalogBinding>,
    ) -> Result<(Vec<VerifiedBinding>, Option<VerifiedCatalogBinding>), Refused> {
        validate_routes(entry_id, &bindings, catalog.as_ref()).map_err(|error| Refused {
            code: Refusal::InvalidInput,
            message: error.to_string(),
            source: None,
            prompt_dispatched: false,
        })?;
        let bindings: Vec<VerifiedBinding> = bindings
            .into_iter()
            .map(|binding| VerifiedBinding {
                id: binding.id,
                profiles: binding.profiles,
                transport: binding.transport,
            })
            .collect();
        let catalog = catalog
            .map(|catalog| {
                let transport = bindings
                    .iter()
                    .find(|binding| binding.id == catalog.binding)
                    .map(|binding| binding.transport.clone())
                    .ok_or_else(|| Refused::from(Refusal::InvalidInput))?;
                Ok::<_, Refused>(VerifiedCatalogBinding {
                    binding: catalog.binding,
                    source: catalog.source,
                    transport,
                    recipes: catalog.recipes,
                })
            })
            .transpose()?;
        Ok((bindings, catalog))
    }

    /// Returns the first verified binding owning `profile`.
    #[must_use]
    pub fn binding_for_profile(&self, profile: SessionProfile) -> Option<&VerifiedBinding> {
        self.bindings
            .iter()
            .find(|binding| binding.profiles.contains(&profile))
    }

    /// Returns all verified bindings owning `profile` in manifest order.
    #[must_use]
    pub fn bindings_for_profile(&self, profile: SessionProfile) -> Vec<&VerifiedBinding> {
        self.bindings
            .iter()
            .filter(|binding| binding.profiles.contains(&profile))
            .collect()
    }

    /// Returns the first verified binding matching `profile`, optional `binding_id` and `transport`.
    #[must_use]
    pub fn binding_matching(
        &self,
        profile: SessionProfile,
        binding_id: Option<&str>,
        transport: &Transport,
    ) -> Option<&VerifiedBinding> {
        self.bindings.iter().find(|binding| {
            binding.profiles.contains(&profile)
                && binding_id.is_none_or(|id| binding.id == id)
                && crate::same_transport(&binding.transport, transport)
        })
    }

    /// Returns the verified host-level catalog binding, when declared.
    #[must_use]
    pub fn catalog_binding(&self) -> Option<&VerifiedCatalogBinding> {
        self.catalog.as_ref()
    }

    /// Attaches launch-only client identity before the runtime is issued.
    #[must_use]
    pub fn with_launch(mut self, client_info: Option<ClientInfo>) -> Self {
        self.client_info = client_info;
        self
    }
}

impl fmt::Debug for VerifiedRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VerifiedRuntime")
            .field("handle", &self.handle)
            .field("entry_id", &self.entry_id)
            .field("bindings", &self.bindings)
            .field("catalog", &self.catalog)
            .field("file_id", &self.file_id)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct RegistryState {
    runtimes: BTreeMap<String, Arc<VerifiedRuntime>>,
    host_auth: Option<HostAuthStates>,
}

pub(crate) type HostAuthStates = Arc<Mutex<HashMap<(RuntimeHandle, String), HostAuthStatus>>>;

/// Issues and resolves runtime handles; handles are opaque across the NSHM/JS
/// boundary, while Rust drivers resolve verified metadata from this registry.
#[derive(Default, Clone)]
#[non_exhaustive]
pub struct RuntimeRegistry(Arc<Mutex<RegistryState>>);

impl RuntimeRegistry {
    /// Creates an empty runtime registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a verified runtime under its issued handle.
    ///
    /// An identical already-registered runtime reuses its existing handle so
    /// long-lived registries do not grow on repeated discovery.
    pub fn issue(&self, runtime: VerifiedRuntime) -> RuntimeHandle {
        let mut state = self.0.lock().expect("runtime registry lock poisoned");
        for existing in state.runtimes.values() {
            if existing.entry_id == runtime.entry_id
                && existing.canonical == runtime.canonical
                && existing.file_id == runtime.file_id
                && existing.client_info == runtime.client_info
                && existing.bindings == runtime.bindings
                && existing.catalog == runtime.catalog
            {
                return existing.handle.clone();
            }
        }
        let handle = runtime.handle.clone();
        state
            .runtimes
            .insert(handle.as_str().to_owned(), Arc::new(runtime));
        handle
    }

    /// Resolves a handle, refusing tokens that were never issued or were invalidated.
    ///
    /// # Errors
    ///
    /// Returns `UNKNOWN_RUNTIME` when the handle is not registered.
    pub fn resolve(&self, handle: &RuntimeHandle) -> Result<Arc<VerifiedRuntime>, Refused> {
        self.0
            .lock()
            .expect("runtime registry lock poisoned")
            .runtimes
            .get(handle.as_str())
            .cloned()
            .ok_or_else(|| Refused::from(Refusal::UnknownRuntime))
    }

    /// Checks that the registered file still has its verified identity.
    ///
    /// # Errors
    ///
    /// Returns `UNKNOWN_RUNTIME` for an unknown handle or `UNTRUSTED_FILE` when the
    /// canonical path or file identity no longer matches verification.
    pub fn revalidate(&self, handle: &RuntimeHandle) -> Result<(), Refused> {
        let runtime = self.resolve(handle)?;
        let uid = current_uid();
        let (canonical, file_id) =
            trusted_file_chain(&runtime.canonical, uid).map_err(untrusted_refusal)?;
        if canonical != runtime.canonical || file_id != runtime.file_id {
            return Err(untrusted_refusal(TrustFailureReason::IdentityChanged));
        }
        Ok(())
    }

    /// Removes a handle and any host-auth state recorded for it.
    pub fn invalidate(&self, handle: &RuntimeHandle) {
        let mut state = self.0.lock().expect("runtime registry lock poisoned");
        state.runtimes.remove(handle.as_str());
        if let Some(host_auth) = &state.host_auth {
            host_auth
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .retain(|(runtime, _), _| runtime != handle);
        }
    }

    pub(crate) fn lookup(&self, token: &str) -> Option<RuntimeHandle> {
        let state = self.0.lock().expect("runtime registry lock poisoned");
        state
            .runtimes
            .contains_key(token)
            .then(|| RuntimeHandle(token.to_owned()))
    }

    pub(crate) fn attach_host_auth(&self, host_auth: HostAuthStates) {
        self.0
            .lock()
            .expect("runtime registry lock poisoned")
            .host_auth = Some(host_auth);
    }

    /// Returns the registered handles in token order.
    #[must_use]
    pub fn list(&self) -> Vec<RuntimeHandle> {
        self.0
            .lock()
            .expect("runtime registry lock poisoned")
            .runtimes
            .keys()
            .map(|token| RuntimeHandle(token.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {

    fn fixture_bin() -> std::path::PathBuf {
        if cfg!(windows) {
            std::path::PathBuf::from(r"C:\fixture\bin")
        } else {
            std::path::PathBuf::from("/fixture/bin")
        }
    }

    fn fixture_other() -> std::path::PathBuf {
        if cfg!(windows) {
            std::path::PathBuf::from(r"C:\fixture\other")
        } else {
            std::path::PathBuf::from("/fixture/other")
        }
    }

    fn fixture_bindings() -> Vec<super::ProfileBinding> {
        vec![super::ProfileBinding {
            id: "agentic".to_owned(),
            profiles: vec![super::SessionProfile::Agentic],
            transport: super::Transport::Rpc {
                protocol: "fixture".into(),
                args: vec![],
            },
        }]
    }

    #[cfg(unix)]
    #[test]
    fn registry_resolves_revalidates_and_invalidates_issued_handles() {
        use std::fs;

        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt as _;

        use super::{RuntimeRegistry, VerifiedRuntime};

        let directory = tempfile::tempdir().expect("create fixture directory");
        let executable = directory.path().join("fixture");
        fs::write(&executable, b"#!/bin/sh\n").expect("write fixture executable");
        #[cfg(unix)]
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .expect("mark fixture executable");
        let canonical = fs::canonicalize(&executable).expect("canonicalize fixture");
        let registry = RuntimeRegistry::new();
        let handle = registry.issue(
            VerifiedRuntime::verify("fixture".into(), fixture_bindings(), None, &executable)
                .expect("verify fixture"),
        );
        assert_eq!(
            registry
                .resolve(&handle)
                .expect("resolve issued handle")
                .file_id,
            super::FileId::observe(&canonical).expect("observe fixture")
        );
        assert_eq!(registry.list(), vec![handle.clone()]);
        assert!(std::ptr::eq(
            &*registry.resolve(&handle).expect("resolve issued handle"),
            &*registry.resolve(&handle).expect("resolve issued handle"),
        ));
        assert_eq!(
            registry
                .resolve(&handle)
                .expect("resolve issued handle")
                .canonical,
            canonical
        );
        registry
            .revalidate(&handle)
            .expect("unchanged fixture is trusted");
        fs::write(&executable, b"#!/bin/sh\n# changed\n").expect("replace fixture contents");
        assert_eq!(
            registry
                .revalidate(&handle)
                .expect_err("changed fixture")
                .code,
            super::Refusal::UntrustedFile
        );
        registry.invalidate(&handle);
        assert_eq!(
            registry
                .resolve(&handle)
                .expect_err("invalidated handle")
                .code,
            super::Refusal::UnknownRuntime
        );
    }

    #[test]
    fn registry_issue_reuses_identical_runtime_and_issues_new_when_any_field_differs() {
        use super::{
            CatalogBinding, CatalogSource, ClientInfo, FileId, RuntimeRegistry, Transport,
            VerifiedRuntime,
        };

        let bindings = || fixture_bindings();
        let base = || {
            VerifiedRuntime::from_trusted(
                "fixture".to_owned(),
                bindings(),
                None,
                fixture_bin(),
                FileId {
                    dev: 1,
                    ino: 2,
                    size: 3,
                    mtime_secs: 4,
                    mtime_nanos: 5,
                },
            )
            .expect("valid fixture runtime")
        };
        let registry = RuntimeRegistry::new();
        let first = registry.issue(base());
        let second = registry.issue(base());
        assert_eq!(first, second);
        assert_eq!(registry.list(), vec![first.clone()]);
        assert!(std::ptr::eq(
            &*registry.resolve(&first).expect("first handle"),
            &*registry.resolve(&second).expect("second handle"),
        ));

        let mut cases = Vec::new();
        let mut runtime = base();
        runtime.entry_id = "other".to_owned();
        cases.push(runtime);
        let mut runtime = base();
        runtime.canonical = fixture_other();
        cases.push(runtime);
        let mut runtime = base();
        runtime.file_id = FileId {
            dev: 1,
            ino: 2,
            size: 3,
            mtime_secs: 4,
            mtime_nanos: 6,
        };
        cases.push(runtime);
        let mut runtime = base();
        runtime.bindings[0].transport = Transport::Acp {
            args: vec!["--acp".to_owned()],
        };
        cases.push(runtime);
        let catalog_binding =
            CatalogBinding::new("agentic".to_owned(), CatalogSource::OmpRpcAvailableModels);
        let mut runtime = base();
        runtime.catalog = VerifiedRuntime::from_trusted(
            "fixture".to_owned(),
            bindings(),
            Some(catalog_binding),
            fixture_bin(),
            runtime.file_id,
        )
        .expect("valid catalog runtime")
        .catalog;
        cases.push(runtime);
        let launched = || {
            base().with_launch(Some(ClientInfo::new(
                "fixture-client".to_owned(),
                "0.0.0-fixture".to_owned(),
            )))
        };
        cases.push(launched());
        let mut distinct = Vec::new();
        for runtime in cases {
            let handle = registry.issue(runtime);
            assert_ne!(handle, first);
            assert!(!distinct.contains(&handle));
            distinct.push(handle);
        }
        let launched_handle = registry.issue(launched());
        assert!(distinct.contains(&launched_handle));
        assert_eq!(registry.list().len(), 1 + distinct.len());

        registry.invalidate(&first);
        assert_ne!(registry.issue(base()), first);
    }

    #[test]
    fn verify_refuses_missing_file() {
        use super::{Refusal, VerifiedRuntime};

        let directory = tempfile::tempdir().expect("create fixture directory");
        assert_eq!(
            VerifiedRuntime::verify(
                "fixture".into(),
                fixture_bindings(),
                None,
                &directory.path().join("absent"),
            )
            .expect_err("missing file")
            .code,
            Refusal::UntrustedFile
        );
    }

    #[cfg(not(any(unix, windows)))]
    #[test]
    fn verify_rejects_regular_files_where_trust_is_unsupported() {
        use std::fs;

        use super::{Refusal, VerifiedRuntime};

        let directory = tempfile::tempdir().expect("create fixture directory");
        let regular = directory.path().join("executable");
        fs::write(&regular, b"#!/bin/sh\n").expect("write fixture");
        assert_eq!(
            VerifiedRuntime::verify("fixture".into(), fixture_bindings(), None, &regular)
                .expect_err("regular file trust is unsupported")
                .code,
            Refusal::UntrustedFile
        );
    }

    #[cfg(unix)]
    #[test]
    fn shebang_parses_only_the_bounded_first_line() {
        use std::fs;

        use super::shebang_interpreter;

        let directory = tempfile::tempdir().expect("create fixture directory");
        let open = |body: &[u8]| {
            let path = directory.path().join(format!("script-{}", body.len()));
            fs::write(&path, body).expect("write script");
            fs::File::open(&path).expect("open script")
        };
        let mut file = open(b"#!/bin/sh\nexit 0\n");
        assert_eq!(
            shebang_interpreter(&mut file).expect("plain shebang"),
            Some(std::path::PathBuf::from("/bin/sh"))
        );
        let mut file = open(b"#!\t/usr/bin/env python\r\n");
        assert_eq!(
            shebang_interpreter(&mut file).expect("tab separator"),
            Some(std::path::PathBuf::from("/usr/bin/env"))
        );
        let mut file = open(b"#!/usr/bin/env\r\n");
        assert_eq!(
            shebang_interpreter(&mut file).expect("crlf shebang"),
            Some(std::path::PathBuf::from("/usr/bin/env"))
        );
        for (label, body) in [
            ("empty first line", b"#!\n/usr/bin/env\n".as_slice()),
            ("whitespace first line", b"#!   \n/bin/sh\n"),
            ("bare shebang", b"#!"),
            ("relative interpreter", b"#!bin/sh\n"),
            ("non-UTF8 first line", b"#!/bin/\xffsh\n"),
            ("overlong first line", b"#!/bin/sh # long\n"),
        ] {
            if label == "overlong first line" {
                let mut long = b"#!".to_vec();
                long.extend(std::iter::repeat_n(b'a', 4097));
                let mut file = open(&long);
                assert!(shebang_interpreter(&mut file).is_err(), "{label}");
                continue;
            }
            let mut file = open(body);
            assert!(
                shebang_interpreter(&mut file).is_err(),
                "{label} must be rejected"
            );
        }
        let mut file = open(b"#!/bin/sh\n\xff\xfe body\n");
        assert!(
            shebang_interpreter(&mut file).is_ok(),
            "non-UTF8 body after the first line is ignored"
        );
        let mut directory_file = fs::File::open(directory.path()).expect("open fixture directory");
        assert!(
            shebang_interpreter(&mut directory_file).is_err(),
            "read error must propagate"
        );
        let mut file = open(b"ex");
        assert_eq!(
            shebang_interpreter(&mut file)
                .expect("short file without shebang")
                .map(|path| path.to_string_lossy().into_owned()),
            None
        );
    }
}
