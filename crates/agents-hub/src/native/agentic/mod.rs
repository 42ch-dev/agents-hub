use crate::{PermissionMode, Refused};
use codex_codes::{AsyncClient, ServerRequest};

use crate::native::shared::sdk_error;

pub(crate) async fn respond_request(
    client: &mut AsyncClient,
    id: codex_codes::RequestId,
    request: ServerRequest,
    mode: PermissionMode,
) -> Result<(), Refused> {
    let decision = permission_decision(&request, mode);
    match request {
        ServerRequest::CmdExecApproval(_) => {
            let response = if decision == PermissionMode::AllowAll {
                codex_codes::CommandExecutionRequestApprovalResponse::accept()
            } else {
                codex_codes::CommandExecutionRequestApprovalResponse::decline()
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::FileChangeApproval(_) => {
            let response = if decision == PermissionMode::AllowAll {
                codex_codes::FileChangeRequestApprovalResponse::accept()
            } else {
                codex_codes::FileChangeRequestApprovalResponse::decline()
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::ApplyPatchApproval(_) => {
            let response = if decision == PermissionMode::AllowAll {
                codex_codes::ApplyPatchApprovalResponse::approved()
            } else {
                codex_codes::ApplyPatchApprovalResponse::denied("denied by permission policy")
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::ExecCommandApproval(_) => {
            let response = if decision == PermissionMode::AllowAll {
                codex_codes::ExecCommandApprovalResponse::approved()
            } else {
                codex_codes::ExecCommandApprovalResponse::denied("denied by permission policy")
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::PermissionsRequestApproval(params) => {
            if mode == PermissionMode::AllowAll {
                client
                    .respond(
                        id,
                        &codex_codes::PermissionsRequestApprovalResponse {
                            permissions: codex_codes::GrantedPermissionProfile {
                                file_system: params.permissions.file_system,
                                network: params.permissions.network,
                            },
                            scope: serde_json::to_value(codex_codes::PermissionGrantScope::Session)
                                .ok(),
                            strict_auto_review: None,
                        },
                    )
                    .await
                    .map_err(sdk_error)
            } else {
                client
                    .respond_error(id, -32000, "permission request denied")
                    .await
                    .map_err(sdk_error)
            }
        }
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

fn permission_decision(request: &ServerRequest, mode: PermissionMode) -> PermissionMode {
    match request {
        ServerRequest::CmdExecApproval(_)
        | ServerRequest::FileChangeApproval(_)
        | ServerRequest::ApplyPatchApproval(_)
        | ServerRequest::ExecCommandApproval(_) => mode,
        _ => PermissionMode::DenyAll,
    }
}
