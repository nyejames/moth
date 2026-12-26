//! The complete output plan of one HTML site.
//!
//! WHAT: derives every authored page, interprets each entry's `routes` contribution once and claims
//!       every destination known before lowering.
//! WHY: `check` and `build` must agree on routes, slot meaning and output conflicts, and a conflict
//!      must fail before any backend runs or any resource is read.
//!
//! Planning renders no page, except the short metadata text of the entry's own slots.

use crate::build_system::build::{FileKind, OutputFile, ProjectEntry};
use crate::build_system::output::percent_encode_url_path;
use crate::compiler_frontend::builder_root_slots::ConstFragmentDestination;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidHtmlSlotContributionReason, PreparedFailure,
};
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, PublicFoldedField, PublicFoldedValue,
};
use crate::compiler_frontend::module_compilation::ResolvedConstFragment;
use crate::compiler_frontend::module_compilation::artefact::ResolvedConstFragmentValue;
use crate::compiler_frontend::paths::generated_link::{generated_link_target, is_generated_key};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::{LocalSpan, SourceSpan};
use crate::projects::html_project::document_base::DocumentBase;
use crate::projects::html_project::document_config::{
    HtmlDocumentConfig, parse_html_document_config,
};
use crate::projects::html_project::document_shell::{
    HtmlDocumentShellInput, render_html_document_shell,
};
use crate::projects::html_project::html_slot_plan::{
    HtmlPageMetadata, HtmlSlotPlan, ROUTES_ROOT_SLOT, invalid_slot_contribution,
    plan_html_entry_slots,
};
use crate::projects::html_project::output_plan::{
    CanonicalPageRoute, HtmlRouteOutputPlan, derive_logical_html_path, plan_wasm_output_from_route,
};
use crate::projects::html_project::path_policy::HtmlEntryPathPlan;
use crate::projects::html_project::resource_output_plan::{
    HtmlResourceOutputPlan, OutputProducer, ResourceDiagnosticSite,
};
use crate::projects::html_project::site_links::{check_generated_links, portable_route};
use crate::projects::html_project::structural_url_renderer::StructuralUrlRenderer;
use crate::projects::routing::{
    HtmlSiteConfig, PageUrlStyle, canonical_page_path, parse_html_site_config,
};
use crate::projects::settings::Config;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};

/// Every output which one site is known to write before its entries are lowered.
pub(crate) struct HtmlSitePlan<'a> {
    pub(crate) site_config: HtmlSiteConfig,
    pub(crate) document_config: HtmlDocumentConfig,
    pub(crate) entry_paths: HtmlEntryPathPlan,
    /// One page per entry, in entry order.
    pub(crate) pages: Vec<HtmlEntryPage>,
    /// Generated outputs in entry order, then contribution order.
    pub(crate) generated: Vec<GeneratedOutput<'a>>,
    pub(crate) outputs: HtmlResourceOutputPlan,
}

/// The page one entry compiles to.
pub(crate) struct HtmlEntryPage {
    /// Canonical route projections shared by JS output, Wasm placement and the HTML shell.
    pub(crate) route: CanonicalPageRoute,
    pub(crate) html_path: PathBuf,
    pub(crate) base: DocumentBase,
    pub(crate) slot_plan: HtmlSlotPlan,
}

/// One output described by a `Route` value. It borrows its text from the entry's module.
pub(crate) struct GeneratedOutput<'a> {
    output_path: PathBuf,
    content: GeneratedContent<'a>,
}

enum GeneratedContent<'a> {
    Page {
        route: CanonicalPageRoute,
        title: Option<&'a OwnedFoldedString>,
        body: &'a OwnedFoldedString,
    },
    File(&'a OwnedFoldedString),
}

/// Plan the pages, generated outputs, slots and live resources of every entry.
///
/// `wasm_enabled` adds the companions of a selected Wasm build. `check` has selected no backend, so
/// it plans only what every build shares.
pub(crate) fn plan_html_site<'a>(
    entries: &[ProjectEntry<'a>],
    config: &Config,
    wasm_enabled: bool,
    strings: &mut DiagnosticStringBuilder,
) -> Result<HtmlSitePlan<'a>, PreparedFailure> {
    let site_config = parse_html_site_config(config, strings)
        .map_err(|error| error.into_prepared_failure(strings.strings()))?;
    let document_config = parse_html_document_config(config, strings)
        .map_err(|error| error.into_prepared_failure(strings.strings()))?;
    let entry_paths = HtmlEntryPathPlan::from_config(config)?;
    let mut outputs = HtmlResourceOutputPlan::new(&config.project_name);
    outputs.reserve_toolchain_paths(strings)?;

    // Authored pages claim their paths before any generated output. A conflict then reports the
    // same two sites in the same order, whichever entry was discovered first.
    let mut placements = Vec::with_capacity(entries.len());
    for entry in entries {
        placements.push(claim_entry_page(
            entry,
            &entry_paths,
            wasm_enabled,
            &mut outputs,
            strings,
        )?);
    }

    let mut generated = Vec::new();
    for (entry, (route, _)) in entries.iter().zip(&placements) {
        plan_entry_routes(
            entry,
            route,
            entry_paths.is_directory_build(),
            site_config.page_url_style,
            &mut generated,
            &mut outputs,
            strings,
        )?;
    }

    check_generated_links(
        entries,
        &placements,
        entry_paths.is_directory_build(),
        &outputs,
        strings,
    )?;

    for entry in entries {
        outputs.plan_entry_resources(entry, strings)?;
    }

    let mut pages = Vec::with_capacity(entries.len());
    for (entry, (route, html_path)) in entries.iter().zip(placements) {
        let base = DocumentBase::of_page(&html_path, &site_config);
        let renderer = StructuralUrlRenderer::new(&outputs, &base, &site_config.origin);
        let slot_plan = plan_html_entry_slots(
            entry_fragments(entry)?,
            &renderer,
            entry.source_domain,
            strings,
        )?;
        pages.push(HtmlEntryPage {
            route,
            html_path,
            base,
            slot_plan,
        });
    }

    Ok(HtmlSitePlan {
        site_config,
        document_config,
        entry_paths,
        pages,
        generated,
        outputs,
    })
}

fn entry_fragments<'a>(
    entry: &ProjectEntry<'a>,
) -> Result<&'a [ResolvedConstFragment], InfrastructureFailure> {
    Ok(&entry
        .module
        .metadata
        .require_entry("HTML site planning")?
        .const_top_level_fragments)
}

/// Claim one entry's page, with its companions in a Wasm build, and return where the page goes.
fn claim_entry_page(
    entry: &ProjectEntry<'_>,
    entry_paths: &HtmlEntryPathPlan,
    wasm_enabled: bool,
    outputs: &mut HtmlResourceOutputPlan,
    strings: &mut DiagnosticStringBuilder,
) -> Result<(CanonicalPageRoute, PathBuf), PreparedFailure> {
    let metadata = entry.module.metadata.require_entry("HTML site planning")?;
    // Route semantics are derived here once. JS-only and HTML+Wasm output both consume projections
    // of this value.
    let route = derive_logical_html_path(
        &metadata.entry_point,
        entry_paths.resolved_source_root.as_deref(),
    )?;
    let site = ResourceDiagnosticSite::from_span(
        Some(SourceSpan::new(
            metadata.entry_source,
            LocalSpan::source_start(),
        )),
        entry.source_domain,
    );
    let html_path = if wasm_enabled {
        let HtmlRouteOutputPlan {
            html_path,
            js_path,
            wasm_path,
        } = plan_wasm_output_from_route(&route);
        for (companion, kind) in [(js_path, "JavaScript"), (wasm_path, "Wasm")] {
            if let Some(companion) = companion {
                outputs.claim_output(
                    &companion,
                    OutputProducer::Companion(kind),
                    site.clone(),
                    strings,
                )?;
            }
        }
        html_path
    } else {
        route.logical_html_path.clone()
    };
    outputs.claim_output(&html_path, OutputProducer::EntryPage, site, strings)?;
    Ok((route, html_path))
}

/// Interpret one entry's `routes` contribution and claim each output it describes.
///
/// The compiler already proved the nominal type of every value, so only the meaning of the fields
/// is decided here.
fn plan_entry_routes<'a>(
    entry: &ProjectEntry<'a>,
    parent: &CanonicalPageRoute,
    is_directory_build: bool,
    page_url_style: PageUrlStyle,
    generated: &mut Vec<GeneratedOutput<'a>>,
    outputs: &mut HtmlResourceOutputPlan,
    strings: &mut DiagnosticStringBuilder,
) -> Result<(), PreparedFailure> {
    let mut ordinal = 0;
    for fragment in entry_fragments(entry)? {
        let ConstFragmentDestination::Named(slot) = &fragment.destination else {
            continue;
        };
        if slot.as_str() != ROUTES_ROOT_SLOT {
            continue;
        }
        if !is_directory_build {
            return Err(invalid_slot_contribution(
                ROUTES_ROOT_SLOT,
                InvalidHtmlSlotContributionReason::NeedsDirectoryBuild,
                None,
                fragment.span,
                entry.source_domain,
                strings,
            ));
        }
        let ResolvedConstFragmentValue::Typed(constant) = &fragment.value else {
            return Err(malformed_route("a text contribution").into());
        };
        let elements = constant
            .sited_elements()
            .ok_or_else(|| malformed_route("a contribution without sited values"))?;
        let family = format!("/{}", portable_route(&parent.route_base)?);
        let mut site_path_prefix = percent_encode_url_path(&family);
        if family.len() > 1 {
            site_path_prefix.push('/');
        }
        let mut reader = RouteReader::default();
        for (value, span) in elements {
            ordinal += 1;
            let span = span.or(fragment.span);
            let route = reader.read_route(value)?;
            let key = validated_key(&route, span, entry.source_domain, strings)?;
            let output = place_route(route, key, parent);
            outputs.claim_output(
                &output.output_path,
                OutputProducer::GeneratedRoute {
                    ordinal,
                    key: key.to_owned(),
                },
                ResourceDiagnosticSite::from_span(span, entry.source_domain),
                strings,
            )?;
            let site_path = format!("{site_path_prefix}{}", percent_encode_url_path(key));
            outputs.register_generated_route(
                generated_link_target(&family, key),
                match output.content {
                    GeneratedContent::Page { .. } => {
                        canonical_page_path(&site_path, page_url_style)
                    }
                    GeneratedContent::File(_) => site_path,
                },
            );
            generated.push(output);
        }
    }
    Ok(())
}

/// One `Route` value with its transparent wrappers removed.
struct RouteValue<'a> {
    path: &'a OwnedFoldedString,
    variant: RouteVariant<'a>,
}

enum RouteVariant<'a> {
    Page {
        title: Option<&'a OwnedFoldedString>,
        body: &'a OwnedFoldedString,
    },
    File {
        content: &'a OwnedFoldedString,
    },
}

/// The route's path as a key, or why it can't name an output below its page.
fn validated_key<'a>(
    route: &RouteValue<'a>,
    span: Option<SourceSpan>,
    source_domain: Option<&StablePackageIdentity>,
    strings: &mut DiagnosticStringBuilder,
) -> Result<&'a str, PreparedFailure> {
    let (reason, value) = match route.path {
        OwnedFoldedString::Pieces(_) => {
            (InvalidHtmlSlotContributionReason::UnresolvedRoutePath, None)
        }
        OwnedFoldedString::Text(key) if !is_generated_key(key) => (
            InvalidHtmlSlotContributionReason::InvalidRoutePath,
            Some(key.as_str()),
        ),
        OwnedFoldedString::Text(key)
            if matches!(route.variant, RouteVariant::File { .. })
                && Path::new(key).extension().is_none() =>
        {
            (
                InvalidHtmlSlotContributionReason::RouteFileWithoutExtension,
                Some(key.as_str()),
            )
        }
        OwnedFoldedString::Text(key) => return Ok(key),
    };
    Err(invalid_slot_contribution(
        ROUTES_ROOT_SLOT,
        reason,
        value,
        span,
        source_domain,
        strings,
    ))
}

fn place_route<'a>(
    route: RouteValue<'a>,
    key: &str,
    parent: &CanonicalPageRoute,
) -> GeneratedOutput<'a> {
    match route.variant {
        RouteVariant::Page { title, body } => {
            let route = parent.child(key);
            GeneratedOutput {
                output_path: route.logical_html_path.clone(),
                content: GeneratedContent::Page { route, title, body },
            }
        }
        RouteVariant::File { content } => GeneratedOutput {
            output_path: parent.route_base.join(key),
            content: GeneratedContent::File(content),
        },
    }
}

/// Reads `Route` values out of one contribution's folded value graph.
///
/// A value shared inside the contribution is defined at its first occurrence, so the definitions
/// are kept for the later references to it.
#[derive(Default)]
struct RouteReader<'a> {
    definitions: FxHashMap<usize, &'a PublicFoldedValue>,
}

impl<'a> RouteReader<'a> {
    fn read_route(
        &mut self,
        value: &'a PublicFoldedValue,
    ) -> Result<RouteValue<'a>, InfrastructureFailure> {
        let PublicFoldedValue::Choice {
            variant_name,
            fields,
            ..
        } = self.resolve(value)?
        else {
            return Err(malformed_route("a value which is no choice"));
        };
        let path = self.required_text(fields, "path")?;
        let variant = match variant_name.as_str() {
            "Page" => RouteVariant::Page {
                body: self.required_text(fields, "body")?,
                title: self.optional_text(fields, "title")?,
            },
            "File" => RouteVariant::File {
                content: self.required_text(fields, "content")?,
            },
            _ => return Err(malformed_route("an unknown variant")),
        };
        Ok(RouteValue { path, variant })
    }

    /// Step through sharing and retyping, which never change the value itself.
    fn resolve(
        &mut self,
        mut value: &'a PublicFoldedValue,
    ) -> Result<&'a PublicFoldedValue, InfrastructureFailure> {
        loop {
            value = match value {
                PublicFoldedValue::AllocationDefinition { index, definition } => {
                    self.definitions.insert(*index, &definition.value);
                    &definition.value
                }
                PublicFoldedValue::AllocationReference { index, .. } => self
                    .definitions
                    .get(index)
                    .copied()
                    .ok_or_else(|| malformed_route("a reference before its definition"))?,
                PublicFoldedValue::AllocationCoercion { value, .. } => value,
                value => return Ok(value),
            };
        }
    }

    fn field(
        fields: &'a [PublicFoldedField],
        name: &str,
    ) -> Result<&'a PublicFoldedValue, InfrastructureFailure> {
        fields
            .iter()
            .find(|field| field.name == name)
            .map(|field| &field.value)
            .ok_or_else(|| malformed_route("a variant without one of its fields"))
    }

    fn required_text(
        &mut self,
        fields: &'a [PublicFoldedField],
        name: &str,
    ) -> Result<&'a OwnedFoldedString, InfrastructureFailure> {
        let value = self.resolve(Self::field(fields, name)?)?;
        text_of(value)
    }

    fn optional_text(
        &mut self,
        fields: &'a [PublicFoldedField],
        name: &str,
    ) -> Result<Option<&'a OwnedFoldedString>, InfrastructureFailure> {
        match self.resolve(Self::field(fields, name)?)? {
            PublicFoldedValue::OptionNone => Ok(None),
            PublicFoldedValue::OptionSome(value) => {
                let value = self.resolve(value)?;
                text_of(value).map(Some)
            }
            _ => Err(malformed_route("an optional field which is no option")),
        }
    }
}

fn text_of(value: &PublicFoldedValue) -> Result<&OwnedFoldedString, InfrastructureFailure> {
    match value {
        PublicFoldedValue::String(text)
        | PublicFoldedValue::ConstTemplate {
            folded: Some(text), ..
        } => Ok(text),
        _ => Err(malformed_route("a text field which is no folded text")),
    }
}

/// The receiver's nominal type rules out every other shape before planning.
fn malformed_route(found: &str) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::ProjectBuildAssembly,
        format!("the `{ROUTES_ROOT_SLOT}` builder slot received {found}"),
    )
}

impl GeneratedOutput<'_> {
    /// Render this output against its own location.
    ///
    /// A page starts from the site's document settings alone. It inherits no slot, startup or
    /// companion from the entry which contributed it.
    pub(crate) fn render(
        &self,
        outputs: &HtmlResourceOutputPlan,
        site_config: &HtmlSiteConfig,
        document_config: &HtmlDocumentConfig,
        project_name: &str,
    ) -> Result<OutputFile, InfrastructureFailure> {
        let base = match &self.content {
            GeneratedContent::Page { .. } => DocumentBase::of_page(&self.output_path, site_config),
            GeneratedContent::File(_) => DocumentBase::of_file(&self.output_path),
        };
        let renderer = StructuralUrlRenderer::new(outputs, &base, &site_config.origin);
        let file_kind = match &self.content {
            GeneratedContent::File(content) => {
                FileKind::Bytes(renderer.render_owned(content)?.into_bytes())
            }
            GeneratedContent::Page { route, title, body } => {
                let slot_plan = HtmlSlotPlan {
                    metadata: HtmlPageMetadata {
                        title: title
                            .map(|title| renderer.render_owned(title))
                            .transpose()?,
                        ..HtmlPageMetadata::default()
                    },
                    ..HtmlSlotPlan::default()
                };
                FileKind::Html(render_html_document_shell(HtmlDocumentShellInput {
                    config: document_config,
                    slot_plan: &slot_plan,
                    route,
                    project_name,
                    body_html: renderer.render_owned(body)?,
                    script_html: String::new(),
                    import_map_html: None,
                })?)
            }
        };
        Ok(OutputFile::new(self.output_path.clone(), file_kind))
    }
}
