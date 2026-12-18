use agents_hub::Refusal;
use agents_hub_nshm::{AgentsHub, RefusalCode};
use nsh_core::element::description::{ExportKind, SetDescription};

fn declarations() -> SetDescription {
    SetDescription::of(&agents_hub_nshm::registry()).expect("one specifier")
}

#[test]
fn exposes_only_the_documented_agents_hub_class() {
    let set = declarations();
    assert_eq!(set.specifier, "agents-hub");
    assert!(set.undocumented.is_empty(), "{:?}", set.undocumented);
    assert_eq!(
        set.exports_of(ExportKind::Class).collect::<Vec<_>>(),
        ["AgentsHub", "Session"]
    );
    assert_eq!(set.exports.len(), 2);
}

#[test]
fn declarations_are_opaque_and_forbid_host_control() {
    let set = declarations();
    for signature in [
        "static refusalCodes(): (RefusalCode)[];",
        "static capabilityNames(): (string)[];",
        "static parseRuntime(token: string): RuntimeView | null",
        "static parseRefusal(error: unknown): RefusalView | null",
        "listModels(runtime: RuntimeView): Promise<ModelCatalogView>",
    ] {
        assert!(
            set.declarations.contains(signature),
            "missing signature {signature:?} in:\n{}",
            set.declarations
        );
    }
    for word in [
        "command",
        "shell",
        "path",
        "exec",
        "spawn",
        "environ",
        "credential",
        "pid",
    ] {
        assert!(
            !set.declarations.contains(word),
            "forbidden word {word:?} in:\n{}",
            set.declarations
        );
    }
    assert!(AgentsHub::refusal_codes().len() == Refusal::ALL.len());
    assert!(AgentsHub::capability_names().len() == 7);
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn probe_reports_the_verified_registry_entry_id() {
    use agents_hub_nshm::{AgentsHub, OpenOptions};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let fixture = view
        .runtimes
        .into_iter()
        .find(|runtime| runtime.entry == "fixture-scripted")
        .expect("scripted runtime");
    let probed = AgentsHub::probe(instance.clone(), fixture.clone())
        .await
        .expect("probe");
    assert_eq!(probed.runtime.handle, fixture.handle);
    assert_eq!(probed.runtime.entry, "fixture-scripted");
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn discover_adaptations_cover_manifest_entries_and_fixture() {
    use agents_hub::discovery::Discovery;
    use agents_hub_nshm::OpenOptions;
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    assert!(view.adaptations.len() > manifest.entries.len());
    for (entry, adaptation) in manifest.entries.iter().zip(&view.adaptations) {
        assert_eq!(adaptation.entry, entry.id);
    }
    let scripted = view
        .adaptations
        .iter()
        .find(|adaptation| adaptation.entry == "fixture-scripted")
        .expect("fixture adaptation");
    assert_eq!(
        (scripted.status.as_str(), scripted.reason.as_str()),
        ("ready", "none")
    );
    let expected: Vec<(String, String)> = manifest
        .probe_commands()
        .into_iter()
        .map(|(entry_id, spelling)| (spelling, entry_id))
        .collect();
    let observed: Vec<(String, String)> = view
        .spellings
        .iter()
        .map(|row| (row.spelling.clone(), row.entry.clone()))
        .collect();
    assert_eq!(observed, expected);
    assert!(
        view.spellings
            .iter()
            .any(|row| row.spelling == "claude-code" && row.entry == "claude")
    );
    AgentsHub::close(instance).await.expect("close hub");
}

#[test]
fn discovery_view_documents_opaque_buckets() {
    let declarations = declarations().declarations;
    for field in [
        "notInstalled: (string)[]",
        "probeFailed: (string)[]",
        "untrusted: (string)[]",
        "adaptations: (AdaptationView)[]",
        "spellings: (SpellingView)[]",
    ] {
        assert!(
            declarations.contains(field),
            "missing discovery field {field}:\n{declarations}"
        );
    }
    assert!(
        !declarations.contains("detected:"),
        "detected bucket must be removed:\n{declarations}"
    );
}

#[test]
fn contract_view_carries_static_permission_mode_without_callbacks() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<agents_hub_nshm::ContractView>();
    assert_send_sync::<agents_hub_nshm::PermissionMode>();
    let declarations = declarations().declarations;
    assert!(declarations.contains("export type PermissionMode = \"denyAll\" | \"allowAll\";"));
    assert!(declarations.contains("permissionMode?: PermissionMode | null;"));
    for removed in [
        "PolicyCallback",
        "PermissionRequestView",
        "PermissionDecisionView",
    ] {
        assert!(!declarations.contains(removed));
    }
    let absent: agents_hub_nshm::ContractView =
        nsh_core::element::from_json(&serde_json::json!({"profile": "agentic"}))
            .expect("absent mode");
    assert!(absent.permission_mode.is_none());
    let allow: agents_hub_nshm::ContractView = nsh_core::element::from_json(
        &serde_json::json!({"profile": "agentic", "permissionMode": "allowAll"}),
    )
    .expect("allow all");
    assert_eq!(
        allow.permission_mode,
        Some(agents_hub_nshm::PermissionMode::AllowAll)
    );
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(
        &serde_json::json!({"profile": "agentic", "permissionMode": "bogus"}),
    )
    .expect_err("unknown permission mode must fail");
    assert!(
        error.0.contains("permissionMode"),
        "unexpected: {}",
        error.0
    );
    assert!(error.0.contains("one of"), "unexpected: {}", error.0);
}

#[test]
fn session_options_and_one_shot_views_parse_strictly() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<agents_hub_nshm::ModelSelectionView>();
    assert_send_sync::<agents_hub_nshm::TurnRequestView>();
    let declarations = declarations().declarations;
    for field in [
        "export interface ModelSelectionView {",
        "provider?: string | null;",
        "modelId: string;",
        "cwd?: string | null;",
        "timeoutMs?: number | null;",
        "model?: ModelSelectionView | null;",
        "deadlineMs?: number | null;",
    ] {
        assert!(
            declarations.contains(field),
            "missing session declaration {field}:\n{declarations}"
        );
    }
    let contract: agents_hub_nshm::ContractView =
        nsh_core::element::from_json(&serde_json::json!({
            "profile": "one_shot",
            "cwd": "/tmp/session",
            "timeoutMs": 1500,
            "model": {"provider": "provider", "modelId": "model"}
        }))
        .expect("options contract");
    assert_eq!(contract.cwd.as_deref(), Some("/tmp/session"));
    assert_eq!(contract.timeout_ms, Some(1500));
    assert_eq!(
        contract.model,
        Some(agents_hub_nshm::ModelSelectionView {
            provider: Some("provider".to_owned()),
            model_id: "model".to_owned(),
        })
    );
    let request: agents_hub_nshm::TurnRequestView =
        nsh_core::element::from_json(&serde_json::json!({
            "profile": "one_shot",
            "prompt": "task",
            "outputSchema": {"type": "object"},
            "deadlineMs": 900
        }))
        .expect("one-shot request");
    assert_eq!(request.deadline_ms, Some(900));
    assert_eq!(
        request.output_schema,
        Some(serde_json::json!({"type": "object"}))
    );
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(
        &serde_json::json!({"profile": "agentic", "timeoutMs": 1.5}),
    )
    .expect_err("fractional duration must fail");
    assert!(error.0.contains("timeoutMs"), "unexpected: {}", error.0);
    let error =
        nsh_core::element::from_json::<agents_hub_nshm::TurnRequestView>(&serde_json::json!({
            "profile": "one_shot",
            "prompt": "task",
            "deadlineMs": -1
        }))
        .expect_err("negative deadline must fail");
    assert!(error.0.contains("deadlineMs"), "unexpected: {}", error.0);
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn permission_mode_on_pure_reasoning_is_invalid_input() {
    use agents_hub_nshm::{AgentsHub, ContractView, OpenOptions, PermissionMode};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let runtime = view
        .runtimes
        .into_iter()
        .find(|runtime| runtime.entry == "fixture-scripted")
        .expect("scripted runtime");
    let error = match AgentsHub::open_session(
        instance.clone(),
        runtime,
        ContractView {
            profile: "pure_reasoning".to_owned(),
            permission_mode: Some(PermissionMode::AllowAll),
            cwd: None,
            timeout_ms: None,
            model: None,
        },
    )
    .await
    {
        Ok(_) => panic!("mode on pure reasoning must be refused"),
        Err(error) => error,
    };
    assert_eq!(error.code(), Some("INVALID_INPUT"));
    AgentsHub::close(instance).await.expect("close hub");
}

#[test]
fn runtime_tokens_are_opaque_and_shape_checked() {
    for token in [
        "rt_00000000000000000000000000000000",
        "rt_0123456789abcdef0123456789abcdef",
    ] {
        let view = AgentsHub::parse_runtime(token.to_owned()).expect("runtime shape");
        assert_eq!(view.handle, token);
    }
    for token in [
        "",
        "rt_",
        "rt_0123456789abcdef0123456789abcde",
        "rt_0123456789abcdef0123456789abcdef0",
        "rt_0123456789abcdef0123456789abcdeg",
        "rt_0123456789ABCDEF0123456789ABCDEF",
        "ses_0123456789abcdef0123456789abcdef",
        "/tmp/rt_0123456789abcdef0123456789abcdef",
    ] {
        assert!(
            AgentsHub::parse_runtime(token.to_owned()).is_none(),
            "accepted invalid token {token:?}"
        );
    }
}

#[test]
fn refusal_probes_require_a_known_code_and_message() {
    let view = AgentsHub::parse_refusal(agents_hub_nshm::RefusalProbe {
        code: "UNKNOWN_RUNTIME".to_owned(),
        message: "unknown runtime handle".to_owned(),
    })
    .expect("known refusal");
    assert_eq!(view.code, RefusalCode::UnknownRuntime);
    assert_eq!(view.message, "unknown runtime handle");
    assert!(
        AgentsHub::parse_refusal(agents_hub_nshm::RefusalProbe {
            code: "NOT_A_CODE".to_owned(),
            message: "detail".to_owned(),
        })
        .is_none()
    );
}

#[test]
fn refusal_codes_match_the_kernel_one_to_one() {
    let codes = AgentsHub::refusal_codes();
    assert_eq!(codes.len(), Refusal::ALL.len());
    assert_eq!(codes.len(), 24);
    for (code, refusal) in codes.iter().zip(Refusal::ALL) {
        assert_eq!(code.as_str(), refusal.as_str());
        assert_eq!(Refusal::parse(code.as_str()), Some(*refusal));
    }
}

#[test]
fn refusal_conversion_preserves_code_and_detail() {
    let error = agents_hub_nshm::refusal_to_js_error(Refusal::InvalidInput.into());
    assert_eq!(error.message(), "invalid input");
    let nsh_core::element::JsError::Fields(fields) = error else {
        panic!("refusal conversion must attach fields");
    };
    assert_eq!(
        fields.field("code"),
        Some(&serde_json::json!("INVALID_INPUT"))
    );
}

struct JsonTestHost {
    values: std::cell::RefCell<Vec<serde_json::Value>>,
}

impl JsonTestHost {
    fn new() -> Self {
        Self {
            values: std::cell::RefCell::new(Vec::new()),
        }
    }

    fn put(&self, value: serde_json::Value) -> nsh_core::element::JsRaw {
        let mut values = self.values.borrow_mut();
        values.push(value);
        nsh_core::element::JsRaw([(values.len() - 1) as u64, 0])
    }

    fn get(&self, raw: nsh_core::element::JsRaw) -> serde_json::Value {
        self.values.borrow()[raw.0[0] as usize].clone()
    }
}

impl nsh_core::element::JsHost for JsonTestHost {
    fn kind(&self, _v: nsh_core::element::JsRaw) -> nsh_core::element::JsKind {
        unimplemented!()
    }
    fn bool(&self, _v: nsh_core::element::JsRaw) -> Option<bool> {
        unimplemented!()
    }
    fn number(&self, _v: nsh_core::element::JsRaw) -> Option<f64> {
        unimplemented!()
    }
    fn string(&self, _v: nsh_core::element::JsRaw) -> Option<String> {
        unimplemented!()
    }
    fn bytes(&self, _v: nsh_core::element::JsRaw) -> Option<Vec<u8>> {
        unimplemented!()
    }
    fn len(
        &self,
        _v: nsh_core::element::JsRaw,
    ) -> Result<Option<usize>, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn index(
        &self,
        _v: nsh_core::element::JsRaw,
        _i: usize,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn field(
        &self,
        _v: nsh_core::element::JsRaw,
        _key: &str,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn keys(
        &self,
        _v: nsh_core::element::JsRaw,
    ) -> Result<Vec<String>, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn date(&self, _v: nsh_core::element::JsRaw) -> Option<f64> {
        unimplemented!()
    }
    fn to_json(
        &self,
        v: nsh_core::element::JsRaw,
    ) -> Result<nsh_core::JsonValue, nsh_core::element::PropError> {
        Ok(self.get(v))
    }
    fn describe(&self, _v: nsh_core::element::JsRaw) -> String {
        unimplemented!()
    }
    fn style(
        &self,
        _v: nsh_core::element::JsRaw,
    ) -> Result<nsh_core::StylePatch, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn node(&self, _v: nsh_core::element::JsRaw) -> Option<nsh_core::NodeId> {
        unimplemented!()
    }
    fn node_value(&self, _id: nsh_core::NodeId) -> nsh_core::element::JsRaw {
        unimplemented!()
    }
    fn instance(
        &self,
        _v: nsh_core::element::JsRaw,
    ) -> Option<std::rc::Rc<dyn nsh_core::element::ClassInstance>> {
        unimplemented!()
    }
    fn callback(
        &self,
        _v: nsh_core::element::JsRaw,
    ) -> Option<std::rc::Rc<dyn nsh_core::element::CallbackHandle>> {
        unimplemented!()
    }
    fn free(&self, _v: nsh_core::element::JsRaw) {}
    fn undefined(&self) -> nsh_core::element::JsRaw {
        self.put(serde_json::Value::Null)
    }
    fn null(&self) -> nsh_core::element::JsRaw {
        self.put(serde_json::Value::Null)
    }
    fn new_bool(&self, b: bool) -> nsh_core::element::JsRaw {
        self.put(serde_json::Value::Bool(b))
    }
    fn new_number(&self, n: f64) -> nsh_core::element::JsRaw {
        self.put(serde_json::json!(n))
    }
    fn new_string(
        &self,
        s: &str,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        Ok(self.put(serde_json::Value::String(s.to_owned())))
    }
    fn new_bytes(
        &self,
        _bytes: &[u8],
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn new_date(
        &self,
        _millis: f64,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn new_array(
        &self,
        items: Vec<nsh_core::element::JsRaw>,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        let values: Vec<serde_json::Value> = items.into_iter().map(|item| self.get(item)).collect();
        Ok(self.put(serde_json::Value::Array(values)))
    }
    fn new_object(&self) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        Ok(self.put(serde_json::Value::Object(serde_json::Map::new())))
    }
    fn set_field(
        &self,
        obj: nsh_core::element::JsRaw,
        key: &str,
        value: nsh_core::element::JsRaw,
    ) -> Result<(), nsh_core::element::PropError> {
        let mut values = self.values.borrow_mut();
        let field = values
            .get(value.0[0] as usize)
            .cloned()
            .expect("field value");
        let target = values.get_mut(obj.0[0] as usize).expect("object slot");
        let Some(map) = target.as_object_mut() else {
            panic!("set_field on a non-object");
        };
        map.insert(key.to_owned(), field);
        Ok(())
    }
    fn json(
        &self,
        v: &nsh_core::JsonValue,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        Ok(self.put(v.clone()))
    }
    fn wrap(
        &self,
        _instance: std::rc::Rc<dyn nsh_core::element::ClassInstance>,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn arg(&self, _i: usize) -> nsh_core::element::JsRaw {
        unimplemented!()
    }
    fn this(&self) -> nsh_core::element::JsRaw {
        unimplemented!()
    }
    fn construct(
        &self,
        _instance: std::rc::Rc<dyn nsh_core::element::ClassInstance>,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
}

fn to_json<T: nsh_core::element::JsValue>(value: &T) -> serde_json::Value {
    let host = JsonTestHost::new();
    let raw = nsh_core::element::JsValue::to_js(value, &host)
        .expect("encode JS value")
        .into_raw();
    host.get(raw)
}

#[test]
fn model_catalog_view_serializes_without_host_details() {
    use agents_hub_nshm::{ModelCatalogView, ModelView, ProviderView};

    let view = ModelCatalogView {
        providers: vec![ProviderView {
            id: "fixture".to_owned(),
            models: vec![ModelView {
                model_id: "fixture-model".to_owned(),
                api: Some("fixture".to_owned()),
                base_url: Some("https://fixture.invalid".to_owned()),
            }],
        }],
        source: "fixture".to_owned(),
        customizable: false,
        readonly_reason: Some("fixture_managed_destination".to_owned()),
    };
    let json = to_json(&view);
    assert_eq!(json["providers"][0]["id"], "fixture");
    assert_eq!(
        json["providers"][0]["models"][0]["modelId"],
        "fixture-model"
    );
    assert_eq!(json["providers"][0]["models"][0]["api"], "fixture");
    assert_eq!(
        json["providers"][0]["models"][0]["baseUrl"],
        "https://fixture.invalid"
    );
    assert_eq!(json["source"], "fixture");
    assert_eq!(json["customizable"], false);
    assert_eq!(json["readonlyReason"], "fixture_managed_destination");

    let text = json.to_string();
    let without_url = text.replace("https://fixture.invalid", "");
    assert!(
        !without_url.contains('/'),
        "unexpected path separator in catalog:\n{text}"
    );
    assert!(!text.contains("--"), "unexpected flag in catalog:\n{text}");
    for name in ["HOME", "PATH", "SHELL", "USER", "TMPDIR"] {
        assert!(
            !text.contains(name),
            "environment name {name} leaked into catalog:\n{text}"
        );
    }
}

#[test]
fn model_catalog_conversion_filters_unsafe_values() {
    use agents_hub::{CatalogSource, ModelCatalog, ModelInfo, ProviderInfo};
    use agents_hub_nshm::{ModelCatalogView, ModelView};

    const KEY_48: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUV";
    let catalog = ModelCatalog::customizable(
        CatalogSource::OmpRpcAvailableModels,
        vec![
            ProviderInfo {
                id: "safe".to_owned(),
                models: vec![
                    ModelInfo {
                        model_id: "safe-model".to_owned(),
                        api: Some("openai-completions".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "openai/gpt-5".to_owned(),
                        api: Some("openai-completions".to_owned()),
                        base_url: Some("https://models.example/api/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "query".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/v1?api_key=secret".to_owned()),
                    },
                    ModelInfo {
                        model_id: "fragment".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/v1#token=secret".to_owned()),
                    },
                    ModelInfo {
                        model_id: "file".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("file://localhost/Users/alice/models".to_owned()),
                    },
                    ModelInfo {
                        model_id: "userinfo".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://user:pass@gateway.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "/Users/alice/private-model".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "credential-api".to_owned(),
                        api: Some("api_key=secret".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "traversal".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/../v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "key-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some(format!("https://gateway.example/api_key/{KEY_48}/v1")),
                    },
                    ModelInfo {
                        model_id: "secret-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/secret/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "password-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/v1/password".to_owned()),
                    },
                    ModelInfo {
                        model_id: "token-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/v1/token".to_owned()),
                    },
                    ModelInfo {
                        model_id: "auth-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/auth/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "bearer-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/v1/bearer".to_owned()),
                    },
                    ModelInfo {
                        model_id: "private-key-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/private_key/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: KEY_48.to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: format!("sk-proj-{KEY_48}"),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "prefixed-api".to_owned(),
                        api: Some(format!("sk-proj-{KEY_48}")),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "credential-word-api".to_owned(),
                        api: Some("secret".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "sk-ant-api03-test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "ghp_test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "gho_test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "ghu_test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "github_pat_test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "xoxb-test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "AKIASyntheticKey".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "ASIASyntheticKey".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "AIzaSyntheticKey".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "ya29.synthetic".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.payload".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                ],
            },
            ProviderInfo {
                id: "/Users/alice".to_owned(),
                models: vec![ModelInfo {
                    model_id: "safe-model".to_owned(),
                    api: Some("openai-completions".to_owned()),
                    base_url: Some("https://alpha.example/v1".to_owned()),
                }],
            },
            ProviderInfo {
                id: KEY_48.to_owned(),
                models: vec![ModelInfo {
                    model_id: "safe-model".to_owned(),
                    api: Some("openai-completions".to_owned()),
                    base_url: Some("https://alpha.example/v1".to_owned()),
                }],
            },
            ProviderInfo {
                id: "api-key".to_owned(),
                models: vec![ModelInfo {
                    model_id: "safe-model".to_owned(),
                    api: Some("openai-completions".to_owned()),
                    base_url: Some("https://alpha.example/v1".to_owned()),
                }],
            },
        ],
    );
    let view: ModelCatalogView = catalog.into();
    assert_eq!(view.providers.len(), 1);
    assert_eq!(view.providers[0].id, "safe");
    assert_eq!(
        view.providers[0].models,
        [
            ModelView {
                model_id: "safe-model".to_owned(),
                api: Some("openai-completions".to_owned()),
                base_url: Some("https://alpha.example/v1".to_owned()),
            },
            ModelView {
                model_id: "openai/gpt-5".to_owned(),
                api: Some("openai-completions".to_owned()),
                base_url: Some("https://models.example/api/v1".to_owned()),
            },
        ]
    );
    let text = to_json(&view).to_string();
    for marker in [
        "alice",
        "api_key",
        "api-key",
        "secret",
        "password",
        "token",
        "credential",
        "bearer",
        "auth",
        "private_key",
        "file://",
        "user:pass",
        "gateway.example",
        "private-model",
        "../",
        KEY_48,
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "github_pat_",
        "xoxb-",
        "AKIA",
        "ASIA",
        "AIza",
        "ya29.",
        "eyJ",
    ] {
        assert!(
            !text.contains(marker),
            "unsafe catalog value leaked ({marker}):\n{text}"
        );
    }
}
