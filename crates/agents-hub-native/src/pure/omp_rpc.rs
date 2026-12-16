//! `omp --mode rpc` PureReasoning prelude mapping and prompt framing.
//!
//! Rules reimplemented from `../mindcore/apps/mind-viewer/src/reasoning`
//! (Apache-2.0): prelude refusal ordering, JSON `@` escaping and frame shape.

use agents_hub_core::{Attestation, Destination, PureReasoning, Refusal, Refused, SessionSeal};
use serde_json::{Map, Value};

fn object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

fn string_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

fn readable_base_url(value: &str) -> bool {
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
    let host = authority.rsplit('@').next().unwrap_or_default();
    !host.is_empty()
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

fn parse_model_list(available_models: &Value) -> (Option<Vec<Destination>>, Option<Vec<Value>>) {
    let Some(list) = object(available_models)
        .and_then(|response| response.get("models"))
        .and_then(Value::as_array)
    else {
        return (None, None);
    };
    if list.len() != 1 {
        return (Some(Vec::new()), Some(list.clone()));
    }
    let parsed = readable_destination(&list[0]).map(|model| vec![model]);
    (parsed, Some(list.clone()))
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
    let (models, raw_list) = parse_model_list(available_models);
    let attestation = Attestation { session, models };
    let sole_differs_or_unreadable = raw_list.as_ref().is_some_and(|list| list.len() == 1);
    match attestation.check_prelude(consent) {
        Ok(()) => Ok(attestation),
        Err(error)
            if error.code == Refusal::PreludeModelListNotPinned && sole_differs_or_unreadable =>
        {
            Err(Refusal::ProtocolError.into())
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
    let payload: Value = serde_json::from_str(&pure.prompt).map_err(|_| Refusal::InvalidInput)?;
    let payload = payload.as_object().ok_or(Refusal::InvalidInput)?;
    let mut frame = payload.clone();
    // Reserved fields are kernel-owned and cannot be overwritten by payload keys.
    frame.insert("instructions".to_owned(), Value::String(String::new()));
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
    use agents_hub_core::{PureReasoning, Refusal};

    use super::{check_prelude, encode_prompt};
    use serde_json::json;

    fn consent() -> agents_hub_core::Destination {
        agents_hub_core::Destination {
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
    fn non_object_payload_is_invalid_input() {
        let pure = PureReasoning {
            destination: consent(),
            prompt: "[1,2]".into(),
            output_schema: json!({}),
        };
        assert_eq!(
            encode_prompt(&pure).unwrap_err().code,
            Refusal::InvalidInput
        );
    }
}
