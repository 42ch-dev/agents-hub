use crate::{PermissionDecision, PermissionPolicy, PermissionRequest, Refused};
use codex_codes::{AsyncClient, ServerRequest};

use crate::native::shared::sdk_error;

pub(crate) async fn respond_request(
    client: &mut AsyncClient,
    id: codex_codes::RequestId,
    request: ServerRequest,
    policy: &PermissionPolicy,
) -> Result<(), Refused> {
    let decision = permission_decision(&request, policy).await;
    match request {
        ServerRequest::CmdExecApproval(_) => {
            let response = if decision == PermissionDecision::AllowOnce {
                codex_codes::CommandExecutionRequestApprovalResponse::accept()
            } else {
                codex_codes::CommandExecutionRequestApprovalResponse::decline()
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::FileChangeApproval(_) => {
            let response = if decision == PermissionDecision::AllowOnce {
                codex_codes::FileChangeRequestApprovalResponse::accept()
            } else {
                codex_codes::FileChangeRequestApprovalResponse::decline()
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::ApplyPatchApproval(_) => {
            let response = if decision == PermissionDecision::AllowOnce {
                codex_codes::ApplyPatchApprovalResponse::approved()
            } else {
                codex_codes::ApplyPatchApprovalResponse::denied("denied by permission policy")
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::ExecCommandApproval(_) => {
            let response = if decision == PermissionDecision::AllowOnce {
                codex_codes::ExecCommandApprovalResponse::approved()
            } else {
                codex_codes::ExecCommandApprovalResponse::denied("denied by permission policy")
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::PermissionsRequestApproval(_) => client
            .respond(
                id,
                &codex_codes::PermissionsRequestApprovalResponse {
                    permissions: codex_codes::GrantedPermissionProfile::default(),
                    scope: None,
                    strict_auto_review: None,
                },
            )
            .await
            .map_err(sdk_error),
        ServerRequest::ToolRequestUserInput(_) => client
            .respond(id, &codex_codes::ToolRequestUserInputResponse::default())
            .await
            .map_err(sdk_error),
        ServerRequest::ItemToolCall(_) => client
            .respond(
                id,
                &codex_codes::DynamicToolCallResponse {
                    success: false,
                    ..Default::default()
                },
            )
            .await
            .map_err(sdk_error),
        ServerRequest::ChatgptAuthTokensRefresh(_) => client
            .respond_error(id, -32000, "credentials are owned by the harness")
            .await
            .map_err(sdk_error),
        ServerRequest::AttestationGenerate(_) => client
            .respond_error(id, -32001, "destination attestation is unsupported")
            .await
            .map_err(sdk_error),
        _ => client
            .respond_error(id, -32601, "method not supported")
            .await
            .map_err(sdk_error),
    }
}

async fn permission_decision(
    request: &ServerRequest,
    policy: &PermissionPolicy,
) -> PermissionDecision {
    let exec_summary;
    let (tool, summary) = match request {
        ServerRequest::CmdExecApproval(params) => (
            "commandExecution",
            params.command.as_deref().unwrap_or("command approval"),
        ),
        ServerRequest::FileChangeApproval(_) => ("fileChange", "file change approval"),
        ServerRequest::ApplyPatchApproval(_) => ("applyPatch", "patch approval"),
        ServerRequest::ExecCommandApproval(params) => {
            exec_summary = params.command.join(" ");
            ("execCommand", exec_summary.as_str())
        }
        _ => return PermissionDecision::Deny,
    };
    policy(PermissionRequest {
        tool: tool.to_owned(),
        summary: summary.to_owned(),
    })
    .wait()
    .await
}
