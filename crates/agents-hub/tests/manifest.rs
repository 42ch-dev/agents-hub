//! Public manifest schema, normalization and override tests.

use agents_hub::discovery::Discovery;
use agents_hub::manifest::{Entry, Manifest, ManifestError, Overrides, Probe, ProbeShell, resolve};
use agents_hub::{CatalogBinding, CatalogSource, ProfileBinding, Sdk, SessionProfile, Transport};
use serde_json::json;

fn three_entries() -> Manifest {
    Manifest::parse(
        r#"{
            "version": 2,
            "entries": [
                {
                    "id": "cursor-agent",
                    "display_name": "Cursor Agent",
                    "command": "cursor-agent",
                    "aliases": ["agent"],
                    "bindings": [
                        {"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": ["--acp"]}}}
                    ],
                    "probe": {"shells": ["posix", "fish"]}
                },
                {
                    "id": "codex",
                    "command": "codex",
                    "bindings": [
                        {"id": "agentic", "profiles": ["agentic", "structured_shot"], "transport": {"native_sdk": {"sdk": "codex"}}}
                    ],
                    "catalog": {"binding": "agentic", "source": "codex_model_list"}
                },
                {
                    "id": "omp",
                    "command": "omp",
                    "bindings": [
                        {"id": "acp", "profiles": ["agentic"], "transport": {"acp": {"args": ["--mode", "acp"]}}},
                        {"id": "pure_reasoning", "profiles": ["pure_reasoning"], "transport": {"rpc": {"protocol": "omp-rpc"}}}
                    ],
                    "catalog": {"binding": "pure_reasoning", "source": "omp_rpc_available_models"}
                }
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
    assert_eq!(manifest.version, 2);
    assert_eq!(manifest.entries.len(), 3);
    assert_eq!(
        manifest.normalize("agent").map(|entry| entry.id.as_str()),
        Some("cursor-agent")
    );
    assert_eq!(manifest.entries[0].bindings.len(), 1);
    assert_eq!(
        manifest.entries[1].bindings[0].profiles,
        vec![SessionProfile::Agentic, SessionProfile::StructuredShot]
    );
    assert_eq!(manifest.entries[2].bindings.len(), 2);
    assert_eq!(
        manifest.entries[2].catalog,
        Some(CatalogBinding {
            binding: "pure_reasoning".to_owned(),
            source: CatalogSource::OmpRpcAvailableModels,
        })
    );
}

#[test]
fn normalize_trims_and_lowercases() {
    let manifest = Manifest::parse(
        r#"{"entries": [{"id": "command-owner", "command": "  SHARED  ", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]}]}"#,
    )
    .expect("parse command");
    assert_eq!(manifest.version, 2);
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
            {"id": "same", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]},
            {"id": "same", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]}
        ]}"#,
    )
    .expect_err("duplicate id must fail");
    assert!(matches!(duplicate, ManifestError::DuplicateId(id) if id == "same"));

    let ambiguous = Manifest::parse(
        r#"{"entries": [
            {"id": "one", "aliases": [" Shared "], "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]},
            {"id": "two", "command": "shared", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]}
        ]}"#,
    )
    .expect_err("ambiguous alias must fail");
    assert!(matches!(ambiguous, ManifestError::AmbiguousAlias(alias) if alias == "shared"));
}

#[test]
fn alias_shadowing_canonical_id_is_rejected_and_canonical_wins() {
    let collision = Manifest::parse(
        r#"{"entries": [
            {"id": "owner", "command": "shared", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]},
            {"id": "other", "aliases": [" OWNER "], "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]}
        ]}"#,
    )
    .expect_err("alias shadowing canonical ID must fail");
    assert!(matches!(collision, ManifestError::AmbiguousAlias(alias) if alias == "owner"));

    let duplicate_alias = Manifest::parse(
        r#"{"entries": [
            {"id": "one", "aliases": ["Shared"], "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]},
            {"id": "two", "aliases": [" shared "], "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]}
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
    let unknown_entry = Manifest::parse(
        r#"{"version": 2, "entries": [{"id": "one", "tty": true, "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]}]}"#,
    )
    .expect_err("unknown entry field must fail");
    assert!(matches!(unknown_entry, ManifestError::Parse(_)));

    let unknown_manifest = Manifest::parse(r#"{"entries": [], "interactive": true}"#)
        .expect_err("unknown manifest field must fail");
    assert!(matches!(unknown_manifest, ManifestError::Parse(_)));

    for version in [1, 3] {
        let error = Manifest::parse(&format!(r#"{{"version": {version}, "entries": []}}"#))
            .expect_err("unsupported version must fail");
        assert!(
            matches!(error, ManifestError::Parse(_)),
            "{version}: {error:?}"
        );
    }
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
        let manifest = json!({
            "version": 2,
            "entries": [{
                "id": "interactive",
                "bindings": [{
                    "id": "agentic",
                    "profiles": ["agentic"],
                    "transport": transport
                }]
            }]
        });
        let error =
            Manifest::parse(&manifest.to_string()).expect_err("interactive transport must fail");
        assert!(matches!(error, ManifestError::Parse(_)));
    }
}

#[test]
fn classification_fields_are_refused_by_manifest_v2() {
    let base = json!({
        "id": "invalid",
        "command": "invalid",
        "bindings": [{
            "id": "agentic",
            "profiles": ["agentic"],
            "transport": {"acp": {"args": []}}
        }]
    });
    for extra in [
        json!({"classification": "tui_only"}),
        json!({"kind": "model_server"}),
        json!({"detection_only": true}),
        json!({"model_server": true}),
        json!({"interactive": true}),
        json!({"tty": true}),
        json!({"pty": true}),
    ] {
        let mut entry = base.clone();
        entry
            .as_object_mut()
            .expect("entry object")
            .extend(extra.as_object().expect("extra fields").clone());
        let manifest = json!({"version": 2, "entries": [entry]});
        assert!(
            matches!(
                Manifest::parse(&manifest.to_string()),
                Err(ManifestError::Parse(_))
            ),
            "{manifest}"
        );
    }
    let model_server_transport = json!({
        "version": 2,
        "entries": [{
            "id": "ollama",
            "bindings": [{
                "id": "agentic",
                "profiles": ["agentic"],
                "transport": {"model_server": {"command": "ollama"}}
            }]
        }]
    });
    assert!(matches!(
        Manifest::parse(&model_server_transport.to_string()),
        Err(ManifestError::Parse(_))
    ));
}

#[test]
fn builtin_manifest_has_26_transport_bearing_entries() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    assert_eq!(manifest.version, 2);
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
    let mut headless = 0usize;
    let mut binding_count = 0usize;
    for entry in &manifest.entries {
        assert!(!entry.bindings.is_empty(), "{}", entry.id);
        if let Some(catalog) = &entry.catalog {
            assert!(
                entry
                    .bindings
                    .iter()
                    .any(|binding| binding.id == catalog.binding),
                "{} catalog names an unknown binding",
                entry.id
            );
        }
        for binding in &entry.bindings {
            assert!(!binding.id.trim().is_empty(), "{}", entry.id);
            assert!(!binding.profiles.is_empty(), "{}", entry.id);
            binding_count += 1;
            match &binding.transport {
                Transport::Acp { .. } => acp += 1,
                Transport::NativeSdk { .. } => native_sdk += 1,
                Transport::Rpc { .. } => rpc += 1,
                Transport::Headless { .. } => headless += 1,
            }
        }
    }
    assert_eq!((acp, native_sdk, rpc, headless), (22, 3, 2, 1));
    assert_eq!(binding_count, 28);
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
fn manifest_v2_rejects_invalid_binding_routes_and_catalog_references() {
    let entry_json = |bindings: &str| {
        format!(
            r#"{{"version":2,"entries":[{{"id":"host","command":"host","bindings":{bindings}}}]}}"#
        )
    };
    for bindings in [
        "[]",
        r#"[{"id":"agentic","profiles":[],"transport":{"acp":{"args":[]}}}]"#,
        r#"[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}},{"id":"a","profiles":["structured_shot"],"transport":{"acp":{"args":[]}}}]"#,
        r#"[{"id":"a","profiles":["agentic","agentic"],"transport":{"acp":{"args":[]}}}]"#,
        r#"[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}},{"id":"b","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]"#,
        r#"[{"id":" ","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]"#,
    ] {
        assert!(
            Manifest::parse(&entry_json(bindings)).is_err(),
            "bindings {bindings} must fail"
        );
    }
    let empty = Manifest::parse(&entry_json("[]")).expect_err("empty bindings");
    assert!(matches!(empty, ManifestError::EmptyBindings(id) if id == "host"));
    let duplicate = Manifest::parse(&entry_json(
        r#"[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}},{"id":"a","profiles":["structured_shot"],"transport":{"acp":{"args":[]}}}]"#,
    ))
    .expect_err("duplicate binding id");
    assert!(matches!(duplicate, ManifestError::DuplicateBindingId(id) if id == "a"));
    let empty_profiles = Manifest::parse(&entry_json(
        r#"[{"id":"a","profiles":[],"transport":{"acp":{"args":[]}}}]"#,
    ))
    .expect_err("empty profiles");
    assert!(matches!(empty_profiles, ManifestError::EmptyBindingProfiles(id) if id == "a"));
    let duplicate_profile = Manifest::parse(&entry_json(
        r#"[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}},{"id":"b","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]"#,
    ))
    .expect_err("duplicate profile ownership");
    assert!(
        matches!(duplicate_profile, ManifestError::DuplicateProfile(profile) if profile == "agentic")
    );
    let unknown_catalog = Manifest::parse(
        r#"{"version":2,"entries":[{"id":"host","bindings":[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}}],"catalog":{"binding":"missing","source":"codex_model_list"}}]}"#,
    )
    .expect_err("unknown catalog binding");
    assert!(matches!(unknown_catalog, ManifestError::UnknownCatalogBinding(id) if id == "missing"));
}

#[test]
fn missing_or_null_bindings_is_rejected() {
    let missing = Manifest::parse(r#"{"version":2,"entries":[{"id":"missing"}]}"#)
        .expect_err("missing bindings must fail");
    assert!(
        matches!(&missing, ManifestError::EmptyBindings(id) if id == "missing"),
        "{missing:?}"
    );
    let null = Manifest::parse(r#"{"version":2,"entries":[{"id":"null","bindings":null}]}"#)
        .expect_err("null bindings must fail");
    assert!(matches!(null, ManifestError::Parse(_)), "{null:?}");
    let null_transport = Manifest::parse(
        r#"{"version":2,"entries":[{"id":"null","bindings":[{"id":"agentic","profiles":["agentic"],"transport":null}]}]}"#,
    )
    .expect_err("null transport must fail");
    assert!(matches!(null_transport, ManifestError::Parse(_)));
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
        ("headless", "omp-headless") => Transport::Headless {
            protocol: recipe.to_owned(),
            args,
        },
        _ => panic!("unexpected test recipe {kind}/{recipe}"),
    }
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
        (
            "omp",
            "omp",
            &["oh-my-pi"][..],
            "acp",
            "acp",
            &["--mode", "acp"][..],
        ),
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
            &[][..],
            "acp",
            "acp",
            &["acp"][..],
        ),
        (
            "qodercli",
            "qodercli",
            &[][..],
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
            &["cmdc", "commandcode"][..],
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
        let expected_bindings = if id == "omp" {
            vec![
                ProfileBinding {
                    id: "acp".to_owned(),
                    profiles: vec![SessionProfile::Agentic],
                    transport: expected_transport("acp", "acp", &["--mode", "acp"]),
                },
                ProfileBinding {
                    id: "pure_reasoning".to_owned(),
                    profiles: vec![SessionProfile::PureReasoning],
                    transport: expected_transport("rpc", "omp-rpc", &[]),
                },
                ProfileBinding {
                    id: "structured_shot".to_owned(),
                    profiles: vec![SessionProfile::StructuredShot],
                    transport: expected_transport(
                        "headless",
                        "omp-headless",
                        &[
                            "-p",
                            "--mode",
                            "json",
                            "--output-schema-mode",
                            "strict",
                            "--no-session",
                            "--no-tools",
                            "--no-extensions",
                            "--no-skills",
                            "--no-rules",
                            "--no-context-files",
                            "--no-lsp",
                            "--no-title",
                        ],
                    ),
                },
            ]
        } else {
            let profiles = if id == "codex" {
                vec![SessionProfile::Agentic, SessionProfile::StructuredShot]
            } else {
                vec![SessionProfile::Agentic]
            };
            vec![ProfileBinding {
                id: "agentic".to_owned(),
                profiles,
                transport: expected_transport(transport, recipe, args),
            }]
        };
        assert_eq!(entry.bindings, expected_bindings, "{id}");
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

#[test]
fn builtin_manifest_v2_pins_catalogs_and_omp_routes() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    let entry = |id: &str| {
        manifest
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .unwrap_or_else(|| panic!("missing anchor {id}"))
    };
    let omp = entry("omp");
    assert_eq!(
        omp.bindings,
        vec![
            ProfileBinding {
                id: "acp".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: Transport::Acp {
                    args: vec!["--mode".to_owned(), "acp".to_owned()],
                },
            },
            ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![SessionProfile::PureReasoning],
                transport: Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
            },
            ProfileBinding {
                id: "structured_shot".to_owned(),
                profiles: vec![SessionProfile::StructuredShot],
                transport: Transport::Headless {
                    protocol: "omp-headless".to_owned(),
                    args: [
                        "-p",
                        "--mode",
                        "json",
                        "--output-schema-mode",
                        "strict",
                        "--no-session",
                        "--no-tools",
                        "--no-extensions",
                        "--no-skills",
                        "--no-rules",
                        "--no-context-files",
                        "--no-lsp",
                        "--no-title",
                    ]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                },
            },
        ]
    );
    assert_eq!(
        omp.catalog,
        Some(CatalogBinding {
            binding: "pure_reasoning".to_owned(),
            source: CatalogSource::OmpRpcAvailableModels,
        })
    );
    for (id, binding, source) in [
        ("codex", "agentic", CatalogSource::CodexModelList),
        ("kimi", "agentic", CatalogSource::KimiProviderList),
        ("opencode", "agentic", CatalogSource::OpencodeModels),
        ("dsh", "agentic", CatalogSource::DshDriverProfile),
    ] {
        assert_eq!(
            entry(id).catalog,
            Some(CatalogBinding {
                binding: binding.to_owned(),
                source,
            }),
            "{id}"
        );
    }
}

#[test]
fn native_sdk_schema_accepts_claude_and_dsh() {
    for sdk in ["claude", "dsh", "codex"] {
        let manifest = json!({
            "version": 2,
            "entries": [{
                "id": sdk,
                "command": sdk,
                "bindings": [{
                    "id": "agentic",
                    "profiles": ["agentic"],
                    "transport": {"native_sdk": {"sdk": sdk}}
                }]
            }]
        });
        let parsed = Manifest::parse(&manifest.to_string()).expect("native SDK schema");
        assert_eq!(
            parsed.entries[0].bindings[0].transport,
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
        let manifest = json!({
            "version": 2,
            "entries": [{
                "id": "invalid",
                "bindings": [{
                    "id": "agentic",
                    "profiles": ["agentic"],
                    "transport": transport
                }]
            }]
        });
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
    let override_binding = ProfileBinding {
        id: "override".to_owned(),
        profiles: vec![SessionProfile::StructuredShot],
        transport: Transport::Rpc {
            protocol: "override-v1".into(),
            args: vec![],
        },
    };
    let override_catalog = CatalogBinding {
        binding: "override".to_owned(),
        source: CatalogSource::Fixture,
    };
    let override_ = Entry {
        id: builtin.id.clone(),
        display_name: None,
        command: Some("cursor-agent-preview".into()),
        aliases: vec!["preview".into()],
        bindings: vec![override_binding.clone()],
        catalog: Some(override_catalog.clone()),
        probe: Some(Probe {
            shells: vec![ProbeShell::Sh],
        }),
    };

    let merged = builtin.over(&override_).expect("matching ids");
    assert_eq!(merged.display_name, builtin.display_name);
    assert_eq!(merged.command.as_deref(), Some("cursor-agent-preview"));
    assert_eq!(merged.aliases, vec!["preview"]);
    assert_eq!(merged.bindings, vec![override_binding]);
    assert_eq!(merged.catalog, Some(override_catalog));
    assert_eq!(merged.probe.unwrap().shells, vec![ProbeShell::Sh]);

    let empty = Entry {
        id: builtin.id.clone(),
        display_name: None,
        command: None,
        aliases: vec![],
        bindings: vec![],
        catalog: None,
        probe: None,
    };
    assert_eq!(
        builtin.over(&empty).expect("empty override inherits"),
        builtin
    );

    let codex = three_entries().entries.remove(1);
    let inherited_catalog = codex
        .over(&Entry {
            id: codex.id.clone(),
            display_name: None,
            command: None,
            aliases: vec![],
            bindings: vec![],
            catalog: None,
            probe: None,
        })
        .expect("unset catalog inherits");
    assert_eq!(inherited_catalog, codex);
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
            bindings: builtin.bindings.clone(),
            catalog: builtin.catalog.clone(),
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
        r#"{"version": 2, "entries": [{
            "id": "cursor-agent",
            "display_name": "User Cursor",
            "command": "user-cursor",
            "aliases": ["user-agent"],
            "bindings": [{
                "id": "user",
                "profiles": ["agentic"],
                "transport": {"rpc": {"protocol": "user-v1"}}
            }]
        }]}"#,
    )
    .expect("user override");
    let app = Manifest::parse(
        r#"{"version": 2, "entries": [{
            "id": "cursor-agent",
            "display_name": "App Cursor",
            "aliases": [],
            "bindings": [{
                "id": "app",
                "profiles": ["agentic"],
                "transport": {"native_sdk": {"sdk": "codex", "args": ["--app"]}}
            }]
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
        entry.bindings,
        vec![ProfileBinding {
            id: "app".into(),
            profiles: vec![SessionProfile::Agentic],
            transport: Transport::NativeSdk {
                sdk: Sdk::Codex,
                args: vec!["--app".into()],
            },
        }]
    );
    assert_eq!(entry.probe, builtin.entries[0].probe);
}

#[test]
fn resolve_keeps_builtin_order_and_appends_new_ids() {
    let builtin = three_entries();
    let user = Manifest::parse(
        r#"{"version": 2, "entries": [{"id": "user-only", "command": "user-only", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]}]}"#,
    )
    .expect("user entry");
    let app = Manifest::parse(
        r#"{"version": 2, "entries": [{"id": "app-only", "aliases": ["app"], "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]}]}"#,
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
        r#"{"version": 2, "entries": [{"id": "one", "command": "one", "aliases": ["uno", "1"], "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]}]}"#,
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

#[test]
fn json_overrides_inherit_bindings_while_full_parse_stays_strict() {
    let builtin = Discovery::builtin_manifest().expect("builtin manifest");
    let omp_builtin = builtin
        .entries
        .iter()
        .find(|entry| entry.id == "omp")
        .expect("builtin omp entry");
    let omp_bindings = omp_builtin.bindings.clone();

    let field_only = Manifest::parse_overrides(
        r#"{"version": 2, "entries": [{"id": "omp", "display_name": "OMP Override", "command": "omp-override"}]}"#,
    )
    .expect("field-only override parses");
    assert!(field_only.entries[0].bindings.is_empty());
    let resolved = resolve(
        &builtin,
        &Overrides {
            user: Some(field_only),
            app: None,
        },
    )
    .expect("resolve field-only override");
    let omp = resolved
        .normalize("omp-override")
        .expect("renamed omp entry");
    assert_eq!(omp.display_name.as_deref(), Some("OMP Override"));
    assert_eq!(omp.command.as_deref(), Some("omp-override"));
    assert_eq!(omp.bindings, omp_bindings);
    assert_eq!(omp.catalog, omp_builtin.catalog);

    let catalog_only = Manifest::parse_overrides(
        r#"{"version": 2, "entries": [{"id": "omp", "catalog": {"binding": "pure_reasoning", "source": "fixture"}}]}"#,
    )
    .expect("catalog-only override parses");
    assert!(catalog_only.entries[0].bindings.is_empty());
    let resolved = resolve(
        &builtin,
        &Overrides {
            user: None,
            app: Some(catalog_only),
        },
    )
    .expect("resolve catalog-only override");
    let omp = resolved.normalize("omp").expect("omp entry");
    assert_eq!(omp.bindings, omp_bindings);
    assert_eq!(
        omp.catalog,
        Some(CatalogBinding {
            binding: "pure_reasoning".to_owned(),
            source: CatalogSource::Fixture,
        })
    );

    let explicit_empty = Manifest::parse_overrides(
        r#"{"version": 2, "entries": [{"id": "omp", "bindings": [], "display_name": "Inherited"}]}"#,
    )
    .expect("explicit empty bindings override parses");
    let resolved = resolve(
        &builtin,
        &Overrides {
            user: Some(explicit_empty),
            app: None,
        },
    )
    .expect("resolve explicit empty bindings override");
    let omp = resolved.normalize("omp").expect("omp entry");
    assert_eq!(omp.display_name.as_deref(), Some("Inherited"));
    assert_eq!(omp.bindings, omp_bindings);

    for json in [
        r#"{"version": 2, "entries": [{"id": "standalone", "command": "standalone"}]}"#,
        r#"{"version": 2, "entries": [{"id": "standalone", "command": "standalone", "bindings": []}]}"#,
    ] {
        let layer = Manifest::parse_overrides(json).expect("standalone override parses");
        let error = resolve(
            &builtin,
            &Overrides {
                user: Some(layer),
                app: None,
            },
        )
        .expect_err("standalone host without bindings must fail resolve");
        assert!(matches!(error, ManifestError::EmptyBindings(id) if id == "standalone"));
    }

    let missing_bindings =
        Manifest::parse(r#"{"version": 2, "entries": [{"id": "host", "command": "host"}]}"#)
            .expect_err("full parse requires bindings");
    assert!(matches!(missing_bindings, ManifestError::EmptyBindings(id) if id == "host"));

    let empty_bindings = Manifest::parse(
        r#"{"version": 2, "entries": [{"id": "host", "command": "host", "bindings": []}]}"#,
    )
    .expect_err("full parse rejects empty bindings");
    assert!(matches!(empty_bindings, ManifestError::EmptyBindings(id) if id == "host"));

    let unknown_catalog = Manifest::parse(
        r#"{"version": 2, "entries": [{"id": "host", "command": "host", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}], "catalog": {"binding": "missing", "source": "fixture"}}]}"#,
    )
    .expect_err("full parse rejects unknown catalog binding");
    assert!(matches!(unknown_catalog, ManifestError::UnknownCatalogBinding(id) if id == "missing"));
}
