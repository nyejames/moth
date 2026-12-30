//! JavaScript helper emission for optional `@core/*` packages.
//!
//! WHAT: emits JS helpers only for referenced core external functions.
//! WHY: optional core packages are builder-provided surface; keeping helper emission here
//! prevents the generic runtime prelude from becoming a package implementation dump.

pub(crate) mod io;
mod math;
pub(crate) mod random;
mod scalars;
pub(crate) mod text;
pub(crate) mod time;

pub(crate) use scalars::ScalarHelperDemands;

use crate::backends::js::JsEmitter;
use crate::compiler_frontend::external_packages::ExternalJsLowering;

/// One Core package helper body shared by JS emission and first-party validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CoreJsHelper {
    pub name: &'static str,
    pub source: &'static str,
}

/// Optional `@core/*` helper bodies emitted from `package_bindings`, including unreferenced ones.
///
/// `@core/collections` JavaScript lives with the runtime collection helpers and is inventoried
/// through [`crate::backends::js::runtime::collection_javascript_helpers`]: base ordered-collection
/// helpers belong to the runtime prelude, while referenced fixed-width byte helpers are emitted
/// lazily through [`crate::backends::js::JsEmitter::emit_referenced_collection_byte_helpers`].
/// Remaining runtime prelude groups are compiler infrastructure, not this optional-helper
/// inventory.
pub(crate) fn core_javascript_helpers() -> Vec<CoreJsHelper> {
    let mut helpers: Vec<CoreJsHelper> = Vec::new();
    helpers.extend_from_slice(text::CORE_TEXT_JS_HELPERS);
    helpers.extend_from_slice(random::CORE_RANDOM_JS_HELPERS);
    helpers.extend_from_slice(io::CORE_IO_JS_HELPERS);
    helpers.push(io::core_io_input_js_helper());
    helpers.push(math::core_math_js_helper());
    // The first-party audit reads scalar modules from disk, before linker preparation.
    helpers.extend(
        time::core_time_js_helpers()
            .iter()
            .map(|helper| CoreJsHelper {
                name: helper.name,
                source: helper.source.as_str(),
            }),
    );
    helpers
}

impl<'hir> JsEmitter<'hir> {
    pub(crate) fn emit_core_package_helpers(&mut self) {
        self.emit_core_text_helpers();
        self.emit_core_io_helpers();
        self.emit_core_random_helpers();
        self.emit_core_time_helpers();
        self.emit_core_math_helpers();
        self.emit_scalar_helpers();
        // Collection byte helpers are package helper bodies but only needed by byte calls.
        self.emit_referenced_collection_byte_helpers();
    }

    pub(crate) fn referenced_external_runtime_function(&self, js_name: &str) -> bool {
        self.referenced_external_functions.iter().any(|id| {
            self.config
                .external_package_registry
                .get_function_by_id(*id)
                .and_then(|def| def.lowerings.js.as_ref())
                .is_some_and(|lowering| {
                    matches!(lowering, ExternalJsLowering::RuntimeFunction(name) if name == js_name)
                })
        })
    }

    pub(super) fn emit_referenced_core_helpers(&mut self, helpers: &[CoreJsHelper]) {
        for helper in helpers {
            if self.referenced_external_runtime_function(helper.name) {
                self.emit_javascript_source(helper.source);
            }
        }
    }
}
