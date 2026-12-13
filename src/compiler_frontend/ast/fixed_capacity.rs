//! Validates fixed construction bounds before ordinary values leave the AST.

use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression::CollectionExpressionType;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, OwnedExpr,
};
use crate::compiler_frontend::compiler_messages::InvalidCollectionTypeReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::value_mode::ValueMode;

#[derive(Clone, Copy)]
pub(super) enum CapacityBound {
    Known(usize),
    Overflow,
    Unknown,
}

impl CapacityBound {
    pub(super) fn prove(
        self,
        capacity: usize,
        span: Option<SourceSpan>,
    ) -> Result<usize, DiagnosticDraft> {
        let reason = match self {
            Self::Known(length) if length <= capacity => return Ok(length),
            Self::Known(length) => InvalidCollectionTypeReason::InitializerExceedsFixedCapacity {
                capacity,
                length: Some(length),
            },
            Self::Overflow => InvalidCollectionTypeReason::InitializerExceedsFixedCapacity {
                capacity,
                length: None,
            },
            Self::Unknown => InvalidCollectionTypeReason::UnprovenFixedCapacity { capacity },
        };
        Err(calls_data::invalid_collection_type(reason, span))
    }
}

pub(super) fn check_exact_capacity(
    capacity: Option<usize>,
    length: usize,
    span: SourceSpan,
) -> Result<(), DiagnosticDraft> {
    if let Some(capacity) = capacity {
        CapacityBound::Known(length).prove(capacity, Some(span))?;
    }
    Ok(())
}

pub(super) fn fixed_char_receiver(
    mut receiver: TypeId,
    environment: &TypeEnvironment,
) -> Option<(TypeId, usize)> {
    while let Some(inner) = environment.option_inner_type(receiver) {
        receiver = inner;
    }
    let shape = environment.collection_shape(receiver)?;
    if shape.element_type != environment.builtins().char {
        return None;
    }
    Some((receiver, shape.fixed_capacity?))
}

pub(super) fn construct_fixed_chars(
    text: &str,
    receiver: (TypeId, usize),
    span: Option<SourceSpan>,
    mode: ValueMode,
    environment: &mut TypeEnvironment,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
) -> Result<OwnedExpr, ExpressionParseError> {
    let (collection_type, capacity) = receiver;
    let length = CapacityBound::Known(text.chars().count()).prove(capacity, span)?;
    let mut items = Vec::with_capacity(length);
    for scalar in text.chars() {
        items.push(expressions.char(constants, scalar, span, mode)?);
    }
    Ok(expressions.collection_with_type_id(
        items,
        CollectionExpressionType {
            collection_type_id: Some(collection_type),
            element_type_id: environment.builtins().char,
            fixed_capacity: Some(capacity),
        },
        environment,
        span,
        mode,
    )?)
}
