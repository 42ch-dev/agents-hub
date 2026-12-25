//! Read-only, zero-credential model catalog adapters for headless CLIs.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncReadExt;

use crate::catalog::{CatalogCwd, is_unicode_format};
use crate::discovery_impl::{AbortOnDrop, LeaderExitWait, flush_task};
use crate::manifest::{CatalogParser, CliRecipe};
use crate::supervise::{
    AbortObservation, LeaderState, ReclaimBudget, ReclaimReason, ReclaimRequest, SpawnSpec,
    StdioMode, Supervisor, classify_reclaim, ensure_reclaimed,
};
use crate::{
    CatalogSource, ModelCatalog, ModelInfo, ProviderInfo, ProviderKind, Refusal, Refused,
    VerifiedRuntime, readonly_reason,
};

const CLI_BUDGET: Duration = Duration::from_secs(30);
const CLI_WAIT_BUDGET: Duration = Duration::from_secs(2);
const MAX_CLI_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_CLI_STDERR_BYTES: usize = 64 * 1024;
const MAX_CLI_LINES: usize = 4096;
const HOST_AUTH_UNAVAILABLE_MESSAGE: &str = "catalog host authentication is unavailable";
const STANDARD_AUTH_ERROR_MARKERS: [&str; 3] = [
    "not logged in",
    "not authenticated",
    "authentication required",
];

/// Production CLI deadline; `AGENTS_HUB_CATALOG_CLI_BUDGET_MS` injects a shorter
/// budget for fixture tests that exercise the deadline.
fn cli_budget() -> Duration {
    std::env::var("AGENTS_HUB_CATALOG_CLI_BUDGET_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|millis| *millis > 0)
        .map_or(CLI_BUDGET, Duration::from_millis)
}

fn protocol_error(message: &str) -> Refused {
    Refused {
        code: Refusal::ProtocolError,
        message: message.to_owned(),
        source: None,
        prompt_dispatched: false,
    }
}

fn standard_auth_error_markers() -> Vec<String> {
    STANDARD_AUTH_ERROR_MARKERS
        .iter()
        .map(|marker| (*marker).to_owned())
        .collect()
}

fn strip_ansi_and_format_chars(input: &str) -> Cow<'_, str> {
    if !input
        .chars()
        .any(|ch| ch == '\x1b' || is_unicode_format(ch))
    {
        return Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{07}' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some('\\') => {
                    chars.next();
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if !is_unicode_format(ch) {
            out.push(ch);
        }
    }
    Cow::Owned(out)
}

fn decode_cli_text<'a>(output: &'a [u8], error: &str) -> Result<Cow<'a, str>, Refused> {
    let text = std::str::from_utf8(output).map_err(|_| protocol_error(error))?;
    Ok(strip_ansi_and_format_chars(text))
}

fn reclaim_request(reason: ReclaimReason) -> ReclaimRequest {
    ReclaimRequest {
        reason,
        abort: AbortObservation::NotRequested,
        budget: ReclaimBudget::default(),
    }
}

#[derive(Default)]
struct StderrTail {
    bytes: VecDeque<u8>,
}

impl StderrTail {
    fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend(chunk.iter().copied());
        while self.bytes.len() > MAX_CLI_STDERR_BYTES {
            self.bytes.pop_front();
        }
    }

    fn snapshot(&self) -> Vec<u8> {
        self.bytes.iter().copied().collect()
    }
}

async fn drain_stderr_tail(mut stderr: tokio::process::ChildStderr, tail: Arc<Mutex<StderrTail>>) {
    let mut chunk = [0_u8; 4096];
    loop {
        match stderr.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                tail.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(&chunk[..count]);
            }
        }
    }
}

fn stderr_matches_auth(tail: Option<&[u8]>, markers: &[String]) -> bool {
    let Some(tail) = tail else {
        return false;
    };
    let lossy = String::from_utf8_lossy(tail);
    let text = strip_ansi_and_format_chars(&lossy).to_ascii_lowercase();
    markers.iter().any(|marker| {
        let marker = marker.trim().to_ascii_lowercase();
        !marker.is_empty() && text.contains(&marker)
    })
}

fn cli_failure(tail: Option<&[u8]>, markers: &[String]) -> Refused {
    if stderr_matches_auth(tail, markers) {
        Refused {
            code: Refusal::HostAuthUnavailable,
            message: HOST_AUTH_UNAVAILABLE_MESSAGE.to_owned(),
            source: None,
            prompt_dispatched: false,
        }
    } else {
        protocol_error("catalog CLI exited unsuccessfully")
    }
}

async fn run_cli<S: AsRef<OsStr>>(
    runtime: &VerifiedRuntime,
    args: &[S],
    auth_error_markers: &[String],
    budget: Duration,
) -> Result<Vec<u8>, Refused> {
    let cwd = CatalogCwd::new()?;
    let os_args: Vec<OsString> = args.iter().map(|arg| arg.as_ref().to_os_string()).collect();
    let read_stderr = !auth_error_markers.is_empty();
    let spec = SpawnSpec {
        program: runtime.canonical.as_path(),
        args: &os_args,
        cwd: cwd.path(),
        env: &[],
        stdin: StdioMode::Piped,
        stdout: StdioMode::Piped,
        stderr: if read_stderr {
            StdioMode::Piped
        } else {
            StdioMode::Null
        },
    };
    let spawn_failed = |error: Refused| Refused {
        code: Refusal::SpawnFailed,
        message: "catalog CLI process failed to start".to_owned(),
        source: Some(Box::new(error)),
        prompt_dispatched: false,
    };
    let (spawned, stderr) = if read_stderr {
        let (spawned, stderr) = Supervisor::new()
            .spawn_with_stderr(spec)
            .await
            .map_err(spawn_failed)?;
        (spawned, Some(stderr))
    } else {
        let spawned = Supervisor::new().spawn(spec).await.map_err(spawn_failed)?;
        (spawned, None)
    };
    let (mut tree, stdio) = spawned.into_parts();
    drop(stdio.stdin);
    let mut stdout = stdio.stdout;
    let stderr_tail_state = Arc::new(Mutex::new(StderrTail::default()));
    let stderr_task = stderr.map(|stderr| {
        AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
            stderr,
            Arc::clone(&stderr_tail_state),
        )))
    });
    let outcome = tokio::time::timeout(budget, async {
        let mut output = Vec::new();
        let mut buffer = [0_u8; 8192];
        let mut read_done = false;
        let mut status: Option<Result<std::process::ExitStatus, ()>> = None;
        let mut leader_exit_wait = LeaderExitWait::default();
        loop {
            if status.is_none() {
                match tree.leader() {
                    LeaderState::Exited(exit) => {
                        status = Some(Ok(exit));
                        leader_exit_wait.mark_exited();
                    }
                    LeaderState::Alive => {}
                    LeaderState::AlreadyReaped | LeaderState::ObservationFailed => {
                        status = Some(Err(()));
                        leader_exit_wait.mark_exited();
                    }
                }
            }
            if read_done && status.is_some() {
                break;
            }
            if read_done {
                tokio::time::sleep(Duration::from_millis(5)).await;
                continue;
            }
            if leader_exit_wait.drained() {
                break;
            }
            tokio::select! {
                read = stdout.read(&mut buffer) => match read {
                    Ok(0) => read_done = true,
                    Ok(count) => {
                        if output.len().saturating_add(count) > MAX_CLI_STDOUT_BYTES {
                            return (
                                Err(protocol_error("catalog CLI output exceeded byte cap")),
                                Err(()),
                            );
                        }
                        output.extend_from_slice(&buffer[..count]);
                    }
                    Err(_) => {
                        return (
                            Err(protocol_error("catalog CLI output read failed")),
                            Err(()),
                        );
                    }
                },
                () = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
        }
        (Ok(output), status.unwrap_or(Err(())))
    })
    .await;
    let reason = if outcome.is_err() {
        ReclaimReason::Timeout
    } else {
        ReclaimReason::Shutdown
    };
    let observed_exit = matches!(&outcome, Ok((Ok(_), Ok(_))));
    let mut stderr_task = stderr_task;
    if !observed_exit {
        stderr_task = None;
    }
    let proof = tree.reclaim(reclaim_request(reason)).await;
    let stderr_tail = if observed_exit {
        if let Some(task) = stderr_task.and_then(AbortOnDrop::into_inner) {
            flush_task(Some(task), CLI_WAIT_BUDGET).await;
        }
        Some(
            stderr_tail_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .snapshot(),
        )
    } else {
        None
    };
    let (output, status) = match outcome {
        Ok(result) => result,
        Err(_) => {
            return Err(classify_reclaim(
                proof,
                Refused {
                    code: Refusal::Timeout,
                    message: "catalog CLI deadline elapsed".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                },
            ));
        }
    };
    let output = match output {
        Ok(output) => output,
        Err(error) => return Err(classify_reclaim(proof, error)),
    };
    let status = match status {
        Ok(status) => status,
        Err(()) => {
            return Err(classify_reclaim(
                proof,
                protocol_error("catalog CLI process wait failed"),
            ));
        }
    };
    if !status.success() {
        return Err(classify_reclaim(
            proof,
            cli_failure(stderr_tail.as_deref(), auth_error_markers),
        ));
    }
    ensure_reclaimed(&proof)?;
    Ok(output)
}

/// Reads the sanitized provider/model catalog from `kimi provider list --json`.
///
/// # Errors
///
/// Returns `TIMEOUT` when the CLI deadline elapses and `PROTOCOL_ERROR` when the
/// process fails or its output is not the expected JSON shape.
pub(crate) async fn list_kimi(runtime: &VerifiedRuntime) -> Result<ModelCatalog, Refused> {
    let markers = standard_auth_error_markers();
    let output = run_cli(
        runtime,
        &["provider", "list", "--json"],
        &markers,
        cli_budget(),
    )
    .await?;
    let providers = parse_kimi(&output)?;
    Ok(ModelCatalog::readonly(
        CatalogSource::KimiProviderList,
        providers,
        readonly_reason::RUNTIME_MANAGED_DESTINATION,
    )
    .sanitized())
}

/// Reads the sanitized provider/model catalog from `opencode models`.
///
/// # Errors
///
/// Returns `TIMEOUT` when the CLI deadline elapses and `PROTOCOL_ERROR` when the
/// process fails or its output is not the expected line shape.
pub(crate) async fn list_opencode(runtime: &VerifiedRuntime) -> Result<ModelCatalog, Refused> {
    let markers = standard_auth_error_markers();
    let output = run_cli(runtime, &["models"], &markers, cli_budget()).await?;
    let providers = parse_opencode(&output)?;
    Ok(ModelCatalog::readonly(
        CatalogSource::OpencodeModels,
        providers,
        readonly_reason::RUNTIME_MANAGED_DESTINATION,
    )
    .sanitized())
}

/// Runs declarative CLI catalog recipes in order until one returns providers.
///
/// # Errors
///
/// Returns the last recipe refusal when every recipe fails, or `UNSUPPORTED`
/// when no recipe is declared.
pub(crate) async fn list_cli_recipes(
    runtime: &VerifiedRuntime,
    recipes: &[CliRecipe],
) -> Result<ModelCatalog, Refused> {
    let mut last_error = None;
    let mut saw_empty = false;
    for recipe in recipes {
        match run_recipe(runtime, recipe).await {
            Ok(providers) => {
                let catalog = if recipe.provider_kind == ProviderKind::HostManaged {
                    ModelCatalog::readonly(
                        CatalogSource::CliRecipe,
                        providers,
                        readonly_reason::HOST_MANAGED_DESTINATION,
                    )
                } else {
                    ModelCatalog::customizable(CatalogSource::CliRecipe, providers)
                }
                .sanitized();
                if !catalog.providers.is_empty() {
                    return Ok(catalog);
                }
                saw_empty = true;
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        if saw_empty {
            protocol_error("catalog CLI output has no models")
        } else {
            Refused {
                code: Refusal::Unsupported,
                message: "no declarative CLI catalog recipe declared".to_owned(),
                source: None,
                prompt_dispatched: false,
            }
        }
    }))
}

async fn run_recipe(
    runtime: &VerifiedRuntime,
    recipe: &CliRecipe,
) -> Result<Vec<ProviderInfo>, Refused> {
    let output = run_cli(
        runtime,
        &recipe.args,
        &recipe.auth_error_markers,
        cli_budget(),
    )
    .await?;
    parse_output(recipe.parser, &output)
}

fn parse_output(parser: CatalogParser, output: &[u8]) -> Result<Vec<ProviderInfo>, Refused> {
    match parser {
        CatalogParser::JsonProviderModels => parse_kimi(output),
        CatalogParser::LinesSlash => parse_opencode(output),
        CatalogParser::FlatModelLines => parse_flat_model_lines(output),
        CatalogParser::TsvModelDisplay => parse_tsv_model_display(output),
        CatalogParser::DashModelDisplay => parse_dash_model_display(output),
        CatalogParser::PiListModels => parse_pi_list_models(output),
    }
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_kimi(output: &[u8]) -> Result<Vec<ProviderInfo>, Refused> {
    let text = decode_cli_text(output, "kimi catalog output is not JSON")?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| protocol_error("kimi catalog output is not JSON"))?;
    let object = value
        .as_object()
        .ok_or_else(|| protocol_error("kimi catalog output is not an object"))?;
    let providers = object
        .get("providers")
        .and_then(Value::as_object)
        .ok_or_else(|| protocol_error("kimi catalog output is missing providers"))?;
    let models = object
        .get("models")
        .and_then(Value::as_object)
        .ok_or_else(|| protocol_error("kimi catalog output is missing models"))?;
    struct ProviderSlot {
        base_url: Option<String>,
        provider_type: Option<String>,
        models: BTreeMap<String, ModelInfo>,
    }
    let mut grouped: BTreeMap<String, ProviderSlot> = BTreeMap::new();
    for entry in models.values() {
        let Some(model) = entry.as_object() else {
            continue;
        };
        let Some(provider) = model.get("provider").and_then(Value::as_str) else {
            continue;
        };
        let Some(model_id) = model.get("model").and_then(Value::as_str) else {
            continue;
        };
        let slot = grouped.entry(provider.to_owned()).or_insert_with(|| {
            let provider_entry = providers.get(provider).and_then(Value::as_object);
            let base_url = provider_entry
                .and_then(|entry| entry.get("baseUrl"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let provider_type = provider_entry
                .and_then(|entry| entry.get("type"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            ProviderSlot {
                base_url,
                provider_type,
                models: BTreeMap::new(),
            }
        });
        let display_name = model
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let context_window = model.get("maxContextSize").and_then(Value::as_u64);
        let capabilities = string_array(model.get("capabilities"));
        let reasoning_efforts = string_array(model.get("supportEfforts"));
        let default_reasoning_effort = model
            .get("defaultEffort")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let info = ModelInfo::new(model_id.to_owned(), None, slot.base_url.clone())
            .with_display_name(display_name)
            .with_context_window(context_window)
            .with_capabilities(capabilities)
            .with_reasoning_efforts(reasoning_efforts)
            .with_default_reasoning_effort(default_reasoning_effort);
        slot.models.entry(model_id.to_owned()).or_insert(info);
    }
    Ok(grouped
        .into_iter()
        .map(|(id, slot)| {
            ProviderInfo::new(id, slot.models.into_values().collect())
                .with_provider_type(slot.provider_type)
                .with_base_url(slot.base_url)
        })
        .collect())
}

fn parse_opencode(output: &[u8]) -> Result<Vec<ProviderInfo>, Refused> {
    let text = decode_cli_text(output, "opencode catalog output is not UTF-8")?;
    let mut order: Vec<String> = Vec::new();
    let mut grouped: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut saw_nonblank = false;
    let mut saw_structural = false;
    for (index, line) in text.lines().enumerate() {
        if index >= MAX_CLI_LINES {
            return Err(protocol_error("opencode catalog output exceeded line cap"));
        }
        if line.trim().is_empty() {
            continue;
        }
        saw_nonblank = true;
        let segments: Vec<&str> = line.split('/').collect();
        if !(2..=3).contains(&segments.len())
            || segments.iter().any(|segment| segment.trim().is_empty())
        {
            continue;
        }
        saw_structural = true;
        let provider = segments[0];
        if !grouped.contains_key(provider) {
            order.push(provider.to_owned());
        }
        grouped
            .entry(provider.to_owned())
            .or_default()
            .insert(line.to_owned());
    }
    if saw_nonblank && !saw_structural {
        return Err(protocol_error(
            "opencode catalog output has no valid models",
        ));
    }
    Ok(order
        .into_iter()
        .map(|id| {
            let models = grouped
                .remove(&id)
                .unwrap_or_default()
                .into_iter()
                .map(|model_id| ModelInfo::new(model_id, None, None))
                .collect();
            ProviderInfo::new(id, models)
        })
        .collect())
}

/// Parses a `get_available_models` response into real providers grouped by provider id.
///
/// Entries missing string `provider` or `id` fields are structurally malformed and
/// skipped; invalid values are dropped or cleared by catalog sanitization.
///
/// # Errors
///
/// Returns `PROTOCOL_ERROR` when the response omits the `models` array.
#[cfg(any(feature = "pi-rpc", feature = "omp-rpc"))]
pub(crate) fn parse_available_models(data: &Value) -> Result<Vec<ProviderInfo>, Refused> {
    let entries = data
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| protocol_error("RPC get_available_models response is missing models"))?;
    let mut providers: Vec<ProviderInfo> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for entry in entries {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let Some(provider) = object.get("provider").and_then(Value::as_str) else {
            continue;
        };
        let Some(model_id) = object.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !seen.insert((provider.to_owned(), model_id.to_owned())) {
            continue;
        }
        let api = object.get("api").and_then(Value::as_str).map(str::to_owned);
        let base_url = object
            .get("baseUrl")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let display_name = object
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let context_window = object.get("contextWindow").and_then(Value::as_u64);
        let max_output_tokens = object.get("maxTokens").and_then(Value::as_u64);
        let mut capabilities = Vec::new();
        if object.get("reasoning").and_then(Value::as_bool) == Some(true) {
            capabilities.push("reasoning".to_owned());
        }
        let input_modalities = string_array(object.get("input"));
        let model = ModelInfo::new(model_id.to_owned(), api, base_url)
            .with_display_name(display_name)
            .with_context_window(context_window)
            .with_max_output_tokens(max_output_tokens)
            .with_capabilities(capabilities)
            .with_input_modalities(input_modalities);
        if let Some(existing) = providers
            .iter_mut()
            .find(|existing| existing.id == provider)
        {
            existing.models.push(model);
        } else {
            providers.push(ProviderInfo::new(provider.to_owned(), vec![model]));
        }
    }
    Ok(providers)
}

fn host_managed_provider(models: Vec<ModelInfo>) -> Vec<ProviderInfo> {
    if models.is_empty() {
        Vec::new()
    } else {
        vec![ProviderInfo::host_managed(models)]
    }
}

fn push_unique(models: &mut Vec<ModelInfo>, seen: &mut BTreeSet<String>, model: ModelInfo) {
    if seen.insert(model.model_id.clone()) {
        models.push(model);
    }
}

fn parse_flat_model_lines(output: &[u8]) -> Result<Vec<ProviderInfo>, Refused> {
    let text = decode_cli_text(output, "flat model catalog output is not UTF-8")?;
    let mut models = Vec::new();
    let mut seen = BTreeSet::new();
    let mut saw_content = false;
    let mut saw_first_line = false;
    for (index, raw_line) in text.lines().enumerate() {
        if index >= MAX_CLI_LINES {
            return Err(protocol_error(
                "flat model catalog output exceeded line cap",
            ));
        }
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if !saw_first_line {
            saw_first_line = true;
            if line.eq_ignore_ascii_case("MODEL") {
                continue;
            }
        }
        saw_content = true;
        push_unique(
            &mut models,
            &mut seen,
            ModelInfo::new(line.to_owned(), None, None),
        );
    }
    if models.is_empty() && saw_content {
        return Err(protocol_error(
            "flat model catalog output has no valid models",
        ));
    }
    Ok(host_managed_provider(models))
}

fn parse_tsv_model_display(output: &[u8]) -> Result<Vec<ProviderInfo>, Refused> {
    let text = decode_cli_text(output, "tsv model catalog output is not UTF-8")?;
    let mut models = Vec::new();
    let mut seen = BTreeSet::new();
    let mut saw_content = false;
    for (index, raw_line) in text.lines().enumerate() {
        if index >= MAX_CLI_LINES {
            return Err(protocol_error("tsv model catalog output exceeded line cap"));
        }
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.trim().is_empty() {
            continue;
        }
        saw_content = true;
        let Some((id, display)) = line.split_once('\t') else {
            continue;
        };
        let id = id.trim();
        let display = display.trim();
        let display_name = (!display.is_empty()).then(|| display.to_owned());
        push_unique(
            &mut models,
            &mut seen,
            ModelInfo::new(id.to_owned(), None, None).with_display_name(display_name),
        );
    }
    if models.is_empty() && saw_content {
        return Err(protocol_error(
            "tsv model catalog output has no valid models",
        ));
    }
    Ok(host_managed_provider(models))
}

fn parse_dash_model_display(output: &[u8]) -> Result<Vec<ProviderInfo>, Refused> {
    let text = decode_cli_text(output, "dash model catalog output is not UTF-8")?;
    let mut models = Vec::new();
    let mut seen = BTreeSet::new();
    let mut saw_content = false;
    for (index, raw_line) in text.lines().enumerate() {
        if index >= MAX_CLI_LINES {
            return Err(protocol_error(
                "dash model catalog output exceeded line cap",
            ));
        }
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.trim().is_empty() {
            continue;
        }
        saw_content = true;
        let Some((id, rest)) = line.split_once(" - ") else {
            continue;
        };
        let id = id.trim();
        let mut display = rest.trim().to_owned();
        let mut is_default = false;
        if display.ends_with(')')
            && let Some(open) = display.rfind('(')
        {
            let inside = &display[open + 1..display.len() - 1];
            let words: Vec<&str> = inside
                .split(',')
                .map(str::trim)
                .filter(|word| !word.is_empty())
                .collect();
            if !words.is_empty()
                && words
                    .iter()
                    .all(|word| matches!(*word, "current" | "default"))
            {
                is_default = true;
                display = display[..open].trim_end().to_owned();
            }
        }
        let display_name = (!display.is_empty()).then_some(display);
        push_unique(
            &mut models,
            &mut seen,
            ModelInfo::new(id.to_owned(), None, None)
                .with_display_name(display_name)
                .with_is_default(is_default),
        );
    }
    if models.is_empty() && saw_content {
        return Err(protocol_error(
            "dash model catalog output has no valid models",
        ));
    }
    Ok(host_managed_provider(models))
}

fn token_positions(line: &str) -> Vec<(usize, &str)> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (index, ch) in line.char_indices() {
        if ch.is_whitespace() {
            if let Some(start) = start.take() {
                tokens.push((start, &line[start..index]));
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(start) = start {
        tokens.push((start, &line[start..]));
    }
    tokens
}

fn parse_token_count(value: &str) -> Option<u64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let last = value.as_bytes().last().copied()?;
    let (number, multiplier) = match last {
        b'k' | b'K' => (&value[..value.len() - 1], 1_000_f64),
        b'm' | b'M' => (&value[..value.len() - 1], 1_000_000_f64),
        b'g' | b'G' => (&value[..value.len() - 1], 1_000_000_000_f64),
        _ => (value, 1_f64),
    };
    let parsed: f64 = number.parse().ok()?;
    if !parsed.is_finite() || parsed < 0.0 {
        return None;
    }
    let total = (parsed * multiplier).round();
    if total > u64::MAX as f64 {
        return None;
    }
    Some(total as u64)
}

fn utf16_column_byte_offset(line: &str, column: usize) -> usize {
    let mut units = 0;
    for (byte, ch) in line.char_indices() {
        if units >= column {
            return byte;
        }
        units += ch.len_utf16();
    }
    line.len()
}

fn parse_pi_list_models(output: &[u8]) -> Result<Vec<ProviderInfo>, Refused> {
    let text = decode_cli_text(output, "pi catalog output is not UTF-8")?;
    let mut columns: Option<Vec<(usize, &str)>> = None;
    let mut providers: Vec<(String, Vec<ModelInfo>, BTreeSet<String>)> = Vec::new();
    let mut provider_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut saw_content = false;
    for (index, raw_line) in text.lines().enumerate() {
        if index >= MAX_CLI_LINES {
            return Err(protocol_error("pi catalog output exceeded line cap"));
        }
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.trim().is_empty() {
            continue;
        }
        saw_content = true;
        let Some(header) = columns.as_ref() else {
            let tokens: Vec<(usize, &str)> = token_positions(line)
                .into_iter()
                .map(|(byte, token)| {
                    let column = line[..byte].chars().map(char::len_utf16).sum();
                    (column, token)
                })
                .collect();
            let labels: Vec<&str> = tokens.iter().map(|(_, token)| *token).collect();
            let expected = [
                "provider", "model", "context", "max-out", "thinking", "images",
            ];
            if labels.len() < expected.len() || labels[..expected.len()] != expected {
                return Err(protocol_error(
                    "pi catalog output has no model table header",
                ));
            }
            columns = Some(tokens);
            continue;
        };
        let field = |position: usize| -> &str {
            let Some((start, _)) = header.get(position) else {
                return "";
            };
            let start = utf16_column_byte_offset(line, *start);
            let end = header
                .get(position + 1)
                .map(|(next, _)| utf16_column_byte_offset(line, *next))
                .unwrap_or(line.len());
            if start >= line.len() || end <= start {
                return "";
            }
            line.get(start..end).unwrap_or("").trim()
        };
        let provider = field(0);
        let model_id = field(1);
        let mut capabilities = Vec::new();
        if field(4).eq_ignore_ascii_case("yes") {
            capabilities.push("reasoning".to_owned());
        }
        let mut input_modalities = Vec::new();
        if field(5).eq_ignore_ascii_case("yes") {
            input_modalities.push("image".to_owned());
        }
        let model = ModelInfo::new(model_id.to_owned(), None, None)
            .with_context_window(parse_token_count(field(2)))
            .with_max_output_tokens(parse_token_count(field(3)))
            .with_capabilities(capabilities)
            .with_input_modalities(input_modalities);
        let slot = *provider_index
            .entry(provider.to_owned())
            .or_insert_with(|| {
                providers.push((provider.to_owned(), Vec::new(), BTreeSet::new()));
                providers.len() - 1
            });
        let (_, models, seen) = &mut providers[slot];
        if seen.insert(model_id.to_owned()) {
            models.push(model);
        }
    }
    if !saw_content {
        return Ok(Vec::new());
    }
    if columns.is_none() {
        return Err(protocol_error(
            "pi catalog output has no model table header",
        ));
    }
    Ok(providers
        .into_iter()
        .map(|(id, models, _)| ProviderInfo::new(id, models))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AbortObservation, Cleanup, LeaderExit, ReclaimProof, ReclaimReason, TreeExit};

    fn proof(tree_exit: TreeExit, cleanup: Cleanup, reason: ReclaimReason) -> ReclaimProof {
        ReclaimProof {
            pgid: Some(42),
            reason,
            leader_exit: LeaderExit::NotObserved,
            tree_exit,
            abort: AbortObservation::NotRequested,
            cleanup,
        }
    }

    fn sanitize_providers(providers: Vec<ProviderInfo>) -> ModelCatalog {
        ModelCatalog::customizable(CatalogSource::CliRecipe, providers).sanitized()
    }

    #[test]
    fn reclaim_failure_overrides_each_primary_cli_failure_and_keeps_its_cause() {
        for cause in [
            Refusal::SpawnFailed,
            Refusal::ProtocolError,
            Refusal::Timeout,
        ] {
            let error = classify_reclaim(
                proof(
                    TreeExit::Alive {
                        survivors: Vec::new(),
                    },
                    Cleanup::Failed {
                        detail: "fixture".to_owned(),
                    },
                    ReclaimReason::Shutdown,
                ),
                Refused {
                    code: cause,
                    message: "primary".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                },
            );
            assert_eq!(error.code, Refusal::DescendantsAlive);
            assert_eq!(
                error
                    .source
                    .as_ref()
                    .and_then(|source| source.downcast_ref::<Refused>())
                    .map(|cause| cause.code),
                Some(cause)
            );
        }
    }

    #[test]
    fn parse_kimi_reads_named_keys_and_preserves_rich_fields() {
        let output = br#"{
  "providers": {
    "managed:kimi-code": {
      "baseUrl": "https://api.kimi.example/v1",
      "type": "managed",
      "apiKey": "secret-key-sentinel",
      "oauth": {"token": "oauth-token-sentinel"}
    },
    "other": {
      "baseUrl": "http://user@host/v1",
      "apiKey": "secret-key-sentinel"
    }
  },
  "models": {
    "managed:kimi-code/kimi-k2": {
      "provider": "managed:kimi-code",
      "model": "kimi-k2",
      "displayName": "Kimi K2",
      "maxContextSize": 128000,
      "capabilities": ["chat", "api_key"],
      "supportEfforts": ["low", "high"],
      "defaultEffort": "high",
      "apiKey": "secret-key-sentinel"
    },
    "managed:kimi-code/kimi-k2-duplicate": {
      "provider": "managed:kimi-code",
      "model": "kimi-k2"
    },
    "managed:kimi-code/kimi-k2.5": {
      "provider": "managed:kimi-code",
      "model": "kimi-k2.5",
      "displayName": "https://leak.example/v1"
    },
    "managed:kimi-code/bad-model": {
      "provider": "managed:kimi-code",
      "model": "bad model"
    },
    "sk-proj-abcdef/model-y": {
      "provider": "sk-proj-abcdef",
      "model": "model-y"
    },
    "other/model-x": {
      "provider": "other",
      "model": "model-x"
    }
  }
}"#;
        let providers = parse_kimi(output).expect("parse kimi");
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["managed:kimi-code", "other", "sk-proj-abcdef"]
        );
        assert_eq!(providers[0].models.len(), 3);
        let catalog = sanitize_providers(providers);
        assert_eq!(catalog.dropped_count, 3);
        assert_eq!(
            catalog
                .providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["managed:kimi-code", "other"]
        );
        let kimi = &catalog.providers[0];
        assert_eq!(kimi.kind, ProviderKind::Real);
        assert_eq!(kimi.provider_type.as_deref(), Some("managed"));
        assert_eq!(
            kimi.base_url.as_deref(),
            Some("https://api.kimi.example/v1")
        );
        assert_eq!(kimi.models.len(), 2);
        let k2 = &kimi.models[0];
        assert_eq!(k2.model_id, "kimi-k2");
        assert_eq!(k2.display_name.as_deref(), Some("Kimi K2"));
        assert_eq!(k2.context_window, Some(128_000));
        assert_eq!(k2.capabilities, vec!["chat"]);
        assert_eq!(k2.reasoning_efforts, vec!["low", "high"]);
        assert_eq!(k2.default_reasoning_effort.as_deref(), Some("high"));
        assert_eq!(k2.base_url.as_deref(), Some("https://api.kimi.example/v1"));
        assert_eq!(kimi.models[1].model_id, "kimi-k2.5");
        assert!(kimi.models[1].display_name.is_none());
        let other = &catalog.providers[1];
        assert!(other.base_url.is_none());
        assert!(other.provider_type.is_none());
        assert_eq!(other.models[0].model_id, "model-x");
        assert!(other.models[0].base_url.is_none());
        let encoded = serde_json::to_string(&catalog).expect("encode");
        assert!(!encoded.contains("secret-key-sentinel"));
        assert!(!encoded.contains("oauth-token-sentinel"));
    }

    #[test]
    fn parse_kimi_rejects_non_json_or_malformed_shapes() {
        for input in [
            &b"not-json"[..],
            &b"[]"[..],
            &b"{}"[..],
            &br#"{"providers":{}}"#[..],
            &br#"{"models":{}}"#[..],
        ] {
            let error = parse_kimi(input).expect_err("malformed kimi shape");
            assert_eq!(error.code, Refusal::ProtocolError);
        }
    }

    #[test]
    fn parse_opencode_groups_slash_models_and_skips_malformed_lines() {
        let output = b"openai/gpt-5.4\nalibaba-cn/antdigital/Ling-3.1-flash\n\nopenai/gpt-5.4-mini\nopenai/gpt-5.4\nprovider:scoped/model@latest\nopenai/access:token\nopenai/auth@key\nbad\nopenai/bad model\nsk-proj-abcdef/model-y\nopenai/a/b/c\n openai/trimmed\n";
        let providers = parse_opencode(output).expect("parse opencode");
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec![
                "openai",
                "alibaba-cn",
                "provider:scoped",
                "sk-proj-abcdef",
                " openai"
            ]
        );
        let catalog = sanitize_providers(providers);
        assert_eq!(catalog.dropped_count, 7);
        assert_eq!(
            catalog
                .providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["openai", "alibaba-cn", "provider:scoped"]
        );
        assert_eq!(
            catalog.providers[0]
                .models
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["openai/gpt-5.4", "openai/gpt-5.4-mini"]
        );
        assert_eq!(
            catalog.providers[1].models[0].model_id,
            "alibaba-cn/antdigital/Ling-3.1-flash"
        );
        assert_eq!(
            catalog.providers[2].models[0].model_id,
            "provider:scoped/model@latest"
        );
        assert!(
            catalog
                .providers
                .iter()
                .all(|p| p.kind == ProviderKind::Real)
        );
    }

    #[test]
    fn parse_opencode_accepts_blank_output_and_refuses_content_without_structure() {
        assert!(parse_opencode(b"\n  \n").expect("blank output").is_empty());
        let unsafe_only =
            parse_opencode(b"openai/access:token\n").expect("unsafe-only is structural");
        assert_eq!(unsafe_only.len(), 1);
        let catalog = sanitize_providers(unsafe_only);
        assert!(catalog.providers.is_empty());
        assert_eq!(catalog.dropped_count, 2);
        let error = parse_opencode(b"Usage: opencode models\n").expect_err("malformed-only");
        assert_eq!(error.code, Refusal::ProtocolError);
        let too_many = (0..=MAX_CLI_LINES)
            .map(|index| format!("openai/model-{index}\n"))
            .collect::<String>();
        let error = parse_opencode(too_many.as_bytes()).expect_err("line cap");
        assert_eq!(error.code, Refusal::ProtocolError);
    }

    #[test]
    fn parse_flat_model_lines_builds_one_host_managed_provider() {
        let providers =
            parse_flat_model_lines(b"model-a\n\nmodel-b\nmodel-a\nbad model\n").expect("flat");
        assert_eq!(providers.len(), 1);
        assert_eq!(
            providers[0]
                .models
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["model-a", "model-b", "bad model"]
        );
        let catalog = sanitize_providers(providers);
        assert_eq!(catalog.dropped_count, 1);
        let provider = &catalog.providers[0];
        assert_eq!(provider.id, ProviderInfo::HOST_MANAGED_ID);
        assert_eq!(provider.kind, ProviderKind::HostManaged);
        assert!(provider.display_name.is_none());
        assert!(!provider.is_default);
        assert_eq!(
            provider
                .models
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["model-a", "model-b"]
        );
        assert!(provider.models.iter().all(|m| !m.is_default));
        assert!(parse_flat_model_lines(b"\n  \n").expect("blank").is_empty());
        let invalid_only = parse_flat_model_lines(b"bad model\n").expect("invalid model parses");
        let catalog = sanitize_providers(invalid_only);
        assert!(catalog.providers.is_empty());
        assert_eq!(catalog.dropped_count, 2);
    }

    #[test]
    fn parse_flat_model_lines_trims_and_skips_only_the_first_line_header() {
        let providers =
            parse_flat_model_lines(b"\n  MODEL  \n  model-a  \nModel\nMODEL\nmodel-b\n")
                .expect("flat with header");
        assert_eq!(
            providers[0]
                .models
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["model-a", "Model", "MODEL", "model-b"]
        );
        assert!(
            parse_flat_model_lines(b"MODEL\n")
                .expect("header only")
                .is_empty()
        );
    }

    #[test]
    fn cli_decoding_strips_ansi_and_unicode_format_characters() {
        let stripped = strip_ansi_and_format_chars("plain");
        assert!(matches!(stripped, Cow::Borrowed("plain")));
        assert_eq!(
            &*strip_ansi_and_format_chars("\x1b[1;32mred\x1b[0m\u{200b}\u{202e}\u{feff}x"),
            "redx"
        );

        let dash = parse_dash_model_display(
            "\x1b[1mAvailable models\x1b[0m\n\
\x1b[32mauto\x1b[0m - \x1b[33mAuto\u{200b} Model\x1b[0m (current, default)\n\
\x1b[32mgpt-5\x1b[0m - GPT\u{202e} 5\u{feff}\n"
                .as_bytes(),
        )
        .expect("dash with ANSI");
        let models: Vec<(&str, Option<&str>, bool)> = dash[0]
            .models
            .iter()
            .map(|m| (m.model_id.as_str(), m.display_name.as_deref(), m.is_default))
            .collect();
        assert_eq!(
            models,
            vec![
                ("auto", Some("Auto Model"), true),
                ("gpt-5", Some("GPT 5"), false),
            ]
        );

        let flat = parse_flat_model_lines("\x1b[36mmodel-a\x1b[0m\u{200b}\n".as_bytes())
            .expect("flat with ANSI");
        assert_eq!(flat[0].models[0].model_id, "model-a");

        let tsv =
            parse_tsv_model_display("model-b\tModel\u{200b} B\n".as_bytes()).expect("tsv with Cf");
        assert_eq!(tsv[0].models[0].display_name.as_deref(), Some("Model B"));
    }

    #[test]
    fn cli_decoding_strips_osc_escape_sequences() {
        assert_eq!(
            &*strip_ansi_and_format_chars(
                "a\x1b]0;window title\x07b\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\c"
            ),
            "ablinkc"
        );
        assert_eq!(
            &*strip_ansi_and_format_chars("\x1b]0;unterminated title"),
            ""
        );

        let dash = parse_dash_model_display(
            "\x1b]0;terminal title\x07\x1b[32mauto\x1b[0m - Auto Model\n".as_bytes(),
        )
        .expect("dash with OSC");
        assert_eq!(dash[0].models[0].model_id, "auto");
        assert_eq!(
            dash[0].models[0].display_name.as_deref(),
            Some("Auto Model")
        );
    }

    #[test]
    fn parse_tsv_model_display_reads_rest_of_line() {
        let providers = parse_tsv_model_display(
            b"model-a\tModel A\nmodel-b\tModel B trailing\nunsafe\tapi_key\nmodel-c\t\nmissing-tab\nbad model\tBad\n",
        )
        .expect("tsv");
        assert_eq!(providers.len(), 1);
        assert_eq!(
            providers[0].models[2].display_name.as_deref(),
            Some("api_key")
        );
        assert_eq!(providers[0].models[4].model_id, "bad model");
        let catalog = sanitize_providers(providers);
        assert_eq!(catalog.dropped_count, 1);
        let provider = &catalog.providers[0];
        assert_eq!(provider.kind, ProviderKind::HostManaged);
        assert_eq!(provider.id, ProviderInfo::HOST_MANAGED_ID);
        let models: Vec<(&str, Option<&str>)> = provider
            .models
            .iter()
            .map(|model| (model.model_id.as_str(), model.display_name.as_deref()))
            .collect();
        assert_eq!(
            models,
            vec![
                ("model-a", Some("Model A")),
                ("model-b", Some("Model B trailing")),
                ("unsafe", None),
                ("model-c", None),
            ]
        );
        assert!(parse_tsv_model_display(b"").expect("empty").is_empty());
        assert_eq!(
            parse_tsv_model_display(b"missing-tab\n")
                .expect_err("no valid models")
                .code,
            Refusal::ProtocolError
        );
    }

    #[test]
    fn parse_dash_model_display_reads_current_and_default_markers() {
        let output = b"Available models\n\n\
auto - Auto (current, default)\n\
fast - Fast Model (current)\n\
pro - Pro (default)\n\
beta - Beta (beta)\n\
mixed - Mixed Name (current, beta)\n\
unsafe - api_key (default)\n\
bad model - Bad\n";
        let providers = parse_dash_model_display(output).expect("dash");
        assert_eq!(providers.len(), 1);
        assert_eq!(
            providers[0].models[5].display_name.as_deref(),
            Some("api_key")
        );
        let catalog = sanitize_providers(providers);
        assert_eq!(catalog.dropped_count, 1);
        let provider = &catalog.providers[0];
        assert_eq!(provider.kind, ProviderKind::HostManaged);
        assert_eq!(provider.id, ProviderInfo::HOST_MANAGED_ID);
        let models: Vec<(&str, Option<&str>, bool)> = provider
            .models
            .iter()
            .map(|model| {
                (
                    model.model_id.as_str(),
                    model.display_name.as_deref(),
                    model.is_default,
                )
            })
            .collect();
        assert_eq!(
            models,
            vec![
                ("auto", Some("Auto"), true),
                ("fast", Some("Fast Model"), true),
                ("pro", Some("Pro"), true),
                ("beta", Some("Beta (beta)"), false),
                ("mixed", Some("Mixed Name (current, beta)"), false),
                ("unsafe", None, true),
            ]
        );
        assert!(parse_dash_model_display(b"").expect("empty").is_empty());
        assert_eq!(
            parse_dash_model_display(b"Available models\n")
                .expect_err("heading only")
                .code,
            Refusal::ProtocolError
        );
    }

    #[cfg(any(feature = "pi-rpc", feature = "omp-rpc"))]
    #[test]
    fn parse_available_models_keeps_valid_models_with_unsafe_optional_fields() {
        let data = serde_json::json!({
            "models": [
                {"provider": "alpha", "id": "safe", "api": "openai-completions", "baseUrl": "https://alpha.example/v1"},
                {"provider": "alpha", "id": "unsafe-fields", "api": "api_key", "baseUrl": "https://user:pass@alpha.example/v1"},
                {"provider": "alpha", "id": "blank-fields", "api": "", "baseUrl": ""},
                {"provider": "alpha", "id": "wrong-types", "api": 7, "baseUrl": false},
                {"provider": "bad provider", "id": "skipped-provider"},
                {"provider": "alpha", "id": "../escape"},
                {"provider": "beta", "id": "b1"},
                {"provider": "alpha", "id": "a2"},
                "not-an-object"
            ]
        });
        let providers = parse_available_models(&data).expect("available models");
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["alpha", "bad provider", "beta"]
        );
        assert_eq!(
            providers[0]
                .models
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "safe",
                "unsafe-fields",
                "blank-fields",
                "wrong-types",
                "../escape",
                "a2"
            ]
        );
        let catalog = sanitize_providers(providers);
        assert_eq!(catalog.dropped_count, 3);
        assert_eq!(
            catalog
                .providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "beta"]
        );
        assert!(
            catalog
                .providers
                .iter()
                .all(|p| p.kind == ProviderKind::Real)
        );
        assert_eq!(
            catalog.providers[0]
                .models
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["safe", "unsafe-fields", "blank-fields", "wrong-types", "a2"]
        );
        let safe = &catalog.providers[0].models[0];
        assert_eq!(safe.api.as_deref(), Some("openai-completions"));
        assert_eq!(safe.base_url.as_deref(), Some("https://alpha.example/v1"));
        for model in &catalog.providers[0].models[1..4] {
            assert_eq!(model.api, None, "{}", model.model_id);
            assert_eq!(model.base_url, None, "{}", model.model_id);
        }
        assert_eq!(catalog.providers[1].models[0].model_id, "b1");
        assert_eq!(catalog.providers[1].models[0].api, None);
        assert_eq!(catalog.providers[1].models[0].base_url, None);
    }

    #[cfg(any(feature = "pi-rpc", feature = "omp-rpc"))]
    #[test]
    fn parse_available_models_preserves_rich_fields_and_deduplicates() {
        let data = serde_json::json!({
            "models": [
                {
                    "provider": "alpha",
                    "id": "rich",
                    "api": "openai-completions",
                    "baseUrl": "https://alpha.example/v1",
                    "name": "Rich Model",
                    "contextWindow": 200000,
                    "maxTokens": 32000,
                    "reasoning": true,
                    "input": ["text", "image", 7]
                },
                {
                    "provider": "alpha",
                    "id": "rich",
                    "name": "Duplicate Wins?",
                    "contextWindow": 1,
                    "reasoning": false
                },
                {
                    "provider": "beta",
                    "id": "rich",
                    "name": "https://leak.example/v1",
                    "contextWindow": "not-a-number",
                    "maxTokens": -5,
                    "reasoning": "yes",
                    "input": "image"
                },
                {
                    "provider": "alpha",
                    "id": "plain",
                    "reasoning": false,
                    "input": ["text", "api_key"]
                }
            ]
        });
        let providers = parse_available_models(&data).expect("available models");
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["alpha", "beta"]
        );
        assert_eq!(
            providers[0]
                .models
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["rich", "plain"]
        );
        let catalog = sanitize_providers(providers);
        let alpha = &catalog.providers[0];
        let rich = &alpha.models[0];
        assert_eq!(rich.display_name.as_deref(), Some("Rich Model"));
        assert_eq!(rich.context_window, Some(200_000));
        assert_eq!(rich.max_output_tokens, Some(32_000));
        assert_eq!(rich.capabilities, vec!["reasoning"]);
        assert_eq!(rich.input_modalities, vec!["text", "image"]);
        let plain = &alpha.models[1];
        assert_eq!(plain.display_name, None);
        assert_eq!(plain.context_window, None);
        assert_eq!(plain.max_output_tokens, None);
        assert!(plain.capabilities.is_empty());
        assert_eq!(plain.input_modalities, vec!["text"]);
        let beta = &catalog.providers[1];
        let invalid = &beta.models[0];
        assert_eq!(invalid.display_name, None);
        assert_eq!(invalid.context_window, None);
        assert_eq!(invalid.max_output_tokens, None);
        assert!(invalid.capabilities.is_empty());
        assert!(invalid.input_modalities.is_empty());
    }

    #[cfg(any(feature = "pi-rpc", feature = "omp-rpc"))]
    #[test]
    fn parse_available_models_refuses_missing_models_array() {
        for data in [serde_json::json!({}), serde_json::json!({"models": "nope"})] {
            let error = parse_available_models(&data).expect_err("missing models");
            assert_eq!(error.code, Refusal::ProtocolError);
        }
    }

    #[test]
    fn parse_pi_list_models_clamps_short_rows_to_line_length() {
        let header =
            "provider       model                     context  max-out  thinking  images\n";
        let short_row = format!(
            "{:<15}{:<26}{:<9}{:<9}{}",
            "deepseek", "deepseek-flash", "200K", "384K", "yes"
        );
        assert_eq!(short_row.len(), 62);
        let output = format!("{header}{short_row}\n");
        let providers = parse_pi_list_models(output.as_bytes()).expect("pi short row");
        assert_eq!(providers[0].id, "deepseek");
        let model = &providers[0].models[0];
        assert_eq!(model.model_id, "deepseek-flash");
        assert_eq!(model.context_window, Some(200_000));
        assert_eq!(model.max_output_tokens, Some(384_000));
        assert_eq!(model.capabilities, vec!["reasoning"]);
        assert!(model.input_modalities.is_empty());
    }

    #[test]
    fn parse_pi_list_models_handles_cjk_and_wide_columns() {
        let output = "provider       model                     context  max-out  thinking  images\n\
深度求索           deepseek-flash            1M       384K     yes       yes   \n\
deepseek       中文模型                      204.8K   131.1K   no        no    \n\
moonshotai     模型-🚀-v1                  1.0M     1.0M     yes       no    \n";
        let providers = parse_pi_list_models(output.as_bytes()).expect("pi cjk table");
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["深度求索", "deepseek", "moonshotai"]
        );
        let cjk_provider = &providers[0].models[0];
        assert_eq!(cjk_provider.model_id, "deepseek-flash");
        assert_eq!(cjk_provider.context_window, Some(1_000_000));
        assert_eq!(cjk_provider.max_output_tokens, Some(384_000));
        assert_eq!(cjk_provider.capabilities, vec!["reasoning"]);
        assert_eq!(cjk_provider.input_modalities, vec!["image"]);
        let cjk_model = &providers[1].models[0];
        assert_eq!(cjk_model.model_id, "中文模型");
        assert_eq!(cjk_model.context_window, Some(204_800));
        assert_eq!(cjk_model.max_output_tokens, Some(131_100));
        assert!(cjk_model.capabilities.is_empty());
        assert!(cjk_model.input_modalities.is_empty());
        let wide_model = &providers[2].models[0];
        assert_eq!(wide_model.model_id, "模型-🚀-v1");
        assert_eq!(wide_model.context_window, Some(1_000_000));
        assert_eq!(wide_model.capabilities, vec!["reasoning"]);
        assert!(wide_model.input_modalities.is_empty());
    }

    #[test]
    fn parse_pi_list_models_handles_empty_and_malformed_wide_rows() {
        let header =
            "provider       model                     context  max-out  thinking  images\n";
        let providers = parse_pi_list_models(
            format!(
                "{header}深\n\
deepseek       \n\
abcdefghijklmn🚀                \n"
            )
            .as_bytes(),
        )
        .expect("malformed rows stay structurally parseable");
        assert_eq!(providers.len(), 3);
        assert_eq!(providers[0].id, "深");
        assert_eq!(providers[0].models[0].model_id, "");
        assert_eq!(providers[1].id, "deepseek");
        assert_eq!(providers[1].models[0].model_id, "");
        assert_eq!(providers[2].id, "abcdefghijklmn🚀");
        assert_eq!(providers[2].models[0].model_id, "");
    }

    #[test]
    fn parse_pi_list_models_reads_table_columns() {
        let output =
            b"provider       model                     context  max-out  thinking  images\n\
deepseek       deepseek-flash            200K     384K     yes       yes\n\
deepseek       deepseek-v4-pro           1.0M     1M       no        no\n\
minimax        MiniMax-M2.7              204.8K   131.1K   yes       no\n\
bad provider   model-x                   1M       1M       no        yes\n\
deepseek       bad model                 1M       1M       no        no\n";
        let providers = parse_pi_list_models(output).expect("pi table");
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["deepseek", "minimax", "bad provider"]
        );
        let catalog = sanitize_providers(providers);
        assert_eq!(catalog.dropped_count, 3);
        assert_eq!(
            catalog
                .providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["deepseek", "minimax"]
        );
        assert!(
            catalog
                .providers
                .iter()
                .all(|p| p.kind == ProviderKind::Real)
        );
        let deepseek = &catalog.providers[0];
        assert_eq!(deepseek.models.len(), 2);
        let flash = &deepseek.models[0];
        assert_eq!(flash.model_id, "deepseek-flash");
        assert_eq!(flash.context_window, Some(200_000));
        assert_eq!(flash.max_output_tokens, Some(384_000));
        assert_eq!(flash.capabilities, vec!["reasoning"]);
        assert_eq!(flash.input_modalities, vec!["image"]);
        let pro = &deepseek.models[1];
        assert_eq!(pro.context_window, Some(1_000_000));
        assert_eq!(pro.max_output_tokens, Some(1_000_000));
        assert!(pro.capabilities.is_empty());
        assert!(pro.input_modalities.is_empty());
        let minimax = &catalog.providers[1];
        assert_eq!(minimax.models[0].context_window, Some(204_800));
        assert_eq!(minimax.models[0].max_output_tokens, Some(131_100));

        assert!(parse_pi_list_models(b"\n").expect("blank").is_empty());
        assert!(
            parse_pi_list_models(
                b"provider       model                     context  max-out  thinking  images\n"
            )
            .expect("header only")
            .is_empty()
        );
        let invalid_rows = parse_pi_list_models(
            b"provider       model                     context  max-out  thinking  images\n\
bad provider   model-x                   1M       1M       no        yes\n\
deepseek       bad model                 1M       1M       no        no\n",
        )
        .expect("invalid rows parse structurally");
        let catalog = sanitize_providers(invalid_rows);
        assert!(catalog.providers.is_empty());
        assert_eq!(catalog.dropped_count, 4);
        for input in [
            &b"No models available. Use /login\n"[..],
            &b"some\ttable\n"[..],
        ] {
            assert_eq!(
                parse_pi_list_models(input)
                    .expect_err("missing header")
                    .code,
                Refusal::ProtocolError
            );
        }
    }

    #[test]
    fn stderr_classification_is_bounded_redacted_and_only_for_markers() {
        let markers = vec!["not logged in".to_owned(), "not authenticated".to_owned()];
        assert!(stderr_matches_auth(
            Some(b"Warning: NOT AUTHENTICATED at /secret/path\n"),
            &markers
        ));
        assert!(stderr_matches_auth(
            Some(b"Error: not \x1b[1mauthenticated\x1b[0m\n"),
            &markers
        ));
        assert!(!stderr_matches_auth(
            Some(b"Warning: something else\n"),
            &markers
        ));
        assert!(!stderr_matches_auth(Some(b"not authenticated"), &[]));
        assert!(!stderr_matches_auth(None, &markers));
        let refusal = cli_failure(Some(b"not logged in at /secret/path\n"), &markers);
        assert_eq!(refusal.code, Refusal::HostAuthUnavailable);
        assert_eq!(refusal.message, HOST_AUTH_UNAVAILABLE_MESSAGE);
        assert!(!refusal.message.contains("/secret/path"));
        assert!(refusal.source.is_none());
        let refusal = cli_failure(Some(b"plain failure\n"), &markers);
        assert_eq!(refusal.code, Refusal::ProtocolError);
    }

    #[cfg(unix)]
    fn verified_runtime(script: &std::path::Path) -> VerifiedRuntime {
        use crate::{ProfileBinding, SessionProfile, Transport};

        VerifiedRuntime::verify(
            "fixture".to_owned(),
            vec![ProfileBinding::new(
                "agentic".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Acp { args: Vec::new() },
            )],
            None,
            script,
        )
        .expect("verify fixture")
    }

    #[cfg(unix)]
    fn write_script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}")).expect("write fixture");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fixture");
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_cli_recipes_classifies_host_auth_without_leaking_stderr() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = write_script(
            dir.path(),
            "auth-failure",
            "printf 'Error: Not Authenticated for /secret/host/path\\n' >&2\nexit 1\n",
        );
        let runtime = verified_runtime(&script);
        let recipe = CliRecipe::new(vec!["models".to_owned()], CatalogParser::FlatModelLines)
            .with_provider_kind(ProviderKind::HostManaged)
            .with_auth_error_markers(vec!["not authenticated".to_owned()]);
        let error = list_cli_recipes(&runtime, &[recipe])
            .await
            .expect_err("auth failure");
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(error.message, HOST_AUTH_UNAVAILABLE_MESSAGE);
        assert!(!error.message.contains("/secret/host/path"));
        assert!(!error.message.contains("Not Authenticated"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_cli_recipes_ignores_stderr_markers_without_markers_or_on_success() {
        let dir = tempfile::tempdir().expect("tempdir");
        let success = write_script(
            dir.path(),
            "auth-success",
            "printf 'not authenticated\\n' >&2\nprintf 'model-a\\n'\n",
        );
        let runtime = verified_runtime(&success);
        let recipe = CliRecipe::new(vec!["models".to_owned()], CatalogParser::FlatModelLines)
            .with_provider_kind(ProviderKind::HostManaged)
            .with_auth_error_markers(vec!["not authenticated".to_owned()]);
        let catalog = list_cli_recipes(&runtime, &[recipe])
            .await
            .expect("successful exit wins");
        assert_eq!(catalog.source, CatalogSource::CliRecipe);
        assert!(!catalog.customizable);
        assert_eq!(
            catalog.readonly_reason.as_deref(),
            Some(readonly_reason::HOST_MANAGED_DESTINATION)
        );
        assert_eq!(catalog.providers[0].models[0].model_id, "model-a");

        let failure = write_script(
            dir.path(),
            "auth-marker-unread",
            "printf 'not authenticated\\n' >&2\nexit 1\n",
        );
        let runtime = verified_runtime(&failure);
        let no_markers = CliRecipe::new(vec!["models".to_owned()], CatalogParser::FlatModelLines)
            .with_provider_kind(ProviderKind::HostManaged);
        let error = list_cli_recipes(&runtime, &[no_markers])
            .await
            .expect_err("failure without markers");
        assert_eq!(error.code, Refusal::ProtocolError);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_cli_recipes_skips_empty_providers_and_refuses_all_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = write_script(
            dir.path(),
            "empty-then-good",
            "if [ \"$1\" = \"good\" ]; then printf 'openai/gpt-5\\n'; else printf '\\n'; fi\n",
        );
        let runtime = verified_runtime(&script);
        let empty_flat = CliRecipe::new(vec!["blank".to_owned()], CatalogParser::FlatModelLines)
            .with_provider_kind(ProviderKind::HostManaged);
        let good = CliRecipe::new(vec!["good".to_owned()], CatalogParser::LinesSlash);
        let catalog = list_cli_recipes(&runtime, &[empty_flat.clone(), good])
            .await
            .expect("empty first recipe falls through");
        assert_eq!(catalog.providers[0].id, "openai");

        let error = list_cli_recipes(&runtime, &[empty_flat])
            .await
            .expect_err("empty output is not a catalog");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.message, "catalog CLI output has no models");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_cli_recipes_falls_through_all_invalid_and_banner_output() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = write_script(
            dir.path(),
            "invalid-then-good",
            "case \"$1\" in\n\
             good) printf 'openai/gpt-5\\n' ;;\n\
             banner) printf 'Welcome to Kimi\\n' ;;\n\
             unsafe) printf 'openai/access:token\\n' ;;\n\
             pi-invalid) printf 'provider       model                     context  max-out  thinking  images\\ndeepseek       bad model                 1M       1M       no        no\\n' ;;\n\
             *) printf 'bad model\\n' ;;\n\
             esac\n",
        );
        let runtime = verified_runtime(&script);
        let invalid_flat =
            CliRecipe::new(vec!["invalid".to_owned()], CatalogParser::FlatModelLines)
                .with_provider_kind(ProviderKind::HostManaged);
        let banner_flat = CliRecipe::new(vec!["banner".to_owned()], CatalogParser::FlatModelLines)
            .with_provider_kind(ProviderKind::HostManaged);
        let unsafe_slash = CliRecipe::new(vec!["unsafe".to_owned()], CatalogParser::LinesSlash);
        let pi_invalid = CliRecipe::new(vec!["pi-invalid".to_owned()], CatalogParser::PiListModels);
        let good = CliRecipe::new(vec!["good".to_owned()], CatalogParser::LinesSlash);
        let catalog = list_cli_recipes(
            &runtime,
            &[
                invalid_flat.clone(),
                banner_flat.clone(),
                unsafe_slash.clone(),
                pi_invalid.clone(),
                good,
            ],
        )
        .await
        .expect("all-invalid and banner-only recipes fall through");
        assert_eq!(catalog.providers[0].id, "openai");

        for recipe in [invalid_flat, banner_flat, unsafe_slash, pi_invalid] {
            let error = list_cli_recipes(&runtime, std::slice::from_ref(&recipe))
                .await
                .expect_err("all-invalid recipe output refuses");
            assert_eq!(error.code, Refusal::ProtocolError);
            assert_eq!(error.message, "catalog CLI output has no models");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_cli_recipes_falls_back_in_order_and_returns_last_refusal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = write_script(
            dir.path(),
            "recipes",
            "if [ \"$1\" = \"good\" ]; then printf 'openai/gpt-5\\n'; else printf 'no slash here\\n'; fi\n",
        );
        let runtime = verified_runtime(&script);
        let first = CliRecipe::new(vec!["bad".to_owned()], CatalogParser::LinesSlash);
        let second = CliRecipe::new(vec!["good".to_owned()], CatalogParser::LinesSlash);
        let catalog = list_cli_recipes(&runtime, &[first.clone(), second.clone()])
            .await
            .expect("fallback recipe succeeds");
        assert!(catalog.customizable);
        assert_eq!(catalog.source, CatalogSource::CliRecipe);
        assert_eq!(catalog.providers[0].id, "openai");
        assert_eq!(catalog.providers[0].kind, ProviderKind::Real);

        let last = CliRecipe::new(vec!["bad".to_owned()], CatalogParser::TsvModelDisplay)
            .with_provider_kind(ProviderKind::HostManaged);
        let error = list_cli_recipes(&runtime, &[first, last])
            .await
            .expect_err("all recipes fail");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(
            error.message,
            "tsv model catalog output has no valid models"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stderr_tail_is_bounded_to_the_last_64_kib() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = write_script(
            dir.path(),
            "stderr-flood",
            "printf 'not authenticated\\n' >&2\ndd if=/dev/zero bs=1024 count=70 2>/dev/null | tr '\\0' 'a' >&2\nexit 1\n",
        );
        let runtime = verified_runtime(&script);
        let recipe = CliRecipe::new(vec!["models".to_owned()], CatalogParser::FlatModelLines)
            .with_provider_kind(ProviderKind::HostManaged)
            .with_auth_error_markers(vec!["not authenticated".to_owned()]);
        let error = list_cli_recipes(&runtime, &[recipe])
            .await
            .expect_err("failure outside the bounded tail");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(!error.message.contains("not authenticated"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_cli_recipes_without_recipes_is_unsupported() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = write_script(dir.path(), "noop", "exit 0\n");
        let runtime = verified_runtime(&script);
        let error = list_cli_recipes(&runtime, &[])
            .await
            .expect_err("no recipes");
        assert_eq!(error.code, Refusal::Unsupported);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn normal_path_reclaims_before_reaping_the_leader() {
        use std::os::unix::fs::PermissionsExt;

        use crate::{ProfileBinding, SessionProfile, Transport, VerifiedRuntime};

        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("reclaim-order");
        let script = dir.path().join("catalog-cli");
        std::fs::write(
            &script,
            r#"#!/bin/sh
set -eu
marker="$1"
exec 1>&-
sleep 0.5
printf 'exited\n' > "$marker"
exit 0
"#,
        )
        .expect("write fixture");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fixture");
        let runtime = VerifiedRuntime::verify(
            "fixture".to_owned(),
            vec![ProfileBinding::new(
                "acp".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Acp { args: Vec::new() },
            )],
            None,
            &script,
        )
        .expect("verify fixture");

        let output = run_cli(
            &runtime,
            &[marker.to_str().expect("utf-8 marker path")],
            &[],
            CLI_BUDGET,
        )
        .await
        .expect("normal path succeeds");
        assert!(output.is_empty());
        assert_eq!(
            std::fs::read_to_string(&marker).expect("reclaim ordering marker"),
            "exited\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn leader_exit_stops_waiting_for_stdout_eof() {
        use std::os::unix::fs::PermissionsExt;

        use crate::{ProfileBinding, SessionProfile, Transport, VerifiedRuntime};

        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("catalog-cli-holder");
        std::fs::write(
            &script,
            "#!/bin/sh\nset -eu\nprintf 'fixture\\n'\n/bin/sleep 30 &\nexit 0\n",
        )
        .expect("write fixture");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fixture");
        let runtime = VerifiedRuntime::verify(
            "fixture".to_owned(),
            vec![ProfileBinding::new(
                "acp".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Acp { args: Vec::new() },
            )],
            None,
            &script,
        )
        .expect("verify fixture");

        let output = run_cli(&runtime, &[] as &[&str], &[], Duration::from_secs(5))
            .await
            .expect("leader exit returns collected output without stdout EOF");
        assert_eq!(String::from_utf8_lossy(&output), "fixture\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdout_overflow_returns_protocol_error_without_waiting_for_stderr() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = write_script(
            dir.path(),
            "stdout-overflow",
            "dd if=/dev/zero bs=1024 count=5000 2>/dev/null | tr '\\0' 'a'\nsleep 30\n",
        );
        let runtime = verified_runtime(&script);
        let recipe = CliRecipe::new(vec!["models".to_owned()], CatalogParser::FlatModelLines)
            .with_provider_kind(ProviderKind::HostManaged)
            .with_auth_error_markers(vec!["not authenticated".to_owned()]);
        let started = std::time::Instant::now();
        let error = list_cli_recipes(&runtime, &[recipe])
            .await
            .expect_err("stdout cap exceeded");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.message, "catalog CLI output exceeded byte cap");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "overflow must not wait for the CLI deadline: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn clean_reclaim_keeps_the_primary_cli_failure() {
        let cause = Refused {
            code: Refusal::ProtocolError,
            message: "primary".to_owned(),
            source: None,
            prompt_dispatched: false,
        };
        let error = classify_reclaim(
            proof(
                TreeExit::Gone,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
                ReclaimReason::Shutdown,
            ),
            Refused {
                code: cause.code,
                message: cause.message.clone(),
                source: None,
                prompt_dispatched: false,
            },
        );
        assert_eq!(error.code, cause.code);
        assert_eq!(error.message, cause.message);
    }
}
