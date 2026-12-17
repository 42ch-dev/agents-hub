//! Public manifest schema, normalization and override tests.

use agents_hub::discovery::Discovery;
use agents_hub::manifest::{Entry, Manifest, ManifestError, Overrides, Probe, ProbeShell, resolve};
use agents_hub::{Sdk, Transport};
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
                {"id": "omp", "command": "omp", "transport": {"rpc": {"protocol": "omp-rpc"}}}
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
        r#"{"entries": [{"id": "command-owner", "command": "  SHARED  ", "transport": {"acp": {"args": []}}}]}"#,
    )
    .expect("parse command");
    assert_eq!(
        manifest
            .normalize(" shared ")
            .map(|entry| entry.id.as_str()),
        Some("command-owner")
    );
}

#[test]
fn duplicate_ids_and_ambiguous_aliases_are_refused() {
    let duplicate = Manifest::parse(
        r#"{"entries": [
            {"id": "same", "transport": {"acp": {"args": []}}},
            {"id": "same", "transport": {"acp": {"args": []}}}
        ]}"#,
    )
    .expect_err("duplicate id must fail");
    assert!(matches!(duplicate, ManifestError::DuplicateId(id) if id == "same"));

    let ambiguous = Manifest::parse(
        r#"{"entries": [
            {"id": "one", "aliases": [" Shared "], "transport": {"acp": {"args": []}}},
            {"id": "two", "command": "shared", "transport": {"acp": {"args": []}}}
        ]}"#,
    )
    .expect_err("ambiguous alias must fail");
    assert!(matches!(ambiguous, ManifestError::AmbiguousAlias(alias) if alias == "shared"));
}

#[test]
fn alias_shadowing_canonical_id_is_rejected_and_canonical_wins() {
    let collision = Manifest::parse(
        r#"{"entries": [
            {"id": "owner", "command": "shared", "transport": {"acp": {"args": []}}},
            {"id": "other", "aliases": [" OWNER "], "transport": {"acp": {"args": []}}}
        ]}"#,
    )
    .expect_err("alias shadowing canonical ID must fail");
    assert!(matches!(collision, ManifestError::AmbiguousAlias(alias) if alias == "owner"));

    let duplicate_alias = Manifest::parse(
        r#"{"entries": [
            {"id": "one", "aliases": ["Shared"], "transport": {"acp": {"args": []}}},
            {"id": "two", "aliases": [" shared "], "transport": {"acp": {"args": []}}}
        ]}"#,
    )
    .expect_err("duplicate normalized alias must fail");
    assert!(matches!(duplicate_alias, ManifestError::AmbiguousAlias(alias) if alias == "shared"));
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
        json!({"osc": true}),
        json!({"interactive": true}),
        json!({"terminal": "pty"}),
    ] {
        let manifest = json!({"entries": [{"id": "interactive", "transport": transport}]});
        let error =
            Manifest::parse(&manifest.to_string()).expect_err("interactive transport must fail");
        assert!(matches!(error, ManifestError::Parse(_)));
    }
}

#[test]
fn classification_fields_are_refused_by_manifest_v1() {
    for entry in [
        json!({"id": "invalid", "classification": "tui_only"}),
        json!({"id": "invalid", "kind": "model_server"}),
        json!({"id": "invalid", "detection_only": true}),
        json!({"id": "invalid", "model_server": true}),
        json!({"id": "invalid", "interactive": true}),
        json!({"id": "invalid", "tty": true}),
        json!({"id": "invalid", "pty": true}),
    ] {
        let manifest = json!({"entries": [entry]});
        assert!(
            matches!(
                Manifest::parse(&manifest.to_string()),
                Err(ManifestError::Parse(_))
            ),
            "{manifest}"
        );
    }
    let model_server_transport = json!({
        "entries": [{"id": "ollama", "transport": {"model_server": {"command": "ollama"}}}]
    });
    assert!(matches!(
        Manifest::parse(&model_server_transport.to_string()),
        Err(ManifestError::Parse(_))
    ));
}

#[test]
fn builtin_manifest_has_26_transport_bearing_entries() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    assert_eq!(
        manifest
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "claude",
            "codex",
            "dsh",
            "omp",
            "hermes",
            "devin",
            "opencode",
            "grok",
            "kimi",
            "cursor-agent",
            "qwen",
            "qodercli",
            "copilot",
            "amp",
            "kiro-cli",
            "kilo",
            "vibe-acp",
            "agy",
            "codebuddy",
            "pi",
            "goose",
            "gemini",
            "mastracode",
            "muse",
            "command-code",
            "prime-agent",
        ]
    );
    let mut acp = 0usize;
    let mut native_sdk = 0usize;
    let mut rpc = 0usize;
    for entry in &manifest.entries {
        match &entry.transport {
            Transport::Acp { .. } => acp += 1,
            Transport::NativeSdk { .. } => native_sdk += 1,
            Transport::Rpc { .. } => rpc += 1,
        }
    }
    assert_eq!((acp, native_sdk, rpc), (21, 3, 2));
    for removed in [
        "vela",
        "opencode-cli",
        "traecli",
        "deepseek",
        "aider",
        "reasonix",
        "mimo",
        "atomcode",
        "pig",
        "crush",
        "ollama",
        "dsh-tui",
    ] {
        assert!(
            !manifest.entries.iter().any(|entry| entry.id == removed),
            "removed id {removed} must be absent"
        );
    }
}

#[test]
fn missing_or_null_transport_is_rejected() {
    let missing = Manifest::parse(r#"{"entries":[{"id":"missing"}]}"#)
        .expect_err("missing transport must fail");
    assert!(matches!(missing, ManifestError::Parse(_)), "{missing:?}");
    let null = Manifest::parse(r#"{"entries":[{"id":"null","transport":null}]}"#)
        .expect_err("null transport must fail");
    assert!(matches!(null, ManifestError::Parse(_)), "{null:?}");
}

#[test]
fn builtin_executable_anchors_match_pinned_recipes() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    let entries = [
        (
            "claude",
            "claude",
            &["claude-code"][..],
            "native_sdk",
            "claude",
            &[][..],
        ),
        ("codex", "codex", &[][..], "native_sdk", "codex", &[][..]),
        ("dsh", "dsh", &[][..], "native_sdk", "dsh", &[][..]),
        ("omp", "omp", &["oh-my-pi"][..], "rpc", "omp-rpc", &[][..]),
        ("hermes", "hermes", &[][..], "acp", "acp", &["acp"][..]),
        (
            "kimi",
            "kimi",
            &["kimi-code", "kimicodecli"][..],
            "acp",
            "acp",
            &["acp"][..],
        ),
        (
            "opencode",
            "opencode",
            &["opencode-v2"][..],
            "acp",
            "acp",
            &["acp"][..],
        ),
        (
            "agy",
            "agy",
            &["antigravity"][..],
            "acp",
            "acp",
            &["acp", "--process-per-session"][..],
        ),
        (
            "cursor-agent",
            "cursor-agent",
            &["agent", "cursor"][..],
            "acp",
            "acp",
            &["acp"][..],
        ),
        (
            "qodercli",
            "qodercli",
            &["qoder"][..],
            "acp",
            "acp",
            &["--acp"][..],
        ),
        (
            "mastracode",
            "mastracode",
            &[][..],
            "acp",
            "acp",
            &["--acp"][..],
        ),
        (
            "command-code",
            "command-code",
            &["cmd", "cmdc", "commandcode"][..],
            "acp",
            "acp",
            &["acp"][..],
        ),
        (
            "prime-agent",
            "prime-agent",
            &["prime"][..],
            "acp",
            "acp",
            &["--mode", "acp", "--no-session"][..],
        ),
        (
            "pi",
            "pi",
            &[][..],
            "rpc",
            "pi-rpc",
            &["--mode", "rpc", "--no-session"][..],
        ),
    ];
    let mut canonical = std::collections::BTreeSet::new();
    let mut aliases = std::collections::BTreeSet::<String>::new();
    for (id, command, expected_aliases, transport, recipe, args) in entries {
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .unwrap_or_else(|| panic!("missing anchor {id}"));
        assert_eq!(entry.command.as_deref(), Some(command), "{id}");
        assert_eq!(entry.aliases, expected_aliases, "{id}");
        assert!(
            canonical.insert(command.to_owned()),
            "duplicate command {command}"
        );
        assert_eq!(
            entry.transport,
            expected_transport(transport, recipe, args),
            "{id}"
        );
        for alias in expected_aliases {
            assert!(aliases.insert(alias.to_string()), "duplicate alias {alias}");
            for spelling in [alias.to_string(), format!("  {}  ", alias.to_uppercase())] {
                assert_eq!(
                    manifest.normalize(&spelling).map(|entry| entry.id.as_str()),
                    Some(id),
                    "{spelling}"
                );
            }
        }
        assert_eq!(
            manifest
                .normalize(&format!("  {}  ", command.to_uppercase()))
                .map(|entry| entry.id.as_str()),
            Some(id),
            "{command}"
        );
        assert_eq!(
            manifest
                .probe_commands()
                .iter()
                .filter(|(entry_id, _)| entry_id == id)
                .count(),
            1 + expected_aliases.len(),
            "{id}"
        );
    }
    assert!(
        canonical.is_disjoint(&aliases),
        "alias shadows a canonical command"
    );
    assert!(manifest.normalize("not-an-installed-alias").is_none());
}

fn expected_transport(kind: &str, recipe: &str, args: &[&str]) -> Transport {
    let args = args.iter().map(|arg| (*arg).to_owned()).collect();
    match (kind, recipe) {
        ("acp", "acp") => Transport::Acp { args },
        ("native_sdk", "claude") => Transport::NativeSdk {
            sdk: Sdk::Claude,
            args,
        },
        ("native_sdk", "codex") => Transport::NativeSdk {
            sdk: Sdk::Codex,
            args,
        },
        ("native_sdk", "dsh") => Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args,
        },
        ("rpc", "omp-rpc") => Transport::Rpc {
            protocol: recipe.to_owned(),
            args,
        },
        ("rpc", "pi-rpc") => Transport::Rpc {
            protocol: recipe.to_owned(),
            args,
        },
        _ => panic!("unexpected test recipe {kind}/{recipe}"),
    }
}

#[test]
fn native_sdk_schema_accepts_claude_and_dsh() {
    for sdk in ["claude", "dsh", "codex"] {
        let manifest = json!({"entries": [{"id": sdk, "transport": {"native_sdk": {"sdk": sdk}}}]});
        let parsed = Manifest::parse(&manifest.to_string()).expect("native SDK schema");
        assert_eq!(
            parsed.entries[0].transport,
            expected_transport("native_sdk", sdk, &[])
        );
    }
}

#[test]
fn builtin_transport_fields_reject_unknown_and_pty_arguments() {
    for transport in [
        json!({"acp": {"args": [], "pty": true}}),
        json!({"native_sdk": {"sdk": "claude", "pty": true}}),
        json!({"rpc": {"protocol": "omp-rpc", "tui": true}}),
        json!({"rpc": {"protocol": "omp-rpc", "osc": true}}),
        json!({"acp": {"args": [], "unknown": true}}),
    ] {
        let manifest = json!({"entries": [{"id": "invalid", "transport": transport}]});
        assert!(
            matches!(
                Manifest::parse(&manifest.to_string()),
                Err(ManifestError::Parse(_))
            ),
            "{manifest}"
        );
    }
}

#[test]
fn over_replaces_set_fields_and_inherits_unset_fields() {
    let builtin = three_entries().entries.remove(0);
    let override_transport = Transport::Rpc {
        protocol: "override-v1".into(),
        args: vec![],
    };
    let override_ = Entry {
        id: builtin.id.clone(),
        display_name: None,
        command: Some("cursor-agent-preview".into()),
        aliases: vec!["preview".into()],
        transport: override_transport.clone(),
        probe: Some(Probe {
            shells: vec![ProbeShell::Sh],
        }),
    };

    let merged = builtin.over(&override_).expect("matching ids");
    assert_eq!(merged.display_name, builtin.display_name);
    assert_eq!(merged.command.as_deref(), Some("cursor-agent-preview"));
    assert_eq!(merged.aliases, vec!["preview"]);
    assert_eq!(merged.transport, override_transport);
    assert_eq!(merged.probe.unwrap().shells, vec![ProbeShell::Sh]);

    let empty = Entry {
        id: builtin.id.clone(),
        display_name: None,
        command: None,
        aliases: vec![],
        transport: builtin.transport.clone(),
        probe: None,
    };
    assert_eq!(
        builtin.over(&empty).expect("empty override inherits"),
        builtin
    );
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
            transport: builtin.transport.clone(),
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
    let entry = resolved
        .normalize("user-cursor")
        .expect("overridden command");
    assert_eq!(entry.display_name.as_deref(), Some("App Cursor"));
    assert_eq!(entry.command.as_deref(), Some("user-cursor"));
    assert_eq!(entry.aliases, vec!["user-agent"]);
    assert_eq!(
        entry.transport,
        Transport::NativeSdk {
            sdk: Sdk::Codex,
            args: vec!["--app".into()],
        }
    );
    assert_eq!(entry.probe, builtin.entries[0].probe);
}

#[test]
fn resolve_keeps_builtin_order_and_appends_new_ids() {
    let builtin = three_entries();
    let user = Manifest::parse(
        r#"{"entries": [{"id": "user-only", "command": "user-only", "transport": {"acp": {"args": []}}}]}"#,
    )
    .expect("user entry");
    let app = Manifest::parse(
        r#"{"entries": [{"id": "app-only", "aliases": ["app"], "transport": {"acp": {"args": []}}}]}"#,
    )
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
        r#"{"entries": [{"id": "one", "command": "one", "aliases": ["uno", "1"], "transport": {"acp": {"args": []}}}]}"#,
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
