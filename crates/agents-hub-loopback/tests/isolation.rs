use agents_hub_dev::{DshApi, DshLoopbackDriver, DshModelConfig};

#[test]
fn loopback_only_configuration_rejects_non_loopback_provider_endpoints() {
    for base_url in [
        "https://api.openai.com/v1",
        "http://192.168.1.1:8080/v1",
        "http://localhost.evil.invalid:8080/v1",
        "http://127.0.0.1/v1",
        "http://user@127.0.0.1:1/v1",
        "http://127.0.0.1:1/v1?query=1",
    ] {
        let error = DshLoopbackDriver::with_model_config(DshModelConfig {
            provider: "loopback".to_owned(),
            model: "loopback-model".to_owned(),
            api: DshApi::OpenAiCompletions,
            base_url: base_url.to_owned(),
        })
        .expect_err("non-loopback endpoint must be refused before spawn");
        assert_eq!(error.code, agents_hub::Refusal::InvalidInput, "{base_url}");
    }
}
