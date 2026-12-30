//! Hand-rolled command-line argument parser (no clap).

use std::path::PathBuf;

use crate::error::CliError;

/// Parsed `doctor` options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DoctorArgs {
    /// Print the sanitized `DoctorReport` as JSON.
    pub json: bool,
    /// Run a prompt-free handshake probe for verified runtimes.
    pub probe: bool,
    /// Restrict the report to one entry id, alias or command.
    pub agent: Option<String>,
    /// Discover runtimes through the user's login shell.
    pub login_shell: bool,
    /// Explicit directories prepended to the discovery search path.
    pub extra_dirs: Vec<PathBuf>,
}

/// Parsed top-level command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Run the `doctor` subcommand.
    Doctor(DoctorArgs),
    /// Recognized `run` subcommand, implemented in a later task.
    Run,
    /// Recognized `serve` subcommand, implemented in a later task.
    Serve,
    /// Print usage text.
    Help,
    /// Print the binary name and package version.
    Version,
}

/// Parses arguments excluding the program name.
pub fn parse<I>(args: I) -> Result<Command, CliError>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let Some(first) = iter.next() else {
        return Err(CliError::usage("missing subcommand; use --help for usage"));
    };
    match first.as_str() {
        "--help" | "-h" => Ok(Command::Help),
        "--version" | "-V" => Ok(Command::Version),
        "doctor" => parse_doctor(iter.collect()),
        "run" => Ok(Command::Run),
        "serve" => Ok(Command::Serve),
        _ => Err(CliError::usage("unknown subcommand; use --help for usage")),
    }
}

fn parse_doctor(args: Vec<String>) -> Result<Command, CliError> {
    let mut parsed = DoctorArgs::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--json" => parsed.json = true,
            "--probe" => parsed.probe = true,
            "--login-shell" => parsed.login_shell = true,
            "--agent" => parsed.agent = Some(next_value(&mut iter, "--agent")?),
            "--extra-dir" => parsed
                .extra_dirs
                .push(PathBuf::from(next_value(&mut iter, "--extra-dir")?)),
            _ => return Err(CliError::usage("unknown option for doctor")),
        }
    }
    Ok(Command::Doctor(parsed))
}

fn next_value(iter: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, CliError> {
    iter.next()
        .ok_or_else(|| CliError::usage(format!("missing value for {flag}")))
}

/// Static usage text printed by `--help`.
pub fn help() -> String {
    format!(
        "\
agents-hub {}

Usage:
  agents-hub doctor [--json] [--probe] [--agent <id>] [--login-shell] [--extra-dir <dir>]
  agents-hub run [options] <prompt>
  agents-hub serve
  agents-hub --help
  agents-hub --version

Commands:
  doctor  Diagnose installed harness runtimes without prompts or credentials
  run     Run one bounded turn against a harness runtime
  serve   Run the NDJSON JSON-RPC 2.0 daemon on stdio

Doctor options:
  --json             Print the sanitized DoctorReport as JSON
  --probe            Run a prompt-free handshake probe for verified runtimes
  --agent <id>       Restrict the report to one manifest entry, alias or command
  --login-shell      Discover runtimes through the user's login shell
  --extra-dir <dir>  Prepend an explicit directory to the discovery PATH (repeatable)",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    use super::{Command, DoctorArgs, parse};
    use std::path::PathBuf;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn parses_every_doctor_flag() {
        let parsed = parse(strings(&[
            "doctor",
            "--json",
            "--probe",
            "--login-shell",
            "--agent",
            "codex",
            "--extra-dir",
            "/one",
            "--extra-dir",
            "/two",
        ]))
        .expect("doctor flags parse");
        assert_eq!(
            parsed,
            Command::Doctor(DoctorArgs {
                json: true,
                probe: true,
                agent: Some("codex".to_owned()),
                login_shell: true,
                extra_dirs: vec![PathBuf::from("/one"), PathBuf::from("/two")],
            })
        );
    }

    #[test]
    fn recognizes_run_and_serve() {
        assert_eq!(parse(strings(&["run"])).expect("run parses"), Command::Run);
        assert_eq!(
            parse(strings(&["serve"])).expect("serve parses"),
            Command::Serve
        );
    }
}
