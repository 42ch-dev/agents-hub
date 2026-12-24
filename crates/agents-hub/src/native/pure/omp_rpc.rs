//! `omp --mode rpc` PureReasoning prelude mapping and prompt framing.
//!
//! Rules reimplemented from `../mindcore/apps/mind-viewer/src/reasoning`
//! (Apache-2.0): prelude refusal ordering, JSON `@` escaping and frame shape.

use crate::{Attestation, Destination, PureReasoning, Refusal, Refused, SessionSeal};
use serde_json::{Map, Value};

fn object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

fn string_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

pub(crate) fn readable_base_url(value: &str) -> bool {
    if value.trim() != value || value.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((scheme, rest)) = value.split_once("://") else {
        return false;
    };
    let valid_scheme = scheme
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'));
    if !valid_scheme {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((host, suffix)) = bracketed.split_once(']') else {
            return false;
        };
        if host.is_empty() || host.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        if suffix.is_empty() {
            return true;
        }
        return suffix
            .strip_prefix(':')
            .is_some_and(|port| port.parse::<u16>().is_ok_and(|port| port > 0));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host.is_empty()
        || host.contains(':')
        || host
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '[' | ']'))
    {
        return false;
    }
    match port {
        Some(port) => port.parse::<u16>().is_ok_and(|port| port > 0),
        None => true,
    }
}

/// Parses one omp state model object, requiring every consent field readable.
fn readable_destination(value: &Value) -> Option<Destination> {
    let model = object(value)?;
    let provider = string_field(model, "provider")?;
    let model_id = string_field(model, "id")?;
    let api = string_field(model, "api")?;
    let base_url = string_field(model, "baseUrl")?;
    if provider.trim().is_empty() || model_id.trim().is_empty() || api.trim().is_empty() {
        return None;
    }
    if !readable_base_url(base_url) {
        return None;
    }
    let destination = Destination {
        provider: provider.to_owned(),
        model_id: model_id.to_owned(),
        api: api.to_owned(),
        base_url: base_url.to_owned(),
    };
    destination.is_readable().then_some(destination)
}

/// Reads the `model` provider and id of a `get_state` snapshot as the default
/// destination, ignoring optional fields that may be absent or unreadable.
pub(crate) fn default_destination(state: &Value) -> Option<(String, String)> {
    let model = object(state)?.get("model")?.as_object()?;
    let provider = string_field(model, "provider")?;
    let model_id = string_field(model, "id").or_else(|| string_field(model, "modelId"))?;
    if !crate::catalog::safe_catalog_name(provider)
        || !crate::catalog::safe_catalog_model_id(model_id)
    {
        return None;
    }
    Some((provider.to_owned(), model_id.to_owned()))
}

fn parse_session(state: &Value) -> Option<SessionSeal> {
    let snapshot = object(state)?;
    let system_prompt_len = snapshot
        .get("systemPrompt")
        .and_then(Value::as_array)
        .map(Vec::len);
    let tools_len = snapshot
        .get("dumpTools")
        .and_then(Value::as_array)
        .map(Vec::len);
    let message_count = snapshot.get("messageCount").and_then(Value::as_u64);
    let model = snapshot.get("model").and_then(readable_destination);
    Some(SessionSeal {
        system_prompt_len,
        tools_len,
        message_count,
        model,
    })
}

fn parse_model_list(
    available_models: &Value,
) -> (Option<Vec<Destination>>, Option<Vec<Value>>, bool) {
    let Some(list) = object(available_models)
        .and_then(|response| response.get("models"))
        .and_then(Value::as_array)
    else {
        return (None, None, false);
    };
    if list.len() != 1 {
        return (Some(Vec::new()), Some(list.clone()), false);
    }
    let parsed = readable_destination(&list[0]).map(|model| vec![model]);
    let unreadable = parsed.is_none();
    (parsed, Some(list.clone()), unreadable)
}

/// Maps one `get_state` snapshot and one `get_available_models` response to
/// pre-prompt evidence and validates it against the caller's consent.
///
/// Missing values stay `None` so `Attestation::check_prelude` refuses instead
/// of treating an absent field as an empty or matching value. A sole available
/// model that differs from the session model is mapped to `PROTOCOL_ERROR`
/// (the design-note refusal table) rather than the list-length code.
///
/// # Errors
///
/// Returns the stable refusal code for the first failing prelude step.
pub(crate) fn check_prelude(
    state: &Value,
    available_models: &Value,
    consent: &Destination,
) -> Result<Attestation, Refused> {
    let session = parse_session(state);
    let (models, raw_list, unreadable) = parse_model_list(available_models);
    let attestation = Attestation { session, models };
    let sole_differs_or_unreadable = raw_list.as_ref().is_some_and(|list| list.len() == 1);
    match attestation.check_prelude(consent) {
        Ok(()) => Ok(attestation),
        Err(error)
            if error.code == Refusal::PreludeModelListNotPinned && sole_differs_or_unreadable =>
        {
            if unreadable {
                Err(Refusal::PreludeModelUnreadable.into())
            } else {
                Err(Refusal::ProtocolError.into())
            }
        }
        Err(error) => Err(error),
    }
}

/// Escapes every `@` inside JSON strings as `\u0040`, preserving other bytes.
pub(crate) fn escape_at(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    let mut in_string = false;
    let mut escaped = false;
    for ch in json.chars() {
        if in_string {
            if escaped {
                escaped = false;
                out.push(ch);
            } else if ch == '\\' {
                escaped = true;
                out.push(ch);
            } else if ch == '"' {
                in_string = false;
                out.push(ch);
            } else if ch == '@' {
                out.push_str("\\u0040");
            } else {
                out.push(ch);
            }
        } else {
            if ch == '"' {
                in_string = true;
            }
            out.push(ch);
        }
    }
    out
}

/// Builds one `{instructions, output_schema, ...payload}` frame and its wire
/// encoding, proving the JSON round trip and the absence of a literal `@`.
///
/// # Errors
///
/// Returns `INVALID_INPUT` when the payload is not one JSON object or the
/// encoded message cannot be proven to decode to the frame.
pub(crate) fn encode_prompt(pure: &PureReasoning) -> Result<String, Refused> {
    let mut frame = match serde_json::from_str::<Value>(&pure.prompt) {
        Ok(Value::Object(payload)) => payload,
        _ => {
            let mut payload = Map::new();
            payload.insert("prompt".to_owned(), Value::String(pure.prompt.clone()));
            payload
        }
    };
    // Reserved fields are kernel-owned and cannot be overwritten by payload keys.
    frame.insert(
        "instructions".to_owned(),
        Value::String(pure.instructions.clone().unwrap_or_default()),
    );
    frame.insert("output_schema".to_owned(), pure.output_schema.clone());
    let frame = Value::Object(frame);
    let raw = serde_json::to_string(&frame).map_err(|_| Refusal::InvalidInput)?;
    if !raw.starts_with('{') {
        return Err(Refusal::InvalidInput.into());
    }
    let message = escape_at(&raw);
    if message.contains('@') {
        return Err(Refusal::InvalidInput.into());
    }
    let decoded: Value = serde_json::from_str(&message).map_err(|_| Refusal::InvalidInput)?;
    if decoded != frame || !decoded.is_object() {
        return Err(Refusal::InvalidInput.into());
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use crate::{PureReasoning, Refusal};

    use super::{check_prelude, default_destination, encode_prompt, readable_base_url};
    use serde_json::json;

    fn consent() -> crate::Destination {
        crate::Destination {
            provider: "loopback".into(),
            model_id: "synthetic-model".into(),
            api: "openai-completions".into(),
            base_url: "http://127.0.0.1:43117/v1".into(),
        }
    }

    fn model(id: &str) -> serde_json::Value {
        json!({
            "provider": "loopback",
            "id": id,
            "api": "openai-completions",
            "baseUrl": "http://127.0.0.1:43117/v1"
        })
    }

    fn state() -> serde_json::Value {
        json!({
            "systemPrompt": [],
            "dumpTools": [],
            "messageCount": 0,
            "model": model("synthetic-model")
        })
    }

    fn models() -> serde_json::Value {
        json!({"models": [model("synthetic-model")]})
    }

    #[test]
    fn default_destination_reads_only_safe_provider_and_model_id() {
        assert_eq!(
            default_destination(&state()),
            Some(("loopback".to_owned(), "synthetic-model".to_owned()))
        );
        let model_id_alias = json!({"model": {"provider": "loopback", "modelId": "alias-model"}});
        assert_eq!(
            default_destination(&model_id_alias),
            Some(("loopback".to_owned(), "alias-model".to_owned()))
        );
        for state in [
            json!({}),
            json!({"model": null}),
            json!({"model": {"provider": "", "id": "synthetic-model"}}),
            json!({"model": {"provider": "loopback", "id": ""}}),
            json!({"model": {"provider": "bad provider", "id": "synthetic-model"}}),
            json!({"model": {"provider": "loopback", "id": "../escape"}}),
        ] {
            assert_eq!(default_destination(&state), None, "{state}");
        }
    }

    #[test]
    fn prelude_accepts_the_exact_empty_pinned_state() {
        check_prelude(&state(), &models(), &consent()).expect("matching prelude");
    }

    #[test]
    fn prelude_distinguishes_list_not_pinned_from_a_different_sole_model() {
        let empty = json!({"models": []});
        assert_eq!(
            check_prelude(&state(), &empty, &consent())
                .unwrap_err()
                .code,
            Refusal::PreludeModelListNotPinned
        );
        let different = json!({"models": [model("other-model")]});
        assert_eq!(
            check_prelude(&state(), &different, &consent())
                .unwrap_err()
                .code,
            Refusal::ProtocolError
        );
    }

    #[test]
    fn prelude_rejects_unreadable_models_and_malformed_urls_before_admission() {
        for base_url in [
            "https://:443",
            "https://user@host:443",
            "https://host:0",
            "https://host:65536",
            "https://host:abc",
            "https://",
            "http://",
            "ftp:/host",
            "https://[:::]",
            "https://[::1",
            "https://[]/v1",
            "https://[gggg::1]/v1",
        ] {
            assert!(
                !readable_base_url(base_url),
                "accepted malformed {base_url}"
            );
        }
        for base_url in [
            "http://127.0.0.1:43117/v1",
            "https://host",
            "https://host:443/path",
            "https://[::1]:8443/v1",
        ] {
            assert!(readable_base_url(base_url), "rejected valid {base_url}");
        }
        let mut state_invalid = state();
        state_invalid["model"]["baseUrl"] = json!("https://:443");
        assert_eq!(
            check_prelude(&state_invalid, &models(), &consent())
                .unwrap_err()
                .code,
            Refusal::PreludeModelUnreadable
        );
        let sole_missing_api = json!({"models": [{
            "provider": "loopback",
            "id": "synthetic-model",
            "baseUrl": "http://127.0.0.1:43117/v1"
        }]});
        assert_eq!(
            check_prelude(&state(), &sole_missing_api, &consent())
                .unwrap_err()
                .code,
            Refusal::PreludeModelUnreadable
        );
        let sole_invalid_url = json!({"models": [model_with_url("https://:443")]});
        assert_eq!(
            check_prelude(&state(), &sole_invalid_url, &consent())
                .unwrap_err()
                .code,
            Refusal::PreludeModelUnreadable
        );
        let mut invalid_consent = consent();
        invalid_consent.base_url = "https://[:::]".into();
        let mut invalid_state = state();
        invalid_state["model"]["baseUrl"] = json!("https://[:::]");
        let invalid_models = json!({"models": [model_with_url("https://[:::]")]});
        assert_eq!(
            check_prelude(&invalid_state, &invalid_models, &invalid_consent)
                .unwrap_err()
                .code,
            Refusal::PreludeModelUnreadable
        );
        let mut valid_consent = consent();
        valid_consent.base_url = "https://[::1]:8443/v1".into();
        let mut valid_state = state();
        valid_state["model"]["baseUrl"] = json!("https://[::1]:8443/v1");
        let valid_models = json!({"models": [model_with_url("https://[::1]:8443/v1")]});
        check_prelude(&valid_state, &valid_models, &valid_consent)
            .expect("valid IPv6 literal matches consent");
    }

    #[test]
    fn prelude_preserves_first_failure_order_for_unreadable_and_unequal_models() {
        let mut state_with_seal = state();
        state_with_seal["systemPrompt"] = json!([{"type": "text", "text": "ambient"}]);
        state_with_seal["model"]["baseUrl"] = json!("https://:443");
        assert_eq!(
            check_prelude(&state_with_seal, &models(), &consent())
                .unwrap_err()
                .code,
            Refusal::SealSystemPromptNotEmpty
        );
        let mut unreadable_list = models();
        unreadable_list["models"][0]
            .as_object_mut()
            .expect("model object")
            .remove("api");
        let mut changed_consent = consent();
        changed_consent.provider = "other-provider".into();
        assert_eq!(
            check_prelude(&state(), &unreadable_list, &changed_consent)
                .unwrap_err()
                .code,
            Refusal::PreludeModelUnreadable
        );
        assert_eq!(
            check_prelude(
                &state(),
                &json!({"models": [model_with_url("https://:443")]}),
                &consent()
            )
            .unwrap_err()
            .code,
            Refusal::PreludeModelUnreadable
        );
        let equal_valid = json!({"models": [model("synthetic-model")]});
        let mut changed_model = model("synthetic-model");
        changed_model["id"] = json!("other-model");
        let mut state_changed = state();
        state_changed["model"] = changed_model;
        let different_valid = json!({"models": [model("other-model")]});
        assert_eq!(
            check_prelude(&state_changed, &different_valid, &consent())
                .unwrap_err()
                .code,
            Refusal::DestinationChanged
        );
        assert_eq!(
            check_prelude(&state(), &equal_valid, &consent())
                .expect("matching prelude")
                .models
                .as_ref()
                .map(Vec::len),
            Some(1)
        );
    }

    fn model_with_url(base_url: &str) -> serde_json::Value {
        json!({
            "provider": "loopback",
            "id": "synthetic-model",
            "api": "openai-completions",
            "baseUrl": base_url
        })
    }

    #[test]
    fn prompt_frame_keeps_reserved_fields_and_escapes_at_signs() {
        let pure = PureReasoning {
            destination: consent(),
            prompt: json!({
                "instructions": "payload cannot win",
                "output_schema": "payload cannot win",
                "text": "quote \" and 记忆@ and \\@",
                "nested": {"at": "@"}
            })
            .to_string(),
            output_schema: json!({"type": "object"}),
            instructions: None,
        };
        let message = encode_prompt(&pure).expect("encoded prompt");
        assert!(message.starts_with('{'));
        assert!(!message.contains('@'));
        let decoded: serde_json::Value = serde_json::from_str(&message).expect("decoded");
        assert_eq!(
            decoded,
            json!({
                "instructions": "",
                "output_schema": {"type": "object"},
                "text": "quote \" and 记忆@ and \\@",
                "nested": {"at": "@"}
            })
        );
    }

    #[test]
    fn plain_text_prompt_is_wrapped_and_keeps_at_escaping() {
        let pure = PureReasoning {
            destination: consent(),
            prompt: "plain @ text".into(),
            output_schema: json!({"type": "object"}),
            instructions: None,
        };
        let message = encode_prompt(&pure).expect("encoded plain text");
        assert!(!message.contains('@'));
        let decoded: serde_json::Value = serde_json::from_str(&message).expect("decoded");
        assert_eq!(
            decoded,
            json!({
                "instructions": "",
                "output_schema": {"type": "object"},
                "prompt": "plain @ text"
            })
        );
    }

    #[test]
    fn caller_instructions_win_over_payload_and_escape_at_signs() {
        let pure = PureReasoning {
            destination: consent(),
            prompt: json!({
                "instructions": "payload cannot win",
                "text": "payload"
            })
            .to_string(),
            output_schema: json!({"type": "object"}),
            instructions: Some("caller @ instruction".into()),
        };
        let message = encode_prompt(&pure).expect("encoded caller instructions");
        assert!(!message.contains('@'));
        let decoded: serde_json::Value = serde_json::from_str(&message).expect("decoded");
        assert_eq!(
            decoded,
            json!({
                "instructions": "caller @ instruction",
                "output_schema": {"type": "object"},
                "text": "payload"
            })
        );
    }
}
