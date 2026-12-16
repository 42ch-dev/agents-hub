use agent_client_protocol::v1::schema::{
    PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome,
};
use agents_hub_core::{PermissionDecision, PermissionPolicy, PermissionRequest};

pub(crate) async fn permission_response(
    request: &RequestPermissionRequest,
    policy: &PermissionPolicy,
) -> RequestPermissionResponse {
    let tool = request
        .tool_call
        .fields
        .name
        .as_deref()
        .or(request.tool_call.fields.title.as_deref())
        .unwrap_or("");
    let summary = request.tool_call.fields.title.as_deref().unwrap_or("");
    let decision = policy(PermissionRequest { tool: tool.to_owned(), summary: summary.to_owned() }).wait().await;
    match decision {
        PermissionDecision::AllowOnce => {
            let option = request
                .options
                .iter()
                .find(|option| option.kind == PermissionOptionKind::AllowOnce);
            match option {
                Some(option) => RequestPermissionResponse::new(
                    RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                        option.option_id.clone(),
                    )),
                ),
                None => RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
            }
        }
        PermissionDecision::Deny => RequestPermissionResponse::new(
            RequestPermissionOutcome::Cancelled,
        ),
    }
}
