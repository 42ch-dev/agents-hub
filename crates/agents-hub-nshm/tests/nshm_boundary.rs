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
    AgentsHub::close(instance).await.expect("close hub");
}

#[test]
fn discovery_view_documents_detection_only_spellings() {
    let declarations = declarations().declarations;
    for field in [
        "detected: (string)[]",
        "notInstalled: (string)[]",
        "probeFailed: (string)[]",
        "untrusted: (string)[]",
        "adaptations: (AdaptationView)[]",
    ] {
        assert!(
            declarations.contains(field),
            "missing discovery field {field}:\n{declarations}"
        );
    }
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
