//! Output-artifact assertions and shared project-output lookup.
//!
//! WHAT: validates artifact presence, absence, kind and text or binary content, including the
//!       universal HTML output baseline.
//! WHY: all output lookup belongs here so golden, rendered-output and Wasm checks inspect the
//!      same normalized set of emitted artifacts.

use super::super::{ArtifactAssertion, ArtifactKind};
use crate::build_system::build::{DeferredResourceOutput, FileKind, OutputFile};
use crate::build_system::output::{
    OutputPathIdentity, parse_native_relative_path, parse_relative_path,
};
use crate::compiler_frontend::compiler_messages::InvalidOutputFolderReason;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::Path;

/// One normalized, unique view of the artifacts a build actually produced.
///
/// WHAT: maps every built artifact's portable relative path to its output record or deferred
///       resource destination, rejecting invalid output destinations, duplicate paths and
///       portability aliases.
pub(super) struct BuiltArtifactIndex<'a> {
    by_path: BTreeMap<String, IndexedArtifact<'a>>,
}

/// One produced destination in the in-memory output set.
///
/// Deferred resources are planned destinations whose bytes are materialised by the central
/// writer after output preflight. They still occupy a unique output path.
enum IndexedArtifact<'a> {
    File(&'a OutputFile),
    DeferredResource(&'a DeferredResourceOutput),
}

/// Why a build result could not produce a usable artifact index.
///
/// These are harness-level facts about the produced output set, not expectation violations:
/// no authored expectation can be evaluated honestly against an ambiguous artifact set.
#[derive(Debug)]
pub(crate) enum ArtifactIndexError {
    /// Two built artifacts share one canonical output-path identity and one spelling.
    DuplicatePath { path: String },
    /// Two built artifacts spell one canonical output-path identity differently, so they
    /// collide on hosts that fold case.
    PortabilityAlias { first: String, second: String },
    /// A relative output path is not valid UTF-8, so it cannot be compared with an
    /// authored expectation without lossy replacement.
    NonUtf8Path { path: String },
    /// A relative output path is not a destination the output writer would accept.
    InvalidOutputPath {
        path: String,
        reason: InvalidOutputFolderReason,
    },
}

impl fmt::Display for ArtifactIndexError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicatePath { path } => write!(
                formatter,
                "the build produced more than one artifact at '{path}', so artifact assertions \
                 cannot identify which one they inspect"
            ),
            Self::PortabilityAlias { first, second } => write!(
                formatter,
                "the build produced artifacts '{first}' and '{second}', which share one output \
                 path identity and collide on case-insensitive filesystems"
            ),
            Self::NonUtf8Path { path } => write!(
                formatter,
                "the build produced an artifact whose relative path {path} is not valid UTF-8, \
                 so it cannot be matched against an authored expectation"
            ),
            Self::InvalidOutputPath { path, reason } => write!(
                formatter,
                "the build produced an artifact at {path}, which the output writer would \
                 reject as an invalid portable destination ({reason:?})"
            ),
        }
    }
}

impl<'a> BuiltArtifactIndex<'a> {
    /// Build the index, or explain why the produced artifact set is ambiguous.
    ///
    /// Validity, collision identity and the lookup key come from native output-path parsing, the
    /// same canonical policy the writer enforces, so the harness cannot accept a destination the
    /// writer would reject or fold case differently than production does. The key is the
    /// validated `/`-joined spelling. Authored lookups parse through the authored-string parser;
    /// rejected native paths are named with their Debug spelling.
    pub(super) fn build(
        output_files: &'a [OutputFile],
        deferred_resources: &'a [DeferredResourceOutput],
    ) -> Result<Self, ArtifactIndexError> {
        let mut by_path: BTreeMap<String, IndexedArtifact<'a>> = BTreeMap::new();
        // `Page.js` and `page.js` are distinct spellings but one canonical identity, so
        // collisions are decided on the identity and reported with the spellings.
        let mut spelling_by_identity = HashMap::new();

        for output in output_files {
            if matches!(output.file_kind(), FileKind::NotBuilt) {
                continue;
            }
            insert_indexed_path(
                output.relative_output_path(),
                IndexedArtifact::File(output),
                &mut by_path,
                &mut spelling_by_identity,
            )?;
        }

        for deferred in deferred_resources {
            insert_indexed_path(
                &deferred.relative_output_path,
                IndexedArtifact::DeferredResource(deferred),
                &mut by_path,
                &mut spelling_by_identity,
            )?;
        }

        Ok(Self { by_path })
    }

    /// Look up one authored relative path. Unparseable spellings never match a produced artifact.
    pub(super) fn get(&self, relative_path: &str) -> Option<&'a OutputFile> {
        let spelling = parse_relative_path(relative_path).ok()?.portable_spelling();
        self.get_portable_spelling(&spelling)
    }

    /// Look up one already-validated portable spelling without reparsing it.
    ///
    /// Authored lookups enter through the authored-string parser and golden inventory paths
    /// enter through native output-path validation. Either way the spelling is already the index
    /// key, so reparsing it would repeat that validation and obscure which identity the lookup
    /// carries.
    pub(super) fn get_portable_spelling(&self, portable_spelling: &str) -> Option<&'a OutputFile> {
        match self.by_path.get(portable_spelling)? {
            IndexedArtifact::File(output) => Some(*output),
            IndexedArtifact::DeferredResource(_) => None,
        }
    }

    fn lookup(&self, relative_path: &str) -> Option<&IndexedArtifact<'a>> {
        let spelling = parse_relative_path(relative_path).ok()?.portable_spelling();
        self.by_path.get(&spelling)
    }

    /// Every built artifact path, in portable sorted order.
    pub(super) fn paths(&self) -> Vec<&str> {
        self.by_path.keys().map(String::as_str).collect()
    }

    /// In-memory JavaScript files in the validated portable output set.
    ///
    /// The rendered-output module harness stages these exact paths so Node's native ESM loader
    /// can resolve the generated relative import graph without reading fixture or output folders.
    pub(super) fn javascript_artifacts<'index>(
        &'index self,
    ) -> impl Iterator<Item = (&'index str, &'index str)> + 'index {
        self.by_path
            .iter()
            .filter_map(|(path, artifact)| match artifact {
                IndexedArtifact::File(output) => match output.file_kind() {
                    FileKind::Js(source) => Some((path.as_str(), source.as_str())),
                    _ => None,
                },
                IndexedArtifact::DeferredResource(_) => None,
            })
    }

    /// Emitted Wasm assets, excluding deferred resources and generic binary artifacts.
    pub(super) fn wasm_artifacts<'index>(
        &'index self,
    ) -> impl Iterator<Item = (&'index str, &'index [u8])> + 'index {
        self.by_path.iter().filter_map(|(path, artifact)| {
            let IndexedArtifact::File(output) = artifact else {
                return None;
            };
            let bytes = output_wasm_bytes(output)?;
            Some((path.as_str(), bytes))
        })
    }

    /// Deferred JavaScript resources in the validated portable output set.
    ///
    /// Other deferred resources stay unread because rendered-output execution needs only the
    /// native ESM import graph, not every resource the backend plans to emit.
    pub(super) fn deferred_javascript_artifacts<'index>(
        &'index self,
    ) -> impl Iterator<Item = (&'index str, &'index DeferredResourceOutput)> + 'index {
        self.by_path.iter().filter_map(|(path, artifact)| {
            let IndexedArtifact::DeferredResource(resource) = artifact else {
                return None;
            };

            let is_javascript = Path::new(path)
                .extension()
                .and_then(|extension| extension.to_str())
                == Some("js");
            is_javascript.then_some((path.as_str(), *resource))
        })
    }

    /// Whether an artifact was produced at the authored relative path.
    pub(super) fn contains(&self, relative_path: &str) -> bool {
        self.lookup(relative_path).is_some()
    }
}

pub(super) fn validate_artifacts_must_not_exist(
    index: &BuiltArtifactIndex<'_>,
    forbidden_paths: &[String],
) -> Option<String> {
    for forbidden in forbidden_paths {
        if index.contains(forbidden) {
            return Some(format!(
                "Expected artifact '{}' to not exist, but it was produced. Built paths: {:?}.",
                forbidden,
                index.paths()
            ));
        }
    }

    None
}

pub(super) fn validate_artifact_assertions(
    index: &BuiltArtifactIndex<'_>,
    assertions: &[ArtifactAssertion],
) -> Option<String> {
    for assertion in assertions {
        let Some(artifact) = index.lookup(&assertion.path) else {
            return Some(format!(
                "Artifact assertion expected output '{}', but produced paths were {:?}.",
                assertion.path,
                index.paths()
            ));
        };

        match artifact {
            IndexedArtifact::File(output) => {
                if let Some(reason) = validate_single_artifact_assertion(output, assertion) {
                    return Some(reason);
                }
            }
            IndexedArtifact::DeferredResource(_) => {
                if assertion.kind != ArtifactKind::Binary {
                    return Some(format!(
                        "Artifact '{}' expected kind '{}', but produced a deferred resource.",
                        assertion.path,
                        artifact_kind_name(assertion.kind)
                    ));
                }
            }
        }
    }

    None
}

fn validate_single_artifact_assertion(
    output: &OutputFile,
    assertion: &ArtifactAssertion,
) -> Option<String> {
    match assertion.kind {
        ArtifactKind::Html | ArtifactKind::Js => {
            let Some(text) = output_text_content(output, assertion.kind) else {
                return Some(format!(
                    "Artifact '{}' expected kind '{}', but produced a different file kind.",
                    assertion.path,
                    artifact_kind_name(assertion.kind)
                ));
            };

            for required in &assertion.must_contain {
                if !text.contains(required) {
                    return Some(format!(
                        "Artifact '{}' did not contain required fragment '{}'.",
                        assertion.path, required
                    ));
                }
            }

            for forbidden in &assertion.must_not_contain {
                if text.contains(forbidden) {
                    return Some(format!(
                        "Artifact '{}' contained forbidden fragment '{}'.",
                        assertion.path, forbidden
                    ));
                }
            }

            if !assertion.must_contain_in_order.is_empty()
                && !super::contains_ordered_substrings(text, &assertion.must_contain_in_order)
            {
                return Some(format!(
                    "Artifact '{}' did not contain required ordered fragments {:?}.",
                    assertion.path, assertion.must_contain_in_order
                ));
            }

            for required_once in &assertion.must_contain_exactly_once {
                let count = count_occurrences(text, required_once);
                if count != 1 {
                    return Some(format!(
                        "Artifact '{}' expected fragment '{}' exactly once, but found {} time(s).",
                        assertion.path, required_once, count
                    ));
                }
            }

            if !assertion.normalized_contains.is_empty()
                || !assertion.normalized_not_contains.is_empty()
            {
                let normalized_text = super::goldens::normalize_text_for_comparison(text);
                for required in &assertion.normalized_contains {
                    let normalized_required =
                        super::goldens::normalize_text_for_comparison(required);
                    if !normalized_text.contains(normalized_required.as_str()) {
                        return Some(format!(
                            "Artifact '{}' did not contain required normalized fragment '{}'.",
                            assertion.path, required
                        ));
                    }
                }
                for forbidden in &assertion.normalized_not_contains {
                    let normalized_forbidden =
                        super::goldens::normalize_text_for_comparison(forbidden);
                    if normalized_text.contains(normalized_forbidden.as_str()) {
                        return Some(format!(
                            "Artifact '{}' contained forbidden normalized fragment '{}'.",
                            assertion.path, forbidden
                        ));
                    }
                }
            }
        }
        ArtifactKind::Wasm => {
            let Some(bytes) = output_wasm_bytes(output) else {
                return Some(format!(
                    "Artifact '{}' expected kind 'wasm', but produced a different file kind.",
                    assertion.path
                ));
            };

            if assertion.validate_wasm
                && let Err(error) = super::wasm::validate_wasm_bytes(bytes)
            {
                return Some(format!(
                    "Artifact '{}' failed wasm validation: {error}",
                    assertion.path
                ));
            }

            if !assertion.must_export.is_empty() {
                let exports = match super::wasm::collect_wasm_exports(bytes) {
                    Ok(exports) => exports,
                    Err(error) => {
                        return Some(format!(
                            "Artifact '{}' failed while reading wasm exports: {error}",
                            assertion.path
                        ));
                    }
                };

                for required_export in &assertion.must_export {
                    if !exports.contains_key(required_export) {
                        return Some(format!(
                            "Artifact '{}' missing required wasm export '{}'. Available exports: {:?}.",
                            assertion.path,
                            required_export,
                            super::wasm::export_summary(&exports)
                        ));
                    }
                }
            }

            if !assertion.must_import.is_empty() {
                let imports = match super::wasm::collect_wasm_imports(bytes) {
                    Ok(imports) => imports,
                    Err(error) => {
                        return Some(format!(
                            "Artifact '{}' failed while reading wasm imports: {error}",
                            assertion.path
                        ));
                    }
                };

                for required_import in &assertion.must_import {
                    if !imports.contains(required_import) {
                        return Some(format!(
                            "Artifact '{}' missing required wasm import '{}'. Available imports: {:?}.",
                            assertion.path, required_import, imports
                        ));
                    }
                }
            }
        }
        ArtifactKind::Binary => {
            if output_binary_bytes(output).is_none() {
                return Some(format!(
                    "Artifact '{}' expected kind 'binary', but produced a different file kind.",
                    assertion.path
                ));
            }
        }
    }

    None
}

pub(super) fn artifact_kind_name(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Html => "html",
        ArtifactKind::Js => "js",
        ArtifactKind::Wasm => "wasm",
        ArtifactKind::Binary => "binary",
    }
}

/// The ordered structural markers `render_html_document_shell` emits for every page.
///
/// The shell writes each of these exactly once, in this order, so the contract can be ordered and
/// bounded rather than "these fragments appear somewhere". `<html lang="` and `<body style="`
/// include their always-emitted attribute so a marker cannot be satisfied by a different tag.
const HTML_SHELL_MARKERS: [&str; 7] = [
    "<!DOCTYPE html>",
    "<html lang=\"",
    "<head>",
    "</head>",
    "<body style=\"",
    "</body>",
    "</html>",
];

/// How an emitted document deviates from the rendered HTML shell contract.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HtmlShellViolation {
    /// The document does not begin with the doctype.
    MissingDoctypePrefix,
    /// The document does not end with the closing html tag.
    MissingClosingHtml,
    /// A required structural marker is absent.
    MissingMarker { marker: &'static str },
    /// A structural marker the shell emits once appears several times.
    RepeatedMarker {
        marker: &'static str,
        occurrences: usize,
    },
    /// A structural marker appears before the marker that must precede it.
    OutOfOrderMarker {
        marker: &'static str,
        must_follow: &'static str,
    },
}

impl fmt::Display for HtmlShellViolation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingDoctypePrefix => write!(
                formatter,
                "the document does not start with '{}'",
                HTML_SHELL_MARKERS[0]
            ),
            Self::MissingClosingHtml => {
                write!(formatter, "the document does not end with '</html>'")
            }
            Self::MissingMarker { marker } => {
                write!(formatter, "the document is missing '{marker}'")
            }
            Self::RepeatedMarker {
                marker,
                occurrences,
            } => write!(
                formatter,
                "the document contains '{marker}' {occurrences} times, but the shell emits it once"
            ),
            Self::OutOfOrderMarker {
                marker,
                must_follow,
            } => write!(
                formatter,
                "the document places '{marker}' before '{must_follow}'"
            ),
        }
    }
}

/// Elements whose content the shell inserts verbatim and never parses as markup.
///
/// `<script>` carries the page bundle and any import map; `<style>` carries the core CSS. Their
/// text is a payload, so `"</body>"` inside a JavaScript string literal is a string, not a second
/// closing-body element.
const OPAQUE_ELEMENTS: [(&str, &str); 5] = [
    ("script", "</script>"),
    ("style", "</style>"),
    ("title", "</title>"),
    ("textarea", "</textarea>"),
    ("noscript", "</noscript>"),
];

fn starts_tag(tail: &str, name: &str) -> bool {
    tail.as_bytes()
        .get(1..=name.len())
        .is_some_and(|tag| tag.eq_ignore_ascii_case(name.as_bytes()))
        && tail
            .as_bytes()
            .get(1 + name.len())
            .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
}

/// Checks one emitted document against the ordered, bounded HTML shell contract.
///
/// WHAT: requires the doctype prefix, the closing html suffix, and every shell marker exactly
///       once in document order, counting only markers in structural markup.
/// WHY: an unordered "contains" loop is satisfied by a comment, by markup inside a script and by
///      a document whose head and body are inverted or duplicated, so it cannot claim to check
///      document structure. Counting raw substrings across the whole document has the opposite
///      failure: the shell inserts body HTML, script sources, import maps and head fragments as
///      opaque payloads, so a page whose generated JavaScript merely contains the text `</body>`
///      would be rejected for a structure it does not have. Script and style content is therefore
///      removed before the markers are located. This is the one owner of that claim: the
///      integration HTML baselines and the HTML builder's own shell tests both consume it.
pub(super) fn validated_html_shell(html: &str) -> Result<String, HtmlShellViolation> {
    let structural = structural_shell_markup(html);

    if !structural.starts_with(HTML_SHELL_MARKERS[0]) {
        return Err(HtmlShellViolation::MissingDoctypePrefix);
    }

    if !structural.trim_end().ends_with("</html>") {
        return Err(HtmlShellViolation::MissingClosingHtml);
    }

    let mut previous: Option<(&'static str, usize)> = None;
    for marker in HTML_SHELL_MARKERS {
        let Some(position) = structural.find(marker) else {
            return Err(HtmlShellViolation::MissingMarker { marker });
        };

        let occurrences = count_occurrences(&structural, marker);
        if occurrences > 1 {
            return Err(HtmlShellViolation::RepeatedMarker {
                marker,
                occurrences,
            });
        }

        if let Some((previous_marker, previous_position)) = previous
            && position < previous_position
        {
            return Err(HtmlShellViolation::OutOfOrderMarker {
                marker,
                must_follow: previous_marker,
            });
        }
        previous = Some((marker, position));
    }

    Ok(structural)
}

#[cfg(test)]
pub(crate) fn html_shell_violation(html: &str) -> Option<HtmlShellViolation> {
    validated_html_shell(html).err()
}

/// Strip opaque payloads once, before either shell or script assertions run. Keep
/// comment boundaries: a comment before the doctype is still a misplaced prefix.
fn structural_shell_markup(html: &str) -> String {
    let mut structural = String::with_capacity(html.len());
    let mut template_depth = 0usize;
    let mut template_start = 0;
    let mut offset = 0;
    let mut search = 0;
    while let Some(relative) = html[search..].find('<') {
        let start = search + relative;
        let tail = &html[start..];
        // Template contents live in a separate document fragment. Keep scanning their
        // tags so that nested templates, comments and raw text cannot close the outer one.
        if starts_tag(tail, "template") {
            if template_depth == 0 {
                structural.push_str(&html[offset..start]);
                template_start = structural.len();
                offset = start;
            }
            template_depth += 1;
        } else if template_depth != 0 && starts_tag(tail, "/template") {
            template_depth -= 1;
            if template_depth == 0 {
                structural.truncate(template_start);
                structural.push_str("<template>");
                offset = start;
            }
        }
        if let Some(comment) = tail.strip_prefix("<!--") {
            let Some(end) = comment.find("-->") else {
                break;
            };
            structural.push_str(&html[offset..start]);
            structural.push_str("<!---->");
            offset = start + 4 + end + 3;
            search = offset;
            continue;
        }
        // A quoted attribute may contain literal markup. Keep the shell attributes,
        // but not a second tag or comment opener inside their values.
        search = start + 1;
        if !html
            .as_bytes()
            .get(search)
            .is_some_and(u8::is_ascii_alphabetic)
        {
            continue;
        }
        let mut quote = None;
        while let Some(&byte) = html.as_bytes().get(search) {
            match (quote, byte) {
                (None, b'>') => {
                    search += 1;
                    break;
                }
                (None, b'\'' | b'"') => quote = Some(byte),
                (Some(end), _) if end == byte => quote = None,
                (Some(_), b'<') => {
                    structural.push_str(&html[offset..search]);
                    structural.push_str("&lt;");
                    offset = search + 1;
                }
                _ => {}
            }
            search += 1;
        }
        let Some((_, closing)) = OPAQUE_ELEMENTS
            .iter()
            .find(|(name, _)| starts_tag(tail, name))
        else {
            continue;
        };
        let content = search;
        let Some(end) = super::html_scripts::find_ascii_case_insensitive(html, closing, content)
        else {
            break;
        };
        structural.push_str(&html[offset..content]);
        offset = end;
        search = end + closing.len();
    }
    if template_depth == 0 {
        structural.push_str(&html[offset..]);
    } else {
        structural.truncate(template_start);
    }
    structural
}

/// Verifies the baseline HTML backend interop/output contract.
///
/// WHAT: requires a built `index.html` HTML artifact that satisfies the document shell contract.
/// WHY: artifact-index assertions need a deterministic minimum output guarantee.
pub(super) fn validate_html_baseline_contract(index: &BuiltArtifactIndex<'_>) -> Option<String> {
    validate_html_baseline_document(index, "html").err()
}

/// Shared HTML lookup and shell check for the HTML and HTML-Wasm baselines.
///
/// Prefers the conventional `index.html` homepage when the project produces one. A project whose
/// only selected entry is a descendant directory legitimately produces e.g. `about/index.html`,
/// so a sole HTML artifact is accepted and validated instead. Only an output set with no HTML
/// document fails the baseline.
///
/// Returns the produced HTML path and validated structural markup so the HTML-Wasm baseline can locate the
/// page script and Wasm module written beside it.
pub(crate) fn validate_html_baseline_document<'index>(
    index: &'index BuiltArtifactIndex<'index>,
    baseline_name: &str,
) -> Result<(&'index str, String), String> {
    let (path, html) = if let Some(index_html) = index.get("index.html") {
        let Some(html) = output_text_content(index_html, ArtifactKind::Html) else {
            return Err(format!(
                "{baseline_name} baseline contract expected 'index.html' as an HTML artifact."
            ));
        };
        ("index.html", html)
    } else {
        let documents: Vec<(&str, &str)> = index
            .paths()
            .into_iter()
            .filter_map(|path| {
                let output = index.get(path)?;
                output_text_content(output, ArtifactKind::Html).map(|html| (path, html))
            })
            .collect();
        match documents.as_slice() {
            [] => {
                return Err(format!(
                    "{baseline_name} baseline contract expected an HTML artifact, but none was produced."
                ));
            }
            [(path, html)] => (*path, *html),
            _ => {
                return Err(format!(
                    "{baseline_name} baseline contract expected 'index.html' or one HTML artifact, but the build produced {} HTML documents and no homepage.",
                    documents.len()
                ));
            }
        }
    };

    match validated_html_shell(html) {
        Err(violation) => Err(format!(
            "{baseline_name} baseline contract expected '{path}' to follow the document shell: {violation}."
        )),
        Ok(shell) => Ok((path, shell)),
    }
}

pub(super) fn output_text_content(
    output: &OutputFile,
    expected_kind: ArtifactKind,
) -> Option<&str> {
    if matches!(expected_kind, ArtifactKind::Html)
        && let FileKind::Html(content) = output.file_kind()
    {
        return Some(content.as_str());
    }

    if matches!(expected_kind, ArtifactKind::Js)
        && let FileKind::Js(content) = output.file_kind()
    {
        return Some(content.as_str());
    }

    None
}

pub(super) fn output_wasm_bytes(output: &OutputFile) -> Option<&[u8]> {
    match output.file_kind() {
        FileKind::Wasm(bytes) => Some(bytes.as_slice()),
        _ => None,
    }
}

fn output_binary_bytes(output: &OutputFile) -> Option<&[u8]> {
    match output.file_kind() {
        FileKind::Bytes(bytes) => Some(bytes.as_slice()),
        _ => None,
    }
}

fn count_occurrences(text: &str, needle: &str) -> usize {
    let mut count = 0;
    let mut offset = 0;

    while let Some(position) = text[offset..].find(needle) {
        count += 1;
        offset += position + needle.len();
    }

    count
}

fn insert_indexed_path<'a>(
    relative_path: &Path,
    artifact: IndexedArtifact<'a>,
    by_path: &mut BTreeMap<String, IndexedArtifact<'a>>,
    spelling_by_identity: &mut HashMap<OutputPathIdentity, String>,
) -> Result<(), ArtifactIndexError> {
    let portable = match parse_native_relative_path(relative_path) {
        Ok(portable) => portable,
        Err(InvalidOutputFolderReason::NonUtf8) => {
            return Err(ArtifactIndexError::NonUtf8Path {
                path: format!("{relative_path:?}"),
            });
        }
        Err(reason) => {
            return Err(ArtifactIndexError::InvalidOutputPath {
                path: format!("{relative_path:?}"),
                reason,
            });
        }
    };

    let identity = portable.identity();
    let spelling = portable.portable_spelling();
    if let Some(existing) = spelling_by_identity.insert(identity, spelling.clone()) {
        return Err(if existing == spelling {
            ArtifactIndexError::DuplicatePath { path: spelling }
        } else {
            ArtifactIndexError::PortabilityAlias {
                first: existing,
                second: spelling,
            }
        });
    }

    by_path.insert(spelling, artifact);
    Ok(())
}
