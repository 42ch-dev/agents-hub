//! Test-only executable wrapper used where host discovery rejects shebang scripts.
//!
//! The binary is copied into the private test HOME's `bin/omp`; it resolves the
//! sibling `omp-runtime/omp_wrapper.py` and execs it under the loopback-only
//! production test sandbox profile.

use std::os::unix::process::CommandExt;
use std::process::Command;

const SANDBOX_PROFILE: &str =
    "(version 1) (allow default) (deny network-outbound) (allow network-outbound (remote ip \"localhost:*\"))";

fn main() {
    let exe = std::env::current_exe().expect("wrapper current_exe");
    let home = exe
        .parent()
        .and_then(|path| path.parent())
        .expect("wrapper bin parent");
    let python = home.join("omp-runtime").join("omp_wrapper.py");
    let error = Command::new("/usr/bin/sandbox-exec")
        .arg("-p")
        .arg(SANDBOX_PROFILE)
        .arg("/usr/bin/python3")
        .arg(&python)
        .args(std::env::args_os().skip(1))
        .exec();
    eprintln!("omp loopback wrapper exec failed: {error}");
    std::process::exit(127);
}
