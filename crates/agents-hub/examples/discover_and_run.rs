//! Minimal discover, capabilities, probe, session open and close example.
//!
//! Run with:
//! `cargo run -p agents-hub --example discover_and_run --features all-drivers`
//!
//! The example never sends a prompt or touches credentials: it discovers
//! installed harnesses, prints the first verified runtime's declared
//! capabilities and profile-scoped support metadata, probes it, opens a
//! session for its preferred supported profile and closes it with a reclaim
//! proof.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use agents_hub::discovery::{Discovered, ProbeEnv};
use agents_hub::{AgentsHub, SessionOptions, SessionProfile};

fn probe_env() -> ProbeEnv {
    let shell = std::env::var_os("SHELL")
        .filter(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from("/bin/zsh"), PathBuf::from);
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from);
    #[cfg(unix)]
    let uid = rustix::process::geteuid().as_raw();
    #[cfg(not(unix))]
    let uid = 0;
    ProbeEnv {
        shell,
        home,
        uid,
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cwd = std::env::current_dir()?;
    let hub = AgentsHub::new().with_cwd(cwd.clone());
    let env = probe_env();
    let report = hub.discover(&env).await?;

    let mut verified = 0usize;
    let mut not_installed = 0usize;
    let mut probe_failed = 0usize;
    let mut untrusted = 0usize;
    for (_, verdict) in &report.candidates {
        match verdict {
            Discovered::Verified(_) => verified += 1,
            Discovered::NotInstalled => not_installed += 1,
            Discovered::ProbeFailed(_) => probe_failed += 1,
            Discovered::UntrustedFile(_) => untrusted += 1,
            _ => probe_failed += 1,
        }
    }
    println!(
        "discovered: {verified} verified, {not_installed} not installed, \
         {probe_failed} probe failed, {untrusted} untrusted ({} shell answers)",
        report.answers.len()
    );
    if verified == 0 {
        println!("no supported harness is installed; nothing to run");
        return Ok(());
    }

    let Some((name, handle)) = report
        .candidates
        .iter()
        .find_map(|(name, verdict)| match verdict {
            Discovered::Verified(handle) => Some((name.as_str(), handle)),
            _ => None,
        })
    else {
        return Ok(());
    };

    let profiles = hub.supported_profiles(handle)?;
    let preferred = [
        SessionProfile::Agentic,
        SessionProfile::StructuredShot,
        SessionProfile::PureReasoning,
    ];
    let Some(profile) = preferred
        .into_iter()
        .find(|candidate| profiles.contains(candidate))
    else {
        println!("{name}: no supported execution profile (profiles={profiles:?})");
        return Ok(());
    };
    let capabilities = hub.capabilities_for(handle, profile)?;
    let pure_reasoning = hub.pure_reasoning_support_for(handle, profile)?;
    let structured_shot = hub.structured_shot_support_for(handle, profile)?;
    println!(
        "{name}: selected profile {profile:?}; capabilities streaming={} cancel={} \
         permission_policy={} mcp_injection={} resume={}",
        capabilities.streaming,
        capabilities.cancel,
        capabilities.permission_policy,
        capabilities.mcp_injection,
        capabilities.resume
    );
    println!(
        "{name}: profiles {profiles:?} pure_reasoning zero_tool_seal={} destination_attestation={} \
         structured_shot output_schema={}",
        pure_reasoning.zero_tool_seal.as_str(),
        pure_reasoning.destination_attestation.as_str(),
        structured_shot.output_schema.as_str()
    );

    match hub.probe_for(handle, profile).await {
        Ok(probe) => println!(
            "{name}: probe ok (profile={:?}, driver={:?}, handshake={:?})",
            probe.profile, probe.driver, probe.handshake
        ),
        Err(error) => println!(
            "{name}: probe refused ({}: {})",
            error.code.as_str(),
            error.message
        ),
    }

    let options = SessionOptions::new(cwd).with_profile(profile);
    match hub.open_session(handle, options).await {
        Ok(session) => match session.close().await {
            Ok(proof) => println!("{name}: session closed, reclaim class {:?}", proof.class()),
            Err(error) => println!(
                "{name}: close refused ({}: {})",
                error.code.as_str(),
                error.message
            ),
        },
        Err(error) => println!(
            "{name}: open refused ({}: {})",
            error.code.as_str(),
            error.message
        ),
    }
    Ok(())
}
