//! Stage 0 WAT admission and the closed, file-backed helper dependency.

use super::{
    MAX_WAT_BYTES, PreparedModule, SCALAR_HELPER, WatError, WatFunction, prepare::prepare,
};
use crate::build_system::utils::stable_content_hash;
use crate::builder_surface::PackageOrigin;
use crate::builder_surface::external_import_providers::provider::{
    ExternalFileExtension, ExternalImportProvider, ExternalImportProviderContext,
    ExternalImportProviderKind, ExternalImportRequest, PreparedWasmAsset, ResolvedExternalImport,
    RuntimeAssetIdentity, WasmExportSite,
};
use crate::builder_surface::external_import_providers::provider_sources::ProviderSourceRegistrar;
use crate::builder_surface::package_metadata::PackageSetMembership;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostic_bag::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::InvalidWatModuleCode;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{CompilerStage, PreparedFailure};
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalAccessKind, ExternalFunctionLowerings, ExternalFunctionSpec,
    ExternalJsLowering, ExternalNumericContract, ExternalParameter, ExternalRegistrationError,
    ExternalReturnSlot, ExternalSignatureType, ExternalSuspension, external_returns,
};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableProviderResourceOwnerId, StableResourceOriginId,
    StableResourceOwnerId,
};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::projects::html_project::external_source::{SourceDiagnosticFailure, logical_path};
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

const KIND: &str = "html-wat";
// Version the validated core feature set and the JS bit-carrier adapter together.
const SCALAR_PROFILE: u64 = 1;
static HELPER: LazyLock<Arc<PreparedWasmAsset>> =
    LazyLock::new(|| prepare_helper(include_str!("scalar.wat")));

#[derive(Debug)]
pub(crate) struct WatExternalImportProvider;

impl ExternalImportProvider for WatExternalImportProvider {
    fn kind(&self) -> ExternalImportProviderKind {
        ExternalImportProviderKind::new(KIND)
    }

    fn package_scoped_bindings(&self) -> bool {
        true
    }

    fn supported_extensions(&self) -> &[ExternalFileExtension] {
        static EXTENSIONS: LazyLock<[ExternalFileExtension; 1]> =
            LazyLock::new(|| [ExternalFileExtension::from("wat")]);
        EXTENSIONS.as_slice()
    }

    fn resolve_external_import(
        &self,
        request: ExternalImportRequest,
        context: &mut ExternalImportProviderContext,
    ) -> Result<Option<ResolvedExternalImport>, PreparedFailure> {
        let path = logical_path(&request, context, "WAT")?;
        let mut bytes = Vec::new();
        std::fs::File::open(&request.canonical_source_path)
            .and_then(|file| file.take(MAX_WAT_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|error| {
                InfrastructureFailure::filesystem(
                    CompilerStage::SourceLoading,
                    &request.canonical_source_path,
                    format!("Failed to read WAT import: {error}"),
                )
            })?;
        let reject =
            |reason, message: &str, context: &mut ExternalImportProviderContext| {
                let detail = DiagnosticStringBuilder::new(context.string_table).intern(message);
                context.capture_diagnostic_failure(DiagnosticBag::from(
                    imports::invalid_wat_module(path, reason, detail, request.source_span),
                ))
            };
        if bytes.len() > MAX_WAT_BYTES {
            return Err(reject(
                InvalidWatModuleCode::ResourceLimit,
                "WAT source exceeds the 1 MiB limit.",
                context,
            ));
        }
        let source = String::from_utf8(bytes).map_err(|error| {
            reject(
                InvalidWatModuleCode::NonUtf8Source,
                &format!("Source is not valid UTF-8 ({}).", error.utf8_error()),
                context,
            )
        })?;
        let module = match prepare(&source, Some(&SCALAR_HELPER)) {
            Ok(module) => module,
            Err(error) => return Err(source_failure(&request, path, context, source, error)),
        };
        // Project and registered package sources can have identical relative paths.
        // Keep their bindings separate even when the output planner must reject a
        // collision. The portable package mount includes the exact build when present.
        let scope = request.binding_scope.as_ref().map(|package| {
            crate::compiler_frontend::utilities::portable_path_display::portable_path_text(
                package.portable_mount_path(),
            )
        });
        let package_path = format!(
            "@{KIND}/{}/{}",
            scope.as_deref().unwrap_or("project"),
            request.logical_source_path.as_str()
        );
        let mut output_path =
            PathBuf::from("_moth/wasm").join(request.logical_source_path.as_str());
        output_path.set_extension("wasm");
        let origin = StableResourceOriginId::new(
            StableResourceOwnerId::Provider(StableProviderResourceOwnerId::new(
                KIND,
                StablePackageIdentity::binding(PackageOrigin::ProjectLocal, &package_path),
            )),
            PortableResourcePath::from_relative_logical_path(&output_path)?,
        );
        let helper = module.uses_helper.then(|| Arc::clone(&HELPER));
        let (asset, functions) = into_asset(
            module,
            &source,
            request.logical_source_path,
            output_path,
            helper,
        );
        let (package_id, exported_free_functions) = context
            .package_registry
            .register_provider_functions(package_path, functions.into_iter().map(function_spec))
            .map_err(|error| match error {
                ExternalRegistrationError::InvalidDefinition(message) => {
                    reject(InvalidWatModuleCode::InvalidBinding, &message, context)
                }
                ExternalRegistrationError::Infrastructure(failure) => failure.into(),
            })?;
        Ok(Some(ResolvedExternalImport {
            package_id,
            exported_types: Vec::new(),
            exported_free_functions,
            runtime_asset: Some(RuntimeAssetIdentity {
                origin,
                canonical_source_path: request.canonical_source_path,
                package_set_membership: PackageSetMembership::Ordinary,
                asset_kind: "wasm".into(),
                wasm: Some(asset),
                source_domain: None,
                source_span: request.source_span,
            }),
            required_runtime_imports: Vec::new(),
        }))
    }
}

pub(super) fn function_spec(function: WatFunction) -> ExternalFunctionSpec {
    let ty = |scalar| ExternalSignatureType::Abi(ExternalAbiType::Fixed(scalar));
    ExternalFunctionSpec {
        name: function.name,
        parameters: function
            .parameters
            .into_iter()
            .map(|scalar| ExternalParameter {
                language_type: ty(scalar),
                access_kind: ExternalAccessKind::Shared,
            })
            .collect(),
        return_contract: external_returns(
            function
                .result
                .into_iter()
                .map(|scalar| ExternalReturnSlot::fresh(ty(scalar)))
                .collect(),
            None,
        ),
        const_eval: None,
        numeric_contract: ExternalNumericContract::Unknown,
        suspension: ExternalSuspension::Unknown,
        lowerings: ExternalFunctionLowerings {
            js: Some(ExternalJsLowering::ExternalModuleExport {
                export_name: function.export,
            }),
        },
    }
}

pub(super) fn prepare_helper(source: &str) -> Arc<PreparedWasmAsset> {
    let module = prepare(source, None).unwrap_or_else(|error| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Invalid shipped WAT helper: {error:?}"
        )
    });
    if !matches!(module.functions.as_slice(), [function] if function.export == SCALAR_HELPER.export && function.parameters == SCALAR_HELPER.parameters && function.result == SCALAR_HELPER.result)
    {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Shipped scalar WAT helper does not implement its registered signature"
        );
    }
    into_asset(
        module,
        source,
        PortableResourcePath::from_relative_logical_path(std::path::Path::new("scalar.wat"))
            .expect("portable shipped helper path"),
        PathBuf::from("_moth/wasm-helpers/scalar.wasm"),
        None,
    )
    .0
}

pub(super) fn into_asset(
    module: PreparedModule,
    source: &str,
    logical_source_path: PortableResourcePath,
    output_path: PathBuf,
    helper: Option<Arc<PreparedWasmAsset>>,
) -> (Arc<PreparedWasmAsset>, Vec<WatFunction>) {
    // A prepared asset outlives the provider's source buffer. Preserve portable, one-based
    // display locations together with exact byte ranges, never the host checkout path.
    // Associations arrive in source order. Advance once across each line, including
    // modules with many block-comment annotations on one very long line.
    let starts = crate::compiler_frontend::source::line_index::line_start_offsets(source);
    let (mut line, mut column, mut cursor) = (0, 1, 0);
    let mut source_map: Vec<_> = module
        .functions
        .iter()
        .map(|function| {
            let offset = function.annotation.start;
            while let Some(&next) = starts.get(line + 1)
                && next as usize <= offset
            {
                line += 1;
                column = 1;
                cursor = next as usize;
            }
            column += source[cursor..offset].chars().count() as u32;
            cursor = offset;
            WasmExportSite {
                export: function.export.clone(),
                line: line as u32 + 1,
                column,
                annotation: function.annotation.clone(),
                declaration: function.declaration.clone(),
            }
        })
        .collect();
    source_map.sort_unstable_by(|a, b| a.export.cmp(&b.export));
    let fingerprint = implementation_fingerprint(SCALAR_PROFILE, source, helper.as_deref());
    (
        Arc::new(PreparedWasmAsset {
            logical_source_path,
            output_path,
            bytes: module.bytes,
            source_map,
            helper,
            fingerprint,
        }),
        module.functions,
    )
}

/// Exact source includes the semantic annotations, not just the assembly. No machine-local
/// path or package registration order participates in the generated URL.
pub(super) fn implementation_fingerprint(
    profile: u64,
    source: &str,
    helper: Option<&PreparedWasmAsset>,
) -> u64 {
    let mut key = [0u8; 24];
    key[..8].copy_from_slice(&profile.to_le_bytes());
    key[8..16].copy_from_slice(&stable_content_hash(source.as_bytes()).to_le_bytes());
    if let Some(helper) = helper {
        key[16..].copy_from_slice(&helper.fingerprint.to_le_bytes());
    }
    stable_content_hash(&key)
}

fn source_failure(
    request: &ExternalImportRequest,
    path: PathId,
    context: &mut ExternalImportProviderContext,
    source: String,
    error: WatError,
) -> PreparedFailure {
    let Some(registrar) = context.provider_sources.as_deref_mut() else {
        return InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "WAT diagnostics require the boundary provider-source registrar",
        )
        .into();
    };
    let (primary, related) = match diagnostic_sites(registrar, request, source, &error) {
        Ok(sites) => sites,
        Err(failure) => return failure.capture(request.source_span, context),
    };
    let detail = DiagnosticStringBuilder::new(context.string_table).intern(&error.message);
    let mut draft = imports::invalid_wat_module(path, error.reason, detail, Some(primary));
    if let Some(related) = related {
        draft = draft.with_label(Some(related), None);
    }
    if let Some(import_site) = request.source_span {
        draft = draft.with_label(
            Some(import_site),
            Some(LabelDraftMessage::ExternalImportSite),
        );
    }
    context.capture_diagnostic_failure(DiagnosticBag::from(draft))
}

fn diagnostic_sites(
    registrar: &mut dyn ProviderSourceRegistrar,
    request: &ExternalImportRequest,
    source: String,
    error: &WatError,
) -> Result<(SourceSpan, Option<SourceSpan>), SourceDiagnosticFailure> {
    let mut handle = registrar
        .register_provider_source(
            &request.canonical_source_path,
            request.logical_source_path.as_str(),
            source,
        )
        .map_err(SourceDiagnosticFailure::Registration)?;
    let mut site = |range: &std::ops::Range<usize>| {
        handle
            .span(range.start, range.end)
            .map_err(|error| SourceDiagnosticFailure::Span {
                error,
                source: handle.source(),
            })
    };
    Ok((
        site(&error.primary)?,
        error.related.as_ref().map(site).transpose()?,
    ))
}
