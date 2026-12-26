//! Prepared and resolved structural file references.
//!
//! WHAT: classifies authored path rows that are not dependency clauses into graph-active file
//! references, and later holds the Stage 0 resolved physical targets those references consume.
//! WHY: every file-value path must be graph-active before AST, without a second tokenization or
//! an expression parse. Preparation owns classification; Stage 0 owns filesystem resolution;
//! AST interprets an already-resolved target and is given no filesystem resolver.
//!
//! Path syntax rows retain their exact source-qualified span. This table does not store resource
//! identity, output placement or hashes. It shares the bytes of files whose text or bytes were
//! requested, because the registry that read them does not outlive every module.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidCompileTimePathReason;
use crate::compiler_frontend::paths::file_selection::{
    FileSelection, FileView, wildcard_extension,
};
use crate::compiler_frontend::paths::path_syntax::{PathSyntaxId, PathSyntaxTable};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOwnerId, explicit_extension,
};
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;

/// Shallow classification of one non-dependency path row.
///
/// Classification never inspects the surrounding expression. An extensionless path is retained so
/// AST can diagnose it. Only Stage 0 knows whether an explicit extension names a protected
/// semantic source or a raw example, so every file retains its selection until then.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PreparedFileReferenceClass {
    SiteRoot,
    /// A generated output, which has no input.
    GeneratedLink,
    /// A physical file and the values its authored selector requests from it.
    File(FileSelection),
    /// Every direct child with one extension, each giving the values the selector requests.
    Files(FileSelection),
    Extensionless,
}

impl PreparedFileReferenceClass {
    /// Whether the occurrence needs a prepared content source.
    pub(crate) fn requests_content(self) -> bool {
        matches!(
            self,
            Self::File(selection) | Self::Files(selection)
                if selection.views().contains(FileView::Content)
        )
    }
}

/// One graph-active file-value path occurrence.
#[derive(Clone, Debug)]
pub(crate) struct PreparedFileReference {
    pub(crate) source_file: SourceId,
    pub(crate) path_syntax: PathSyntaxId,
    pub(crate) span: SourceSpan,
    pub(crate) class: PreparedFileReferenceClass,
}

/// File-local table of structural file references, in authored path-row order.
#[derive(Clone, Debug, Default)]
pub(crate) struct PreparedFileReferenceTable {
    references: Vec<PreparedFileReference>,
}

impl PreparedFileReferenceTable {
    pub(crate) fn references(&self) -> &[PreparedFileReference] {
        &self.references
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &PreparedFileReference> {
        self.references.iter()
    }

    pub(crate) fn rebind_source_identity(&mut self, file_id: SourceId, _logical_path: PathId) {
        for reference in &mut self.references {
            reference.source_file = file_id;
            reference.span = SourceSpan::new(file_id, reference.span.local());
        }
    }
}

/// Classify every path row that a dependency clause did not consume.
///
/// WHAT: one walk of the file-owned path table. Dependency-clause rows keep their binding role
/// and are excluded from the file-value family so one authored occurrence has one semantic role.
/// WHY: graph activity follows the authored path token, including tokens inside broken
/// expressions, unused constants and unmaterialised generic bodies.
pub(crate) fn classify_prepared_file_references(
    path_syntax: &PathSyntaxTable,
    consumed_by_dependency_clauses: impl IntoIterator<Item = PathSyntaxId>,
    source_file: SourceId,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> PreparedFileReferenceTable {
    let consumed: FxHashSet<PathSyntaxId> = consumed_by_dependency_clauses
        .into_iter()
        .filter(|id| !id.is_none())
        .collect();

    let mut references = Vec::new();
    for (path_id, row) in path_syntax.iter() {
        if consumed.contains(&path_id) {
            continue;
        }

        references.push(PreparedFileReference {
            source_file,
            path_syntax: path_id,
            span: SourceSpan::new(source_file, row.span),
            class: classify_authored_path(row.root, path_syntax, path_id, path_fork, string_table),
        });
    }

    PreparedFileReferenceTable { references }
}

fn classify_authored_path(
    root: PathId,
    path_syntax: &PathSyntaxTable,
    path: PathSyntaxId,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> PreparedFileReferenceClass {
    if path_syntax.generated_link(path).is_some() {
        return PreparedFileReferenceClass::GeneratedLink;
    }
    if root == PathId::ROOT {
        return PreparedFileReferenceClass::SiteRoot;
    }

    let Some(component) = path_fork.try_component(root) else {
        return PreparedFileReferenceClass::Extensionless;
    };
    let name = string_table.resolve(component);

    let selection = path_syntax
        .file_selection(path)
        .unwrap_or(FileSelection::Direct(FileView::Url));
    match explicit_extension(name) {
        Some(_) if wildcard_extension(name).is_some() => {
            PreparedFileReferenceClass::Files(selection)
        }
        Some(_) => PreparedFileReferenceClass::File(selection),
        None => PreparedFileReferenceClass::Extensionless,
    }
}

/// Dense handle for one Stage 0 resolved file reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ResolvedFileReferenceId(u32);

/// Build-owned physical resource source created by Stage 0.
///
/// This is a build input, not a semantic origin. AST creates `StableResourceOriginId` later and
/// associates it only when the module publishes successfully.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ResourceSourceId(u32);

impl ResourceSourceId {
    pub(crate) fn from_index(index: usize) -> Self {
        Self(index as u32)
    }

    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// The bytes of one physical input, read once and shared by every value taken from it.
///
/// Valid UTF-8 keeps its decoded form, so text and byte values can never come from different
/// versions of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileSnapshot {
    Text(Arc<str>),
    /// Keeps the buffer it was read into, because a download can be large.
    Binary(Arc<Vec<u8>>),
}

impl FileSnapshot {
    pub(crate) fn from_bytes(bytes: Vec<u8>) -> Self {
        match String::from_utf8(bytes) {
            Ok(text) => Self::Text(text.into()),
            Err(error) => Self::Binary(Arc::new(error.into_bytes())),
        }
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Binary(bytes) => bytes,
        }
    }

    pub(crate) fn text(&self) -> Option<&Arc<str>> {
        match self {
            Self::Text(text) => Some(text),
            Self::Binary(_) => None,
        }
    }
}

/// One file selected by a reference, with only the facts its selection requested.
///
/// `Content` names the prepared content: a source identity in an ordinary module, a physical path
/// while a single-file closure is still open and the folded value in a captured generic body.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResolvedFileMember<Content = SourceId> {
    pub(crate) owner_relative_path: PortableResourcePath,
    /// Present only for scoped URLs. Members of a collection share their producer;
    /// generic capture drops the local byte-source handle but retains this identity.
    pub(crate) scoped_owner: Option<Arc<StableResourceOwnerId>>,
    pub(crate) content: Option<Content>,
    /// The publishable input behind a requested URL. A captured body has only the stable origin.
    pub(crate) resource: Option<ResourceSourceId>,
    /// Present when text or bytes were requested.
    pub(crate) snapshot: Option<FileSnapshot>,
}

/// A user-authored failure retained for one file-reference occurrence.
///
/// Stores semantic facts, not a built diagnostic. A row can be read more than once, and each
/// emission site builds its diagnostic from these facts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ResolvedFileReferenceFailure {
    InvalidCompileTimePath {
        path: PathId,
        reason: InvalidCompileTimePathReason,
        span: SourceSpan,
    },
    /// An absolute path component, which a compile-time path cannot contain.
    InvalidComponent { span: SourceSpan },
    UnsupportedSourceFileKind {
        path: PathId,
        extension: StringId,
        span: SourceSpan,
    },
    /// A path with another extension resolved to a canonical Moth source.
    ///
    /// An alias must not expose a declaration source through any view, so the physical resolver
    /// refuses the canonical target before registering or reading it.
    MothTargetHasNoValue { span: SourceSpan },
}

impl ResolvedFileReferenceFailure {
    pub(crate) fn span_mut(&mut self) -> &mut SourceSpan {
        match self {
            Self::InvalidCompileTimePath { span, .. }
            | Self::InvalidComponent { span }
            | Self::UnsupportedSourceFileKind { span, .. }
            | Self::MothTargetHasNoValue { span } => span,
        }
    }
}

/// The settled Stage 0 outcome for one authored file-reference occurrence.
///
/// User-authored target failures are retained beside the path identity so a surrounding AST
/// syntax diagnostic remains primary. Infrastructure failures abort through the enclosing
/// `Result` boundary instead of being represented as user diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ResolvedFileReferenceOutcome<Content = SourceId> {
    /// The authored path is structural but has no physical input target (`@/`, a
    /// generated link or an extensionless path retained for AST's typed diagnostic).
    NoPhysicalTarget,
    /// The selected files in their value order.
    Files(Vec<ResolvedFileMember<Content>>),
    Diagnostic(ResolvedFileReferenceFailure),
}

impl<Content> ResolvedFileReferenceOutcome<Content> {
    /// Rename the prepared content of every selected file.
    pub(crate) fn try_map_content<Mapped, Error>(
        self,
        mut map: impl FnMut(Content) -> Result<Mapped, Error>,
    ) -> Result<ResolvedFileReferenceOutcome<Mapped>, Error> {
        Ok(match self {
            Self::NoPhysicalTarget => ResolvedFileReferenceOutcome::NoPhysicalTarget,
            Self::Diagnostic(failure) => ResolvedFileReferenceOutcome::Diagnostic(failure),
            Self::Files(members) => ResolvedFileReferenceOutcome::Files(
                members
                    .into_iter()
                    .map(|member| {
                        Ok(ResolvedFileMember {
                            owner_relative_path: member.owner_relative_path,
                            scoped_owner: member.scoped_owner,
                            content: member.content.map(&mut map).transpose()?,
                            resource: member.resource,
                            snapshot: member.snapshot,
                        })
                    })
                    .collect::<Result<_, Error>>()?,
            ),
        })
    }

    /// The prepared content of every selected file that requested it.
    pub(crate) fn content(&self) -> impl Iterator<Item = &Content> {
        let members = match self {
            Self::Files(members) => members.as_slice(),
            _ => &[],
        };
        members.iter().filter_map(|member| member.content.as_ref())
    }
}

/// Module-compilation table pairing prepared path rows with Stage 0 resolved targets.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedFileReferenceTable<Content = SourceId> {
    targets: Vec<ResolvedFileReference<Content>>,
    by_key: FxHashMap<(SourceId, PathSyntaxId), ResolvedFileReferenceId>,
}

impl<Content> Default for ResolvedFileReferenceTable<Content> {
    fn default() -> Self {
        Self {
            targets: Vec::new(),
            by_key: FxHashMap::default(),
        }
    }
}

/// One resolved file-value occurrence, keyed by the preparing file and its path-syntax handle.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResolvedFileReference<Content = SourceId> {
    pub(crate) source_file: SourceId,
    pub(crate) path_syntax: PathSyntaxId,
    pub(crate) class: PreparedFileReferenceClass,
    pub(crate) outcome: ResolvedFileReferenceOutcome<Content>,
}

/// True when a settled outcome is structurally compatible with the prepared class.
///
/// Any diagnostic outcome is accepted for every class: an authoring mistake stays beside the
/// path identity so a surrounding AST syntax diagnostic remains primary.
fn class_accepts_outcome<Content>(
    class: PreparedFileReferenceClass,
    outcome: &ResolvedFileReferenceOutcome<Content>,
) -> bool {
    match (class, outcome) {
        (_, ResolvedFileReferenceOutcome::Diagnostic(_))
        | (
            PreparedFileReferenceClass::SiteRoot
            | PreparedFileReferenceClass::GeneratedLink
            | PreparedFileReferenceClass::Extensionless,
            ResolvedFileReferenceOutcome::NoPhysicalTarget,
        ) => true,
        (
            PreparedFileReferenceClass::File(selection)
            | PreparedFileReferenceClass::Files(selection),
            ResolvedFileReferenceOutcome::Files(members),
        ) => {
            let views = selection.views();
            // An exact path selects one file. A file's facts must be exactly those requested.
            (members.len() == 1 || matches!(class, PreparedFileReferenceClass::Files(_)))
                && members.iter().all(|member| {
                    member.content.is_some() == views.contains(FileView::Content)
                        && member.snapshot.is_some()
                            == (views.contains(FileView::Utf8) || views.contains(FileView::Bytes))
                        && ((member.resource.is_none() && member.scoped_owner.is_none())
                            || views.contains(FileView::Url))
                })
        }
        _ => false,
    }
}

impl<Content> ResolvedFileReferenceTable<Content> {
    pub(crate) fn push(
        &mut self,
        reference: ResolvedFileReference<Content>,
    ) -> Result<ResolvedFileReferenceId, InfrastructureFailure> {
        let key = (reference.source_file, reference.path_syntax);
        if self.by_key.contains_key(&key) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::DependencyResolution,
                format!(
                    "duplicate resolved source reference for {:?} and PathSyntaxId {:?}",
                    reference.source_file, reference.path_syntax
                ),
            ));
        }

        let reference_id = ResolvedFileReferenceId(self.targets.len() as u32);
        self.targets.push(reference);
        self.by_key.insert(key, reference_id);
        Ok(reference_id)
    }

    pub(crate) fn get(
        &self,
        source_file: SourceId,
        path_syntax: PathSyntaxId,
    ) -> Option<&ResolvedFileReference<Content>> {
        let reference_id = self.by_key.get(&(source_file, path_syntax))?;
        self.targets.get(reference_id.0 as usize)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &ResolvedFileReference<Content>> {
        self.targets.iter()
    }

    pub(crate) fn validate(&self) -> Result<(), InfrastructureFailure> {
        if self.targets.len() != self.by_key.len() {
            crate::compiler_bug!(
                CompilerStage::DependencyResolution,
                "resolved file-reference table key index length disagrees with rows; only push inserts both together"
            );
        }
        for reference in self.iter() {
            let Some(indexed) = self.get(reference.source_file, reference.path_syntax) else {
                crate::compiler_bug!(
                    CompilerStage::DependencyResolution,
                    "resolved file-reference table lost a composite-key row; only push inserts both maps"
                );
            };
            if !std::ptr::eq(indexed, reference) {
                crate::compiler_bug!(
                    CompilerStage::DependencyResolution,
                    "resolved file-reference table composite key points at the wrong row; only push inserts both maps"
                );
            }
            if !class_accepts_outcome(reference.class, &reference.outcome) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    "resolved file-reference class does not match its settled outcome",
                ));
            }
        }

        for (key, reference_id) in &self.by_key {
            let Some(reference) = self.targets.get(reference_id.0 as usize) else {
                crate::compiler_bug!(
                    CompilerStage::DependencyResolution,
                    "resolved file-reference table key points outside its rows; only push inserts both maps"
                );
            };
            if (reference.source_file, reference.path_syntax) != *key {
                crate::compiler_bug!(
                    CompilerStage::DependencyResolution,
                    "resolved file-reference table key disagrees with its row; only push inserts both maps"
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/file_reference_tests.rs"]
mod tests;
