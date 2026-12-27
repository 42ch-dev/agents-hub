mod fixture_server;

#[cfg(feature = "real-binaries")]
use std::io::Write as _;
use std::time::Duration;

use agents_hub::DriverId;
use agents_hub_conformance::{CheckStatus, ConformanceConfig, FixtureKind, run};

#[cfg(feature = "real-binaries")]
#[derive(Default)]
struct RealArgs {
    entry: Option<String>,
    binding: Option<String>,
    tier: Option<agents_hub_conformance::ConformanceTier>,
    timeout_ms: Option<u64>,
    output: Option<std::path::PathBuf>,
    internal_root: Option<std::path::PathBuf>,
}

#[cfg(feature = "real-binaries")]
fn parse_real_args(args: &[String]) -> Option<RealArgs> {
    if !args.iter().any(|arg| arg == "--real") {
        return None;
    }
    let mut parsed = RealArgs::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--real" => {}
            "--entry" => {
                index += 1;
                parsed.entry = Some(args.get(index).cloned().unwrap_or_else(|| {
                    eprintln!("missing value for --entry");
                    std::process::exit(2);
                }));
            }
            "--binding" => {
                index += 1;
                parsed.binding = Some(args.get(index).cloned().unwrap_or_else(|| {
                    eprintln!("missing value for --binding");
                    std::process::exit(2);
                }));
            }
            "--tier" => {
                index += 1;
                parsed.tier = Some(match args.get(index).map(String::as_str) {
                    Some("tier1") => agents_hub_conformance::ConformanceTier::Tier1,
                    Some("tier2") => agents_hub_conformance::ConformanceTier::Tier2,
                    _ => {
                        eprintln!("invalid --tier: expected tier1 or tier2");
                        std::process::exit(2);
                    }
                });
            }
            "--timeout-ms" => {
                index += 1;
                parsed.timeout_ms = Some(
                    args.get(index)
                        .and_then(|value| value.parse().ok())
                        .unwrap_or_else(|| {
                            eprintln!("invalid --timeout-ms");
                            std::process::exit(2);
                        }),
                );
            }
            "--output" => {
                index += 1;
                parsed.output = Some(std::path::PathBuf::from(
                    args.get(index).cloned().unwrap_or_else(|| {
                        eprintln!("missing value for --output");
                        std::process::exit(2);
                    }),
                ));
            }
            "--internal-tier2-child" => {
                index += 1;
                parsed.internal_root = Some(std::path::PathBuf::from(
                    args.get(index).cloned().unwrap_or_else(|| {
                        eprintln!("missing value for --internal-tier2-child");
                        std::process::exit(2);
                    }),
                ));
            }
            "--help" | "-h" => {
                println!(
                    "usage: agents-hub-conformance --real --entry ID [--binding ID] [--tier tier1|tier2] [--timeout-ms N] [--output FILE]"
                );
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown real argument: {other}");
                std::process::exit(2);
            }
        }
        index += 1;
    }
    if parsed.entry.is_none() {
        eprintln!("missing value for --entry");
        eprintln!(
            "usage: agents-hub-conformance --real --entry ID [--binding ID] [--tier tier1|tier2] [--timeout-ms N] [--output FILE]"
        );
        std::process::exit(2);
    }
    Some(parsed)
}

#[cfg(feature = "real-binaries")]
fn run_real_cli(args: RealArgs) -> ! {
    #[cfg(feature = "tier2")]
    use agents_hub_conformance::run_real_tier2;
    use agents_hub_conformance::{RealConformanceRequest, run_real};
    let RealArgs {
        entry,
        binding,
        tier,
        timeout_ms,
        output,
        internal_root,
    } = args;
    let request = RealConformanceRequest {
        entry: entry.expect("--entry is required for --real"),
        binding,
        tier: tier.unwrap_or(agents_hub_conformance::ConformanceTier::Tier1),
        timeout: Duration::from_millis(timeout_ms.unwrap_or(30_000)),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let report = if request.tier == agents_hub_conformance::ConformanceTier::Tier2 {
        #[cfg(feature = "tier2")]
        {
            if let Some(private_root) = internal_root {
                runtime.block_on(agents_hub_conformance::run_real_tier2_internal(
                    request,
                    private_root,
                ))
            } else {
                runtime.block_on(run_real_tier2(request))
            }
        }
        #[cfg(not(feature = "tier2"))]
        {
            let _ = internal_root;
            runtime.block_on(run_real(request))
        }
    } else {
        runtime.block_on(run_real(request))
    };
    let failed = report.status.is_failure();
    let json = serde_json::to_string(&report).expect("serialize real report");
    if let Some(path) = output {
        let mut file = std::fs::File::create(path).expect("create report output");
        writeln!(file, "{json}").expect("write report output");
    } else {
        println!("{json}");
    }
    if failed {
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn parse_fixture(value: &str) -> FixtureKind {
    match value.trim().to_ascii_lowercase().as_str() {
        "acp" => FixtureKind::Acp,
        "codex" => FixtureKind::Codex,
        "claude" => FixtureKind::Claude,
        "dsh" => FixtureKind::Dsh,
        "omp-rpc" | "omp_rpc" | "omprpc" => FixtureKind::OmpRpc,
        "pi-rpc" | "pi_rpc" | "pirpc" => FixtureKind::PiRpc,
        "omp-structured-shot" | "omp_structured_shot" | "ompstructuredshot" => {
            FixtureKind::OmpStructuredShot
        }
        other => {
            eprintln!("unknown fixture: {other}");
            std::process::exit(2);
        }
    }
}

fn parse_driver(value: &str) -> DriverId {
    match value.trim().to_ascii_lowercase().as_str() {
        "acp" => DriverId::Acp,
        "claude" => DriverId::Claude,
        "codex" => DriverId::Codex,
        "dsh" => DriverId::Dsh,
        "omp-rpc" | "omp_rpc" | "omprpc" => DriverId::OmpRpc,
        "omp-structured-shot" | "omp_structured_shot" | "ompstructuredshot" => {
            DriverId::OmpStructuredShot
        }
        "pi-rpc" | "pi_rpc" | "pirpc" => DriverId::PiRpc,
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
                    "usage: agents-hub-conformance [--fixture acp|codex|claude|dsh|omp-rpc|pi-rpc|omp-structured-shot] [--driver acp|claude|codex|dsh|omp-rpc|omp-structured-shot|pi-rpc] [--stream-frames N] [--deadline-ms N]"
                );
                std::process::exit(0);
            }
            "--fixture" => {
                config.fixture = parse_fixture(&next(&mut index, flag));
                if !driver_explicit {
                    config.driver = match config.fixture {
                        FixtureKind::Claude => DriverId::Claude,
                        FixtureKind::Codex => DriverId::Codex,
                        FixtureKind::Dsh => DriverId::Dsh,
                        FixtureKind::OmpRpc => DriverId::OmpRpc,
                        FixtureKind::PiRpc => DriverId::PiRpc,
                        FixtureKind::OmpStructuredShot => DriverId::OmpStructuredShot,
                        FixtureKind::Acp => DriverId::Acp,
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
    #[cfg(feature = "real-binaries")]
    if let Some(real) = parse_real_args(&args) {
        run_real_cli(real);
    }
    if let Some(position) = args.iter().position(|arg| arg == "--internal-fixture") {
        fixture_server::run(&args[position + 1..]);
        return;
    }
    // Public DSH and omp-rpc drivers launch the verified fixture binary with
    // their own protocol arguments; serve the matching deterministic fixture.
    if args.first().map(String::as_str) == Some("acp") {
        fixture_server::run(&["acp".to_owned()]);
        return;
    }
    if args.windows(2).any(|pair| pair == ["--profile", "sdk"]) {
        if args.iter().any(|arg| arg == "--dump-config") {
            fixture_server::run(&["dsh".to_owned(), "--dump-config".to_owned()]);
        } else {
            fixture_server::run(&["dsh".to_owned()]);
        }
        return;
    }
    if args
        .windows(2)
        .any(|pair| pair == ["--output-format", "stream-json"])
        && args.iter().any(|arg| arg == "--print")
    {
        fixture_server::run(&["claude".to_owned()]);
        return;
    }
    if args.windows(2).any(|pair| pair == ["--mode", "rpc"]) {
        if args.iter().any(|arg| arg == "--no-tools") {
            let mut fixture_args = Vec::with_capacity(args.len() + 1);
            fixture_args.push("omp-rpc".to_owned());
            fixture_args.extend(args);
            fixture_server::run(&fixture_args);
        } else {
            fixture_server::run(&["pi-rpc".to_owned()]);
        }
        return;
    }
    if args.windows(2).any(|pair| pair == ["--mode", "json"])
        || args.iter().any(|arg| arg == "--output-schema")
    {
        let mut fixture_args = Vec::with_capacity(args.len() + 1);
        fixture_args.push("omp-structured-shot".to_owned());
        fixture_args.extend(args);
        fixture_server::run(&fixture_args);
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
