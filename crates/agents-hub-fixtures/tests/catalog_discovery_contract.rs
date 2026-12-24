#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;

use agents_hub::{
    AgentsHub, CatalogBinding, CatalogParser, CatalogSource, CliRecipe, ModelCatalog, ModelInfo,
    ProfileBinding, ProviderInfo, ProviderKind, Refusal, SessionProfile, Transport,
    VerifiedRuntime, readonly_reason,
};

fn write_script(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
    let path = dir.join("catalog-fixture");
    fs::write(&path, format!("#!/bin/sh\n{body}")).expect("write fixture script");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod fixture script");
    path
}

async fn run_recipe(
    script_body: &str,
    recipes: Vec<CliRecipe>,
) -> Result<ModelCatalog, agents_hub::Refused> {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = write_script(dir.path(), script_body);
    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Acp { args: Vec::new() },
    )];
    let catalog = Some(
        CatalogBinding::new("agentic".to_owned(), CatalogSource::CliRecipe).with_recipes(recipes),
    );
    let runtime = VerifiedRuntime::verify("fixture".to_owned(), bindings, catalog, &script)
        .expect("verify fixture script");
    let hub = AgentsHub::with_drivers(Vec::new(), dir.path());
    let handle = hub.registry().issue(runtime);
    hub.list_models(&handle).await
}

fn output_script(output: &str) -> String {
    format!("cat <<'CATALOG_OUTPUT'\n{output}\nCATALOG_OUTPUT\n")
}

#[test]
fn sanitizer_keeps_valid_models_with_invalid_optional_fields_and_counts_drops() {
    let catalog = ModelCatalog::customizable(
        CatalogSource::CliRecipe,
        vec![
            ProviderInfo::new(
                "gateway".to_owned(),
                vec![
                    ModelInfo::new(
                        "valid-model".to_owned(),
                        Some("bad api label".to_owned()),
                        Some("not-a-url".to_owned()),
                    )
                    .with_display_name(Some("Valid Model".to_owned()))
                    .with_description(Some("Safe description".to_owned()))
                    .with_capabilities(vec!["chat".to_owned(), "api_key".to_owned()]),
                ],
            ),
            ProviderInfo::new(
                "sk-proj-abcdef".to_owned(),
                vec![
                    ModelInfo::new("removed-a".to_owned(), None, None),
                    ModelInfo::new("removed-b".to_owned(), None, None),
                ],
            ),
            ProviderInfo::new(
                "other".to_owned(),
                vec![
                    ModelInfo::new("kept-model".to_owned(), None, None),
                    ModelInfo::new("bad model id".to_owned(), None, None),
                ],
            ),
            ProviderInfo::new(
                "fake-host-managed".to_owned(),
                vec![ModelInfo::new("removed-hm".to_owned(), None, None)],
            )
            .with_kind(ProviderKind::HostManaged),
            ProviderInfo::new("empty".to_owned(), Vec::new()),
        ],
    )
    .sanitized();

    assert_eq!(
        catalog
            .providers
            .iter()
            .map(|provider| provider.id.as_str())
            .collect::<Vec<_>>(),
        vec!["gateway", "other"]
    );
    let model = &catalog.providers[0].models[0];
    assert_eq!(model.model_id, "valid-model");
    assert!(model.api.is_none());
    assert!(model.base_url.is_none());
    assert_eq!(model.display_name.as_deref(), Some("Valid Model"));
    assert_eq!(model.description.as_deref(), Some("Safe description"));
    assert_eq!(model.capabilities, vec!["chat"]);
    // 1 invalid provider + 2 models, 1 invalid model, 1 kind mismatch + 1 model,
    // 1 empty provider = 7.
    assert_eq!(catalog.dropped_count, 7);
    let encoded = serde_json::to_string(&catalog).expect("serialize catalog");
    assert!(!encoded.contains("sk-proj-abcdef"));
}

#[test]
fn sanitizer_passes_harmless_names_and_blocks_credential_red_lines() {
    let long_lowercase = "a".repeat(40);
    let harmless = [
        "gpt-token",
        "auth0-model",
        "keygen",
        "my-auth-gateway",
        "gpt-5.4",
        long_lowercase.as_str(),
    ];
    let providers = harmless
        .iter()
        .map(|name| {
            ProviderInfo::new(
                (*name).to_owned(),
                vec![ModelInfo::new("openai/gpt-token".to_owned(), None, None)],
            )
        })
        .collect();
    let catalog = ModelCatalog::customizable(CatalogSource::CliRecipe, providers).sanitized();
    assert_eq!(catalog.providers.len(), harmless.len());
    assert_eq!(catalog.dropped_count, 0);

    let credential_names = [
        "token",
        "auth",
        "key",
        "to-ken",
        "pass.word",
        "be-arer",
        "sk-proj-abcdef",
        "ghp_x",
        "AKIA",
        "eyJaaaaaaaaaaaaaa",
        "user:pass@gateway.example",
        "https://host",
    ];
    let providers = credential_names
        .iter()
        .map(|name| {
            ProviderInfo::new(
                (*name).to_owned(),
                vec![ModelInfo::new("model".to_owned(), None, None)],
            )
        })
        .collect();
    let catalog = ModelCatalog::customizable(CatalogSource::CliRecipe, providers).sanitized();
    assert!(catalog.providers.is_empty());
    assert_eq!(catalog.dropped_count, credential_names.len() * 2);

    let model_cases = [
        ("openai/token", false),
        ("openai/auth", false),
        ("openai/to-ken", false),
        ("openai/access:token", false),
        ("openai/gpt-token", true),
        (long_lowercase.as_str(), true),
    ];
    for (model_id, should_keep) in model_cases {
        let catalog = ModelCatalog::customizable(
            CatalogSource::CliRecipe,
            vec![ProviderInfo::new(
                "provider".to_owned(),
                vec![ModelInfo::new(model_id.to_owned(), None, None)],
            )],
        )
        .sanitized();
        assert_eq!(
            catalog.providers.len(),
            usize::from(should_keep),
            "model id {model_id}"
        );
        assert_eq!(catalog.dropped_count, usize::from(!should_keep) * 2);
    }
}

#[test]
fn sanitizer_completes_defaults_and_never_names_harness_as_provider() {
    let real = ProviderInfo::new(
        "real".to_owned(),
        vec![
            ModelInfo::new("model-a".to_owned(), None, None),
            ModelInfo::new("model-b".to_owned(), None, None).with_is_default(true),
        ],
    )
    .with_is_default(true);
    let host_managed = ProviderInfo::host_managed(vec![
        ModelInfo::new("host-model".to_owned(), None, None).with_is_default(true),
    ]);
    let catalog = ModelCatalog::customizable(CatalogSource::CliRecipe, vec![real, host_managed])
        .with_harness_id("my-harness")
        .with_default_provider(Some("removed-provider".to_owned()))
        .with_default_model(Some("removed-model".to_owned()))
        .sanitized();
    assert_eq!(catalog.harness_id, "my-harness");
    assert_eq!(catalog.default_provider.as_deref(), Some("real"));
    assert_eq!(catalog.default_model.as_deref(), Some("model-b"));
    assert_eq!(catalog.providers[1].id, ProviderInfo::HOST_MANAGED_ID);
    assert_eq!(catalog.providers[1].kind, ProviderKind::HostManaged);
    assert!(!catalog.providers[1].is_default);
    assert!(!catalog.providers[1].can_edit);
    assert_ne!(catalog.providers[1].id, catalog.harness_id);

    let host_only = ModelCatalog::readonly(
        CatalogSource::CliRecipe,
        vec![ProviderInfo::host_managed(vec![
            ModelInfo::new("host-model".to_owned(), None, None).with_is_default(true),
        ])],
        readonly_reason::HOST_MANAGED_DESTINATION,
    )
    .with_default_provider(Some(ProviderInfo::HOST_MANAGED_ID.to_owned()))
    .sanitized();
    assert!(host_only.default_provider.is_none());
    assert_eq!(host_only.default_model.as_deref(), Some("host-model"));
}

#[tokio::test]
async fn hub_runs_json_and_lines_slash_recipes_as_real_catalogs() {
    let json_output = r#"{
  "providers": {
    "managed:kimi-code": {
      "baseUrl": "https://api.kimi.example/v1",
      "type": "managed",
      "apiKey": "secret-key-sentinel"
    }
  },
  "models": {
    "managed:kimi-code/kimi-k2": {
      "provider": "managed:kimi-code",
      "model": "kimi-k2",
      "displayName": "Kimi K2",
      "maxContextSize": 128000,
      "capabilities": ["chat"],
      "supportEfforts": ["low", "high"],
      "defaultEffort": "high",
      "apiKey": "secret-key-sentinel"
    }
  }
}"#;
    let catalog = run_recipe(
        &output_script(json_output),
        vec![CliRecipe::new(
            vec![
                "provider".to_owned(),
                "list".to_owned(),
                "--json".to_owned(),
            ],
            CatalogParser::JsonProviderModels,
        )],
    )
    .await
    .expect("json provider recipe");
    assert_eq!(catalog.source, CatalogSource::CliRecipe);
    assert!(catalog.customizable);
    assert_eq!(catalog.harness_id, "fixture");
    let provider = &catalog.providers[0];
    assert_eq!(provider.id, "managed:kimi-code");
    assert_eq!(provider.kind, ProviderKind::Real);
    assert_eq!(provider.provider_type.as_deref(), Some("managed"));
    assert_eq!(
        provider.base_url.as_deref(),
        Some("https://api.kimi.example/v1")
    );
    let model = &provider.models[0];
    assert_eq!(model.model_id, "kimi-k2");
    assert_eq!(model.display_name.as_deref(), Some("Kimi K2"));
    assert_eq!(model.context_window, Some(128_000));
    assert_eq!(model.capabilities, vec!["chat"]);
    assert_eq!(model.reasoning_efforts, vec!["low", "high"]);
    assert_eq!(model.default_reasoning_effort.as_deref(), Some("high"));
    let encoded = serde_json::to_string(&catalog).expect("serialize catalog");
    assert!(!encoded.contains("secret-key-sentinel"));

    let catalog = run_recipe(
        &output_script("openai/gpt-5.4\nopenai/gpt-5.4-mini\n"),
        vec![CliRecipe::new(
            vec!["models".to_owned()],
            CatalogParser::LinesSlash,
        )],
    )
    .await
    .expect("lines slash recipe");
    assert!(catalog.customizable);
    assert_eq!(catalog.providers[0].id, "openai");
    assert_eq!(catalog.providers[0].kind, ProviderKind::Real);
    assert_eq!(catalog.providers[0].models.len(), 2);
}

#[tokio::test]
async fn hub_runs_host_managed_recipes_as_readonly_catalogs() {
    let catalog = run_recipe(
        &output_script("model-a\nmodel-b\n"),
        vec![
            CliRecipe::new(
                vec!["--list-models".to_owned()],
                CatalogParser::FlatModelLines,
            )
            .with_provider_kind(ProviderKind::HostManaged),
        ],
    )
    .await
    .expect("flat model recipe");
    assert!(!catalog.customizable);
    assert_eq!(
        catalog.readonly_reason.as_deref(),
        Some(readonly_reason::HOST_MANAGED_DESTINATION)
    );
    assert_eq!(catalog.harness_id, "fixture");
    let provider = &catalog.providers[0];
    assert_eq!(provider.id, ProviderInfo::HOST_MANAGED_ID);
    assert_eq!(provider.kind, ProviderKind::HostManaged);
    assert!(!provider.can_edit);
    assert!(catalog.default_provider.is_none());

    let catalog = run_recipe(
        &output_script("model-a\tModel A\nmodel-b\tModel B\n"),
        vec![
            CliRecipe::new(vec!["models".to_owned()], CatalogParser::TsvModelDisplay)
                .with_provider_kind(ProviderKind::HostManaged),
        ],
    )
    .await
    .expect("tsv recipe");
    assert_eq!(catalog.providers[0].kind, ProviderKind::HostManaged);
    assert_eq!(
        catalog.providers[0].models[0].display_name.as_deref(),
        Some("Model A")
    );

    let catalog = run_recipe(
        &output_script(
            "Available models\n\nauto - Auto (current, default)\nfast - Fast (current)\nbeta - Beta (beta)\n",
        ),
        vec![CliRecipe::new(
            vec!["models".to_owned()],
            CatalogParser::DashModelDisplay,
        )
        .with_provider_kind(ProviderKind::HostManaged)],
    )
    .await
    .expect("dash recipe");
    assert!(!catalog.customizable);
    assert_eq!(catalog.providers[0].kind, ProviderKind::HostManaged);
    assert_eq!(catalog.default_model.as_deref(), Some("auto"));
    assert_eq!(
        catalog.providers[0].models[0].display_name.as_deref(),
        Some("Auto")
    );
    assert!(catalog.providers[0].models[0].is_default);
    assert!(catalog.providers[0].models[1].is_default);
    assert!(!catalog.providers[0].models[2].is_default);
    assert_eq!(
        catalog.providers[0].models[2].display_name.as_deref(),
        Some("Beta (beta)")
    );
}

#[tokio::test]
async fn hub_runs_pi_table_recipe_with_rich_columns() {
    let output = "\
provider       model                     context  max-out  thinking  images
deepseek       deepseek-flash            200K     384K     yes       yes
deepseek       deepseek-v4-pro           1.0M     1M       no        no
minimax        MiniMax-M2.7              204.8K   131.1K   yes       no
";
    let catalog = run_recipe(
        &output_script(output),
        vec![CliRecipe::new(
            vec!["--list-models".to_owned()],
            CatalogParser::PiListModels,
        )],
    )
    .await
    .expect("pi table recipe");
    assert_eq!(catalog.source, CatalogSource::CliRecipe);
    assert!(catalog.customizable);
    assert_eq!(
        catalog
            .providers
            .iter()
            .map(|provider| provider.id.as_str())
            .collect::<Vec<_>>(),
        vec!["deepseek", "minimax"]
    );
    assert!(
        catalog
            .providers
            .iter()
            .all(|provider| provider.kind == ProviderKind::Real)
    );
    let flash = &catalog.providers[0].models[0];
    assert_eq!(flash.model_id, "deepseek-flash");
    assert_eq!(flash.context_window, Some(200_000));
    assert_eq!(flash.max_output_tokens, Some(384_000));
    assert_eq!(flash.capabilities, vec!["reasoning"]);
    assert_eq!(flash.input_modalities, vec!["image"]);
    let minimax = &catalog.providers[1].models[0];
    assert_eq!(minimax.context_window, Some(204_800));
    assert_eq!(minimax.max_output_tokens, Some(131_100));
}

#[tokio::test]
async fn hub_classifies_stderr_auth_failure_without_leaking_child_output() {
    let script = "printf 'Error: Not Authenticated for /secret/host/path\\n' >&2\nexit 1\n";
    let recipe = CliRecipe::new(vec!["models".to_owned()], CatalogParser::FlatModelLines)
        .with_provider_kind(ProviderKind::HostManaged)
        .with_auth_error_markers(vec!["not authenticated".to_owned()]);
    let refused = run_recipe(script, vec![recipe])
        .await
        .expect_err("auth failure refuses");
    assert_eq!(refused.code, Refusal::HostAuthUnavailable);
    assert_eq!(
        refused.message,
        "catalog host authentication is unavailable"
    );
    assert!(!refused.message.contains("/secret/host/path"));
    assert!(!refused.message.contains("Not Authenticated"));
}

#[tokio::test]
async fn hub_tries_recipes_in_order_and_returns_the_last_refusal() {
    let script =
        "if [ \"$1\" = \"good\" ]; then printf 'openai/gpt-5\\n'; else printf 'malformed\\n'; fi\n";
    let first = CliRecipe::new(vec!["bad".to_owned()], CatalogParser::LinesSlash);
    let second = CliRecipe::new(vec!["good".to_owned()], CatalogParser::LinesSlash);
    let catalog = run_recipe(script, vec![first.clone(), second])
        .await
        .expect("second recipe succeeds");
    assert_eq!(catalog.providers[0].id, "openai");

    let last = CliRecipe::new(vec!["bad".to_owned()], CatalogParser::TsvModelDisplay)
        .with_provider_kind(ProviderKind::HostManaged);
    let refused = run_recipe(script, vec![first, last])
        .await
        .expect_err("all recipes fail");
    assert_eq!(refused.code, Refusal::ProtocolError);
    assert_eq!(
        refused.message,
        "tsv model catalog output has no valid models"
    );
}

#[tokio::test]
async fn hub_recipe_reports_dropped_count_for_sanitized_entries() {
    let catalog = run_recipe(
        &output_script("good\tGood\nbad model\tapi_key\n"),
        vec![
            CliRecipe::new(vec!["models".to_owned()], CatalogParser::TsvModelDisplay)
                .with_provider_kind(ProviderKind::HostManaged),
        ],
    )
    .await
    .expect("tsv recipe with an invalid entry");
    assert_eq!(catalog.dropped_count, 1);
    let provider = &catalog.providers[0];
    assert_eq!(provider.models.len(), 1);
    assert_eq!(provider.models[0].model_id, "good");
    assert_eq!(provider.models[0].display_name.as_deref(), Some("Good"));
}
