//! Public manifest schema, normalization and override tests.

use agents_hub_core::manifest::{
    resolve, Entry, Manifest, ManifestError, Overrides, Probe, ProbeShell,
};
use agents_hub_core::{Sdk, Transport};
use serde_json::json;

fn three_entries() -> Manifest {
    Manifest::parse(
        r#"{
            "version": 1,
            "entries": [
                {
                    "id": "cursor-agent",
                    "display_name": "Cursor Agent",
                    "command": "cursor-agent",
                    "aliases": ["agent"],
                    "transport": {"acp": {"args": ["--acp"]}},
                    "probe": {"shells": ["posix", "fish"]}
                },
                {"id": "codex", "command": "codex", "transport": {"native_sdk": {"sdk": "codex"}}},
                {"id": "omp", "command": "omp", "transport": {"rpc": {"protocol": "omp-v1"}}}
            ]
        }"#,
    )
    .expect("parse three entries")
}

#[test]
fn three_entry_manifest_round_trips_through_json() {
    let manifest = three_entries();
    let encoded = serde_json::to_string(&manifest).expect("serialize manifest");
    let decoded = Manifest::parse(&encoded).expect("reparse manifest");
    assert_eq!(decoded, manifest);
    assert_eq!(manifest.version, 1);
    assert_eq!(manifest.entries.len(), 3);
    assert_eq!(
        manifest.normalize("agent").map(|entry| entry.id.as_str()),
        Some("cursor-agent")
    );
}

#[test]
fn normalize_trims_and_lowercases() {
    let manifest = Manifest::parse(
        r#"{"entries": [{"id": "command-owner", "command": "  SHARED  "}]}"#,
    )
    .expect("parse command");
    assert_eq!(
        manifest.normalize(" shared ").map(|entry| entry.id.as_str()),
        Some("command-owner")
    );
}

#[test]
fn duplicate_ids_and_ambiguous_aliases_are_refused() {
    let duplicate =
        Manifest::parse(r#"{"entries": [{"id": "same"}, {"id": "same"}]}"#)
            .expect_err("duplicate id must fail");
    assert!(matches!(duplicate, ManifestError::DuplicateId(id) if id == "same"));

    let ambiguous = Manifest::parse(
        r#"{"entries": [{"id": "one", "aliases": [" Shared "]}, {"id": "two", "command": "shared"}]}"#,
    )
    .expect_err("ambiguous alias must fail");
    assert!(matches!(ambiguous, ManifestError::AmbiguousAlias(alias) if alias == "shared"));
}

#[test]
fn error_message_collisions_stay_parse_errors() {
    for value in ["duplicate entry id", "belongs to more than one entry"] {
        let json = json!({"version": value, "entries": []}).to_string();
        let error = Manifest::parse(&json).expect_err("version collision must fail");
        assert!(matches!(error, ManifestError::Parse(_)), "{error:?}");
    }
}

#[test]
fn unknown_fields_and_unsupported_versions_are_refused() {
    let unknown_entry = Manifest::parse(r#"{"entries": [{"id": "one", "tty": true}]}"#)
        .expect_err("unknown entry field must fail");
    assert!(matches!(unknown_entry, ManifestError::Parse(_)));

    let unknown_manifest = Manifest::parse(r#"{"entries": [], "interactive": true}"#)
        .expect_err("unknown manifest field must fail");
    assert!(matches!(unknown_manifest, ManifestError::Parse(_)));

    let version = Manifest::parse(r#"{"version": 2, "entries": []}"#)
        .expect_err("unsupported version must fail");
    assert!(matches!(version, ManifestError::Parse(_)));
}

#[test]
fn run_pty_and_tui_transport_recipes_are_refused() {
    for transport in [
        json!({"run": ["codex"]}),
        json!({"pty": true}),
        json!({"tui": true}),
    ] {
        let manifest = json!({"entries": [{"id": "interactive", "transport": transport}]});
        let error =
            Manifest::parse(&manifest.to_string()).expect_err("interactive transport must fail");
        assert!(matches!(error, ManifestError::Parse(_)));
    }
}

#[test]
fn over_replaces_set_fields_and_inherits_unset_fields() {
    let builtin = three_entries().entries.remove(0);
    let override_ = Entry {
        id: builtin.id.clone(),
        display_name: None,
        command: Some("cursor-agent-preview".into()),
        aliases: vec!["preview".into()],
        transport: None,
        probe: Some(Probe {
            shells: vec![ProbeShell::Sh],
        }),
    };

    let merged = builtin.over(&override_).expect("matching ids");
    assert_eq!(merged.display_name, builtin.display_name);
    assert_eq!(merged.command.as_deref(), Some("cursor-agent-preview"));
    assert_eq!(merged.aliases, vec!["preview"]);
    assert_eq!(merged.transport, builtin.transport);
    assert_eq!(merged.probe.unwrap().shells, vec![ProbeShell::Sh]);

    let empty = Entry {
        id: builtin.id.clone(),
        display_name: None,
        command: None,
        aliases: vec![],
        transport: None,
        probe: None,
    };
    assert_eq!(builtin.over(&empty).expect("empty override inherits"), builtin);
}

#[test]
fn over_refuses_mismatched_ids() {
    let builtin = three_entries().entries.remove(0);
    let error = builtin
        .over(&Entry {
            id: "other".into(),
            display_name: None,
            command: None,
            aliases: vec![],
            transport: None,
            probe: None,
        })
        .expect_err("mismatched id must fail");
    assert!(matches!(
        error,
        ManifestError::IdMismatch { expected, actual }
            if expected == "cursor-agent" && actual == "other"
    ));
}

#[test]
fn resolve_layers_app_then_user_over_builtin_field_by_field() {
    let builtin = three_entries();
    let user = Manifest::parse(
        r#"{"entries": [{
            "id": "cursor-agent",
            "display_name": "User Cursor",
            "command": "user-cursor",
            "aliases": ["user-agent"],
            "transport": {"rpc": {"protocol": "user-v1"}}
        }]}"#,
    )
    .expect("user override");
    let app = Manifest::parse(
        r#"{"entries": [{
            "id": "cursor-agent",
            "display_name": "App Cursor",
            "aliases": [],
            "transport": {"native_sdk": {"sdk": "codex", "args": ["--app"]}}
        }]}"#,
    )
    .expect("app override");

    let resolved = resolve(
        &builtin,
        &Overrides {
            user: Some(user),
            app: Some(app),
        },
    )
    .expect("resolve overrides");
    let entry = resolved.normalize("user-cursor").expect("overridden command");
    assert_eq!(entry.display_name.as_deref(), Some("App Cursor"));
    assert_eq!(entry.command.as_deref(), Some("user-cursor"));
    assert_eq!(entry.aliases, vec!["user-agent"]);
    assert_eq!(
        entry.transport,
        Some(Transport::NativeSdk {
            sdk: Sdk::Codex,
            args: vec!["--app".into()],
        })
    );
    assert_eq!(entry.probe, builtin.entries[0].probe);
}

#[test]
fn resolve_keeps_builtin_order_and_appends_new_ids() {
    let builtin = three_entries();
    let user = Manifest::parse(
        r#"{"entries": [{"id": "user-only", "command": "user-only"}]}"#,
    )
    .expect("user entry");
    let app = Manifest::parse(r#"{"entries": [{"id": "app-only", "aliases": ["app"]}]}"#)
        .expect("app entry");
    let resolved = resolve(
        &builtin,
        &Overrides {
            user: Some(user),
            app: Some(app),
        },
    )
    .expect("resolve new ids");
    assert_eq!(
        resolved
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        vec!["cursor-agent", "codex", "omp", "user-only", "app-only"]
    );
}

#[test]
fn probe_commands_returns_each_command_and_alias() {
    let manifest = Manifest::parse(
        r#"{"entries": [{"id": "one", "command": "one", "aliases": ["uno", "1"]}]}"#,
    )
    .expect("probe manifest");
    assert_eq!(
        manifest.probe_commands(),
        vec![
            ("one".into(), "one".into()),
            ("one".into(), "uno".into()),
            ("one".into(), "1".into()),
        ]
    );
}
