mod fixture_server;

use std::time::Duration;

use agents_hub_conformance::{CheckStatus, ConformanceConfig, FixtureKind, run};
use agents_hub_core::DriverId;

fn parse_fixture(value: &str) -> FixtureKind {
    match value.trim().to_ascii_lowercase().as_str() {
        "acp" => FixtureKind::Acp,
        "codex" => FixtureKind::Codex,
        "claude" => FixtureKind::Claude,
        "dsh" => FixtureKind::Dsh,
        "omp-rpc" | "omp_rpc" | "omprpc" => FixtureKind::OmpRpc,
        other => {
            eprintln!("unknown fixture: {other}");
            std::process::exit(2);
        }
    }
}

fn parse_driver(value: &str) -> DriverId {
    match value.trim().to_ascii_lowercase().as_str() {
        "acp" => DriverId::Acp,
        "codex" => DriverId::Codex,
        "dsh" => DriverId::Dsh,
        "omp-rpc" | "omp_rpc" | "omprpc" => DriverId::OmpRpc,
        other => {
            eprintln!("unknown driver: {other}");
            std::process::exit(2);
        }
    }
}

fn parse_args(args: &[String]) -> ConformanceConfig {
    let mut config = ConformanceConfig::default();
    let mut driver_explicit = false;
    let mut index = 0usize;
    while index < args.len() {
        let flag = args[index].as_str();
        let next = |index: &mut usize, flag: &str| -> String {
            *index += 1;
            args.get(*index).cloned().unwrap_or_else(|| {
                eprintln!("missing value for {flag}");
                std::process::exit(2);
            })
        };
        match flag {
            "--help" | "-h" => {
                println!(
                    "usage: agents-hub-conformance [--fixture acp|codex|claude|dsh|omp-rpc] [--driver acp|codex|dsh|omp-rpc] [--stream-frames N] [--deadline-ms N]"
                );
                std::process::exit(0);
            }
            "--fixture" => {
                config.fixture = parse_fixture(&next(&mut index, flag));
                if !driver_explicit {
                    config.driver = match config.fixture {
                        FixtureKind::Codex => DriverId::Codex,
                        FixtureKind::Dsh => DriverId::Dsh,
                        FixtureKind::OmpRpc => DriverId::OmpRpc,
                        _ => DriverId::Acp,
                    };
                }
            }
            "--driver" => {
                config.driver = parse_driver(&next(&mut index, flag));
                driver_explicit = true;
            }
            "--stream-frames" => {
                let value = next(&mut index, flag);
                config.stream_frames = value.parse().unwrap_or_else(|_| {
                    eprintln!("invalid --stream-frames: {value}");
                    std::process::exit(2);
                });
            }
            "--deadline-ms" => {
                let value = next(&mut index, flag);
                let millis: u64 = value.parse().unwrap_or_else(|_| {
                    eprintln!("invalid --deadline-ms: {value}");
                    std::process::exit(2);
                });
                config.deadline = Duration::from_millis(millis);
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
        index += 1;
    }
    config
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(position) = args.iter().position(|arg| arg == "--internal-fixture") {
        fixture_server::run(&args[position + 1..]);
        return;
    }
    // Public DSH and omp-rpc drivers launch the verified fixture binary with
    // their own protocol arguments; serve the matching deterministic fixture.
    if args.windows(2).any(|pair| pair == ["--profile", "sdk"]) {
        fixture_server::run(&["dsh".to_owned()]);
        return;
    }
    if args.windows(2).any(|pair| pair == ["--mode", "rpc"]) {
        fixture_server::run(&["omp-rpc".to_owned()]);
        return;
    }
    let config = parse_args(&args);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let report = runtime.block_on(run(config));
    if let Ok(json) = serde_json::to_string(&report) {
        println!("{json}");
    } else {
        eprintln!("failed to serialize conformance report");
        std::process::exit(2);
    }
    let failed = report
        .results
        .iter()
        .any(|result| matches!(result.status, CheckStatus::Fail { .. }));
    if failed {
        std::process::exit(1);
    }
}
