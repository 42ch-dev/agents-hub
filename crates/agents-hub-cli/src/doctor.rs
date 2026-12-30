//! `doctor` subcommand: sanitized runtime diagnostics.

use agents_hub::{AgentsHub, DiscoveryOptions, DoctorEntry, DoctorOptions, DoctorReport};

use crate::args::DoctorArgs;
use crate::error::CliError;
use crate::json;

/// Runs diagnosis and prints either the human table or sanitized JSON.
pub async fn run(args: DoctorArgs) -> Result<(), CliError> {
    let discovery = DiscoveryOptions::new()
        .with_login_shell(args.login_shell)
        .with_extra_dirs(args.extra_dirs);
    let options = DoctorOptions::new()
        .with_probe(args.probe)
        .with_entry(args.agent)
        .with_discovery(discovery);
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
    let hub = AgentsHub::new().with_cwd(cwd);
    let report = hub.doctor(options).await?;
    if args.json {
        json::write_line(&json::to_json(&report)?)
    } else {
        json::write_line(&render_table(&report))
    }
}

fn render_table(report: &DoctorReport) -> String {
    const HEADERS: [&str; 5] = ["ENTRY", "STATUS", "TRUST REASON", "FIX HINT", "PROBE"];
    let mut rows: Vec<[String; 5]> = Vec::with_capacity(report.entries.len() + 1);
    rows.push(HEADERS.map(str::to_owned));
    for entry in &report.entries {
        rows.push([
            entry.entry.clone(),
            entry.status.as_str().to_owned(),
            entry
                .trust_failure_reason
                .map_or_else(|| "-".to_owned(), |reason| reason.as_str().to_owned()),
            entry.fix_hint.clone().unwrap_or_else(|| "-".to_owned()),
            probe_cell(entry),
        ]);
    }
    let mut widths = [0usize; 5];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut out = String::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        for (column, cell) in row.iter().enumerate() {
            out.push_str(cell);
            if column + 1 < row.len() {
                let pad = widths[column] - cell.chars().count() + 2;
                out.push_str(&" ".repeat(pad));
            }
        }
    }
    out
}

fn probe_cell(entry: &DoctorEntry) -> String {
    let Some(latency_ms) = entry.probe_latency_ms else {
        return "-".to_owned();
    };
    let host_auth = entry.probe_host_auth.unwrap_or(entry.host_auth);
    let mut cell = format!("host_auth={} latency={latency_ms}ms", host_auth.as_str());
    if let Some(stage) = entry.probe_failure_stage {
        cell.push_str(&format!(" stage={}", stage.as_str()));
    }
    cell
}
