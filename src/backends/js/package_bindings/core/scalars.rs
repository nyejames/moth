//! Demand-driven linking of prepared scalar implementations into the shared page scope.

use crate::backends::js::runtime::{error_constructor_source, error_result_source};
use crate::backends::js::{
    JsEmitter, builtin_error_code_js_field_name, builtin_error_message_js_field_name,
};
use crate::builder_surface::core_packages::scalar_files::{FILES, ScalarJsFile, overflow_file};
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;
use crate::compiler_frontend::external_packages::{ExternalFunctionId, ExternalPackageRegistry};
use crate::first_party_js::scalars::prepared_sources;
use std::borrow::Cow;
use std::sync::LazyLock;

fn sources(release: bool) -> &'static [Cow<'static, str>] {
    static DEVELOPMENT: LazyLock<Vec<Cow<'static, str>>> = LazyLock::new(|| link_helpers(false));
    static RELEASE: LazyLock<Vec<Cow<'static, str>>> = LazyLock::new(|| link_helpers(true));
    if release { &RELEASE } else { &DEVELOPMENT }
}

fn link_helpers(release: bool) -> Vec<Cow<'static, str>> {
    prepared_sources()
        .iter()
        .zip(FILES)
        .map(|(&source, &file)| {
            if std::ptr::eq(file, overflow_file()) {
                Cow::Owned(source.replace(
                    "__MOTH_INT_OVERFLOW__",
                    &error_result_source(BuiltinErrorCode::IntOverflow),
                ))
            } else if source.contains("__MOTH_MESSAGE_FIELD__") {
                Cow::Owned(
                    source
                        .replace(
                            "__MOTH_MESSAGE_FIELD__",
                            &builtin_error_message_js_field_name(release),
                        )
                        .replace(
                            "__MOTH_CODE_FIELD__",
                            &builtin_error_code_js_field_name(release),
                        ),
                )
            } else {
                Cow::Borrowed(source)
            }
        })
        .collect()
}

/// One bit per file, independent of issuing registry, alias or concrete tuple.
#[derive(Default)]
pub(crate) struct ScalarHelperDemands(u64);

impl ScalarHelperDemands {
    pub(crate) fn record_reference(
        &mut self,
        registry: &ExternalPackageRegistry,
        id: ExternalFunctionId,
    ) -> bool {
        let Some(adapter) = registry.scalar_js_adapter(id) else {
            return false;
        };
        self.require(adapter.file());
        true
    }

    fn require(&mut self, file: &ScalarJsFile) {
        const { assert!(FILES.len() <= u64::BITS as usize) };
        let index = FILES
            .iter()
            .position(|candidate| std::ptr::eq(*candidate, file))
            .expect("validated scalar implementations belong to the closed manifest");
        let bit = 1 << index;
        if self.0 & bit == 0 {
            self.0 |= bit;
            for dependency in file.imports {
                self.require(dependency);
            }
        }
    }

    /// Isolated modules also use the shared Error constructors when they demand no scalar file.
    pub(crate) fn emit_shared(&self, output: &mut String, release_build: bool) {
        output.push_str(error_constructor_source(release_build));
        for source in self.sources(release_build) {
            output.push_str(source);
            output.push('\n');
        }
    }

    fn sources(&self, release_build: bool) -> impl Iterator<Item = &'static str> {
        let mut bits = self.0;
        std::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let index = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            Some(sources(release_build)[index].as_ref())
        })
    }
}

impl JsEmitter<'_> {
    pub(super) fn emit_scalar_helpers(&mut self) {
        if self.config.shared_runtime_prelude {
            return;
        }
        let registry = self.config.external_package_registry.as_ref();
        let mut demands = ScalarHelperDemands::default();
        for &id in &self.referenced_external_functions {
            if self.config.external_module_export_glue_enabled
                && registry.scalar_wat_adapter(id).is_some()
            {
                continue;
            }
            demands.record_reference(registry, id);
        }
        for source in demands.sources(!self.config.pretty) {
            self.emit_javascript_source(source);
        }
    }
}
