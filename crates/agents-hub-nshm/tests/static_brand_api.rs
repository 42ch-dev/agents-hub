use agents_hub_dev::DevAgentsHub;
use agents_hub_nshm::{AgentsHub, HarnessIconKind, IconFillRule};

#[test]
fn harness_catalog_lists_26_entries_in_manifest_order() {
    let catalog = AgentsHub::harness_catalog();
    assert_eq!(catalog.len(), 26);
    assert_eq!(
        catalog.first().map(|entry| entry.id.as_str()),
        Some("claude")
    );
    assert_eq!(
        catalog.last().map(|entry| entry.id.as_str()),
        Some("prime-agent")
    );
}

#[test]
fn harness_meta_resolves_id_command_and_alias_case_insensitively() {
    let dsh = AgentsHub::harness_meta("dsh".to_owned()).expect("dsh resolves");
    assert_eq!(dsh.id, "dsh");
    assert_eq!(dsh.display_name, "DeepSeek Harness");
    assert_eq!(dsh.short_name, "DSH");
    assert_eq!(dsh.vendor, "DeepSeek");
    assert_eq!(
        dsh.homepage,
        "https://github.com/deepseek-ai/deepseek-harness"
    );
    assert_eq!(dsh.icon_kind, HarnessIconKind::Official);
    assert!(dsh.has_official_icon);
    assert_eq!(dsh.accent_color.light, "#3454E8");
    assert_eq!(dsh.accent_color.dark, "#7B96FF");
    assert_eq!(dsh.transports, vec!["native_sdk", "acp"]);
    assert_eq!(dsh.profiles, vec!["agentic"]);

    assert_eq!(
        AgentsHub::harness_meta("DSH".to_owned())
            .expect("uppercase id")
            .id,
        "dsh"
    );
    assert_eq!(
        AgentsHub::harness_meta("oh-my-pi".to_owned())
            .expect("alias")
            .id,
        "omp"
    );
    assert_eq!(
        AgentsHub::harness_meta("OH-MY-PI".to_owned())
            .expect("uppercase alias")
            .id,
        "omp"
    );
    assert_eq!(
        AgentsHub::harness_meta("Omp".to_owned())
            .expect("case-insensitive command")
            .id,
        "omp"
    );
    assert_eq!(
        AgentsHub::harness_meta("claude-code".to_owned())
            .expect("claude alias")
            .id,
        "claude"
    );
    assert_eq!(
        AgentsHub::harness_meta("KIMICODECLI".to_owned())
            .expect("kimi alias")
            .id,
        "kimi"
    );
    assert!(AgentsHub::harness_meta("not-a-harness".to_owned()).is_none());
    assert!(AgentsHub::harness_meta(String::new()).is_none());
}

#[test]
fn harness_icons_cover_official_assets_and_prime_agent_fallback() {
    let mut official = 0;
    for entry in AgentsHub::harness_catalog() {
        let icon = AgentsHub::harness_icon(entry.id.clone())
            .unwrap_or_else(|| panic!("every built-in harness has an icon: {}", entry.id));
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
    assert!(AgentsHub::harness_icon("not-a-harness".to_owned()).is_none());
    assert!(AgentsHub::harness_icon(String::new()).is_none());
}

#[test]
fn icon_path_attributes_and_json_field_names_match_the_boundary() {
    let dsh = AgentsHub::harness_icon("DSH".to_owned()).expect("dsh icon");
    assert_eq!(dsh.paths.len(), 1);
    assert_eq!(dsh.paths[0].fill_rule, IconFillRule::EvenOdd);
    assert!(!dsh.paths[0].stroke);
    assert!(dsh.paths[0].stroke_width.is_none());
    assert!(dsh.paths[0].d.starts_with("M23.75"));

    let hermes = AgentsHub::harness_icon("hermes".to_owned()).expect("hermes icon");
    assert_eq!(hermes.paths.len(), 3);
    assert_eq!(hermes.paths[0].fill_rule, IconFillRule::EvenOdd);

    let omp = AgentsHub::harness_icon("oh-my-pi".to_owned()).expect("omp icon");
    assert_eq!(omp.paths.len(), 1);
    assert_eq!(omp.paths[0].fill_rule, IconFillRule::NonZero);

    let meta_json = nsh_core::element::to_json(
        &AgentsHub::harness_meta("dsh".to_owned()).expect("dsh resolves"),
    )
    .expect("meta serializes");
    assert_eq!(meta_json["displayName"], "DeepSeek Harness");
    assert_eq!(meta_json["hasOfficialIcon"], true);
    assert_eq!(meta_json["accentColor"]["light"], "#3454E8");
    assert_eq!(meta_json["iconKind"], "official");

    let icon_json = nsh_core::element::to_json(&dsh).expect("icon serializes");
    assert_eq!(icon_json["viewBox"], "0 0 24 24");
    assert_eq!(icon_json["kind"], "official");
    assert_eq!(icon_json["paths"][0]["fillRule"], "evenodd");
    assert!(icon_json["paths"][0]["strokeWidth"].is_null());
}

#[test]
fn harness_icon_or_fallback_custom_monogram_is_deterministic() {
    let custom = AgentsHub::harness_icon_or_fallback(
        "custom-agent".to_owned(),
        Some("My Custom Agent".to_owned()),
    );
    let again = AgentsHub::harness_icon_or_fallback(
        "custom-agent".to_owned(),
        Some("My Custom Agent".to_owned()),
    );
    assert_eq!(custom, again);
    assert_eq!(custom.kind, HarnessIconKind::Fallback);
    assert_eq!(custom.initials.as_deref(), Some("MC"));
    assert_eq!(custom.view_box, "0 0 24 24");
    assert!(custom.paths.is_empty());

    let from_id = AgentsHub::harness_icon_or_fallback("zeta".to_owned(), None);
    assert_eq!(from_id.initials.as_deref(), Some("ZE"));
    let single = AgentsHub::harness_icon_or_fallback("x".to_owned(), Some("x".to_owned()));
    assert_eq!(single.initials.as_deref(), Some("X"));
    let punctuation = AgentsHub::harness_icon_or_fallback("---".to_owned(), None);
    assert_eq!(punctuation.initials.as_deref(), Some("A"));

    let builtin = AgentsHub::harness_icon_or_fallback("DSH".to_owned(), Some("Ignored".to_owned()));
    assert_eq!(
        builtin,
        AgentsHub::harness_icon("dsh".to_owned()).expect("dsh icon")
    );
}

#[test]
fn dev_hub_mirrors_the_static_brand_api() {
    assert_eq!(
        DevAgentsHub::harness_catalog(),
        AgentsHub::harness_catalog()
    );
    assert_eq!(
        DevAgentsHub::harness_meta("dsh".to_owned()),
        AgentsHub::harness_meta("dsh".to_owned())
    );
    assert_eq!(
        DevAgentsHub::harness_icon("dsh".to_owned()),
        AgentsHub::harness_icon("dsh".to_owned())
    );
    assert_eq!(
        DevAgentsHub::harness_icon_or_fallback("custom-agent".to_owned(), None),
        AgentsHub::harness_icon_or_fallback("custom-agent".to_owned(), None)
    );
}
