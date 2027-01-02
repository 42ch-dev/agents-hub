//! Shared bounded stderr, JSONL line reading and private temporary directory helpers.

use std::collections::VecDeque;
use std::path::PathBuf;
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
        if self.max == 0 || chunk.is_empty() {
            return;
        }
        if chunk.len() >= self.max {
            self.bytes.clear();
            self.bytes.extend(&chunk[chunk.len() - self.max..]);
            return;
        }
        let keep = self.max - chunk.len();
        if self.bytes.len() > keep {
            let overflow = self.bytes.len() - keep;
            self.bytes.drain(..overflow);
        }
        self.bytes.extend(chunk);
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
    read_line_limited_from(reader, max_bytes).await
}

#[cfg(any(
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc",
    test
))]
async fn read_line_limited_from<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, ()> {
    let mut line = Vec::new();
    let mut pending_cr = false;
    loop {
        let buffer = reader.fill_buf().await.map_err(|_| ())?;
        if buffer.is_empty() {
            if line.is_empty() && !pending_cr {
                return Ok(None);
            }
            return Err(());
        }
        if pending_cr {
            if buffer[0] == b'\n' {
                reader.consume(1);
                return Ok(Some(line));
            }
            return Err(());
        }
        if let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
            let chunk = &buffer[..position];
            if chunk.is_empty() {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                reader.consume(position + 1);
                return Ok(Some(line));
            }
            let trimmed = chunk.strip_suffix(b"\r").unwrap_or(chunk);
            if trimmed.len() > max_bytes.saturating_sub(line.len()) {
                return Err(());
            }
            line.extend_from_slice(trimmed);
            reader.consume(position + 1);
            return Ok(Some(line));
        }
        let available = buffer.len();
        let remaining = max_bytes.saturating_sub(line.len());
        if buffer.last() == Some(&b'\r') && available - 1 == remaining {
            line.extend_from_slice(&buffer[..available - 1]);
            reader.consume(available);
            pending_cr = true;
            continue;
        }
        if available > remaining {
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
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use super::{StderrTail, create_private_temp_dir_in, read_line_limited_from};

    struct ChunkedReader<'a> {
        chunks: &'a [&'a [u8]],
        index: usize,
        pos: usize,
    }

    impl<'a> ChunkedReader<'a> {
        fn new(chunks: &'a [&'a [u8]]) -> Self {
            Self {
                chunks,
                index: 0,
                pos: 0,
            }
        }
    }

    impl tokio::io::AsyncRead for ChunkedReader<'_> {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            let this = self.get_mut();
            while this.index < this.chunks.len() && this.pos >= this.chunks[this.index].len() {
                this.index += 1;
                this.pos = 0;
            }
            if this.index >= this.chunks.len() {
                return Poll::Ready(Ok(()));
            }
            let remaining = &this.chunks[this.index][this.pos..];
            let take = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..take]);
            this.pos += take;
            Poll::Ready(Ok(()))
        }
    }

    impl tokio::io::AsyncBufRead for ChunkedReader<'_> {
        fn poll_fill_buf(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<std::io::Result<&[u8]>> {
            let this = self.get_mut();
            while this.index < this.chunks.len() && this.pos >= this.chunks[this.index].len() {
                this.index += 1;
                this.pos = 0;
            }
            if this.index >= this.chunks.len() {
                return Poll::Ready(Ok(&[]));
            }
            Poll::Ready(Ok(&this.chunks[this.index][this.pos..]))
        }

        fn consume(self: Pin<&mut Self>, amt: usize) {
            self.get_mut().pos += amt;
        }
    }

    #[test]
    fn stderr_tail_push_keeps_bounded_suffix_and_total() {
        let mut zero = StderrTail::new(0);
        zero.push(b"abc");
        assert!(zero.snapshot().is_empty());
        assert_eq!(zero.total_bytes(), 3);

        let mut tail = StderrTail::new(5);
        tail.push(b"ab");
        tail.push(b"cd");
        assert_eq!(tail.snapshot(), b"abcd");
        tail.push(b"efg");
        assert_eq!(tail.snapshot(), b"cdefg");
        tail.push(b"0123456789");
        assert_eq!(tail.snapshot(), b"56789");
        assert_eq!(tail.total_bytes(), 17);
    }

    #[tokio::test]
    async fn read_line_limited_handles_bounds_and_split_crlf() {
        let mut reader = ChunkedReader::new(&[b"abc\r", b"\n"]);
        assert_eq!(
            read_line_limited_from(&mut reader, 3).await,
            Ok(Some(b"abc".to_vec()))
        );
        assert_eq!(read_line_limited_from(&mut reader, 3).await, Ok(None));

        let mut reader = ChunkedReader::new(&[b"abc\r", b"x\n"]);
        assert_eq!(read_line_limited_from(&mut reader, 3).await, Err(()));

        let mut reader = ChunkedReader::new(&[b"abc\r"]);
        assert_eq!(read_line_limited_from(&mut reader, 3).await, Err(()));

        let mut reader = ChunkedReader::new(&[b"\r", b"\n"]);
        assert_eq!(
            read_line_limited_from(&mut reader, 0).await,
            Ok(Some(Vec::new()))
        );

        let mut reader = ChunkedReader::new(&[b"abcd\n"]);
        assert_eq!(read_line_limited_from(&mut reader, 3).await, Err(()));

        let mut reader = ChunkedReader::new(&[b"ab\r", b"\n"]);
        assert_eq!(
            read_line_limited_from(&mut reader, 3).await,
            Ok(Some(b"ab".to_vec()))
        );

        let mut reader = ChunkedReader::new(&[b"abc", b"\r\n"]);
        assert_eq!(
            read_line_limited_from(&mut reader, 3).await,
            Ok(Some(b"abc".to_vec()))
        );
    }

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
