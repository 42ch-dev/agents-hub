//! Standalone file-trust check for the Step 0 discovery benchmark.

use std::fs;
use std::io::{self, BufRead};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

unsafe extern "C" {
    fn geteuid() -> u32;
}

fn verify(raw: &str) -> String {
    let path = Path::new(raw);
    let link = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return format!("{raw}\tPROBE_FAILED\tsymlink_metadata: {error}"),
    };
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return format!("{raw}\tPROBE_FAILED\tmetadata: {error}"),
    };
    let identity = format!(
        "dev={}\tino={}\tsize={}\tmtime={}",
        metadata.dev(),
        metadata.ino(),
        metadata.size(),
        metadata.mtime()
    );
    let reason = if !metadata.is_file() {
        Some("not_regular")
    } else if metadata.mode() & 0o111 == 0 {
        Some("not_executable")
    } else if metadata.mode() & 0o022 != 0 {
        Some("group_or_other_writable")
    } else if metadata.uid() != 0 && metadata.uid() != unsafe { geteuid() } {
        Some("foreign_owner")
    } else {
        None
    };
    if let Some(reason) = reason {
        return format!(
            "{raw}\tUNTRUSTED_FILE\tcanonical=-\t{identity}\ttrusted=false\t{reason}\tsymlink={}",
            link.file_type().is_symlink()
        );
    }
    match fs::canonicalize(path) {
        Ok(canonical) => format!(
            "{raw}\tVERIFIED\tcanonical={}\t{identity}\ttrusted=true",
            canonical.display()
        ),
        Err(error) => {
            format!("{raw}\tPROBE_FAILED\tcanonical=-\t{identity}\ttrusted=false\t{error}")
        }
    }
}

fn main() -> io::Result<()> {
    for line in io::stdin().lock().lines() {
        let path = line?;
        if !path.trim().is_empty() {
            println!("{}", verify(path.trim()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::verify;
    use std::env;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = env::temp_dir().join(format!(
                "agents-hub-step0-verify-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str, mode: u32) -> std::path::PathBuf {
            let path = self.0.join(name);
            fs::write(&path, b"#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn trust_rules_and_identity() {
        let fixture = Fixture::new();
        let good = fixture.file("good", 0o755);
        assert!(verify(good.to_str().unwrap()).contains("\ttrusted=true"));
        assert!(
            verify(fixture.file("plain", 0o644).to_str().unwrap()).contains("\tnot_executable")
        );
        assert!(
            verify(fixture.file("writable", 0o777).to_str().unwrap())
                .contains("\tgroup_or_other_writable")
        );
        assert!(verify(fixture.0.to_str().unwrap()).contains("\tnot_regular"));
        assert!(verify(fixture.0.join("absent").to_str().unwrap()).contains("\tPROBE_FAILED\t"));
        assert!(verify("/bin/sh").contains("\ttrusted=true"));
    }
}
