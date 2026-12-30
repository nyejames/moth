//! Lowers closures where an expression forms them.
//!
//! WHAT: lowers each closure body into its own function and records which surrounding bindings the
//!       body reads, writes or lends. Those bindings become the function's leading parameters.
//! WHY: the forming function knows the body, unlike the receiver, so a separate effect contract
//!      tells it what the body may do to exclusive captures.

use rustc_hash::FxHashSet;
use std::convert::Infallible;
use std::rc::Rc;

use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::ast::ast_nodes::{AstNode, NodeKind};
use crate::compiler_frontend::ast::expressions::expression_store::ExpressionStore;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::builtins::CollectionBuiltinOp;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::callable_returns::CallableReturnShape;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::external_packages::{
    CallTarget, CallbackContractId, ExternalFunctionId,
};
use crate::compiler_frontend::hir::blocks::HirLocal;
use crate::compiler_frontend::hir::expression_store::{HirConstructionFailure, HirValueRange};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirMapOp, ValueKind};
use crate::compiler_frontend::hir::functions::{HirFunctionOrigin, HirFunctionReturnContract};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_datatypes::{
    HirTypeClass, classify_hir_type, reachable_types,
};
use crate::compiler_frontend::hir::hir_expression::LoweredExpression;
use crate::compiler_frontend::hir::hir_side_table::HirLocalOriginKind;
use crate::compiler_frontend::hir::ids::{FunctionId, HirValueId, LocalId};
use crate::compiler_frontend::hir::module::ClosureEffect;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::public_call_summary::CallField;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;

use crate::compiler_frontend::hir::hir_statement::callbacks::OpaqueInput;

/// A surrounding binding that a closure body uses.
#[derive(Clone, Debug)]
pub(in crate::compiler_frontend::hir) struct Capture {
    binding: PathId,
    local: LocalId,
    /// Types the body writes through this capture. Any write makes the capture exclusive.
    written: Vec<TypeId>,
    /// Types the body loads from this capture without copying.
    lent: Vec<TypeId>,
}

impl Capture {
    fn edits_text(&self) -> bool {
        self.written.contains(&builtin_type_ids::CHAR)
    }
}

/// A closure body waiting for the expression that forms it.
#[derive(Debug)]
pub(in crate::compiler_frontend::hir) struct UnformedClosure {
    signature: FunctionSignature,
    body: Vec<AstNode>,
    span: Option<SourceSpan>,
}

/// A lowered closure body and the bindings it takes ahead of its inputs.
#[derive(Clone, Debug)]
pub(in crate::compiler_frontend::hir) struct FormedClosure {
    pub(in crate::compiler_frontend::hir) function: FunctionId,
    /// Exclusive captures first, led by those whose text the body may change.
    captures: Rc<[Capture]>,
    exclusive: usize,
    /// The leading captures whose text the body may change in place.
    edits_text: usize,
    /// What the body may do to its exclusive captures, `covered` of them at a time.
    effects: Rc<[CallbackContractId]>,
    covered: usize,
}

impl FormedClosure {
    pub(in crate::compiler_frontend::hir) fn origin(&self) -> HirFunctionOrigin {
        HirFunctionOrigin::Closure {
            captures: self.captures.len() as u32,
        }
    }
}

impl HirBuilder<'_> {
    /// Hold back the closure bodies of a module until something forms them.
    ///
    /// WHY: a body's leading parameters are the bindings it reads around it, which are only known
    ///      where it is formed. A closure in discarded code is never formed and gets no function.
    pub(in crate::compiler_frontend::hir) fn take_closure_bodies(&mut self, ast: &mut Ast) {
        if ast.closures.is_empty() {
            return;
        }
        for node in &mut ast.nodes {
            if let NodeKind::Function(path, signature, body) = &mut node.kind
                && ast.closures.contains(path)
            {
                self.unformed_closures.insert(
                    *path,
                    UnformedClosure {
                        signature: signature.clone(),
                        body: std::mem::take(body),
                        span: node.span,
                    },
                );
            }
        }
    }

    pub(in crate::compiler_frontend::hir) fn lower_closure_expression(
        &mut self,
        expressions: &ExpressionStore,
        path: PathId,
        type_id: TypeId,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        let closure = match self.formed_closures.get(&path) {
            Some(closure) => closure.clone(),
            None => self.form_closure(expressions, path)?,
        };
        let mut captures = Vec::with_capacity(closure.captures.len());
        for (index, capture) in closure.captures.iter().enumerate() {
            let local = self.local_for(&capture.binding)?.ok_or_else(|| {
                InfrastructureFailure::hir_transformation(
                    "a closure captured a binding that its forming scope cannot read",
                )
            })?;
            let ty = self.local_type_id_or_error(local)?;
            let region = self.current_region_or_error()?;
            // A place keeps the caller's own binding, which is the one the body writes.
            let value_kind = if index < closure.exclusive {
                self.note_capture_write(local, &capture.written);
                ValueKind::Place
            } else {
                ValueKind::RValue
            };
            if let Some(outer) = self.captures.iter_mut().find(|outer| outer.local == local) {
                extend_types(&mut outer.lent, &capture.lent);
            }
            let load = HirExpressionKind::Load(HirPlace::local(local));
            captures.push(self.make_expression(span, load, ty, value_kind, region)?);
        }
        let (exclusives, shared) = captures.split_at(closure.exclusive);
        for (&effect, written) in closure
            .effects
            .iter()
            .zip(exclusives.chunks(closure.covered))
        {
            let operands: Vec<_> = written.iter().chain(shared).copied().collect();
            let statement = HirStatement {
                id: self.allocate_node_id(),
                kind: HirStatementKind::Call {
                    target: CallTarget::Callback(effect),
                    args: self.module.expressions.append_values(&operands, *span)?,
                    results: Vec::new(),
                },
                span: *span,
            };
            self.side_table.map_statement(*span, &statement);
            self.pending_closure_effects.push(statement);
        }
        let captures = self.module.expressions.append_values(&captures, *span)?;
        let region = self.current_region_or_error()?;
        let ty = self.lower_type_id(type_id)?;
        Ok(LoweredExpression {
            prelude: Vec::new(),
            value: self.make_expression(
                span,
                HirExpressionKind::Closure {
                    body: closure.function,
                    captures,
                    exclusive: closure.exclusive as u32,
                    edits_text: closure.edits_text as u32,
                },
                ty,
                ValueKind::RValue,
                region,
            )?,
        })
    }

    fn form_closure(
        &mut self,
        expressions: &ExpressionStore,
        path: PathId,
    ) -> Result<FormedClosure, HirConstructionFailure> {
        let UnformedClosure {
            signature,
            body,
            span,
        } = self.unformed_closures.remove(&path).ok_or_else(|| {
            InfrastructureFailure::hir_transformation("a closure expression has no body")
        })?;
        self.register_function_declaration(&path, &signature, &span)?;
        let function = self.resolve_function_id_or_error(&path)?;

        let first_block = self.module.blocks.len();
        self.suspend_function();
        let lowered =
            self.lower_resolved_function_body(expressions, function, &signature, &body, &span);
        let mut captures = self.resume_function()?;
        lowered?;
        captures.sort_by_key(|capture| (capture.written.is_empty(), !capture.edits_text()));
        let edits_text = captures.partition_point(Capture::edits_text);
        let exclusive = captures.partition_point(|capture| !capture.written.is_empty());
        let spreads = self.note_kept_captures(&mut captures, function, first_block)?;

        // Captures that can't come to share a value have separate effects, so the values that one
        // gains are never mistaken for the values of another.
        let (exclusives, shared) = captures.split_at(exclusive);
        let joint = spreads || exclusives.iter().any(|capture| !capture.lent.is_empty());
        let covered = if joint { exclusive.max(1) } else { 1 };
        let mut effects = Vec::new();
        for (index, written) in exclusives.chunks(covered).enumerate() {
            let inputs = written
                .iter()
                .chain(shared)
                .map(|capture| {
                    Ok(OpaqueInput {
                        ty: self.local_type_id_or_error(capture.local)?,
                        written: capture.written.clone(),
                        lent: capture.lent.clone(),
                    })
                })
                .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
            let returns =
                HirFunctionReturnContract::returns(CallableReturnShape::from_slots([], None));
            let mut summary = self.opaque_summary(&inputs, &returns)?;
            // Nothing runs here. The call that takes the closure delivers any failure.
            summary.escapes_builtin_failure = false;
            let effect = self.publish_opaque_contract(summary, returns)?;
            let first = index * covered;
            self.module.closure_effects.insert(
                effect,
                ClosureEffect {
                    body: function,
                    captures: first..first + written.len(),
                },
            );
            effects.push(effect);
        }

        let locals = captures.iter().map(|capture| capture.local);
        self.function_mut_by_id_or_error(function)?
            .params
            .splice(0..0, locals);
        let closure = FormedClosure {
            function,
            captures: captures.into(),
            exclusive,
            edits_text,
            effects: effects.into(),
            covered,
        };
        self.formed_closures.insert(path, closure.clone());
        Ok(closure)
    }

    /// The current function's local for a binding, capturing it when a surrounding body owns it.
    pub(in crate::compiler_frontend::hir) fn local_for(
        &mut self,
        binding: &PathId,
    ) -> Result<Option<LocalId>, HirConstructionFailure> {
        if let Some(local) = self.locals_by_name.get(binding) {
            return Ok(Some(*local));
        }
        let Some(captured) = self.surrounding_local(binding) else {
            return Ok(None);
        };
        let ty = self.local_type_id_or_error(captured)?;
        let function = self.current_function_id_or_error()?;
        let entry = self.function_by_id_or_error(function)?.entry;
        let local = HirLocal {
            id: self.allocate_local_id(),
            ty,
            mutable: false,
            region: self.block_by_id_or_error(entry)?.region,
            span: None,
        };
        let id = local.id;
        self.side_table.map_local_source(&local);
        self.register_local_in_block(entry, local)?;
        self.side_table.bind_local_name(id, *binding);
        self.side_table
            .bind_local_origin(id, HirLocalOriginKind::User, None, None);
        self.locals_by_name.insert(*binding, id);
        self.captures.push(Capture {
            binding: *binding,
            local: id,
            written: Vec::new(),
            lent: Vec::new(),
        });
        Ok(Some(id))
    }

    fn local_mut_by_id(&mut self, local: LocalId) -> Option<&mut HirLocal> {
        let (block, index) = *self.local_index_by_id.get(&local)?;
        Some(&mut self.module.blocks[block].locals[index])
    }

    /// Record that this closure body writes these types through a surrounding binding.
    pub(in crate::compiler_frontend::hir) fn note_capture_write(
        &mut self,
        local: LocalId,
        types: &[TypeId],
    ) {
        if let Some(capture) = self
            .captures
            .iter_mut()
            .find(|capture| capture.local == local)
        {
            extend_types(&mut capture.written, types);
            if let Some(local) = self.local_mut_by_id(local) {
                local.mutable = true;
            }
        }
    }

    /// Record the entries that a built-in container edit writes through a capture.
    pub(in crate::compiler_frontend::hir) fn note_capture_entry_write(
        &mut self,
        local: LocalId,
        container: HirValueId,
    ) {
        if !self.captures.is_empty() {
            let ty = self.module.expressions.expression(container).ty;
            let mut types = Vec::with_capacity(2);
            let _: Result<(), Infallible> =
                CallField::for_each_child(ty, &self.type_environment, |_, child| {
                    types.push(child);
                    Ok(())
                });
            self.note_capture_write(local, &types);
        }
    }

    /// Record a capture handed on with `~`, whose new holder may write anything inside it.
    pub(in crate::compiler_frontend::hir) fn note_mutable_capture_use(
        &mut self,
        local: LocalId,
        value: HirValueId,
    ) {
        if !self.captures.is_empty() {
            let ty = self.module.expressions.expression(value).ty;
            let types = reachable_types(ty, &self.type_environment);
            self.note_capture_write(local, &types);
        }
    }

    /// Writes reach a capture directly or through a mutable name for part of it.
    pub(in crate::compiler_frontend::hir) fn note_written_captures(
        &mut self,
        statement: &HirStatementKind,
    ) {
        if self.captures.is_empty() {
            return;
        }
        let HirStatementKind::Write { target, value } = statement else {
            return;
        };
        let written = self.module.expressions.expression(*value);
        let ty = written.ty;
        let loaded = match written.kind {
            HirExpressionKind::Load(place) => Some(place.root),
            _ => None,
        };
        let name = match *target {
            HirWriteTarget::AssignPlace(place) => {
                self.note_capture_write(place.root, &[ty]);
                if !place.projections.is_empty() {
                    return;
                }
                place.root
            }
            HirWriteTarget::DefineLocal(name) => name,
        };
        // Both forms give a mutable name to the value they load.
        if let Some(source) = loaded
            && self.side_table.local_origin_kind(name) == Some(HirLocalOriginKind::User)
            && self.local_mut_by_id(name).is_some_and(|name| name.mutable)
        {
            self.note_mutable_capture_use(source, *value);
        }
    }

    /// Whether an uncopied value of this type can be kept, or hand over something that can.
    fn lends(&self, ty: TypeId) -> Result<bool, HirConstructionFailure> {
        let types = &self.type_environment;
        let class = classify_hir_type(ty, types)?;
        if class != HirTypeClass::Function {
            return Ok(class.has_in_place_mutation_surface());
        }
        let Some(TypeDefinition::Function(callback)) = types.get(ty) else {
            return Ok(false);
        };
        let Some(returns) = callback.return_contract.ordinary() else {
            return Ok(false);
        };
        for &result in returns.success().iter().chain(&returns.error()) {
            if classify_hir_type(result, types)?.has_in_place_mutation_surface() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Record what a body may keep of its captures, and report whether a value it stores could
    /// end up in two of them.
    ///
    /// WHAT: follows every operand that its operation can keep back to the bindings it loads. An
    ///       operation that only reads its operand can't keep it, and a closure formed inside the
    ///       body recorded its own loads. One value can reach two captures only through a binding
    ///       that is used twice, a call that is handed a capture to write, or several results.
    fn note_kept_captures(
        &self,
        captures: &mut [Capture],
        function: FunctionId,
        first_block: usize,
    ) -> Result<bool, HirConstructionFailure> {
        let expressions = &self.module.expressions;
        let mut kept = Vec::new();
        let mut loaded_locals = Vec::new();
        let mut spreads = false;
        // The entry block came with the function's declaration.
        let entry = self.block_by_id_or_error(self.function_by_id_or_error(function)?.entry)?;
        for block in std::iter::once(entry).chain(&self.module.blocks[first_block..]) {
            for statement in &block.statements {
                match &statement.kind {
                    HirStatementKind::Write { value, .. }
                    | HirStatementKind::PushRuntimeFragment { value, .. } => kept.push(*value),
                    HirStatementKind::Call {
                        target,
                        args,
                        results,
                    } => {
                        spreads |= self.keep_call_operands(target, *args, captures, &mut kept)?
                            || results.len() > 1;
                    }
                    HirStatementKind::MapOp {
                        op, receiver, args, ..
                    } => self.keep_map_operands(*op, *receiver, *args, &mut kept),
                    _ => {}
                }
            }
            match &block.terminator {
                HirTerminator::Jump { args, .. } => {
                    for argument in args {
                        loaded_locals.push((
                            argument.source,
                            self.local_type_id_or_error(argument.source)?,
                        ));
                    }
                }
                HirTerminator::Invoke {
                    operation: HirFallibleOperation::Call { target, args },
                    success_results,
                    ..
                } => {
                    spreads |= self.keep_call_operands(target, *args, captures, &mut kept)?
                        || success_results.len() > 1;
                }
                HirTerminator::Invoke {
                    operation: HirFallibleOperation::MapOp { op, receiver, args },
                    ..
                } => self.keep_map_operands(*op, *receiver, *args, &mut kept),
                HirTerminator::NeverCall { target, args } => {
                    spreads |= self.keep_call_operands(target, *args, captures, &mut kept)?;
                }
                HirTerminator::Return(values) => kept.extend(expressions.values(*values)),
                HirTerminator::ReturnError(value) => kept.push(*value),
                _ => {}
            }
        }
        while let Some(id) = kept.pop() {
            let value = expressions.expression(id);
            match value.kind {
                HirExpressionKind::Load(place) => loaded_locals.push((place.root, value.ty)),
                HirExpressionKind::Closure { .. }
                | HirExpressionKind::Copy(_)
                | HirExpressionKind::BinOp { .. }
                | HirExpressionKind::UnaryOp { .. }
                | HirExpressionKind::Cast { .. } => {}
                _ => kept.extend(expressions.child_values(id)),
            }
        }
        let mut used = FxHashSet::default();
        for (local, ty) in loaded_locals {
            if !self.lends(ty)? {
                continue;
            }
            let capture = captures.iter_mut().find(|capture| capture.local == local);
            // A callback may return the same value each time.
            if capture.is_none()
                || classify_hir_type(ty, &self.type_environment)? == HirTypeClass::Function
            {
                spreads |= !used.insert(local);
            }
            if let Some(capture) = capture
                && !capture.lent.contains(&ty)
            {
                let types = reachable_types(ty, &self.type_environment);
                extend_types(&mut capture.lent, &types);
            }
        }
        Ok(spreads)
    }

    /// Collect what a call may keep, and report whether it may write through a capture.
    fn keep_call_operands(
        &self,
        target: &CallTarget,
        args: HirValueRange,
        captures: &[Capture],
        kept: &mut Vec<HirValueId>,
    ) -> Result<bool, HirConstructionFailure> {
        if self.module.is_closure_effect(target) {
            return Ok(true);
        }
        let expressions = &self.module.expressions;
        let args = expressions.values(args);
        if let CallTarget::External(id) = target
            && let Some(op) = CollectionBuiltinOp::from_external_function_id(*id)
        {
            kept.extend(match op {
                CollectionBuiltinOp::Length => &[],
                // Decoding produces a fresh scalar and encoding stores bytes, not the input.
                op if op.is_byte_encoding() => &[],
                op if op.only_replaces_entries() => &args[1..],
                _ => args,
            });
            return Ok(false);
        }
        kept.extend(args);
        for &arg in args {
            let value = expressions.expression(arg);
            if value.value_kind == ValueKind::Place
                && let HirExpressionKind::Load(place) = value.kind
                && captures
                    .iter()
                    .any(|capture| capture.local == place.root && !capture.written.is_empty())
                && self.lends(value.ty)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn keep_map_operands(
        &self,
        op: HirMapOp,
        receiver: HirValueId,
        args: HirValueRange,
        kept: &mut Vec<HirValueId>,
    ) {
        match op {
            HirMapOp::Contains | HirMapOp::Length | HirMapOp::Clear => {}
            HirMapOp::Set => kept.extend(self.module.expressions.values(args)),
            HirMapOp::Get | HirMapOp::Remove => kept.push(receiver),
        }
    }
}

pub(in crate::compiler_frontend::hir) fn only_replaces_entries(id: ExternalFunctionId) -> bool {
    CollectionBuiltinOp::from_external_function_id(id)
        .is_some_and(CollectionBuiltinOp::only_replaces_entries)
}

fn extend_types(types: &mut Vec<TypeId>, added: &[TypeId]) {
    for ty in added {
        if !types.contains(ty) {
            types.push(*ty);
        }
    }
}
