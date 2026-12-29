//! Linux child-subreaper helper opt-in contract.

#[cfg(target_os = "linux")]
#[test]
fn subreaper_enable_succeeds_on_linux() {
    agents_hub::enable_child_subreaper().expect("child subreaper opt-in must succeed");
}

#[cfg(not(target_os = "linux"))]
#[test]
fn subreaper_enable_is_noop_off_linux() {
    agents_hub::enable_child_subreaper().expect("non-Linux helper is a no-op");
}
