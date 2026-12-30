//! Admits shipped Math kernels against their trusted concrete adapter contracts.
//! Each demanded scalar is assembled once for all its exports and consuming entries.

use super::{PreparedModule, prepare::prepare, provider::into_asset};
use crate::builder_surface::core_packages::scalar_files::{NumericKernel, ScalarWatAdapter};
use crate::builder_surface::external_import_providers::provider::PreparedWasmAsset;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::paths::resource_identity::PortableResourcePath;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

pub(crate) fn asset(adapter: ScalarWatAdapter) -> &'static PreparedWasmAsset {
    static ASSETS: [OnceLock<Arc<PreparedWasmAsset>>; FixedScalar::ALL.len()] =
        [const { OnceLock::new() }; FixedScalar::ALL.len()];
    ASSETS[adapter.scalar() as usize]
        .get_or_init(|| prepare_asset(adapter))
        .as_ref()
}

fn prepare_asset(adapter: ScalarWatAdapter) -> Arc<PreparedWasmAsset> {
    let stem = adapter.stem();
    let source = adapter.source();
    let module = prepare(source, None).unwrap_or_else(|error| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Invalid shipped Core Math WAT module {stem}: {error:?}"
        )
    });
    if let Err(error) = validate_exports(&module, adapter) {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Shipped Core Math WAT module {stem} does not match its registered adapters: {error}"
        );
    }

    let logical_path = format!("core/math/{stem}.wat");
    let logical_source_path = PortableResourcePath::from_relative_logical_path(Path::new(
        &logical_path,
    ))
    .unwrap_or_else(|error| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Non-portable shipped Core Math WAT path {logical_path}: {error:?}"
        )
    });
    let output_path = PathBuf::from(format!("_moth/wasm-helpers/math/{stem}.wasm"));
    into_asset(module, source, logical_source_path, output_path, None).0
}

pub(super) fn validate_exports(
    module: &PreparedModule,
    adapter: ScalarWatAdapter,
) -> Result<(), String> {
    let kernels = [NumericKernel::Min, NumericKernel::Max, NumericKernel::Clamp];
    if module.export_count != kernels.len() {
        return Err(format!(
            "expected exactly {} binary exports, found {}",
            kernels.len(),
            module.export_count
        ));
    }

    let scalar = adapter.scalar();
    for kernel in kernels {
        let registered = ScalarWatAdapter::new(kernel, scalar).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Missing Core Math WAT adapter for {kernel:?} on {scalar:?}"
            )
        });
        let export = registered.export();
        let arity = registered.parameter_count();
        let Some(function) = module
            .functions
            .iter()
            .find(|function| function.export == export)
        else {
            return Err(format!("missing annotated export `{export}`"));
        };
        // Binary validation already checked the carriers. This comparison also distinguishes
        // signed and unsigned Moth signatures that have identical Wasm function types.
        if function.name != export
            || function.parameters.len() != arity
            || function
                .parameters
                .iter()
                .any(|parameter| *parameter != scalar)
            || function.result != Some(scalar)
        {
            return Err(format!(
                "expected Moth signature `{export}` with {arity} {scalar:?} parameters and one {scalar:?} result, found `{}` {:?} -> {:?}",
                function.name, function.parameters, function.result
            ));
        }
    }
    Ok(())
}
