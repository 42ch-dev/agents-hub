//! Cross-platform detached command construction.

#[cfg(any(windows, test))]
use std::ffi::OsStr;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

#[cfg(any(windows, test))]
use crate::refusal::{FailureStage, Refusal, Refused};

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

#[cfg(any(windows, test))]
fn is_batch_program(program: &Path) -> bool {
    let lossy = program.to_string_lossy();
    // Windows resolution strips trailing dots/spaces, so `tool.cmd.` still launches tool.cmd.
    let trimmed = lossy.trim_end_matches(['.', ' ']);
    Path::new(trimmed)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        })
}

/// Rejects `.cmd`/`.bat` programs whose argv contains `cmd.exe` metacharacters or quoting hazards.
///
/// The refusal never echoes the offending argument so diagnostics stay secret-free.
#[cfg(any(windows, test))]
pub(crate) fn validate_batch_argv<I, S>(program: &Path, args: I) -> Result<(), Refused>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    if !is_batch_program(program) {
        return Ok(());
    }
    let unsafe_argument = args.into_iter().any(|argument| {
        argument.as_ref().to_string_lossy().chars().any(|ch| {
            matches!(
                ch,
                '&' | '|' | '<' | '>' | '^' | '%' | '!' | '"' | '\r' | '\n'
            )
        })
    });
    if unsafe_argument {
        return Err(Refused::new(
            Refusal::InvalidInput,
            "batch-file arguments must not contain cmd.exe metacharacters or quoting hazards",
        )
        .with_stage(FailureStage::Spawn));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn batch_programs_accept_simple_arguments() {
        for program in ["tool.cmd", "tool.bat", "TOOL.CMD"] {
            assert!(
                validate_batch_argv(Path::new(program), args(&["--mode", "acp", "a=b", "/c"]))
                    .is_ok(),
                "{program}"
            );
            assert!(
                validate_batch_argv(Path::new(program), args(&[])).is_ok(),
                "{program}"
            );
        }
    }

    #[test]
    fn batch_programs_reject_cmd_metacharacters_without_echoing_argv() {
        for hazard in [
            "a&b", "a|b", "a<b", "a>b", "a^b", "%PATH%", "!x!", "a\"b", "line\r", "line\n",
        ] {
            let error = validate_batch_argv(Path::new("tool.cmd"), args(&["--mode", hazard]))
                .expect_err(hazard);
            assert_eq!(error.code, Refusal::InvalidInput, "{hazard}");
            assert!(!error.message.contains(hazard), "{hazard}");
            assert!(!error.message.contains("PATH"), "{hazard}");
        }
    }

    #[test]
    fn batch_programs_ignore_trailing_dots_and_spaces() {
        for program in [
            "claude.cmd.",
            "claude.cmd ",
            "claude.BAT.",
            "dir/claude.cmd. ",
        ] {
            assert!(is_batch_program(Path::new(program)), "{program}");
        }
        for program in ["claude.exe.", "tool", "tool "] {
            assert!(!is_batch_program(Path::new(program)), "{program}");
        }
    }

    #[test]
    fn executable_programs_are_not_restricted() {
        let argv = args(&["a&b", "a|b", "%PATH%", "\"quoted\"", "line\n"]);
        assert!(validate_batch_argv(Path::new("tool.exe"), &argv).is_ok());
        assert!(validate_batch_argv(Path::new("tool"), &argv).is_ok());
    }
}
