//! Attempt-scoped MCP carrier receipts and admission classification.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::{Refusal, Refused};
use serde::Deserialize;

pub(crate) const ADMISSION_BOUND: Duration = Duration::from_secs(15);
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(50);
const SERVER_NAME: &str = "factory";
const PROTOCOL_VERSION: &str = "2025-11-25";
const TOOLS: &[&str] = &["escalate_to_human"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    #[serde(rename = "attemptId")]
    attempt_id: String,
    #[serde(rename = "serverName")]
    server_name: String,
    #[serde(rename = "protocolVersion")]
    protocol_version: String,
    tools: Vec<String>,
    #[serde(rename = "landedNs")]
    landed_ns: String,
}

impl Receipt {
    fn matches(&self, attempt_id: &str) -> bool {
        self.attempt_id == attempt_id
            && self.server_name == SERVER_NAME
            && self.protocol_version == PROTOCOL_VERSION
            && self.tools == TOOLS
    }

    fn landed(&self, launch: Instant) -> Option<Instant> {
        let ns: u128 = self.landed_ns.parse().ok()?;
        Some(launch + Duration::from_nanos(u64::try_from(ns).ok()?))
    }
}

fn closed(path: &Path) -> bool {
    path.join("dsh-closed.json").exists()
}

fn refusal(code: Refusal, message: &str) -> Refused {
    Refused {
        code,
        message: message.to_owned(),
        source: None,
    }
}

fn read(path: &Path, attempt_id: &str, launch: Instant) -> Result<Option<Instant>, Refused> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(refusal(
                Refusal::ProtocolError,
                "carrier receipt is unreadable",
            ));
        }
    };
    let receipt: Receipt = serde_json::from_slice(&bytes)
        .map_err(|_| refusal(Refusal::ProtocolError, "carrier receipt shape is invalid"))?;
    if !receipt.matches(attempt_id) {
        return Err(refusal(
            Refusal::CapabilityUnproven,
            "carrier receipt identity or roster mismatch",
        ));
    }
    receipt
        .landed(launch)
        .map(Some)
        .ok_or_else(|| refusal(Refusal::ProtocolError, "carrier landing proof is invalid"))
}

/// Observes both receipts without mutating them. A first observation after the
/// deadline is accepted only when both monotonic landing proofs are in budget.
pub(crate) fn poll_with_bound(
    dir: &Path,
    attempt_id: &str,
    launch: Instant,
    bound: Duration,
) -> Result<Option<Instant>, Refused> {
    if closed(dir) {
        return Err(refusal(
            Refusal::CapabilityUnproven,
            "carrier closed before admission",
        ));
    }
    let server = read(&dir.join("mcp-ready.json"), attempt_id, launch);
    if closed(dir) {
        return Err(refusal(
            Refusal::CapabilityUnproven,
            "carrier closed before admission",
        ));
    }
    let server = server?;
    let client = read(&dir.join("dsh-ready.json"), attempt_id, launch);
    if closed(dir) {
        return Err(refusal(
            Refusal::CapabilityUnproven,
            "carrier closed before admission",
        ));
    }
    let client = client?;
    if closed(dir) {
        return Err(refusal(
            Refusal::CapabilityUnproven,
            "carrier closed before admission",
        ));
    }
    match (server, client) {
        (Some(server), Some(client)) => {
            let landing = server.max(client);
            if landing > launch + bound {
                return Err(refusal(
                    Refusal::Timeout,
                    "carrier landing proof exceeded admission bound",
                ));
            }
            Ok(Some(landing))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn receipt(attempt: &str, landing: Duration) -> Value {
        json!({"attemptId": attempt, "serverName": SERVER_NAME, "protocolVersion": PROTOCOL_VERSION,
            "tools": TOOLS, "landedNs": landing.as_nanos().to_string()})
    }

    #[test]
    fn receipts_require_current_attempt_exact_roster_and_landing() {
        let dir = tempfile::tempdir().expect("dir");
        let launch = Instant::now();
        let landing = Duration::from_secs(1);
        std::fs::write(
            dir.path().join("mcp-ready.json"),
            receipt("a", landing).to_string(),
        )
        .expect("write");
        std::fs::write(
            dir.path().join("dsh-ready.json"),
            receipt("a", landing).to_string(),
        )
        .expect("write");
        assert!(
            poll_with_bound(dir.path(), "a", launch, ADMISSION_BOUND)
                .expect("ready")
                .is_some()
        );
        assert_eq!(
            poll_with_bound(dir.path(), "b", launch, ADMISSION_BOUND)
                .expect_err("foreign")
                .code,
            Refusal::CapabilityUnproven
        );
        std::fs::write(dir.path().join("dsh-closed.json"), "{}").expect("write");
        assert_eq!(
            poll_with_bound(dir.path(), "a", launch, ADMISSION_BOUND)
                .expect_err("closed")
                .code,
            Refusal::CapabilityUnproven
        );
    }

    #[test]
    fn landing_proofs_enforce_deadline_even_for_late_observation() {
        let dir = tempfile::tempdir().expect("dir");
        let launch = Instant::now() - ADMISSION_BOUND - Duration::from_secs(1);
        std::fs::write(
            dir.path().join("mcp-ready.json"),
            receipt("a", ADMISSION_BOUND + Duration::from_secs(1)).to_string(),
        )
        .expect("write");
        std::fs::write(
            dir.path().join("dsh-ready.json"),
            receipt("a", Duration::from_secs(1)).to_string(),
        )
        .expect("write");
        assert_eq!(
            poll_with_bound(dir.path(), "a", launch, ADMISSION_BOUND)
                .expect_err("late")
                .code,
            Refusal::Timeout
        );
    }

    #[test]
    fn timely_landings_pass_when_observed_after_the_deadline() {
        let dir = tempfile::tempdir().expect("dir");
        let launch = Instant::now() - ADMISSION_BOUND - Duration::from_secs(1);
        let landing = Duration::from_secs(1);
        std::fs::write(
            dir.path().join("mcp-ready.json"),
            receipt("a", landing).to_string(),
        )
        .expect("write");
        std::fs::write(
            dir.path().join("dsh-ready.json"),
            receipt("a", landing).to_string(),
        )
        .expect("write");
        assert!(
            poll_with_bound(dir.path(), "a", launch, ADMISSION_BOUND)
                .expect("timely")
                .is_some()
        );
    }

    #[test]
    fn absent_proofs_do_not_receive_a_fresh_admission_bound() {
        let dir = tempfile::tempdir().expect("dir");
        let launch = Instant::now() - ADMISSION_BOUND - Duration::from_secs(1);
        let started = Instant::now();
        assert!(
            poll_with_bound(dir.path(), "a", launch, ADMISSION_BOUND)
                .expect("absent")
                .is_none()
        );
        assert!(started.elapsed() < Duration::from_millis(100));
    }
}
