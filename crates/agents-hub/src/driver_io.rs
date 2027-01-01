//! Shared bounded stderr, JSONL line reading and private temporary directory helpers.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[cfg(any(
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::process::ChildStderr;
#[cfg(any(
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
use tokio::process::ChildStdout;

const DEFAULT_STDERR_TAIL_BYTES: usize = 4096;

/// Aborts a spawned task when dropped unless it is disarmed or taken.
#[cfg_attr(
    not(any(
        feature = "dsh",
        feature = "omp-rpc",
        feature = "omp-structured-shot",
        feature = "pi-rpc"
    )),
    allow(dead_code)
)]
pub(crate) struct AbortOnDrop(Option<tokio::task::JoinHandle<()>>);

impl AbortOnDrop {
    #[cfg_attr(
        not(any(
            feature = "dsh",
            feature = "omp-rpc",
            feature = "omp-structured-shot",
            feature = "pi-rpc"
        )),
        allow(dead_code)
    )]
    pub(crate) fn new(handle: tokio::task::JoinHandle<()>) -> Self {
        Self(Some(handle))
    }

    /// Detaches the task without aborting it.
    #[cfg_attr(not(feature = "pi-rpc"), allow(dead_code))]
    pub(crate) fn disarm(&mut self) {
        self.0 = None;
    }

    /// Takes the handle so the caller can flush or await the task explicitly.
    #[cfg_attr(not(any(feature = "omp-rpc", feature = "pi-rpc")), allow(dead_code))]
    pub(crate) fn take(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        self.0.take()
    }

    /// Takes the handle so the caller can flush or await the task explicitly.
    #[cfg_attr(
        not(any(feature = "dsh", feature = "omp-rpc", feature = "omp-structured-shot")),
        allow(dead_code)
    )]
    pub(crate) fn into_inner(mut self) -> Option<tokio::task::JoinHandle<()>> {
        self.0.take()
    }

    /// Borrows the task handle for bounded waiting.
    #[cfg_attr(not(feature = "pi-rpc"), allow(dead_code))]
    pub(crate) fn handle_mut(&mut self) -> Option<&mut tokio::task::JoinHandle<()>> {
        self.0.as_mut()
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

/// Bounded tail of child stderr bytes that tracks the total byte count.
#[derive(Debug)]
pub(crate) struct StderrTail {
    max: usize,
    bytes: VecDeque<u8>,
    total: u64,
}

impl Default for StderrTail {
    fn default() -> Self {
        Self::new(DEFAULT_STDERR_TAIL_BYTES)
    }
}

impl StderrTail {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            max,
            bytes: VecDeque::new(),
            total: 0,
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) {
        self.total = self.total.saturating_add(chunk.len() as u64);
        self.bytes.extend(chunk.iter().copied());
        while self.bytes.len() > self.max {
            self.bytes.pop_front();
        }
    }

    pub(crate) fn snapshot(&self) -> Vec<u8> {
        self.bytes.iter().copied().collect()
    }

    #[cfg_attr(
        not(any(feature = "omp-rpc", feature = "omp-structured-shot")),
        allow(dead_code)
    )]
    pub(crate) fn total_bytes(&self) -> u64 {
        self.total
    }
}

/// Drains child stderr into a bounded shared tail.
pub(crate) async fn drain_stderr_tail(mut stderr: ChildStderr, state: Arc<Mutex<StderrTail>>) {
    let mut buffer = [0_u8; 4096];
    loop {
        match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(&buffer[..read]);
            }
        }
    }
}

/// Reads one LF-terminated JSONL line bounded to `max_bytes` bytes.
#[cfg(any(
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
pub(crate) async fn read_line_limited(
    reader: &mut tokio::io::BufReader<ChildStdout>,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, ()> {
    let mut line = Vec::new();
    loop {
        let buffer = reader.fill_buf().await.map_err(|_| ())?;
        if buffer.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            return Err(());
        }
        if let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
            line.extend_from_slice(&buffer[..position]);
            reader.consume(position + 1);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.len() > max_bytes {
                return Err(());
            }
            return Ok(Some(line));
        }
        let available = buffer.len();
        if line.len() + available > max_bytes {
            return Err(());
        }
        line.extend_from_slice(buffer);
        reader.consume(available);
    }
}

/// Creates one unique owner-private directory under the platform temp directory.
pub(crate) fn create_private_temp_dir(prefix: &str) -> std::io::Result<PathBuf> {
    create_private_temp_dir_in(&std::env::temp_dir(), prefix)
}

/// Creates one unique owner-private directory under `base`.
pub(crate) fn create_private_temp_dir_in(
    base: &std::path::Path,
    prefix: &str,
) -> std::io::Result<PathBuf> {
    for _ in 0..100 {
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|error| std::io::Error::other(error.to_string()))?;
        let path = base.join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            hex_suffix(&random)
        ));
        match crate::catalog::create_private_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "private temporary directory could not be created",
    ))
}

fn hex_suffix(bytes: &[u8; 16]) -> String {
    use std::fmt::Write as _;

    let mut suffix = String::with_capacity(32);
    for byte in bytes {
        write!(&mut suffix, "{byte:02x}").expect("writing to a string cannot fail");
    }
    suffix
}

#[cfg(test)]
mod tests {
    use super::create_private_temp_dir_in;

    #[test]
    fn private_temp_dir_uses_a_random_hex_suffix_and_unique_paths() {
        let root = tempfile::tempdir().expect("temporary directory");
        let first = create_private_temp_dir_in(root.path(), "ke-temp").expect("first temp dir");
        let second = create_private_temp_dir_in(root.path(), "ke-temp").expect("second temp dir");
        assert_ne!(first, second);
        let prefix = format!("ke-temp-{}-", std::process::id());
        for path in [&first, &second] {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .expect("utf-8 temp dir name");
            let suffix = name
                .strip_prefix(&prefix)
                .unwrap_or_else(|| panic!("unexpected temp dir name {name}"));
            assert_eq!(suffix.len(), 32, "{name}");
            assert!(
                suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
                "{name}"
            );
            assert!(path.is_dir(), "{name}");
        }
    }
}
