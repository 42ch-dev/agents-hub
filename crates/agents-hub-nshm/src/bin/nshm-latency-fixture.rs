//! Separate OS process used by the fixture-only NSHM latency driver.
#![cfg(feature = "fixture")]

use std::io::{BufRead as _, Write as _};
use std::time::Duration;

fn main() {
    let mut args = std::env::args().skip(1);
    let frames: u64 = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(20);
    let hang = args.next().as_deref() == Some("hang");
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let mut input = stdin.lock();
    let mut line = String::new();
    if input
        .read_line(&mut line)
        .ok()
        .filter(|count| *count > 0)
        .is_none()
    {
        return;
    }
    if hang {
        let _ = writeln!(stdout, "{{\"type\":\"frame\",\"delta\":\"first\"}}");
        let _ = stdout.flush();
        // Closing stdin never settles the turn; the supervisor owns cancellation.
        std::thread::sleep(Duration::from_secs(30));
        return;
    }
    for index in 0..frames {
        std::thread::sleep(Duration::from_millis(5));
        if writeln!(stdout, "{{\"type\":\"frame\",\"delta\":\"f{index}\"}}").is_err() {
            return;
        }
        let _ = stdout.flush();
    }
}
