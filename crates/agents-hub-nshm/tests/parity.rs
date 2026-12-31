use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet};

use nsh_core::element::description::SetDescription;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct NshmSurface {
    interfaces: BTreeMap<String, BTreeMap<String, String>>,
    unions: BTreeMap<String, UnionDecl>,
    classes: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum UnionDecl {
    Strings(Vec<String>),
    Tagged(BTreeMap<String, BTreeMap<String, String>>),
}

fn normalize_declaration(declaration: &str) -> String {
    declaration
        .trim()
        .trim_end_matches(';')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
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

fn parse_union_body(body: &str) -> UnionDecl {
    if !body.contains('{') {
        let members = body
            .split('|')
            .map(|member| member.trim().trim_matches('"').to_owned())
            .filter(|member| !member.is_empty())
            .collect();
        return UnionDecl::Strings(members);
    }
    let mut arms: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut current_kind: Option<String> = None;
    let mut current_fields = BTreeMap::new();
    for raw_line in body.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with("/**") || line.starts_with('*') {
            continue;
        }
        let mut starts_arm = false;
        if let Some(rest) = line.strip_prefix('|') {
            line = rest.trim();
            starts_arm = true;
        }
        if let Some(rest) = line.strip_prefix('{') {
            line = rest.trim();
            starts_arm = true;
        }
        if starts_arm {
            if let Some(kind) = current_kind.take() {
                arms.insert(kind, std::mem::take(&mut current_fields));
            }
            current_kind = None;
            current_fields = BTreeMap::new();
        }
        let mut closes_arm = false;
        if let Some(rest) = line.strip_suffix('}') {
            line = rest.trim();
            closes_arm = true;
        }
        let mut first_segment = starts_arm;
        for segment in line.split(';') {
            let segment = normalize_declaration(segment);
            if segment.is_empty() {
                continue;
            }
            if first_segment {
                first_segment = false;
                if let Some((key, value)) = segment.split_once(':') {
                    let key = key.trim();
                    let value = value.trim();
                    if !key.is_empty()
                        && value.starts_with('"')
                        && value.ends_with('"')
                        && value.len() >= 2
                    {
                        current_kind = Some(value.trim_matches('"').to_owned());
                        continue;
                    }
                }
            }
            if segment.contains(':') {
                let field = field_name(&segment).to_owned();
                current_fields.insert(field, segment);
            }
        }
        if closes_arm {
            let kind = current_kind
                .take()
                .expect("tagged union arm without a tag literal");
            arms.insert(kind, std::mem::take(&mut current_fields));
        }
    }
    if let Some(kind) = current_kind.take() {
        arms.insert(kind, current_fields);
    }
    UnionDecl::Tagged(arms)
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
            let interface_name = rest.strip_suffix(" {").unwrap_or(rest).trim().to_owned();
            let mut fields = BTreeMap::new();
            while index < lines.len() {
                let row = lines[index].trim();
                index += 1;
                if row == "}" {
                    break;
                }
                if row.is_empty() || row.starts_with("/**") || row.starts_with('*') {
                    continue;
                }
                let declaration = normalize_declaration(row);
                if !declaration.is_empty() {
                    fields.insert(field_name(&declaration).to_owned(), declaration);
                }
            }
            surface.interfaces.insert(interface_name, fields);
        } else if let Some(rest) = line.strip_prefix("export declare class ") {
            let class_name = rest.strip_suffix(" {").unwrap_or(rest).trim().to_owned();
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
            surface.classes.insert(class_name, methods);
        } else if let Some(rest) = line.strip_prefix("export type ") {
            let (name, after_eq) = rest
                .split_once('=')
                .unwrap_or_else(|| panic!("malformed type declaration: {line}"));
            let name = name.trim().to_owned();
            let mut body = after_eq.trim().to_owned();
            if !body.ends_with(';') {
                while index < lines.len() {
                    let raw = lines[index];
                    let next = raw.trim();
                    if next.is_empty()
                        || next.starts_with("export ")
                        || (next.starts_with("/**") && raw.starts_with("/**"))
                    {
                        break;
                    }
                    body.push('\n');
                    body.push_str(next);
                    index += 1;
                }
            }
            let body = body.trim_end_matches(';').trim();
            surface.unions.insert(name, parse_union_body(body));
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

fn scan_impl_methods(
    source: &str,
    marker: &str,
    prefix: &str,
    allow_pub_only: bool,
) -> Result<BTreeSet<String>, String> {
    let mut methods = BTreeSet::new();
    let mut blocks = 0usize;
    let mut search_from = 0usize;
    while let Some(relative) = source[search_from..].find(marker) {
        blocks += 1;
        let start = search_from + relative + marker.len();
        let mut depth = 1_i32;
        let mut block_end = None;
        let mut offset = start;
        for line in source[start..].split_inclusive('\n') {
            offset += line.len();
            let trimmed = line.trim();
            if depth == 1 {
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
            }
            depth += line.matches('{').count() as i32;
            depth -= line.matches('}').count() as i32;
            if depth == 0 {
                block_end = Some(offset);
                break;
            }
        }
        let Some(block_end) = block_end else {
            return Err(format!("unterminated Rust block for marker: {marker}"));
        };
        search_from = block_end;
    }
    if blocks == 0 {
        return Err(format!("missing required Rust block: {marker}"));
    }
    Ok(methods)
}

fn is_scanned_rust_method(name: &str) -> bool {
    name.starts_with("AgentsHub::") || name.starts_with("Session::")
}

fn rust_surface_from_sources(
    lib_source: &str,
    hub_source: &str,
    ergonomics_source: &str,
    contracts_source: &str,
) -> Result<BTreeSet<String>, String> {
    let mut surface = scan_lib_exports(lib_source);
    surface.extend(scan_impl_methods(
        hub_source,
        "impl AgentsHub {",
        "AgentsHub::",
        true,
    )?);
    surface.extend(scan_impl_methods(
        ergonomics_source,
        "impl AgentsHub {",
        "AgentsHub::",
        true,
    )?);
    surface.extend(scan_impl_methods(
        contracts_source,
        "pub trait Session: Send + Sync {",
        "Session::",
        false,
    )?);
    Ok(surface)
}

fn rust_surface() -> BTreeSet<String> {
    rust_surface_from_sources(
        include_str!("../../agents-hub/src/lib.rs"),
        include_str!("../../agents-hub/src/hub.rs"),
        include_str!("../../agents-hub/src/ergonomics.rs"),
        include_str!("../../agents-hub/src/contracts.rs"),
    )
    .expect("core Rust surface scan")
}

fn nshm_surface() -> NshmSurface {
    let set = SetDescription::of(&agents_hub_nshm::registry()).expect("agents-hub registry");
    parse_declarations(&set.declarations)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairKind {
    Dto,
    Method,
    StringUnion,
    TaggedUnion,
}

/// A reviewed Rust source label paired with its NSHM declaration. The label is
/// derived from the same tokens the typed probe uses, so a wrong source label
/// cannot pass the table check.
#[derive(Debug, Clone, Copy)]
struct FieldPair {
    rust: &'static str,
    nshm: &'static str,
    derived: fn() -> &'static str,
}

macro_rules! field {
    ($ty:ty, $field:ident, $nshm:literal) => {
        FieldPair {
            rust: stringify!($field),
            nshm: $nshm,
            derived: {
                fn probe(value: &$ty) {
                    let _ = &value.$field;
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    stringify!($field)
                }
                derived
            },
        }
    };
}

macro_rules! qualified_field {
    ($ty:ty, $owner:ident, $field:ident, $nshm:literal) => {
        FieldPair {
            rust: concat!(stringify!($owner), ".", stringify!($field)),
            nshm: $nshm,
            derived: {
                fn probe(value: &$ty) {
                    let _ = &value.$field;
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    assert!(
                        std::any::type_name::<$ty>().ends_with(concat!("::", stringify!($owner))),
                        "Rust owner label does not name the anchored type"
                    );
                    concat!(stringify!($owner), ".", stringify!($field))
                }
                derived
            },
        }
    };
}

macro_rules! method_field {
    ($ty:ty, $owner:ident, $method:ident, $nshm:literal) => {
        FieldPair {
            rust: concat!(stringify!($owner), "::", stringify!($method)),
            nshm: $nshm,
            derived: {
                fn probe(value: &$ty) {
                    let _ = value.$method();
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    assert!(
                        std::any::type_name::<$ty>().ends_with(concat!("::", stringify!($owner))),
                        "Rust owner label does not name the anchored type"
                    );
                    concat!(stringify!($owner), "::", stringify!($method))
                }
                derived
            },
        }
    };
}

macro_rules! method_plain_field {
    ($ty:ty, $method:ident, $nshm:literal) => {
        FieldPair {
            rust: stringify!($method),
            nshm: $nshm,
            derived: {
                fn probe(value: &$ty) {
                    let _ = value.$method();
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    stringify!($method)
                }
                derived
            },
        }
    };
}

macro_rules! variant_field {
    ($ty:ty, $owner:ident, $variant:ident, $nshm:literal) => {
        FieldPair {
            rust: concat!(stringify!($owner), "::", stringify!($variant)),
            nshm: $nshm,
            derived: {
                fn probe(_value: &$ty) {
                    type Ty = $ty;
                    let _ = Ty::$variant;
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    assert!(
                        std::any::type_name::<$ty>().ends_with(concat!("::", stringify!($owner))),
                        "Rust owner label does not name the anchored type"
                    );
                    concat!(stringify!($owner), "::", stringify!($variant))
                }
                derived
            },
        }
    };
}

macro_rules! variants_field {
    ($ty:ty, $owner:ident, $a:ident, $b:ident, $c:ident, $nshm:literal) => {
        FieldPair {
            rust: concat!(stringify!($a), "/", stringify!($b), "/", stringify!($c)),
            nshm: $nshm,
            derived: {
                fn probe(_value: &$ty) {
                    type Ty = $ty;
                    let _ = (Ty::$a, Ty::$b, Ty::$c);
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    assert!(
                        std::any::type_name::<$ty>().ends_with(concat!("::", stringify!($owner))),
                        "Rust owner label does not name the anchored type"
                    );
                    concat!(stringify!($a), "/", stringify!($b), "/", stringify!($c))
                }
                derived
            },
        }
    };
    ($ty:ty, $owner:ident, $a:ident, $b:ident, $c:ident, $d:ident, $nshm:literal) => {
        FieldPair {
            rust: concat!(
                stringify!($a),
                "/",
                stringify!($b),
                "/",
                stringify!($c),
                "/",
                stringify!($d)
            ),
            nshm: $nshm,
            derived: {
                fn probe(_value: &$ty) {
                    type Ty = $ty;
                    let _ = (Ty::$a, Ty::$b, Ty::$c, Ty::$d);
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    assert!(
                        std::any::type_name::<$ty>().ends_with(concat!("::", stringify!($owner))),
                        "Rust owner label does not name the anchored type"
                    );
                    concat!(
                        stringify!($a),
                        "/",
                        stringify!($b),
                        "/",
                        stringify!($c),
                        "/",
                        stringify!($d)
                    )
                }
                derived
            },
        }
    };
}

macro_rules! nested_field {
    ($ty:ty, $outer:ident, $nested:ty, $variant:ident, $inner:ident, $nshm:literal) => {
        FieldPair {
            rust: concat!(stringify!($outer), ".", stringify!($inner)),
            nshm: $nshm,
            derived: {
                fn probe(value: &$ty) {
                    type Nested = $nested;
                    if let Nested::$variant { $inner } = &value.$outer {
                        let _ = $inner;
                    }
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    concat!(stringify!($outer), ".", stringify!($inner))
                }
                derived
            },
        }
    };
}

macro_rules! paired_fields_field {
    ($ty:ty, $owner:ident, $a:ident, $b:ident, $nshm:literal) => {
        FieldPair {
            rust: concat!(stringify!($a), "/", stringify!($b)),
            nshm: $nshm,
            derived: {
                fn probe(value: &$ty) {
                    let _ = (&value.$a, &value.$b);
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    assert!(
                        std::any::type_name::<$ty>().ends_with(concat!("::", stringify!($owner))),
                        "Rust owner label does not name the anchored type"
                    );
                    concat!(stringify!($a), "/", stringify!($b))
                }
                derived
            },
        }
    };
}

macro_rules! module_paired_fields_field {
    ($ty:ty, $module:ident, $owner:ident, $a:ident, $b:ident, $nshm:literal) => {
        FieldPair {
            rust: concat!(
                stringify!($module),
                "::",
                stringify!($owner),
                ".",
                stringify!($a),
                "/",
                stringify!($b)
            ),
            nshm: $nshm,
            derived: {
                fn probe(value: &$ty) {
                    let _ = (&value.$a, &value.$b);
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    assert!(
                        std::any::type_name::<$ty>().ends_with(concat!(
                            "::",
                            stringify!($module),
                            "::",
                            stringify!($owner)
                        )),
                        "Rust module/owner label does not name the anchored type"
                    );
                    concat!(
                        stringify!($module),
                        "::",
                        stringify!($owner),
                        ".",
                        stringify!($a),
                        "/",
                        stringify!($b)
                    )
                }
                derived
            },
        }
    };
}

macro_rules! type_field {
    ($ty:ty, $name:ident, $nshm:literal) => {
        FieldPair {
            rust: stringify!($name),
            nshm: $nshm,
            derived: {
                fn derived() -> &'static str {
                    assert!(
                        std::any::type_name::<$ty>().ends_with(concat!("::", stringify!($name))),
                        "Rust type label does not name the anchored type"
                    );
                    stringify!($name)
                }
                derived
            },
        }
    };
}

macro_rules! string_member {
    ($ty:ty, $variant:ident, $nshm:literal) => {
        FieldPair {
            rust: stringify!($variant),
            nshm: $nshm,
            derived: {
                fn probe(_value: &$ty) {
                    type Ty = $ty;
                    let _ = Ty::$variant;
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    stringify!($variant)
                }
                derived
            },
        }
    };
}

macro_rules! struct_variant_member {
    ($ty:ty, $variant:ident, $nshm:literal) => {
        FieldPair {
            rust: stringify!($variant),
            nshm: $nshm,
            derived: {
                fn probe(value: &$ty) {
                    type Ty = $ty;
                    let _ = matches!(value, Ty::$variant { .. });
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    stringify!($variant)
                }
                derived
            },
        }
    };
}

macro_rules! tagged_variant {
    ($ty:ty, $variant:ident, $kind:literal, $fields:expr) => {
        TaggedVariant {
            rust: stringify!($variant),
            derived: {
                fn probe(value: &$ty) {
                    type Ty = $ty;
                    let _ = matches!(value, Ty::$variant { .. });
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    stringify!($variant)
                }
                derived
            },
            kind: $kind,
            fields: $fields,
        }
    };
}

macro_rules! unit_tagged_variant {
    ($ty:ty, $variant:ident, $kind:literal, $fields:expr) => {
        TaggedVariant {
            rust: stringify!($variant),
            derived: {
                fn probe(_value: &$ty) {
                    type Ty = $ty;
                    let _ = Ty::$variant;
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    stringify!($variant)
                }
                derived
            },
            kind: $kind,
            fields: $fields,
        }
    };
}

macro_rules! payload_field {
    ($ty:ty, $variant:ident, $field:ident, $nshm:literal) => {
        FieldPair {
            rust: stringify!($field),
            nshm: $nshm,
            derived: {
                fn probe(value: &$ty) {
                    type Ty = $ty;
                    if let Ty::$variant { $field, .. } = value {
                        let _ = $field;
                    }
                }
                fn derived() -> &'static str {
                    let _: fn(&$ty) = probe;
                    stringify!($field)
                }
                derived
            },
        }
    };
}

#[derive(Debug, Clone, Copy)]
struct TaggedVariant {
    rust: &'static str,
    derived: fn() -> &'static str,
    kind: &'static str,
    fields: &'static [FieldPair],
}

#[derive(Debug, Clone, Copy)]
struct Pair {
    rust: &'static str,
    nshm: &'static str,
    fields: &'static [FieldPair],
    variants: &'static [TaggedVariant],
    kind: PairKind,
    signature: Option<&'static str>,
}

impl Pair {
    /// Pairs a Rust projection source with the complete expected NSHM field declarations.
    const fn dto(rust: &'static str, nshm: &'static str, fields: &'static [FieldPair]) -> Self {
        Self {
            rust,
            nshm,
            fields,
            variants: &[],
            kind: PairKind::Dto,
            signature: None,
        }
    }

    const fn method(rust: &'static str, nshm: &'static str, signature: &'static str) -> Self {
        Self {
            rust,
            nshm,
            fields: &[],
            variants: &[],
            kind: PairKind::Method,
            signature: Some(signature),
        }
    }

    const fn string_union(
        rust: &'static str,
        nshm: &'static str,
        members: &'static [FieldPair],
    ) -> Self {
        Self {
            rust,
            nshm,
            fields: members,
            variants: &[],
            kind: PairKind::StringUnion,
            signature: None,
        }
    }

    const fn tagged_union(
        rust: &'static str,
        nshm: &'static str,
        variants: &'static [TaggedVariant],
    ) -> Self {
        Self {
            rust,
            nshm,
            fields: &[],
            variants,
            kind: PairKind::TaggedUnion,
            signature: None,
        }
    }
}

const REFUSAL_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::Refusal, NotInstalled, "NOT_INSTALLED"),
    string_member!(agents_hub::Refusal, ProbeFailed, "PROBE_FAILED"),
    string_member!(
        agents_hub::Refusal,
        HostAuthUnavailable,
        "HOST_AUTH_UNAVAILABLE"
    ),
    string_member!(agents_hub::Refusal, UntrustedFile, "UNTRUSTED_FILE"),
    string_member!(agents_hub::Refusal, UnknownRuntime, "UNKNOWN_RUNTIME"),
    string_member!(agents_hub::Refusal, Unsupported, "UNSUPPORTED"),
    string_member!(
        agents_hub::Refusal,
        CapabilityUnproven,
        "CAPABILITY_UNPROVEN"
    ),
    string_member!(agents_hub::Refusal, ConsentMissing, "CONSENT_MISSING"),
    string_member!(
        agents_hub::Refusal,
        PreludeStateMissing,
        "PRELUDE_STATE_MISSING"
    ),
    string_member!(
        agents_hub::Refusal,
        SealSystemPromptNotEmpty,
        "SEAL_SYSTEM_PROMPT_NOT_EMPTY"
    ),
    string_member!(
        agents_hub::Refusal,
        SealToolsNotEmpty,
        "SEAL_TOOLS_NOT_EMPTY"
    ),
    string_member!(
        agents_hub::Refusal,
        SealHistoryNotEmpty,
        "SEAL_HISTORY_NOT_EMPTY"
    ),
    string_member!(
        agents_hub::Refusal,
        PreludeModelUnreadable,
        "PRELUDE_MODEL_UNREADABLE"
    ),
    string_member!(
        agents_hub::Refusal,
        PreludeModelListNotPinned,
        "PRELUDE_MODEL_LIST_NOT_PINNED"
    ),
    string_member!(
        agents_hub::Refusal,
        DestinationChanged,
        "DESTINATION_CHANGED"
    ),
    string_member!(agents_hub::Refusal, UpstreamChanged, "UPSTREAM_CHANGED"),
    string_member!(agents_hub::Refusal, SpawnFailed, "SPAWN_FAILED"),
    string_member!(agents_hub::Refusal, ProtocolError, "PROTOCOL_ERROR"),
    string_member!(agents_hub::Refusal, Timeout, "TIMEOUT"),
    string_member!(agents_hub::Refusal, Cancelled, "CANCELLED"),
    string_member!(agents_hub::Refusal, DescendantsAlive, "DESCENDANTS_ALIVE"),
    string_member!(agents_hub::Refusal, ReclaimUnverified, "RECLAIM_UNVERIFIED"),
    string_member!(agents_hub::Refusal, InvalidInput, "INVALID_INPUT"),
    string_member!(agents_hub::Refusal, HandleClosed, "HANDLE_CLOSED"),
    string_member!(agents_hub::Refusal, Internal, "INTERNAL"),
    string_member!(agents_hub::Refusal, RateLimited, "RATE_LIMITED"),
    string_member!(agents_hub::Refusal, QuotaExceeded, "QUOTA_EXCEEDED"),
    string_member!(agents_hub::Refusal, ModelNotFound, "MODEL_NOT_FOUND"),
    string_member!(agents_hub::Refusal, ContextOverflow, "CONTEXT_OVERFLOW"),
];

/// Kernel refusal codes not yet projected into the frozen NSHM surface.
const NSHM_DEFERRED_REFUSAL_CODES: &[&str] = &[];

/// Published NSHM 0.4.0 union members whose kernel variants were removed.
const LEGACY_NSHM_UNION_MEMBERS: &[(&str, &str)] =
    &[("AbortObservation", "observed"), ("Cleanup", "skipped")];

const TOOL_CALL_STATUS_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::ToolCallStatus, Pending, "pending"),
    string_member!(agents_hub::ToolCallStatus, Running, "running"),
    string_member!(agents_hub::ToolCallStatus, Completed, "completed"),
    string_member!(agents_hub::ToolCallStatus, Failed, "failed"),
];

const PERMISSION_MODE_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::PermissionMode, DenyAll, "denyAll"),
    string_member!(agents_hub::PermissionMode, AllowAll, "allowAll"),
    string_member!(agents_hub::PermissionMode, Default, "default"),
    string_member!(agents_hub::PermissionMode, Interactive, "interactive"),
];

const APPROVAL_KIND_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::ApprovalKind, ToolCall, "tool_call"),
    string_member!(
        agents_hub::ApprovalKind,
        CommandExecution,
        "command_execution"
    ),
    string_member!(agents_hub::ApprovalKind, FileChange, "file_change"),
    string_member!(agents_hub::ApprovalKind, Permissions, "permissions"),
    string_member!(agents_hub::ApprovalKind, UserInput, "user_input"),
    string_member!(agents_hub::ApprovalKind, Other, "other"),
];

const SANDBOX_POLICY_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::SandboxPolicy, HostDefault, "host_default"),
    string_member!(agents_hub::SandboxPolicy, ReadOnly, "read_only"),
    string_member!(agents_hub::SandboxPolicy, WorkspaceWrite, "workspace_write"),
    string_member!(agents_hub::SandboxPolicy, FullAccess, "full_access"),
];

const CAPABILITY_SUPPORT_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::CapabilitySupport, Supported, "supported"),
    string_member!(
        agents_hub::CapabilitySupport,
        NotImplemented,
        "not_implemented"
    ),
    string_member!(
        agents_hub::CapabilitySupport,
        ProtocolUnsupported,
        "protocol_unsupported"
    ),
    string_member!(agents_hub::CapabilitySupport, Unobserved, "unobserved"),
];

const HOST_AUTH_STATUS_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::HostAuthStatus, Unobserved, "unobserved"),
    string_member!(agents_hub::HostAuthStatus, Ready, "ready"),
    string_member!(agents_hub::HostAuthStatus, Unavailable, "unavailable"),
];

const PROVIDER_KIND_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::ProviderKind, Real, "real"),
    string_member!(agents_hub::ProviderKind, HostManaged, "host_managed"),
];

const CATALOG_TIER_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::CatalogTier, Catalog, "catalog"),
    string_member!(agents_hub::CatalogTier, DefaultOnly, "default_only"),
    string_member!(
        agents_hub::CatalogTier,
        SessionAdvertised,
        "session_advertised"
    ),
    string_member!(agents_hub::CatalogTier, Unavailable, "unavailable"),
];

const CATALOG_REASON_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::CatalogReason, NoRecipe, "no_recipe"),
    string_member!(
        agents_hub::CatalogReason,
        DriverNotRegistered,
        "driver_not_registered"
    ),
    string_member!(
        agents_hub::CatalogReason,
        SourceUnsupported,
        "source_unsupported"
    ),
    string_member!(
        agents_hub::CatalogReason,
        RuntimeUnverified,
        "runtime_unverified"
    ),
    string_member!(
        agents_hub::CatalogReason,
        ProtocolHasNoListing,
        "protocol_has_no_listing"
    ),
];

const SESSION_PROFILE_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::SessionProfile, Agentic, "agentic"),
    string_member!(agents_hub::SessionProfile, PureReasoning, "pure_reasoning"),
    string_member!(
        agents_hub::SessionProfile,
        StructuredShot,
        "structured_shot"
    ),
];

const ADAPTATION_STATUS_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::AdaptationStatus, Ready, "ready"),
    string_member!(agents_hub::AdaptationStatus, Unadapted, "unadapted"),
    string_member!(agents_hub::AdaptationStatus, ProbeFailed, "probe_failed"),
];

const ADAPTATION_REASON_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::AdaptationReason, None, "none"),
    string_member!(agents_hub::AdaptationReason, NotInstalled, "not_installed"),
    string_member!(
        agents_hub::AdaptationReason,
        DriverNotRegistered,
        "driver_not_registered"
    ),
    string_member!(
        agents_hub::AdaptationReason,
        UntrustedFile,
        "untrusted_file"
    ),
    string_member!(
        agents_hub::AdaptationReason,
        DiscoveryProbeFailed,
        "discovery_probe_failed"
    ),
];

const DRIVER_ID_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::DriverId, Acp, "acp"),
    string_member!(agents_hub::DriverId, Claude, "claude"),
    string_member!(agents_hub::DriverId, Codex, "codex"),
    string_member!(agents_hub::DriverId, Dsh, "dsh"),
    string_member!(agents_hub::DriverId, OmpRpc, "omp_rpc"),
    string_member!(
        agents_hub::DriverId,
        OmpStructuredShot,
        "omp_structured_shot"
    ),
    string_member!(agents_hub::DriverId, PiRpc, "pi_rpc"),
];

const STOP_REASON_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::StopReason, EndTurn, "end_turn"),
    string_member!(agents_hub::StopReason, MaxTurns, "max_turns"),
    string_member!(agents_hub::StopReason, Cancelled, "cancelled"),
];

const CATALOG_SOURCE_MEMBERS: &[FieldPair] = &[
    string_member!(
        agents_hub::CatalogSource,
        CodexModelList,
        "codex_model_list"
    ),
    string_member!(
        agents_hub::CatalogSource,
        OmpRpcAvailableModels,
        "omp_rpc_available_models"
    ),
    string_member!(
        agents_hub::CatalogSource,
        KimiProviderList,
        "kimi_provider_list"
    ),
    string_member!(agents_hub::CatalogSource, OpencodeModels, "opencode_models"),
    string_member!(
        agents_hub::CatalogSource,
        PiRpcAvailableModels,
        "pi_rpc_available_models"
    ),
    string_member!(agents_hub::CatalogSource, DshDumpConfig, "dsh_dump_config"),
    string_member!(agents_hub::CatalogSource, CliRecipe, "cli_recipe"),
];

const RECLAIM_REASON_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::ReclaimReason, Cancelled, "cancelled"),
    string_member!(agents_hub::ReclaimReason, Timeout, "timeout"),
    string_member!(agents_hub::ReclaimReason, Shutdown, "shutdown"),
];

const LEADER_EXIT_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::LeaderExit, NotObserved, "not_observed"),
    string_member!(agents_hub::LeaderExit, Exited, "exited"),
    string_member!(agents_hub::LeaderExit, Gone, "gone"),
];

const TREE_EXIT_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::TreeExit, Gone, "gone"),
    string_member!(agents_hub::TreeExit, ZombiesOnly, "zombies_only"),
    struct_variant_member!(agents_hub::TreeExit, Alive, "alive"),
    string_member!(agents_hub::TreeExit, Unverified, "unverified"),
];

const ABORT_OBSERVATION_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::AbortObservation, NotRequested, "not_requested"),
    string_member!(agents_hub::AbortObservation, Requested, "requested"),
];

const CLEANUP_MEMBERS: &[FieldPair] = &[
    struct_variant_member!(agents_hub::Cleanup, Done, "done"),
    struct_variant_member!(agents_hub::Cleanup, Failed, "failed"),
    string_member!(agents_hub::Cleanup, NotNeeded, "not_needed"),
];

const TRUST_FAILURE_REASON_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::TrustFailureReason, Unreadable, "unreadable"),
    string_member!(
        agents_hub::TrustFailureReason,
        NotRegularFile,
        "not_regular_file"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        NotExecutable,
        "not_executable"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        WorldWritable,
        "world_writable"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        ForeignOwner,
        "foreign_owner"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        IdentityUnobservable,
        "identity_unobservable"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        IdentityChanged,
        "identity_changed"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        ShebangChainTooDeep,
        "shebang_chain_too_deep"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        ShebangLineTooLong,
        "shebang_line_too_long"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        ShebangNotUtf8,
        "shebang_not_utf8"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        EmptyShebang,
        "empty_shebang"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        ShebangNotAbsolute,
        "shebang_not_absolute"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        DaclUnreadable,
        "dacl_unreadable"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        UntrustedDacl,
        "untrusted_dacl"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        UntrustedOwner,
        "untrusted_owner"
    ),
    string_member!(
        agents_hub::TrustFailureReason,
        UnsupportedPlatform,
        "unsupported_platform"
    ),
];

const RECOVERY_CLASS_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::RecoveryClass, Retry, "retry"),
    string_member!(agents_hub::RecoveryClass, CallerAction, "caller_action"),
    string_member!(agents_hub::RecoveryClass, ExternalAction, "external_action"),
    string_member!(agents_hub::RecoveryClass, Permanent, "permanent"),
];

const RECLAIM_CLASS_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::ReclaimClass, Reclaimed, "reclaimed"),
    string_member!(agents_hub::ReclaimClass, Cancelled, "cancelled"),
    string_member!(agents_hub::ReclaimClass, Timeout, "timeout"),
    string_member!(
        agents_hub::ReclaimClass,
        DescendantsAlive,
        "descendants_alive"
    ),
    string_member!(agents_hub::ReclaimClass, Unverified, "unverified"),
];

const FAILURE_STAGE_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::FailureStage, Discovery, "discovery"),
    string_member!(agents_hub::FailureStage, Trust, "trust"),
    string_member!(agents_hub::FailureStage, Spawn, "spawn"),
    string_member!(agents_hub::FailureStage, Startup, "startup"),
    string_member!(agents_hub::FailureStage, Initialize, "initialize"),
    string_member!(agents_hub::FailureStage, SessionNew, "session_new"),
    string_member!(agents_hub::FailureStage, AuthCheck, "auth_check"),
    string_member!(agents_hub::FailureStage, PreludeSeal, "prelude_seal"),
    string_member!(agents_hub::FailureStage, PromptDispatch, "prompt_dispatch"),
    string_member!(agents_hub::FailureStage, Stream, "stream"),
    string_member!(agents_hub::FailureStage, Approval, "approval"),
    string_member!(agents_hub::FailureStage, Cancel, "cancel"),
    string_member!(agents_hub::FailureStage, Reclaim, "reclaim"),
    string_member!(agents_hub::FailureStage, Catalog, "catalog"),
];

const RUNTIME_STATUS_MEMBERS: &[FieldPair] = &[
    string_member!(agents_hub::RuntimeStatus, Verified, "verified"),
    string_member!(agents_hub::RuntimeStatus, NotInstalled, "not_installed"),
    string_member!(agents_hub::RuntimeStatus, ProbeFailed, "probe_failed"),
    string_member!(agents_hub::RuntimeStatus, Untrusted, "untrusted"),
];

const PAIRS: &[Pair] = &[
    Pair::dto(
        "RuntimeHandle",
        "RuntimeView",
        &[
            method_field!(
                agents_hub::RuntimeHandle,
                RuntimeHandle,
                as_str,
                "handle: string"
            ),
            qualified_field!(
                agents_hub::VerifiedRuntime,
                VerifiedRuntime,
                entry_id,
                "entry: string"
            ),
        ],
    ),
    Pair::dto(
        "Capabilities",
        "CapabilityView",
        &[
            field!(agents_hub::Capabilities, streaming, "streaming: boolean"),
            field!(agents_hub::Capabilities, cancel, "cancel: boolean"),
            field!(
                agents_hub::Capabilities,
                permission_policy,
                "permissionPolicy: boolean"
            ),
            field!(
                agents_hub::Capabilities,
                mcp_injection,
                "mcpInjection: boolean"
            ),
            field!(agents_hub::Capabilities, resume, "resume: boolean"),
        ],
    ),
    Pair::dto(
        "CapabilitySupportSet",
        "CapabilitySupportView",
        &[
            field!(
                agents_hub::CapabilitySupportSet,
                streaming,
                "streaming: CapabilitySupport"
            ),
            field!(
                agents_hub::CapabilitySupportSet,
                cancel,
                "cancel: CapabilitySupport"
            ),
            field!(
                agents_hub::CapabilitySupportSet,
                permission_policy,
                "permissionPolicy: CapabilitySupport"
            ),
            field!(
                agents_hub::CapabilitySupportSet,
                mcp_injection,
                "mcpInjection: CapabilitySupport"
            ),
            field!(
                agents_hub::CapabilitySupportSet,
                resume,
                "resume: CapabilitySupport"
            ),
        ],
    ),
    Pair::dto(
        "PureReasoningSupport",
        "PureReasoningSupportView",
        &[
            field!(
                agents_hub::PureReasoningSupport,
                zero_tool_seal,
                "zeroToolSeal: CapabilitySupport"
            ),
            field!(
                agents_hub::PureReasoningSupport,
                destination_attestation,
                "destinationAttestation: CapabilitySupport"
            ),
        ],
    ),
    Pair::dto(
        "StructuredShotSupport",
        "StructuredShotSupportView",
        &[field!(
            agents_hub::StructuredShotSupport,
            output_schema,
            "outputSchema: CapabilitySupport"
        )],
    ),
    Pair::string_union(
        "CapabilitySupport",
        "CapabilitySupport",
        CAPABILITY_SUPPORT_MEMBERS,
    ),
    Pair::string_union("HostAuthStatus", "HostAuthStatus", HOST_AUTH_STATUS_MEMBERS),
    Pair::string_union("ProviderKind", "ProviderKind", PROVIDER_KIND_MEMBERS),
    Pair::string_union("CatalogTier", "CatalogTier", CATALOG_TIER_MEMBERS),
    Pair::string_union("CatalogReason", "CatalogReason", CATALOG_REASON_MEMBERS),
    Pair::string_union(
        "SessionProfile",
        "SessionProfileView",
        SESSION_PROFILE_MEMBERS,
    ),
    Pair::string_union(
        "AdaptationStatus",
        "AdaptationStatus",
        ADAPTATION_STATUS_MEMBERS,
    ),
    Pair::string_union(
        "AdaptationReason",
        "AdaptationReason",
        ADAPTATION_REASON_MEMBERS,
    ),
    Pair::string_union("DriverId", "DriverId", DRIVER_ID_MEMBERS),
    Pair::string_union("StopReason", "StopReason", STOP_REASON_MEMBERS),
    Pair::string_union("CatalogSource", "CatalogSource", CATALOG_SOURCE_MEMBERS),
    Pair::string_union("ReclaimReason", "ReclaimReason", RECLAIM_REASON_MEMBERS),
    Pair::string_union("LeaderExit", "LeaderExit", LEADER_EXIT_MEMBERS),
    Pair::string_union("TreeExit", "TreeExit", TREE_EXIT_MEMBERS),
    Pair::string_union(
        "AbortObservation",
        "AbortObservation",
        ABORT_OBSERVATION_MEMBERS,
    ),
    Pair::string_union("Cleanup", "Cleanup", CLEANUP_MEMBERS),
    Pair::string_union("ReclaimClass", "ReclaimClass", RECLAIM_CLASS_MEMBERS),
    Pair::string_union("FailureStage", "FailureStage", FAILURE_STAGE_MEMBERS),
    Pair::string_union("RuntimeStatus", "RuntimeStatus", RUNTIME_STATUS_MEMBERS),
    Pair::method(
        "Refusal::ALL",
        "AgentsHub::refusalCodes",
        "static refusalCodes(): (RefusalCode)[]",
    ),
    Pair::string_union("Refusal::ALL", "RefusalCode", REFUSAL_MEMBERS),
    Pair::string_union(
        "TrustFailureReason",
        "TrustFailureReason",
        TRUST_FAILURE_REASON_MEMBERS,
    ),
    Pair::string_union("RecoveryClass", "RecoveryClass", RECOVERY_CLASS_MEMBERS),
    Pair::string_union(
        "ToolCallStatus",
        "ToolCallStatusView",
        TOOL_CALL_STATUS_MEMBERS,
    ),
    Pair::method(
        "Capabilities::NAMES",
        "AgentsHub::capabilityNames",
        "static capabilityNames(): (string)[]",
    ),
    Pair::dto(
        "ProbeReport",
        "ProbeView",
        &[
            field!(agents_hub::ProbeReport, runtime, "runtime: RuntimeView"),
            field!(agents_hub::ProbeReport, driver, "driver: DriverId"),
            field!(
                agents_hub::ProbeReport,
                profile,
                "profile: SessionProfileView"
            ),
            field!(
                agents_hub::ProbeReport,
                negotiated,
                "negotiated: CapabilityView"
            ),
            field!(
                agents_hub::ProbeReport,
                support,
                "support: CapabilitySupportView"
            ),
            field!(
                agents_hub::ProbeReport,
                supported_profiles,
                "supportedProfiles: (SessionProfileView)[]"
            ),
            field!(
                agents_hub::ProbeReport,
                pure_reasoning_support,
                "pureReasoningSupport: PureReasoningSupportView"
            ),
            field!(
                agents_hub::ProbeReport,
                structured_shot_support,
                "structuredShotSupport: StructuredShotSupportView"
            ),
            field!(
                agents_hub::ProbeReport,
                host_auth,
                "hostAuth: HostAuthStatus"
            ),
            field!(agents_hub::ProbeReport, handshake, "handshakeMs: number"),
        ],
    ),
    Pair::dto(
        "ModelCatalog",
        "ModelCatalogView",
        &[
            field!(
                agents_hub::ModelCatalog,
                providers,
                "providers: (ProviderView)[]"
            ),
            field!(agents_hub::ModelCatalog, source, "source: CatalogSource"),
            field!(
                agents_hub::ModelCatalog,
                customizable,
                "customizable: boolean"
            ),
            field!(
                agents_hub::ModelCatalog,
                readonly_reason,
                "readonlyReason?: string | null"
            ),
            field!(agents_hub::ModelCatalog, harness_id, "harnessId: string"),
            field!(
                agents_hub::ModelCatalog,
                default_provider,
                "defaultProvider?: string | null"
            ),
            field!(
                agents_hub::ModelCatalog,
                default_model,
                "defaultModel?: string | null"
            ),
            field!(
                agents_hub::ModelCatalog,
                dropped_count,
                "droppedCount: number"
            ),
        ],
    ),
    Pair::dto(
        "ProviderInfo",
        "ProviderView",
        &[
            field!(agents_hub::ProviderInfo, id, "id: string"),
            field!(agents_hub::ProviderInfo, models, "models: (ModelView)[]"),
            field!(agents_hub::ProviderInfo, kind, "kind: ProviderKind"),
            field!(
                agents_hub::ProviderInfo,
                display_name,
                "displayName?: string | null"
            ),
            field!(
                agents_hub::ProviderInfo,
                provider_type,
                "providerType?: string | null"
            ),
            field!(
                agents_hub::ProviderInfo,
                base_url,
                "baseUrl?: string | null"
            ),
            field!(agents_hub::ProviderInfo, is_default, "isDefault: boolean"),
            field!(agents_hub::ProviderInfo, can_edit, "canEdit: boolean"),
        ],
    ),
    Pair::dto(
        "ModelInfo",
        "ModelView",
        &[
            field!(agents_hub::ModelInfo, model_id, "modelId: string"),
            field!(agents_hub::ModelInfo, provider, "provider?: string | null"),
            field!(agents_hub::ModelInfo, api, "api?: string | null"),
            field!(agents_hub::ModelInfo, base_url, "baseUrl?: string | null"),
            field!(
                agents_hub::ModelInfo,
                display_name,
                "displayName?: string | null"
            ),
            field!(
                agents_hub::ModelInfo,
                description,
                "description?: string | null"
            ),
            field!(agents_hub::ModelInfo, is_default, "isDefault: boolean"),
            field!(
                agents_hub::ModelInfo,
                context_window,
                "contextWindow?: number | null"
            ),
            field!(
                agents_hub::ModelInfo,
                max_output_tokens,
                "maxOutputTokens?: number | null"
            ),
            field!(
                agents_hub::ModelInfo,
                capabilities,
                "capabilities: (string)[]"
            ),
            field!(
                agents_hub::ModelInfo,
                input_modalities,
                "inputModalities: (string)[]"
            ),
            field!(
                agents_hub::ModelInfo,
                reasoning_efforts,
                "reasoningEfforts: (string)[]"
            ),
            field!(
                agents_hub::ModelInfo,
                default_reasoning_effort,
                "defaultReasoningEffort?: string | null"
            ),
            field!(
                agents_hub::ModelInfo,
                service_tiers,
                "serviceTiers: (string)[]"
            ),
            field!(agents_hub::ModelInfo, upgrade, "upgrade?: string | null"),
        ],
    ),
    Pair::dto(
        "Discovered",
        "DiscoveryView",
        &[
            variant_field!(
                agents_hub::discovery::Discovered,
                Discovered,
                Verified,
                "runtimes: (RuntimeView)[]"
            ),
            variant_field!(
                agents_hub::discovery::Discovered,
                Discovered,
                NotInstalled,
                "notInstalled: (string)[]"
            ),
            variant_field!(
                agents_hub::discovery::Discovered,
                Discovered,
                ProbeFailed,
                "probeFailed: (string)[]"
            ),
            type_field!(
                agents_hub_nshm::DiscoveryFailureView,
                DiscoveryFailureView,
                "probeFailedReasons: (DiscoveryFailureView)[]"
            ),
            variant_field!(
                agents_hub::discovery::Discovered,
                Discovered,
                UntrustedFile,
                "untrusted: (string)[]"
            ),
            type_field!(
                agents_hub_nshm::DiscoveryFailureView,
                DiscoveryFailureView,
                "untrustedReasons: (DiscoveryFailureView)[]"
            ),
            type_field!(
                agents_hub::Adaptation,
                Adaptation,
                "adaptations: (AdaptationView)[]"
            ),
            module_paired_fields_field!(
                agents_hub::manifest::Entry,
                manifest,
                Entry,
                command,
                aliases,
                "spellings: (SpellingView)[]"
            ),
        ],
    ),
    Pair::dto(
        "Adaptation",
        "AdaptationView",
        &[
            field!(agents_hub::Adaptation, entry, "entry: string"),
            qualified_field!(
                agents_hub::manifest::Entry,
                Entry,
                display_name,
                "displayName?: string | null"
            ),
            qualified_field!(
                agents_hub::manifest::Entry,
                Entry,
                homepage,
                "homepage?: string | null"
            ),
            qualified_field!(
                agents_hub::manifest::Entry,
                Entry,
                login_hint,
                "loginHint?: string | null"
            ),
            qualified_field!(
                agents_hub::manifest::Entry,
                Entry,
                install_hint,
                "installHint?: string | null"
            ),
            field!(agents_hub::Adaptation, status, "status: AdaptationStatus"),
            field!(agents_hub::Adaptation, reason, "reason: AdaptationReason"),
            field!(
                agents_hub::Adaptation,
                supported_profiles,
                "supportedProfiles: (SessionProfileView)[]"
            ),
            field!(
                agents_hub::Adaptation,
                profile_bindings,
                "profileBindings: (ProfileBindingView)[]"
            ),
            field!(
                agents_hub::Adaptation,
                catalog_available,
                "catalogAvailable: boolean"
            ),
            field!(
                agents_hub::Adaptation,
                catalog_source,
                "catalogSource?: CatalogSource | null"
            ),
            field!(
                agents_hub::Adaptation,
                catalog_tier,
                "catalogTier: CatalogTier"
            ),
            field!(
                agents_hub::Adaptation,
                catalog_reason,
                "catalogReason?: CatalogReason | null"
            ),
        ],
    ),
    Pair::dto(
        "ProfileBindingAdaptation",
        "ProfileBindingView",
        &[
            field!(
                agents_hub::ProfileBindingAdaptation,
                binding,
                "binding: string"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                profile,
                "profile: SessionProfileView"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                status,
                "status: AdaptationStatus"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                reason,
                "reason: AdaptationReason"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                driver,
                "driver?: DriverId | null"
            ),
            method_field!(
                agents_hub::CapabilitySupportSet,
                CapabilitySupportSet,
                to_capabilities,
                "capabilities: CapabilityView"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_model_selection,
                "supportsModelSelection: boolean"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_model_provider,
                "supportsModelProvider: boolean"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_reasoning_effort,
                "supportsReasoningEffort: boolean"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_service_tier,
                "supportsServiceTier: boolean"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_multimodal,
                "supportsMultimodal?: boolean | null"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_steering,
                "supportsSteering?: boolean | null"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_sandbox_policy,
                "supportsSandboxPolicy?: boolean | null"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_instructions,
                "supportsInstructions?: boolean | null"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_persist_session,
                "supportsPersistSession?: boolean | null"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_max_turns,
                "supportsMaxTurns?: boolean | null"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_session_env,
                "supportsSessionEnv?: boolean | null"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_set_model,
                "supportsSetModel?: boolean | null"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                supports_interactive_approval,
                "supportsInteractiveApproval?: boolean | null"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                support,
                "support: CapabilitySupportView"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                pure_reasoning_support,
                "pureReasoningSupport: PureReasoningSupportView"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                structured_shot_support,
                "structuredShotSupport: StructuredShotSupportView"
            ),
            field!(
                agents_hub::ProfileBindingAdaptation,
                host_auth,
                "hostAuth: HostAuthStatus"
            ),
        ],
    ),
    Pair::dto(
        "Entry",
        "SpellingView",
        &[
            field!(agents_hub::manifest::Entry, id, "entry: string"),
            paired_fields_field!(
                agents_hub::manifest::Entry,
                Entry,
                command,
                aliases,
                "spelling: string"
            ),
        ],
    ),
    Pair::dto(
        "Destination",
        "DestinationView",
        &[
            field!(agents_hub::Destination, provider, "provider: string"),
            field!(agents_hub::Destination, model_id, "modelId: string"),
            field!(agents_hub::Destination, api, "api: string"),
            field!(agents_hub::Destination, base_url, "baseUrl: string"),
        ],
    ),
    // The frame mapper adds `seq` and narrows Status.message to the fixed vocabulary;
    // those projected fields are listed explicitly per arm.
    Pair::tagged_union(
        "TurnFrame",
        "FrameView",
        &[
            tagged_variant!(
                agents_hub::TurnFrame,
                Text,
                "text",
                &[
                    method_plain_field!(agents_hub_nshm::FrameView, seq, "seq: number"),
                    payload_field!(agents_hub::TurnFrame, Text, delta, "delta: string"),
                ]
            ),
            tagged_variant!(
                agents_hub::TurnFrame,
                Thought,
                "thought",
                &[
                    method_plain_field!(agents_hub_nshm::FrameView, seq, "seq: number"),
                    payload_field!(agents_hub::TurnFrame, Thought, delta, "delta: string"),
                ]
            ),
            tagged_variant!(
                agents_hub::TurnFrame,
                ToolCall,
                "tool_call",
                &[
                    method_plain_field!(agents_hub_nshm::FrameView, seq, "seq: number"),
                    payload_field!(agents_hub::TurnFrame, ToolCall, id, "id: string"),
                    payload_field!(agents_hub::TurnFrame, ToolCall, name, "name: string"),
                    payload_field!(agents_hub::TurnFrame, ToolCall, input, "input: unknown"),
                ]
            ),
            tagged_variant!(
                agents_hub::TurnFrame,
                ToolCallUpdate,
                "tool_call_update",
                &[
                    method_plain_field!(agents_hub_nshm::FrameView, seq, "seq: number"),
                    payload_field!(agents_hub::TurnFrame, ToolCallUpdate, id, "id: string"),
                    payload_field!(
                        agents_hub::TurnFrame,
                        ToolCallUpdate,
                        output,
                        "output: string"
                    ),
                    payload_field!(
                        agents_hub::TurnFrame,
                        ToolCallUpdate,
                        status,
                        "status?: ToolCallStatusView | null"
                    ),
                    payload_field!(
                        agents_hub::TurnFrame,
                        ToolCallUpdate,
                        is_error,
                        "isError?: boolean | null"
                    ),
                    payload_field!(
                        agents_hub::TurnFrame,
                        ToolCallUpdate,
                        exit_code,
                        "exitCode?: number | null"
                    ),
                    payload_field!(
                        agents_hub::TurnFrame,
                        ToolCallUpdate,
                        diff,
                        "diff?: string | null"
                    ),
                ]
            ),
            tagged_variant!(
                agents_hub::TurnFrame,
                Status,
                "status",
                &[
                    method_plain_field!(agents_hub_nshm::FrameView, seq, "seq: number"),
                    payload_field!(
                        agents_hub::TurnFrame,
                        Status,
                        message,
                        "message: \"starting\" | \"running\" | \"cancelling\" | \"completed\" | \"failed\""
                    ),
                ]
            ),
            // Non-vocabulary status text still projects from TurnFrame::Status into
            // a sanitized FrameView::Plan arm.
            tagged_variant!(
                agents_hub::TurnFrame,
                Status,
                "plan",
                &[
                    method_plain_field!(agents_hub_nshm::FrameView, seq, "seq: number"),
                    payload_field!(agents_hub::TurnFrame, Status, message, "text: string"),
                ]
            ),
            tagged_variant!(
                agents_hub::TurnFrame,
                Plan,
                "plan",
                &[
                    method_plain_field!(agents_hub_nshm::FrameView, seq, "seq: number"),
                    payload_field!(agents_hub::TurnFrame, Plan, text, "text: string"),
                ]
            ),
            tagged_variant!(
                agents_hub::TurnFrame,
                Usage,
                "usage",
                &[
                    method_plain_field!(agents_hub_nshm::FrameView, seq, "seq: number"),
                    payload_field!(agents_hub::TurnFrame, Usage, usage, "usage: UsageView"),
                ]
            ),
        ],
    ),
    Pair::dto(
        "StopReason",
        "StopView",
        &[variants_field!(
            agents_hub::StopReason,
            StopReason,
            EndTurn,
            MaxTurns,
            Cancelled,
            "reason: StopReason"
        )],
    ),
    Pair::dto(
        "Usage",
        "UsageView",
        &[
            field!(agents_hub::Usage, input_tokens, "inputTokens: number"),
            field!(agents_hub::Usage, output_tokens, "outputTokens: number"),
            field!(
                agents_hub::Usage,
                cache_read_tokens,
                "cacheReadTokens?: number | null"
            ),
            field!(
                agents_hub::Usage,
                cache_write_tokens,
                "cacheWriteTokens?: number | null"
            ),
            field!(
                agents_hub::Usage,
                reasoning_tokens,
                "reasoningTokens?: number | null"
            ),
            field!(agents_hub::Usage, cost_usd, "costUsd?: number | null"),
            field!(
                agents_hub::Usage,
                context_window_used,
                "contextWindowUsed?: number | null"
            ),
            field!(
                agents_hub::Usage,
                context_window_size,
                "contextWindowSize?: number | null"
            ),
        ],
    ),
    Pair::dto(
        "TurnOutcome",
        "TurnOutcomeView",
        &[
            field!(agents_hub::TurnOutcome, stop, "stop: StopView"),
            field!(agents_hub::TurnOutcome, usage, "usage?: UsageView | null"),
        ],
    ),
    Pair::dto(
        "ReclaimProof",
        "ReclaimProofView",
        &[
            field!(agents_hub::ReclaimProof, reason, "reason: ReclaimReason"),
            field!(
                agents_hub::ReclaimProof,
                leader_exit,
                "leaderExit: LeaderExit"
            ),
            field!(agents_hub::ReclaimProof, tree_exit, "treeExit: TreeExit"),
            nested_field!(
                agents_hub::ReclaimProof,
                tree_exit,
                agents_hub::TreeExit,
                Alive,
                survivors,
                "survivors: number"
            ),
            field!(agents_hub::ReclaimProof, abort, "abort: AbortObservation"),
            field!(agents_hub::ReclaimProof, cleanup, "cleanup: Cleanup"),
            nested_field!(
                agents_hub::ReclaimProof,
                cleanup,
                agents_hub::Cleanup,
                Done,
                escalated_to_kill,
                "escalatedToKill: boolean"
            ),
            method_plain_field!(agents_hub::ReclaimProof, class, "class: ReclaimClass"),
        ],
    ),
    Pair::string_union("PermissionMode", "PermissionMode", PERMISSION_MODE_MEMBERS),
    Pair::string_union("ApprovalKind", "ApprovalKindView", APPROVAL_KIND_MEMBERS),
    Pair::tagged_union(
        "ApprovalDecision",
        "ApprovalDecisionView",
        &[
            unit_tagged_variant!(agents_hub::ApprovalDecision, AllowOnce, "allow_once", &[]),
            unit_tagged_variant!(
                agents_hub::ApprovalDecision,
                AllowAlways,
                "allow_always",
                &[]
            ),
            unit_tagged_variant!(agents_hub::ApprovalDecision, DenyOnce, "deny_once", &[]),
            unit_tagged_variant!(agents_hub::ApprovalDecision, DenyAlways, "deny_always", &[]),
            unit_tagged_variant!(agents_hub::ApprovalDecision, Cancel, "cancel", &[]),
            tagged_variant!(
                agents_hub::ApprovalDecision,
                UserInput,
                "user_input",
                &[payload_field!(
                    agents_hub::ApprovalDecision,
                    UserInput,
                    text,
                    "text: string"
                )]
            ),
        ],
    ),
    Pair::dto(
        "ApprovalOption",
        "ApprovalOptionView",
        &[
            field!(agents_hub::ApprovalOption, id, "id: string"),
            field!(agents_hub::ApprovalOption, label, "label: string"),
            field!(
                agents_hub::ApprovalOption,
                decision,
                "decision: ApprovalDecisionView"
            ),
        ],
    ),
    Pair::dto(
        "ApprovalRequest",
        "ApprovalRequestView",
        &[
            field!(agents_hub::ApprovalRequest, id, "id: string"),
            field!(agents_hub::ApprovalRequest, kind, "kind: ApprovalKindView"),
            field!(agents_hub::ApprovalRequest, title, "title: string"),
            field!(
                agents_hub::ApprovalRequest,
                detail,
                "detail?: unknown | null"
            ),
            field!(
                agents_hub::ApprovalRequest,
                options,
                "options: (ApprovalOptionView)[]"
            ),
        ],
    ),
    Pair::string_union("SandboxPolicy", "SandboxPolicyView", SANDBOX_POLICY_MEMBERS),
    Pair::tagged_union(
        "ContentBlock",
        "ContentBlockView",
        &[
            tagged_variant!(
                agents_hub::ContentBlock,
                Text,
                "text",
                &[payload_field!(
                    agents_hub::ContentBlock,
                    Text,
                    text,
                    "text: string"
                )]
            ),
            tagged_variant!(
                agents_hub::ContentBlock,
                ImageBase64,
                "image_base64",
                &[
                    payload_field!(
                        agents_hub::ContentBlock,
                        ImageBase64,
                        media_type,
                        "mediaType: string"
                    ),
                    payload_field!(agents_hub::ContentBlock, ImageBase64, data, "data: string"),
                ]
            ),
            tagged_variant!(
                agents_hub::ContentBlock,
                ImagePath,
                "image_path",
                &[payload_field!(
                    agents_hub::ContentBlock,
                    ImagePath,
                    path,
                    "path: string"
                )]
            ),
            tagged_variant!(
                agents_hub::ContentBlock,
                FileRef,
                "file_ref",
                &[
                    payload_field!(agents_hub::ContentBlock, FileRef, path, "path: string"),
                    payload_field!(
                        agents_hub::ContentBlock,
                        FileRef,
                        mime_type,
                        "mimeType?: string | null"
                    ),
                ]
            ),
        ],
    ),
    Pair::dto(
        "ModelSelection",
        "ModelSelectionView",
        &[
            field!(
                agents_hub::ModelSelection,
                provider,
                "provider?: string | null"
            ),
            field!(agents_hub::ModelSelection, model_id, "modelId: string"),
            field!(
                agents_hub::ModelSelection,
                reasoning_effort,
                "reasoningEffort?: string | null"
            ),
            field!(
                agents_hub::ModelSelection,
                service_tier,
                "serviceTier?: string | null"
            ),
        ],
    ),
    Pair::dto(
        "DiscoveryFailureView",
        "DiscoveryFailureView",
        &[
            field!(
                agents_hub_nshm::DiscoveryFailureView,
                entry,
                "entry: string"
            ),
            field!(
                agents_hub_nshm::DiscoveryFailureView,
                reason,
                "reason: DiscoveryFailureReason"
            ),
            field!(
                agents_hub_nshm::DiscoveryFailureView,
                trust_reason,
                "trustReason?: TrustFailureReason | null"
            ),
        ],
    ),
    Pair::dto(
        "ContractView",
        "ContractView",
        &[
            field!(
                agents_hub_nshm::ContractView,
                profile,
                "profile: SessionProfileView"
            ),
            field!(
                agents_hub_nshm::ContractView,
                binding,
                "binding?: string | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                permission_mode,
                "permissionMode?: PermissionMode | null"
            ),
            field!(agents_hub_nshm::ContractView, cwd, "cwd?: string | null"),
            field!(
                agents_hub_nshm::ContractView,
                timeout_ms,
                "timeoutMs?: number | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                approval_timeout_ms,
                "approvalTimeoutMs?: number | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                model,
                "model?: ModelSelectionView | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                reasoning_effort,
                "reasoningEffort?: string | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                resume,
                "resume?: string | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                persist_session,
                "persistSession?: boolean | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                mcp_servers,
                "mcpServers?: (McpServerView)[] | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                sandbox_policy,
                "sandboxPolicy?: SandboxPolicyView | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                instructions,
                "instructions?: string | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                max_turns,
                "maxTurns?: number | null"
            ),
            field!(
                agents_hub_nshm::ContractView,
                env,
                "env?: (EnvVarView)[] | null"
            ),
        ],
    ),
    Pair::dto(
        "ClientInfo",
        "ClientInfoView",
        &[
            field!(agents_hub::ClientInfo, name, "name: string"),
            field!(agents_hub::ClientInfo, version, "version: string"),
        ],
    ),
    Pair::dto(
        "AcpAgentSpec",
        "AcpAgentSpecView",
        &[
            field!(agents_hub::AcpAgentSpec, id, "id: string"),
            field!(agents_hub::AcpAgentSpec, program, "program: string"),
            field!(agents_hub::AcpAgentSpec, argv, "argv?: (string)[] | null"),
            field!(
                agents_hub::AcpAgentSpec,
                client_info,
                "clientInfo?: ClientInfoView | null"
            ),
        ],
    ),
    Pair::tagged_union(
        "McpTransport",
        "McpServerView",
        &[
            tagged_variant!(
                agents_hub::McpTransport,
                Stdio,
                "stdio",
                &[
                    field!(agents_hub::McpServer, name, "name: string"),
                    payload_field!(agents_hub::McpTransport, Stdio, command, "program: string"),
                    payload_field!(agents_hub::McpTransport, Stdio, args, "args: (string)[]"),
                    payload_field!(
                        agents_hub::McpTransport,
                        Stdio,
                        env_keys,
                        "envKeys: (string)[]"
                    ),
                ]
            ),
            tagged_variant!(
                agents_hub::McpTransport,
                Http,
                "http",
                &[
                    field!(agents_hub::McpServer, name, "name: string"),
                    payload_field!(agents_hub::McpTransport, Http, url, "url: string"),
                    payload_field!(
                        agents_hub::McpTransport,
                        Http,
                        header_env_keys,
                        "headerEnvKeys?: (string)[]"
                    ),
                ]
            ),
            tagged_variant!(
                agents_hub::McpTransport,
                Sse,
                "sse",
                &[
                    field!(agents_hub::McpServer, name, "name: string"),
                    payload_field!(agents_hub::McpTransport, Sse, url, "url: string"),
                    payload_field!(
                        agents_hub::McpTransport,
                        Sse,
                        header_env_keys,
                        "headerEnvKeys?: (string)[]"
                    ),
                ]
            ),
        ],
    ),
    Pair::dto(
        "DiscoveryOptions",
        "DiscoveryOptionsView",
        &[
            field!(
                agents_hub::DiscoveryOptions,
                login_shell,
                "loginShell?: boolean"
            ),
            field!(
                agents_hub::DiscoveryOptions,
                extra_dirs,
                "extraDirs?: (string)[]"
            ),
        ],
    ),
    Pair::dto(
        "RuntimeSummary",
        "RuntimeSummaryView",
        &[
            field!(agents_hub::RuntimeSummary, entry, "entry: string"),
            field!(
                agents_hub::RuntimeSummary,
                display_name,
                "displayName?: string | null"
            ),
            field!(
                agents_hub::RuntimeSummary,
                homepage,
                "homepage?: string | null"
            ),
            field!(
                agents_hub::RuntimeSummary,
                login_hint,
                "loginHint?: string | null"
            ),
            field!(
                agents_hub::RuntimeSummary,
                install_hint,
                "installHint?: string | null"
            ),
            field!(agents_hub::RuntimeSummary, status, "status: RuntimeStatus"),
            field!(
                agents_hub::RuntimeSummary,
                runtime,
                "runtime?: RuntimeView | null"
            ),
            field!(
                agents_hub::RuntimeSummary,
                trust_failure_reason,
                "trustFailureReason?: TrustFailureReason | null"
            ),
            field!(
                agents_hub::RuntimeSummary,
                adaptation,
                "adaptation: AdaptationView"
            ),
            field!(
                agents_hub::RuntimeSummary,
                profile_bindings,
                "profileBindings: (ProfileBindingView)[]"
            ),
            field!(
                agents_hub::RuntimeSummary,
                host_auth,
                "hostAuth: HostAuthStatus"
            ),
            field!(
                agents_hub::RuntimeSummary,
                catalog_tier,
                "catalogTier: CatalogTier"
            ),
        ],
    ),
    Pair::dto(
        "DoctorOptions",
        "DoctorOptionsView",
        &[
            field!(
                agents_hub::DoctorOptions,
                discovery,
                "discovery?: DiscoveryOptionsView | null"
            ),
            field!(agents_hub::DoctorOptions, probe, "probe?: boolean | null"),
            field!(agents_hub::DoctorOptions, entry, "entry?: string | null"),
        ],
    ),
    Pair::dto(
        "DoctorReport",
        "DoctorReportView",
        &[field!(
            agents_hub::DoctorReport,
            entries,
            "entries: (DoctorEntryView)[]"
        )],
    ),
    Pair::dto(
        "DoctorEntry",
        "DoctorEntryView",
        &[
            field!(agents_hub::DoctorEntry, entry, "entry: string"),
            field!(
                agents_hub::DoctorEntry,
                display_name,
                "displayName?: string | null"
            ),
            field!(
                agents_hub::DoctorEntry,
                homepage,
                "homepage?: string | null"
            ),
            field!(
                agents_hub::DoctorEntry,
                login_hint,
                "loginHint?: string | null"
            ),
            field!(
                agents_hub::DoctorEntry,
                install_hint,
                "installHint?: string | null"
            ),
            field!(agents_hub::DoctorEntry, status, "status: RuntimeStatus"),
            field!(
                agents_hub::DoctorEntry,
                runtime,
                "runtime?: RuntimeView | null"
            ),
            field!(
                agents_hub::DoctorEntry,
                trust_failure_reason,
                "trustFailureReason?: TrustFailureReason | null"
            ),
            field!(agents_hub::DoctorEntry, fix_hint, "fixHint?: string | null"),
            field!(
                agents_hub::DoctorEntry,
                adaptation,
                "adaptation: AdaptationView"
            ),
            field!(
                agents_hub::DoctorEntry,
                profile_bindings,
                "profileBindings: (ProfileBindingView)[]"
            ),
            field!(
                agents_hub::DoctorEntry,
                host_auth,
                "hostAuth: HostAuthStatus"
            ),
            field!(
                agents_hub::DoctorEntry,
                catalog_tier,
                "catalogTier: CatalogTier"
            ),
            field!(
                agents_hub::DoctorEntry,
                probe_profile,
                "probeProfile?: SessionProfileView | null"
            ),
            field!(
                agents_hub::DoctorEntry,
                probe_latency_ms,
                "probeLatencyMs?: number | null"
            ),
            field!(
                agents_hub::DoctorEntry,
                probe_host_auth,
                "probeHostAuth?: HostAuthStatus | null"
            ),
            field!(
                agents_hub::DoctorEntry,
                probe_failure_stage,
                "probeFailureStage?: FailureStage | null"
            ),
            field!(
                agents_hub::DoctorEntry,
                probe_refusal,
                "probeRefusal?: RefusalCode | null"
            ),
        ],
    ),
    Pair::dto(
        "TurnRequestView",
        "TurnRequestView",
        &[
            field!(
                agents_hub_nshm::TurnRequestView,
                profile,
                "profile?: SessionProfileView | null"
            ),
            field!(
                agents_hub_nshm::TurnRequestView,
                consent,
                "consent?: DestinationView | null"
            ),
            field!(agents_hub_nshm::TurnRequestView, prompt, "prompt: string"),
            field!(
                agents_hub_nshm::TurnRequestView,
                output_schema,
                "outputSchema?: unknown | null"
            ),
            field!(
                agents_hub_nshm::TurnRequestView,
                instructions,
                "instructions?: string | null"
            ),
            field!(
                agents_hub_nshm::TurnRequestView,
                attachments,
                "attachments?: (ContentBlockView)[]"
            ),
            field!(
                agents_hub_nshm::TurnRequestView,
                signal,
                "signal?: AbortSignal | null"
            ),
        ],
    ),
    Pair::method(
        "AgentsHub::close_all",
        "AgentsHub::closeAll",
        "closeAll(): Promise<ReclaimProofView>",
    ),
    Pair::method(
        "AgentsHub::discover_with_options",
        "AgentsHub::discover",
        "discover(options?: DiscoveryOptionsView | null): Promise<DiscoveryView>",
    ),
    Pair::method(
        "AgentsHub::discover_summary",
        "AgentsHub::discoverSummary",
        "discoverSummary(options?: DiscoveryOptionsView | null): Promise<(RuntimeSummaryView)[]>",
    ),
    Pair::method(
        "AgentsHub::doctor",
        "AgentsHub::doctor",
        "doctor(options?: DoctorOptionsView | null): Promise<DoctorReportView>",
    ),
    Pair::method(
        "validate_portable_output_schema",
        "AgentsHub::validateOutputSchema",
        "static validateOutputSchema(schema: unknown): void",
    ),
    Pair::method(
        "AgentsHub::find_runtime_with_options",
        "AgentsHub::findRuntime",
        "findRuntime(entry: string, options?: DiscoveryOptionsView | null): Promise<RuntimeView | null>",
    ),
    Pair::method(
        "AgentsHub::probe_for",
        "AgentsHub::probeFor",
        "probeFor(runtime: RuntimeView, profile: SessionProfileView): Promise<ProbeView>",
    ),
    Pair::method(
        "AgentsHub::probe_for_binding",
        "AgentsHub::probeForBinding",
        "probeForBinding(runtime: RuntimeView, binding: string, profile: SessionProfileView): Promise<ProbeView>",
    ),
    Pair::method(
        "AgentsHub::list_models",
        "AgentsHub::listModels",
        "listModels(runtime: RuntimeView): Promise<ModelCatalogView>",
    ),
    Pair::method(
        "AgentsHub::inspect_profile",
        "AgentsHub::inspectProfile",
        "inspectProfile(runtime: RuntimeView, profile: SessionProfileView): ProfileBindingView",
    ),
    Pair::method(
        "AgentsHub::inspect_profile_binding",
        "AgentsHub::inspectProfileBinding",
        "inspectProfileBinding(runtime: RuntimeView, binding: string, profile: SessionProfileView): ProfileBindingView",
    ),
    Pair::method(
        "AgentsHub::open_session",
        "AgentsHub::openSession",
        "openSession(runtime: RuntimeView, contract: ContractView): Promise<Session>",
    ),
    Pair::method(
        "AgentsHub::run_once",
        "AgentsHub::runOnce",
        "runOnce(runtime: RuntimeView, contract: ContractView, request: TurnRequestView, onFrame?: ((onFrame: FrameView) => void) | null, onApproval?: ((request: ApprovalRequestView) => ApprovalDecisionView | Promise<ApprovalDecisionView>) | null): Promise<RunOnceResultView>",
    ),
    Pair::method(
        "AgentsHub::register_acp_agent",
        "AgentsHub::registerAcpAgent",
        "registerAcpAgent(spec: AcpAgentSpecView): Promise<RuntimeView>",
    ),
    Pair::dto(
        "AgentsHub::cwd",
        "OpenOptions",
        &[field!(
            agents_hub_nshm::OpenOptions,
            cwd,
            "cwd?: string | null"
        )],
    ),
    Pair::method(
        "Session::turn",
        "Session::turn",
        "turn(request: TurnRequestView, onFrame?: ((onFrame: FrameView) => void) | null, onApproval?: ((request: ApprovalRequestView) => ApprovalDecisionView | Promise<ApprovalDecisionView>) | null): Promise<TurnOutcomeView>",
    ),
    Pair::method("Session::id", "Session::id", "id(): string"),
    Pair::method(
        "Session::capabilities",
        "Session::capabilities",
        "capabilities(): CapabilityView",
    ),
    Pair::method(
        "Session::resume_token",
        "Session::resumeToken",
        "resumeToken(): string | null",
    ),
    Pair::method(
        "Session::steer",
        "Session::steer",
        "steer(prompt: string): Promise<void>",
    ),
    Pair::method(
        "Session::set_model",
        "Session::setModel",
        "setModel(selection: ModelSelectionView): Promise<void>",
    ),
    Pair::method(
        "Session::cancel",
        "Session::cancel",
        "cancel(): Promise<void>",
    ),
    Pair::method(
        "Session::close",
        "Session::close",
        "close(): Promise<ReclaimProofView>",
    ),
    Pair::method(
        "Session::advertised_models",
        "Session::advertisedModels",
        "advertisedModels(): Promise<(ModelView)[]>",
    ),
    Pair::method(
        "Session::current_model",
        "Session::currentModel",
        "currentModel(): Promise<ModelView | null>",
    ),
];

const RUST_ONLY: &[(&str, &str)] = &[
    (
        "AgentsHub::discover_default",
        "Rust convenience wrapper over discover with ProbeEnv::current; NSHM discover() uses discover_with_options",
    ),
    (
        "AgentsHub::discover",
        "Rust discovery entry taking an explicit ProbeEnv; NSHM discover(options?) uses discover_with_options",
    ),
    (
        "open_bounded",
        "Rust-only admission and timeout wrapper for custom Driver::open implementations",
    ),
    (
        "classify",
        "core facade classification consumed by NSHM AgentsHub::discover; not a JS export",
    ),
    (
        "collapse_verdicts",
        "core discovery verdict collapse consumed by NSHM AgentsHub::discover; not a JS export",
    ),
    (
        "same_transport",
        "core transport identity matcher; not a JS export",
    ),
    (
        "readonly_reason",
        "catalog readonly reason constants; no direct JS export",
    ),
    (
        "Driver",
        "Rust driver trait; NSHM exposes no driver registration",
    ),
    (
        "Session",
        "Rust core session trait; NSHM Session class only maps its exposed methods",
    ),
    ("FrameSink", "Rust-only frame delivery trait"),
    ("Survivor", "Rust-only reclaim survivor evidence"),
    ("BatchProbe", "Rust-only discovery batch evidence"),
    ("Discovery", "Rust-only discovery runtime"),
    ("DiscoveryReport", "Rust-only discovery report"),
    ("PathEnrichment", "Rust-only PATH enrichment"),
    ("ProbeEnv", "Rust-only discovery environment"),
    ("ProbeFailure", "Rust-only discovery failure detail"),
    ("ProbeShell", "Rust-only opt-in discovery shell dialect"),
    ("ShellAnswer", "Rust-only discovery batch answer"),
    (
        "McpServer",
        "Rust-only MCP server spec anchored with McpTransport through McpServerView",
    ),
    (
        "validate_mcp_server",
        "Rust-only MCP server validation helper; NSHM delegates to hub admission",
    ),
    ("Attestation", "Rust-only prelude attestation evidence"),
    ("SessionSeal", "Rust-only sealed session state"),
    ("PureReasoning", "Rust-only sealed reasoning turn contract"),
    ("StructuredShotTask", "Rust-only stateless task contract"),
    ("TurnRequest", "Rust-only per-turn request union"),
    ("SessionOptions", "Rust-only driver session options"),
    ("VerifiedRuntime", "Rust-only verified executable metadata"),
    ("FileId", "Rust-only executable file identity"),
    ("RuntimeRegistry", "Rust-only runtime handle registry"),
    ("SessionHandle", "Rust-only opaque session handle"),
    (
        "RefusalProbe",
        "Rust argument probe for the NSHM unknown refusal parser",
    ),
    (
        "RefusalTrustProbe",
        "Rust argument probe for the NSHM unknown trust-reason parser",
    ),
    (
        "manifest::*",
        "Rust-only layered manifest types and helpers",
    ),
    (
        "discovery::*",
        "Rust-only discovery probe types and helpers",
    ),
    (
        "Refused",
        "Rust-only refusal error value (refusal::Refused) backed by stable Refusal codes",
    ),
    ("Sdk", "Rust-only native SDK identifier"),
    ("Transport", "Rust-only driver transport recipe"),
    ("AcpDriver", "feature-gated ACP driver"),
    ("AcpSession", "feature-gated ACP session"),
    ("AcpTimeouts", "feature-gated ACP timeouts"),
    ("ClaudeDriver", "feature-gated Claude driver"),
    ("ClaudeSession", "feature-gated Claude session"),
    ("CodexDriver", "feature-gated Codex driver"),
    ("CodexSession", "feature-gated Codex session"),
    ("DshDriver", "feature-gated DSH driver"),
    ("DshSession", "feature-gated DSH session"),
    ("DshTimeouts", "feature-gated DSH timeouts"),
    ("OmpRpcDriver", "feature-gated omp RPC driver"),
    ("OmpRpcSession", "feature-gated omp RPC session"),
    ("OmpRpcTimeouts", "feature-gated omp RPC timeouts"),
    (
        "OmpStructuredShotDriver",
        "feature-gated omp headless StructuredShot driver",
    ),
    (
        "OmpStructuredShotSession",
        "feature-gated omp headless StructuredShot session",
    ),
    ("PiRpcDriver", "feature-gated pi RPC driver"),
    ("PiRpcSession", "feature-gated pi RPC session"),
    ("PiRpcTimeouts", "feature-gated pi RPC timeouts"),
    (
        "AgentsHub::new",
        "Rust-only facade constructor; NSHM AgentsHub::open wraps it",
    ),
    (
        "AgentsHub::with_drivers",
        "Rust-only facade constructor for custom driver sets",
    ),
    (
        "AgentsHub::with_cwd",
        "Rust-only facade builder for the working directory",
    ),
    (
        "canonical_cwd",
        "Rust-only shared working-directory validation helper",
    ),
    (
        "AgentsHub::register_driver",
        "Rust-only facade driver registration",
    ),
    ("AgentsHub::registry", "Rust-only facade registry accessor"),
    ("AgentsHub::driver", "Rust-only facade driver lookup"),
    (
        "AgentsHub::runtime_handle",
        "Rust-only facade runtime handle lookup",
    ),
    (
        "AgentsHub::capabilities_for",
        "core profile query composed by NSHM inspectProfile; no direct JS export",
    ),
    (
        "AgentsHub::capability_support_for",
        "core profile query composed by NSHM inspectProfile; no direct JS export",
    ),
    (
        "AgentsHub::supported_profiles",
        "core profile query projected through NSHM discovery adaptations",
    ),
    (
        "AgentsHub::pure_reasoning_support_for",
        "core profile query composed by NSHM inspectProfile; no direct JS export",
    ),
    (
        "AgentsHub::structured_shot_support_for",
        "core profile query composed by NSHM inspectProfile; no direct JS export",
    ),
    (
        "AgentsHub::host_auth_status_for",
        "core profile query projected through NSHM discovery adaptations; no direct JS export",
    ),
    (
        "AgentsHub::host_auth_status_for_binding",
        "core binding-scoped query projected through NSHM discovery adaptations; no direct JS export",
    ),
    (
        "ProfileBinding",
        "Rust-only manifest profile binding declaration",
    ),
    (
        "CatalogBinding",
        "Rust-only manifest catalog binding declaration",
    ),
    (
        "CatalogParser",
        "Rust-only manifest catalog parser declaration",
    ),
    (
        "CliRecipe",
        "Rust-only manifest declarative CLI recipe declaration",
    ),
    (
        "VerifiedBinding",
        "Rust-only verified profile binding metadata",
    ),
    (
        "VerifiedCatalogBinding",
        "Rust-only verified catalog binding metadata",
    ),
    (
        "AgentsHub::manifest",
        "Rust-only facade built-in manifest accessor",
    ),
    ("Session::as_any", "Rust-only driver observation seam"),
    (
        "Session::pure_reasoning_support",
        "Rust-only driver PureReasoning support accessor",
    ),
    (
        "Session::attest",
        "Rust-only prelude attestation collection",
    ),
    (
        "AgentsHub::discover_classified",
        "Rust discovery classification helper; NSHM discovery reports adaptation rows",
    ),
    (
        "DiscoveryClassification",
        "Rust discovery classification type; NSHM discovery reports adaptation rows",
    ),
    (
        "ApprovalHandler",
        "Rust HITL approval handler trait; NSHM bridges it to per-turn onApproval callbacks",
    ),
    (
        "Session::prompt_dispatched",
        "Rust session dispatch-state accessor; NSHM reports promptDispatched on refusals",
    ),
    (
        "AgentsHub::register_driver_front",
        "Rust-only facade extension point for registering a custom driver",
    ),
    (
        "AgentsHub::with_manifest",
        "Rust-only facade constructor accepting a caller-supplied manifest",
    ),
    (
        "Session::turn_stream",
        "Rust-only additive async turn stream accessor",
    ),
    (
        "TURN_STREAM_CAPACITY",
        "Rust-only bounded TurnStream backpressure capacity constant",
    ),
    ("TurnStream", "Rust-only additive async turn stream type"),
    (
        "AgentsHub::find_runtime",
        "Rust convenience wrapper over find_runtime_with_options; NSHM findRuntime(entry, options?) uses find_runtime_with_options",
    ),
    (
        "AgentsHub::stream_once",
        "Rust-only streaming convenience compositor; NSHM streams through Session::turn and runOnce callbacks",
    ),
    (
        "DiagnosticContext",
        "Rust-only kernel diagnostic context; NSHM attaches its sanitized fields and parses them through the refusal helpers",
    ),
    (
        "UsageFrame",
        "Rust-only kernel usage frame wrapper; NSHM projects it through FrameView::Usage onto UsageView",
    ),
    (
        "enable_child_subreaper",
        "Track 1 opt-in Linux subreaper helper; NSHM does not toggle process-global state",
    ),
];

const NSHM_ONLY: &[(&str, &str)] = &[
    (
        "AgentsHub::open",
        "NSHM async factory builds the core AgentsHub with built-in drivers only",
    ),
    (
        "AgentsHub::close",
        "NSHM hub lifecycle disposal; core facade has no close",
    ),
    (
        "AgentsHub::dispose",
        "nsh-core automatic class disposal hook",
    ),
    (
        "AgentsHub::parseRuntime",
        "NSHM opaque token shape parser over RuntimeView",
    ),
    (
        "AgentsHub::parseRefusal",
        "NSHM thrown-error probe over RefusalView",
    ),
    (
        "AgentsHub::refusalRetryable",
        "NSHM additive retryability helper over refusal-shaped values",
    ),
    (
        "AgentsHub::refusalRecoveryClass",
        "NSHM additive recovery-class helper over refusal-shaped values",
    ),
    (
        "AgentsHub::refusalTrustReason",
        "NSHM additive sanitized trust-reason helper over refusal-shaped values",
    ),
    (
        "AgentsHub::refusalStage",
        "NSHM additive sanitized failure-stage helper over refusal-shaped values",
    ),
    (
        "AgentsHub::refusalExitCode",
        "NSHM additive process exit-code helper over refusal-shaped values",
    ),
    (
        "AgentsHub::refusalProtocolCode",
        "NSHM additive protocol error-code helper over refusal-shaped values",
    ),
    ("Session::dispose", "nsh-core automatic class disposal hook"),
    (
        "RefusalView",
        "NSHM thrown-error view for stable refusal codes",
    ),
    (
        "RunOnceResultView",
        "NSHM result wrapper pairing TurnOutcomeView and ReclaimProofView returned by runOnce",
    ),
    (
        "EnvVarView",
        "NSHM environment overlay entry with redacted Debug output; kernel stores (String, String) pairs",
    ),
    (
        "DiscoveryFailureReason",
        "NSHM sanitized discovery failure reason category without kernel counterpart",
    ),
    (
        "AgentsHub::harnessCatalog",
        "NSHM static projection of the agents_hub::brand catalog",
    ),
    (
        "AgentsHub::harnessMeta",
        "NSHM static projection of agents_hub::brand::get",
    ),
    (
        "AgentsHub::harnessIcon",
        "NSHM static projection of agents_hub::brand::icon",
    ),
    (
        "AgentsHub::harnessIconOrFallback",
        "NSHM static projection of agents_hub::brand::icon_or_fallback",
    ),
    (
        "HarnessCatalogEntryView",
        "NSHM static presentation view paired with agents_hub::brand::HarnessPresentation",
    ),
    (
        "HarnessIconView",
        "NSHM static icon view paired with agents_hub::brand::HarnessIcon",
    ),
    (
        "AccentColorView",
        "NSHM static accent color view paired with agents_hub::brand::AccentColor",
    ),
    (
        "IconPathView",
        "NSHM static icon path view paired with agents_hub::brand::IconPath",
    ),
    (
        "HarnessIconKind",
        "NSHM static icon kind union paired with agents_hub::brand::HarnessIconKind",
    ),
    (
        "IconFillRule",
        "NSHM static fill rule union paired with agents_hub::brand::IconFillRule",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Gap {
    MissingNshm(String),
    MissingRust(String),
    NshmFieldMismatch(String, String, String),
    UnanchoredRustLabel(String, String, String),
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

fn expected_fields(fields: &[FieldPair]) -> BTreeMap<String, String> {
    fields
        .iter()
        .map(|field| {
            let declaration = normalize_declaration(field.nshm);
            (field_name(&declaration).to_owned(), declaration)
        })
        .collect()
}

fn field_label_gaps(pair: &Pair) -> Vec<Gap> {
    let mut gaps = Vec::new();
    let mut check = |label: &'static str, derived: fn() -> &'static str| {
        let derived = derived();
        if label != derived {
            gaps.push(Gap::UnanchoredRustLabel(
                pair.nshm.to_owned(),
                label.to_owned(),
                derived.to_owned(),
            ));
        }
    };
    for field in pair.fields {
        check(field.rust, field.derived);
    }
    for variant in pair.variants {
        check(variant.rust, variant.derived);
        for field in variant.fields {
            check(field.rust, field.derived);
        }
    }
    gaps
}

fn diff_dto(pair: &Pair, nshm: &NshmSurface, gaps: &mut Vec<Gap>) {
    let Some(actual_fields) = nshm.interfaces.get(pair.nshm) else {
        gaps.push(Gap::MissingNshm(pair.rust.to_owned()));
        return;
    };
    let expected = expected_fields(pair.fields);
    for (name, declaration) in &expected {
        if actual_fields.get(name) != Some(declaration) {
            gaps.push(Gap::NshmFieldMismatch(
                pair.rust.to_owned(),
                pair.nshm.to_owned(),
                name.clone(),
            ));
        }
    }
    for name in actual_fields.keys() {
        if !expected.contains_key(name) {
            gaps.push(Gap::NshmFieldMismatch(
                pair.rust.to_owned(),
                pair.nshm.to_owned(),
                name.clone(),
            ));
        }
    }
}

fn diff_string_union(pair: &Pair, nshm: &NshmSurface, gaps: &mut Vec<Gap>) {
    let Some(union) = nshm.unions.get(pair.nshm) else {
        gaps.push(Gap::MissingNshm(pair.rust.to_owned()));
        return;
    };
    let UnionDecl::Strings(actual) = union else {
        gaps.push(Gap::NshmFieldMismatch(
            pair.rust.to_owned(),
            pair.nshm.to_owned(),
            "union shape".to_owned(),
        ));
        return;
    };
    let expected: Vec<String> = pair
        .fields
        .iter()
        .map(|field| field.nshm.to_owned())
        .collect();
    for member in &expected {
        if !actual.contains(member) {
            if pair.nshm == "RefusalCode" && NSHM_DEFERRED_REFUSAL_CODES.contains(&member.as_str())
            {
                continue;
            }
            gaps.push(Gap::NshmFieldMismatch(
                pair.rust.to_owned(),
                pair.nshm.to_owned(),
                member.clone(),
            ));
        }
    }
    for member in actual {
        if !expected.contains(member) {
            if LEGACY_NSHM_UNION_MEMBERS
                .iter()
                .any(|(union, legacy)| *union == pair.nshm && *legacy == member)
            {
                continue;
            }
            gaps.push(Gap::NshmFieldMismatch(
                pair.rust.to_owned(),
                pair.nshm.to_owned(),
                member.clone(),
            ));
        }
    }
}

fn diff_tagged_union(pair: &Pair, nshm: &NshmSurface, gaps: &mut Vec<Gap>) {
    let Some(union) = nshm.unions.get(pair.nshm) else {
        gaps.push(Gap::MissingNshm(pair.rust.to_owned()));
        return;
    };
    let UnionDecl::Tagged(actual_arms) = union else {
        gaps.push(Gap::NshmFieldMismatch(
            pair.rust.to_owned(),
            pair.nshm.to_owned(),
            "union shape".to_owned(),
        ));
        return;
    };
    let mut checked_kinds = BTreeSet::new();
    for variant in pair.variants {
        if !checked_kinds.insert(variant.kind) {
            continue;
        }
        let Some(actual_fields) = actual_arms.get(variant.kind) else {
            gaps.push(Gap::NshmFieldMismatch(
                pair.rust.to_owned(),
                pair.nshm.to_owned(),
                variant.kind.to_owned(),
            ));
            continue;
        };
        let expected: BTreeMap<String, String> = variant
            .fields
            .iter()
            .map(|field| {
                let declaration = normalize_declaration(field.nshm);
                (field_name(&declaration).to_owned(), declaration)
            })
            .collect();
        for (name, declaration) in &expected {
            if actual_fields.get(name) != Some(declaration) {
                gaps.push(Gap::NshmFieldMismatch(
                    pair.rust.to_owned(),
                    pair.nshm.to_owned(),
                    format!("{}.{name}", variant.kind),
                ));
            }
        }
        for name in actual_fields.keys() {
            if !expected.contains_key(name) {
                gaps.push(Gap::NshmFieldMismatch(
                    pair.rust.to_owned(),
                    pair.nshm.to_owned(),
                    format!("{}.{name}", variant.kind),
                ));
            }
        }
    }
    for kind in actual_arms.keys() {
        if !pair.variants.iter().any(|variant| variant.kind == kind) {
            gaps.push(Gap::NshmFieldMismatch(
                pair.rust.to_owned(),
                pair.nshm.to_owned(),
                kind.clone(),
            ));
        }
    }
}

fn diff_method(pair: &Pair, nshm: &NshmSurface, gaps: &mut Vec<Gap>) {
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

fn diff(
    rust_exports: &BTreeSet<String>,
    nshm: &NshmSurface,
    pairs: &[Pair],
    rust_only: &[(&str, &str)],
    nshm_only: &[(&str, &str)],
) -> Vec<Gap> {
    let mut gaps = Vec::new();
    for pair in pairs {
        if is_scanned_rust_method(pair.rust) && !rust_exports.contains(pair.rust) {
            gaps.push(Gap::MissingRust(pair.rust.to_owned()));
        }
        gaps.extend(field_label_gaps(pair));
        match pair.kind {
            PairKind::Dto => diff_dto(pair, nshm, &mut gaps),
            PairKind::StringUnion => diff_string_union(pair, nshm, &mut gaps),
            PairKind::TaggedUnion => diff_tagged_union(pair, nshm, &mut gaps),
            PairKind::Method => diff_method(pair, nshm, &mut gaps),
        }
    }
    for (allowed, _) in rust_only {
        if is_scanned_rust_method(allowed) && !rust_exports.contains(*allowed) {
            gaps.push(Gap::MissingRust((*allowed).to_owned()));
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

#[test]
fn rust_nshm_parity_has_zero_gaps() {
    let rust = rust_surface();
    let nshm = nshm_surface();
    let gaps = diff(&rust, &nshm, PAIRS, RUST_ONLY, NSHM_ONLY);
    println!("rust_nshm_parity_gaps = {}", gaps.len());
    assert_eq!(gaps.len(), 0, "parity gaps: {gaps:#?}\n{nshm:#?}");
}

#[test]
fn rust_names_exist() {
    let _ = TypeId::of::<agents_hub::AcpAgentSpec>();
    let _ = TypeId::of::<agents_hub::Adaptation>();
    let _ = TypeId::of::<agents_hub::AdaptationReason>();
    let _ = TypeId::of::<agents_hub::AdaptationStatus>();
    let _ = TypeId::of::<agents_hub::ClientInfo>();
    let _ = TypeId::of::<agents_hub::Capabilities>();
    let _ = TypeId::of::<agents_hub::CapabilitySupportSet>();
    let _ = TypeId::of::<agents_hub::PureReasoningSupport>();
    let _ = TypeId::of::<agents_hub::Attestation>();
    let _ = TypeId::of::<agents_hub::CatalogSource>();
    let _ = TypeId::of::<agents_hub::ProviderKind>();
    let _ = TypeId::of::<agents_hub::CatalogTier>();
    let _ = TypeId::of::<agents_hub::CatalogReason>();
    let _ = TypeId::of::<agents_hub::Destination>();
    let _ = TypeId::of::<agents_hub::DriverId>();
    let _ = TypeId::of::<agents_hub::HostAuthStatus>();
    let _ = TypeId::of::<agents_hub::McpServer>();
    let _ = TypeId::of::<agents_hub::McpTransport>();
    let _ = TypeId::of::<agents_hub::ModelCatalog>();
    let _ = TypeId::of::<agents_hub::ModelInfo>();
    let _ = TypeId::of::<agents_hub::ModelSelection>();
    let _ = TypeId::of::<agents_hub::StructuredShotTask>();
    let _ = TypeId::of::<agents_hub::SessionProfile>();
    let _ = TypeId::of::<agents_hub::PermissionMode>();
    let _ = TypeId::of::<agents_hub::ProbeReport>();
    let _ = TypeId::of::<agents_hub::ProviderInfo>();
    let _ = TypeId::of::<agents_hub::PureReasoning>();
    let _ = TypeId::of::<agents_hub::Sdk>();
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
    let _ = TypeId::of::<agents_hub::VerifiedRuntime>();
    let _ = TypeId::of::<agents_hub::AgentsHub>();
    let _ = TypeId::of::<agents_hub::Refusal>();
    let _ = TypeId::of::<agents_hub::Refused>();
    let _ = TypeId::of::<agents_hub::manifest::Entry>();
    let _ = TypeId::of::<agents_hub::ReclaimProof>();
    let _ = TypeId::of::<agents_hub::ReclaimClass>();
    let _ = TypeId::of::<agents_hub::TreeExit>();
    let _ = TypeId::of::<agents_hub::Cleanup>();
    let _ = TypeId::of::<agents_hub::AbortObservation>();
    let _ = TypeId::of::<agents_hub::LeaderExit>();
    let _ = TypeId::of::<agents_hub::ReclaimReason>();
    let _ = TypeId::of::<agents_hub::FailureStage>();
    let _ = TypeId::of::<agents_hub::DiagnosticContext>();
    let _ = TypeId::of::<agents_hub::UsageFrame>();
    let _ = TypeId::of::<agents_hub::RuntimeStatus>();
    let _ = TypeId::of::<agents_hub::RuntimeSummary>();
    let _ = TypeId::of::<agents_hub::DoctorOptions>();
    let _ = TypeId::of::<agents_hub::DoctorReport>();
    let _ = TypeId::of::<agents_hub::DoctorEntry>();
    let _: fn(&serde_json::Value) -> Result<(), agents_hub::Refused> =
        agents_hub::validate_portable_output_schema;
    let _ = agents_hub::AgentsHub::close_all;
    let _ = agents_hub::AgentsHub::discover_summary;
    let _ = agents_hub::AgentsHub::doctor;
    let _ = std::any::type_name::<agents_hub_nshm::AbortSignal>();
    let _ = std::any::type_name::<agents_hub_nshm::RuntimeSummaryView>();
    let _ = std::any::type_name::<agents_hub_nshm::DoctorOptionsView>();
    let _ = std::any::type_name::<agents_hub_nshm::DoctorReportView>();
    let _ = std::any::type_name::<agents_hub_nshm::DoctorEntryView>();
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
    let _ = agents_hub::AgentsHub::runtime_handle;
    let _ = agents_hub::AgentsHub::manifest;
    let _ = agents_hub::AgentsHub::discover;
    let _ = agents_hub::AgentsHub::discover_with_options;
    let _ = agents_hub::AgentsHub::inspect_profile;
    let _ = agents_hub::AgentsHub::inspect_profile_binding;
    let _ = agents_hub_nshm::AgentsHub::discover;
    let _ = agents_hub_nshm::AgentsHub::inspect_profile;
    let _ = agents_hub_nshm::AgentsHub::inspect_profile_binding;
    let _ = agents_hub::AgentsHub::probe_for;
    let _ = agents_hub::AgentsHub::probe_for_binding;
    let _ = agents_hub_nshm::AgentsHub::probe_for_binding;
    let _ = agents_hub::AgentsHub::list_models;
    let _ = agents_hub::AgentsHub::open_session;
    let _ = agents_hub::AgentsHub::run_once;
    let _ = agents_hub_nshm::AgentsHub::run_once;
    let _ = std::any::type_name::<agents_hub_nshm::RunOnceResultView>();
    let _ = agents_hub::AgentsHub::register_acp_agent;
    let _ = std::any::type_name::<agents_hub_nshm::ContractView>();
    let _ = std::any::type_name::<agents_hub_nshm::TurnRequestView>();
    let _ = std::any::type_name::<agents_hub_nshm::SessionProfileView>();
    let _ = std::any::type_name::<agents_hub_nshm::PureReasoningSupportView>();
    let _: fn(agents_hub::SessionProfile) -> agents_hub_nshm::SessionProfileView =
        agents_hub_nshm::SessionProfileView::from;
    let _: fn(agents_hub::PureReasoningSupport) -> agents_hub_nshm::PureReasoningSupportView =
        agents_hub_nshm::PureReasoningSupportView::from;
    let _ = std::any::type_name::<agents_hub_nshm::ModelSelectionView>();
    let _: fn(agents_hub_nshm::ModelSelectionView) -> agents_hub::ModelSelection =
        agents_hub::ModelSelection::from;
    let _: fn(agents_hub::ModelSelection) -> agents_hub_nshm::ModelSelectionView =
        agents_hub_nshm::ModelSelectionView::from;
    let _ = agents_hub::SessionProfile::parse;
    let _ = <dyn agents_hub::Driver as agents_hub::Driver>::structured_shot_support;
    let _ = <dyn agents_hub::Driver as agents_hub::Driver>::supports_catalog;
    let _ = <dyn agents_hub::Driver as agents_hub::Driver>::supports_model_selection;
    let _ = <dyn agents_hub::Driver as agents_hub::Driver>::supports_model_provider;
    let _ = agents_hub_nshm::PermissionMode::DenyAll;
    let _ = agents_hub_nshm::PermissionMode::AllowAll;
    let _ = agents_hub_nshm::PermissionMode::Interactive;
    let _: fn(agents_hub::ApprovalKind) -> agents_hub_nshm::ApprovalKindView =
        agents_hub_nshm::ApprovalKindView::from;
    let _: fn(agents_hub::ApprovalOption) -> agents_hub_nshm::ApprovalOptionView =
        agents_hub_nshm::ApprovalOptionView::from;
    let _: fn(agents_hub::ApprovalRequest) -> agents_hub_nshm::ApprovalRequestView =
        agents_hub_nshm::ApprovalRequestView::from;
    let _: fn(agents_hub_nshm::ApprovalDecisionView) -> agents_hub::ApprovalDecision =
        agents_hub::ApprovalDecision::from;
    let _: fn(agents_hub::ApprovalDecision) -> agents_hub_nshm::ApprovalDecisionView =
        agents_hub_nshm::ApprovalDecisionView::from;
    let _ = std::any::type_name::<agents_hub_nshm::ApprovalAnswer>();
    let _: fn(agents_hub_nshm::PermissionMode) -> agents_hub::PermissionMode =
        agents_hub::PermissionMode::from;
    let _: fn(agents_hub::PermissionMode) -> agents_hub_nshm::PermissionMode =
        agents_hub_nshm::PermissionMode::from;
    #[cfg(feature = "acp")]
    {
        let _ = TypeId::of::<agents_hub::AcpDriver>();
        let _ = TypeId::of::<agents_hub::AcpSession>();
        let _ = TypeId::of::<agents_hub::AcpTimeouts>();
    }
    #[cfg(feature = "dsh")]
    {
        let _ = TypeId::of::<agents_hub::DshDriver>();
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
        let _ = TypeId::of::<agents_hub::CodexDriver>();
        let _ = TypeId::of::<agents_hub::CodexSession>();
    }
    #[cfg(feature = "omp-rpc")]
    {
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
    let _ = <dyn agents_hub::Session as agents_hub::Session>::pure_reasoning_support;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::attest;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::turn;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::cancel;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::close;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::advertised_models;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::current_model;
    let _ = <dyn agents_hub::Session as agents_hub::Session>::set_model;
    let _ = agents_hub_nshm::Session::id;
    let _ = agents_hub_nshm::Session::capabilities;
    let _ = agents_hub_nshm::Session::set_model;
    let _ = TypeId::of::<agents_hub_nshm::ProviderKind>();
    let _ = TypeId::of::<agents_hub_nshm::CatalogTier>();
    let _ = TypeId::of::<agents_hub_nshm::CatalogReason>();
    let _: fn(agents_hub::ProviderKind) -> agents_hub_nshm::ProviderKind =
        agents_hub_nshm::ProviderKind::from;
    let _: fn(agents_hub::CatalogTier) -> agents_hub_nshm::CatalogTier =
        agents_hub_nshm::CatalogTier::from;
    let _: fn(agents_hub::CatalogReason) -> agents_hub_nshm::CatalogReason =
        agents_hub_nshm::CatalogReason::from;
    let _ = agents_hub_nshm::Session::advertised_models;
    let _ = agents_hub_nshm::Session::current_model;
    let _: fn(agents_hub::AdaptationStatus) -> agents_hub_nshm::AdaptationStatus =
        agents_hub_nshm::AdaptationStatus::from;
    let _: fn(agents_hub::AdaptationReason) -> agents_hub_nshm::AdaptationReason =
        agents_hub_nshm::AdaptationReason::from;
    let _: fn(agents_hub::DriverId) -> agents_hub_nshm::DriverId = agents_hub_nshm::DriverId::from;
    let _: fn(agents_hub::StopReason) -> agents_hub_nshm::StopReason =
        agents_hub_nshm::StopReason::from;
    let _: fn(agents_hub::CatalogSource) -> agents_hub_nshm::CatalogSource =
        agents_hub_nshm::CatalogSource::from;
    let _: fn(agents_hub::ReclaimReason) -> agents_hub_nshm::ReclaimReason =
        agents_hub_nshm::ReclaimReason::from;
    let _: fn(agents_hub::LeaderExit) -> agents_hub_nshm::LeaderExit =
        agents_hub_nshm::LeaderExit::from;
    let _ = |exit: &agents_hub::TreeExit| -> agents_hub_nshm::TreeExit { exit.into() };
    let _: fn(agents_hub::AbortObservation) -> agents_hub_nshm::AbortObservation =
        agents_hub_nshm::AbortObservation::from;
    let _ = |cleanup: &agents_hub::Cleanup| -> agents_hub_nshm::Cleanup { cleanup.into() };
    let _: fn(agents_hub::ReclaimClass) -> agents_hub_nshm::ReclaimClass =
        agents_hub_nshm::ReclaimClass::from;
    let _ = std::any::type_name::<agents_hub_nshm::DiscoveryOptionsView>();
    let _: fn(agents_hub_nshm::DiscoveryOptionsView) -> agents_hub::DiscoveryOptions =
        agents_hub::DiscoveryOptions::from;
    let _: fn(agents_hub::FailureStage) -> agents_hub_nshm::FailureStage =
        agents_hub_nshm::FailureStage::from;
    let _: fn(agents_hub::RuntimeStatus) -> agents_hub_nshm::RuntimeStatus =
        agents_hub_nshm::RuntimeStatus::from;
    let _: fn(agents_hub::RuntimeSummary) -> agents_hub_nshm::RuntimeSummaryView =
        agents_hub_nshm::RuntimeSummaryView::from;
    let _: fn(agents_hub::DoctorEntry) -> agents_hub_nshm::DoctorEntryView =
        agents_hub_nshm::DoctorEntryView::from;
    let _: fn(agents_hub::DoctorReport) -> agents_hub_nshm::DoctorReportView =
        agents_hub_nshm::DoctorReportView::from;
    let _: fn(agents_hub_nshm::DoctorOptionsView) -> agents_hub::DoctorOptions =
        agents_hub::DoctorOptions::from;
}

fn debug_struct_fields(value: &impl std::fmt::Debug) -> BTreeSet<String> {
    let text = format!("{value:?}");
    let body = text
        .split_once('{')
        .and_then(|(_, rest)| rest.rsplit_once('}'))
        .map_or("", |(body, _)| body);
    let mut fields = BTreeSet::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (index, ch) in body.char_indices() {
        match ch {
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                push_debug_field(&body[start..index], &mut fields);
                start = index + 1;
            }
            _ => {}
        }
    }
    push_debug_field(&body[start..], &mut fields);
    fields
}

fn push_debug_field(segment: &str, fields: &mut BTreeSet<String>) {
    let Some((name, _)) = segment.split_once(':') else {
        return;
    };
    let name = name.trim();
    if !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        fields.insert(name.to_owned());
    }
}

fn turn_frame_variant_name(frame: &agents_hub::TurnFrame) -> &'static str {
    match frame {
        agents_hub::TurnFrame::Text { .. } => "Text",
        agents_hub::TurnFrame::Thought { .. } => "Thought",
        agents_hub::TurnFrame::ToolCall { .. } => "ToolCall",
        agents_hub::TurnFrame::ToolCallUpdate { .. } => "ToolCallUpdate",
        agents_hub::TurnFrame::Status { .. } => "Status",
        agents_hub::TurnFrame::Plan { .. } => "Plan",
        agents_hub::TurnFrame::Usage { .. } => "Usage",
        _ => "Unknown",
    }
}

#[test]
fn rust_projection_sources_are_anchored() {
    let _ = |view: &agents_hub_nshm::DiscoveryFailureView| {
        let _: &String = &view.entry;
        let _: &agents_hub_nshm::DiscoveryFailureReason = &view.reason;
        let _: &Option<agents_hub_nshm::TrustFailureReason> = &view.trust_reason;
    };
    // RuntimeHandle/VerifiedRuntime -> RuntimeView
    let _ = agents_hub::RuntimeHandle::as_str;
    let _: fn(&agents_hub::VerifiedRuntime) -> &str = |runtime| runtime.entry_id.as_str();

    // Capabilities -> CapabilityView
    let _ = |capabilities: &agents_hub::Capabilities| {
        let _: bool = capabilities.streaming;
        let _: bool = capabilities.cancel;
        let _: bool = capabilities.permission_policy;
        let _: bool = capabilities.mcp_injection;
        let _: bool = capabilities.resume;
    };

    // CapabilitySupport/CapabilitySupportSet -> CapabilitySupport union/CapabilitySupportView
    let _ = agents_hub::CapabilitySupport::ALL;
    let _ = agents_hub::CapabilitySupport::as_str;
    let _ = agents_hub::HostAuthStatus::ALL;
    let _ = agents_hub::HostAuthStatus::as_str;
    let _ = |support: &agents_hub::CapabilitySupportSet| {
        let _: agents_hub::CapabilitySupport = support.streaming;
        let _: agents_hub::CapabilitySupport = support.cancel;
        let _: agents_hub::CapabilitySupport = support.permission_policy;
        let _: agents_hub::CapabilitySupport = support.mcp_injection;
        let _: agents_hub::CapabilitySupport = support.resume;
    };
    let _ = |support: &agents_hub::PureReasoningSupport| {
        let _: agents_hub::CapabilitySupport = support.zero_tool_seal;
        let _: agents_hub::CapabilitySupport = support.destination_attestation;
    };

    // ProbeReport -> ProbeView
    let _ = |report: &agents_hub::ProbeReport| {
        let _: &agents_hub::RuntimeHandle = &report.runtime;
        let _: agents_hub::DriverId = report.driver;
        let _: agents_hub::SessionProfile = report.profile;
        let _: agents_hub::Capabilities = report.negotiated;
        let _: agents_hub::CapabilitySupportSet = report.support;
        let _: &Vec<agents_hub::SessionProfile> = &report.supported_profiles;
        let _: agents_hub::PureReasoningSupport = report.pure_reasoning_support;
        let _: agents_hub::StructuredShotSupport = report.structured_shot_support;
        let _: agents_hub::HostAuthStatus = report.host_auth;
        let _: std::time::Duration = report.handshake;
    };

    // ModelCatalog/ProviderInfo/ModelInfo -> catalog views
    let _ = |catalog: &agents_hub::ModelCatalog| {
        let _: &Vec<agents_hub::ProviderInfo> = &catalog.providers;
        let _: agents_hub::CatalogSource = catalog.source;
        let _: bool = catalog.customizable;
        let _: &Option<String> = &catalog.readonly_reason;
        let _: &String = &catalog.harness_id;
        let _: &Option<String> = &catalog.default_provider;
        let _: &Option<String> = &catalog.default_model;
        let _: usize = catalog.dropped_count;
    };
    let _ = |source: agents_hub::CatalogSource| match source {
        agents_hub::CatalogSource::CodexModelList
        | agents_hub::CatalogSource::OmpRpcAvailableModels
        | agents_hub::CatalogSource::KimiProviderList
        | agents_hub::CatalogSource::OpencodeModels
        | agents_hub::CatalogSource::PiRpcAvailableModels
        | agents_hub::CatalogSource::DshDumpConfig
        | agents_hub::CatalogSource::CliRecipe => {}
        _ => {}
    };
    let _ = |provider: &agents_hub::ProviderInfo| {
        let _: &String = &provider.id;
        let _: &Vec<agents_hub::ModelInfo> = &provider.models;
        let _: agents_hub::ProviderKind = provider.kind;
        let _: &Option<String> = &provider.display_name;
        let _: &Option<String> = &provider.provider_type;
        let _: &Option<String> = &provider.base_url;
        let _: bool = provider.is_default;
        let _: bool = provider.can_edit;
    };
    let _ = |model: &agents_hub::ModelInfo| {
        let _: &String = &model.model_id;
        let _: &Option<String> = &model.provider;
        let _: &Option<String> = &model.api;
        let _: &Option<String> = &model.base_url;
        let _: &Option<String> = &model.display_name;
        let _: &Option<String> = &model.description;
        let _: bool = model.is_default;
        let _: &Option<u64> = &model.context_window;
        let _: &Option<u64> = &model.max_output_tokens;
        let _: &Vec<String> = &model.capabilities;
        let _: &Vec<String> = &model.input_modalities;
        let _: &Vec<String> = &model.reasoning_efforts;
        let _: &Option<String> = &model.default_reasoning_effort;
        let _: &Vec<String> = &model.service_tiers;
        let _: &Option<String> = &model.upgrade;
    };
    let _ = agents_hub::ProviderKind::ALL;
    let _ = agents_hub::ProviderKind::as_str;
    let _ = agents_hub::CatalogTier::ALL;
    let _ = agents_hub::CatalogTier::as_str;
    let _ = agents_hub::CatalogReason::ALL;
    let _ = agents_hub::CatalogReason::as_str;

    // Discovered -> DiscoveryView buckets
    let _ = |discovered: &agents_hub::discovery::Discovered| match discovered {
        agents_hub::discovery::Discovered::Verified(handle) => {
            let _: &agents_hub::RuntimeHandle = handle;
        }
        agents_hub::discovery::Discovered::NotInstalled
        | agents_hub::discovery::Discovered::ProbeFailed(_)
        | agents_hub::discovery::Discovered::UntrustedFile(_) => {}
        _ => {}
    };

    // Adaptation -> AdaptationView
    let _ = |adaptation: &agents_hub::Adaptation| {
        let _: &String = &adaptation.entry;
        let _: agents_hub::AdaptationStatus = adaptation.status;
        let _: agents_hub::AdaptationReason = adaptation.reason;
        let _: &Vec<agents_hub::SessionProfile> = &adaptation.supported_profiles;
        let _: &Vec<agents_hub::ProfileBindingAdaptation> = &adaptation.profile_bindings;
        let _: bool = adaptation.catalog_available;
        let _: &Option<agents_hub::CatalogSource> = &adaptation.catalog_source;
        let _: agents_hub::CatalogTier = adaptation.catalog_tier;
        let _: &Option<agents_hub::CatalogReason> = &adaptation.catalog_reason;
    };
    // `ProfileBindingAdaptation` is `#[non_exhaustive]` in the kernel crate, so
    // this destructuring must keep `..`; `profile_binding_projection_covers_every_kernel_field`
    // fails if the kernel adds a field that is not projected onto `ProfileBindingView`.
    let _ = |row: &agents_hub::ProfileBindingAdaptation| {
        let agents_hub::ProfileBindingAdaptation {
            binding,
            profile,
            status,
            reason,
            driver,
            support,
            supports_model_selection,
            supports_model_provider,
            supports_reasoning_effort,
            supports_service_tier,
            supports_multimodal,
            supports_steering,
            supports_sandbox_policy,
            supports_instructions,
            supports_persist_session,
            supports_max_turns,
            supports_session_env,
            supports_set_model,
            supports_interactive_approval,
            pure_reasoning_support,
            structured_shot_support,
            host_auth,
            ..
        } = row;
        let _: &String = binding;
        let _: &agents_hub::SessionProfile = profile;
        let _: &agents_hub::AdaptationStatus = status;
        let _: &agents_hub::AdaptationReason = reason;
        let _: &Option<agents_hub::DriverId> = driver;
        let _: &agents_hub::CapabilitySupportSet = support;
        let _: &bool = supports_model_selection;
        let _: &bool = supports_model_provider;
        let _: &bool = supports_reasoning_effort;
        let _: &bool = supports_service_tier;
        let _: &bool = supports_multimodal;
        let _: &bool = supports_steering;
        let _: &bool = supports_sandbox_policy;
        let _: &bool = supports_instructions;
        let _: &bool = supports_persist_session;
        let _: &bool = supports_max_turns;
        let _: &bool = supports_session_env;
        let _: &bool = supports_set_model;
        let _: &bool = supports_interactive_approval;
        let _: &agents_hub::PureReasoningSupport = pure_reasoning_support;
        let _: &agents_hub::StructuredShotSupport = structured_shot_support;
        let _: &agents_hub::HostAuthStatus = host_auth;
    };
    // Field type assertions for the projected view. Exhaustive field coverage is
    // enforced in-crate by `assert_profile_binding_view_exhaustive` in `src/views.rs`.
    let _ = |view: &agents_hub_nshm::ProfileBindingView| {
        let agents_hub_nshm::ProfileBindingView {
            binding,
            profile,
            status,
            reason,
            driver,
            capabilities,
            supports_model_selection,
            supports_model_provider,
            supports_reasoning_effort,
            supports_service_tier,
            supports_multimodal,
            supports_steering,
            supports_sandbox_policy,
            supports_instructions,
            supports_persist_session,
            supports_max_turns,
            supports_session_env,
            supports_set_model,
            supports_interactive_approval,
            support,
            pure_reasoning_support,
            structured_shot_support,
            host_auth,
            ..
        } = view;
        let _: &String = binding;
        let _: &agents_hub_nshm::SessionProfileView = profile;
        let _: &agents_hub_nshm::AdaptationStatus = status;
        let _: &agents_hub_nshm::AdaptationReason = reason;
        let _: &Option<agents_hub_nshm::DriverId> = driver;
        let _: &agents_hub_nshm::CapabilityView = capabilities;
        let _: &bool = supports_model_selection;
        let _: &bool = supports_model_provider;
        let _: &bool = supports_reasoning_effort;
        let _: &bool = supports_service_tier;
        let _: &Option<bool> = supports_multimodal;
        let _: &Option<bool> = supports_steering;
        let _: &Option<bool> = supports_sandbox_policy;
        let _: &Option<bool> = supports_instructions;
        let _: &Option<bool> = supports_persist_session;
        let _: &Option<bool> = supports_max_turns;
        let _: &Option<bool> = supports_session_env;
        let _: &Option<bool> = supports_set_model;
        let _: &Option<bool> = supports_interactive_approval;
        let _: &agents_hub_nshm::CapabilitySupportView = support;
        let _: &agents_hub_nshm::PureReasoningSupportView = pure_reasoning_support;
        let _: &agents_hub_nshm::StructuredShotSupportView = structured_shot_support;
        let _: &agents_hub_nshm::HostAuthStatus = host_auth;
    };
    let _ = |support: &agents_hub::StructuredShotSupport| {
        let _: agents_hub::CapabilitySupport = support.output_schema;
    };
    let _ = agents_hub::AdaptationStatus::ALL;
    let _ = agents_hub::AdaptationStatus::as_str;
    let _ = agents_hub::AdaptationReason::ALL;
    let _ = agents_hub::AdaptationReason::as_str;

    // Entry -> SpellingView and the adaptation metadata rows
    let _ = |entry: &agents_hub::manifest::Entry| {
        let _: &String = &entry.id;
        let _: &Option<String> = &entry.display_name;
        let _: &Option<String> = &entry.homepage;
        let _: &Option<String> = &entry.login_hint;
        let _: &Option<String> = &entry.install_hint;
        let _: &Option<String> = &entry.command;
        let _: &Vec<String> = &entry.aliases;
    };

    // Destination -> DestinationView
    let _ = |destination: &agents_hub::Destination| {
        let _: &String = &destination.provider;
        let _: &String = &destination.model_id;
        let _: &String = &destination.api;
        let _: &String = &destination.base_url;
    };

    // TurnFrame -> FrameView tagged arms and payloads
    let _ = |frame: agents_hub::TurnFrame| match frame {
        agents_hub::TurnFrame::Text { delta } => {
            let _: String = delta;
        }
        agents_hub::TurnFrame::Thought { delta } => {
            let _: String = delta;
        }
        agents_hub::TurnFrame::ToolCall { id, name, input } => {
            let _: (String, String, serde_json::Value) = (id, name, input);
        }
        agents_hub::TurnFrame::ToolCallUpdate { id, output, .. } => {
            let _: (String, String) = (id, output);
        }
        agents_hub::TurnFrame::Status { message } => {
            let _: String = message;
        }
        agents_hub::TurnFrame::Plan { text } => {
            let _: String = text;
        }
        agents_hub::TurnFrame::Usage { usage } => {
            let _: &agents_hub::UsageFrame = &usage;
            let _: agents_hub::Usage = usage.to_usage();
        }
        _ => {}
    };
    let _ = |frame: agents_hub_nshm::FrameView| match frame {
        agents_hub_nshm::FrameView::Plan { seq, text } => {
            let _: (u64, String) = (seq, text);
        }
        agents_hub_nshm::FrameView::Usage { seq, usage } => {
            let _: (u64, agents_hub_nshm::UsageView) = (seq, usage);
        }
        _ => {}
    };
    let table_variants: BTreeSet<&str> = PAIRS
        .iter()
        .filter(|pair| pair.kind == PairKind::TaggedUnion && pair.nshm == "FrameView")
        .flat_map(|pair| pair.variants.iter().map(|variant| variant.rust))
        .collect();
    let rust_variants: BTreeSet<&str> = [
        turn_frame_variant_name(&agents_hub::TurnFrame::Text {
            delta: String::new(),
        }),
        turn_frame_variant_name(&agents_hub::TurnFrame::Thought {
            delta: String::new(),
        }),
        turn_frame_variant_name(&agents_hub::TurnFrame::ToolCall {
            id: String::new(),
            name: String::new(),
            input: serde_json::Value::Null,
        }),
        turn_frame_variant_name(&agents_hub::TurnFrame::ToolCallUpdate {
            id: String::new(),
            output: String::new(),
            status: None,
            is_error: None,
            exit_code: None,
            diff: None,
        }),
        turn_frame_variant_name(&agents_hub::TurnFrame::Status {
            message: String::new(),
        }),
        turn_frame_variant_name(&agents_hub::TurnFrame::Plan {
            text: String::new(),
        }),
        turn_frame_variant_name(&agents_hub::TurnFrame::Usage {
            usage: agents_hub::Usage::new(0, 0).into(),
        }),
    ]
    .into_iter()
    .collect();
    assert_eq!(table_variants, rust_variants);

    // StopReason/TurnOutcome -> StopView/TurnOutcomeView
    let _ = |reason: agents_hub::StopReason| match reason {
        agents_hub::StopReason::EndTurn
        | agents_hub::StopReason::MaxTurns
        | agents_hub::StopReason::Cancelled => {}
        _ => {}
    };
    let _ = |outcome: &agents_hub::TurnOutcome| {
        let _: agents_hub::StopReason = outcome.stop;
    };

    // ReclaimProof -> ReclaimProofView
    let _ = |proof: &agents_hub::ReclaimProof| {
        let _: agents_hub::ReclaimReason = proof.reason;
        let _: agents_hub::LeaderExit = proof.leader_exit;
        let _: agents_hub::TreeExit = proof.tree_exit;
        let _: agents_hub::AbortObservation = proof.abort;
        let _: agents_hub::Cleanup = proof.cleanup;
        let _: agents_hub::ReclaimClass = proof.class();
    };
    let _ = |tree: agents_hub::TreeExit| match tree {
        agents_hub::TreeExit::Alive { survivors } => {
            let _: Vec<agents_hub::Survivor> = survivors;
        }
        agents_hub::TreeExit::Gone
        | agents_hub::TreeExit::ZombiesOnly
        | agents_hub::TreeExit::Unverified => {}
        _ => {}
    };
    let _ = |cleanup: agents_hub::Cleanup| match cleanup {
        agents_hub::Cleanup::Done { escalated_to_kill } => {
            let _: bool = escalated_to_kill;
        }
        agents_hub::Cleanup::Failed { .. } => {}
        _ => {}
    };

    // ModelSelection -> ModelSelectionView
    let _ = |selection: &agents_hub::ModelSelection| {
        let _: &Option<String> = &selection.provider;
        let _: &String = &selection.model_id;
        let _: &Option<String> = &selection.reasoning_effort;
        let _: &Option<String> = &selection.service_tier;
    };
    let _ = |view: &agents_hub_nshm::ModelSelectionView| {
        let _: &Option<String> = &view.provider;
        let _: &String = &view.model_id;
        let _: &Option<String> = &view.reasoning_effort;
        let _: &Option<String> = &view.service_tier;
    };

    // SessionOptions and StructuredShotTask fields backing ContractView / TurnRequestView
    let _ = |options: &agents_hub::SessionOptions| {
        let _: &agents_hub::SessionProfile = &options.profile;
        let _: &Option<String> = &options.binding;
        let _: &agents_hub::PermissionMode = &options.permission_mode;
        let _: &agents_hub::SandboxPolicy = &options.sandbox_policy;
        let _: &Option<String> = &options.instructions;
        let _: &Option<u32> = &options.max_turns;
        let _: &Vec<(String, String)> = &options.env;
        let _: &std::path::PathBuf = &options.cwd;
        let _: &Option<std::time::Duration> = &options.timeout;
        let _: &Option<agents_hub::ModelSelection> = &options.model;
        let _: &Option<String> = &options.resume;
        let _: &Vec<agents_hub::McpServer> = &options.mcp_servers;
    };
    let _ = |request: &agents_hub::TurnRequest| match request {
        agents_hub::TurnRequest::Multimodal { content } => {
            let _: &Vec<agents_hub::ContentBlock> = content;
        }
        agents_hub::TurnRequest::Agentic { prompt } => {
            let _: &String = prompt;
        }
        _ => {}
    };
    let _ = |block: &agents_hub::ContentBlock| match block {
        agents_hub::ContentBlock::Text { text } => {
            let _: &String = text;
        }
        agents_hub::ContentBlock::ImageBase64 { media_type, data } => {
            let _: (&String, &String) = (media_type, data);
        }
        agents_hub::ContentBlock::ImagePath { path } => {
            let _: &String = path;
        }
        agents_hub::ContentBlock::FileRef { path, mime_type } => {
            let _: (&String, &Option<String>) = (path, mime_type);
        }
        _ => {}
    };
    let _ = |task: &agents_hub::StructuredShotTask| {
        let _: &String = &task.prompt;
        let _: &serde_json::Value = &task.output_schema;
        let _: &Option<String> = &task.instructions;
    };

    // SessionProfile literals -> SessionProfileView and the string profile fields
    let _ = |profile: agents_hub::SessionProfile| match profile {
        agents_hub::SessionProfile::Agentic => "agentic",
        agents_hub::SessionProfile::PureReasoning => "pure_reasoning",
        agents_hub::SessionProfile::StructuredShot => "structured_shot",
        _ => "unknown",
    };
    assert_eq!(agents_hub::SessionProfile::Agentic.as_str(), "agentic");
    assert_eq!(
        agents_hub::SessionProfile::PureReasoning.as_str(),
        "pure_reasoning"
    );
    assert_eq!(
        agents_hub::SessionProfile::StructuredShot.as_str(),
        "structured_shot"
    );

    // AcpAgentSpec/ClientInfo -> AcpAgentSpecView/ClientInfoView
    let _ = |spec: &agents_hub::AcpAgentSpec| {
        let _: &String = &spec.id;
        let _: &String = &spec.program;
        let _: &Vec<String> = &spec.argv;
        let _: &Option<agents_hub::ClientInfo> = &spec.client_info;
    };
    let _ = |info: &agents_hub::ClientInfo| {
        let _: &String = &info.name;
        let _: &String = &info.version;
    };
    let _ = |view: &agents_hub_nshm::AcpAgentSpecView| {
        let _: &String = &view.id;
        let _: &String = &view.program;
        let _: &Option<Vec<String>> = &view.argv;
        let _: &Option<agents_hub_nshm::ClientInfoView> = &view.client_info;
    };
    let _ = |view: &agents_hub_nshm::ClientInfoView| {
        let _: &String = &view.name;
        let _: &String = &view.version;
    };
    let _: fn(agents_hub_nshm::AcpAgentSpecView) -> agents_hub::AcpAgentSpec =
        agents_hub::AcpAgentSpec::from;
    let _: fn(agents_hub_nshm::ClientInfoView) -> agents_hub::ClientInfo =
        agents_hub::ClientInfo::from;

    // NSHM input views -> their generated declarations
    let _ = |view: &agents_hub_nshm::ContractView| {
        let _: &agents_hub_nshm::SessionProfileView = &view.profile;
        let _: &Option<String> = &view.binding;
        let _: &Option<agents_hub_nshm::PermissionMode> = &view.permission_mode;
        let _: &Option<String> = &view.cwd;
        let _: &Option<u64> = &view.timeout_ms;
        let _: &Option<u64> = &view.approval_timeout_ms;
        let _: &Option<agents_hub_nshm::ModelSelectionView> = &view.model;
        let _: &Option<String> = &view.reasoning_effort;
        let _: &Option<String> = &view.resume;
        let _: &Option<bool> = &view.persist_session;
        let _: &Option<Vec<agents_hub_nshm::McpServerView>> = &view.mcp_servers;
        let _: &Option<agents_hub_nshm::SandboxPolicyView> = &view.sandbox_policy;
        let _: &Option<String> = &view.instructions;
        let _: &Option<u32> = &view.max_turns;
        let _: &Option<Vec<agents_hub_nshm::EnvVarView>> = &view.env;
    };
    let _: fn(agents_hub_nshm::SandboxPolicyView) -> agents_hub::SandboxPolicy =
        agents_hub::SandboxPolicy::from;
    let _: fn(agents_hub_nshm::ContentBlockView) -> agents_hub::ContentBlock =
        agents_hub::ContentBlock::from;
    let _ = |var: &agents_hub_nshm::EnvVarView| {
        let _: &String = &var.key;
        let _: &String = &var.value;
    };
    // McpServer/McpTransport -> McpServerView tagged union
    let _ = |server: &agents_hub::McpServer| {
        let _: &String = &server.name;
        let _: &agents_hub::McpTransport = &server.transport;
    };
    let _ = |transport: &agents_hub::McpTransport| match transport {
        agents_hub::McpTransport::Stdio {
            command,
            args,
            env_keys,
        } => {
            let _: &String = command;
            let _: &Vec<String> = args;
            let _: &Vec<String> = env_keys;
        }
        agents_hub::McpTransport::Http {
            url,
            header_env_keys,
        }
        | agents_hub::McpTransport::Sse {
            url,
            header_env_keys,
        } => {
            let _: (&String, &Vec<String>) = (url, header_env_keys);
        }
        _ => {}
    };
    let _ = |view: &agents_hub_nshm::McpServerView| match view {
        agents_hub_nshm::McpServerView::Stdio {
            name,
            program,
            args,
            env_keys,
        } => {
            let _: (&String, &String, &Vec<String>, &Vec<String>) = (name, program, args, env_keys);
        }
        agents_hub_nshm::McpServerView::Http {
            name,
            url,
            header_env_keys,
        }
        | agents_hub_nshm::McpServerView::Sse {
            name,
            url,
            header_env_keys,
        } => {
            let _: (&String, &String, &Vec<String>) = (name, url, header_env_keys);
        }
        _ => {}
    };
    let _: fn(agents_hub_nshm::McpServerView) -> agents_hub::McpServer =
        agents_hub::McpServer::from;
    let _ = |view: &agents_hub_nshm::TurnRequestView| {
        let _: &Option<agents_hub_nshm::SessionProfileView> = &view.profile;
        let _: &Option<agents_hub_nshm::DestinationView> = &view.consent;
        let _: &String = &view.prompt;
        let _: &Option<serde_json::Value> = &view.output_schema;
        let _: &Option<String> = &view.instructions;
        let _: &Vec<agents_hub_nshm::ContentBlockView> = &view.attachments;
        let _: &Option<agents_hub_nshm::AbortSignal> = &view.signal;
    };
    let _ = |block: &agents_hub_nshm::ContentBlockView| match block {
        agents_hub_nshm::ContentBlockView::Text { text } => {
            let _: &String = text;
        }
        agents_hub_nshm::ContentBlockView::ImageBase64 { media_type, data } => {
            let _: (&String, &String) = (media_type, data);
        }
        agents_hub_nshm::ContentBlockView::ImagePath { path } => {
            let _: &String = path;
        }
        agents_hub_nshm::ContentBlockView::FileRef { path, mime_type } => {
            let _: (&String, &Option<String>) = (path, mime_type);
        }
        _ => {}
    };
    let _ = |view: &agents_hub_nshm::OpenOptions| {
        let _: &Option<String> = &view.cwd;
    };
    let _ = |options: &agents_hub::DiscoveryOptions| {
        let _: bool = options.login_shell;
        let _: &Vec<std::path::PathBuf> = &options.extra_dirs;
    };
    let _ = |view: &agents_hub_nshm::DiscoveryOptionsView| {
        let _: bool = view.login_shell;
        let _: &Vec<String> = &view.extra_dirs;
    };

    // FailureStage/RuntimeStatus literals and the joined discovery/doctor rows
    let _ = agents_hub::FailureStage::ALL;
    let _ = agents_hub::FailureStage::as_str;
    let _ = |status: agents_hub::RuntimeStatus| match status {
        agents_hub::RuntimeStatus::Verified
        | agents_hub::RuntimeStatus::NotInstalled
        | agents_hub::RuntimeStatus::ProbeFailed
        | agents_hub::RuntimeStatus::Untrusted => {}
        _ => {}
    };
    let _ = |summary: &agents_hub::RuntimeSummary| {
        let _: &String = &summary.entry;
        let _: &Option<String> = &summary.display_name;
        let _: &Option<String> = &summary.homepage;
        let _: &Option<String> = &summary.login_hint;
        let _: &Option<String> = &summary.install_hint;
        let _: agents_hub::RuntimeStatus = summary.status;
        let _: &Option<agents_hub::RuntimeHandle> = &summary.runtime;
        let _: &Option<agents_hub::TrustFailureReason> = &summary.trust_failure_reason;
        let _: &agents_hub::Adaptation = &summary.adaptation;
        let _: &Vec<agents_hub::ProfileBindingAdaptation> = &summary.profile_bindings;
        let _: agents_hub::HostAuthStatus = summary.host_auth;
        let _: agents_hub::CatalogTier = summary.catalog_tier;
    };
    let _ = |options: &agents_hub::DoctorOptions| {
        let _: &agents_hub::DiscoveryOptions = &options.discovery;
        let _: bool = options.probe;
        let _: &Option<String> = &options.entry;
    };
    let _ = |entry: &agents_hub::DoctorEntry| {
        let _: &String = &entry.entry;
        let _: &Option<String> = &entry.display_name;
        let _: &Option<String> = &entry.homepage;
        let _: &Option<String> = &entry.login_hint;
        let _: &Option<String> = &entry.install_hint;
        let _: agents_hub::RuntimeStatus = entry.status;
        let _: &Option<agents_hub::RuntimeHandle> = &entry.runtime;
        let _: &Option<agents_hub::TrustFailureReason> = &entry.trust_failure_reason;
        let _: &Option<String> = &entry.fix_hint;
        let _: &agents_hub::Adaptation = &entry.adaptation;
        let _: &Vec<agents_hub::ProfileBindingAdaptation> = &entry.profile_bindings;
        let _: agents_hub::HostAuthStatus = entry.host_auth;
        let _: agents_hub::CatalogTier = entry.catalog_tier;
        let _: &Option<agents_hub::SessionProfile> = &entry.probe_profile;
        let _: &Option<u64> = &entry.probe_latency_ms;
        let _: &Option<agents_hub::HostAuthStatus> = &entry.probe_host_auth;
        let _: &Option<agents_hub::FailureStage> = &entry.probe_failure_stage;
        let _: &Option<agents_hub::Refusal> = &entry.probe_refusal;
    };
    let _ = |report: &agents_hub::DoctorReport| {
        let _: &Vec<agents_hub::DoctorEntry> = &report.entries;
    };
    let _: fn(&serde_json::Value) -> Result<(), agents_hub::Refused> =
        agents_hub::validate_portable_output_schema;
    let _ = std::any::type_name::<agents_hub_nshm::RuntimeSummaryView>();
    let _ = std::any::type_name::<agents_hub_nshm::DoctorOptionsView>();
    let _ = std::any::type_name::<agents_hub_nshm::DoctorReportView>();
    let _ = std::any::type_name::<agents_hub_nshm::DoctorEntryView>();
    let _ = std::any::type_name::<agents_hub_nshm::RuntimeStatus>();
    let _: fn(agents_hub_nshm::DoctorOptionsView) -> agents_hub::DoctorOptions =
        agents_hub::DoctorOptions::from;
    let _: fn(agents_hub::RuntimeSummary) -> agents_hub_nshm::RuntimeSummaryView =
        agents_hub_nshm::RuntimeSummaryView::from;
    let _: fn(agents_hub::DoctorEntry) -> agents_hub_nshm::DoctorEntryView =
        agents_hub_nshm::DoctorEntryView::from;
    let _: fn(agents_hub::DoctorReport) -> agents_hub_nshm::DoctorReportView =
        agents_hub_nshm::DoctorReportView::from;

    // AgentsHub::cwd -> OpenOptions.cwd; capability/refusal constant pairs
    let _: fn(&agents_hub::AgentsHub) -> &std::path::Path = agents_hub::AgentsHub::cwd;
    let _ = agents_hub::Refusal::ALL;
    let _ = agents_hub::Refusal::as_str;
    let _ = agents_hub::Capabilities::NAMES;
}

#[test]
fn refusal_and_adaptation_literals_match_core() {
    let nshm = nshm_surface();
    let refusal_literals: Vec<String> = agents_hub::Refusal::ALL
        .iter()
        .map(|refusal| refusal.as_str().to_owned())
        .filter(|literal| !NSHM_DEFERRED_REFUSAL_CODES.contains(&literal.as_str()))
        .collect();
    match nshm.unions.get("RefusalCode") {
        Some(UnionDecl::Strings(members)) => assert_eq!(
            members, &refusal_literals,
            "RefusalCode declaration drifted from Refusal::ALL"
        ),
        other => panic!("RefusalCode declaration missing or wrong shape: {other:?}"),
    }
    let rust_variants: Vec<String> = agents_hub::Refusal::ALL
        .iter()
        .map(|refusal| format!("{refusal:?}"))
        .collect();
    let table_variants: Vec<String> = REFUSAL_MEMBERS
        .iter()
        .map(|member| member.rust.to_owned())
        .collect();
    assert_eq!(
        table_variants, rust_variants,
        "REFUSAL_MEMBERS drifted from Refusal::ALL"
    );
    let declarations = SetDescription::of(&agents_hub_nshm::registry())
        .expect("agents-hub registry")
        .declarations;
    for literal in [
        "detection_only",
        "model_server",
        "no_headless_transport",
        "partial",
        "js_permission_callbacks_unsupported",
    ] {
        assert!(
            !declarations.contains(literal),
            "removed adaptation literal {literal} remains in declarations"
        );
    }
    use nsh_core::element::PropEnum;
    for status in agents_hub::AdaptationStatus::ALL {
        let view: agents_hub_nshm::AdaptationView = agents_hub::Adaptation::new(
            "test".to_owned(),
            *status,
            agents_hub::AdaptationReason::None,
            Vec::new(),
            Vec::new(),
            false,
            None,
        )
        .into();
        assert_eq!(view.status.js_name(), status.as_str());
    }
    for reason in agents_hub::AdaptationReason::ALL {
        let view: agents_hub_nshm::AdaptationView = agents_hub::Adaptation::new(
            "test".to_owned(),
            agents_hub::AdaptationStatus::Ready,
            *reason,
            Vec::new(),
            Vec::new(),
            false,
            None,
        )
        .into();
        assert_eq!(view.reason.js_name(), reason.as_str());
    }
}

#[test]
fn profile_binding_projection_covers_every_kernel_field() {
    let adaptation = agents_hub::ProfileBindingAdaptation::new(
        "binding".to_owned(),
        agents_hub::SessionProfile::Agentic,
        agents_hub::AdaptationStatus::Ready,
        agents_hub::AdaptationReason::None,
        None,
        agents_hub::CapabilitySupportSet::all(agents_hub::CapabilitySupport::Unobserved),
        true,
        false,
        true,
        false,
        true,
        false,
        agents_hub::PureReasoningSupport::all(agents_hub::CapabilitySupport::Unobserved),
        agents_hub::StructuredShotSupport::all(agents_hub::CapabilitySupport::Unobserved),
        agents_hub::HostAuthStatus::Unobserved,
    )
    .with_supports_sandbox_policy(true)
    .with_supports_max_turns(true)
    .with_supports_set_model(true);
    let view = agents_hub_nshm::ProfileBindingView::from(adaptation.clone());
    assert_eq!(view.supports_multimodal, Some(true));
    assert_eq!(view.supports_steering, Some(false));
    assert_eq!(view.supports_sandbox_policy, Some(true));
    assert_eq!(view.supports_instructions, Some(false));
    assert_eq!(view.supports_max_turns, Some(true));
    assert_eq!(view.supports_session_env, Some(false));
    assert_eq!(view.supports_set_model, Some(true));
    assert_eq!(view.supports_interactive_approval, Some(false));
    assert_eq!(
        debug_struct_fields(&adaptation),
        [
            "binding",
            "driver",
            "host_auth",
            "profile",
            "pure_reasoning_support",
            "reason",
            "status",
            "structured_shot_support",
            "support",
            "supports_instructions",
            "supports_interactive_approval",
            "supports_max_turns",
            "supports_model_provider",
            "supports_model_selection",
            "supports_multimodal",
            "supports_persist_session",
            "supports_reasoning_effort",
            "supports_sandbox_policy",
            "supports_service_tier",
            "supports_session_env",
            "supports_set_model",
            "supports_steering",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>(),
        "ProfileBindingAdaptation fields drifted; project each new field onto ProfileBindingView and PAIRS"
    );
}

#[test]
fn capability_support_literals_match_core() {
    let rust_literals: Vec<&str> = agents_hub::CapabilitySupport::ALL
        .iter()
        .map(|level| level.as_str())
        .collect();
    let table_literals: Vec<&str> = CAPABILITY_SUPPORT_MEMBERS
        .iter()
        .map(|member| member.nshm)
        .collect();
    assert_eq!(table_literals, rust_literals);
}

#[test]
fn catalog_discovery_literals_match_core() {
    for (table, rust) in [
        (
            PROVIDER_KIND_MEMBERS
                .iter()
                .map(|member| member.nshm)
                .collect::<Vec<_>>(),
            agents_hub::ProviderKind::ALL
                .iter()
                .map(agents_hub::ProviderKind::as_str)
                .collect::<Vec<_>>(),
        ),
        (
            CATALOG_TIER_MEMBERS
                .iter()
                .map(|member| member.nshm)
                .collect::<Vec<_>>(),
            agents_hub::CatalogTier::ALL
                .iter()
                .map(agents_hub::CatalogTier::as_str)
                .collect::<Vec<_>>(),
        ),
        (
            CATALOG_REASON_MEMBERS
                .iter()
                .map(|member| member.nshm)
                .collect::<Vec<_>>(),
            agents_hub::CatalogReason::ALL
                .iter()
                .map(agents_hub::CatalogReason::as_str)
                .collect::<Vec<_>>(),
        ),
    ] {
        assert_eq!(table, rust);
    }
}

const NSHM_ONLY_PROFILES: &[&str] = &[];

#[test]
fn session_profile_literals_match_nshm_contract() {
    let session_source = include_str!("../src/views.rs");
    for profile in [
        agents_hub::SessionProfile::Agentic,
        agents_hub::SessionProfile::PureReasoning,
        agents_hub::SessionProfile::StructuredShot,
    ] {
        let literal = format!("\"{}\"", profile.as_str());
        assert!(
            session_source.contains(&literal),
            "NSHM session source lacks profile literal {literal}"
        );
    }
    let lib_source = include_str!("../src/lib.rs");
    for literal in NSHM_ONLY_PROFILES {
        let quoted = format!("\"{literal}\"");
        assert!(
            lib_source.contains(&quoted),
            "NSHM source lacks NSHM-only profile literal {quoted}"
        );
    }
    #[cfg(feature = "codex")]
    {
        use agents_hub::Driver as _;
        let driver = agents_hub::CodexDriver;
        assert!(driver.structured_shot_support().is_supported());
        assert!(driver.supports_model_selection());
        assert_eq!(
            agents_hub::SessionProfile::StructuredShot.as_str(),
            "structured_shot"
        );
    }
}

#[test]
fn spelling_view_pairs_with_entry() {
    let pair = PAIRS
        .iter()
        .find(|pair| pair.nshm == "SpellingView")
        .expect("SpellingView pair");
    assert_eq!(pair.rust, "Entry");
    assert!(
        pair.fields
            .iter()
            .any(|field| field.rust == "id" && field.nshm == "entry: string")
    );
    assert!(
        pair.fields
            .iter()
            .any(|field| { field.rust == "command/aliases" && field.nshm == "spelling: string" })
    );
}

#[test]
fn diff_rejects_an_unanchored_rust_field_label() {
    const BOGUS: &[FieldPair] = &[FieldPair {
        rust: "nonexistent",
        nshm: "resume?: boolean",
        derived: field!(agents_hub::Capabilities, resume, "resume?: boolean").derived,
    }];
    let bogus = Pair::dto("Capabilities", "CapabilityView", BOGUS);
    let expected = Gap::UnanchoredRustLabel(
        "CapabilityView".to_owned(),
        "nonexistent".to_owned(),
        "resume".to_owned(),
    );
    assert_eq!(field_label_gaps(&bogus), vec![expected.clone()]);
    let gaps = diff(
        &rust_surface(),
        &nshm_surface(),
        &[bogus],
        RUST_ONLY,
        NSHM_ONLY,
    );
    assert!(gaps.contains(&expected), "unexpected gaps: {gaps:#?}");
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
        .remove("handle");
    let gaps = diff(&rust_surface(), &surface, PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(gaps.len(), 1, "unexpected gaps: {gaps:#?}");
    match &gaps[0] {
        Gap::NshmFieldMismatch(_, _, field) => assert_eq!(field, "handle"),
        other => panic!("expected NshmFieldMismatch naming handle, got {other:?}"),
    }
}

#[test]
fn diff_reports_an_extra_nshm_field() {
    let mut surface = nshm_surface();
    surface
        .interfaces
        .get_mut("RuntimeView")
        .expect("RuntimeView declaration")
        .insert("extra".to_owned(), "extra: string".to_owned());
    let gaps = diff(&rust_surface(), &surface, PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(
        gaps,
        vec![Gap::NshmFieldMismatch(
            "RuntimeHandle".to_owned(),
            "RuntimeView".to_owned(),
            "extra".to_owned()
        )]
    );
}

#[test]
fn diff_reports_a_changed_nshm_field_type() {
    let mut surface = nshm_surface();
    surface
        .interfaces
        .get_mut("RuntimeView")
        .expect("RuntimeView declaration")
        .insert("handle".to_owned(), "handle?: number".to_owned());
    let gaps = diff(&rust_surface(), &surface, PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(
        gaps,
        vec![Gap::NshmFieldMismatch(
            "RuntimeHandle".to_owned(),
            "RuntimeView".to_owned(),
            "handle".to_owned()
        )]
    );

    let mut optionality = nshm_surface();
    optionality
        .interfaces
        .get_mut("RuntimeView")
        .expect("RuntimeView declaration")
        .insert("handle".to_owned(), "handle?: string".to_owned());
    let gaps = diff(&rust_surface(), &optionality, PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(
        gaps,
        vec![Gap::NshmFieldMismatch(
            "RuntimeHandle".to_owned(),
            "RuntimeView".to_owned(),
            "handle".to_owned()
        )]
    );
}

#[test]
fn diff_reports_an_omitted_event_payload() {
    let mut surface = nshm_surface();
    let Some(UnionDecl::Tagged(arms)) = surface.unions.get_mut("FrameView") else {
        panic!("FrameView must be a tagged union");
    };
    arms.get_mut("text").expect("text arm").remove("delta");
    let gaps = diff(&rust_surface(), &surface, PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(
        gaps,
        vec![Gap::NshmFieldMismatch(
            "TurnFrame".to_owned(),
            "FrameView".to_owned(),
            "text.delta".to_owned()
        )]
    );
}

#[test]
fn diff_reports_an_omitted_plan_text() {
    let mut surface = nshm_surface();
    let Some(UnionDecl::Tagged(arms)) = surface.unions.get_mut("FrameView") else {
        panic!("FrameView must be a tagged union");
    };
    arms.get_mut("plan").expect("plan arm").remove("text");
    let gaps = diff(&rust_surface(), &surface, PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(
        gaps,
        vec![Gap::NshmFieldMismatch(
            "TurnFrame".to_owned(),
            "FrameView".to_owned(),
            "plan.text".to_owned()
        )]
    );
}

#[test]
fn diff_reports_an_unclassified_rust_export() {
    let mut exports = rust_surface();
    exports.insert("Bogus".to_owned());
    let gaps = diff(&exports, &nshm_surface(), PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(gaps, vec![Gap::UnclassifiedRustExport("Bogus".to_owned())]);
}

#[test]
fn diff_reports_an_undocumented_nshm_surface() {
    let mut surface = nshm_surface();
    surface.interfaces.insert(
        "Sneaky".to_owned(),
        BTreeMap::from([("field".to_owned(), "field: string".to_owned())]),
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

#[test]
fn diff_reports_a_second_impl_block_method() {
    let hub_source = format!(
        "{}\nimpl AgentsHub {{\n    pub fn undocumented_second_block(&self) {{}}\n}}\n",
        include_str!("../../agents-hub/src/hub.rs")
    );
    let rust = rust_surface_from_sources(
        include_str!("../../agents-hub/src/lib.rs"),
        &hub_source,
        include_str!("../../agents-hub/src/ergonomics.rs"),
        include_str!("../../agents-hub/src/contracts.rs"),
    )
    .expect("augmented rust surface");
    assert!(rust.contains("AgentsHub::undocumented_second_block"));
    let gaps = diff(&rust, &nshm_surface(), PAIRS, RUST_ONLY, NSHM_ONLY);
    assert_eq!(
        gaps,
        vec![Gap::UnclassifiedRustExport(
            "AgentsHub::undocumented_second_block".to_owned()
        )]
    );
}

#[test]
fn driver_id_spellings_are_snake_case() {
    for (driver, expected) in [
        (agents_hub::DriverId::Acp, "acp"),
        (agents_hub::DriverId::Claude, "claude"),
        (agents_hub::DriverId::Codex, "codex"),
        (agents_hub::DriverId::Dsh, "dsh"),
        (agents_hub::DriverId::OmpRpc, "omp_rpc"),
        (
            agents_hub::DriverId::OmpStructuredShot,
            "omp_structured_shot",
        ),
        (agents_hub::DriverId::PiRpc, "pi_rpc"),
    ] {
        let value = serde_json::to_value(driver).expect("driver id json");
        assert_eq!(value.as_str(), Some(expected));
    }
}

#[test]
fn scanner_fails_when_required_block_is_absent() {
    assert!(
        scan_impl_methods("pub struct Empty;", "impl AgentsHub {", "AgentsHub::", true).is_err()
    );
    assert!(
        scan_impl_methods(
            "pub trait Other {}",
            "pub trait Session: Send + Sync {",
            "Session::",
            false
        )
        .is_err()
    );
    assert!(
        rust_surface_from_sources(
            include_str!("../../agents-hub/src/lib.rs"),
            "impl Other {}",
            include_str!("../../agents-hub/src/ergonomics.rs"),
            include_str!("../../agents-hub/src/contracts.rs"),
        )
        .is_err()
    );
}
