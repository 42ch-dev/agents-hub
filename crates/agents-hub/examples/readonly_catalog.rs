//! Read-only catalog evidence for installed harness CLIs.
//!
//! Run with:
//! `cargo run -p agents-hub --example readonly_catalog -- [cli ...]`
//!
//! Never sends prompts, writes user configuration or prints credentials.

use std::time::Instant;

use agents_hub::discovery::Discovered;
use agents_hub::{AgentsHub, ModelCatalog, classify};

const DEFAULT_CLIS: &[&str] = &[
    "codex",
    "dsh",
    "omp",
    "pi",
    "kimi",
    "opencode",
    "cursor-agent",
    "qodercli",
    "agy",
];

fn leaks(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "bearer ",
        "api_key=",
        "apikey=",
        "password=",
        "secret=",
        "token=",
    ]
    .iter()
    .any(|pattern| lower.contains(pattern))
}

fn catalog_leaks(catalog: &ModelCatalog) -> bool {
    catalog.providers.iter().any(|provider| {
        leaks(&provider.id)
            || provider.display_name.as_deref().is_some_and(leaks)
            || provider.provider_type.as_deref().is_some_and(leaks)
            || provider.base_url.as_deref().is_some_and(leaks)
            || provider.models.iter().any(|model| {
                leaks(&model.model_id)
                    || model.display_name.as_deref().is_some_and(leaks)
                    || model.description.as_deref().is_some_and(leaks)
                    || model.api.as_deref().is_some_and(leaks)
                    || model.base_url.as_deref().is_some_and(leaks)
            })
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let wanted: Vec<&str> = if args.is_empty() {
        DEFAULT_CLIS.to_vec()
    } else {
        args.iter().map(String::as_str).collect()
    };
    let cwd = std::env::current_dir()?;
    let hub = AgentsHub::new().with_cwd(cwd);
    let manifest = hub.manifest()?;
    let started = Instant::now();
    let report = hub.discover_default().await?;
    println!(
        "discover_ms={} candidates={}",
        started.elapsed().as_millis(),
        report.candidates.len()
    );
    for name in wanted {
        let verdict = report
            .candidates
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, verdict)| verdict);
        match verdict {
            Some(Discovered::Verified(handle)) => {
                let tier = manifest
                    .entries
                    .iter()
                    .find(|entry| entry.id == name)
                    .map(|entry| {
                        classify(entry, &Discovered::Verified(handle.clone()), &hub)
                            .catalog_tier
                            .as_str()
                    })
                    .unwrap_or("unknown");
                let call = Instant::now();
                match hub.list_models(handle).await {
                    Ok(catalog) => {
                        let elapsed = call.elapsed().as_millis();
                        let models: usize = catalog.providers.iter().map(|p| p.models.len()).sum();
                        let fake_model = catalog
                            .providers
                            .iter()
                            .flat_map(|p| p.models.iter())
                            .any(|m| m.model_id.eq_ignore_ascii_case("MODEL"));
                        let zwsp_display = catalog
                            .providers
                            .iter()
                            .flat_map(|p| p.models.iter())
                            .any(|m| {
                                m.display_name
                                    .as_deref()
                                    .is_some_and(|d| d.contains('\u{200b}'))
                            });
                        println!(
                            "{name}: ok tier={tier} providers={} models={models} dropped={} \
                             elapsed_ms={elapsed} fake_MODEL={fake_model} \
                             zwsp_display_name={zwsp_display} leak={} default={:?}/{:?}",
                            catalog.providers.len(),
                            catalog.dropped_count,
                            catalog_leaks(&catalog),
                            catalog.default_provider,
                            catalog.default_model
                        );
                    }
                    Err(error) => println!(
                        "{name}: refused code={} tier={tier} elapsed_ms={} leak={}",
                        error.code.as_str(),
                        call.elapsed().as_millis(),
                        leaks(&error.message)
                    ),
                }
            }
            Some(Discovered::NotInstalled) => println!("{name}: not_installed"),
            Some(Discovered::ProbeFailed(message)) => {
                println!(
                    "{name}: probe_failed leak={} message_len={}",
                    leaks(message),
                    message.len()
                );
            }
            Some(Discovered::UntrustedFile(message)) => {
                println!("{name}: untrusted_file leak={}", leaks(message));
            }
            _ => println!("{name}: missing_from_report"),
        }
    }
    Ok(())
}
