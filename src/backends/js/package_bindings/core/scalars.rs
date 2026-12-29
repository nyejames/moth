//! JavaScript adapters for the registered scalar bindings and their page-wide helper demand.

use std::sync::LazyLock;

use super::CoreJsHelper;
use crate::backends::js::{
    JsEmitter, builtin_error_code_js_field_name, builtin_error_message_js_field_name,
};
use crate::compiler_frontend::external_packages::{
    ExternalFunctionId, ExternalPackageRegistry, ScalarJsAdapter,
};

const ADAPTERS: [ScalarJsAdapter; 3] = [
    ScalarJsAdapter::Second,
    ScalarJsAdapter::TryValue,
    ScalarJsAdapter::CheckedValue,
];

fn helper_source(adapter: ScalarJsAdapter, release_build: bool) -> &'static str {
    match adapter {
        ScalarJsAdapter::Second => {
            "function __moth_scalar_second(first, second) { return second; }"
        }
        ScalarJsAdapter::TryValue => {
            r#"function __moth_scalar_try_value(ok, code, value) { return { tag: "ok", value }; }"#
        }
        ScalarJsAdapter::CheckedValue => checked_value_source(release_build),
    }
}

fn checked_value_source(release_build: bool) -> &'static str {
    static DEVELOPMENT: LazyLock<String> = LazyLock::new(|| build_checked_value_source(false));
    static RELEASE: LazyLock<String> = LazyLock::new(|| build_checked_value_source(true));
    if release_build {
        RELEASE.as_str()
    } else {
        DEVELOPMENT.as_str()
    }
}

fn build_checked_value_source(release_build: bool) -> String {
    let message_field = builtin_error_message_js_field_name(release_build);
    let code_field = builtin_error_code_js_field_name(release_build);
    // The shared helper is outside the individual modules' runtime scopes. It constructs the
    // same builtin Error representation directly, reinterpreting the I32 input bits as U32.
    format!(
        r#"function __moth_scalar_checked_value(ok, code, value) {{
    if (ok) {{ return {{ tag: "ok", value }}; }}
    return {{ tag: "err", value: {{ {message_field}: "unavailable", {code_field}: code >>> 0 }} }};
}}"#
    )
}

pub(super) fn scalar_javascript_helpers() -> impl Iterator<Item = CoreJsHelper> {
    // Profile variants only differ in their builtin Error field identifiers.
    ADAPTERS.into_iter().map(|adapter| CoreJsHelper {
        name: adapter.runtime_helper(),
        source: helper_source(adapter, false),
    })
}

/// Deduplicates emitted scalar adapter demands without keeping registry-local IDs.
#[derive(Default)]
pub(crate) struct ScalarHelperDemands(u8);

impl ScalarHelperDemands {
    /// Records a scalar reference from its issuing registry. Only non-scalar references
    /// may proceed to the HTML builder's external glue inventory.
    pub(crate) fn record_reference(
        &mut self,
        registry: &ExternalPackageRegistry,
        id: ExternalFunctionId,
    ) -> bool {
        let Some(adapter) = registry.scalar_js_adapter(id) else {
            return false;
        };
        self.0 |= Self::bit(adapter);
        true
    }

    /// Emits the required adapters once in the scope shared by all linked JS modules.
    pub(crate) fn emit_shared(&self, output: &mut String, release_build: bool) {
        for adapter in self.adapters() {
            output.push_str(helper_source(adapter, release_build));
            output.push('\n');
        }
    }

    fn adapters(&self) -> impl Iterator<Item = ScalarJsAdapter> + '_ {
        ADAPTERS
            .into_iter()
            .filter(|&adapter| self.0 & Self::bit(adapter) != 0)
    }

    fn bit(adapter: ScalarJsAdapter) -> u8 {
        match adapter {
            ScalarJsAdapter::Second => 1 << 0,
            ScalarJsAdapter::TryValue => 1 << 1,
            ScalarJsAdapter::CheckedValue => 1 << 2,
        }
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
            demands.record_reference(registry, id);
        }
        for adapter in demands.adapters() {
            self.emit_javascript_source(helper_source(adapter, !self.config.pretty));
        }
    }
}
