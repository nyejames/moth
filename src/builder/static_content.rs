//! Read-only views of one selected entry's folded contributions.
//!
//! WHAT: entries borrow the compilation's selected metadata. Each fragment owns the scope of
//! its allocation references, while its values and structural strings stay in the artefact.
//! WHY: a builder can read fields in any order, including a reference before its definition,
//! without copying a value tree or using a graph-local index in another contribution.

use super::{CompiledProject, Error, FixedScalarValue, NumberScale, SourceSite, StaticType};
use crate::compiler_frontend::ast::templates::styles::escape_html::push_html_text_at_depth;
use crate::compiler_frontend::builder_root_slots::ConstFragmentDestination;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::number::NumberValue;
use crate::compiler_frontend::folded_value::{
    FoldedAllocationDefinition, FoldedSites, OwnedFoldedString, OwnedFoldedStringPiece,
    PublicFoldedValue,
};
use crate::compiler_frontend::module_compilation::artefact::{
    EntryRootMetadata, ResolvedConstFragment, ResolvedConstFragmentValue,
};
use crate::compiler_frontend::paths::resource_identity::{
    StableResourceOriginId, StableResourceOwnerId,
};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::SourceSpan;
use rustc_hash::FxHashMap;
use std::cell::OnceCell;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::ptr;

/// One selected project entry, not an imported module's dormant entry.
#[derive(Clone, Copy)]
pub struct CompiledEntry<'project> {
    pub(super) project: &'project CompiledProject,
    pub(super) metadata: &'project EntryRootMetadata,
}

impl<'project> CompiledEntry<'project> {
    /// The source file for this entry, not a durable application key.
    pub fn source_path(self) -> &'project Path {
        &self.metadata.entry_point
    }

    /// Number of runtime body fragments, including any after the last folded fragment.
    pub fn runtime_fragment_count(self) -> usize {
        self.metadata.root_activity.runtime_fragment_count
    }

    /// All folded body and named contributions, in authored order. No missing destination
    /// gets a synthetic empty contribution, and repeated inserts stay separate.
    pub fn fragments(
        self,
    ) -> impl ExactSizeIterator<Item = EntryFragment<'project>> + DoubleEndedIterator {
        self.metadata
            .const_top_level_fragments
            .iter()
            .map(move |fragment| EntryFragment {
                project: self.project,
                fragment,
                graph: match &fragment.value {
                    ResolvedConstFragmentValue::Text(_) => None,
                    ResolvedConstFragmentValue::Typed(constant) => Some(ValueGraph::new(
                        self.project,
                        &constant.value,
                        &constant.sites,
                        None,
                    )),
                },
            })
    }
}

/// One contribution. Its borrowed values cannot outlive this graph's reference index.
pub struct EntryFragment<'project> {
    project: &'project CompiledProject,
    fragment: &'project ResolvedConstFragment,
    graph: Option<ValueGraph<'project>>,
}

impl<'project> EntryFragment<'project> {
    /// The registered name, or `None` for ordinary body content.
    pub fn destination(&self) -> Option<&'project str> {
        match &self.fragment.destination {
            ConstFragmentDestination::Body => None,
            ConstFragmentDestination::Named(name) => Some(name.as_str()),
        }
    }

    /// How many runtime body fragments precede this contribution.
    pub fn runtime_insertion_index(&self) -> usize {
        self.fragment.runtime_insertion_index
    }

    /// Structural text of a body or text destination. An empty text supply is still present.
    pub fn text(&self) -> Option<StructuralText<'project>> {
        match &self.fragment.value {
            ResolvedConstFragmentValue::Text(text) => Some(StructuralText(
                text,
                TextSource::Fragment(self.project, self.fragment.span),
            )),
            ResolvedConstFragmentValue::Typed(_) => None,
        }
    }

    /// The single value or collected sequence of a non-text destination.
    pub fn typed_value(&self) -> Option<StaticValue<'_>> {
        self.graph.as_ref().map(ValueGraph::root)
    }

    /// Declared receiving type, available even on an empty sequence or absent optional.
    pub fn value_type(&self) -> Option<StaticType<'project>> {
        match &self.fragment.value {
            ResolvedConstFragmentValue::Text(_) => None,
            ResolvedConstFragmentValue::Typed(constant) => {
                Some(StaticType::new(self.project, &constant.type_identity))
            }
        }
    }

    /// The direct contribution, independent of the origin of the value it references.
    pub fn site(&self) -> Option<SourceSite<'project>> {
        SourceSite::new(self.project, None, self.fragment.span)
    }

    /// The authored site of a top-level sequence element, if retained. This can be in the
    /// producing package rather than at the entry insert.
    pub fn element_site(&self, index: usize) -> Option<SourceSite<'project>> {
        if let Some((owner, span)) = self.graph.as_ref()?.element_occurrence(index) {
            return SourceSite::new(self.project, owner, Some(span));
        }
        let ResolvedConstFragmentValue::Typed(constant) = &self.fragment.value else {
            return None;
        };
        SourceSite::new(self.project, None, *constant.element_spans.get(index)?)
    }
}

pub(super) struct ValueGraph<'project> {
    project: &'project CompiledProject,
    value: &'project PublicFoldedValue,
    sites: &'project FoldedSites,
    local_owner: Option<&'project StablePackageIdentity>,
    definitions: OnceCell<Vec<&'project FoldedAllocationDefinition>>,
    site_ordinals: OnceCell<FxHashMap<usize, usize>>,
}

impl<'project> ValueGraph<'project> {
    pub(super) fn new(
        project: &'project CompiledProject,
        value: &'project PublicFoldedValue,
        sites: &'project FoldedSites,
        local_owner: Option<&'project StablePackageIdentity>,
    ) -> Self {
        Self {
            project,
            value,
            sites,
            local_owner,
            definitions: OnceCell::new(),
            site_ordinals: OnceCell::new(),
        }
    }

    pub(super) fn root(&self) -> StaticValue<'_> {
        StaticValue {
            project: self.project,
            graph: self,
            node: self.value,
        }
    }

    fn element_occurrence(
        &self,
        index: usize,
    ) -> Option<(Option<&'project StablePackageIdentity>, SourceSpan)> {
        if self.sites.is_empty() {
            return None;
        }
        let mut value = self.root();
        loop {
            match value.resolve() {
                PublicFoldedValue::Collection(elements) => {
                    return self.occurrence_span(elements.get(index)?);
                }
                PublicFoldedValue::OptionSome(inner) => value = value.child(inner),
                _ => return None,
            }
        }
    }

    fn occurrence_span(
        &self,
        node: &PublicFoldedValue,
    ) -> Option<(Option<&'project StablePackageIdentity>, SourceSpan)> {
        if self.sites.is_empty() {
            return None;
        }
        let ordinals = self.site_ordinals.get_or_init(|| {
            // The physical node address identifies its occurrence, not its backing allocation.
            // Only index sited nodes, with spans still owned by the folded side table.
            let mut ordinals = FxHashMap::default();
            let mut index = 0;
            self.value.visit_occurrences(|node| {
                if self.sites.get(index).is_some() {
                    ordinals.insert(ptr::from_ref(node).addr(), index);
                }
                index += 1;
            });
            ordinals
        });
        let index = *ordinals.get(&ptr::from_ref(node).addr())?;
        let (owner, span) = self.sites.get(index)?;
        Some((owner.or(self.local_owner), span))
    }
}

/// Keeps the graph's storage lifetime private. Neither index is built until its own lookup.
trait ValueGraphLookup {
    fn definition(&self, index: usize) -> &FoldedAllocationDefinition;
    fn occurrence_site(&self, node: &PublicFoldedValue) -> Option<SourceSite<'_>>;
}

impl ValueGraphLookup for ValueGraph<'_> {
    fn definition(&self, index: usize) -> &FoldedAllocationDefinition {
        let definitions = self
            .definitions
            .get_or_init(|| self.value.allocation_definitions());
        definitions.get(index).copied().unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "a folded reference has no definition in its own graph"
            )
        })
    }

    fn occurrence_site(&self, node: &PublicFoldedValue) -> Option<SourceSite<'_>> {
        let (owner, span) = self.occurrence_span(node)?;
        SourceSite::new(self.project, owner, Some(span))
    }
}

/// A single occurrence in a folded graph. Inspecting it never executes Moth code.
#[derive(Clone, Copy)]
pub struct StaticValue<'view> {
    project: &'view CompiledProject,
    graph: &'view dyn ValueGraphLookup,
    node: &'view PublicFoldedValue,
}

/// The selected value, not the full set of alternatives in its type declaration.
#[derive(Clone, Copy)]
pub enum StaticValueKind<'view> {
    Bool(bool),
    Char(char),
    FixedScalar(FixedScalarValue),
    Decimal(Decimal<'view>),
    Text(StructuralText<'view>),
    /// A template with unfilled slots, not a string with missing pieces removed.
    OpenTemplate,
    Collection,
    Map,
    Record,
    /// The active variant name. [`StaticValue::fields`] yields common then payload fields.
    Choice(&'view str),
    Option(Option<StaticValue<'view>>),
    Range {
        start: StaticValue<'view>,
        end: StaticValue<'view>,
    },
}

impl<'view> StaticValue<'view> {
    fn child(self, node: &'view PublicFoldedValue) -> Self {
        Self { node, ..self }
    }

    /// Follow transparent views to their backing value. Two paths through the same parent
    /// can reach the same inline child even when only the parent has a numbered definition.
    fn resolve(self) -> &'view PublicFoldedValue {
        let mut node = self.node;
        loop {
            node = match node {
                PublicFoldedValue::AllocationDefinition { definition, .. } => &definition.value,
                PublicFoldedValue::AllocationReference { index, .. } => {
                    &self.graph.definition(*index).value
                }
                PublicFoldedValue::AllocationCoercion { value, .. } => value,
                _ => return node,
            };
        }
    }

    /// The exact source site retained for this occurrence, if available. This does not
    /// substitute the site of an insert or follow a reference to its definition.
    pub fn site(self) -> Option<SourceSite<'view>> {
        self.graph.occurrence_site(self.node)
    }

    /// Whether these occurrences refer to one shared allocation. Equal but separately
    /// constructed values are distinct. No allocation number escapes to the application.
    pub fn shares_allocation(self, other: Self) -> Result<bool, Error> {
        self.project.require_owner(other.project)?;
        use PublicFoldedValue as Folded;
        let value = self.resolve();
        Ok(matches!(
            value,
            Folded::String(_)
                | Folded::Collection(_)
                | Folded::Map(_)
                | Folded::Record(_)
                | Folded::Choice { .. }
                | Folded::OptionSome(_)
        ) && ptr::eq(value, other.resolve()))
    }

    /// Read one layer without expanding the children of a collection, map or record.
    pub fn kind(self) -> StaticValueKind<'view> {
        use PublicFoldedValue as Folded;
        use StaticValueKind as Kind;
        match self.resolve() {
            Folded::Number(number) => Kind::Decimal(Decimal(number)),
            Folded::FixedScalar(value) => Kind::FixedScalar(*value),
            Folded::Bool(value) => Kind::Bool(*value),
            Folded::Char(value) => Kind::Char(*value),
            Folded::String(text)
            | Folded::ConstTemplate {
                folded: Some(text), ..
            } => Kind::Text(StructuralText(text, TextSource::Value(self))),
            Folded::ConstTemplate { folded: None, .. } => Kind::OpenTemplate,
            Folded::Collection(_) => Kind::Collection,
            Folded::Map(_) => Kind::Map,
            Folded::Record(_) => Kind::Record,
            Folded::Choice { variant_name, .. } => Kind::Choice(variant_name),
            Folded::OptionNone => Kind::Option(None),
            Folded::OptionSome(inner) => Kind::Option(Some(self.child(inner))),
            Folded::Range { start, end } => Kind::Range {
                start: self.child(start),
                end: self.child(end),
            },
            Folded::AllocationDefinition { .. }
            | Folded::AllocationReference { .. }
            | Folded::AllocationCoercion { .. } => crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "a resolved folded value still carries a graph wrapper"
            ),
        }
    }

    /// Members of one sequence, without concatenating nested sequences.
    pub fn elements(self) -> Option<impl ExactSizeIterator<Item = Self> + DoubleEndedIterator> {
        let PublicFoldedValue::Collection(values) = self.resolve() else {
            return None;
        };
        Some(values.iter().map(move |value| self.child(value)))
    }

    /// Key-value pairs in insertion order, without sorting or stringifying the keys.
    pub fn map_entries(
        self,
    ) -> Option<impl ExactSizeIterator<Item = (Self, Self)> + DoubleEndedIterator> {
        let PublicFoldedValue::Map(entries) = self.resolve() else {
            return None;
        };
        Some(
            entries
                .iter()
                .map(move |entry| (self.child(&entry.key), self.child(&entry.value))),
        )
    }

    /// Read a completed member together with its concrete type, regardless of the order in
    /// which its value was supplied. Inactive payload members are absent.
    pub fn field(self, name: &str) -> Option<(StaticType<'view>, Self)> {
        let fields = match self.resolve() {
            PublicFoldedValue::Record(fields) | PublicFoldedValue::Choice { fields, .. } => fields,
            _ => return None,
        };
        let field = fields.iter().find(|field| field.name == name)?;
        Some((
            StaticType::new(self.project, &field.type_identity),
            self.child(&field.value),
        ))
    }

    /// Completed fields in declaration order, including only the selected variant's payload.
    pub fn fields(
        self,
    ) -> Option<impl ExactSizeIterator<Item = (&'view str, Self)> + DoubleEndedIterator> {
        let fields = match self.resolve() {
            PublicFoldedValue::Record(fields) | PublicFoldedValue::Choice { fields, .. } => fields,
            _ => return None,
        };
        Some(
            fields
                .iter()
                .map(move |field| (field.name.as_str(), self.child(&field.value))),
        )
    }
}

/// An exact decimal. Formatting the coefficient does not round through a floating-point type.
#[derive(Clone, Copy)]
pub struct Decimal<'view>(&'view NumberValue);

impl<'view> Decimal<'view> {
    pub fn coefficient(self) -> impl fmt::Display + 'view {
        self.0.coefficient()
    }

    pub fn scale(self) -> NumberScale {
        self.0.scale()
    }
}

/// Text before the builder assigns output locations.
#[derive(Clone, Copy)]
pub struct StructuralText<'view>(&'view OwnedFoldedString, TextSource<'view>);

// Keep ordinary string reads independent of the graph's lazy source index.
#[derive(Clone, Copy)]
enum TextSource<'view> {
    Fragment(&'view CompiledProject, Option<SourceSpan>),
    Value(StaticValue<'view>),
}

/// One structural string piece. URL anchors carry the number of HTML text escapes
/// to apply to their final URLs, not to their source paths or targets.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TextPiece<'view> {
    Text(&'view str),
    Resource(ResourceOrigin<'view>, u32),
    SiteRoot(u32),
    GeneratedLink(&'view str, u32),
}

impl TextPiece<'_> {
    /// Append a resource, site-root or generated-link URL after placement.
    /// Use the depth from this occurrence, not from a cached URL or origin.
    pub fn append_placed_url(output: &mut String, url: &str, depth: u32) {
        push_html_text_at_depth(output, url, depth);
    }
}

impl<'view> StructuralText<'view> {
    /// Plain text is one piece, including when empty. Structural pieces remain distinct.
    pub fn pieces(self) -> impl ExactSizeIterator<Item = TextPiece<'view>> + DoubleEndedIterator {
        let count = match self.0 {
            OwnedFoldedString::Text(_) => 1,
            OwnedFoldedString::Pieces(pieces) => pieces.len(),
        };
        (0..count).map(move |index| match self.0 {
            OwnedFoldedString::Text(text) => TextPiece::Text(text),
            OwnedFoldedString::Pieces(pieces) => match &pieces[index] {
                OwnedFoldedStringPiece::Text(text) => TextPiece::Text(text),
                OwnedFoldedStringPiece::Resource(origin, depth) => {
                    let (project, site) = match self.1 {
                        TextSource::Fragment(project, span) => {
                            (project, SourceSite::new(project, None, span))
                        }
                        TextSource::Value(value) => (value.project, value.site()),
                    };
                    TextPiece::Resource(ResourceOrigin(origin, project, site), *depth)
                }
                OwnedFoldedStringPiece::SiteRoot(depth) => TextPiece::SiteRoot(*depth),
                OwnedFoldedStringPiece::GeneratedLink(target, depth) => {
                    TextPiece::GeneratedLink(target, *depth)
                }
            },
        })
    }
}

/// Identity includes the owning module, resource directory or provider, not just the path.
/// Publication also requires the compilation that supplied the resource.
#[derive(Clone, Copy)]
pub struct ResourceOrigin<'view>(
    pub(super) &'view StableResourceOriginId,
    pub(super) &'view CompiledProject,
    pub(super) Option<SourceSite<'view>>,
);

impl PartialEq for ResourceOrigin<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for ResourceOrigin<'_> {}

impl Hash for ResourceOrigin<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl<'view> ResourceOrigin<'view> {
    pub fn package_name(self) -> &'view str {
        self.0.owner().package().name()
    }

    /// A portable directory prefix unique to the owning package and its exact build.
    /// A consumer's import alias never participates in this path.
    pub fn package_mount(self) -> PathBuf {
        self.0.owner().package().portable_mount_path()
    }

    pub(super) fn describe(self) -> String {
        let package = self.0.owner().package().source_package_key();
        let path = self.logical_path();
        if let Some(provider) = self.provider_kind() {
            format!("{package} ({provider}):{path}")
        } else if let Some(directory) = self.owner_directory().filter(|dir| !dir.is_empty()) {
            format!("{package}:{directory}/{path}")
        } else {
            format!("{package}:{path}")
        }
    }

    /// Package-relative directory of a module or resource-only owner. Empty at
    /// the package root. Providers have no filesystem owner directory.
    pub fn owner_directory(self) -> Option<&'view str> {
        self.0.owner().directory()
    }

    pub fn module_path(self) -> Option<&'view str> {
        match self.0.owner() {
            StableResourceOwnerId::Module(module) => Some(module.logical_module_path()),
            StableResourceOwnerId::ResourceRoot { .. } | StableResourceOwnerId::Provider(_) => None,
        }
    }

    pub fn provider_kind(self) -> Option<&'view str> {
        match self.0.owner() {
            StableResourceOwnerId::Module(_) | StableResourceOwnerId::ResourceRoot { .. } => None,
            StableResourceOwnerId::Provider(provider) => Some(provider.provider_kind()),
        }
    }

    /// Portable path relative to the resource owner. Not an absolute filesystem location.
    pub fn logical_path(self) -> &'view str {
        self.0.logical_path().as_str()
    }
}
