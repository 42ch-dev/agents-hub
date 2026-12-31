use std::fs;
use std::path::PathBuf;

use serde_json::Value;

const HARNESS_COUNT: usize = 26;
const OFFICIAL_COUNT: usize = 25;
const ASSET_BUDGET_BYTES: usize = 50 * 1024;
const LOBE_ICONS_COMMIT: &str = "c71762f85b4eb965f369de91a1063cd5cebbd623";
const OH_MY_PI_COMMIT: &str = "cc0344ea0a28";
// Upstream paths for these two entries use a non-zero fill rule.
const NON_EVENODD: &[&str] = &["muse", "omp"];

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn asset_dir() -> PathBuf {
    crate_root().join("assets").join("harnesses")
}

fn harnesses_doc() -> Value {
    let raw = fs::read_to_string(crate_root().join("harnesses.json")).expect("read harnesses.json");
    serde_json::from_str(&raw).expect("parse harnesses.json")
}

fn built_in_ids() -> Vec<String> {
    harnesses_doc()["entries"]
        .as_array()
        .expect("harnesses.json entries")
        .iter()
        .map(|entry| entry["id"].as_str().expect("entry id").to_string())
        .collect()
}

fn provenance_doc() -> Value {
    let raw = fs::read_to_string(asset_dir().join("provenance.json"))
        .expect("read assets/harnesses/provenance.json");
    serde_json::from_str(&raw).expect("parse provenance.json")
}

fn provenance_entries() -> Vec<Value> {
    provenance_doc()["entries"]
        .as_array()
        .expect("provenance.json entries")
        .clone()
}

fn official_ids() -> Vec<String> {
    provenance_entries()
        .iter()
        .filter(|entry| entry["kind"].as_str() == Some("official"))
        .map(|entry| entry["id"].as_str().expect("provenance id").to_string())
        .collect()
}

fn is_hex_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn has_event_handler(svg: &str) -> bool {
    let lower = svg.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut cursor = 0;
    while let Some(offset) = lower[cursor..].find("on") {
        let start = cursor + offset;
        let boundary = start == 0 || bytes[start - 1].is_ascii_whitespace();
        let mut end = start + 2;
        while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
            end += 1;
        }
        let mut eq = end;
        while eq < bytes.len() && bytes[eq].is_ascii_whitespace() {
            eq += 1;
        }
        if boundary && end > start + 2 && bytes.get(eq) == Some(&b'=') {
            return true;
        }
        cursor = start + 2;
    }
    false
}

fn extract_path_data(svg: &str) -> Vec<&str> {
    let bytes = svg.as_bytes();
    let mut paths = Vec::new();
    let mut cursor = 0;
    while let Some(offset) = svg[cursor..].find("d=") {
        let pos = cursor + offset;
        let boundary = pos == 0 || bytes[pos - 1].is_ascii_whitespace();
        if !boundary {
            cursor = pos + 2;
            continue;
        }
        let quote_pos = pos + 2;
        let Some(&quote) = bytes.get(quote_pos) else {
            break;
        };
        if quote != b'"' && quote != b'\'' {
            cursor = pos + 2;
            continue;
        }
        let start = quote_pos + 1;
        let mut end = start;
        while end < bytes.len() && bytes[end] != quote {
            end += 1;
        }
        assert!(end < bytes.len(), "unterminated path data attribute");
        paths.push(&svg[start..end]);
        cursor = end + 1;
    }
    paths
}

fn args_per_group(command: u8) -> usize {
    match command {
        b'M' | b'm' | b'L' | b'l' | b'T' | b't' => 2,
        b'H' | b'h' | b'V' | b'v' => 1,
        b'C' | b'c' => 6,
        b'S' | b's' | b'Q' | b'q' => 4,
        b'A' | b'a' => 7,
        b'Z' | b'z' => 0,
        _ => unreachable!("validated command"),
    }
}

fn parse_number(bytes: &[u8], start: usize) -> Result<usize, String> {
    let len = bytes.len();
    let mut i = start;
    if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let int_start = i;
    while i < len && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let mut has_digits = i > int_start;
    if i < len && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < len && bytes[i].is_ascii_digit() {
            i += 1;
        }
        has_digits |= i > frac_start;
    }
    if !has_digits {
        return Err(format!("expected number at byte {start}"));
    }
    if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut j = i + 1;
        if j < len && (bytes[j] == b'+' || bytes[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < len && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j == exp_start {
            return Err(format!("malformed exponent at byte {i}"));
        }
        i = j;
    }
    Ok(i)
}

fn validate_path_data(data: &str) -> Result<(), String> {
    const VALID: &str = "MmLlHhVvCcSsQqTtAaZz";
    let bytes = data.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut command: Option<u8> = None;
    let mut arg_index = 0;
    let mut groups = 0;

    while i < len {
        while i < len && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= len {
            break;
        }
        let byte = bytes[i];
        if byte.is_ascii_alphabetic() {
            if !VALID.as_bytes().contains(&byte) {
                return Err(format!("invalid command '{}' at byte {i}", byte as char));
            }
            if let Some(previous) = command {
                if arg_index != 0 {
                    return Err(format!(
                        "command '{}' has an incomplete argument group",
                        previous as char
                    ));
                }
                if groups == 0 && args_per_group(previous) > 0 {
                    return Err(format!("command '{}' has no arguments", previous as char));
                }
            }
            command = Some(byte);
            arg_index = 0;
            groups = 0;
            if args_per_group(byte) == 0 {
                groups = 1;
            }
            i += 1;
            continue;
        }
        let current =
            command.ok_or_else(|| format!("path data starts with '{byte}' before a command"))?;
        if args_per_group(current) == 0 {
            return Err(format!("command '{}' takes no arguments", current as char));
        }
        let is_arc = current == b'A' || current == b'a';
        if is_arc && (arg_index == 3 || arg_index == 4) {
            if bytes[i] != b'0' && bytes[i] != b'1' {
                return Err(format!(
                    "arc flag must be 0 or 1 at byte {i}, found '{}'",
                    bytes[i] as char
                ));
            }
            i += 1;
        } else {
            i = parse_number(bytes, i)?;
        }
        arg_index += 1;
        if arg_index == args_per_group(current) {
            arg_index = 0;
            groups += 1;
        }
    }

    if let Some(current) = command {
        if arg_index != 0 {
            return Err(format!(
                "command '{}' ends with an incomplete argument group",
                current as char
            ));
        }
        if groups == 0 && args_per_group(current) > 0 {
            return Err(format!("command '{}' has no arguments", current as char));
        }
    } else {
        return Err("path data has no commands".to_string());
    }
    Ok(())
}

#[test]
fn provenance_matches_builtin_harnesses() {
    let ids = built_in_ids();
    assert_eq!(ids.len(), HARNESS_COUNT);

    let harnesses = harnesses_doc();
    let display_names: std::collections::HashMap<String, String> = harnesses["entries"]
        .as_array()
        .expect("harnesses.json entries")
        .iter()
        .map(|entry| {
            (
                entry["id"].as_str().expect("entry id").to_string(),
                entry["display_name"]
                    .as_str()
                    .expect("entry display_name")
                    .to_string(),
            )
        })
        .collect();

    let doc = provenance_doc();
    assert_eq!(doc["schema_version"].as_u64(), Some(1));
    let entries = doc["entries"].as_array().expect("provenance.json entries");
    assert_eq!(entries.len(), ids.len());

    let required_keys = [
        "id",
        "kind",
        "source",
        "license",
        "commit",
        "upstream_path",
        "display_name",
        "short_name",
        "vendor",
        "accent_light",
        "accent_dark",
        "initials",
    ];

    let mut official = 0;
    let mut fallback = 0;
    for (entry, expected_id) in entries.iter().zip(&ids) {
        assert_eq!(entry["id"].as_str(), Some(expected_id.as_str()));
        for key in required_keys {
            assert!(
                entry.get(key).is_some(),
                "missing '{key}' for {expected_id}"
            );
        }

        assert_eq!(
            entry["display_name"].as_str(),
            display_names.get(expected_id).map(String::as_str),
            "display_name mismatch for {expected_id}"
        );
        for key in ["short_name", "vendor"] {
            let value = entry[key].as_str().unwrap_or_default();
            assert!(!value.trim().is_empty(), "empty {key} for {expected_id}");
        }
        for key in ["accent_light", "accent_dark"] {
            let value = entry[key].as_str().unwrap_or_default();
            assert!(
                is_hex_color(value),
                "invalid {key} for {expected_id}: {value}"
            );
        }

        match entry["kind"].as_str() {
            Some("official") => {
                official += 1;
                assert_eq!(
                    entry["license"].as_str(),
                    Some("MIT"),
                    "license for {expected_id}"
                );
                let source = entry["source"].as_str().expect("official source");
                let commit = entry["commit"].as_str().expect("official commit");
                match source {
                    "lobehub/lobe-icons" => assert_eq!(commit, LOBE_ICONS_COMMIT),
                    "can1357/oh-my-pi" => assert_eq!(commit, OH_MY_PI_COMMIT),
                    other => panic!("unexpected provenance source for {expected_id}: {other}"),
                }
                let upstream_path = entry["upstream_path"].as_str().unwrap_or_default();
                assert!(
                    !upstream_path.trim().is_empty(),
                    "empty upstream_path for {expected_id}"
                );
                assert!(
                    entry["initials"].is_null(),
                    "official entry {expected_id} has initials"
                );
            }
            Some("fallback") => {
                fallback += 1;
                assert_eq!(expected_id, "prime-agent");
                for key in ["source", "license", "commit", "upstream_path"] {
                    assert!(
                        entry[key].is_null(),
                        "fallback {key} must be null for {expected_id}"
                    );
                }
                assert_eq!(entry["initials"].as_str(), Some("PA"));
            }
            other => panic!("unexpected kind for {expected_id}: {other:?}"),
        }
    }
    assert_eq!(official, OFFICIAL_COUNT);
    assert_eq!(fallback, 1);
}

#[test]
fn official_svgs_exist_and_fallback_has_none() {
    assert_eq!(built_in_ids().len(), HARNESS_COUNT);
    let ids = official_ids();
    assert_eq!(ids.len(), OFFICIAL_COUNT);

    for id in &ids {
        let path = asset_dir().join(format!("{id}.svg"));
        let svg = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        assert!(!svg.trim().is_empty(), "empty svg for {id}");
        assert!(
            svg.contains("viewBox=\"0 0 24 24\""),
            "missing 24x24 viewBox in {id}"
        );
        assert!(svg.contains("currentColor"), "missing currentColor in {id}");
    }

    assert!(
        !asset_dir().join("prime-agent.svg").exists(),
        "fallback prime-agent must not ship an official SVG asset"
    );
}

#[test]
fn svg_assets_pass_safety_scan() {
    let ids = official_ids();
    assert_eq!(ids.len(), OFFICIAL_COUNT);
    let forbidden = [
        "<script",
        "<foreignobject",
        "<image",
        "href",
        "url(",
        "<!doctype",
        "<!entity",
        "<style",
        "<defs",
        "id=",
    ];

    for id in &ids {
        let svg = fs::read_to_string(asset_dir().join(format!("{id}.svg"))).expect("read svg");
        let lower = svg.to_ascii_lowercase();
        for needle in forbidden {
            assert!(
                !lower.contains(needle),
                "forbidden '{needle}' found in {id}.svg"
            );
        }
        assert!(
            !has_event_handler(&svg),
            "event handler attribute found in {id}.svg"
        );
    }
}

#[test]
fn svg_path_data_is_valid() {
    let ids = official_ids();
    assert_eq!(ids.len(), OFFICIAL_COUNT);

    for id in &ids {
        let svg = fs::read_to_string(asset_dir().join(format!("{id}.svg"))).expect("read svg");
        let paths = extract_path_data(&svg);
        assert!(!paths.is_empty(), "no path data found in {id}.svg");
        for data in paths {
            assert!(!data.trim().is_empty(), "empty path data in {id}.svg");
            if let Err(error) = validate_path_data(data) {
                panic!("invalid path data in {id}.svg: {error}");
            }
        }
    }
}

#[test]
fn even_odd_fill_rule_is_preserved() {
    let ids = official_ids();
    assert_eq!(ids.len(), OFFICIAL_COUNT);

    for id in &ids {
        let svg = fs::read_to_string(asset_dir().join(format!("{id}.svg"))).expect("read svg");
        if NON_EVENODD.contains(&id.as_str()) {
            assert!(
                !svg.contains("fill-rule"),
                "{id}.svg must stay nonzero fill like its upstream source"
            );
        } else {
            assert!(
                svg.contains("fill-rule=\"evenodd\""),
                "{id}.svg must preserve fill-rule=\"evenodd\""
            );
        }
    }
}

#[test]
fn official_asset_total_within_budget() {
    let ids = official_ids();
    assert_eq!(ids.len(), OFFICIAL_COUNT);

    let mut total = 0u64;
    for id in &ids {
        let metadata = fs::metadata(asset_dir().join(format!("{id}.svg")))
            .unwrap_or_else(|error| panic!("stat {id}.svg: {error}"));
        total += metadata.len();
    }
    assert!(total > 0);
    assert!(
        total as usize <= ASSET_BUDGET_BYTES,
        "official SVG assets total {total} bytes, budget is {ASSET_BUDGET_BYTES}"
    );
}
