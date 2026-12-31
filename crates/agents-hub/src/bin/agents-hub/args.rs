//! Hand-rolled command-line argument parser (no clap).

use std::path::PathBuf;

use agents_hub::{PermissionMode, SessionProfile};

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

/// Parsed `harnesses` options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HarnessesArgs {
    /// Print the presentation catalog as JSON.
    pub json: bool,
    /// Restrict the output to one entry id, alias or command.
    pub agent: Option<String>,
    /// Attach the parsed icon structure to each JSON entry.
    pub include_icons: bool,
}

/// Parsed `run` options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunArgs {
    /// Select a verified runtime, or the id for `--acp`.
    pub agent: Option<String>,
    /// Register and run a custom ACP stdio program.
    pub acp: Option<String>,
    /// Arguments passed to the custom ACP program.
    pub acp_args: Vec<String>,
    /// Session profile admitted when the session opens.
    pub profile: SessionProfile,
    /// Static permission mode.
    pub permission: PermissionMode,
    /// Exact model id.
    pub model: Option<String>,
    /// Exact reasoning effort level.
    pub effort: Option<String>,
    /// Per-turn timeout in milliseconds.
    pub timeout_ms: Option<u64>,
    /// Emit NDJSON frame/outcome/reclaim events.
    pub json: bool,
    /// Working directory for the session.
    pub cwd: Option<PathBuf>,
    /// The single prompt positional.
    pub prompt: String,
}

impl Default for RunArgs {
    fn default() -> Self {
        Self {
            agent: None,
            acp: None,
            acp_args: Vec::new(),
            profile: SessionProfile::Agentic,
            permission: PermissionMode::DenyAll,
            model: None,
            effort: None,
            timeout_ms: None,
            json: false,
            cwd: None,
            prompt: String::new(),
        }
    }
}

/// Parsed top-level command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Run the `doctor` subcommand.
    Doctor(DoctorArgs),
    /// Run the `harnesses` subcommand.
    Harnesses(HarnessesArgs),
    /// Run the `run` subcommand.
    Run(RunArgs),
    /// Run the NDJSON JSON-RPC 2.0 `serve` subcommand.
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
        "harnesses" => parse_harnesses(iter.collect()),
        "run" => parse_run(iter.collect()),
        "serve" => {
            if iter.next().is_some() {
                return Err(CliError::usage("serve accepts no options"));
            }
            Ok(Command::Serve)
        }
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

fn parse_harnesses(args: Vec<String>) -> Result<Command, CliError> {
    let mut parsed = HarnessesArgs::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--json" => parsed.json = true,
            "--include-icons" => parsed.include_icons = true,
            "--agent" => {
                let value = next_non_empty(&mut iter, "--agent")?;
                set_once(&mut parsed.agent, value, "--agent")?;
            }
            _ => return Err(CliError::usage("unknown option for harnesses")),
        }
    }
    Ok(Command::Harnesses(parsed))
}

fn parse_run(args: Vec<String>) -> Result<Command, CliError> {
    let mut parsed = RunArgs::default();
    let mut profile: Option<SessionProfile> = None;
    let mut permission: Option<PermissionMode> = None;
    let mut prompt: Option<String> = None;
    let mut after_separator = false;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if !after_separator {
            match arg.as_str() {
                "--help" | "-h" => return Ok(Command::Help),
                "--" => {
                    after_separator = true;
                    continue;
                }
                "--json" => {
                    parsed.json = true;
                    continue;
                }
                "--acp-arg" => {
                    parsed.acp_args.push(next_value(&mut iter, "--acp-arg")?);
                    continue;
                }
                "--agent" => {
                    let value = next_non_empty(&mut iter, "--agent")?;
                    set_once(&mut parsed.agent, value, "--agent")?;
                    continue;
                }
                "--acp" => {
                    let value = next_non_empty(&mut iter, "--acp")?;
                    set_once(&mut parsed.acp, value, "--acp")?;
                    continue;
                }
                "--profile" => {
                    let value = next_non_empty(&mut iter, "--profile")?;
                    if value != "agentic" {
                        return Err(CliError::usage("run supports only --profile agentic"));
                    }
                    set_once(&mut profile, SessionProfile::Agentic, "--profile")?;
                    continue;
                }
                "--permission" => {
                    let value = next_non_empty(&mut iter, "--permission")?;
                    let parsed_permission = match value.as_str() {
                        "deny-all" => PermissionMode::DenyAll,
                        "default" => PermissionMode::Default,
                        "interactive" => PermissionMode::Interactive,
                        "allow-all" => PermissionMode::AllowAll,
                        _ => return Err(CliError::usage("invalid value for --permission")),
                    };
                    set_once(&mut permission, parsed_permission, "--permission")?;
                    continue;
                }
                "--model" => {
                    let value = next_non_empty(&mut iter, "--model")?;
                    set_once(&mut parsed.model, value, "--model")?;
                    continue;
                }
                "--effort" => {
                    let value = next_non_empty(&mut iter, "--effort")?;
                    set_once(&mut parsed.effort, value, "--effort")?;
                    continue;
                }
                "--timeout-ms" => {
                    let value = next_non_empty(&mut iter, "--timeout-ms")?;
                    let millis: u64 = value
                        .parse()
                        .map_err(|_| CliError::usage("invalid value for --timeout-ms"))?;
                    if millis == 0 {
                        return Err(CliError::usage("--timeout-ms must be positive"));
                    }
                    set_once(&mut parsed.timeout_ms, millis, "--timeout-ms")?;
                    continue;
                }
                "--cwd" => {
                    let value = next_non_empty(&mut iter, "--cwd")?;
                    set_once(&mut parsed.cwd, PathBuf::from(value), "--cwd")?;
                    continue;
                }
                _ if arg.starts_with('-') => {
                    return Err(CliError::usage("unknown option for run"));
                }
                _ => {}
            }
        }
        if prompt.is_some() {
            return Err(CliError::usage("run accepts exactly one prompt"));
        }
        prompt = Some(arg);
    }
    let Some(prompt) = prompt else {
        return Err(CliError::usage("missing prompt; use --help for usage"));
    };
    if prompt.trim().is_empty() {
        return Err(CliError::usage("prompt must not be empty"));
    }
    if !parsed.acp_args.is_empty() && parsed.acp.is_none() {
        return Err(CliError::usage("--acp-arg requires --acp"));
    }
    parsed.profile = profile.unwrap_or(SessionProfile::Agentic);
    parsed.permission = permission.unwrap_or(PermissionMode::DenyAll);
    parsed.prompt = prompt;
    Ok(Command::Run(parsed))
}

fn next_value(iter: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, CliError> {
    iter.next()
        .ok_or_else(|| CliError::usage(format!("missing value for {flag}")))
}

fn next_non_empty(iter: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, CliError> {
    let value = next_value(iter, flag)?;
    if value.trim().is_empty() {
        return Err(CliError::usage(format!("missing value for {flag}")));
    }
    Ok(value)
}

fn set_once<T>(slot: &mut Option<T>, value: T, flag: &str) -> Result<(), CliError> {
    if slot.is_some() {
        return Err(CliError::usage(format!("duplicate option {flag}")));
    }
    *slot = Some(value);
    Ok(())
}

/// Static usage text printed by `--help`.
pub fn help() -> String {
    format!(
        "\
agents-hub {}

Usage:
  agents-hub doctor [--json] [--probe] [--agent <id>] [--login-shell] [--extra-dir <dir>]
  agents-hub harnesses [--json] [--agent <id>] [--include-icons]
  agents-hub run [options] <prompt>
  agents-hub serve
  agents-hub --help
  agents-hub --version

Commands:
  doctor     Diagnose installed harness runtimes without prompts or credentials
  harnesses  List harness presentation metadata and icons
  run        Run one bounded turn against a harness runtime
  serve      Run the NDJSON JSON-RPC 2.0 daemon on stdio

Doctor options:
  --json             Print the sanitized DoctorReport as JSON
  --probe            Run a prompt-free handshake probe for verified runtimes
  --agent <id>       Restrict the report to one manifest entry, alias or command
  --login-shell      Discover runtimes through the user's login shell
  --extra-dir <dir>  Prepend an explicit directory to the discovery PATH (repeatable)

Harnesses options:
  --json             Print the presentation catalog as JSON
  --agent <id>       Restrict output to one manifest entry, alias or command
  --include-icons    Attach the parsed icon structure to each JSON entry

Run options:
  --agent <id>         Select a verified runtime, or the id for --acp (default: acp)
  --acp <program>      Register and run a custom ACP stdio program
  --acp-arg <arg>      Pass one argument to --acp (repeatable)
  --profile <profile>  Session profile: agentic (default)
  --permission <mode>  deny-all (default), default, interactive, allow-all
  --model <id>         Exact model id
  --effort <level>     Exact reasoning effort level
  --timeout-ms <ms>    Per-turn timeout in milliseconds
  --json               Emit NDJSON frame/outcome/reclaim events
  --cwd <dir>          Working directory for the session",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    use super::{Command, DoctorArgs, HarnessesArgs, RunArgs, parse};
    use agents_hub::{PermissionMode, SessionProfile};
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
    fn parses_every_run_flag() {
        let parsed = parse(strings(&[
            "run",
            "--json",
            "--agent",
            "mock-agent",
            "--acp",
            "mock-acp",
            "--acp-arg",
            "ok",
            "--acp-arg",
            "extra",
            "--profile",
            "agentic",
            "--permission",
            "interactive",
            "--model",
            "model-1",
            "--effort",
            "high",
            "--timeout-ms",
            "2500",
            "--cwd",
            "/tmp",
            "Reply with OK",
        ]))
        .expect("run flags parse");
        assert_eq!(
            parsed,
            Command::Run(RunArgs {
                agent: Some("mock-agent".to_owned()),
                acp: Some("mock-acp".to_owned()),
                acp_args: vec!["ok".to_owned(), "extra".to_owned()],
                profile: SessionProfile::Agentic,
                permission: PermissionMode::Interactive,
                model: Some("model-1".to_owned()),
                effort: Some("high".to_owned()),
                timeout_ms: Some(2500),
                json: true,
                cwd: Some(PathBuf::from("/tmp")),
                prompt: "Reply with OK".to_owned(),
            })
        );
    }

    #[test]
    fn defaults_run_to_agentic_deny_all() {
        assert_eq!(
            parse(strings(&["run", "hello"])).expect("run parses"),
            Command::Run(RunArgs {
                prompt: "hello".to_owned(),
                ..RunArgs::default()
            })
        );
    }

    #[test]
    fn rejects_invalid_run_arguments() {
        for args in [
            vec!["run"],
            vec!["run", "--bogus", "hello"],
            vec!["run", "--agent"],
            vec!["run", "--profile", "bogus", "hello"],
            vec!["run", "--profile", "pure_reasoning", "hello"],
            vec!["run", "--profile", "structured_shot", "hello"],
            vec!["run", "--permission", "bogus", "hello"],
            vec!["run", "--timeout-ms", "0", "hello"],
            vec!["run", "--timeout-ms", "nope", "hello"],
            vec!["run", "--acp-arg", "x", "hello"],
            vec!["run", "--cwd", "hello"],
            vec!["run", "one", "two"],
            vec!["run", "--agent", "a", "--agent", "b", "hello"],
            vec!["run", "--", "--help"],
        ] {
            let parsed = parse(strings(&args));
            if args == ["run", "--", "--help"] {
                assert!(parsed.is_ok(), "separator should make --help a prompt");
            } else {
                assert!(parsed.is_err(), "args should be rejected: {args:?}");
            }
        }
    }

    #[test]
    fn run_rejects_non_agentic_profiles_with_clear_usage_error() {
        for profile in ["pure_reasoning", "structured_shot", "bogus"] {
            let error = parse(strings(&["run", "--profile", profile, "hello"]))
                .expect_err("non-agentic profile must be rejected");
            assert_eq!(error.exit_code(), 2);
            assert_eq!(
                error.render(),
                "usage error: run supports only --profile agentic"
            );
        }
    }

    #[test]
    fn help_lists_only_agentic_run_profile() {
        let text = super::help();
        assert!(text.contains("--profile"), "{text}");
        assert!(text.contains("agentic"), "{text}");
        assert!(!text.contains("pure_reasoning"), "{text}");
        assert!(!text.contains("structured_shot"), "{text}");
    }

    #[test]
    fn parses_harnesses_flags() {
        assert_eq!(
            parse(strings(&[
                "harnesses",
                "--json",
                "--agent",
                "dsh",
                "--include-icons",
            ]))
            .expect("harnesses flags parse"),
            Command::Harnesses(HarnessesArgs {
                json: true,
                agent: Some("dsh".to_owned()),
                include_icons: true,
            })
        );
        assert!(parse(strings(&["harnesses", "--bogus"])).is_err());
        assert!(parse(strings(&["harnesses", "--agent"])).is_err());
        assert!(parse(strings(&["harnesses", "--agent", " "])).is_err());
        assert!(parse(strings(&["harnesses", "--agent", "a", "--agent", "b"])).is_err());
    }

    #[test]
    fn recognizes_serve_and_rejects_options() {
        assert_eq!(
            parse(strings(&["serve"])).expect("serve parses"),
            Command::Serve
        );
        assert!(parse(strings(&["serve", "--bogus"])).is_err());
    }
}
