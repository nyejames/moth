//! Builtin formatting policy for text bodies and routed text slot payloads.

use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarClass};

/// Returns `true` if `type_id` is a scalar or textual type that can be
/// rendered directly into template output.
///
/// WHAT: accepts the built-in scalar/textual types that the compiler
///       supports for template rendering, plus the fixed numeric scalars
///       (`I8`-`U64` and `F16`-`F64`) and lazily interned `Dec` scales, which
///       render through the canonical numeric text contract.
/// WHY: positive list keeps the policy explicit and easy to extend.
///
/// Allowed: String, Bool, Char, fixed numeric scalars and Dec scales.
/// Rejected: `Byte`, structs, const records, choices, collections, functions,
///           external opaque types, trait names, generic instances,
///           generic parameters, and other builtin types such as Range and None.
pub(crate) fn is_template_renderable_type(
    type_id: TypeId,
    type_environment: &TypeEnvironment,
) -> bool {
    let builtins = type_environment.builtins();
    if type_id == builtins.string || type_id == builtins.bool || type_id == builtins.char {
        return true;
    }
    if type_environment.number_scale(type_id).is_some() {
        return true;
    }

    // `Byte` is an octet, not a number, so it stays out of the numeric text contract.
    type_environment
        .fixed_scalar(type_id)
        .is_some_and(|scalar| scalar.class() != FixedScalarClass::Octet)
}

pub(crate) fn validate_text_body_value(
    type_id: TypeId,
    span: Option<SourceSpan>,
    environment: &TypeEnvironment,
) -> Result<(), TemplateError> {
    if is_template_renderable_type(type_id, environment)
        || environment.collection_element_type(type_id) == Some(environment.builtins().char)
    {
        return Ok(());
    }
    Err(templates::invalid_template_structure(
        InvalidTemplateStructureReason::UnsupportedTypeInTemplateHead { type_id },
        span,
    )
    .into())
}

/// Maximum scalar width of the builtin formatter, independent of a value's runtime payload.
pub(super) fn maximum_scalar_format_width(
    type_id: TypeId,
    environment: &TypeEnvironment,
) -> Option<usize> {
    let builtins = environment.builtins();
    if type_id == builtins.char {
        return Some(1);
    }
    if type_id == builtins.bool {
        return Some(5);
    }
    Some(match environment.fixed_scalar(type_id)? {
        FixedScalar::I8 => 4,
        FixedScalar::I16 => 6,
        FixedScalar::I32 => 11,
        FixedScalar::I64 => 20,
        FixedScalar::U8 => 3,
        FixedScalar::U16 => 5,
        FixedScalar::U32 => 10,
        FixedScalar::U64 => 20,
        FixedScalar::F16 | FixedScalar::F32 | FixedScalar::F64 | FixedScalar::Byte => return None,
    })
}
