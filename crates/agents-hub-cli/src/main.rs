//! Standalone `agents-hub` CLI entry point.

mod approval;
mod args;
mod doctor;
mod error;
mod json;
mod run;

use std::process::ExitCode;

use args::Command;
use error::CliError;

#[tokio::main]
async fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    if let Err(error) = agents_hub::enable_child_subreaper() {
        eprintln!("warning: {}", error::refusal_line(&error));
    }
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {}", error.render());
            ExitCode::from(error.exit_code())
        }
    }
}

async fn run() -> Result<(), CliError> {
    let mut raw = Vec::new();
    for arg in std::env::args_os().skip(1) {
        let arg = arg
            .into_string()
            .map_err(|_| CliError::usage("argument is not valid UTF-8"))?;
        raw.push(arg);
    }
    match args::parse(raw)? {
        Command::Help => json::write_line(&args::help()),
        Command::Version => json::write_line(&format!("agents-hub {}", env!("CARGO_PKG_VERSION"))),
        Command::Doctor(doctor_args) => doctor::run(doctor_args).await,
        Command::Run(run_args) => run::run(run_args).await,
        Command::Serve => Err(CliError::usage("serve is not implemented yet")),
    }
}
