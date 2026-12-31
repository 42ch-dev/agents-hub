//! Standalone `agents-hub` CLI entry point.

mod approval;
mod args;
mod doctor;
mod error;
#[cfg(feature = "brand-assets")]
mod harnesses;
mod json;
mod redact;
mod run;
mod serve;

use std::io::Write;

use args::Command;
use error::CliError;

fn main() {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => {
            eprintln!("error: failed to start runtime");
            std::process::exit(1);
        }
    };
    let code = runtime.block_on(cli());
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    // Exit explicitly so a pending blocking stdin read cannot stall runtime teardown.
    std::process::exit(code);
}

async fn cli() -> i32 {
    #[cfg(target_os = "linux")]
    if let Err(error) = agents_hub::enable_child_subreaper() {
        eprintln!("warning: {}", error::refusal_line(&error));
    }
    match run().await {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("error: {}", error.render());
            i32::from(error.exit_code())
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
        #[cfg(feature = "brand-assets")]
        Command::Harnesses(harnesses_args) => harnesses::run(harnesses_args),
        #[cfg(not(feature = "brand-assets"))]
        Command::Harnesses(_) => Err(CliError::usage(
            "harnesses requires the brand-assets feature",
        )),
        Command::Run(run_args) => run::run(run_args).await,
        Command::Serve => serve::run().await,
    }
}
