//! Cross-platform detached command construction.

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

/// How a child's standard streams are wired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StdioMode {
    /// Create a pipe the parent owns.
    Piped,
    /// Connect to the null device.
    Null,
}

/// The complete description of a child tree spawn. `env` entries override the
/// inherited caller environment unless an isolated spawn variant is used.
pub struct SpawnSpec<'a> {
    /// Absolute, already verified executable path.
    pub program: &'a Path,
    /// Command arguments.
    pub args: &'a [OsString],
    /// Working directory for the child.
    pub cwd: &'a Path,
    /// Environment entries applied on top of the inherited caller environment.
    pub env: &'a [(String, OsString)],
    /// Standard input wiring.
    pub stdin: StdioMode,
    /// Standard output wiring.
    pub stdout: StdioMode,
    /// Standard error wiring.
    pub stderr: StdioMode,
}

/// Windows creation flag that keeps a child from opening a console window.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Builds a command isolated from the caller's terminal and process group.
///
/// Unix: `setsid()` in `pre_exec`, so the tree has no controlling terminal and its
/// process group id equals the leader pid. The driver must keep the leader unreaped
/// until reclaim finishes so that id cannot be recycled while group signals are sent.
/// Windows: `CREATE_NO_WINDOW`. Other targets: the command is returned unchanged.
#[cfg(unix)]
pub fn detached_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    apply_detached_hygiene(&mut command);
    command
}

/// Applies session/console isolation to an already configured command.
pub fn apply_detached_hygiene(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        // SAFETY: `setsid` is async-signal-safe and only invokes one syscall in the child.
        unsafe {
            command.pre_exec(|| {
                rustix::process::setsid()
                    .map(|_| ())
                    .map_err(std::io::Error::from)
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
}

/// Builds a command isolated from the caller's terminal and process group.
#[cfg(windows)]
pub fn detached_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    apply_detached_hygiene(&mut command);
    command
}

/// Builds a command isolated from the caller's terminal and process group.
#[cfg(not(any(unix, windows)))]
pub fn detached_command(program: &Path) -> Command {
    Command::new(program)
}
