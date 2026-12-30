//! Interactive `[y/N]` approval handler for `agents-hub run`.

use std::future::Future;
use std::io::Write;
use std::pin::Pin;
use std::sync::Arc;

use agents_hub::{ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalRequest, Refused};
use tokio::io::{AsyncBufReadExt, BufReader, Stdin};
use tokio::sync::Mutex;

use crate::redact::redact_text;

/// Approval handler that prompts on stderr and reads one line from stdin.
pub struct InteractiveApprovalHandler {
    stdin: Arc<Mutex<BufReader<Stdin>>>,
}

impl Default for InteractiveApprovalHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl InteractiveApprovalHandler {
    /// Creates a handler reading approval answers from process stdin.
    pub fn new() -> Self {
        Self {
            stdin: Arc::new(Mutex::new(BufReader::new(tokio::io::stdin()))),
        }
    }
}

impl ApprovalHandler for InteractiveApprovalHandler {
    fn approve<'life0, 'async_trait>(
        &'life0 self,
        request: ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ApprovalDecision, Refused>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let kind = kind_literal(request.kind);
            let title = redact_text(&request.title);
            eprint!("approval required ({kind}) {title} [y/N]: ");
            let _ = std::io::stderr().flush();
            let mut line = String::new();
            let read_result = {
                let mut stdin = self.stdin.lock().await;
                stdin.read_line(&mut line).await
            };
            // Terminate the prompt line for piped input where the terminal does not echo Enter.
            eprintln!();
            if read_result.is_err() {
                return Ok(ApprovalDecision::DenyOnce);
            }
            let answer = line.trim();
            let allow = answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes");
            Ok(if allow {
                ApprovalDecision::AllowOnce
            } else {
                ApprovalDecision::DenyOnce
            })
        })
    }
}

fn kind_literal(kind: ApprovalKind) -> &'static str {
    match kind {
        ApprovalKind::ToolCall => "tool_call",
        ApprovalKind::CommandExecution => "command_execution",
        ApprovalKind::FileChange => "file_change",
        ApprovalKind::Permissions => "permissions",
        ApprovalKind::UserInput => "user_input",
        ApprovalKind::Other => "other",
        _ => "other",
    }
}
