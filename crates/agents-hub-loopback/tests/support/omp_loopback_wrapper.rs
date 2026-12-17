//! Test-only executable wrapper used where host discovery rejects shebang scripts.
//!
//! The binary is copied into the private test HOME's `bin/omp`; it resolves the
//! sibling `omp-runtime/omp_wrapper.py` and execs it under the loopback-only
//! production test sandbox profile.

use std::os::unix::process::CommandExt;
use std::process::Command;

const SANDBOX_PROFILE: &str = "(version 1) (allow default) (deny network-outbound) (allow network-outbound (remote ip \"localhost:*\"))";

fn main() {
    let exe = std::env::current_exe().expect("wrapper current_exe");
    let home = exe
        .parent()
        .and_then(|path| path.parent())
        .expect("wrapper bin parent");
    let runtime = home.join("omp-runtime");
    let python = runtime.join("omp_wrapper.py");
    // The launcher test confines the entire nsh tree with an outer
    // sandbox-exec and records a non-secret marker here, so the wrapper avoids
    // a failing nested sandbox.apply. Standalone invocations still apply it.
    let confined = runtime.join("confined").is_file();
    let mut command = if confined {
        Command::new("/usr/bin/python3")
    } else {
        let mut sandboxed = Command::new("/usr/bin/sandbox-exec");
        sandboxed
            .arg("-p")
            .arg(SANDBOX_PROFILE)
            .arg("/usr/bin/python3");
        sandboxed
    };
    let error = command
        .arg(&python)
        .args(std::env::args_os().skip(1))
        .exec();
    eprintln!("omp loopback wrapper exec failed: {error}");
    std::process::exit(127);
}
