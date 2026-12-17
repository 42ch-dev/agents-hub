use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet};

use nsh_core::element::description::SetDescription;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct NshmSurface {
    interfaces: BTreeMap<String, BTreeSet<String>>,
    unions: BTreeMap<String, Vec<String>>,
    classes: BTreeMap<String, BTreeSet<String>>,
}

fn field_name(field: &str) -> &str {
    field
        .split_once(':')
        .map_or(field, |(name, _)| name)
        .trim()
        .trim_end_matches('?')
}

fn method_name(signature: &str) -> &str {
    let signature = signature.strip_prefix("static ").unwrap_or(signature);
    signature
        .split_once('(')
        .map_or(signature, |(name, _)| name)
        .trim()
}

fn parse_declarations(declarations: &str) -> NshmSurface {
    let lines: Vec<&str> = declarations.lines().collect();
    let mut surface = NshmSurface::default();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].trim();
        index += 1;
        if line.is_empty()
            || line.starts_with("/**")
            || line.starts_with("*/")
            || line.starts_with('*')
        {
            continue;
        }
        if let Some(rest) = line.strip_prefix("export interface ") {
            let name = rest
                .strip_suffix(" {")
                .unwrap_or(rest)
                .trim()
                .to_owned();
            let mut fields = BTreeSet::new();
            while index < lines.len() {
                let row = lines[index].trim();
                index += 1;
                if row == "}" {
                    break;
                }
                if row.is_empty() || row.starts_with("/**") || row.starts_with('*') {
                    continue;
                }
                let row = row.strip_suffix(';').unwrap_or(row).trim();
                if !row.is_empty() {
                    fields.insert(row.to_owned());
                }
            }
            surface.interfaces.insert(name, fields);
        } else if let Some(rest) = line.strip_prefix("export declare class ") {
            let name = rest
                .strip_suffix(" {")
                .unwrap_or(rest)
                .trim()
                .to_owned();
            let mut methods = BTreeSet::new();
            while index < lines.len() {
                let row = lines[index].trim();
                index += 1;
                if row == "}" {
                    break;
                }
                if row.is_empty()
                    || row.starts_with("/**")
                    || row.starts_with('*')
                    || row.starts_with("private constructor")
                    || row.starts_with("dispose(")
                    || row.starts_with("[Symbol.dispose]")
                {
                    continue;
                }
                let row = row.strip_suffix(';').unwrap_or(row).trim();
                if !row.is_empty() {
                    methods.insert(row.to_owned());
                }
            }
            surface.classes.insert(name, methods);
        } else if let Some(rest) = line.strip_prefix("export type ") {
            let (name, after_eq) = rest
                .split_once('=')
                .unwrap_or_else(|| panic!("malformed type declaration: {line}"));
            let name = name.trim().to_owned();
            let mut body = after_eq.trim().to_owned();
            if !body.ends_with(';') {
                while index < lines.len() {
                    let next = lines[index].trim();
                    if next.is_empty() || next.starts_with("export ") || next.starts_with("/**") {
                        break;
                    }
                    body.push('\n');
                    body.push_str(next);
                    index += 1;
                }
            }
            let body = body.trim_end_matches(';').trim();
            let members: Vec<String> = if body.contains('"') && !body.contains("kind:") {
                body.split('|')
                    .map(|member| member.trim().trim_matches('"').to_owned())
                    .filter(|member| !member.is_empty())
                    .collect()
            } else {
                body.lines()
                    .filter_map(|line| {
                        let start = line.find("kind: \"")? + "kind: \"".len();
                        let rest = &line[start..];
                        let end = rest.find('"')?;
                        Some(rest[..end].to_owned())
                    })
                    .collect()
            };
            surface.unions.insert(name, members);
        }
    }
    surface
}

fn scan_lib_exports(source: &str) -> BTreeSet<String> {
    let mut exports = BTreeSet::new();
    let mut rest = source;
    while let Some(start) = rest.find("pub use ") {
        rest = &rest[start + "pub use ".len()..];
        let Some(end) = rest.find(';') else {
            break;
        };
        let statement = &rest[..end];
        rest = &rest[end + 1..];
        if let Some(open) = statement.find('{') {
            let close = statement.rfind('}').unwrap_or(statement.len());
            for item in statement[open + 1..close].split(',') {
                let item = item.trim();
                if item.is_empty() {
                    continue;
                }
                let value = item.rsplit(" as ").next().unwrap_or(item);
                let name = value.split_whitespace().last().unwrap_or(value).trim();
                if !name.is_empty() {
                    exports.insert(name.to_owned());
                }
            }
        } else {
            let statement = statement.trim();
            if let Some(name) = statement.rsplit("::").next() {
                let name = name.trim();
                if !name.is_empty() {
                    exports.insert(name.to_owned());
                }
            }
        }
    }
    exports
}

fn scan_impl_methods(source: &str, marker: &str, prefix: &str, allow_pub_only: bool) -> BTreeSet<String> {
    let mut methods = BTreeSet::new();
    let Some(start) = source.find(marker) else {
        return methods;
    };
    let mut depth = 1_i32;
    for line in source[start + marker.len()..].lines() {
        let trimmed = line.trim();
        let function = if allow_pub_only {
            trimmed
                .strip_prefix("pub async fn ")
                .or_else(|| trimmed.strip_prefix("pub fn "))
        } else {
            trimmed
                .strip_prefix("async fn ")
                .or_else(|| trimmed.strip_prefix("fn "))
        };
        if let Some(rest) = function {
            let name = rest.split_once('(').map_or(rest, |(name, _)| name).trim();
            if !name.is_empty() {
                methods.insert(format!("{prefix}{name}"));
            }
        }
        depth += line.matches('{').count() as i32;
        depth -= line.matches('}').count() as i32;
        if depth == 0 {
            break;
        }
    }
    methods
}

fn rust_surface() -> BTreeSet<String> {
    let mut surface = scan_lib_exports(include_str!("../../agents-hub/src/lib.rs"));
    surface.extend(scan_impl_methods(
        include_str!("../../agents-hub/src/hub.rs"),
        "impl AgentsHub {",
        "AgentsHub::",
        true,
    ));
    surface.extend(scan_impl_methods(
        include_str!("../../agents-hub/src/contracts.rs"),
        "pub trait Session: Send + Sync {",
        "Session::",
        false,
    ));
    surface
}

fn nshm_surface() -> NshmSurface {
    let set = SetDescription::of(&agents_hub_nshm::registry()).expect("agents-hub registry");
    parse_declarations(&set.declarations)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairKind {
    Dto,
    Method,
    Union,
}

#[derive(Debug, Clone, Copy)]
struct Pair {
    rust: &'static str,
    nshm: &'static str,
    fields: &'static [(&'static str, &'static str)],
    kind: PairKind,
    signature: Option<&'static str>,
}

impl Pair {
    const fn dto(
        rust: &'static str,
        nshm: &'static str,
        fields: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self {
            rust,
            nshm,
            fields,
            kind: PairKind::Dto,
            signature: None,
        }
    }

    const fn method(rust: &'static str, nshm: &'static str, signature: &'static str) -> Self {
        Self {
            rust,
            nshm,
            fields: &[],
            kind: PairKind::Method,
            signature: Some(signature),
        }
    }

    const fn union(
        rust: &'static str,
        nshm: &'static str,
        members: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self {
            rust,
            nshm,
            fields: members,
            kind: PairKind::Union,
            signature: None,
        }
    }
}

const REFUSAL_MEMBERS: &[(&str, &str)] = &[
    ("NotInstalled", "NOT_INSTALLED"),
    ("ProbeFailed", "PROBE_FAILED"),
    ("UntrustedFile", "UNTRUSTED_FILE"),
    ("UnknownRuntime", "UNKNOWN_RUNTIME"),
    ("Unsupported", "UNSUPPORTED"),
    ("CapabilityUnproven", "CAPABILITY_UNPROVEN"),
    ("ConsentMissing", "CONSENT_MISSING"),
    ("PreludeStateMissing", "PRELUDE_STATE_MISSING"),
    ("SealSystemPromptNotEmpty", "SEAL_SYSTEM_PROMPT_NOT_EMPTY"),
    ("SealToolsNotEmpty", "SEAL_TOOLS_NOT_EMPTY"),
    ("SealHistoryNotEmpty", "SEAL_HISTORY_NOT_EMPTY"),
    ("PreludeModelUnreadable", "PRELUDE_MODEL_UNREADABLE"),
    ("PreludeModelListNotPinned", "PRELUDE_MODEL_LIST_NOT_PINNED"),
    ("DestinationChanged", "DESTINATION_CHANGED"),
    ("UpstreamChanged", "UPSTREAM_CHANGED"),
    ("SpawnFailed", "SPAWN_FAILED"),
    ("ProtocolError", "PROTOCOL_ERROR"),
    ("Timeout", "TIMEOUT"),
    ("Cancelled", "CANCELLED"),
    ("DescendantsAlive", "DESCENDANTS_ALIVE"),
    ("ReclaimUnverified", "RECLAIM_UNVERIFIED"),
    ("InvalidInput", "INVALID_INPUT"),
    ("HandleClosed", "HANDLE_CLOSED"),
    ("Internal", "INTERNAL"),
];

const PAIRS: &[Pair] = &[
    Pair::dto(
        "RuntimeHandle",
        "RuntimeView",
        &[("handle", "handle"), ("entry_id", "entry")],
    ),
    Pair::dto(
        "Capabilities",
        "CapabilityView",
        &[
            ("streaming", "streaming"),
            ("cancel", "cancel"),
            ("zero_tool_seal", "zeroToolSeal"),
            ("destination_attestation", "destinationAttestation"),
            ("permission_policy", "permissionPolicy"),
            ("mcp_injection", "mcpInjection"),
            ("resume", "resume"),
        ],
    ),
    Pair::method(
        "Refusal::ALL",
        "AgentsHub::refusalCodes",
        "static refusalCodes(): (RefusalCode)[]",
    ),
    Pair::union("Refusal::ALL", "RefusalCode", REFUSAL_MEMBERS),
    Pair::method(
        "Capabilities::NAMES",
        "AgentsHub::capabilityNames",
        "static capabilityNames(): (string)[]",
    ),
    Pair::dto(
        "ProbeReport",
        "ProbeView",
        &[
            ("runtime", "runtime"),
            ("driver", "driver"),
            ("negotiated", "negotiated"),
            ("handshake", "handshakeMs"),
        ],
    ),
    Pair::dto(
        "ModelCatalog",
        "ModelCatalogView",
        &[
            ("providers", "providers"),
            ("source", "source"),
            ("customizable", "customizable"),
            ("readonly_reason", "readonlyReason"),
        ],
    ),
    Pair::dto(
        "ProviderInfo",
        "ProviderView",
        &[("id", "id"), ("models", "models")],
    ),
    Pair::dto(
        "ModelInfo",
        "ModelView",
        &[
            ("model_id", "modelId"),
            ("api", "api"),
            ("base_url", "baseUrl"),
        ],
    ),
    Pair::dto("CatalogSource", "ModelCatalogView", &[("as_str", "source")]),
    Pair::dto(
        "Discovered",
        "DiscoveryView",
        &[
            ("runtimes", "runtimes"),
            ("not_installed", "notInstalled"),
            ("probe_failed", "probeFailed"),
            ("untrusted", "untrusted"),
            ("adaptations", "adaptations"),
            ("spellings", "spellings"),
        ],
    ),
    Pair::dto(
        "Adaptation",
        "AdaptationView",
        &[
            ("entry", "entry"),
            ("status", "status"),
            ("reason", "reason"),
        ],
    ),
    Pair::dto(
        "AdaptationStatus::ALL",
        "AdaptationView",
        &[("as_str", "status")],
    ),
    Pair::dto(
        "AdaptationReason::ALL",
        "AdaptationView",
        &[("as_str", "reason")],
    ),
    Pair::dto(
        "Entry",
        "SpellingView",
        &[("id", "spelling"), ("aliases", "entry")],
    ),
    Pair::dto(
        "Destination",
        "DestinationView",
        &[
            ("provider", "provider"),
            ("model_id", "modelId"),
            ("api", "api"),
            ("base_url", "baseUrl"),
        ],
    ),
    Pair::union(
        "TurnFrame",
        "FrameView",
        &[
            ("Text", "text"),
            ("Thought", "thought"),
            ("ToolCall", "tool_call"),
            ("ToolCallUpdate", "tool_call_update"),
            ("Status", "status"),
        ],
    ),
    Pair::dto(
        "StopReason",
        "StopView",
        &[("reason", "reason"), ("code", "code")],
    ),
    Pair::dto("TurnOutcome", "TurnOutcomeView", &[("stop", "stop")]),
    Pair::dto(
        "ReclaimProof",
        "ReclaimProofView",
        &[
            ("reason", "reason"),
            ("leader_exit", "leaderExit"),
            ("tree_exit", "treeExit"),
            ("survivors", "survivors"),
            ("abort", "abort"),
            ("cleanup", "cleanup"),
            ("escalated_to_kill", "escalatedToKill"),
            ("class", "class"),
        ],
    ),
    Pair::dto("ContractView", "ContractView", &[
        ("profile", "profile"),
        ("policy", "policy"),
    ]),
    Pair::dto(
        "TurnRequestView",
        "TurnRequestView",
        &[
            ("profile", "profile"),
            ("consent", "consent"),
            ("prompt", "prompt"),
            ("output_schema", "outputSchema"),
        ],
    ),
    Pair::dto(
        "PermissionRequestView",
        "PermissionRequestView",
        &[("tool", "tool"), ("summary", "summary")],
    ),
    Pair::dto(
        "PermissionDecisionView",
        "PermissionDecisionView",
        &[("allow", "allow")],
    ),
    Pair::method(
        "AgentsHub::discover",
        "AgentsHub::discover",
        "discover(): Promise<DiscoveryView>",
    ),
    Pair::method(
        "AgentsHub::capabilities",
        "AgentsHub::capabilities",
        "capabilities(runtime: RuntimeView): CapabilityView",
    ),
    Pair::method(
        "AgentsHub::probe",
        "AgentsHub::probe",
        "probe(runtime: RuntimeView): Promise<ProbeView>",
    ),
    Pair::method(
        "AgentsHub::list_models",
        "AgentsHub::listModels",
        "listModels(runtime: RuntimeView): Promise<ModelCatalogView>",
    ),
    Pair::method(
        "AgentsHub::open_session",
        "AgentsHub::openSession",
        "openSession(runtime: RuntimeView, contract: ContractView): Promise<Session>",
    ),
    Pair::dto("AgentsHub::cwd", "OpenOptions", &[("cwd", "cwd")]),
    Pair::method(
        "Session::turn",
        "Session::turn",
        "turn(request: TurnRequestView, onFrame: (onFrame: FrameView) => void): Promise<TurnOutcomeView>",
    ),
    Pair::method("Session::cancel", "Session::cancel", "cancel(): Promise<void>"),
    Pair::method(
        "Session::close",
        "Session::close",
        "close(): Promise<ReclaimProofView>",
    ),
];

const RUST_ONLY: &[(&str, &str)] = &[
    ("classify", "core facade classification consumed by NSHM AgentsHub::discover; not a JS export"),
    ("collapse_verdicts", "core discovery verdict collapse consumed by NSHM AgentsHub::discover; not a JS export"),
    ("same_transport", "core transport identity matcher; not a JS export"),
    ("readonly_reason", "catalog readonly reason constants; no direct JS export"),
    ("Driver", "Rust driver trait; NSHM exposes no driver registration"),
    ("Session", "Rust core session trait; NSHM Session class only maps its exposed methods"),
    ("FrameSink", "Rust-only frame delivery trait"),
    ("Supervisor", "Rust-only process supervision facade"),
    ("ReclaimClass", "Rust-only reclaim proof classification"),
    ("TreeExit", "Rust-only process tree exit observation"),
    ("Cleanup", "Rust-only cleanup observation"),
    ("AbortObservation", "Rust-only abort observation"),
    ("LeaderExit", "Rust-only leader exit observation"),
    ("ReclaimReason", "Rust-only reclaim request reason"),
    ("McpServer", "Rust-only MCP server descriptor; MCP injection is refused"),
    ("McpTransport", "Rust-only MCP transport enum"),
    ("SessionBounds", "Rust-only session resource bounds"),
    ("Attestation", "Rust-only prelude attestation evidence"),
    ("SessionSeal", "Rust-only sealed session state"),
    ("PureReasoning", "Rust-only sealed reasoning turn contract"),
    ("OneShotTask", "Rust-only stateless task contract"),
    ("TurnRequest", "Rust-only per-turn request union"),
    ("SessionOptions", "Rust-only driver session options"),
    ("VerifiedRuntime", "Rust-only verified executable metadata"),
    ("FileId", "Rust-only executable file identity"),
    ("RuntimeRegistry", "Rust-only runtime handle registry"),
    ("SessionHandle", "Rust-only opaque session handle"),
    ("TurnHandle", "Rust-only opaque turn handle"),
    ("manifest::*", "Rust-only layered manifest types and helpers"),
    ("discovery::*", "Rust-only discovery probe types and helpers"),
    ("Refused", "Rust-only refusal error value (refusal::Refused) backed by stable Refusal codes"),
    ("Sdk", "Rust-only native SDK identifier"),
    ("DriverId", "Rust-only driver identifier"),
    ("AgenticSession", "Rust-only resident session contract"),
    ("DenyAll", "Rust-only default permission policy"),
    ("PermissionDecision", "Rust-only driver permission decision enum"),
    ("PermissionPolicy", "Rust-only caller permission policy alias"),
    ("PermissionPolicyCall", "Rust-only posted permission decision handle"),
    ("PermissionRequest", "Rust-only driver permission request record"),
    ("Usage", "Rust-only turn token usage"),
    ("Transport", "Rust-only driver transport recipe"),
    ("AcpDriver", "feature-gated ACP driver"),
    ("AcpSession", "feature-gated ACP session"),
    ("dsh_monotonic_ns", "feature-gated DSH monotonic clock"),
    ("ClaudeDriver", "feature-gated Claude driver"),
    ("ClaudeSession", "feature-gated Claude session"),
    ("CodexCatalogDriver", "feature-gated Codex catalog driver"),
    ("CodexDriver", "feature-gated Codex driver"),
    ("CodexSession", "feature-gated Codex session"),
    ("DshApi", "feature-gated DSH API type"),
    ("DshDriver", "feature-gated DSH driver"),
    ("DshModelConfig", "feature-gated DSH model config"),
    ("DshSession", "feature-gated DSH session"),
    ("DshTimeouts", "feature-gated DSH timeouts"),
    ("OmpRpcCatalogDriver", "feature-gated omp RPC catalog driver"),
    ("OmpRpcDriver", "feature-gated omp RPC driver"),
    ("OmpRpcSession", "feature-gated omp RPC session"),
    ("OmpRpcTimeouts", "feature-gated omp RPC timeouts"),
    ("PiRpcDriver", "feature-gated pi RPC driver"),
    ("PiRpcSession", "feature-gated pi RPC session"),
    ("PiRpcTimeouts", "feature-gated pi RPC timeouts"),
    ("AgentsHub::new", "Rust-only facade constructor; NSHM AgentsHub::open wraps it"),
    ("AgentsHub::with_drivers", "Rust-only facade constructor for custom driver sets"),
    ("AgentsHub::with_cwd", "Rust-only facade builder for the working directory"),
    ("AgentsHub::register_driver", "Rust-only facade driver registration"),
    ("AgentsHub::registry", "Rust-only facade registry accessor"),
    ("AgentsHub::driver", "Rust-only facade driver lookup"),
    ("AgentsHub::register_runtime", "Rust-only facade runtime token registration"),
    ("AgentsHub::runtime_handle", "Rust-only facade runtime handle lookup"),
    ("AgentsHub::runtime_transport", "Rust-only facade runtime transport lookup"),
    ("AgentsHub::manifest", "Rust-only facade built-in manifest accessor"),
    ("Session::as_any", "Rust-only driver observation seam"),
    ("Session::id", "Rust-only opaque session handle accessor"),
    ("Session::capabilities", "Rust-only driver declared capability accessor"),
    ("Session::attest", "Rust-only prelude attestation collection"),
];

const NSHM_ONLY: &[(&str, &str)] = &[
    ("AgentsHub::open", "NSHM async factory builds the core AgentsHub and registers fixture drivers"),
    ("AgentsHub::ack", "NSHM JS acknowledgement clock observation; no headless contract counterpart"),
    ("AgentsHub::close", "NSHM hub lifecycle disposal; core facade has no close"),
    ("AgentsHub::dispose", "nsh-core automatic class disposal hook"),
    ("AgentsHub::parseRuntime", "NSHM opaque token shape parser over RuntimeView"),
    ("AgentsHub::parseRefusal", "NSHM thrown-error probe over RefusalView"),
    ("Session::beginLatencyTurn", "fixture-only latency measurement clock"),
    ("Session::ackLatencyFrame", "fixture-only latency acknowledgement recorder"),
    ("Session::takeLatencyReport", "fixture-only latency report"),
    ("Session::rpcWrites", "fixture-only transport write observation"),
    ("Session::dispose", "nsh-core automatic class disposal hook"),
    ("LatencyFrameView", "fixture-only latency frame DTO"),
    ("LatencyTurnView", "fixture-only latency report DTO"),
    ("RpcWriteView", "fixture-only RPC write count DTO"),
    ("RefusalView", "NSHM thrown-error view for stable refusal codes"),
    ("RefusalProbe", "NSHM thrown-error input probe"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Gap {
    MissingNshm(String),
    NshmFieldMismatch(String, String, String),
    UnclassifiedRustExport(String),
    UndocumentedNshmSurface(String),
}

fn is_documented_nshm(name: &str, pairs: &[Pair], nshm_only: &[(&str, &str)]) -> bool {
    pairs.iter().any(|pair| pair.nshm == name)
        || nshm_only.iter().any(|(allowed, _)| *allowed == name)
}

fn is_classified_rust(name: &str, pairs: &[Pair], rust_only: &[(&str, &str)]) -> bool {
    rust_only.iter().any(|(allowed, _)| *allowed == name)
        || pairs.iter().any(|pair| {
            pair.rust == name
                || pair
                    .rust
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.starts_with("::"))
        })
}

fn diff(
    rust_exports: &BTreeSet<String>,
    nshm: &NshmSurface,
    pairs: &[Pair],
    rust_only: &[(&str, &str)],
    nshm_only: &[(&str, &str)],
) -> Vec<Gap> {
    let mut gaps = Vec::new();
    for pair in pairs {
        match pair.kind {
            PairKind::Dto => {
                let Some(fields) = nshm.interfaces.get(pair.nshm) else {
                    gaps.push(Gap::MissingNshm(pair.rust.to_owned()));
                    continue;
                };
                for (_, nshm_field) in pair.fields {
                    if !fields
                        .iter()
                        .any(|field| field_name(field) == *nshm_field)
                    {
                        gaps.push(Gap::NshmFieldMismatch(
                            pair.rust.to_owned(),
                            pair.nshm.to_owned(),
                            (*nshm_field).to_owned(),
                        ));
                    }
                }
            }
            PairKind::Union => {
                let Some(members) = nshm.unions.get(pair.nshm) else {
                    gaps.push(Gap::MissingNshm(pair.rust.to_owned()));
                    continue;
                };
                for (_, nshm_member) in pair.fields {
                    if !members.iter().any(|member| member == nshm_member) {
                        gaps.push(Gap::NshmFieldMismatch(
                            pair.rust.to_owned(),
                            pair.nshm.to_owned(),
                            (*nshm_member).to_owned(),
                        ));
                    }
                }
            }
            PairKind::Method => {
                let (class, method) = pair.nshm.split_once("::").unwrap_or(("", pair.nshm));
                let found = nshm.classes.get(class).and_then(|signatures| {
                    signatures
                        .iter()
                        .find(|signature| method_name(signature) == method)
                });
                match found {
                    None => gaps.push(Gap::MissingNshm(pair.rust.to_owned())),
                    Some(signature) => {
                        if let Some(expected) = pair.signature
                            && signature != expected
                        {
                            gaps.push(Gap::NshmFieldMismatch(
                                pair.rust.to_owned(),
                                pair.nshm.to_owned(),
                                "signature".to_owned(),
                            ));
                        }
                    }
                }
            }
        }
    }
    for name in rust_exports {
        if !is_classified_rust(name, pairs, rust_only) {
            gaps.push(Gap::UnclassifiedRustExport(name.clone()));
        }
    }
    for name in nshm.interfaces.keys() {
        if !is_documented_nshm(name, pairs, nshm_only) {
            gaps.push(Gap::UndocumentedNshmSurface(name.clone()));
        }
    }
    for name in nshm.unions.keys() {
        if !is_documented_nshm(name, pairs, nshm_only) {
            gaps.push(Gap::UndocumentedNshmSurface(name.clone()));
        }
    }
    for (class, signatures) in &nshm.classes {
        for signature in signatures {
            let key = format!("{class}::{}", method_name(signature));
            if !is_documented_nshm(&key, pairs, nshm_only) {
                gaps.push(Gap::UndocumentedNshmSurface(key));
            }
        }
    }
    gaps
}

fn rust_nshm_parity_gaps() -> usize {
    diff(
        &rust_surface(),
        &nshm_surface(),
        PAIRS,
        RUST_ONLY,
        NSHM_ONLY,
    )
    .len()
}

#[test]
fn rust_nshm_parity_has_zero_gaps() {
    let gaps = diff(
        &rust_surface(),
        &nshm_surface(),
        PAIRS,
        RUST_ONLY,
        NSHM_ONLY,
    );
    println!("rust_nshm_parity_gaps = {}", gaps.len());
    assert_eq!(gaps.len(), rust_nshm_parity_gaps());
    assert_eq!(gaps.len(), 0, "parity gaps: {gaps:#?}");
}

#[test]
fn rust_names_exist() {
    let _ = TypeId::of::<agents_hub::Adaptation>();
    let _ = TypeId::of::<agents_hub::AdaptationReason>();
    let _ = TypeId::of::<agents_hub::AdaptationStatus>();
    let _ = TypeId::of::<agents_hub::Capabilities>();
    let _ = TypeId::of::<agents_hub::AgenticSession>();
    let _ = TypeId::of::<agents_hub::Attestation>();
    let _ = TypeId::of::<agents_hub::CatalogSource>();
    let _ = TypeId::of::<agents_hub::DenyAll>();
    let _ = TypeId::of::<agents_hub::Destination>();
    let _ = TypeId::of::<agents_hub::DriverId>();
    let _ = TypeId::of::<agents_hub::McpServer>();
    let _ = TypeId::of::<agents_hub::McpTransport>();
    let _ = TypeId::of::<agents_hub::ModelCatalog>();
    let _ = TypeId::of::<agents_hub::ModelInfo>();
    let _ = TypeId::of::<agents_hub::OneShotTask>();
    let _ = TypeId::of::<agents_hub::PermissionDecision>();
    let _ = TypeId::of::<agents_hub::PermissionPolicyCall>();
    let _ = TypeId::of::<agents_hub::PermissionRequest>();
    let _ = TypeId::of::<agents_hub::ProbeReport>();
    let _ = TypeId::of::<agents_hub::ProviderInfo>();
    let _ = TypeId::of::<agents_hub::PureReasoning>();
    let _ = TypeId::of::<agents_hub::Sdk>();
    let _ = TypeId::of::<agents_hub::SessionBounds>();
    let _ = TypeId::of::<agents_hub::SessionOptions>();
    let _ = TypeId::of::<agents_hub::SessionSeal>();
    let _ = TypeId::of::<agents_hub::StopReason>();
    let _ = TypeId::of::<agents_hub::Transport>();
    let _ = TypeId::of::<agents_hub::TurnFrame>();
    let _ = TypeId::of::<agents_hub::TurnOutcome>();
    let _ = TypeId::of::<agents_hub::TurnRequest>();
    let _ = TypeId::of::<agents_hub::Usage>();
    let _ = TypeId::of::<agents_hub::FileId>();
    let _ = TypeId::of::<agents_hub::RuntimeHandle>();
    let _ = TypeId::of::<agents_hub::RuntimeRegistry>();
    let _ = TypeId::of::<agents_hub::SessionHandle>();
    let _ = TypeId::of::<agents_hub::TurnHandle>();
    let _ = TypeId::of::<agents_hub::VerifiedRuntime>();
    let _ = TypeId::of::<agents_hub::AgentsHub>();
    let _ = TypeId::of::<agents_hub::Refusal>();
    let _ = TypeId::of::<agents_hub::Refused>();
    let _ = TypeId::of::<agents_hub::manifest::Entry>();
    let _ = TypeId::of::<agents_hub::supervise::ReclaimProof>();
    let _ = TypeId::of::<agents_hub::supervise::Supervisor>();
    let _ = TypeId::of::<agents_hub::supervise::ReclaimClass>();
    let _ = TypeId::of::<agents_hub::supervise::TreeExit>();
    let _ = TypeId::of::<agents_hub::supervise::Cleanup>();
    let _ = TypeId::of::<agents_hub::supervise::AbortObservation>();
    let _ = TypeId::of::<agents_hub::supervise::LeaderExit>();
    let _ = TypeId::of::<agents_hub::supervise::ReclaimReason>();
    let _ = std::any::type_name::<agents_hub::PermissionPolicy>();
    let _ = std::any::type_name::<dyn agents_hub::Driver>();
    let _ = std::any::type_name::<dyn agents_hub::Session>();
    let _ = std::any::type_name::<dyn agents_hub::FrameSink>();
    let _ = std::any::type_name::<agents_hub::manifest::Manifest>();
    let _ = std::any::type_name::<agents_hub::discovery::Discovered>();
    let _ = agents_hub::readonly_reason::RUNTIME_MANAGED_DESTINATION;
    let _ = agents_hub::classify;
    let _ = agents_hub::collapse_verdicts;
    let _: fn(&agents_hub::Transport, &agents_hub::Transport) -> bool = agents_hub::same_transport;
    let _ = agents_hub::AgentsHub::new;
    let _: fn(
        Vec<std::sync::Arc<dyn agents_hub::Driver>>,
        std::path::PathBuf,
    ) -> agents_hub::AgentsHub = agents_hub::AgentsHub::with_drivers;
    let _: fn(agents_hub::AgentsHub, std::path::PathBuf) -> agents_hub::AgentsHub =
        agents_hub::AgentsHub::with_cwd;
    let _ = agents_hub::AgentsHub::register_driver;
    let _ = agents_hub::AgentsHub::cwd;
    let _ = agents_hub::AgentsHub::registry;
    let _ = agents_hub::AgentsHub::driver;
    let _ = agents_hub::AgentsHub::register_runtime;
    let _ = agents_hub::AgentsHub::runtime_handle;
    let _ = agents_hub::AgentsHub::runtime_transport;
    let _ = agents_hub::AgentsHub::manifest;
    let _ = agents_hub::AgentsHub::discover;
    let _ = agents_hub::AgentsHub::capabilities;
    let _ = agents_hub::AgentsHub::probe;
    let _ = agents_hub::AgentsHub::list_models;
    let _ = agents_hub::AgentsHub::open_session;
    let _ = std::any::type_name::<agents_hub_nshm::ContractView>();
    let _ = std::any::type_name::<agents_hub_nshm::TurnRequestView>();
    let _ = std::any::type_name::<agents_hub_nshm::PermissionRequestView>();
    let _ = std::any::type_name::<agents_hub_nshm::PermissionDecisionView>();
    #[cfg(feature = "acp")]
    {
        let _ = TypeId::of::<agents_hub::AcpDriver>();
        let _ = TypeId::of::<agents_hub::AcpSession>();
    }
    #[cfg(feature = "dsh")]
    {
        let _ = agents_hub::dsh_monotonic_ns;
        let _ = TypeId::of::<agents_hub::DshApi>();
        let _ = TypeId::of::<agents_hub::DshDriver>();
        let _ = TypeId::of::<agents_hub::DshModelConfig>();
        let _ = TypeId::of::<agents_hub::DshSession>();
        let _ = TypeId::of::<agents_hub::DshTimeouts>();
    }
    #[cfg(feature = "claude")]
    {
        let _ = TypeId::of::<agents_hub::ClaudeDriver>();
        let _ = TypeId::of::<agents_hub::ClaudeSession>();
    }
    #[cfg(feature = "codex")]
    {
        let _ = TypeId::of::<agents_hub::CodexCatalogDriver>();
        let _ = TypeId::of::<agents_hub::CodexDriver>();
        let _ = TypeId::of::<agents_hub::CodexSession>();
    }
    #[cfg(feature = "omp-rpc")]
    {
        let _ = TypeId::of::<agents_hub::OmpRpcCatalogDriver>();
        let _ = TypeId::of::<agents_hub::OmpRpcDriver>();
        let _ = TypeId::of::<agents_hub::OmpRpcSession>();
        let _ = TypeId::of::<agents_hub::OmpRpcTimeouts>();
    }
    #[cfg(feature = "pi-rpc")]
    {
        let _ = TypeId::of::<agents_hub::PiRpcDriver>();
        let _ = TypeId::of::<agents_hub::PiRpcSession>();
        let _ = TypeId::of::<agents_hub::PiRpcTimeouts>();
    }
    let _ = <dyn agents_hub::Session as agents_hub::Session>::as_any;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::id;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::capabilities;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::attest;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::turn;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::cancel;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::close;
}

#[test]
fn refusal_and_adaptation_literals_match_core() {
    let nshm = nshm_surface();
    let refusal_literals: Vec<String> = agents_hub::Refusal::ALL
        .iter()
        .map(|refusal| refusal.as_str().to_owned())
        .collect();
    assert_eq!(
        nshm.unions.get("RefusalCode"),
        Some(&refusal_literals),
        "RefusalCode declaration drifted from Refusal::ALL"
    );
    let declarations = SetDescription::of(&agents_hub_nshm::registry())
        .expect("agents-hub registry")
        .declarations;
    for literal in ["detection_only", "model_server", "no_headless_transport"] {
        assert!(
            !declarations.contains(literal),
            "removed adaptation literal {literal} remains in declarations"
        );
    }
    for status in agents_hub::AdaptationStatus::ALL {
        let view: agents_hub_nshm::AdaptationView = agents_hub::Adaptation {
            entry: "fixture".to_owned(),
            status: *status,
            reason: agents_hub::AdaptationReason::None,
        }
        .into();
        assert_eq!(view.status, status.as_str());
    }
    for reason in agents_hub::AdaptationReason::ALL {
        let view: agents_hub_nshm::AdaptationView = agents_hub::Adaptation {
            entry: "fixture".to_owned(),
            status: agents_hub::AdaptationStatus::Ready,
            reason: *reason,
        }
        .into();
        assert_eq!(view.reason, reason.as_str());
    }
}

#[test]
fn diff_reports_an_omitted_nshm_dto() {
    let mut surface = nshm_surface();
    surface.interfaces.remove("ContractView");
    let gaps = diff(&rust_surface(), &surface, PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(gaps, vec![Gap::MissingNshm("ContractView".to_owned())]);
}

#[test]
fn diff_reports_an_omitted_nshm_field() {
    let mut surface = nshm_surface();
    surface
        .interfaces
        .get_mut("RuntimeView")
        .expect("RuntimeView declaration")
        .retain(|field| field_name(field) != "handle");
    let gaps = diff(&rust_surface(), &surface, PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(gaps.len(), 1, "unexpected gaps: {gaps:#?}");
    match &gaps[0] {
        Gap::NshmFieldMismatch(_, _, field) => assert_eq!(field, "handle"),
        other => panic!("expected NshmFieldMismatch naming handle, got {other:?}"),
    }
}

#[test]
fn diff_reports_an_unclassified_rust_export() {
    let mut exports = rust_surface();
    exports.insert("Bogus".to_owned());
    let gaps = diff(&exports, &nshm_surface(), PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(
        gaps,
        vec![Gap::UnclassifiedRustExport("Bogus".to_owned())]
    );
}

#[test]
fn diff_reports_an_undocumented_nshm_surface() {
    let mut surface = nshm_surface();
    surface.interfaces.insert(
        "Sneaky".to_owned(),
        BTreeSet::from(["field: string".to_owned()]),
    );
    let gaps = diff(&rust_surface(), &surface, PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(
        gaps,
        vec![Gap::UndocumentedNshmSurface("Sneaky".to_owned())]
    );
}

#[test]
fn diff_reports_an_omitted_method() {
    let mut surface = nshm_surface();
    surface
        .classes
        .get_mut("AgentsHub")
        .expect("AgentsHub declaration")
        .retain(|signature| method_name(signature) != "openSession");
    let gaps = diff(&rust_surface(), &surface, PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(
        gaps,
        vec![Gap::MissingNshm("AgentsHub::open_session".to_owned())]
    );
}

