//! Interactive `[y/N]` approval handler for `agents-hub run`.

use std::future::Future;
use std::io::Write;
use std::pin::Pin;
use std::sync::Arc;

use agents_hub::{ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalRequest, Refused};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader, Stdin};
use tokio::sync::Mutex;

use crate::redact::redact_text;

/// Maximum bytes accepted for one interactive approval answer line.
const MAX_APPROVAL_LINE_BYTES: usize = 256;

/// Reads one line up to `MAX_APPROVAL_LINE_BYTES`, discarding the rest of an
/// oversized line through the next newline. Returns `None` when the line is
/// oversized or not UTF-8 so the caller fails closed.
async fn read_bounded_line<R>(reader: &mut R) -> std::io::Result<Option<String>>
where
    R: AsyncBufRead + Unpin,
{
    let mut line = Vec::new();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            break;
        }
        let (consumed, ended) = match available.iter().position(|&b| b == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (available.len(), false),
        };
        if !oversized {
            if line.len() + consumed > MAX_APPROVAL_LINE_BYTES {
                oversized = true;
                line.clear();
            } else {
                line.extend_from_slice(&available[..consumed]);
            }
        }
        reader.consume(consumed);
        if ended {
            break;
        }
    }
    if oversized {
        return Ok(None);
    }
    match String::from_utf8(line) {
        Ok(text) => Ok(Some(text)),
        Err(_) => Ok(None),
    }
}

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
            let read_result = {
                let mut stdin = self.stdin.lock().await;
                read_bounded_line(&mut *stdin).await
            };
            // Terminate the prompt line for piped input where the terminal does not echo Enter.
            eprintln!();
            let answer = match read_result {
                Ok(Some(line)) => line,
                Ok(None) | Err(_) => return Ok(ApprovalDecision::DenyOnce),
            };
            let answer = answer.trim();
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

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn bounded_line_fails_closed_and_discards_oversized_input() {
        let (client, server) = tokio::io::duplex(64);
        let mut writer = client;
        let mut reader = BufReader::new(server);
        let oversized = format!("y{}\n", " ".repeat(MAX_APPROVAL_LINE_BYTES + 16));
        let (_, (first, second)) = tokio::join!(
            async {
                writer
                    .write_all(oversized.as_bytes())
                    .await
                    .expect("write oversized");
                writer.write_all(b"yes\n").await.expect("write short");
            },
            async {
                let first = read_bounded_line(&mut reader)
                    .await
                    .expect("read oversized");
                let second = read_bounded_line(&mut reader).await.expect("read short");
                (first, second)
            }
        );
        assert!(first.is_none());
        assert_eq!(second.as_deref(), Some("yes\n"));
    }

    #[tokio::test]
    async fn bounded_line_accepts_normal_answers() {
        let (client, server) = tokio::io::duplex(64);
        let mut writer = client;
        let mut reader = BufReader::new(server);
        let (_, line) = tokio::join!(
            async {
                writer.write_all(b"y\n").await.expect("write short");
            },
            async { read_bounded_line(&mut reader).await.expect("read short") }
        );
        assert_eq!(line.as_deref(), Some("y\n"));
    }

    #[tokio::test]
    async fn bounded_line_accepts_exact_limit_and_rejects_one_byte_over() {
        let max = MAX_APPROVAL_LINE_BYTES;
        let (client, server) = tokio::io::duplex(64);
        let mut writer = client;
        let mut reader = BufReader::new(server);

        let exact = format!("y{}\n", " ".repeat(max - 2));
        assert_eq!(exact.len(), max);
        let (_, accepted) = tokio::join!(
            async {
                writer
                    .write_all(exact.as_bytes())
                    .await
                    .expect("write exact");
            },
            async { read_bounded_line(&mut reader).await.expect("read exact") }
        );
        let accepted = accepted.expect("exact 256-byte line accepted");
        assert!(
            accepted.trim().eq_ignore_ascii_case("y"),
            "trimmed answer must allow once: {accepted:?}"
        );

        let over = format!("y{}\n", " ".repeat(max - 1));
        assert_eq!(over.len(), max + 1);
        let (_, rejected) = tokio::join!(
            async {
                writer.write_all(over.as_bytes()).await.expect("write over");
            },
            async { read_bounded_line(&mut reader).await.expect("read over") }
        );
        assert!(
            rejected.is_none(),
            "257-byte line must fail closed to DenyOnce"
        );
    }
}
