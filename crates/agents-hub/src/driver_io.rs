//! Shared bounded stderr, JSONL line reading and private temporary directory helpers.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(any(
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc",
    test
))]
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::process::ChildStderr;
#[cfg(any(
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc",
    test
))]
use tokio::process::ChildStdout;

const DEFAULT_STDERR_TAIL_BYTES: usize = 4096;

/// Bounded tail of child stderr bytes that tracks the total byte count.
#[derive(Debug)]
pub(crate) struct StderrTail {
    max: usize,
    bytes: VecDeque<u8>,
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
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend(chunk.iter().copied());
        while self.bytes.len() > self.max {
            self.bytes.pop_front();
        }
    }

    pub(crate) fn snapshot(&self) -> Vec<u8> {
        self.bytes.iter().copied().collect()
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
    feature = "pi-rpc",
    test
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
    static NEXT: AtomicU64 = AtomicU64::new(0);
    for _ in 0..100 {
        let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = base.join(format!("{prefix}-{}-{nonce}", std::process::id()));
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
