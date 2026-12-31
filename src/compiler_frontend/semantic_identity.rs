//! Compiler-owned stable semantic identity values that cross compiler and build stages.
//!
//! WHAT: owns the portable, hashable, cross-build identity values for source packages, canonical
//! module origins and exported declarations. These values are the stable semantic identity
//! contract used by later exported-declaration identity, public-interface binding and
//! cross-module call targets. The dense `ModuleId` and identity table remain Stage 0-owned and
//! live in `build_system::create_project_modules::module_identity`; this module owns only the
//! portable value types those dense handles refer to.
//! WHY: the compiler owns semantic identity. Stage 0 owns discovery, the dense assignment table
//! and structural ancestry, but the cross-build identity values must not be build-local. Moving
//! the value types here keeps one owner for the cross-stage identity vocabulary so later phases
//! embed stable origins without reaching into the build system and without leaking process-local
//! IDs, source files, declaration order or export aliases into identity.
//!
//! Boundary: reusable evidence identity is deliberately not owned here. Evidence identity needs
//! canonical target-type and trait/evidence semantics that a later phase owns, so this module
//! does not invent a string-based or placeholder evidence key.

use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalEvidenceIdentity, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use obver_parser::{Version, VersionDiagnostic};

use std::borrow::Cow;
use std::cmp::Ordering;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Stable declaration target for one generated generic function.
///
/// Public generics retain their consumer-visible origin. Private generics use the same
/// artefact-scoped executable identity as other private call targets, so they remain resolvable
/// without acquiring a public interface identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum GeneratedDeclarationIdentity {
    Public(OriginFunctionId),
    ModulePrivate(ModulePrivateExecutableIdentity),
}

impl GeneratedDeclarationIdentity {
    pub(crate) fn module_origin(&self) -> &StableModuleOriginIdentity {
        match self {
            Self::Public(origin) => origin.module_origin(),
            Self::ModulePrivate(identity) => identity.module_origin(),
        }
    }

    pub(crate) fn defining_name(&self) -> &str {
        match self {
            Self::Public(origin) => origin.defining_name(),
            Self::ModulePrivate(identity) => identity.defining_name(),
        }
    }
}

/// Stable identity for one concrete generated generic function.
///
/// One module's generated transaction deduplicates this exact declaration/type/evidence tuple
/// across requesters, against the published set the build system supplies. Call locations and
/// requester modules remain diagnostic context and never affect identity.
#[derive(Clone, Debug)]
pub(crate) struct GeneratedFunctionIdentity(Arc<GeneratedFunctionKey>);

#[derive(Debug)]
struct GeneratedFunctionKey {
    declaration: GeneratedDeclarationIdentity,
    type_arguments: Box<[CanonicalTypeIdentity]>,
    evidence: Box<[CanonicalEvidenceIdentity]>,
    /// Projection already measured these trees. Ancestry uses the scalar sizes, not the trees.
    type_argument_sizes: Box<[usize]>,
}

impl GeneratedFunctionIdentity {
    #[cfg(test)]
    pub(crate) fn new(
        declaration: GeneratedDeclarationIdentity,
        type_arguments: Box<[CanonicalTypeIdentity]>,
        evidence: Box<[CanonicalEvidenceIdentity]>,
    ) -> Self {
        let sizes = type_arguments
            .iter()
            .map(CanonicalTypeIdentity::node_count)
            .collect();
        Self::from_projection(declaration, type_arguments, evidence, sizes)
    }

    pub(crate) fn from_projection(
        declaration: GeneratedDeclarationIdentity,
        type_arguments: Box<[CanonicalTypeIdentity]>,
        evidence: Box<[CanonicalEvidenceIdentity]>,
        type_argument_sizes: Box<[usize]>,
    ) -> Self {
        Self(Arc::new(GeneratedFunctionKey {
            declaration,
            type_arguments,
            evidence,
            type_argument_sizes,
        }))
    }

    pub(crate) fn declaration(&self) -> &GeneratedDeclarationIdentity {
        &self.0.declaration
    }

    pub(crate) fn type_arguments(&self) -> &[CanonicalTypeIdentity] {
        &self.0.type_arguments
    }

    pub(crate) fn evidence(&self) -> &[CanonicalEvidenceIdentity] {
        &self.0.evidence
    }

    pub(crate) fn type_argument_sizes(&self) -> &[usize] {
        &self.0.type_argument_sizes
    }

    fn key(
        &self,
    ) -> (
        &GeneratedDeclarationIdentity,
        &[CanonicalTypeIdentity],
        &[CanonicalEvidenceIdentity],
    ) {
        (self.declaration(), self.type_arguments(), self.evidence())
    }
}

impl PartialEq for GeneratedFunctionIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.key() == other.key()
    }
}

impl Eq for GeneratedFunctionIdentity {}

impl Hash for GeneratedFunctionIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl PartialOrd for GeneratedFunctionIdentity {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for GeneratedFunctionIdentity {
    fn cmp(&self, other: &Self) -> Ordering {
        if Arc::ptr_eq(&self.0, &other.0) {
            return Ordering::Equal;
        }
        self.key().cmp(&other.key())
    }
}

/// Artefact-scoped identity for an executable that is not part of a public interface.
///
/// Private executables remain resolvable by generated sidecars without acquiring a public
/// [`OriginFunctionId`]. The declaring source binds the identity to its defining artefact scope,
/// while the optional receiver path keeps same-named methods on distinct module-private receiver
/// surfaces disjoint. The receiver path is artefact-local by design: private source nominals do
/// not acquire a public [`OriginTypeId`] merely so their methods can be called from a generated
/// sidecar. Generated sidecars retain the declaring implementation compatibility fingerprint
/// separately because compatibility and executable identity have different owners.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ModulePrivateExecutableIdentity {
    module_origin: StableModuleOriginIdentity,
    declaring_source: String,
    category: ModulePrivateExecutableCategory,
    defining_name: String,
    receiver_path: Option<String>,
}

impl ModulePrivateExecutableIdentity {
    pub(crate) fn new(
        module_origin: StableModuleOriginIdentity,
        declaring_source: String,
        category: ModulePrivateExecutableCategory,
        defining_name: String,
        receiver_path: Option<String>,
    ) -> Self {
        Self {
            module_origin,
            declaring_source,
            category,
            defining_name,
            receiver_path,
        }
    }

    pub(crate) fn defining_name(&self) -> &str {
        &self.defining_name
    }

    pub(crate) fn module_origin(&self) -> &StableModuleOriginIdentity {
        &self.module_origin
    }

    pub(crate) fn declaring_source(&self) -> &str {
        &self.declaring_source
    }

    pub(crate) fn receiver_path(&self) -> Option<&str> {
        self.receiver_path.as_deref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ModulePrivateExecutableCategory {
    FreeFunction,
    ReceiverMethod,
    GenericFunction,
}

/// A complete canonical ObVer build identifier, including its optional label.
///
/// Ordering is lexical for deterministic keys only, not ObVer precedence.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ExactPackageBuild(Box<str>);

impl ExactPackageBuild {
    pub(crate) fn parse(spelling: &str) -> Result<Self, VersionDiagnostic> {
        let version = Version::parse(spelling)?;
        Ok(Self(version.to_string().into_boxed_str()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// Owned, hashable, cross-build identity for one source package within one build boundary.
///
/// Includes the exact build for selected external packages. Consumer aliases, filesystem paths
/// and process-local string IDs are not part of the identity.
/// WHY: later exported declaration identities embed the package identity so origin identities
/// remain stable when source moves across machines or checkouts. Identity is never inferred from
/// checkout-directory names or absolute paths.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct StablePackageIdentity {
    origin: PackageOrigin,
    name: StablePackageName,
}

// Keep the common identity as narrow as before: stable origins are embedded in dense borrow
// analysis rows. Only selected identities need a shared, separately allocated build.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum StablePackageName {
    Unversioned(Box<str>),
    Exact(Arc<ExactPackageName>),
}

#[derive(Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct ExactPackageName {
    name: String,
    build: ExactPackageBuild,
}

impl StablePackageIdentity {
    /// Project-local package identity for the project graph, from the configured project name.
    ///
    /// The configured name is preserved exactly as supplied. Validation of empty or malformed
    /// project names belongs to config/bootstrap owners and is intentionally not added here.
    pub(crate) fn project_local(project_name: &str) -> Self {
        Self {
            origin: PackageOrigin::ProjectLocal,
            name: StablePackageName::Unversioned(project_name.into()),
        }
    }

    /// Stable identity for one source-package compilation boundary.
    ///
    /// WHAT: builds the package identity from the registry's `PackageOrigin` and the package's
    /// package prefix. The package prefix is the portable `@`-stripped spelling (for example
    /// `"core/html"` or a project-local `"helper"`), so two packages with the same prefix but
    /// different origins remain distinct, and the same logical package resolves to the same
    /// identity across checkout roots.
    /// WHY: each source-package boundary owns its own `SourceTreeIndex` with boundary-local
    /// `SourceId`/`ModuleId` values. The stable package identity is the only cross-boundary
    /// value those dense handles refer to, so it must be derivable from registry facts rather
    /// than the configured project name or an absolute path.
    pub(crate) fn source_package(origin: PackageOrigin, package_prefix: &str) -> Self {
        Self {
            origin,
            name: StablePackageName::Unversioned(package_prefix.into()),
        }
    }

    /// A selected external source package, using its declared canonical name rather than an alias.
    pub(crate) fn external_package(name: String, build: ExactPackageBuild) -> Self {
        Self {
            origin: PackageOrigin::Dependency,
            name: StablePackageName::Exact(Arc::new(ExactPackageName { name, build })),
        }
    }

    /// Stable identity for one binding-backed package.
    ///
    /// Binding packages retain their exact canonical dependency path, including the leading `@`,
    /// because that path and the package origin together identify the builder-supplied semantic
    /// interface across independent registry constructions.
    pub(crate) fn binding(origin: PackageOrigin, canonical_package_path: &str) -> Self {
        Self {
            origin,
            name: StablePackageName::Unversioned(canonical_package_path.into()),
        }
    }

    /// The package origin classification.
    pub(crate) fn origin(&self) -> PackageOrigin {
        self.origin
    }

    /// The canonical package/project name spelling.
    pub(crate) fn name(&self) -> &str {
        match &self.name {
            StablePackageName::Unversioned(name) => name,
            StablePackageName::Exact(package) => &package.name,
        }
    }

    pub(crate) fn exact_build(&self) -> Option<&ExactPackageBuild> {
        match &self.name {
            StablePackageName::Unversioned(_) => None,
            StablePackageName::Exact(package) => Some(&package.build),
        }
    }

    /// The canonical boundary key, not the consumer's source-visible import root.
    ///
    /// `#` is forbidden in builder registrations, so even their arbitrary `::` spellings
    /// cannot collide with exact source-package keys.
    pub(crate) fn source_package_key(&self) -> Cow<'_, str> {
        match self.exact_build() {
            Some(build) => Cow::Owned(format!("#{}::{}", self.name(), build.as_str())),
            None => Cow::Borrowed(self.name()),
        }
    }

    /// Encode the entire identity as a portable mount with bounded components.
    ///
    /// Oversized encodings have disjoint roots and are length-framed so one package's mount
    /// cannot be an ancestor of another.
    pub(crate) fn portable_mount_path(&self) -> PathBuf {
        const MAX_COMPONENT: usize = 128;
        let origin = self.origin_tag();
        let name = self.name();
        let build = self.exact_build().map(ExactPackageBuild::as_str);
        let build_capacity = build.map_or(0, |build| 1 + build.len() * 2);
        let capacity = origin.len() + 2 + name.len() * 2 + build_capacity;

        if let Some(build) = build
            && capacity > MAX_COMPONENT
        {
            // The two byte lengths fix the component count and the name/build boundary. Keep
            // the canonical ASCII build verbatim rather than doubling its contribution to
            // the full filesystem path.
            let mut path = PathBuf::from(format!("exact-{origin}-{}-{}", name.len(), build.len()));
            let mut component = String::with_capacity(MAX_COMPONENT);
            push_mount_name(&mut path, &mut component, name, MAX_COMPONENT);
            for chunk in build.as_bytes().chunks(MAX_COMPONENT - 2) {
                // The numeric prefix (the only part with dots) is shorter than a chunk.
                // Prefix each fragment so a label suffix like `con` is also portable.
                component.push_str("v-");
                component.push_str(std::str::from_utf8(chunk).expect("canonical ObVer is ASCII"));
                path.push(&component);
                component.clear();
            }
            return path;
        }

        let mut component = String::with_capacity(capacity);
        component.push_str(origin);
        component.push_str("-p");
        append_mount_hex(&mut component, name.as_bytes());
        if let Some(build) = build {
            component.push('-');
            append_mount_hex(&mut component, build.as_bytes());
        }
        if component.len() <= MAX_COMPONENT {
            return PathBuf::from(component);
        }
        let mut path = PathBuf::from(format!("long-{}", component.len()));
        for chunk in component.as_bytes().chunks(MAX_COMPONENT) {
            path.push(std::str::from_utf8(chunk).expect("hex package encoding is ASCII"));
        }
        path
    }

    pub(crate) fn origin_tag(&self) -> &'static str {
        match self.origin {
            PackageOrigin::Core => "core",
            PackageOrigin::Builder => "builder",
            PackageOrigin::ProjectLocal => "project-local",
            PackageOrigin::Dependency => "dependency",
        }
    }
}

fn append_mount_hex(component: &mut String, bytes: &[u8]) {
    for byte in bytes {
        let _ = write!(component, "{byte:02x}");
    }
}

/// Encode the identifier's scalar values without filesystem casefold or normalization. ASCII
/// identifier characters take seven bits; other scalars use a prefix and an 11-, 16- or 21-bit
/// value. At most seven bits per UTF-8 byte leaves room for asset names and the output root.
fn push_mount_name(path: &mut PathBuf, component: &mut String, name: &str, max_component: usize) {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    component.push_str("n-");
    let mut push_symbol = |symbol: u8| {
        if component.len() == max_component {
            path.push(&component);
            component.clear();
            component.push_str("n-");
        }
        component.push(char::from(symbol));
    };

    // The disjoint leading bit patterns are 0, 10, 110 and 111. The mount header's UTF-8
    // byte count distinguishes the real identifier from any final zero padding.
    let mut bits = 0u32;
    let mut remaining = 0;
    for character in name.chars() {
        let scalar = u32::from(character);
        let (code, width) = match character {
            'a'..='z' => (scalar - u32::from('a'), 7),
            'A'..='Z' => (26 + scalar - u32::from('A'), 7),
            '0'..='9' => (52 + scalar - u32::from('0'), 7),
            '_' => (62, 7),
            _ if scalar < (1 << 11) => ((0b10 << 11) | scalar, 13),
            _ if scalar < (1 << 16) => ((0b110 << 16) | scalar, 19),
            _ => ((0b111 << 21) | scalar, 24),
        };
        bits = (bits << width) | code;
        remaining += width;
        while remaining >= 5 {
            remaining -= 5;
            push_symbol(ALPHABET[((bits >> remaining) & 31) as usize]);
        }
    }
    if remaining != 0 {
        push_symbol(ALPHABET[((bits << (5 - remaining)) & 31) as usize]);
    }
    path.push(&component);
    component.clear();
}

/// The structural role of one canonical module origin.
///
/// `Normal` (`@mod.moth`) is the API-only normal facade. `Support` (`@package.moth`) is the
/// scoped support or external package facade. Both are the only public interface roles. `Entry`
/// (`@entry.moth`) is the executable entry root: it owns the implicit `start`, root runtime and
/// direct output, and it never publishes a public interface. `Shared` is the role-neutral
/// defining origin for helper files that are owned once by a structural directory module and may
/// be reached by every root. `SyntheticProjectContext` is retained only for the synthetic
/// `@project` context; it has no filesystem or graph meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ModuleRootRole {
    Normal,
    Support,
    Entry,
    Shared,
    SyntheticProjectContext,
}

/// One structural module's fixed role-keyed root inventory.
///
/// WHAT: stores at most one root value per authored special role. Stage 0 uses it with canonical
///       `PathBuf` roots, while the prepared inputs and header options use the same type with
///       `SourceId` identities so file roles come from membership rather than filename spelling.
/// WHY: a rooted directory is one structural module with up to three separate root scopes. One
///      small fixed inventory keeps the roles visible, gives the preparation anchor one
///      deterministic owner, and prevents parallel normal/support/entry fields from drifting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ModuleRootFiles<T> {
    pub(crate) normal: Option<T>,
    pub(crate) support: Option<T>,
    pub(crate) entry: Option<T>,
}

impl<T> Default for ModuleRootFiles<T> {
    fn default() -> Self {
        Self {
            normal: None,
            support: None,
            entry: None,
        }
    }
}

impl<T> ModuleRootFiles<T> {
    pub(crate) fn new(normal: Option<T>, support: Option<T>, entry: Option<T>) -> Self {
        Self {
            normal,
            support,
            entry,
        }
    }

    pub(crate) fn get(&self, role: ModuleRootRole) -> Option<&T> {
        match role {
            ModuleRootRole::Normal => self.normal.as_ref(),
            ModuleRootRole::Support => self.support.as_ref(),
            ModuleRootRole::Entry => self.entry.as_ref(),
            ModuleRootRole::Shared | ModuleRootRole::SyntheticProjectContext => None,
        }
    }

    /// The one deterministic root selected to anchor preparation: normal, then support, then
    /// entry. The anchor carries no semantic authority beyond preparing the structural module.
    pub(crate) fn preparation_anchor(&self) -> Option<&T> {
        self.present().next().map(|(_, root)| root)
    }

    /// Present roots in the fixed normal, support, entry order.
    pub(crate) fn present(&self) -> impl Iterator<Item = (ModuleRootRole, &T)> {
        [
            (ModuleRootRole::Normal, self.normal.as_ref()),
            (ModuleRootRole::Support, self.support.as_ref()),
            (ModuleRootRole::Entry, self.entry.as_ref()),
        ]
        .into_iter()
        .filter_map(|(role, root)| root.map(|root| (role, root)))
    }

    /// One inventory holding only the given role's value.
    ///
    /// A shared or synthetic role has no root slot, so its value is not retained. Synthetic
    /// single-file modules use this to place an explicitly selected root in its authored slot.
    pub(crate) fn single(role: ModuleRootRole, value: T) -> Self {
        match role {
            ModuleRootRole::Normal => Self::new(Some(value), None, None),
            ModuleRootRole::Support => Self::new(None, Some(value), None),
            ModuleRootRole::Entry => Self::new(None, None, Some(value)),
            ModuleRootRole::Shared | ModuleRootRole::SyntheticProjectContext => Self::default(),
        }
    }

    /// The structural role of a module's package-facing public surface: support when present,
    /// otherwise normal.
    ///
    /// This fallback describes ordinary structural modules and project package surfaces. A
    /// registered Moth-source package always requires its support facade, so normal-only package
    /// roots never reach this selection. An entry-only inventory reports `None` because an entry
    /// root publishes no facade.
    pub(crate) fn public_surface_role(&self) -> Option<ModuleRootRole> {
        if self.support.is_some() {
            Some(ModuleRootRole::Support)
        } else if self.normal.is_some() {
            Some(ModuleRootRole::Normal)
        } else {
            None
        }
    }

    /// The role of the preparation anchor root, absent when the inventory holds no root.
    #[cfg(test)]
    pub(crate) fn anchor_role(&self) -> Option<ModuleRootRole> {
        self.present().next().map(|(role, _)| role)
    }

    pub(crate) fn into_parts(self) -> (Option<T>, Option<T>, Option<T>) {
        (self.normal, self.support, self.entry)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.normal.is_none() && self.support.is_none() && self.entry.is_none()
    }
}

/// Owned, hashable, cross-build origin identity for one canonical module.
///
/// WHAT: derives a stable module origin from the owning [`StablePackageIdentity`], the canonical
/// portable logical module path (forward-slash logical spelling, including the empty entry-root
/// path) and the [`ModuleRootRole`]. It stores no `PathBuf`, `StringId`, `PathId`, dense
/// `ModuleId` or absolute filesystem path, so identity is stable across checkout roots,
/// traversal order, cosmetic root-filename suffixes and the ordinary source file that contains
/// a declaration.
/// WHY: later exported declaration identities embed this module origin identity. Keeping the
/// dense `ModuleId` as the build-local handle prevents process-local indexes from leaking across
/// module boundaries or into persistent artefacts.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct StableModuleOriginIdentity {
    package: StablePackageIdentity,
    logical_module_path: String,
    role: ModuleRootRole,
}

impl StableModuleOriginIdentity {
    /// Construct the stable origin for the synthetic project-global context.
    ///
    /// Project globals have no source file or filesystem-backed module root. The reserved
    /// `project-globals` logical marker keeps this synthetic origin distinct from every
    /// filesystem root surface, whose logical path is empty at the selected root.
    pub(crate) fn project_context(package: StablePackageIdentity) -> Self {
        Self {
            package,
            logical_module_path: "project-globals".to_owned(),
            role: ModuleRootRole::SyntheticProjectContext,
        }
    }

    /// Build the cross-build identity from a base-relative logical module path.
    ///
    /// `relative_logical_path` is the `PathBuf` produced by stripping the canonical root
    /// directory against its base (the entry root). It is
    /// converted to a portable forward-slash spelling so the identity is self-contained and
    /// platform-independent.
    ///
    /// Only normal relative components are accepted. `CurDir`, `ParentDir`, `RootDir`, `Prefix`
    /// and non-UTF-8 components are rejected through an internal `InfrastructureFailure` so two invalid
    /// inputs can never collapse to the same stable identity. Stage 0's earlier UTF-8 and
    /// base-relative validation makes these invariant failures, but the constructor remains
    /// total rather than panicking.
    pub(crate) fn from_relative_logical_path(
        package: StablePackageIdentity,
        relative_logical_path: &Path,
        role: ModuleRootRole,
    ) -> Result<Self, InfrastructureFailure> {
        Ok(Self {
            package,
            logical_module_path: portable_relative_logical_path_from(relative_logical_path)?,
            role,
        })
    }

    /// Construct a stable module origin from already-portable spelling inputs.
    ///
    /// Compiler-internal helper for tests and later phases that already hold the portable
    /// spelling and the owned package identity. Production Stage 0 construction goes through
    /// [`StableModuleOriginIdentity::from_relative_logical_path`].
    #[cfg(test)]
    pub(crate) fn from_portable_path(
        package: StablePackageIdentity,
        logical_module_path: String,
        role: ModuleRootRole,
    ) -> Self {
        Self {
            package,
            logical_module_path,
            role,
        }
    }

    /// The owning stable package identity.
    pub(crate) fn package(&self) -> &StablePackageIdentity {
        &self.package
    }

    /// The canonical portable logical module path spelling (forward slashes, empty for the
    /// entry root).
    pub(crate) fn logical_module_path(&self) -> &str {
        &self.logical_module_path
    }

    /// The structural root role.
    pub(crate) fn role(&self) -> ModuleRootRole {
        self.role
    }

    /// Rebind the same package and logical module path to one surface role.
    ///
    /// WHAT: preserves the stable package and module path while selecting the normal, support or
    ///       role-neutral shared origin of the same structural directory.
    /// WHY: one paired semantic compilation holds the active normal origin and needs the matching
    ///      origin for declarations authored in the support root or a shared helper.
    pub(crate) fn with_role(&self, role: ModuleRootRole) -> Self {
        Self {
            package: self.package.clone(),
            logical_module_path: self.logical_module_path.clone(),
            role,
        }
    }

    /// Whether two origins belong to the same rooted directory module.
    ///
    /// A shared helper origin and a root-qualified origin at the same package and logical module
    /// path belong to one structural module. Two different root surfaces do not: a normal and a
    /// support origin at the same path remain isolated scopes.
    pub(crate) fn is_same_structural_module(&self, other: &Self) -> bool {
        if self == other {
            return true;
        }
        if self.package != other.package || self.logical_module_path != other.logical_module_path {
            return false;
        }
        self.role == ModuleRootRole::Shared || other.role == ModuleRootRole::Shared
    }
}

/// Convert a base-relative logical path into a portable forward-slash spelling.
///
/// The empty path yields the empty string (valid for the entry-root module origin); deeper
/// normal components are joined with `/`. Only normal relative components are accepted.
/// `CurDir`, `ParentDir`, `RootDir` and `Prefix` components are rejected through an internal
/// `InfrastructureFailure` so two invalid inputs cannot collapse to the same stable identity. Stage 0
/// traversal already rejects non-UTF-8 path components through structured diagnostics, so a
/// non-UTF-8 normal component here is a proven internal invariant; it is still surfaced as an
/// explicit `InfrastructureFailure` rather than a panic.
pub(crate) fn portable_relative_logical_path_from(
    relative: &Path,
) -> Result<String, InfrastructureFailure> {
    let mut spelling = String::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => {
                let name = name.to_str().ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                        "stable relative logical path component {name:?} in {relative:?} is not \
                        UTF-8; Stage 0 rejects non-UTF-8 path components before identity \
                        construction, so this is an internal invariant violation"
                    ))
                })?;
                if !spelling.is_empty() {
                    spelling.push('/');
                }
                spelling.push_str(name);
            }
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "stable logical path {relative:?} contains an invalid component \
                     {component:?}; only normal relative components are permitted, so two invalid \
                     inputs cannot collapse to the same stable identity"
                    ),
                ));
            }
        }
    }
    Ok(spelling)
}

/// Owned, hashable, cross-build identity for one owned supported source file.
///
/// WHAT: derives a stable owned-source identity from the owning module's
/// [`StableModuleOriginIdentity`] and the module-relative logical source file path (portable
/// forward-slash spelling, including the root filename). It stores no `PathBuf`, `StringId`,
/// `PathId`, dense `SourceId`, traversal index, `SourceDatabase` or absolute filesystem path,
/// so identity is stable across checkout roots and traversal order. The module-relative source
/// path intentionally includes the actual root filename, so renaming the root file (for example
/// `@entry.moth` to `@mod.moth`) changes the owned-source identity even though the module origin
/// remains stable.
/// WHY: the source tree index records this identity as the logical identity of every owned source
/// file (`SourceLogicalIdentity::Owned`). Keeping the dense
/// build-local handles and absolute paths out prevents process-local indexes from leaking across
/// module boundaries or into persistent artefacts. Identity changes when the module origin or the
/// module-relative source file path changes, and is otherwise independent of checkout root.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct StableOwnedSourceIdentity {
    module_origin: StableModuleOriginIdentity,
    relative_source_path: String,
}

impl StableOwnedSourceIdentity {
    /// Build the cross-build owned-source identity from a module-relative logical source path.
    ///
    /// `relative_source_path` is the path of the source file relative to its owning module root
    /// directory, including the root filename. It is validated by the same portable-component
    /// rules as the module origin path: only normal relative UTF-8 components are accepted, so
    /// `CurDir`, `ParentDir`, `RootDir`, `Prefix` and non-UTF-8 components surface as an internal
    /// `InfrastructureFailure` rather than panicking or collapsing two invalid inputs to one identity.
    /// Stage 0 traversal already rejects non-UTF-8 source names through structured diagnostics,
    /// so a non-UTF-8 component here is an internal invariant violation surfaced explicitly.
    /// An owned source identity always includes a filename, so an empty relative source path is
    /// rejected through an internal `InfrastructureFailure` rather than collapsing to the entry-root
    /// module's empty path spelling.
    pub(crate) fn from_relative_source_path(
        module_origin: StableModuleOriginIdentity,
        relative_source_path: &Path,
    ) -> Result<Self, InfrastructureFailure> {
        if relative_source_path.as_os_str().is_empty() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "stable owned-source identity cannot be constructed from an empty relative source \
                 path; an owned source identity always includes a filename",
            ));
        }
        Ok(Self {
            module_origin,
            relative_source_path: portable_relative_logical_path_from(relative_source_path)?,
        })
    }

    /// The owning module origin identity.
    pub(crate) fn module_origin(&self) -> &StableModuleOriginIdentity {
        &self.module_origin
    }

    /// The canonical portable module-relative source file path spelling (forward slashes,
    /// including the root filename).
    pub(crate) fn relative_source_path(&self) -> &str {
        &self.relative_source_path
    }
}

/// The semantic category of one exported source type that receives a stable origin identity.
///
/// Custom Types and transparent aliases with the same name are distinct declarations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum OriginTypeCategory {
    Custom,
    TransparentAlias,
}

/// One semantic step from a Custom Type to a declaration-owned anonymous field type.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum CustomTypeMemberRouteSegment {
    CommonField(String),
    VariantField { variant: String, field: String },
}

/// The stable declaration or concrete generated materialisation owning a const literal.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ConstSiteOwner {
    Declaration(OriginDeclarationId),
    PrivateConstant {
        source: StableOwnedSourceIdentity,
        name: String,
    },
    GeneratedFunction(GeneratedFunctionIdentity),
}

/// Stable semantic location within one kind of constant site, not a source offset.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ConstSiteOrigin {
    pub(crate) owner: ConstSiteOwner,
    /// Literal postorder for anonymous types; lexical `from` rank for typed defaults.
    pub(crate) ordinal: u32,
}

/// Distinguishes a free function from a receiver method for stable function origin identity.
///
/// Receiver methods are not independent namespace exports: they live on their receiver type's
/// surface. A method exported on a receiver surface still needs a stable function origin, so the
/// `Receiver` variant carries the receiver's [`OriginTypeId`] behind indirection so ordinary free
/// function identities do not inherit another complete module/type identity in their inline
/// footprint. Two methods named `run` on distinct receiver types remain distinct. This is the
/// sole authoritative receiver state: inconsistent function/receiver combinations are unrepresentable.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum FunctionOriginKind {
    Free,
    Receiver(Box<OriginTypeId>),
}

/// Only hidden roots require a site. Two helpers can each own a private `State`,
/// whereas a published name must remain stable when its declaration moves between files.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum HiddenTypeSite {
    Literal(ConstSiteOrigin),
    Private(StableOwnedSourceIdentity),
}

/// Stable declaration identity for an interface type, not a grant of name visibility.
/// Inline children inherit the root's identity, including its site when hidden.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct OriginTypeId {
    // Member paths and generic applications clone their origin. Share the immutable
    // module key rather than embedding its strings in every canonical type and call port.
    module_origin: std::sync::Arc<StableModuleOriginIdentity>,
    defining_name: String,
    category: OriginTypeCategory,
    member_route: Vec<CustomTypeMemberRouteSegment>,
    site: Option<Arc<HiddenTypeSite>>,
}

impl OriginTypeId {
    /// Construct the stable origin identity for one exported source type.
    pub(crate) fn new(
        module_origin: StableModuleOriginIdentity,
        defining_name: String,
        category: OriginTypeCategory,
    ) -> Self {
        Self {
            module_origin: module_origin.into(),
            defining_name,
            category,
            member_route: Vec::new(),
            site: None,
        }
    }

    /// A private declaration reachable through stored representation, never a binding.
    pub(crate) fn from_private_source(source: StableOwnedSourceIdentity, name: String) -> Self {
        Self {
            module_origin: source.module_origin().clone().into(),
            defining_name: name,
            category: OriginTypeCategory::Custom,
            member_route: Vec::new(),
            site: Some(Arc::new(HiddenTypeSite::Private(source))),
        }
    }

    /// Construct a hidden type owned by one required-const literal site.
    pub(crate) fn from_const_site(site: ConstSiteOrigin) -> Self {
        let (module_origin, defining_name) = match &site.owner {
            ConstSiteOwner::Declaration(owner) => (owner.module_origin(), owner.defining_name()),
            ConstSiteOwner::PrivateConstant { source, name } => {
                (source.module_origin(), name.as_str())
            }
            ConstSiteOwner::GeneratedFunction(owner) => (
                owner.declaration().module_origin(),
                owner.declaration().defining_name(),
            ),
        };
        Self {
            module_origin: module_origin.clone().into(),
            defining_name: defining_name.to_owned(),
            category: OriginTypeCategory::Custom,
            member_route: Vec::new(),
            site: Some(Arc::new(HiddenTypeSite::Literal(site))),
        }
    }

    /// The required-const literal site, absent for a named declaration.
    pub(crate) fn const_site(&self) -> Option<&ConstSiteOrigin> {
        match self.site.as_deref()? {
            HiddenTypeSite::Literal(site) => Some(site),
            HiddenTypeSite::Private(_) => None,
        }
    }

    pub(crate) fn private_source(&self) -> Option<&StableOwnedSourceIdentity> {
        match self.site.as_deref()? {
            HiddenTypeSite::Private(source) => Some(source),
            HiddenTypeSite::Literal(_) => None,
        }
    }

    pub(crate) fn is_hidden(&self) -> bool {
        self.site.is_some() || !self.member_route.is_empty()
    }

    /// A declaration's inline children share its generic parameter slots.
    pub(crate) fn named_owner(&self) -> Self {
        Self {
            module_origin: Arc::clone(&self.module_origin),
            defining_name: self.defining_name.clone(),
            category: self.category,
            site: self.site.clone(),
            member_route: Vec::new(),
        }
    }

    /// Append a semantic member step without introducing a source-visible binding.
    pub(crate) fn with_member(&self, member: CustomTypeMemberRouteSegment) -> Self {
        let mut origin = self.clone();
        origin.member_route.push(member);
        origin
    }

    /// The ordered route from the named declaration to this hidden type.
    pub(crate) fn member_route(&self) -> &[CustomTypeMemberRouteSegment] {
        &self.member_route
    }

    /// The owning module origin identity.
    pub(crate) fn module_origin(&self) -> &StableModuleOriginIdentity {
        &self.module_origin
    }

    /// The exact defining declaration name.
    pub(crate) fn defining_name(&self) -> &str {
        &self.defining_name
    }

    /// The semantic source type category.
    pub(crate) fn category(&self) -> OriginTypeCategory {
        self.category
    }
}

/// Owned, hashable, cross-build origin identity for one exported function.
///
/// WHAT: derives a stable function origin from the owning [`StableModuleOriginIdentity`], the
/// exact defining declaration name and the sole [`FunctionOriginKind`], which embeds the receiver
/// type identity for a method. It stores no `StringId`, `PathId`, `SourceId`, source
/// location, ordinary source-file path, declaration order, export alias or dense build-local ID.
/// WHY: identifies stable cross-module source call targets so a free function and a method of the
/// same name are distinct, and renaming a function or moving it between modules alters identity
/// while reordering and aliasing do not. Binding-backed external call identities are a separate
/// target class owned by a later phase, not this origin.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct OriginFunctionId {
    module_origin: StableModuleOriginIdentity,
    defining_name: String,
    kind: FunctionOriginKind,
}

impl OriginFunctionId {
    /// Construct the stable origin identity for one exported free function.
    ///
    /// Compiler-internal: only declarations admitted to a consumer-visible or exported surface
    /// receive an origin ID. Private functions remain without origin IDs by policy.
    pub(crate) fn new_free(
        module_origin: StableModuleOriginIdentity,
        defining_name: String,
    ) -> Self {
        Self {
            module_origin,
            defining_name,
            kind: FunctionOriginKind::Free,
        }
    }

    /// Construct the stable origin identity for one exported receiver method.
    ///
    /// `receiver` is the stable [`OriginTypeId`] of the receiver type. Compiler-internal: only
    /// methods admitted to a receiver surface that is itself consumer-visible or exported receive
    /// an origin ID. A method is not an independent namespace export, but its exported receiver
    /// surface still needs a stable function origin.
    pub(crate) fn new_receiver(
        module_origin: StableModuleOriginIdentity,
        defining_name: String,
        receiver: OriginTypeId,
    ) -> Self {
        Self {
            module_origin,
            defining_name,
            kind: FunctionOriginKind::Receiver(Box::new(receiver)),
        }
    }

    /// The owning module origin identity.
    pub(crate) fn module_origin(&self) -> &StableModuleOriginIdentity {
        &self.module_origin
    }

    /// The exact defining declaration name.
    pub(crate) fn defining_name(&self) -> &str {
        &self.defining_name
    }

    /// Whether this origin is a free function or a receiver method.
    ///
    /// Returns the sole authoritative state: `Free` or `Receiver(Box<OriginTypeId>)`. The receiver
    /// type identity for a method belongs to that variant, not a parallel field.
    pub(crate) fn kind(&self) -> &FunctionOriginKind {
        &self.kind
    }

    /// The stable type origin of the receiver for a method, or `None` for a free function.
    pub(crate) fn receiver(&self) -> Option<&OriginTypeId> {
        match &self.kind {
            FunctionOriginKind::Free => None,
            FunctionOriginKind::Receiver(receiver) => Some(receiver.as_ref()),
        }
    }
}

/// Owned, hashable, cross-build origin identity for one exported constant.
///
/// WHAT: derives a stable constant origin from the owning [`StableModuleOriginIdentity`] and the
/// exact defining declaration name. It stores no `StringId`, `PathId`, `SourceId`, source
/// location, ordinary source-file path, declaration order, export alias or dense build-local ID.
/// WHY: cross-module constant references key off this origin so renaming a constant or moving it
/// between modules alters identity while reordering and aliasing do not.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct OriginConstantId {
    module_origin: StableModuleOriginIdentity,
    defining_name: String,
}

impl OriginConstantId {
    /// Construct the stable origin identity for one exported constant.
    ///
    /// Compiler-internal: only declarations admitted to a consumer-visible or exported surface
    /// receive an origin ID. Private constants remain without origin IDs by policy.
    pub(crate) fn new(module_origin: StableModuleOriginIdentity, defining_name: String) -> Self {
        Self {
            module_origin,
            defining_name,
        }
    }

    /// The owning module origin identity.
    pub(crate) fn module_origin(&self) -> &StableModuleOriginIdentity {
        &self.module_origin
    }

    /// The exact defining declaration name.
    pub(crate) fn defining_name(&self) -> &str {
        &self.defining_name
    }
}

/// Owned, hashable, cross-build origin identity for one exported trait.
///
/// WHAT: derives a stable trait origin from the owning [`StableModuleOriginIdentity`] and the
/// exact defining declaration name. It stores no `StringId`, `PathId`, `SourceId`, source
/// location, ordinary source-file path, declaration order, export alias or dense build-local ID.
/// WHY: cross-module conformance evidence and trait references key off this origin so renaming a
/// trait or moving it between modules alters identity while reordering and aliasing do not.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct OriginTraitId {
    module_origin: StableModuleOriginIdentity,
    defining_name: String,
}

impl OriginTraitId {
    /// Construct the stable origin identity for one exported trait.
    ///
    /// Compiler-internal: only declarations admitted to a consumer-visible or exported surface
    /// receive an origin ID. Private traits remain without origin IDs by policy.
    pub(crate) fn new(module_origin: StableModuleOriginIdentity, defining_name: String) -> Self {
        Self {
            module_origin,
            defining_name,
        }
    }

    /// The owning module origin identity.
    pub(crate) fn module_origin(&self) -> &StableModuleOriginIdentity {
        &self.module_origin
    }

    /// The exact defining declaration name.
    pub(crate) fn defining_name(&self) -> &str {
        &self.defining_name
    }
}

/// Unified stable origin identity for one exported declaration, regardless of category.
///
/// WHAT: a typed sum over the exported declaration origin IDs. It preserves the typed category
/// so a type, function, constant and trait with the same defining name in the same module remain
/// distinct, and so later phases can dispatch over exported declarations without re-parsing.
/// WHY: public-interface binding and exported-symbol tables key over one stable identity value
/// while still distinguishing declaration category. Identity still derives only from module
/// origin, defining name, category and receiver type identity where applicable.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum OriginDeclarationId {
    Function(OriginFunctionId),
    Type(OriginTypeId),
    Constant(OriginConstantId),
    Trait(OriginTraitId),
}

impl OriginDeclarationId {
    /// The owning module origin identity for this declaration.
    pub(crate) fn module_origin(&self) -> &StableModuleOriginIdentity {
        match self {
            OriginDeclarationId::Function(function) => function.module_origin(),
            OriginDeclarationId::Type(type_id) => type_id.module_origin(),
            OriginDeclarationId::Constant(constant) => constant.module_origin(),
            OriginDeclarationId::Trait(trait_id) => trait_id.module_origin(),
        }
    }

    /// The exact defining declaration name.
    ///
    /// WHAT: the authored name of the declaration, independent of any export alias. For a
    /// directly-defined export this equals the public name; for a re-export with an alias it
    /// differs from the public name.
    pub(crate) fn defining_name(&self) -> &str {
        match self {
            OriginDeclarationId::Function(function) => function.defining_name(),
            OriginDeclarationId::Type(type_id) => type_id.defining_name(),
            OriginDeclarationId::Constant(constant) => constant.defining_name(),
            OriginDeclarationId::Trait(trait_id) => trait_id.defining_name(),
        }
    }
}

/// Owned canonical public export route below one facade.
///
/// WHAT: the `/`-joined facade-relative route components. [`Self::ROOT`] is the empty spelling and
///       denotes the facade's own root surface; a nested route is a non-empty canonical spelling
///       such as `forms/validation`.
/// WHY: export bindings cross module and build boundaries, so the route must be owned stable text
///      rather than a `PathId` owned by the preparing module's path table. The route is part of
///      the public binding and therefore participates in interface equality, but it never
///      participates in a declaration's [`OriginDeclarationId`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct PublicExportRoute(String);

impl PublicExportRoute {
    /// The facade root route, where an operand-free `$export` publishes.
    pub(crate) const ROOT: Self = Self(String::new());

    /// Construct a route from the canonical spelling produced by the header path owner.
    ///
    /// Compiler-internal: header preparation has already rejected empty, parent and
    /// extension-bearing spellings, so this stores the validated components unchanged.
    pub(crate) fn from_canonical_spelling(spelling: String) -> Self {
        Self(spelling)
    }

    /// Whether this route names the facade's own root surface.
    pub(crate) fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// The canonical `/`-joined spelling used as an owned lookup key.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// One stable export binding for a public declaration defined directly in the active module root.
///
/// WHAT: maps the exporting module's public route and API name to the stable origin declaration
///       identity for a declaration authored directly in the active module root's public surface.
///       The exporting module is the stable [`StableModuleOriginIdentity`], never a build-local
///       dense `ModuleId`. The route, public name and origin's defining name are self-contained
///       owned strings, never `StringId` or `PathId` values that would not survive the graph
///       table. Direct exports use the defining name; re-exports retain the public alias
///       alongside the original declaration identity.
/// WHY: the compiler design overview's `ExportBinding` contract requires public-interface binding
///      to key over stable module origins and declaration identities. Recording these bindings at
///      the semantic compilation boundary lets later phases consume them without reparsing source
///      or re-deriving identity from donor-local paths.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ExportBinding {
    exporting_module: StableModuleOriginIdentity,
    route: PublicExportRoute,
    public_name: String,
    origin: OriginDeclarationId,
}

impl ExportBinding {
    /// Construct one stable export binding for a directly defined public declaration.
    ///
    /// Compiler-internal: the construction owner in `public_interface::export_projection`
    /// builds these only for declarations admitted to the active module root's public surface,
    /// so the exporting module, route, public name and origin identity are already known to be
    /// consistent.
    pub(crate) fn new(
        exporting_module: StableModuleOriginIdentity,
        route: PublicExportRoute,
        public_name: String,
        origin: OriginDeclarationId,
    ) -> Self {
        Self {
            exporting_module,
            route,
            public_name,
            origin,
        }
    }

    /// The stable identity of the module exporting the declaration.
    pub(crate) fn exporting_module(&self) -> &StableModuleOriginIdentity {
        &self.exporting_module
    }

    /// The public route under which the exporting module exposes the declaration.
    pub(crate) fn route(&self) -> &PublicExportRoute {
        &self.route
    }

    /// The public API name the exporting module exposes the declaration under.
    pub(crate) fn public_name(&self) -> &str {
        &self.public_name
    }

    /// The stable origin identity of the exported declaration.
    pub(crate) fn origin(&self) -> &OriginDeclarationId {
        &self.origin
    }
}
