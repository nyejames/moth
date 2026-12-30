//! Core package registrations.
//!
//! WHAT: registers the builtin core packages that builders may provide.
//! WHY: keeps package definitions in one place so frontend and backend
//! can reference the same canonical metadata.

mod collections;
mod io;
mod math;
mod prelude;
mod random;
pub(crate) mod scalar_files;
mod test_scalars;
mod text;
mod time;

use crate::compiler_frontend::external_packages::{
    ExternalJsLowering, ExternalNumericContract, ExternalPackageRegistry,
    TrustedExternalNumericContract,
};

/// Only the compiler's implementation owners can authorise a registration. Never store this
/// permission in a package, a cloneable callable descriptor or a runtime asset. Those can all
/// outlive or be copied independently of the implementation selected here.
pub(crate) struct OfficialBinding(());

#[cfg(test)]
pub(crate) const TEST_BINDING: OfficialBinding = OfficialBinding(());

// These describe the provider and its adapter, not the caller's separate float guard.
// Every registration must select its own facts. No package supplies a default.
const ORDINARY_TOTAL: ExternalNumericContract =
    ExternalNumericContract::Trusted(TrustedExternalNumericContract {
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
    });
const ORDINARY_FALLIBLE: ExternalNumericContract =
    ExternalNumericContract::Trusted(TrustedExternalNumericContract {
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: true,
    });

/// Optional core packages that builders may expose explicitly.
///
/// WHAT: these are compiler-known package identities, but not mandatory builder surface.
/// WHY: Stage 0 can report "unsupported by builder" for these paths instead of treating them
/// as missing source files.
pub const OPTIONAL_CORE_PACKAGE_PATHS: &[&str] =
    &["@core/math", "@core/text", "@core/random", "@core/time"];

pub use collections::register_core_collections_package;
pub use io::register_core_io_package;
pub use math::register_core_math_package;
pub use prelude::register_core_prelude;
pub use random::register_core_random_package;
pub(crate) use test_scalars::register_test_scalar_packages;
pub use text::register_core_text_package;
pub use time::register_core_time_package;

/// Registers the optional Core binding packages offered by the HTML builder.
pub(crate) fn register_optional_core_packages(registry: &mut ExternalPackageRegistry) {
    register_core_math_package(registry);
    register_other_optional_core_packages(registry);
}

fn register_other_optional_core_packages(registry: &mut ExternalPackageRegistry) {
    register_core_text_package(registry);
    register_core_random_package(registry);
    register_core_time_package(registry);
}

/// Inline JavaScript lowering templates from Core binding packages.
///
/// WHAT: names each `InlineExpression` by package path and symbol path after
///       constructing the mandatory builtin Core registry and registering the
///       optional packages the HTML builder exposes.
/// WHY: first-party validation must inspect the emitted templates without a
///      second copy of the lowering strings or a frontend harvest API.
pub(crate) fn core_javascript_inline_expressions() -> Vec<(String, String)> {
    let mut registry = ExternalPackageRegistry::new();
    // Inventory must remain readable when the dependency audit diagnoses a broken
    // on-disk scalar import. Do not initialise the embedded linker on this path.
    math::register_math_declarations(&mut registry);
    register_other_optional_core_packages(&mut registry);

    let mut expressions = Vec::new();
    for (id, definition) in registry.functions() {
        let Some(ExternalJsLowering::InlineExpression(source)) = definition.lowerings.js.as_ref()
        else {
            continue;
        };

        let package = registry
            .resolve_function_package(id)
            .expect("core function must have a registered package path");
        let symbol = registry
            .resolve_function_symbol_path(id)
            .expect("core function must have a registered symbol path")
            .to_string();
        expressions.push((format!("{package}::{symbol}"), source.clone()));
    }

    expressions.sort_by(|left, right| left.0.cmp(&right.0));
    expressions
}
