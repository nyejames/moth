//! Acceptance fixture for the public builder SDK.
//!
//! WHAT: defines a game builder over one source package, one manual host package and one project
//! configuration section, then publishes an artefact from the compiled project.
//! WHY: the SDK must be usable from a crate outside the compiler. This crate depends only on
//! `moth` and names only `moth::builder` and `moth::host`, so a compiler-internal path or a native
//! engine cannot enter the proof unnoticed.

use moth::builder::{
    BuildArtifacts, BuildContext, BuilderDefinition, CompiledEntry, CompiledProject,
    EntryDestination, EntryType, Error, ErrorKind, HostPackage, ProjectBuilder, SchemaField,
    SchemaVariant, SourcePackage, SourceSite, StaticType, StaticTypeKind, StaticValue,
    StaticValueKind, TextPiece,
};
use moth::host::{HostFunction, HostType};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

/// The builder identity the fixture project uses as its configuration section name.
const BUILDER_IDENTITY: &str = "game";

/// The Moth source package the fixture builder installs.
const SOURCE_PACKAGE: &str = "@builder/game/core";

/// The native host package the fixture builder installs.
const HOST_PACKAGE: &str = "@builder/game/platform";

/// The host function the fixture project imports.
const HOST_FUNCTION: &str = "has_prefix";

/// The artefact the fixture publishes while native Wasm compilation is unavailable.
pub const STATUS_ARTEFACT: &str = "game.status";

/// The application key from `ScenarioId.key`. Never a build-local type, row or allocation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ScenarioId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResourceId(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorDef {
    pub id: String,
    pub resource: ResourceId,
    pub role: String,
    pub icon: Option<PathBuf>,
}

fn actor_icon(
    value: StaticValue<'_>,
    output: &mut BuildArtifacts,
) -> Result<Option<PathBuf>, Error> {
    let StaticValueKind::Option(icon) = value.kind() else {
        return Err(Error::build("Expected an optional actor icon."));
    };
    let Some(icon) = icon else {
        return Ok(None);
    };
    let StaticValueKind::Text(text) = icon.kind() else {
        return Err(Error::build("Expected an actor icon URL."));
    };
    let mut pieces = text.pieces();
    let (Some(TextPiece::Resource(origin)), None) = (pieces.next(), pieces.next()) else {
        return Err(catalogue_error(
            "An actor icon needs one tracked resource.".into(),
            icon.site().or_else(|| value.site()),
            None,
        ));
    };
    let path = PathBuf::from("icons")
        .join(origin.package_mount())
        .join(
            origin
                .module_path()
                .ok_or_else(|| Error::build("Expected a module-owned actor icon."))?,
        )
        .join(origin.logical_path());
    output.add_resource(&path, origin)?;
    Ok(Some(path))
}

fn field<'view>(value: StaticValue<'view>, name: &str) -> Result<StaticValue<'view>, Error> {
    value
        .field(name)
        .map(|(_, value)| value)
        .ok_or_else(|| Error::build(format!("Expected catalogue field `{name}`.")))
}

fn plain_text(value: StaticValue<'_>, subject: &str) -> Result<String, Error> {
    let StaticValueKind::Text(text) = value.kind() else {
        return Err(catalogue_error(
            format!("{subject} must be text."),
            value.site(),
            None,
        ));
    };
    let mut key = String::new();
    for piece in text.pieces() {
        let TextPiece::Text(part) = piece else {
            return Err(catalogue_error(
                format!("{subject} cannot contain output locations."),
                value.site(),
                None,
            ));
        };
        key.push_str(part);
    }
    Ok(key)
}

fn reference(value: StaticValue<'_>, name: &str) -> Result<String, Error> {
    plain_text(field(field(value, name)?, "key")?, "Catalogue keys")
}

/// Native data retains the placed icon paths, not compilation-bound resource handles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioCatalogue {
    pub actors: Vec<ActorDef>,
    pub resources: Vec<ResourceId>,
    pub included: Vec<ScenarioId>,
    pub launch: ScenarioId,
}

/// Retain authored order across destinations until forward references can be resolved.
/// Positions are local to validation, never application IDs.
#[derive(Clone, Copy)]
enum Member {
    Actor(usize),
    Resource(usize),
    Scenario(usize),
    Launch,
}

#[derive(PartialEq, Eq, Hash)]
enum DefinitionKey<'a> {
    Actor(&'a str),
    Resource(&'a ResourceId),
    Scenario(&'a ScenarioId),
}

impl ScenarioCatalogue {
    fn read(entry: CompiledEntry<'_>, output: &mut BuildArtifacts) -> Result<Self, Error> {
        let mut schema = CatalogueSchema::default();
        let mut actors = Vec::new();
        let mut resources = Vec::new();
        let mut included = Vec::new();
        let mut launch = None;
        let mut occurrences = Vec::new();
        for fragment in entry.fragments() {
            let Some(name) = fragment.destination() else {
                continue;
            };
            if let Some(receiving_type) = fragment.value_type() {
                schema.check_destination(name, receiving_type)?;
            }
            let value = fragment
                .typed_value()
                .ok_or_else(|| Error::build(format!("Expected typed `{name}`.")))?;
            if name == "start" {
                if !matches!(value.kind(), StaticValueKind::Choice("Scenario")) {
                    return Err(Error::build("Expected a scenario launch."));
                }
                launch = Some(ScenarioId(reference(value, "id")?));
                occurrences.push((Member::Launch, fragment.site()));
                continue;
            }

            let elements = value
                .elements()
                .ok_or_else(|| Error::build(format!("Expected a sequence for `{name}`.")))?;
            occurrences.reserve(elements.len());
            for (index, element) in elements.enumerate() {
                let member = match name {
                    "actors" => {
                        actors.push(ActorDef {
                            id: plain_text(field(element, "id")?, "Catalogue keys")?,
                            resource: ResourceId(reference(element, "resource")?),
                            role: plain_text(field(element, "role")?, "Actor roles")?,
                            icon: actor_icon(field(element, "icon")?, output)?,
                        });
                        Member::Actor(actors.len() - 1)
                    }
                    "resources" => {
                        resources.push(ResourceId(reference(element, "id")?));
                        Member::Resource(resources.len() - 1)
                    }
                    "scenarios" => {
                        included.push(ScenarioId(reference(element, "id")?));
                        Member::Scenario(included.len() - 1)
                    }
                    _ => {
                        return Err(Error::build(format!(
                            "Unknown catalogue sequence `{name}`."
                        )));
                    }
                };
                occurrences.push((member, fragment.element_site(index)));
            }
        }
        let catalogue = Self {
            actors,
            resources,
            included,
            launch: launch.ok_or_else(|| Error::build("Expected a scenario launch."))?,
        };
        catalogue.resolve(&occurrences)?;
        Ok(catalogue)
    }

    fn resolve(&self, occurrences: &[(Member, Option<SourceSite<'_>>)]) -> Result<(), Error> {
        // Index first occurrences only, then diagnose in input order, not hash table order.
        let mut first = HashMap::with_capacity(occurrences.len());
        for &(member, site) in occurrences {
            if let Some((key, index)) = self.definition(member) {
                first.entry(key).or_insert((index, site));
            }
        }

        for &(member, site) in occurrences {
            if let Some((key, index)) = self.definition(member) {
                let (original, related) = first[&key];
                if original != index {
                    let (kind, id) = match key {
                        DefinitionKey::Actor(id) => ("actor", id),
                        DefinitionKey::Resource(id) => ("resource", id.0.as_str()),
                        DefinitionKey::Scenario(id) => ("scenario", id.0.as_str()),
                    };
                    return Err(catalogue_error(
                        format!(
                            "Duplicate {kind} key `{id}` at occurrence {} (first occurrence {}).",
                            index + 1,
                            original + 1
                        ),
                        site,
                        related,
                    ));
                }
            }
            match member {
                Member::Actor(index) => {
                    let actor = &self.actors[index];
                    if !first.contains_key(&DefinitionKey::Resource(&actor.resource)) {
                        return Err(catalogue_error(
                            format!(
                                "Actor `{}` requires resource `{}`: not included in `resources`.",
                                actor.id, actor.resource.0
                            ),
                            site,
                            None,
                        ));
                    }
                }
                Member::Launch if !first.contains_key(&DefinitionKey::Scenario(&self.launch)) => {
                    return Err(catalogue_error(
                        format!(
                            "Unresolved launch scenario `{}`: not included in `scenarios`.",
                            self.launch.0
                        ),
                        site,
                        None,
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn definition(&self, member: Member) -> Option<(DefinitionKey<'_>, usize)> {
        match member {
            Member::Actor(i) => Some((DefinitionKey::Actor(&self.actors[i].id), i)),
            Member::Resource(i) => Some((DefinitionKey::Resource(&self.resources[i]), i)),
            Member::Scenario(i) => Some((DefinitionKey::Scenario(&self.included[i]), i)),
            Member::Launch => None,
        }
    }

    /// Resolve against inclusions, not every constant in the source package.
    pub fn selected(&self) -> Option<&ScenarioId> {
        self.included.iter().find(|id| **id == self.launch)
    }
}

fn catalogue_error<'project>(
    message: String,
    primary: Option<SourceSite<'project>>,
    related: Option<SourceSite<'project>>,
) -> Error {
    match primary {
        Some(site) => Error::build_with_related(message, site, related),
        None => Error::build(message),
    }
}

/// Checks the fixture's persistence contract independently of the values supplied this build.
#[derive(Default)]
struct CatalogueSchema<'project> {
    visited: Vec<StaticType<'project>>,
    pending: Vec<(usize, CatalogueMember<'project>)>,
    path: String,
}

impl<'project> CatalogueSchema<'project> {
    fn check_destination(
        &mut self,
        name: &str,
        receiving_type: StaticType<'project>,
    ) -> Result<(), Error> {
        self.path.clear();
        self.path.push_str(name);
        self.check_type(receiving_type, || None)?;

        while let Some((parent_path_len, member)) = self.pending.pop() {
            self.path.truncate(parent_path_len);
            match member {
                CatalogueMember::Field(field) => {
                    self.path.push('.');
                    self.path.push_str(field.name());
                    self.check_type(field.field_type(), || field.declaration_site())?;
                }
                CatalogueMember::Variant(variant) => {
                    self.path.push_str("::");
                    self.path.push_str(variant.name());
                    self.schedule(variant.fields().map(CatalogueMember::Field));
                }
                CatalogueMember::ContainerChild {
                    segment,
                    data_type,
                    site,
                } => {
                    self.path.push_str(segment);
                    self.check_type(data_type, || site)?;
                }
            }
        }
        Ok(())
    }

    fn check_type(
        &mut self,
        member_type: StaticType<'project>,
        site: impl FnOnce() -> Option<SourceSite<'project>>,
    ) -> Result<(), Error> {
        use StaticTypeKind as Kind;
        let reason = match member_type.kind() {
            Kind::Bool | Kind::Char | Kind::Text | Kind::FixedScalar(_) | Kind::Decimal(_) => {
                return Ok(());
            }
            Kind::Optional(inner) => {
                self.schedule_child("?", inner, site());
                return Ok(());
            }
            Kind::Collection { element, .. } => {
                self.schedule_child("[]", element, site());
                return Ok(());
            }
            Kind::Map { key, value } => {
                let site = site();
                self.schedule_child("{value}", value, site);
                self.schedule_child("{key}", key, site);
                return Ok(());
            }
            Kind::Custom(schema) => {
                if schema.parameters().len() != 0 || schema.arguments().len() != 0 {
                    return Err(self.error(site(), "generic types are not supported"));
                }
                // Schedule every declaration once. Shared types and back edges don't add work.
                for visited in &self.visited {
                    if visited.same_type(member_type)? {
                        return Ok(());
                    }
                }
                self.visited.push(member_type);
                self.schedule(schema.variants().map(CatalogueMember::Variant));
                self.schedule(schema.fields().map(CatalogueMember::Field));
                return Ok(());
            }
            Kind::Range => "ranges are not supported",
            Kind::None => "the standalone None type is not supported",
            Kind::Error => "Error values are not supported",
            Kind::File | Kind::FileMetadata => "file values are not supported",
            Kind::Parameter(_) => "generic parameters are not supported",
            Kind::Callback => "callbacks are not supported",
            Kind::Opaque => "opaque types are not supported",
        };
        Err(self.error(site(), reason))
    }

    fn schedule(&mut self, members: impl Iterator<Item = CatalogueMember<'project>>) {
        // The work stack preserves declaration order without copying the parent path.
        let parent_path_len = self.path.len();
        let first = self.pending.len();
        self.pending
            .extend(members.map(|member| (parent_path_len, member)));
        self.pending[first..].reverse();
    }

    fn schedule_child(
        &mut self,
        segment: &'static str,
        data_type: StaticType<'project>,
        site: Option<SourceSite<'project>>,
    ) {
        self.pending.push((
            self.path.len(),
            CatalogueMember::ContainerChild {
                segment,
                data_type,
                site,
            },
        ));
    }

    fn error(&self, site: Option<SourceSite<'project>>, reason: &str) -> Error {
        let message = format!("Cannot persist catalogue member `{}`: {reason}.", self.path);
        match site {
            Some(site) => Error::build_at(message, site),
            None => Error::build(message),
        }
    }
}

enum CatalogueMember<'project> {
    Field(SchemaField<'project>),
    Variant(SchemaVariant<'project>),
    ContainerChild {
        segment: &'static str,
        data_type: StaticType<'project>,
        site: Option<SourceSite<'project>>,
    },
}

/// What one fixture build observed from the compiled project.
#[derive(Debug, Clone, Default)]
pub struct BuildObservation {
    /// Absent on facade-only builds.
    pub catalogue: Option<ScenarioCatalogue>,
    /// The title the project authored in the builder's configuration section.
    pub title: Option<String>,
    /// The debug overlay the project authored in the builder's configuration section.
    pub debug_overlay: Option<bool>,
    /// The capability failure `compile_wasm` reported, absent when the request succeeded.
    pub wasm_error: Option<Error>,
}

/// A builder that publishes a game artefact for the fixture project.
pub struct GameBuilder {
    package_root: PathBuf,
    observation: RefCell<BuildObservation>,
}

impl GameBuilder {
    /// Creates a builder whose `@builder/game/core` package is installed at `package_root`.
    pub fn new(package_root: impl Into<PathBuf>) -> Self {
        Self {
            package_root: package_root.into(),
            observation: RefCell::new(BuildObservation::default()),
        }
    }

    /// Returns what the last `build` call observed.
    pub fn observation(&self) -> BuildObservation {
        self.observation.borrow().clone()
    }
}

impl ProjectBuilder for GameBuilder {
    type Validated = (Option<ScenarioCatalogue>, BuildArtifacts);

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        let catalogue_type = |name| EntryType::exported(SOURCE_PACKAGE, name);
        BuilderDefinition::new(BUILDER_IDENTITY)
            .source_package(SourcePackage::new(SOURCE_PACKAGE).from_dir(&self.package_root))
            .entry_destination(
                "actors",
                EntryDestination::sequence(catalogue_type("ActorDef")?),
            )
            .entry_destination(
                "resources",
                EntryDestination::sequence(catalogue_type("Resource")?),
            )
            .entry_destination(
                "scenarios",
                EntryDestination::sequence(catalogue_type("Scenario")?),
            )
            .entry_destination(
                "start",
                EntryDestination::value(catalogue_type("Launch")?).required(),
            )
            .host_package(
                HostPackage::new(HOST_PACKAGE).function(
                    HostFunction::new(HOST_FUNCTION)
                        .parameter(HostType::String)
                        .parameter(HostType::String)
                        .returns(HostType::Bool),
                ),
            )
            .config(BUILDER_IDENTITY, |config| {
                config.string("title").required();
                config.bool("debug_overlay").default(false);
            })
            .finish()
    }

    fn validate(&self, project: &CompiledProject) -> Result<Self::Validated, Error> {
        project.require_package()?;
        if project.entry_count() > 1 {
            return Err(Error::build(
                "A game can launch only one catalogue. Select a single entry.",
            ));
        }

        let mut output = BuildArtifacts::new();
        let catalogue = project
            .entries()
            .next()
            .map(|entry| ScenarioCatalogue::read(entry, &mut output))
            .transpose()?;
        Ok((catalogue, output))
    }

    fn build(
        &self,
        project: &CompiledProject,
        (catalogue, mut output): Self::Validated,
        context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        let settings = project.settings();
        let title = settings.string("title").map(str::to_owned);
        let debug_overlay = settings.bool("debug_overlay");
        let package = project.require_package()?;

        let wasm_error = match context.compile_wasm(package) {
            Ok(module) => {
                output.add("game.wasm", module)?;
                None
            }
            // The capability gap is not a build failure. Record that no native module was produced
            // instead of writing a placeholder module.
            Err(error) if error.kind() == ErrorKind::UnsupportedCapability => Some(error),
            Err(error) => return Err(error),
        };

        if let Some(error) = &wasm_error {
            let title = title.as_deref().unwrap_or("<unset>");
            let mut status =
                format!("native_wasm = unavailable\ntitle = {title}\ncause = {error}\n");
            if let Some(catalogue) = &catalogue {
                status.push_str("launch = ");
                status.push_str(&catalogue.launch.0);
                status.push('\n');
            }
            output.add(STATUS_ARTEFACT, status)?;
        }

        *self.observation.borrow_mut() = BuildObservation {
            catalogue,
            title,
            debug_overlay,
            wasm_error,
        };
        Ok(output)
    }
}
