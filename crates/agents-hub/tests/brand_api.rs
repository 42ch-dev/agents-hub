#![cfg(feature = "brand-assets")]

use std::fs;
use std::path::PathBuf;

use agents_hub::brand::{self, HarnessIconKind, HarnessPresentation, IconFillRule};
use serde_json::Value;

fn manifest_ids() -> Vec<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("harnesses.json");
    let text = fs::read_to_string(path).expect("harnesses.json is readable");
    let doc: Value = serde_json::from_str(&text).expect("harnesses.json parses");
    doc["entries"]
        .as_array()
        .expect("entries array")
        .iter()
        .map(|entry| entry["id"].as_str().expect("id string").to_owned())
        .collect()
}

#[test]
fn catalog_matches_manifest_order() {
    let ids = manifest_ids();
    assert_eq!(ids.len(), 26);
    let catalog = brand::catalog();
    let catalog_ids: Vec<String> = catalog.iter().map(|entry| entry.id.clone()).collect();
    assert_eq!(catalog_ids, ids);
}

#[test]
fn get_resolves_id_command_and_alias_case_insensitively() {
    let by_id = brand::get("dsh").expect("dsh resolves");
    assert_eq!(by_id.id, "dsh");
    assert_eq!(by_id.display_name, "DeepSeek Harness");
    assert_eq!(by_id.short_name, "DSH");
    assert_eq!(by_id.vendor, "DeepSeek");
    assert_eq!(
        by_id.homepage,
        "https://github.com/deepseek-ai/deepseek-harness"
    );
    assert_eq!(by_id.icon_kind, HarnessIconKind::Official);
    assert!(by_id.has_official_icon);
    assert_eq!(by_id.accent_color.light, "#3454E8");
    assert_eq!(by_id.accent_color.dark, "#7B96FF");
    assert_eq!(by_id.transports, vec!["native_sdk", "acp"]);
    assert_eq!(by_id.profiles, vec!["agentic"]);

    assert_eq!(brand::get("DSH").expect("uppercase id").id, "dsh");
    assert_eq!(brand::get("oh-my-pi").expect("alias").id, "omp");
    assert_eq!(brand::get("OH-MY-PI").expect("uppercase alias").id, "omp");
    assert_eq!(
        brand::get("Omp").expect("case-insensitive command").id,
        "omp"
    );
    assert_eq!(
        brand::get("claude-code").expect("claude alias").id,
        "claude"
    );
    assert_eq!(brand::get("KIMICODECLI").expect("kimi alias").id, "kimi");
    assert!(brand::get("not-a-harness").is_none());
    assert!(brand::get("").is_none());
}

#[test]
fn icon_kinds_match_catalog() {
    let mut official = 0;
    for entry in brand::catalog() {
        let icon = brand::icon(&entry.id).expect("every built-in harness has an icon");
        match entry.id.as_str() {
            "prime-agent" => {
                assert_eq!(entry.icon_kind, HarnessIconKind::Fallback);
                assert!(!entry.has_official_icon);
                assert_eq!(icon.kind, HarnessIconKind::Fallback);
                assert_eq!(icon.initials.as_deref(), Some("PA"));
                assert!(icon.paths.is_empty());
                assert_eq!(icon.view_box, "0 0 24 24");
            }
            _ => {
                official += 1;
                assert_eq!(entry.icon_kind, HarnessIconKind::Official);
                assert!(entry.has_official_icon);
                assert_eq!(icon.kind, HarnessIconKind::Official);
                assert_eq!(icon.view_box, "0 0 24 24");
                assert!(icon.svg.starts_with("<svg"), "svg asset for {}", entry.id);
                assert!(!icon.paths.is_empty(), "paths for {}", entry.id);
            }
        }
    }
    assert_eq!(official, 25);
    assert!(brand::icon("not-a-harness").is_none());
}

#[test]
fn icon_path_attributes_are_parsed() {
    let dsh = brand::icon("DSH").expect("dsh icon");
    assert_eq!(dsh.paths.len(), 1);
    assert_eq!(dsh.paths[0].fill_rule, IconFillRule::EvenOdd);
    assert!(!dsh.paths[0].stroke);
    assert!(dsh.paths[0].stroke_width.is_none());
    assert!(dsh.paths[0].d.starts_with("M23.75"));

    let hermes = brand::icon("hermes").expect("hermes icon");
    assert_eq!(hermes.paths.len(), 3);
    assert_eq!(hermes.paths[0].fill_rule, IconFillRule::EvenOdd);

    let omp = brand::icon("oh-my-pi").expect("omp icon");
    assert_eq!(omp.paths.len(), 1);
    assert_eq!(omp.paths[0].fill_rule, IconFillRule::NonZero);
}

#[test]
fn icon_or_fallback_monogram_is_deterministic() {
    let custom = brand::icon_or_fallback("custom-agent", Some("My Custom Agent"));
    let again = brand::icon_or_fallback("custom-agent", Some("My Custom Agent"));
    assert_eq!(custom, again);
    assert_eq!(custom.kind, HarnessIconKind::Fallback);
    assert_eq!(custom.initials.as_deref(), Some("MC"));
    assert_eq!(custom.view_box, "0 0 24 24");
    assert!(custom.paths.is_empty());

    let from_id = brand::icon_or_fallback("zeta", None);
    assert_eq!(from_id.initials.as_deref(), Some("ZE"));
    let single = brand::icon_or_fallback("x", Some("x"));
    assert_eq!(single.initials.as_deref(), Some("X"));
    let punctuation = brand::icon_or_fallback("---", None);
    assert_eq!(punctuation.initials.as_deref(), Some("A"));

    let builtin = brand::icon_or_fallback("DSH", Some("Ignored"));
    assert_eq!(builtin, brand::icon("dsh").expect("dsh icon"));
}

#[test]
fn data_uri_percent_encodes_safely() {
    let dsh = brand::icon("dsh").expect("dsh icon");
    let uri = dsh.data_uri();
    let prefix = "data:image/svg+xml;utf8,";
    assert!(uri.starts_with(prefix));
    let payload = &uri[prefix.len()..];
    assert!(!payload.is_empty());
    assert!(
        payload
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '%' | '-' | '_' | '.' | '~'))
    );
    assert!(!uri.contains('<'));
    assert!(!uri.contains('>'));
    assert!(!uri.contains('"'));

    let raw = r#"{"kind":"fallback","view_box":"0 0 24 24","paths":[],"svg":"<svg>#ä %</svg>","initials":"X"}"#;
    let icon: agents_hub::brand::HarnessIcon =
        serde_json::from_str(raw).expect("icon deserializes");
    assert_eq!(
        icon.data_uri(),
        "data:image/svg+xml;utf8,%3Csvg%3E%23%C3%A4%20%25%3C%2Fsvg%3E"
    );
}

#[test]
fn serde_round_trip_and_enum_names() {
    let presentation: HarnessPresentation =
        serde_json::from_str(&serde_json::to_string(&brand::get("muse").expect("muse")).unwrap())
            .expect("presentation round-trips");
    assert_eq!(presentation, brand::get("muse").expect("muse"));

    let icon = brand::icon("hermes").expect("hermes icon");
    let round_tripped: agents_hub::brand::HarnessIcon =
        serde_json::from_str(&serde_json::to_string(&icon).unwrap()).expect("icon round-trips");
    assert_eq!(round_tripped, icon);

    assert_eq!(
        serde_json::to_string(&HarnessIconKind::Official).unwrap(),
        "\"official\""
    );
    assert_eq!(
        serde_json::to_string(&HarnessIconKind::Fallback).unwrap(),
        "\"fallback\""
    );
    assert_eq!(
        serde_json::to_string(&IconFillRule::EvenOdd).unwrap(),
        "\"evenodd\""
    );
    assert_eq!(
        serde_json::to_string(&IconFillRule::NonZero).unwrap(),
        "\"nonzero\""
    );
}

#[test]
fn presentation_json_has_no_raw_svg() {
    let text = serde_json::to_string(&brand::catalog()).expect("catalog serializes");
    assert!(!text.contains("<svg"));
    assert!(!text.contains("\"svg\""));
    assert!(!text.contains("<path"));
}
