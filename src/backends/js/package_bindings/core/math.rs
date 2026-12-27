//! JavaScript implementation of the ordered, trap-only Core Math composition.

use std::sync::LazyLock;

use super::CoreJsHelper;
use crate::backends::js::JsEmitter;
use crate::backends::js::runtime::fatal_numeric_trap_throw;
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;

const FAST_HYPOT: &str = "__moth_math_fast_hypot";

static FAST_HYPOT_SOURCE: LazyLock<String> = LazyLock::new(|| {
    let trap = fatal_numeric_trap_throw(BuiltinErrorCode::FloatNonFinite);
    format!(
        "function {FAST_HYPOT}(x, y) {{
    const x2 = x * x;
    if (!Number.isFinite(x2)) {{ {trap} }}
    const y2 = y * y;
    if (!Number.isFinite(y2)) {{ {trap} }}
    const sum = x2 + y2;
    if (!Number.isFinite(sum)) {{ {trap} }}
    return Math.sqrt(sum);
}}"
    )
});

pub(super) fn core_math_js_helper() -> CoreJsHelper {
    CoreJsHelper {
        name: FAST_HYPOT,
        source: FAST_HYPOT_SOURCE.as_str(),
    }
}

impl JsEmitter<'_> {
    pub(super) fn emit_core_math_helpers(&mut self) {
        if self.referenced_external_runtime_function(FAST_HYPOT) {
            self.emit_javascript_source(FAST_HYPOT_SOURCE.as_str());
        }
    }
}
