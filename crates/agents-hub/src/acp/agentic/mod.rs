use crate::PermissionMode;
use agent_client_protocol::v1::schema::{
    PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome,
};

pub(crate) fn permission_response(
    request: &RequestPermissionRequest,
    mode: PermissionMode,
) -> RequestPermissionResponse {
    let preferred = match mode {
        PermissionMode::DenyAll => [
            PermissionOptionKind::RejectOnce,
            PermissionOptionKind::RejectAlways,
        ],
        PermissionMode::AllowAll => [
            PermissionOptionKind::AllowOnce,
            PermissionOptionKind::AllowAlways,
        ],
        PermissionMode::Default | PermissionMode::Interactive => [
            PermissionOptionKind::RejectOnce,
            PermissionOptionKind::RejectAlways,
        ],
    };
    let option = preferred
        .iter()
        .find_map(|kind| request.options.iter().find(|option| option.kind == *kind));
    match option {
        Some(option) => RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
            SelectedPermissionOutcome::new(option.option_id.clone()),
        )),
        None => RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{
        PermissionOption, ToolCallUpdate, ToolCallUpdateFields,
    };

    fn request(options: &[(&str, PermissionOptionKind)]) -> RequestPermissionRequest {
        RequestPermissionRequest::new(
            "session-1",
            ToolCallUpdate::new("call-1", ToolCallUpdateFields::default()),
            options
                .iter()
                .map(|(id, kind)| PermissionOption::new(id.to_string(), *id, *kind))
                .collect(),
        )
    }

    fn selected(response: RequestPermissionResponse) -> Option<String> {
        match response.outcome {
            RequestPermissionOutcome::Selected(selected) => {
                Some(selected.option_id.0.as_ref().to_owned())
            }
            _ => None,
        }
    }

    #[test]
    fn permission_response_selects_by_option_kind() {
        let all = [
            ("reject-once", PermissionOptionKind::RejectOnce),
            ("reject-always", PermissionOptionKind::RejectAlways),
            ("allow-once", PermissionOptionKind::AllowOnce),
            ("allow-always", PermissionOptionKind::AllowAlways),
        ];
        let request_all = request(&all);
        assert_eq!(
            selected(permission_response(&request_all, PermissionMode::DenyAll)).as_deref(),
            Some("reject-once")
        );
        assert_eq!(
            selected(permission_response(&request_all, PermissionMode::AllowAll)).as_deref(),
            Some("allow-once")
        );

        let always = [
            ("reject-always", PermissionOptionKind::RejectAlways),
            ("allow-always", PermissionOptionKind::AllowAlways),
        ];
        let request_always = request(&always);
        assert_eq!(
            selected(permission_response(
                &request_always,
                PermissionMode::DenyAll
            ))
            .as_deref(),
            Some("reject-always")
        );
        assert_eq!(
            selected(permission_response(
                &request_always,
                PermissionMode::AllowAll
            ))
            .as_deref(),
            Some("allow-always")
        );

        let only_allow_once = request(&[("allow-once", PermissionOptionKind::AllowOnce)]);
        assert_eq!(
            selected(permission_response(
                &only_allow_once,
                PermissionMode::DenyAll
            )),
            None
        );
        let only_reject_once = request(&[("reject-once", PermissionOptionKind::RejectOnce)]);
        assert_eq!(
            selected(permission_response(
                &only_reject_once,
                PermissionMode::AllowAll
            )),
            None
        );
        let empty = request(&[]);
        assert_eq!(
            selected(permission_response(&empty, PermissionMode::DenyAll)),
            None
        );
        assert_eq!(
            selected(permission_response(&empty, PermissionMode::AllowAll)),
            None
        );
    }
}
