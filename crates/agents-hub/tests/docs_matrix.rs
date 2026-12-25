//! Documentation drift guard for the driver capability tables in
//! `docs/supported-harnesses.md`, checked against the real built-in drivers.

#![cfg(all(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]

use std::fs;
use std::path::PathBuf;

use agents_hub::{
    AcpDriver, CatalogSource, ClaudeDriver, CodexDriver, Driver, DshDriver, OmpRpcDriver,
    OmpStructuredShotDriver, PiRpcDriver, SessionProfile, Transport,
};

const ALL_CATALOG_SOURCES: [CatalogSource; 7] = [
    CatalogSource::CodexModelList,
    CatalogSource::OmpRpcAvailableModels,
    CatalogSource::KimiProviderList,
    CatalogSource::OpencodeModels,
    CatalogSource::PiRpcAvailableModels,
    CatalogSource::DshDumpConfig,
    CatalogSource::CliRecipe,
];

fn doc() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/supported-harnesses.md");
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

fn drivers() -> Vec<(&'static str, Box<dyn Driver>)> {
    vec![
        ("acp", Box::new(AcpDriver::new())),
        ("claude", Box::new(ClaudeDriver)),
        ("codex", Box::new(CodexDriver)),
        ("dsh", Box::new(DshDriver::new())),
        ("omp-rpc", Box::new(OmpRpcDriver::new())),
        (
            "omp-structured-shot",
            Box::new(OmpStructuredShotDriver::new()),
        ),
        ("pi-rpc", Box::new(PiRpcDriver::new())),
    ]
}

fn split_row(line: &str) -> Vec<String> {
    let row = line.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = row.strip_suffix('|').unwrap_or(row);
    row.split('|').map(|cell| cell.trim().to_owned()).collect()
}

fn table(document: &str, heading: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let lines: Vec<&str> = document.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.trim() == heading)
        .unwrap_or_else(|| panic!("missing section {heading:?}"));
    let mut index = start + 1;
    while index < lines.len() && !lines[index].trim().starts_with('|') {
        assert!(
            !lines[index].trim().starts_with("## "),
            "section {heading:?} has no table"
        );
        index += 1;
    }
    let mut table_lines = Vec::new();
    while index < lines.len() && lines[index].trim().starts_with('|') {
        table_lines.push(lines[index].trim());
        index += 1;
    }
    assert!(
        table_lines.len() >= 2,
        "section {heading:?} table is incomplete"
    );
    let headers = split_row(table_lines[0]);
    let separator = split_row(table_lines[1]);
    assert_eq!(
        separator.len(),
        headers.len(),
        "section {heading:?} has a malformed table separator"
    );
    assert!(
        separator.iter().all(|cell| {
            let trimmed = cell.strip_prefix(':').unwrap_or(cell);
            let trimmed = trimmed.strip_suffix(':').unwrap_or(trimmed);
            trimmed.len() >= 3 && trimmed.bytes().all(|byte| byte == b'-')
        }),
        "section {heading:?} has a malformed table separator"
    );
    let rows = table_lines[2..]
        .iter()
        .map(|line| split_row(line))
        .collect();
    (headers, rows)
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn yes_no_base<'a>(cell: &'a str, context: &str) -> &'a str {
    let base = cell.split_whitespace().next().unwrap_or("");
    assert!(
        matches!(base, "yes" | "no"),
        "{context}: expected yes/no with optional parenthetical, got {cell:?}"
    );
    let rest = cell[base.len()..].trim();
    if !rest.is_empty() {
        assert!(
            rest.starts_with('(') && rest.ends_with(')'),
            "{context}: malformed parenthetical in {cell:?}"
        );
    }
    base
}

fn transport_kind(transport: &Transport) -> &'static str {
    match transport {
        Transport::Acp { .. } => "acp",
        Transport::NativeSdk { .. } => "native_sdk",
        Transport::Rpc { .. } => "rpc",
        Transport::Headless { .. } => "headless",
        _ => "unknown",
    }
}

fn accepted_catalog_sources(driver: &dyn Driver) -> Vec<String> {
    ALL_CATALOG_SOURCES
        .iter()
        .filter(|source| driver.supports_catalog(**source))
        .map(|source| source.as_str().to_owned())
        .collect()
}

fn backticked(text: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            break;
        };
        values.push(after[..end].to_owned());
        rest = &after[end + 1..];
    }
    values
}

fn driver_feature_for_transport(transport: &serde_json::Value) -> Option<&'static str> {
    let object = transport.as_object()?;
    if object.contains_key("acp") {
        return Some("acp");
    }
    if let Some(native) = object.get("native_sdk") {
        return match native["sdk"].as_str()? {
            "claude" => Some("claude"),
            "codex" => Some("codex"),
            "dsh" => Some("dsh"),
            _ => None,
        };
    }
    if let Some(rpc) = object.get("rpc") {
        return match rpc["protocol"].as_str()? {
            "omp-rpc" => Some("omp-rpc"),
            "pi-rpc" => Some("pi-rpc"),
            _ => None,
        };
    }
    if let Some(headless) = object.get("headless") {
        return (headless["protocol"].as_str()? == "omp-headless").then_some("omp-structured-shot");
    }
    None
}

#[test]
fn capability_matrix_matches_driver_declarations() {
    let document = doc();
    let (headers, rows) = table(&document, "## Driver capability matrix");
    let expected_headers = [
        "Feature",
        "Transport",
        "streaming",
        "cancel",
        "permission_policy",
        "mcp_injection",
        "resume",
        "agentic",
        "pure_reasoning",
        "structured_shot",
        "listModels",
        "model_selection",
    ];
    assert_eq!(
        headers.iter().map(String::as_str).collect::<Vec<_>>(),
        expected_headers,
        "capability matrix headers"
    );
    let cases = drivers();
    assert_eq!(rows.len(), cases.len(), "capability matrix row count");
    for (row, (feature, driver)) in rows.iter().zip(&cases) {
        assert_eq!(row.len(), expected_headers.len(), "{feature} row cells");
        assert_eq!(row[0], format!("`{feature}`"), "{feature} Feature");
        assert_eq!(
            row[1],
            format!("`{}`", transport_kind(&driver.transport())),
            "{feature} Transport"
        );
        let declared = driver.declared();
        let caps = [
            declared.streaming,
            declared.cancel,
            declared.permission_policy,
            declared.mcp_injection,
            declared.resume,
        ];
        for (index, value) in caps.into_iter().enumerate() {
            let column = index + 2;
            let context = format!("{feature} {}", expected_headers[column]);
            assert_eq!(
                yes_no_base(&row[column], &context),
                yes_no(value),
                "{context}"
            );
        }
        let profiles = driver.supported_profiles();
        for (column, profile) in [
            (7, SessionProfile::Agentic),
            (8, SessionProfile::PureReasoning),
            (9, SessionProfile::StructuredShot),
        ] {
            let context = format!("{feature} {}", expected_headers[column]);
            assert_eq!(
                yes_no_base(&row[column], &context),
                yes_no(profiles.contains(&profile)),
                "{context}"
            );
        }
        if profiles.contains(&SessionProfile::Agentic) {
            assert!(
                declared.streaming && declared.cancel,
                "{feature} admits Agentic without streaming and cancel"
            );
        }
        if profiles.contains(&SessionProfile::PureReasoning) {
            assert!(
                driver.pure_reasoning_support().is_supported(),
                "{feature} admits PureReasoning without supported pure_reasoning_support"
            );
        }
        if profiles.contains(&SessionProfile::StructuredShot) {
            assert!(
                driver.structured_shot_support().is_supported(),
                "{feature} admits StructuredShot without supported structured_shot_support"
            );
        }
        let accepted = accepted_catalog_sources(&**driver);
        let context = format!("{feature} listModels");
        assert_eq!(
            yes_no_base(&row[10], &context),
            yes_no(!accepted.is_empty()),
            "{context}"
        );
        let context = format!("{feature} model_selection");
        assert_eq!(
            yes_no_base(&row[11], &context),
            yes_no(driver.supports_model_selection()),
            "{context}"
        );
    }
}

#[test]
fn support_levels_match_driver_support() {
    let document = doc();
    let (headers, rows) = table(&document, "### Driver capability support levels");
    let expected = [
        "Feature",
        "streaming",
        "cancel",
        "permission_policy",
        "mcp_injection",
        "resume",
    ];
    assert_eq!(
        headers.iter().map(String::as_str).collect::<Vec<_>>(),
        expected,
        "support-level headers"
    );
    let cases = drivers();
    assert_eq!(rows.len(), cases.len(), "support-level row count");
    for (row, (feature, driver)) in rows.iter().zip(&cases) {
        assert_eq!(row.len(), expected.len(), "{feature} support row cells");
        assert_eq!(row[0], format!("`{feature}`"), "{feature} Feature");
        let support = driver.support();
        let levels = [
            support.streaming,
            support.cancel,
            support.permission_policy,
            support.mcp_injection,
            support.resume,
        ];
        for (index, level) in levels.into_iter().enumerate() {
            assert_eq!(
                row[index + 1],
                level.as_str(),
                "{feature} {}",
                expected[index + 1]
            );
        }
    }
}

#[test]
fn profile_support_tables_match_drivers() {
    let document = doc();
    let cases = drivers();

    let (headers, rows) = table(&document, "### PureReasoning profile support");
    let expected = ["Feature", "zero_tool_seal", "destination_attestation"];
    assert_eq!(
        headers.iter().map(String::as_str).collect::<Vec<_>>(),
        expected,
        "PureReasoning headers"
    );
    assert_eq!(rows.len(), cases.len(), "PureReasoning row count");
    for (row, (feature, driver)) in rows.iter().zip(&cases) {
        assert_eq!(
            row.len(),
            expected.len(),
            "{feature} PureReasoning row cells"
        );
        assert_eq!(row[0], format!("`{feature}`"), "{feature} Feature");
        let support = driver.pure_reasoning_support();
        assert_eq!(
            row[1],
            support.zero_tool_seal.as_str(),
            "{feature} zero_tool_seal"
        );
        assert_eq!(
            row[2],
            support.destination_attestation.as_str(),
            "{feature} destination_attestation"
        );
    }

    let (headers, rows) = table(&document, "### StructuredShot profile support");
    let expected = ["Feature", "output_schema"];
    assert_eq!(
        headers.iter().map(String::as_str).collect::<Vec<_>>(),
        expected,
        "StructuredShot headers"
    );
    assert_eq!(rows.len(), cases.len(), "StructuredShot row count");
    for (row, (feature, driver)) in rows.iter().zip(&cases) {
        assert_eq!(
            row.len(),
            expected.len(),
            "{feature} StructuredShot row cells"
        );
        assert_eq!(row[0], format!("`{feature}`"), "{feature} Feature");
        assert_eq!(
            row[1],
            driver.structured_shot_support().output_schema.as_str(),
            "{feature} output_schema"
        );
    }
}

#[test]
fn catalog_and_model_provider_docs_match_drivers() {
    let document = doc();
    let cases = drivers();
    for (feature, driver) in &cases {
        let prefix = format!("- `{feature}` accepts ");
        let documented = document
            .lines()
            .find(|line| line.trim_start().starts_with(&prefix))
            .map(|line| {
                let rest = &line[line.find("accepts ").expect("accepts") + "accepts ".len()..];
                if rest.starts_with("none") {
                    Vec::new()
                } else {
                    backticked(rest)
                }
            });
        let accepted = accepted_catalog_sources(&**driver);
        match documented {
            Some(documented) => {
                assert_eq!(accepted, documented, "{feature} supports_catalog");
            }
            None => assert!(
                accepted.is_empty(),
                "{feature} has accepted catalog sources but no supports_catalog doc line"
            ),
        }
        assert!(
            !driver.supports_model_provider() || driver.supports_model_selection(),
            "{feature} supports_model_provider requires supports_model_selection"
        );
    }

    let marker = "supports_model_provider()";
    let start = document
        .find(marker)
        .unwrap_or_else(|| panic!("missing supports_model_provider doc list"));
    let after = &document[start + marker.len()..];
    let after = after.strip_prefix('`').unwrap_or(after).trim_start();
    let rest = after
        .strip_prefix('(')
        .expect("supports_model_provider list opening paren");
    let end = rest
        .find(')')
        .expect("supports_model_provider list terminator");
    let documented = backticked(&rest[..end]);
    let declared: Vec<String> = cases
        .iter()
        .filter(|(_, driver)| driver.supports_model_provider())
        .map(|(feature, _)| (*feature).to_owned())
        .collect();
    assert_eq!(documented, declared, "supports_model_provider list");
}

#[test]
fn manifest_catalog_sources_are_accepted_by_their_drivers() {
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../harnesses.json")).expect("harnesses.json parses");
    let cases = drivers();
    let entries = manifest["entries"].as_array().expect("manifest entries");
    for entry in entries {
        let Some(catalog) = entry.get("catalog").filter(|value| !value.is_null()) else {
            continue;
        };
        let id = entry["id"].as_str().expect("entry id");
        let binding_id = catalog["binding"].as_str().expect("catalog binding");
        let source = catalog["source"].as_str().expect("catalog source");
        if source == "cli_recipe" {
            continue;
        }
        let catalog_source = ALL_CATALOG_SOURCES
            .iter()
            .find(|candidate| candidate.as_str() == source)
            .unwrap_or_else(|| panic!("{id}: unknown catalog source {source:?}"));
        if catalog_source.is_cli() {
            continue;
        }
        let binding = entry["bindings"]
            .as_array()
            .expect("entry bindings")
            .iter()
            .find(|binding| binding["id"].as_str() == Some(binding_id))
            .unwrap_or_else(|| {
                panic!("{id}: catalog binding {binding_id:?} is not declared by the host")
            });
        let feature = driver_feature_for_transport(&binding["transport"])
            .unwrap_or_else(|| panic!("{id}: catalog binding transport has no built-in driver"));
        let (_, driver) = cases
            .iter()
            .find(|(candidate, _)| *candidate == feature)
            .unwrap_or_else(|| panic!("{id}: no driver for feature {feature}"));
        assert!(
            driver.supports_catalog(*catalog_source),
            "{id}: catalog source {source} is not accepted by {feature} supports_catalog"
        );
    }
}
