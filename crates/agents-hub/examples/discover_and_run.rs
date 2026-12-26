//! Minimal discover, capabilities, probe, session open and close example.
//!
//! Run with:
//! `cargo run -p agents-hub --example discover_and_run`
//!
//! The example never sends a prompt or touches credentials: it discovers
//! installed harnesses, prints the first verified runtime's declared
//! capabilities and profile-scoped support metadata, probes it, opens a
//! session for its preferred supported profile and closes it with a reclaim
//! proof.

use agents_hub::discovery::Discovered;
use agents_hub::{AgentsHub, SandboxPolicy, SessionOptions, SessionProfile, collapse_verdicts};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cwd = std::env::current_dir()?;
    let hub = AgentsHub::new().with_cwd(cwd.clone());
    let manifest = hub.manifest()?;
    let report = hub.discover_default().await?;
    let verdicts = collapse_verdicts(&manifest, &report.candidates);

    let mut verified = 0usize;
    let mut not_installed = 0usize;
    let mut probe_failed = 0usize;
    let mut untrusted = 0usize;
    for entry in &manifest.entries {
        match verdicts.get(&entry.id) {
            Some(Discovered::Verified(_)) => verified += 1,
            Some(Discovered::ProbeFailed(_)) => probe_failed += 1,
            Some(Discovered::UntrustedFile(_)) => untrusted += 1,
            Some(Discovered::NotInstalled) | None => not_installed += 1,
            Some(_) => probe_failed += 1,
        }
    }
    println!(
        "discovered: {verified} verified, {not_installed} not installed, \
         {probe_failed} probe failed, {untrusted} untrusted across {} entries ({} shell answers)",
        manifest.entries.len(),
        report.answers.len()
    );
    if verified == 0 {
        println!("no supported harness is installed; nothing to run");
        return Ok(());
    }

    let Some((name, handle)) =
        manifest
            .entries
            .iter()
            .find_map(|entry| match verdicts.get(&entry.id) {
                Some(Discovered::Verified(handle)) => Some((entry.id.as_str(), handle)),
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
    let binding = hub.inspect_profile(handle, profile)?;
    println!(
        "{name}: binding {} status={:?} reason={:?} driver={:?} host_auth={:?}",
        binding.binding, binding.status, binding.reason, binding.driver, binding.host_auth
    );
    println!(
        "{name}: model overrides selection={} provider={} reasoning_effort={} service_tier={}",
        binding.supports_model_selection,
        binding.supports_model_provider,
        binding.supports_reasoning_effort,
        binding.supports_service_tier
    );
    let capabilities = hub.capabilities_for(handle, profile)?;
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
        binding.pure_reasoning_support.zero_tool_seal.as_str(),
        binding
            .pure_reasoning_support
            .destination_attestation
            .as_str(),
        binding.structured_shot_support.output_schema.as_str()
    );

    match hub
        .probe_for_binding(handle, &binding.binding, profile)
        .await
    {
        Ok(probe) => println!(
            "{name}: probe ok (profile={:?}, driver={:?}, host_auth={:?}, handshake={:?})",
            probe.profile, probe.driver, probe.host_auth, probe.handshake
        ),
        Err(error) => println!(
            "{name}: probe refused ({}: {})",
            error.code.as_str(),
            error.message
        ),
    }

    let options = SessionOptions::new(cwd)
        .with_profile(profile)
        .with_binding(Some(binding.binding))
        .with_sandbox_policy(SandboxPolicy::HostDefault);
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
