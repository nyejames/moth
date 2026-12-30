//! Interpreted places, collection mutation and fallible handler execution.
//!
//! WHAT: resolves live place projections, executes collection operations, and runs catch handlers.
//! WHY: these operations read or mutate the interpreter's live binding state. Keeping them in one
//!      sibling module leaves the frame machine to sequence instructions while this module owns
//!      place semantics.
//! MUST NOT: compile bodies, decide candidate eligibility or own budget limits.

use super::instructions::ConstInstruction;
use super::labels;
use super::state::{ConstInterpreter, ExecutionState, FrameBindings, FrameOutcome};
use super::storage::{LivePlace, LiveValue, Permission};
use super::{
    ResolvedPlaceProjection,
    budget::charge_new_value_text,
    values::{attach_live_provenance, constant_index, fixed_scalar_is_negative, unsupported_error},
};
use crate::compiler_frontend::ast::const_eval::{
    ConstStringRequirement, ConstantFoldError, concrete_payload_text, unavailable_text_diagnostic,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstTextCursor, ConstTextScalar, ConstValueField,
    ConstValueId, ConstValuePayload, ConstValueStore, PlainTextCursor,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView, PlaceId,
    PlaceProjectionView, SuccessShape,
};
use crate::compiler_frontend::ast::expressions::expression_types::FallibleHandling;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeDeclarationRef;
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::builtins::{
    ByteOrder, CollectionBuiltinOp, byte_encoding_width, error_codes::BuiltinErrorCode,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    ReadOnlyAccess, read_only_mutable_access,
};
use crate::compiler_frontend::compiler_messages::{CompilerStage, DiagnosticPlace};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use moth_lexical::numeric::byte_encoding::{decode_be, decode_le, encode_be, encode_le};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::rc::Rc;

fn collection_mutation_arity() -> ConstantFoldError {
    InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        "typed collection mutation lost its argument slots",
    )
    .into()
}

fn byte_encoding_invariant() -> ConstantFoldError {
    InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        "byte-encoding collection operation lost its validated scalar or element",
    )
    .into()
}

/// Removes fallible handling wrappers so a successful inner operation can be evaluated.
pub(super) fn unwrap_fallible_expression(
    mut expression: ExprId,
    builder: &AstExpressionBuilder,
) -> Result<ExprId, ConstantFoldError> {
    while let Some(inner) = successful_inner_expression(builder.view(expression)?) {
        expression = inner;
    }
    Ok(expression)
}

/// The protected value of a fallible wrapper, excluding its failure branch.
pub(super) fn successful_inner_expression(view: ExpressionView<'_>) -> Option<ExprId> {
    match view.operation() {
        ExpressionOperationView::HandleFallible { value, .. } => Some(value.id()),
        ExpressionOperationView::ValueBlock(ValueBlock::Catch(block)) => Some(block.handled_value),
        _ => None,
    }
}

/// Resolves the prepared catch body selected by one catch expression.
///
/// The authored expression installs its prepared body before evaluating any of its children.
pub(super) fn fallible_handler_instructions(
    builder: &AstExpressionBuilder,
    state: &ExecutionState,
    expression: ExprId,
) -> Result<Option<Rc<[ConstInstruction]>>, ConstantFoldError> {
    let view = builder.view(expression)?;
    let is_handler = match view.operation() {
        ExpressionOperationView::ValueBlock(ValueBlock::Catch(block)) => {
            matches!(block.handler, FallibleHandling::Handler { .. })
        }
        _ => false,
    };
    if !is_handler {
        return Ok(None);
    }
    if let Some(body) = state
        .handler_bodies
        .as_ref()
        .and_then(|bodies| bodies.get(&expression))
        .cloned()
    {
        return Ok(Some(body));
    }
    if state.handler_bodies.is_none() {
        // Ordinary expression rewriting has no active const frame. It never executes the handler,
        // so there is nothing to install.
        return Ok(None);
    }
    Err(InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        "const executor selected a catch body that declaration preparation did not compile",
    )
    .into())
}

/// Returns the optional error binding from a selected catch handler.
pub(super) fn fallible_handler_error_binding(
    builder: &AstExpressionBuilder,
    expression: ExprId,
) -> Result<Option<PathId>, ConstantFoldError> {
    Ok(match builder.view(expression)?.operation() {
        ExpressionOperationView::ValueBlock(ValueBlock::Catch(block)) => match &block.handler {
            FallibleHandling::Handler { error, .. } => {
                error.as_ref().map(|binding| binding.error_binding)
            }
            FallibleHandling::Propagate => None,
        },
        _ => None,
    })
}

impl ConstInterpreter<'_> {
    /// Construct and bind the caught `Error` only after reserving its frame name.
    fn bind_caught_error(
        &mut self,
        path: PathId,
        bindings: &mut FrameBindings,
        code: BuiltinErrorCode,
        message: Option<String>,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstantFoldError> {
        let error_name = self.string_table.intern("Error");
        let Some(reference) = self.scope.get_reference(&error_name) else {
            return Ok(());
        };
        let error_type = match reference {
            ScopeDeclarationRef::Local { declaration, .. } => declaration.type_id,
            ScopeDeclarationRef::Shared(declaration) => declaration.type_id,
            _ => return Ok(()),
        };
        let code_name = self.string_table.intern("code");
        let Some(code_field) = self.types.field_for(error_type, code_name, self.path_fork) else {
            return Ok(());
        };
        let message_name = self.string_table.intern("message");
        let Some(message_field) = self
            .types
            .field_for(error_type, message_name, self.path_fork)
        else {
            return Ok(());
        };
        let scalar = moth_lexical::numeric::fixed_scalar::FixedScalarValue::unsigned(
            moth_lexical::numeric::fixed_scalar::FixedScalar::U32,
            code.as_u32().into(),
        )
        .ok_or_else(|| {
            unsupported_error(labels::COLLECTION_ERROR_VALUE, span, self.string_table)
        })?;
        self.budget.span = span;
        let entry = bindings.prepare(path, self.budget)?;
        let code_value = self.constants.insert_resolved(
            code_field.type_id,
            ConstValuePayload::FixedScalar(scalar),
            span,
        )?;
        let message = match message {
            Some(message) => self.string_table.get_or_intern(message),
            None => self.string_table.intern(code.default_message()),
        };
        let message_value = self.constants.insert_resolved(
            message_field.type_id,
            ConstValuePayload::String(ConstStringValue::Text(message)),
            span,
        )?;
        let error = self.constants.insert_resolved(
            error_type,
            ConstValuePayload::Record(vec![
                ConstValueField {
                    name: message_field.name,
                    value: message_value,
                },
                ConstValueField {
                    name: code_field.name,
                    value: code_value,
                },
            ]),
            span,
        )?;
        let value = self.materialize_value(error, Permission::ReadOnly)?;
        let site = self.access_site(span);
        let binding =
            self.state
                .storage
                .bind_slot(value, Permission::ReadOnly, site, self.budget)?;
        entry.install(binding);
        Ok(())
    }

    fn execute_collection_handler(
        &mut self,
        error_code: BuiltinErrorCode,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        self.execute_builtin_handler(error_code, None, self.budget.span, bindings)
    }

    /// Run the active handler after recording why the failure path was selected.
    fn execute_collection_handler_with_provenance(
        &mut self,
        error_code: BuiltinErrorCode,
        bindings: &mut FrameBindings,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<(), ConstantFoldError> {
        if self.state.active_handler.body.is_none() {
            return Ok(());
        }
        self.state.selection_provenance.merge(provenance);
        self.execute_builtin_handler(error_code, None, self.budget.span, bindings)?;
        let outcome = self.state.outcome.take();
        match outcome {
            Some(FrameOutcome::Recovered(mut slots)) if !slots.is_empty() => {
                let selection = std::mem::take(&mut self.state.selection_provenance);
                let result = self.attach_selection_provenance(&mut slots, &selection);
                self.state.selection_provenance = selection;
                result?;
                self.state.outcome = Some(FrameOutcome::Recovered(slots));
            }
            other => self.state.outcome = other,
        }
        Ok(())
    }

    /// Run the active handler for a discovered builtin failure. The receiving site owns delivery.
    pub(super) fn execute_builtin_handler(
        &mut self,
        error_code: BuiltinErrorCode,
        message: Option<String>,
        span: Option<SourceSpan>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let active = self.state.active_handler.clone();
        let Some(handler_body) = active.body else {
            return Ok(());
        };
        let value_count = self.constants.value_count();
        if let Some(error_binding) = active.error_binding {
            self.bind_caught_error(error_binding, bindings, error_code, message, span)?;
        }
        // Handler execution is isolated: it cannot re-enter itself.
        let outcome = self.execute_handler_body(&handler_body, bindings)?;
        charge_new_value_text(self.constants, self.string_table, value_count, self.budget)?;
        self.state.outcome = Some(outcome);
        Ok(())
    }

    /// Resolve authored local references and field chains without evaluating them.
    pub(super) fn resolve_live_place(
        &mut self,
        expression: ExprId,
        bindings: &FrameBindings,
    ) -> Result<Option<(PathId, LivePlace)>, ConstantFoldError> {
        let mut fields = Vec::new();
        let mut current = expression;
        loop {
            match self.builder.view(current)?.operation() {
                ExpressionOperationView::Reference(root) => {
                    let Some(binding) = bindings.get(&root) else {
                        return Ok(None);
                    };
                    fields.reverse();
                    let span = self.builder.view(expression)?.span();
                    return Ok(self
                        .project_live_place(binding.place(), &fields, span)?
                        .map(|place| (root, place)));
                }
                ExpressionOperationView::FieldAccess { base, field, .. } => {
                    fields.push(ResolvedPlaceProjection::Field(field));
                    current = base.id();
                }
                _ => return Ok(None),
            }
        }
    }

    pub(super) fn project_live_place(
        &mut self,
        mut place: LivePlace,
        projections: &[ResolvedPlaceProjection],
        span: Option<SourceSpan>,
    ) -> Result<Option<LivePlace>, ConstantFoldError> {
        for projection in projections {
            let value = self.read_place(place, span)?;
            let Some(projected) = self.project_live_value(value, *projection, span)? else {
                return Ok(None);
            };
            place = projected;
        }
        Ok(Some(place))
    }

    /// Project an evaluated value, preserving witnesses through coercion edges.
    pub(super) fn project_live_value(
        &mut self,
        mut value: LiveValue,
        projection: ResolvedPlaceProjection,
        span: Option<SourceSpan>,
    ) -> Result<Option<LivePlace>, ConstantFoldError> {
        self.validate_live_value(value, span)?;
        while matches!(
            self.constants.payload(value.shape),
            Some(ConstValuePayload::Coerced(_))
        ) {
            let Some(inner) = self.state.storage.project(value, 0)? else {
                return Ok(None);
            };
            value = self.read_place(inner, span)?;
        }
        let index = match projection {
            ResolvedPlaceProjection::Index(index) => index,
            ResolvedPlaceProjection::Field(field) => {
                let fields = match self.constants.payload(value.shape) {
                    Some(ConstValuePayload::Record(fields))
                    | Some(ConstValuePayload::Choice { fields, .. }) => fields,
                    _ => return Ok(None),
                };
                let Some(index) = fields
                    .iter()
                    .position(|entry| self.path_fork.component(entry.name) == Some(field))
                else {
                    return Ok(None);
                };
                index
            }
        };
        self.state.storage.project(value, index)
    }

    pub(super) fn is_live_text(&self, value: LiveValue) -> bool {
        matches!(
            self.constants.payload(value.shape),
            Some(ConstValuePayload::String(_))
        )
    }

    pub(super) fn observed_text(
        &mut self,
        value: LiveValue,
        span: Option<SourceSpan>,
    ) -> Result<StringId, ConstantFoldError> {
        let shape = self.state.storage.current_shape(value);
        let payload = self
            .constants
            .payload(shape)
            .ok_or_else(collection_mutation_arity)?;
        concrete_payload_text(
            payload,
            span,
            ConstStringRequirement::CharacterObservation,
            self.string_table,
        )?
        .ok_or_else(collection_mutation_arity)
    }

    pub(super) fn live_collection_length(
        &mut self,
        value: LiveValue,
        span: Option<SourceSpan>,
    ) -> Result<usize, ConstantFoldError> {
        self.validate_live_value(value, span)?;
        if self.is_live_text(value) {
            let mut cursor = ConstTextCursor::default();
            let mut count = 0;
            while self.next_text_scalar(value, &mut cursor, span)?.is_some() {
                count += 1;
            }
            return Ok(count);
        }
        Ok(value.allocation.map_or(0, |allocation| {
            self.state.storage.children(allocation).len()
        }))
    }

    fn next_text_scalar(
        &mut self,
        value: LiveValue,
        cursor: &mut ConstTextCursor,
        span: Option<SourceSpan>,
    ) -> Result<Option<ConstTextScalar>, ConstantFoldError> {
        let shape = self.state.storage.current_shape(value);
        let Some(ConstValuePayload::String(text)) = self.constants.payload(shape) else {
            return Err(collection_mutation_arity());
        };
        let selected = cursor.next(text, self.string_table).map_err(|_| {
            unavailable_text_diagnostic(
                ConstStringRequirement::CharacterObservation,
                span,
                self.string_table,
            )
        })?;
        if selected.is_some() {
            self.budget.step()?;
        }
        Ok(selected)
    }

    fn text_scalar_at(
        &mut self,
        value: LiveValue,
        index: usize,
        span: Option<SourceSpan>,
    ) -> Result<Option<ConstTextScalar>, ConstantFoldError> {
        let mut cursor = ConstTextCursor::default();
        for _ in 0..index {
            if self.next_text_scalar(value, &mut cursor, span)?.is_none() {
                return Ok(None);
            }
        }
        self.next_text_scalar(value, &mut cursor, span)
    }

    pub(super) fn live_collection_seek_text_item(
        &mut self,
        value: LiveValue,
        index: usize,
        text: StringId,
        cursor: &mut PlainTextCursor,
        span: Option<SourceSpan>,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        self.validate_live_value(value, span)?;
        for _ in 0..=cursor.distance_to(index) {
            self.budget.step()?;
        }
        let Some(scalar) = cursor.seek(self.string_table.resolve(text), index) else {
            return Ok(None);
        };
        let source = self.acquire_shared_value(value, span)?;
        Ok(Some(
            source.text_projection(self.insert_char(scalar, span)?),
        ))
    }

    fn project_selected_scalar(
        &mut self,
        value: LiveValue,
        selected: Option<ConstTextScalar>,
        span: Option<SourceSpan>,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        let Some(selected) = selected else {
            return Ok(None);
        };
        let source = self.acquire_shared_value(value, span)?;
        let scalar = self.insert_char(selected.character, span)?;
        Ok(Some(source.text_projection(scalar)))
    }

    pub(super) fn insert_char(
        &mut self,
        scalar: char,
        span: Option<SourceSpan>,
    ) -> Result<ConstValueId, ConstantFoldError> {
        let count = self.constants.value_count();
        let value = self.constants.insert_resolved(
            builtin_type_ids::CHAR,
            ConstValuePayload::Char(scalar),
            span,
        )?;
        charge_new_value_text(self.constants, self.string_table, count, self.budget)?;
        Ok(value)
    }

    pub(super) fn live_collection_item(
        &mut self,
        collection: LiveValue,
        index: usize,
        span: Option<SourceSpan>,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        self.validate_live_value(collection, span)?;
        if self.is_live_text(collection) {
            let selected = self.text_scalar_at(collection, index, span)?;
            return self.project_selected_scalar(collection, selected, span);
        }
        let Some(place) = self.state.storage.project(collection, index)? else {
            return Ok(None);
        };
        self.read_place(place, span).map(Some)
    }

    fn try_edit_text(
        &mut self,
        collection: LiveValue,
        operation: CollectionBuiltinOp,
        values: [Option<LiveValue>; 2],
        span: Option<SourceSpan>,
        bindings: &mut FrameBindings,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        let allocation = collection
            .allocation
            .ok_or_else(collection_mutation_arity)?;
        let old = self.state.storage.current_shape(collection);
        let Some(ConstValuePayload::String(payload)) = self.constants.payload(old) else {
            return Err(collection_mutation_arity());
        };
        let scalar_operand = |value: Option<LiveValue>| match value
            .and_then(|value| self.constants.payload(value.shape))
        {
            Some(ConstValuePayload::Char(scalar)) => Ok(*scalar),
            _ => Err(collection_mutation_arity()),
        };
        let mut removed = None;
        let replacement = if operation == CollectionBuiltinOp::PushGrowable {
            let scalar = scalar_operand(values[0])?;
            match payload {
                ConstStringValue::Text(text) => {
                    let original = self.string_table.resolve(*text);
                    self.budget
                        .check_text_bytes(original.len() + scalar.len_utf8(), span)?;
                    let mut next = String::with_capacity(original.len() + scalar.len_utf8());
                    next.push_str(original);
                    next.push(scalar);
                    ConstStringValue::Text(self.string_table.get_or_intern(next))
                }
                ConstStringValue::Pieces(parts) => {
                    let mut parts = parts.clone();
                    let scalar = self.string_table.get_or_intern(scalar.to_string());
                    parts.push(ConstStringPiece::Text(scalar));
                    ConstStringValue::Pieces(parts)
                }
            }
        } else {
            let scalar = if operation == CollectionBuiltinOp::Set {
                Some(scalar_operand(values[1])?)
            } else {
                None
            };
            let Some(index) =
                values[0].and_then(|value| constant_index(self.constants, value.shape))
            else {
                self.handle_collection_bounds_error(span, bindings)?;
                return Ok(None);
            };
            let Some(selected) = self.text_scalar_at(collection, index, span)? else {
                self.handle_collection_bounds_error(span, bindings)?;
                return Ok(None);
            };
            let previous = selected.character;
            if scalar == Some(previous) {
                let site = self.access_site(span);
                self.state
                    .storage
                    .rewrite_text(allocation, old, site, self.budget)?;
                return Ok(None);
            }
            let source = self.string_table.resolve(selected.text);
            let offset = selected.offset;
            let end = offset + previous.len_utf8();
            let size = source.len() - previous.len_utf8() + scalar.map_or(0, char::len_utf8);
            self.budget.check_text_bytes(size, span)?;
            let mut next = String::with_capacity(size);
            next.push_str(&source[..offset]);
            if let Some(scalar) = scalar {
                next.push(scalar);
            }
            next.push_str(&source[end..]);
            let next = self.string_table.get_or_intern(next);
            let replacement = match self.constants.payload(old) {
                Some(ConstValuePayload::String(ConstStringValue::Pieces(parts))) => {
                    let mut parts = parts.clone();
                    parts[selected.piece] = ConstStringPiece::Text(next);
                    ConstStringValue::Pieces(parts)
                }
                _ => ConstStringValue::Text(next),
            };
            if operation == CollectionBuiltinOp::Remove {
                removed = Some(LiveValue::leaf(
                    self.insert_char(previous, span)?,
                    Permission::Writable,
                ));
            }
            replacement
        };
        let count = self.constants.value_count();
        let mut metadata = self
            .constants
            .metadata(collection.shape)
            .ok_or_else(collection_mutation_arity)?
            .clone();
        metadata.span = span;
        let shape = self
            .constants
            .insert_value(metadata, ConstValuePayload::String(replacement))?;
        charge_new_value_text(self.constants, self.string_table, count, self.budget)?;
        let site = self.access_site(span);
        self.state
            .storage
            .rewrite_text(allocation, shape, site, self.budget)?;
        Ok(removed)
    }

    fn value_provenance(&self, value: LiveValue) -> SyntheticInterfaceProvenance {
        let mut provenance = SyntheticInterfaceProvenance::empty();
        let mut shape = self.state.storage.current_shape(value);
        loop {
            if let Some(metadata) = self.constants.metadata(shape) {
                provenance.merge(&metadata.synthetic_interface_provenance);
            }
            match self.constants.payload(shape) {
                Some(ConstValuePayload::Coerced(inner)) => shape = *inner,
                _ => break,
            }
        }
        provenance
    }

    fn attach_provenance(
        &mut self,
        shape: ConstValueId,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<ConstValueId, ConstantFoldError> {
        if provenance.is_empty() {
            return Ok(shape);
        }
        attach_live_provenance(
            self.constants,
            self.string_table,
            self.budget,
            shape,
            provenance,
        )
    }

    fn byte_operand_type(
        &self,
        type_id: TypeId,
    ) -> Result<(FixedScalar, usize), ConstantFoldError> {
        let scalar = self
            .types
            .fixed_scalar(type_id)
            .ok_or_else(byte_encoding_invariant)?;
        let width = byte_encoding_width(scalar).ok_or_else(byte_encoding_invariant)?;
        Ok((scalar, width as usize))
    }

    fn live_fixed_scalar(&self, value: LiveValue) -> Result<FixedScalarValue, ConstantFoldError> {
        let mut shape = self.state.storage.current_shape(value);
        loop {
            match self.constants.payload(shape) {
                Some(ConstValuePayload::FixedScalar(scalar)) => return Ok(*scalar),
                Some(ConstValuePayload::Coerced(inner)) => shape = *inner,
                _ => return Err(byte_encoding_invariant()),
            }
        }
    }

    fn live_byte_octet(&self, value: LiveValue) -> Result<u8, ConstantFoldError> {
        let scalar = self.live_fixed_scalar(value)?;
        if scalar.scalar() != FixedScalar::Byte {
            return Err(byte_encoding_invariant());
        }
        let raw = scalar.as_u64().ok_or_else(byte_encoding_invariant)?;
        u8::try_from(raw).map_err(|_| byte_encoding_invariant())
    }

    fn encode_byte_operand(
        &self,
        value: LiveValue,
        expected_scalar: FixedScalar,
        width: usize,
        order: ByteOrder,
    ) -> Result<[u8; 8], ConstantFoldError> {
        let actual = self.live_fixed_scalar(value)?;
        if actual.scalar() != expected_scalar {
            return Err(byte_encoding_invariant());
        }
        let (bytes, encoded_width) = match order {
            ByteOrder::Little => encode_le(actual),
            ByteOrder::Big => encode_be(actual),
        };
        if encoded_width != width {
            return Err(byte_encoding_invariant());
        }
        Ok(bytes)
    }

    fn insert_byte_edge_values(
        &mut self,
        bytes: &[u8; 8],
        width: usize,
        span: Option<SourceSpan>,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<[LiveValue; 8], ConstantFoldError> {
        if width == 0 || width > 8 {
            return Err(byte_encoding_invariant());
        }
        let count = self.constants.value_count();
        for _ in 0..width {
            self.budget.step()?;
        }
        let byte_type = builtin_type_ids::fixed_scalar(FixedScalar::Byte);
        let mut shapes = [None; 8];
        for (slot, &byte) in bytes.iter().enumerate().take(width) {
            let scalar = FixedScalarValue::unsigned(FixedScalar::Byte, u64::from(byte))
                .ok_or_else(byte_encoding_invariant)?;
            let shape = self.constants.insert_resolved(
                byte_type,
                ConstValuePayload::FixedScalar(scalar),
                span,
            )?;
            shapes[slot] = Some(self.attach_provenance(shape, provenance)?);
        }
        charge_new_value_text(self.constants, self.string_table, count, self.budget)?;
        let fallback = shapes[0].ok_or_else(byte_encoding_invariant)?;
        let mut values = [LiveValue::leaf(fallback, Permission::Writable); 8];
        for (slot, shape) in shapes.iter().copied().enumerate() {
            if let Some(shape) = shape {
                values[slot] = LiveValue::leaf(shape, Permission::Writable);
            }
        }
        Ok(values)
    }

    pub(super) fn evaluate_collection_read(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        let inner = unwrap_fallible_expression(expression, self.builder)?;
        let (operation, receiver, arguments, span) = {
            let view = self.builder.view(inner)?;
            let ExpressionOperationView::CollectionBuiltin {
                receiver,
                facts,
                arguments,
            } = view.operation()
            else {
                return Ok(None);
            };
            let mut iter = arguments.iter();
            let first = iter.next().map(|argument| argument.value().id());
            let single = if iter.next().is_none() { first } else { None };
            (facts.operation, receiver.id(), single, view.span())
        };
        if operation == CollectionBuiltinOp::Remove {
            return self.evaluate_collection_remove(receiver, arguments, span, bindings);
        }
        if let CollectionBuiltinOp::ByteGet(order) = operation {
            return self.evaluate_byte_collection_read(
                expression, receiver, arguments, order, span, bindings,
            );
        }
        if !matches!(
            operation,
            CollectionBuiltinOp::Length | CollectionBuiltinOp::Get
        ) {
            return Ok(None);
        }
        let Some(collection) = self.evaluate_expression(receiver, bindings)? else {
            return Ok(None);
        };
        self.validate_live_value(collection, span)?;
        match operation {
            CollectionBuiltinOp::Length => {
                let result_type = match self.builder.view(expression)?.success() {
                    SuccessShape::One(type_id) => type_id,
                    _ => return Ok(None),
                };
                let length = i32::try_from(self.live_collection_length(collection, span)?)
                    .map_err(|_| {
                        unsupported_error(labels::COLLECTION_LENGTH, span, self.string_table)
                    })?;
                let scalar = moth_lexical::numeric::fixed_scalar::FixedScalarValue::signed(
                    moth_lexical::numeric::fixed_scalar::FixedScalar::I32,
                    i64::from(length),
                )
                .ok_or_else(|| {
                    unsupported_error(labels::COLLECTION_LENGTH, span, self.string_table)
                })?;
                let shape = self.constants.insert_resolved(
                    result_type,
                    ConstValuePayload::FixedScalar(scalar),
                    span,
                )?;
                Ok(Some(LiveValue::leaf(shape, Permission::Writable)))
            }
            CollectionBuiltinOp::Get => {
                let Some(index) = arguments else {
                    return Ok(None);
                };
                let collection = self.acquire_shared_value(collection, span)?;
                let Some(value) = self.evaluate_expression(index, bindings)? else {
                    return Ok(None);
                };
                let item = match constant_index(self.constants, value.shape) {
                    Some(index) => self.live_collection_item(collection, index, span)?,
                    None => {
                        // An unusable index still observes the receiver after its effects.
                        self.validate_live_value(collection, span)?;
                        None
                    }
                };
                if item.is_some() {
                    return Ok(item);
                }
                self.execute_collection_handler(
                    BuiltinErrorCode::CollectionIndexOutOfBounds,
                    bindings,
                )?;
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn evaluate_byte_collection_read(
        &mut self,
        expression: ExprId,
        receiver: ExprId,
        index: Option<ExprId>,
        order: ByteOrder,
        span: Option<SourceSpan>,
        bindings: &mut FrameBindings,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        let (result_type, node_dependencies) = {
            let view = self.builder.view(expression)?;
            let result_type = match view.success() {
                SuccessShape::One(type_id) => type_id,
                _ => return Err(byte_encoding_invariant()),
            };
            let node_dependencies = view
                .occurrence_facts()
                .map(|facts| facts.provenance.clone())
                .unwrap_or_default();
            (result_type, node_dependencies)
        };
        let (scalar, width) = self.byte_operand_type(result_type)?;
        let Some(index_expression) = index else {
            return Err(byte_encoding_invariant());
        };
        let Some(collection) = self.evaluate_expression(receiver, bindings)? else {
            return Ok(None);
        };
        self.validate_live_value(collection, span)?;
        let collection = self.acquire_shared_value(collection, span)?;
        let mut dependencies = node_dependencies;
        dependencies.merge(&self.value_provenance(collection));
        let Some(index_value) = self.evaluate_expression(index_expression, bindings)? else {
            return Ok(None);
        };
        self.validate_live_value(collection, span)?;
        dependencies.merge(&self.value_provenance(index_value));
        let index = constant_index(self.constants, index_value.shape);
        let Some(allocation) = collection.allocation else {
            self.budget.span = span;
            self.execute_collection_handler_with_provenance(
                BuiltinErrorCode::CollectionIndexOutOfBounds,
                bindings,
                &dependencies,
            )?;
            return Ok(None);
        };
        let length = self.state.storage.children(allocation).len();
        if byte_range_is_out_of_bounds(index, length, width) {
            self.budget.span = span;
            self.execute_collection_handler_with_provenance(
                BuiltinErrorCode::CollectionIndexOutOfBounds,
                bindings,
                &dependencies,
            )?;
            return Ok(None);
        }
        let start = index.ok_or_else(byte_encoding_invariant)?;
        for _ in 0..width {
            self.budget.step()?;
        }
        let mut bytes = [0u8; 8];
        let mut result_provenance = dependencies;
        for (slot, byte) in bytes[..width].iter_mut().enumerate() {
            let element =
                self.state
                    .storage
                    .validated_element(allocation, start + slot, self.budget);
            let element = match element {
                Ok(value) => value,
                Err(error) => return Err(self.storage_error(error, span)),
            };
            let Some(element) = element else {
                return Err(byte_encoding_invariant());
            };
            result_provenance.merge(&self.value_provenance(element));
            *byte = self.live_byte_octet(element)?;
        }
        let decoded = match order {
            ByteOrder::Little => decode_le(scalar, &bytes[..width]),
            ByteOrder::Big => decode_be(scalar, &bytes[..width]),
        };
        let Some(decoded) = decoded else {
            self.budget.span = span;
            self.execute_collection_handler_with_provenance(
                BuiltinErrorCode::ByteDecodeNonFinite,
                bindings,
                &result_provenance,
            )?;
            return Ok(None);
        };
        if self.state.active_handler.body.is_some() {
            // The non-failing path also depends on which values kept the catch from running.
            self.state.selection_provenance.merge(&result_provenance);
        }
        let shape = self.constants.insert_resolved(
            result_type,
            ConstValuePayload::FixedScalar(decoded),
            span,
        )?;
        let shape = self.attach_provenance(shape, &result_provenance)?;
        Ok(Some(LiveValue::leaf(shape, Permission::Writable)))
    }

    fn mutable_collection_receiver(
        &mut self,
        receiver: ExprId,
        bindings: &FrameBindings,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        let Some((root, place)) = self.resolve_live_place(receiver, bindings)? else {
            return Ok(None);
        };
        let span = self.builder.view(receiver)?.span();
        let value = self.read_place(place, span)?;
        let restriction = match value.permission {
            Permission::Writable => return Ok(Some(value)),
            Permission::RetainedReadOnly => ReadOnlyAccess::RetainedReference,
            Permission::ReadOnly
                if bindings
                    .get(&root)
                    .is_some_and(|binding| binding.place().permission.is_writable()) =>
            {
                ReadOnlyAccess::Inherited
            }
            Permission::ReadOnly => return Err(self.mutable_access_error(root, span)),
        };
        Err(ConstantFoldError::Diagnostic(read_only_mutable_access(
            DiagnosticPlace::Path(root),
            restriction,
            None,
            span,
        )))
    }

    fn evaluate_collection_remove(
        &mut self,
        receiver: ExprId,
        argument: Option<ExprId>,
        span: Option<SourceSpan>,
        bindings: &mut FrameBindings,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        let Some(collection) = self.mutable_collection_receiver(receiver, bindings)? else {
            return Ok(None);
        };
        let Some(allocation) = collection.allocation else {
            return Ok(None);
        };
        let Some(index) = argument else {
            return Ok(None);
        };
        let Some(value) = self.evaluate_expression(index, bindings)? else {
            return Ok(None);
        };
        self.validate_live_value(collection, span)?;
        if self.is_live_text(collection) {
            return self.try_edit_text(
                collection,
                CollectionBuiltinOp::Remove,
                [Some(value), None],
                span,
                bindings,
            );
        }
        let index = constant_index(self.constants, value.shape);
        let count = self.state.storage.children(allocation).len();
        if collection_index_is_out_of_bounds(self.constants, index, value.shape, count) {
            if self.state.active_handler.body.is_some() {
                self.execute_collection_handler(
                    BuiltinErrorCode::CollectionIndexOutOfBounds,
                    bindings,
                )?;
            }
            return Ok(None);
        }
        let Some(index) = index else {
            return Ok(None);
        };
        self.budget.span = span;
        let element = self.state.storage.children(allocation).nth(index);
        if let Some(element) = element {
            self.validate_live_value(element, span)?;
        }
        let site = self.access_site(span);
        self.state
            .storage
            .remove(allocation, index, site, self.budget)
    }

    pub(super) fn execute_collection_mutation(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<bool, ConstantFoldError> {
        let consumed = self.with_expression_handler(expression, |interpreter| {
            interpreter.try_collection_mutation(expression, bindings)
        })?;
        if consumed && matches!(self.state.outcome, Some(FrameOutcome::Recovered(_))) {
            self.state.outcome = None;
        }
        Ok(consumed)
    }

    fn try_collection_mutation(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<bool, ConstantFoldError> {
        let expression = unwrap_fallible_expression(expression, self.builder)?;
        let (operation, receiver, operands, span) = {
            let view = self.builder.view(expression)?;
            let ExpressionOperationView::CollectionBuiltin {
                receiver,
                facts,
                arguments,
            } = view.operation()
            else {
                return Ok(false);
            };
            let arity = match facts.operation {
                CollectionBuiltinOp::Set | CollectionBuiltinOp::ByteSet(_) => 2,
                CollectionBuiltinOp::PushGrowable
                | CollectionBuiltinOp::PushFixed
                | CollectionBuiltinOp::BytePushGrowable(_)
                | CollectionBuiltinOp::BytePushFixed(_)
                | CollectionBuiltinOp::Remove => 1,
                _ => return Ok(false),
            };
            if arguments.len() != arity {
                return Err(collection_mutation_arity());
            }
            let mut operands = [None, None];
            for (slot, argument) in arguments.iter().enumerate() {
                let value = argument.value();
                operands[slot] = Some((value.id(), value.value_type_id()?));
            }
            (facts.operation, receiver.id(), operands, view.span())
        };
        let Some(collection) = self.mutable_collection_receiver(receiver, bindings)? else {
            return Ok(false);
        };
        let Some(allocation) = collection.allocation else {
            return Err(unsupported_error(
                labels::COLLECTION_MUTATION,
                span,
                self.string_table,
            ));
        };
        let mut values = [None, None];
        for (slot, operand) in operands.into_iter().enumerate() {
            let Some((argument, scalar_type)) = operand else {
                continue;
            };
            let Some(value) = self.evaluate_expression(argument, bindings)? else {
                return Ok(true);
            };
            values[slot] = Some((value, scalar_type));
        }
        self.budget.span = span;
        self.validate_live_value(collection, span)?;
        for (value, _) in values.into_iter().flatten() {
            self.validate_live_value(value, span)?;
        }
        if operation.is_byte_encoding() {
            self.try_byte_collection_mutation(operation, collection, values, expression, bindings)?;
            return Ok(true);
        }
        let values = values.map(|slot| slot.map(|(value, _)| value));
        if self.is_live_text(collection) {
            self.try_edit_text(collection, operation, values, span, bindings)?;
            return Ok(true);
        }
        let site = self.access_site(span);
        let count = self.state.storage.children(allocation).len();
        match (operation, values) {
            (
                CollectionBuiltinOp::PushGrowable | CollectionBuiltinOp::PushFixed,
                [Some(value), None],
            ) => {
                if operation == CollectionBuiltinOp::PushFixed {
                    let Some(metadata) = self.constants.metadata(collection.shape) else {
                        return Err(unsupported_error(
                            labels::FIXED_COLLECTION_PUSH,
                            span,
                            self.string_table,
                        ));
                    };
                    let Some(capacity) = self.types.collection_fixed_capacity(metadata.type_id)
                    else {
                        return Err(unsupported_error(
                            labels::FIXED_COLLECTION_PUSH,
                            span,
                            self.string_table,
                        ));
                    };
                    if count >= capacity {
                        if self.state.active_handler.body.is_none() {
                            return Err(unsupported_error(
                                labels::FIXED_COLLECTION_PUSH,
                                span,
                                self.string_table,
                            ));
                        }
                        self.execute_collection_handler(
                            BuiltinErrorCode::CollectionFixedCapacityExceeded,
                            bindings,
                        )?;
                        return Ok(true);
                    }
                }
                if !self
                    .state
                    .storage
                    .push(allocation, value, site, self.budget)?
                {
                    return Err(unsupported_error(
                        labels::COLLECTION_MUTATION,
                        span,
                        self.string_table,
                    ));
                }
            }
            (CollectionBuiltinOp::Set, [Some(index_value), Some(value)]) => {
                let index = constant_index(self.constants, index_value.shape);
                if collection_index_is_out_of_bounds(
                    self.constants,
                    index,
                    index_value.shape,
                    count,
                ) {
                    self.handle_collection_bounds_error(span, bindings)?;
                    return Ok(true);
                }
                let Some(index) = index else {
                    return Err(unsupported_error(
                        labels::COLLECTION_MUTATION,
                        span,
                        self.string_table,
                    ));
                };
                let Some(place) = self.state.storage.project(collection, index)? else {
                    return Err(unsupported_error(
                        labels::COLLECTION_MUTATION,
                        span,
                        self.string_table,
                    ));
                };
                if !self.replace_live_place(place, value, span)? {
                    return Err(unsupported_error(
                        labels::COLLECTION_MUTATION,
                        span,
                        self.string_table,
                    ));
                }
            }
            (CollectionBuiltinOp::Remove, [Some(index_value), None]) => {
                let index = constant_index(self.constants, index_value.shape);
                if collection_index_is_out_of_bounds(
                    self.constants,
                    index,
                    index_value.shape,
                    count,
                ) {
                    self.handle_collection_bounds_error(span, bindings)?;
                    return Ok(true);
                }
                let Some(index) = index else {
                    return Err(unsupported_error(
                        labels::COLLECTION_REMOVAL,
                        span,
                        self.string_table,
                    ));
                };
                self.state
                    .storage
                    .remove(allocation, index, site, self.budget)?;
            }
            _ => return Err(collection_mutation_arity()),
        }
        Ok(true)
    }

    fn try_byte_collection_mutation(
        &mut self,
        operation: CollectionBuiltinOp,
        collection: LiveValue,
        values: [Option<(LiveValue, TypeId)>; 2],
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let allocation = collection.allocation.ok_or_else(byte_encoding_invariant)?;
        let view = self.builder.view(expression)?;
        let span = view.span();
        let mut receiver_provenance = view
            .occurrence_facts()
            .map(|facts| facts.provenance.clone())
            .unwrap_or_default();
        let value_slot = operation
            .byte_value_slot()
            .ok_or_else(byte_encoding_invariant)?;
        let (value, scalar_type) = values[value_slot].ok_or_else(byte_encoding_invariant)?;
        let (scalar, width) = self.byte_operand_type(scalar_type)?;
        let order = match operation {
            CollectionBuiltinOp::ByteSet(order)
            | CollectionBuiltinOp::BytePushGrowable(order)
            | CollectionBuiltinOp::BytePushFixed(order) => order,
            _ => return Err(byte_encoding_invariant()),
        };
        receiver_provenance.merge(&self.value_provenance(collection));
        let value_provenance = self.value_provenance(value);
        // A returned buffer can outlive the value block that selected the
        // write. Its contents depend on that selection even on caught failure.
        self.state
            .write_provenance
            .merge(&self.state.selection_provenance);
        self.state.write_provenance.merge(&receiver_provenance);
        self.state.write_provenance.merge(&value_provenance);
        let count = self.state.storage.children(allocation).len();
        let (start, bytes, is_set, row_provenance) =
            if matches!(operation, CollectionBuiltinOp::ByteSet(_)) {
                let (offset_value, _) = values[0].ok_or_else(byte_encoding_invariant)?;
                let offset_provenance = self.value_provenance(offset_value);
                self.state.write_provenance.merge(&offset_provenance);
                let offset = constant_index(self.constants, offset_value.shape);
                if byte_range_is_out_of_bounds(offset, count, width) {
                    let mut dependencies = receiver_provenance;
                    dependencies.merge(&value_provenance);
                    dependencies.merge(&offset_provenance);
                    self.handle_collection_bounds_error_with_provenance(
                        span,
                        bindings,
                        &dependencies,
                    )?;
                    return Ok(());
                }
                let start = offset.ok_or_else(byte_encoding_invariant)?;
                let bytes = self.encode_byte_operand(value, scalar, width, order)?;
                let mut provenance = value_provenance;
                provenance.merge(&offset_provenance);
                (start, bytes, true, provenance)
            } else {
                if matches!(operation, CollectionBuiltinOp::BytePushFixed(_)) {
                    let Some(metadata) = self.constants.metadata(collection.shape) else {
                        return Err(unsupported_error(
                            labels::FIXED_COLLECTION_PUSH,
                            span,
                            self.string_table,
                        ));
                    };
                    let Some(capacity) = self.types.collection_fixed_capacity(metadata.type_id)
                    else {
                        return Err(unsupported_error(
                            labels::FIXED_COLLECTION_PUSH,
                            span,
                            self.string_table,
                        ));
                    };
                    if count.checked_add(width).is_none_or(|end| end > capacity) {
                        if self.state.active_handler.body.is_none() {
                            return Err(unsupported_error(
                                labels::FIXED_COLLECTION_PUSH,
                                span,
                                self.string_table,
                            ));
                        }
                        let mut dependencies = receiver_provenance;
                        dependencies.merge(&value_provenance);
                        self.execute_collection_handler_with_provenance(
                            BuiltinErrorCode::CollectionFixedCapacityExceeded,
                            bindings,
                            &dependencies,
                        )?;
                        return Ok(());
                    }
                }
                let max_length = i32::MAX as usize;
                if count > max_length || width > max_length - count {
                    return Err(unsupported_error(
                        labels::COLLECTION_MUTATION,
                        span,
                        self.string_table,
                    ));
                }
                let bytes = self.encode_byte_operand(value, scalar, width, order)?;
                (0, bytes, false, value_provenance)
            };
        let byte_values = self.insert_byte_edge_values(&bytes, width, span, &row_provenance)?;
        let site = self.access_site(span);
        let committed = if is_set {
            if width == 1 {
                let Some(place) = self.state.storage.project(collection, start)? else {
                    return Err(unsupported_error(
                        labels::COLLECTION_MUTATION,
                        span,
                        self.string_table,
                    ));
                };
                self.replace_live_place(place, byte_values[0], span)?
            } else {
                self.state.storage.replace_scalar_segment(
                    allocation,
                    start,
                    &byte_values[..width],
                    site,
                    self.budget,
                )?
            }
        } else if width == 1 {
            self.state
                .storage
                .push(allocation, byte_values[0], site, self.budget)?
        } else {
            self.state.storage.push_scalar_segment(
                allocation,
                &byte_values[..width],
                site,
                self.budget,
            )?
        };
        if !committed {
            return Err(unsupported_error(
                labels::COLLECTION_MUTATION,
                span,
                self.string_table,
            ));
        }
        if self.state.active_handler.body.is_some() {
            self.state.selection_provenance.merge(&receiver_provenance);
        }
        Ok(())
    }

    fn handle_collection_bounds_error(
        &mut self,
        span: Option<SourceSpan>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        if self.state.active_handler.body.is_none() {
            return Err(unsupported_error(
                labels::COLLECTION_BOUNDS_ERROR,
                span,
                self.string_table,
            ));
        }
        self.execute_collection_handler(BuiltinErrorCode::CollectionIndexOutOfBounds, bindings)
    }

    fn handle_collection_bounds_error_with_provenance(
        &mut self,
        span: Option<SourceSpan>,
        bindings: &mut FrameBindings,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<(), ConstantFoldError> {
        if self.state.active_handler.body.is_none() {
            return Err(unsupported_error(
                labels::COLLECTION_BOUNDS_ERROR,
                span,
                self.string_table,
            ));
        }
        self.execute_collection_handler_with_provenance(
            BuiltinErrorCode::CollectionIndexOutOfBounds,
            bindings,
            provenance,
        )
    }

    /// Resolves one place's field/index projections to index constants before value-graph updates.
    pub(super) fn evaluate_place_projections(
        &mut self,
        place: PlaceId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<(PathId, Vec<ResolvedPlaceProjection>)>, ConstantFoldError> {
        let (root, projections) = {
            let place_view = self.builder.place(place)?;
            let projections = place_view
                .projections()
                .map(|projection| match projection {
                    PlaceProjectionView::Field { field, .. } => Ok((Some(field), None)),
                    PlaceProjectionView::Index { index, .. } => Ok((None, Some(index.id()))),
                })
                .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
            (place_view.metadata().root, projections)
        };
        let mut resolved = Vec::with_capacity(projections.len());
        for (field, index) in projections {
            match (field, index) {
                (Some(field), _) => {
                    resolved.push(ResolvedPlaceProjection::Field(field));
                }
                (_, Some(index)) => {
                    let Some(value) = self.evaluate_expression(index, bindings)? else {
                        return Ok(None);
                    };
                    let Some(index) = constant_index(self.constants, value.shape) else {
                        return Err(unsupported_error(
                            labels::PLACE_PROJECTION,
                            self.builder.view(index).ok().and_then(|view| view.span()),
                            self.string_table,
                        ));
                    };
                    resolved.push(ResolvedPlaceProjection::Index(index));
                }
                (None, None) => unreachable!("a place projection is a field or an index"),
            }
        }
        Ok(Some((root, resolved)))
    }
}

/// True when a resolved collection index cannot address the collection.
fn collection_index_is_out_of_bounds(
    constants: &ConstValueStore,
    index: Option<usize>,
    index_value: ConstValueId,
    item_count: usize,
) -> bool {
    match index {
        Some(index) => index >= item_count,
        None => fixed_scalar_is_negative(constants, index_value),
    }
}

/// True when a byte operation's offset cannot contain its whole encoded scalar.
fn byte_range_is_out_of_bounds(index: Option<usize>, length: usize, width: usize) -> bool {
    match index {
        Some(offset) => length < width || offset > length - width,
        None => true,
    }
}

#[cfg(test)]
#[path = "tests/byte_encoding.rs"]
mod byte_encoding_tests;
