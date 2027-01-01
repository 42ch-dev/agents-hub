//! Presentation metadata and brand icons for the built-in harness catalog.
//!
//! The tables are parsed once from the embedded manifests and SVG assets. Brand
//! payloads are only reachable through this module and the `harnesses` CLI
//! subcommand; discovery and doctor serialization stay unchanged.

use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

use serde::{Deserialize, Serialize};

const HARNESSES_JSON: &str = include_str!("../../harnesses.json");
const PROVENANCE_JSON: &str = include_str!("../../assets/harnesses/provenance.json");
const DEFAULT_VIEW_BOX: &str = "0 0 24 24";
const DATA_URI_PREFIX: &str = "data:image/svg+xml;utf8,";

/// Whether a harness icon comes from a bundled asset or a monogram fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HarnessIconKind {
    /// Bundled official SVG asset.
    Official,
    /// Deterministic initials fallback.
    Fallback,
}

impl HarnessIconKind {
    /// Canonical lowercase label used in JSON and CLI tables.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::Fallback => "fallback",
        }
    }
}

/// SVG fill rule for one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum IconFillRule {
    /// Non-zero winding fill rule (`nonzero`).
    #[serde(rename = "nonzero")]
    NonZero,
    /// Even-odd fill rule (`evenodd`).
    #[serde(rename = "evenodd")]
    EvenOdd,
}

impl IconFillRule {
    /// Canonical lowercase label used in SVG and JSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NonZero => "nonzero",
            Self::EvenOdd => "evenodd",
        }
    }
}

/// One SVG path element extracted from a harness icon asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct IconPath {
    /// Path geometry `d` attribute.
    pub d: String,
    /// Effective fill rule after inheriting from the root `<svg>` element.
    pub fill_rule: IconFillRule,
    /// Whether a stroke is requested on the path.
    pub stroke: bool,
    /// Effective stroke width in viewBox units, if declared.
    pub stroke_width: Option<f32>,
}

/// Light and dark accent colors for a harness brand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AccentColor {
    /// Accent color for light backgrounds.
    pub light: String,
    /// Accent color for dark backgrounds.
    pub dark: String,
}

/// Parsed icon for a harness, either an official SVG asset or a fallback.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HarnessIcon {
    /// Asset or fallback origin.
    pub kind: HarnessIconKind,
    /// SVG viewBox coordinate space, e.g. `0 0 24 24`.
    pub view_box: String,
    /// Parsed path elements; empty for monogram fallbacks.
    pub paths: Vec<IconPath>,
    /// Exact SVG asset text for official icons; empty for fallbacks.
    pub svg: String,
    /// One- or two-character monogram for fallback icons.
    pub initials: Option<String>,
}

impl HarnessIcon {
    /// Returns the icon as a percent-encoded SVG data URI.
    ///
    /// Every byte outside the RFC 3986 unreserved set is encoded, so the
    /// result is safe for HTML attributes and CSS `url(...)` values.
    pub fn data_uri(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut out = String::with_capacity(DATA_URI_PREFIX.len() + self.svg.len() * 2);
        out.push_str(DATA_URI_PREFIX);
        for &byte in self.svg.as_bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                out.push(char::from(byte));
            } else {
                out.push('%');
                out.push(char::from(HEX[usize::from(byte >> 4)]));
                out.push(char::from(HEX[usize::from(byte & 0x0f)]));
            }
        }
        out
    }
}

/// Static presentation metadata for one harness entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HarnessPresentation {
    /// Canonical manifest id.
    pub id: String,
    /// Human display name.
    pub display_name: String,
    /// Short brand name.
    pub short_name: String,
    /// Vendor or maintainer label.
    pub vendor: String,
    /// Manifest aliases.
    pub aliases: Vec<String>,
    /// Documentation homepage.
    pub homepage: String,
    /// Optional sign-in hint.
    pub login_hint: Option<String>,
    /// Optional installation hint.
    pub install_hint: Option<String>,
    /// Transport kinds declared across bindings, in manifest order.
    pub transports: Vec<String>,
    /// Profiles declared across bindings, in manifest order.
    pub profiles: Vec<String>,
    /// Light and dark accent colors.
    pub accent_color: AccentColor,
    /// Official or fallback icon kind.
    pub icon_kind: HarnessIconKind,
    /// Whether a bundled official icon asset exists.
    pub has_official_icon: bool,
}

enum IconSource {
    Official(&'static str),
    Fallback(String),
}

struct HarnessRecord {
    presentation: HarnessPresentation,
    source: IconSource,
    icon: OnceLock<HarnessIcon>,
}

impl HarnessRecord {
    fn icon(&self) -> &HarnessIcon {
        self.icon.get_or_init(|| match &self.source {
            IconSource::Official(svg) => parse_svg(svg, None),
            IconSource::Fallback(initials) => HarnessIcon {
                kind: HarnessIconKind::Fallback,
                view_box: DEFAULT_VIEW_BOX.to_owned(),
                paths: Vec::new(),
                svg: String::new(),
                initials: Some(initials.clone()),
            },
        })
    }
}

struct BrandTable {
    records: Vec<HarnessRecord>,
    index: HashMap<String, usize>,
}

#[derive(Deserialize)]
struct ManifestFile {
    entries: Vec<ManifestEntry>,
}

#[derive(Deserialize)]
struct ManifestEntry {
    id: String,
    display_name: String,
    homepage: String,
    #[serde(default)]
    login_hint: Option<String>,
    #[serde(default)]
    install_hint: Option<String>,
    command: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    bindings: Vec<ManifestBinding>,
}

#[derive(Deserialize)]
struct ManifestBinding {
    #[serde(default)]
    profiles: Vec<String>,
    transport: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct ProvenanceFile {
    entries: Vec<ProvenanceEntry>,
}

#[derive(Deserialize)]
struct ProvenanceEntry {
    id: String,
    kind: HarnessIconKind,
    short_name: String,
    vendor: String,
    accent_light: String,
    accent_dark: String,
    #[serde(default)]
    initials: Option<String>,
}

static TABLE: LazyLock<BrandTable> = LazyLock::new(build_table);

fn build_table() -> BrandTable {
    let manifest: ManifestFile =
        serde_json::from_str(HARNESSES_JSON).expect("embedded harnesses.json parses");
    let provenance: ProvenanceFile =
        serde_json::from_str(PROVENANCE_JSON).expect("embedded provenance.json parses");
    let provenance_by_id: HashMap<&str, &ProvenanceEntry> = provenance
        .entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect();

    let mut records = Vec::with_capacity(manifest.entries.len());
    let mut index = HashMap::new();
    for entry in &manifest.entries {
        let meta = provenance_by_id
            .get(entry.id.as_str())
            .unwrap_or_else(|| panic!("provenance entry missing for harness {}", entry.id));

        let mut transports = Vec::new();
        let mut profiles = Vec::new();
        for binding in &entry.bindings {
            for kind in binding.transport.keys() {
                push_unique(&mut transports, kind.clone());
            }
            for profile in &binding.profiles {
                push_unique(&mut profiles, profile.clone());
            }
        }

        let source = match meta.kind {
            HarnessIconKind::Official => {
                let svg = official_svg(&entry.id).unwrap_or_else(|| {
                    panic!("official svg asset missing for harness {}", entry.id)
                });
                IconSource::Official(svg)
            }
            HarnessIconKind::Fallback => IconSource::Fallback(
                meta.initials
                    .clone()
                    .unwrap_or_else(|| monogram_initials(Some(&entry.display_name), &entry.id)),
            ),
        };

        let presentation = HarnessPresentation {
            id: entry.id.clone(),
            display_name: entry.display_name.clone(),
            short_name: meta.short_name.clone(),
            vendor: meta.vendor.clone(),
            aliases: entry.aliases.clone(),
            homepage: entry.homepage.clone(),
            login_hint: entry.login_hint.clone(),
            install_hint: entry.install_hint.clone(),
            transports,
            profiles,
            accent_color: AccentColor {
                light: meta.accent_light.clone(),
                dark: meta.accent_dark.clone(),
            },
            icon_kind: meta.kind,
            has_official_icon: meta.kind == HarnessIconKind::Official,
        };

        let position = records.len();
        for key in std::iter::once(&entry.id)
            .chain(std::iter::once(&entry.command))
            .chain(entry.aliases.iter())
        {
            index.insert(key.to_ascii_lowercase(), position);
        }
        records.push(HarnessRecord {
            presentation,
            source,
            icon: OnceLock::new(),
        });
    }

    BrandTable { records, index }
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

fn official_svg(id: &str) -> Option<&'static str> {
    Some(match id {
        "agy" => include_str!("../../assets/harnesses/agy.svg"),
        "amp" => include_str!("../../assets/harnesses/amp.svg"),
        "claude" => include_str!("../../assets/harnesses/claude.svg"),
        "codebuddy" => include_str!("../../assets/harnesses/codebuddy.svg"),
        "codex" => include_str!("../../assets/harnesses/codex.svg"),
        "command-code" => include_str!("../../assets/harnesses/command-code.svg"),
        "copilot" => include_str!("../../assets/harnesses/copilot.svg"),
        "cursor-agent" => include_str!("../../assets/harnesses/cursor-agent.svg"),
        "devin" => include_str!("../../assets/harnesses/devin.svg"),
        "dsh" => include_str!("../../assets/harnesses/dsh.svg"),
        "gemini" => include_str!("../../assets/harnesses/gemini.svg"),
        "goose" => include_str!("../../assets/harnesses/goose.svg"),
        "grok" => include_str!("../../assets/harnesses/grok.svg"),
        "hermes" => include_str!("../../assets/harnesses/hermes.svg"),
        "kilo" => include_str!("../../assets/harnesses/kilo.svg"),
        "kimi" => include_str!("../../assets/harnesses/kimi.svg"),
        "kiro-cli" => include_str!("../../assets/harnesses/kiro-cli.svg"),
        "mastracode" => include_str!("../../assets/harnesses/mastracode.svg"),
        "muse" => include_str!("../../assets/harnesses/muse.svg"),
        "omp" => include_str!("../../assets/harnesses/omp.svg"),
        "opencode" => include_str!("../../assets/harnesses/opencode.svg"),
        "pi" => include_str!("../../assets/harnesses/pi.svg"),
        "qodercli" => include_str!("../../assets/harnesses/qodercli.svg"),
        "qwen" => include_str!("../../assets/harnesses/qwen.svg"),
        "vibe-acp" => include_str!("../../assets/harnesses/vibe-acp.svg"),
        _ => return None,
    })
}

fn parse_svg(svg: &str, initials: Option<String>) -> HarnessIcon {
    let root_tag = tag_slice(svg, "<svg").unwrap_or("");
    let root_attrs = parse_attributes(root_tag);
    let root_fill_rule = attribute(&root_attrs, "fill-rule").and_then(parse_fill_rule);
    let root_stroke = parse_stroke(attribute(&root_attrs, "stroke"));
    let root_stroke_width = attribute(&root_attrs, "stroke-width").and_then(parse_f32);
    let view_box = attribute(&root_attrs, "viewBox")
        .unwrap_or(DEFAULT_VIEW_BOX)
        .to_owned();

    let mut paths = Vec::new();
    let mut cursor = 0;
    while let Some(relative) = svg[cursor..].find("<path") {
        let start = cursor + relative;
        let Some(relative_end) = svg[start..].find('>') else {
            break;
        };
        let end = start + relative_end;
        let attrs = parse_attributes(&svg[start..=end]);
        let fill_rule = attribute(&attrs, "fill-rule")
            .and_then(parse_fill_rule)
            .or(root_fill_rule)
            .unwrap_or(IconFillRule::NonZero);
        let stroke = parse_stroke(attribute(&attrs, "stroke"))
            .or(root_stroke)
            .unwrap_or(false);
        let stroke_width = attribute(&attrs, "stroke-width")
            .and_then(parse_f32)
            .or(root_stroke_width);
        paths.push(IconPath {
            d: attribute(&attrs, "d").unwrap_or("").to_owned(),
            fill_rule,
            stroke,
            stroke_width,
        });
        cursor = end + 1;
    }

    HarnessIcon {
        kind: HarnessIconKind::Official,
        view_box,
        paths,
        svg: svg.to_owned(),
        initials,
    }
}

fn tag_slice<'a>(svg: &'a str, open: &str) -> Option<&'a str> {
    let start = svg.find(open)?;
    let relative_end = svg[start..].find('>')?;
    Some(&svg[start..=start + relative_end])
}

fn parse_attributes(tag: &str) -> Vec<(&str, &str)> {
    let bytes = tag.as_bytes();
    let mut attrs = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        while cursor < bytes.len()
            && (bytes[cursor].is_ascii_whitespace() || matches!(bytes[cursor], b'<' | b'/' | b'>'))
        {
            cursor += 1;
        }
        let name_start = cursor;
        while cursor < bytes.len()
            && !bytes[cursor].is_ascii_whitespace()
            && !matches!(bytes[cursor], b'=' | b'/' | b'>')
        {
            cursor += 1;
        }
        let name = &tag[name_start..cursor];
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || bytes[cursor] != b'=' {
            if !name.is_empty() {
                attrs.push((name, ""));
            }
            continue;
        }
        cursor += 1;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            break;
        }
        let quote = bytes[cursor];
        if quote == b'"' || quote == b'\'' {
            cursor += 1;
            let value_start = cursor;
            while cursor < bytes.len() && bytes[cursor] != quote {
                cursor += 1;
            }
            attrs.push((name, &tag[value_start..cursor]));
            if cursor < bytes.len() {
                cursor += 1;
            }
        } else {
            let value_start = cursor;
            while cursor < bytes.len()
                && !bytes[cursor].is_ascii_whitespace()
                && bytes[cursor] != b'>'
            {
                cursor += 1;
            }
            attrs.push((name, &tag[value_start..cursor]));
        }
    }
    attrs
}

fn attribute<'a>(attrs: &[(&'a str, &'a str)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .rev()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| *value)
}

fn parse_fill_rule(value: &str) -> Option<IconFillRule> {
    match value.trim().to_ascii_lowercase().as_str() {
        "evenodd" => Some(IconFillRule::EvenOdd),
        "nonzero" => Some(IconFillRule::NonZero),
        _ => None,
    }
}

fn parse_stroke(value: Option<&str>) -> Option<bool> {
    value.map(|raw| {
        let raw = raw.trim();
        !raw.eq_ignore_ascii_case("none") && raw != "0"
    })
}

fn parse_f32(value: &str) -> Option<f32> {
    value.trim().parse().ok()
}

fn initials_for(value: &str) -> String {
    let mut groups = value
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|group| !group.is_empty());
    let Some(first) = groups.next() else {
        return String::new();
    };
    let mut out = String::new();
    out.extend(first.chars().next().map(|c| c.to_ascii_uppercase()));
    if let Some(second) = groups.next() {
        if let Some(c) = second.chars().next() {
            out.push(c.to_ascii_uppercase());
        }
    } else if let Some(c) = first.chars().nth(1) {
        out.push(c.to_ascii_uppercase());
    }
    out
}

fn monogram_initials(display_name: Option<&str>, id: &str) -> String {
    let from_name = display_name.map(initials_for).unwrap_or_default();
    if !from_name.is_empty() {
        return from_name;
    }
    let from_id = initials_for(id);
    if from_id.is_empty() {
        "A".to_owned()
    } else {
        from_id
    }
}

/// Returns the presentation catalog in manifest order.
pub fn catalog() -> Vec<HarnessPresentation> {
    TABLE
        .records
        .iter()
        .map(|record| record.presentation.clone())
        .collect()
}

/// Resolves one harness by canonical id, command, or alias (case-insensitive).
pub fn get(id_or_alias: &str) -> Option<HarnessPresentation> {
    let index = *TABLE.index.get(&id_or_alias.to_ascii_lowercase())?;
    Some(TABLE.records[index].presentation.clone())
}

/// Returns the built-in icon for a harness, or `None` for an unknown key.
pub fn icon(id_or_alias: &str) -> Option<HarnessIcon> {
    let index = *TABLE.index.get(&id_or_alias.to_ascii_lowercase())?;
    Some(TABLE.records[index].icon().clone())
}

/// Returns a built-in icon when known, otherwise a deterministic monogram fallback.
pub fn icon_or_fallback(id_or_alias: &str, display_name: Option<&str>) -> HarnessIcon {
    if let Some(icon) = icon(id_or_alias) {
        return icon;
    }
    HarnessIcon {
        kind: HarnessIconKind::Fallback,
        view_box: DEFAULT_VIEW_BOX.to_owned(),
        paths: Vec::new(),
        svg: String::new(),
        initials: Some(monogram_initials(display_name, id_or_alias)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_table_defers_icon_parsing_until_icon_is_requested() {
        let table = build_table();
        assert!(!table.records.is_empty());
        assert!(
            table
                .records
                .iter()
                .all(|record| record.icon.get().is_none())
        );
        let record = table
            .records
            .iter()
            .find(|record| matches!(record.source, IconSource::Official(_)))
            .expect("official icon record");
        let icon = record.icon();
        assert_eq!(icon.kind, HarnessIconKind::Official);
        assert!(!icon.paths.is_empty());
        assert!(icon.svg.starts_with("<svg"));
        assert!(record.icon.get().is_some());
    }
}
