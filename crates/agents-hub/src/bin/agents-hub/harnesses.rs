//! `harnesses` subcommand: static presentation metadata and icon catalog.

use agents_hub::brand::{self, HarnessPresentation};
use serde_json::Value;

use crate::args::HarnessesArgs;
use crate::error::CliError;
use crate::json;

/// Prints the presentation table or JSON catalog.
pub fn run(args: HarnessesArgs) -> Result<(), CliError> {
    let selected: Vec<HarnessPresentation> = match args.agent.as_deref() {
        Some(agent) => vec![brand::get(agent).ok_or_else(|| CliError::usage("unknown agent"))?],
        None => brand::catalog(),
    };
    if args.json {
        let mut entries = Vec::with_capacity(selected.len());
        for presentation in &selected {
            let mut value = serde_json::to_value(presentation).map_err(|_| CliError::Output)?;
            if args.include_icons {
                let icon =
                    brand::icon_or_fallback(&presentation.id, Some(&presentation.display_name));
                if let Value::Object(map) = &mut value {
                    map.insert(
                        "icon".to_owned(),
                        serde_json::to_value(&icon).map_err(|_| CliError::Output)?,
                    );
                }
            }
            entries.push(value);
        }
        json::write_line(&json::to_json(&entries)?)
    } else {
        json::write_line(&render_table(&selected))
    }
}

fn render_table(entries: &[HarnessPresentation]) -> String {
    const HEADERS: [&str; 6] = [
        "ID",
        "DISPLAY NAME",
        "SHORT NAME",
        "VENDOR",
        "ICON KIND",
        "TRANSPORTS",
    ];
    let mut rows: Vec<[String; 6]> = Vec::with_capacity(entries.len() + 1);
    rows.push(HEADERS.map(str::to_owned));
    for entry in entries {
        rows.push([
            entry.id.clone(),
            entry.display_name.clone(),
            entry.short_name.clone(),
            entry.vendor.clone(),
            entry.icon_kind.as_str().to_owned(),
            entry.transports.join(","),
        ]);
    }
    let mut widths = [0usize; 6];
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
