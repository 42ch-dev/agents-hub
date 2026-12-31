use std::process::{Command, Output};

use serde_json::Value;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_agents-hub")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("agents-hub binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn harnesses_json_prints_manifest_catalog() {
    let output = run(&["harnesses", "--json"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let entries: Value = serde_json::from_str(&stdout(&output)).expect("valid JSON");
    let entries = entries.as_array().expect("array");
    assert_eq!(entries.len(), 26);
    assert_eq!(entries[0]["id"], "claude");
    assert_eq!(entries[2]["id"], "dsh");
    assert_eq!(entries[25]["id"], "prime-agent");

    let dsh = &entries[2];
    assert_eq!(dsh["display_name"], "DeepSeek Harness");
    assert_eq!(dsh["short_name"], "DSH");
    assert_eq!(dsh["vendor"], "DeepSeek");
    assert_eq!(dsh["icon_kind"], "official");
    assert_eq!(dsh["has_official_icon"], true);
    assert_eq!(dsh["transports"], serde_json::json!(["native_sdk", "acp"]));
    assert!(dsh.get("icon").is_none());

    let text = stdout(&output);
    assert!(!text.contains("\"svg\""));
    assert!(!text.contains("<svg"));
}

#[test]
fn harnesses_agent_filter_resolves_alias_case_insensitively() {
    let output = run(&["harnesses", "--json", "--agent", "DSH"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let entries: Value = serde_json::from_str(&stdout(&output)).expect("valid JSON");
    let entries = entries.as_array().expect("array");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["id"], "dsh");

    let output = run(&["harnesses", "--json", "--agent", "OH-MY-PI"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let entries: Value = serde_json::from_str(&stdout(&output)).expect("valid JSON");
    assert_eq!(entries[0]["id"], "omp");
}

#[test]
fn harnesses_include_icons_adds_icon_structure() {
    let output = run(&["harnesses", "--json", "--include-icons"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let entries: Value = serde_json::from_str(&stdout(&output)).expect("valid JSON");
    let entries = entries.as_array().expect("array");
    assert_eq!(entries.len(), 26);
    for entry in entries {
        assert!(entry.get("icon").is_some(), "icon for {:?}", entry["id"]);
    }

    let dsh = &entries[2]["icon"];
    assert_eq!(dsh["kind"], "official");
    assert_eq!(dsh["view_box"], "0 0 24 24");
    assert_eq!(dsh["paths"][0]["fill_rule"], "evenodd");
    assert!(dsh["svg"].as_str().expect("svg string").starts_with("<svg"));

    let entries_by_id: std::collections::HashMap<&str, &Value> = entries
        .iter()
        .map(|entry| (entry["id"].as_str().expect("id"), entry))
        .collect();
    let hermes = &entries_by_id["hermes"]["icon"];
    assert_eq!(hermes["paths"].as_array().expect("paths").len(), 3);
    let omp = &entries_by_id["omp"]["icon"];
    assert_eq!(omp["paths"][0]["fill_rule"], "nonzero");

    let prime = &entries_by_id["prime-agent"]["icon"];
    assert_eq!(prime["kind"], "fallback");
    assert_eq!(prime["initials"], "PA");
    assert_eq!(prime["paths"].as_array().expect("paths").len(), 0);
    assert_eq!(prime["view_box"], "0 0 24 24");
}

#[test]
fn harnesses_unknown_agent_is_a_usage_error() {
    let output = run(&["harnesses", "--agent", "missing-agent"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stdout(&output).is_empty());
    let error = stderr(&output);
    assert!(error.contains("error: usage error:"), "{error}");
    assert!(error.contains("unknown agent"), "{error}");
    assert!(!error.contains("missing-agent"), "{error}");
}

#[test]
fn harnesses_human_table_has_expected_columns_and_rows() {
    let output = run(&["harnesses"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 27);
    let header = lines[0];
    for column in [
        "ID",
        "DISPLAY NAME",
        "SHORT NAME",
        "VENDOR",
        "ICON KIND",
        "TRANSPORTS",
    ] {
        assert!(header.contains(column), "header {header:?} lacks {column}");
    }
    let dsh_row = lines
        .iter()
        .find(|line| line.split_whitespace().next() == Some("dsh"))
        .expect("dsh row");
    let fields: Vec<&str> = dsh_row.split_whitespace().collect();
    assert_eq!(fields[0], "dsh");
    assert_eq!(fields[1..3], ["DeepSeek", "Harness"]);
    assert!(dsh_row.contains("official"));
    assert!(dsh_row.contains("native_sdk,acp"));

    let prime_row = lines
        .iter()
        .find(|line| line.split_whitespace().next() == Some("prime-agent"))
        .expect("prime-agent row");
    assert!(prime_row.contains("fallback"));
}

#[test]
fn doctor_json_stays_free_of_brand_payloads() {
    let output = run(&["doctor", "--json"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    let _: Value = serde_json::from_str(&text).expect("doctor JSON parses");
    for needle in [
        "\"svg\"",
        "\"paths\"",
        "\"view_box\"",
        "\"icon_kind\"",
        "data:image",
        "<path",
        "<svg",
    ] {
        assert!(!text.contains(needle), "doctor JSON leaked {needle}");
    }
    // Measured baseline before brand integration (463bacbc) and after (1631212): 107190 bytes.
    // Guard stays within the +5% hot-path budget (107190 * 1.05 = 112549.5).
    assert!(
        text.len() <= 112_550,
        "unexpected doctor JSON growth: {}",
        text.len()
    );
}
