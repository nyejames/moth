//! Declaration and symbol-registration helpers for HIR statement lowering.
//!
//! WHAT: owns top-level declaration registration, module-constant lowering, and local creation.
//! WHY: these paths build the HIR symbol tables and compile-time data pool that later control-flow
//! lowering depends on.
//!
//! ## Diagnostic boundary
//!
//! `InfrastructureFailure::hir_transformation` in this module means an internal
//! HIR transformation or lowering invariant failure only. Normal user-facing source failures
//! must be emitted during AST processing or earlier.
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::source::SourceSpan;

use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationValue, NodeKind};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValueGraphVisit, ConstValueId, ConstValueMetadata, ConstValueStore,
    ConstValueVisit,
};
use crate::compiler_frontend::ast::expressions::expression_store::ExpressionStore;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastPolicyId, is_folded_collection_capacity_erasure,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::TypeId;
use crate::compiler_frontend::datatypes::generic_identity_bridge::TypeIdentityKey;
use crate::compiler_frontend::datatypes::number::NumberValue;
use crate::compiler_frontend::hir::blocks::HirLocal;
use crate::compiler_frontend::hir::expression_store::HirVariantFieldRange;
use crate::compiler_frontend::hir::expressions::{
    HirExpressionKind, HirMapEntry, HirVariantCarrier, HirVariantField, OPTION_SOME_VARIANT_INDEX,
    ValueKind,
};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_expression::{LoweredExpression, LoweredResults};
use crate::compiler_frontend::hir::hir_side_table::{HirLocalOriginKind, HirLocation};
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId, RegionId};
use crate::compiler_frontend::hir::regions::HirRegion;
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::structs::{HirField, HirStruct};
use crate::compiler_frontend::hir::terminators::HirTerminator;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;

#[derive(Default)]
struct ConstGraphLowering {
    prelude: Vec<HirStatement>,
    // Indices follow first occurrence, but initialisers complete in dependency order.
    definitions: Vec<Option<LocalId>>,
}

impl<'a> HirBuilder<'a> {
    // WHAT: pre-registers all structs and functions before any HIR body lowering starts.
    // WHY: later statement and expression lowering relies on complete symbol tables for stable ID lookups.
    pub(crate) fn prepare_hir_declarations(
        &mut self,
        ast: &Ast,
    ) -> Result<(), HirConstructionFailure> {
        // Register choices FIRST so struct and function signature lowering can resolve them.
        // WHY: choices are nominal types discovered from AST declarations. Pre-registering
        //      them before expression lowering ensures `resolve_choice_id` is a pure
        //      lookup and never needs lazy creation.
        for choice_def in &ast.choice_definitions {
            self.register_choice_id(&choice_def.nominal_path)?;
        }

        for definition in &ast.imported_struct_definitions {
            self.register_struct_declaration(&definition.nominal_path, &None)?;
        }

        for node in &ast.nodes {
            if let NodeKind::StructDefinition(name, _) = &node.kind {
                self.register_struct_declaration(name, &node.span)?;
            }
        }

        for node in &ast.nodes {
            match &node.kind {
                NodeKind::Function(name, signature, _) => {
                    self.register_function_declaration(name, signature, &node.span)?;
                }
                NodeKind::EntryStart(signature, _) => {
                    self.register_entry_function(signature, &node.span)?;
                }
                _ => {}
            }
        }

        self.validate_entry_presence(ast)
    }

    /// Lower one folded value as its own runtime materialisation.
    pub(crate) fn lower_const_store_expression(
        &mut self,
        value_id: ConstValueId,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        let placeholder =
            ConstValueStore::with_execution_meter(self.module_const_values.execution_meter());
        let store = std::mem::replace(&mut self.module_const_values, placeholder);
        let mut graph = ConstGraphLowering::default();
        let value = store.fold_value_graph(value_id, &mut |metadata, event| {
            self.lower_const_graph_node(&mut graph, span, metadata, event)
        });
        if value.is_ok()
            && let Some(provenance) = store.folded_string_provenance(value_id)
        {
            // A named read, copy, or projection reaches this same selected value. Record its
            // emitted dependency in the block that materialises it without walking its siblings.
            self.accumulate_block_provenance(provenance.as_ref());
        }
        self.module_const_values = store;
        Ok(LoweredExpression {
            prelude: graph.prelude,
            value: value?,
        })
    }

    /// Lower all the validated slots of one folded result with a shared allocation context.
    pub(crate) fn lower_const_store_expressions(
        &mut self,
        roots: &[ConstValueId],
        span: &Option<SourceSpan>,
    ) -> Result<LoweredResults, HirConstructionFailure> {
        if roots.is_empty() {
            return Ok(LoweredResults {
                prelude: Vec::new(),
                values: Vec::new(),
            });
        }
        let placeholder =
            ConstValueStore::with_execution_meter(self.module_const_values.execution_meter());
        let store = std::mem::replace(&mut self.module_const_values, placeholder);
        let mut graph = ConstGraphLowering::default();
        let mut values = Vec::with_capacity(roots.len());
        let result = store
            .fold_value_graph_roots(roots, |metadata, event| {
                self.lower_const_graph_node(&mut graph, span, metadata, event)
            })
            .try_for_each(|value| {
                values.push(value?);
                Ok::<_, HirConstructionFailure>(())
            });
        if result.is_ok() {
            for &root in roots {
                if let Some(provenance) = store.folded_string_provenance(root) {
                    self.accumulate_block_provenance(provenance.as_ref());
                }
            }
        }
        self.module_const_values = store;
        result?;
        Ok(LoweredResults {
            prelude: graph.prelude,
            values,
        })
    }

    fn lower_const_graph_node(
        &mut self,
        graph: &mut ConstGraphLowering,
        span: &Option<SourceSpan>,
        metadata: &ConstValueMetadata,
        event: ConstValueGraphVisit<'_, HirValueId>,
    ) -> Result<HirValueId, HirConstructionFailure> {
        let region = self.current_region_or_error()?;
        let ty = self.lower_type_id(metadata.type_id)?;
        let local = match event {
            ConstValueGraphVisit::Reference(index) => graph
                .definitions
                .get(index)
                .copied()
                .flatten()
                .ok_or_else(|| {
                    InfrastructureFailure::hir_transformation(
                        "Folded reference reached HIR before its allocation definition",
                    )
                })?,
            ConstValueGraphVisit::Value {
                visit, definition, ..
            } => {
                let value = self.lower_const_store_payload(
                    span,
                    metadata.type_id,
                    ty,
                    region,
                    visit,
                    // Without a definition there is no runtime load anywhere in the children.
                    !graph.prelude.is_empty(),
                )?;
                let Some(index) = definition else {
                    return Ok(value);
                };
                let initializer = self.module.expressions.expression(value);
                let value = if initializer.ty == ty {
                    value
                } else {
                    // Other transparent coercions may retype a constructor, but a load's
                    // type must still agree with its place.
                    if matches!(initializer.kind, HirExpressionKind::Load(_)) {
                        return Err(InfrastructureFailure::hir_transformation(
                            "Folded coercion changes the type of a shared allocation load",
                        )
                        .into());
                    }
                    self.replace_expression_metadata(value, span, Some(ty), None)?
                };
                let local = self.allocate_temp_local(ty, None)?;
                let statement = HirStatement {
                    id: self.allocate_node_id(),
                    kind: HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(local),
                        value,
                    },
                    span: None,
                };
                self.side_table.map_statement(*span, &statement);
                self.record_match_guard_pure_definition(statement.id);
                graph.prelude.push(statement);
                if index >= graph.definitions.len() {
                    graph.definitions.resize(index + 1, None);
                }
                graph.definitions[index] = Some(local);
                local
            }
        };
        self.make_local_load_expression(local, ty, span, region)
    }

    fn lower_const_store_payload(
        &mut self,
        span: &Option<SourceSpan>,
        type_id: TypeId,
        ty: TypeId,
        region: RegionId,
        visit: ConstValueVisit<'_, HirValueId>,
        may_load: bool,
    ) -> Result<HirValueId, HirConstructionFailure> {
        use ConstValueVisit as Value;
        #[cfg(feature = "benchmark_counters")]
        if matches!(
            visit,
            Value::FixedScalar(_) | Value::Bool(_) | Value::Char(_)
        ) {
            increment_frontend_counter(FrontendCounter::CensusHirScalarPayloadCopiesSampled);
        }

        let mut value_kind = ValueKind::Const;
        let kind = match visit {
            Value::Number(value) => {
                #[cfg(feature = "benchmark_counters")]
                increment_frontend_counter(FrontendCounter::CensusHirNumberPayloadClonesSampled);
                self.validate_number_value_type(value, type_id)?;
                HirExpressionKind::Number(value.clone())
            }
            Value::FixedScalar(value) => HirExpressionKind::FixedScalar(value),
            Value::Bool(value) => HirExpressionKind::Bool(value),
            Value::Char(value) => HirExpressionKind::Char(value),
            Value::String(value)
            | Value::Template {
                folded: Some(value),
                ..
            } => match value {
                ConstStringValue::Text(text) => {
                    HirExpressionKind::StringLiteral(self.string_table.resolve(*text).to_owned())
                }
                // The physical variant planner resolves URL text for piece-bearing strings.
                ConstStringValue::Pieces(pieces) => {
                    #[cfg(feature = "benchmark_counters")]
                    if matches!(visit, Value::String(_)) {
                        increment_frontend_counter(
                            FrontendCounter::CensusHirStructuralPiecesClonesSampled,
                        );
                    }
                    HirExpressionKind::StructuralString {
                        pieces: self
                            .module
                            .expressions
                            .append_string_pieces(pieces, *span)?,
                    }
                }
            },
            Value::Collection(values) => {
                value_kind = self.const_payload_value_kind(may_load, values.iter().copied());
                HirExpressionKind::Collection(
                    self.module.expressions.append_values(&values, *span)?,
                )
            }
            Value::Map(entries) => {
                value_kind = self.const_payload_value_kind(
                    may_load,
                    entries.iter().flat_map(|entry| [entry.key, entry.value]),
                );
                let entries = entries
                    .into_iter()
                    .map(|entry| HirMapEntry {
                        key: entry.key,
                        value: entry.value,
                    })
                    .collect::<Vec<_>>();
                HirExpressionKind::MapLiteral(
                    self.module
                        .expressions
                        .append_map_entries(&entries, *span)?,
                )
            }
            Value::Record(fields) => {
                let struct_id = self.resolve_const_struct_id(type_id)?;
                let mut hir_fields = Vec::with_capacity(fields.len());
                for field in fields {
                    if may_load
                        && value_kind == ValueKind::Const
                        && self.module.expressions.expression(field.value).value_kind
                            != ValueKind::Const
                    {
                        value_kind = ValueKind::RValue;
                    }
                    let field_id = self.resolve_field_id_or_error(struct_id, field.name)?;
                    hir_fields.push((field_id, field.value));
                }
                HirExpressionKind::StructConstruct {
                    struct_id,
                    fields: self
                        .module
                        .expressions
                        .append_struct_fields(&hir_fields, *span)?,
                }
            }
            Value::Choice {
                nominal_path,
                tag,
                fields,
            } => {
                let choice_id = self.resolve_const_choice_id(nominal_path, type_id, span)?;
                let mut hir_fields = Vec::with_capacity(fields.len());
                for field in fields {
                    if may_load
                        && value_kind == ValueKind::Const
                        && self.module.expressions.expression(field.value).value_kind
                            != ValueKind::Const
                    {
                        value_kind = ValueKind::RValue;
                    }
                    hir_fields.push(HirVariantField {
                        name: self.path_fork.component(*field.name),
                        value: field.value,
                    });
                }
                HirExpressionKind::VariantConstruct {
                    carrier: HirVariantCarrier::Choice { choice_id },
                    variant_index: tag,
                    fields: self
                        .module
                        .expressions
                        .append_variant_fields(&hir_fields, *span)?,
                }
            }
            Value::Range { start, end } => {
                value_kind = self.const_payload_value_kind(may_load, [start, end]);
                HirExpressionKind::Range { start, end }
            }
            Value::Coerced(value) => {
                let source = self.module.expressions.expression(value);
                if source.ty == ty {
                    return Ok(value);
                }
                let types = &self.type_environment;
                if !is_folded_collection_capacity_erasure(types, source.ty, ty) {
                    if types.is_collection(source.ty) || types.is_collection(ty) {
                        return Err(InfrastructureFailure::hir_transformation(
                            "Folded coercion cannot change collection type except to erase capacity",
                        )
                        .into());
                    }
                    return Ok(value);
                }
                value_kind = source.value_kind;
                HirExpressionKind::Cast {
                    source: value,
                    policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
                }
            }
            Value::OptionSome(value) => {
                value_kind = self.const_payload_value_kind(may_load, [value]);
                let value_name = self.string_table.intern("value");
                let fields = self.module.expressions.append_variant_fields(
                    &[HirVariantField {
                        name: Some(value_name),
                        value,
                    }],
                    *span,
                )?;
                HirExpressionKind::VariantConstruct {
                    carrier: HirVariantCarrier::Option,
                    variant_index: OPTION_SOME_VARIANT_INDEX,
                    fields,
                }
            }
            Value::OptionNone => HirExpressionKind::VariantConstruct {
                carrier: HirVariantCarrier::Option,
                variant_index: 0,
                fields: HirVariantFieldRange::empty(),
            },
            Value::Template { folded: None, .. } => {
                return Err(InfrastructureFailure::hir_transformation(
                    "HIR invariant: Template constant reached HIR constant expression lowering before AST materialized it. Non-renderable template.",
                )
                .into());
            }
        };
        self.make_expression(span, kind, ty, value_kind, region)
    }

    fn const_payload_value_kind(
        &self,
        may_load: bool,
        values: impl IntoIterator<Item = HirValueId>,
    ) -> ValueKind {
        if !may_load
            || values
                .into_iter()
                .all(|id| self.module.expressions.expression(id).value_kind == ValueKind::Const)
        {
            ValueKind::Const
        } else {
            ValueKind::RValue
        }
    }

    fn validate_number_value_type(
        &self,
        value: &NumberValue,
        type_id: TypeId,
    ) -> Result<(), HirConstructionFailure> {
        if self.type_environment.number_scale(type_id) != Some(value.scale()) {
            return Err(InfrastructureFailure::hir_transformation(format!(
                "HIR invariant: Dec value scale {} does not match resolved type {type_id:?}",
                value.scale()
            ))
            .into());
        }

        Ok(())
    }

    fn resolve_const_struct_id(
        &mut self,
        type_id: TypeId,
    ) -> Result<crate::compiler_frontend::hir::ids::StructId, HirConstructionFailure> {
        let Some(definition) = self
            .type_environment
            .custom_type_for(type_id)
            .filter(|definition| definition.is_field_only())
        else {
            return Err(InfrastructureFailure::hir_transformation(
                "HIR invariant: const record value does not carry a struct type",
            )
            .into());
        };
        let nominal_path = definition.path;
        if let Some(TypeIdentityKey::GenericInstance(key)) =
            self.type_environment.type_id_to_type_identity_key(type_id)
        {
            return self.resolve_or_register_generic_struct(&key, &nominal_path, type_id);
        }
        self.resolve_struct_id_from_nominal_path(&nominal_path)
    }

    fn resolve_const_choice_id(
        &mut self,
        nominal_path: &PathId,
        type_id: TypeId,
        span: &Option<SourceSpan>,
    ) -> Result<crate::compiler_frontend::hir::ids::ChoiceId, HirConstructionFailure> {
        if let Some(TypeIdentityKey::GenericInstance(key)) =
            self.type_environment.type_id_to_type_identity_key(type_id)
        {
            return self.resolve_or_register_generic_choice(&key, nominal_path, type_id, span);
        }
        self.resolve_choice_id(nominal_path)
    }

    fn register_struct_declaration(
        &mut self,
        name: &PathId,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        if self.structs_by_name.contains_key(name) {
            return Err(InfrastructureFailure::hir_transformation(format!(
                "HIR invariant: duplicate struct declaration '{}' during HIR lowering",
                self.symbol_name_for_diagnostics(name)
            ))
            .into());
        }

        let frontend_type_id = self
            .type_environment
            .nominal_id_for_path(name)
            .and_then(|nominal_id| self.type_environment.type_id_for_nominal_id(nominal_id))
            .ok_or_else(|| {
                crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(CompilerStage::HirConstruction, format!(
                    "HIR invariant: struct '{}' is not registered in TypeEnvironment during HIR lowering",
                    self.symbol_name_for_diagnostics(name)
                ))
            })?;

        let fields = self
            .type_environment
            .custom_type_for(frontend_type_id)
            .filter(|definition| definition.is_field_only())
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::HirConstruction,
                    format!(
                        "HIR invariant: nominal type '{}' is not a struct during HIR lowering",
                        self.symbol_name_for_diagnostics(name)
                    ),
                )
            })?
            .fields
            .to_vec();

        let struct_id = self.allocate_struct_id();
        let mut hir_fields = Vec::with_capacity(fields.len());

        for field in &fields {
            // AST guarantees module-wide unique PathId symbols. For struct fields this
            // means each field path must be prefixed by its parent struct path.
            let Some(parent) = self.path_fork.try_parent(field.name) else {
                return Err(InfrastructureFailure::hir_transformation(format!(
                    "HIR invariant: field '{}' has no parent struct path during HIR lowering",
                    self.symbol_name_for_diagnostics(&field.name)
                ))
                .into());
            };

            if parent != *name {
                return Err(InfrastructureFailure::hir_transformation(format!(
                    "HIR invariant: field '{}' is not prefixed by struct '{}'",
                    self.symbol_name_for_diagnostics(&field.name),
                    self.symbol_name_for_diagnostics(name)
                ))
                .into());
            }

            if self
                .fields_by_struct_and_name
                .contains_key(&(struct_id, field.name))
            {
                return Err(InfrastructureFailure::hir_transformation(format!(
                    "HIR invariant: duplicate field '{}' in struct '{}'",
                    self.symbol_name_for_diagnostics(&field.name),
                    self.symbol_name_for_diagnostics(name)
                ))
                .into());
            }

            let field_location = if field.span.is_none() {
                *span
            } else {
                field.span
            };

            let field_type = self.lower_type_id(field.type_id)?;
            let field_id = self.allocate_field_id();

            self.fields_by_struct_and_name
                .insert((struct_id, field.name), field_id);
            self.side_table.bind_field_name(field_id, field.name);
            self.side_table
                .map_ast_to_hir(field_location, HirLocation::Field(field_id));
            self.side_table
                .map_hir_source_span(HirLocation::Field(field_id), field.span);

            hir_fields.push(HirField {
                id: field_id,
                ty: field_type,
            });
        }

        let hir_struct = HirStruct {
            id: struct_id,
            frontend_type_id,
            fields: hir_fields,
        };

        self.structs_by_name.insert(*name, struct_id);
        self.side_table.bind_struct_name(struct_id, *name);
        self.side_table
            .map_ast_to_hir(*span, HirLocation::Struct(struct_id));
        self.side_table
            .map_hir_source_span(HirLocation::Struct(struct_id), *span);
        self.push_struct(hir_struct);

        Ok(())
    }

    fn register_function_declaration(
        &mut self,
        name: &PathId,
        signature: &FunctionSignature,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        if self.functions_by_name.contains_key(name) {
            return Err(InfrastructureFailure::hir_transformation(format!(
                "HIR invariant: duplicate function declaration '{}' during HIR lowering",
                self.symbol_name_for_diagnostics(name)
            ))
            .into());
        }

        let function_id = self.allocate_function(signature, span)?;

        self.functions_by_name.insert(*name, function_id);
        self.side_table.bind_function_name(function_id, *name);
        Ok(())
    }

    /// Register the module's compiler-owned entry body as one ordinary HIR function.
    ///
    /// WHAT: allocates the entry's single `FunctionId` before any body lowering and stores it on
    ///       the module. The entry gains no name-table entry and no callable path.
    /// WHY: later stages identify the entry by HIR identity and `EntryStart` origin alone.
    fn register_entry_function(
        &mut self,
        signature: &FunctionSignature,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        if self.module.start_function.is_some() {
            return Err(InfrastructureFailure::hir_transformation(
                "HIR invariant: the module carries more than one implicit entry body during HIR lowering",
            )
            .into());
        }

        let function_id = self.allocate_function(signature, span)?;
        self.module.start_function = Some(function_id);
        Ok(())
    }

    /// Allocate one HIR function shell from its validated signature.
    fn allocate_function(
        &mut self,
        signature: &FunctionSignature,
        span: &Option<SourceSpan>,
    ) -> Result<crate::compiler_frontend::hir::ids::FunctionId, HirConstructionFailure> {
        let function_id = self.allocate_function_id();

        let return_contract = match &signature.return_contract {
            crate::compiler_frontend::datatypes::FunctionReturnContract::Never => {
                HirFunctionReturnContract::Never
            }
            crate::compiler_frontend::datatypes::FunctionReturnContract::Returns(returns) => {
                let success_type_ids = returns
                    .success()
                    .iter()
                    .map(|type_id| self.lower_type_id(*type_id))
                    .collect::<Result<Vec<_>, _>>()?;
                let error_return_type_id = returns
                    .error()
                    .map(|type_id| self.lower_type_id(type_id))
                    .transpose()?;
                HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
                    success_type_ids,
                    error_return_type_id,
                ))
            }
        };

        let region_id = self.allocate_region_id();
        self.module
            .regions
            .push(HirRegion::lexical(region_id, None));

        let entry_block_id = self.allocate_block_id();
        let entry_block = crate::compiler_frontend::hir::blocks::HirBlock {
            id: entry_block_id,
            region: region_id,
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Uninitialized,
        };

        self.side_table.map_block(*span, &entry_block);
        self.push_block(entry_block);

        let function = HirFunction {
            id: function_id,
            entry: entry_block_id,
            params: vec![],
            return_contract,
        };

        self.side_table.map_function(*span, &function);
        self.push_function(function);

        self.module
            .function_provenance
            .insert(function_id, SyntheticInterfaceProvenance::empty());

        Ok(function_id)
    }

    /// Reject a missing or misplaced entry body for this module.
    ///
    /// WHAT: a module whose preparation synthesized a start-bearing root requires exactly one
    ///       entry; an API-only module allows none.
    /// WHY: the entry body is module-owned structure, so a mismatch is a compiler invariant
    ///      failure rather than a user error. The expectation is one retained fact from
    ///      preparation, not a re-derived role predicate.
    fn validate_entry_presence(&mut self, ast: &Ast) -> Result<(), HirConstructionFailure> {
        match (ast.synthesizes_entry_start, self.module.start_function) {
            (true, Some(_)) | (false, None) => Ok(()),
            (true, None) => Err(InfrastructureFailure::hir_transformation(
                "HIR invariant: a start-bearing module reached HIR lowering without its implicit entry body",
            )
            .into()),
            (false, Some(_)) => Err(InfrastructureFailure::hir_transformation(
                "HIR invariant: an API-only module reached HIR lowering with an entry body",
            )
            .into()),
        }
    }
    pub(super) fn lower_parameter_locals(
        &mut self,
        function_id: crate::compiler_frontend::hir::ids::FunctionId,
        signature: &FunctionSignature,
    ) -> Result<(), HirConstructionFailure> {
        for param in &signature.parameters {
            let param_type = self.lower_type_id(param.type_id)?;
            // Authored parameter binding uses the explicit `Declaration.binding_span`
            // (the binding-name anchor), never the default-value/initializer span.
            let local_id = self.allocate_named_local(
                param.id.to_owned(),
                param_type,
                param.value_mode.is_mutable(),
                param.binding_span,
            )?;

            let function = self.function_mut_by_id_or_error(function_id)?;
            function.params.push(local_id);
        }

        Ok(())
    }

    pub(super) fn lower_variable_declaration_statement(
        &mut self,
        expressions: &ExpressionStore,
        variable: &Declaration,
        span: &Option<SourceSpan>,
        statement_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let initializer = variable
            .value
            .initializer()
            .map(|id| expressions.view(id))
            .transpose()?;
        if initializer.is_some_and(|initializer| initializer.is_const_record_value()) {
            if self
                .module_const_values
                .value_for_path(&variable.id)
                .is_none()
            {
                return Err(InfrastructureFailure::hir_transformation(format!(
                        "HIR invariant: body-local const record '{}' reached HIR without a folded store binding",
                        self.symbol_name_for_diagnostics(&variable.id)
                    )).into());
            }
            return Ok(());
        }

        if matches!(
            variable.value,
            DeclarationValue::PendingConstant
                | DeclarationValue::Shell(_)
                | DeclarationValue::Default(_)
                | DeclarationValue::StructDefinition(_)
        ) {
            return Err(InfrastructureFailure::hir_transformation(
                "Unresolved or non-runtime declaration owner reached HIR statement lowering",
            )
            .into());
        }
        let local_type = self.lower_type_id(variable.type_id)?;
        // Authored binding: the local carries the explicit `Declaration.binding_span`
        // (the binding-name anchor), never the initializer span. The initializer span
        // belongs to the value expression lowered below.
        let local_id = self.allocate_named_local(
            variable.id.to_owned(),
            local_type,
            variable.value_mode.is_mutable(),
            variable.binding_span,
        )?;

        let Some(initializer) = initializer else {
            return Ok(());
        };
        let value = self.lower_expression_value_to_current_block(initializer)?;

        // Authored initialization carries the statement span, falling back to the
        // initializer span when the statement is identity-free.
        self.emit_statement_kind_with_span(
            crate::compiler_frontend::hir::statements::HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local_id),
                value,
            },
            span,
            statement_span.or(initializer.span()),
        )
    }

    pub(crate) fn allocate_named_local(
        &mut self,
        name: PathId,
        ty: crate::compiler_frontend::datatypes::ids::TypeId,
        mutable: bool,
        span: Option<SourceSpan>,
    ) -> Result<LocalId, HirConstructionFailure> {
        if self.locals_by_name.contains_key(&name) {
            return Err(InfrastructureFailure::hir_transformation(format!(
                "Local '{}' is already declared in this function scope",
                self.symbol_name_for_diagnostics(&name)
            ))
            .into());
        }

        let region = self.current_region_or_error()?;
        let block_id = self.current_block_id_or_error()?;
        let local_id = self.allocate_local_id();

        let local = HirLocal {
            id: local_id,
            ty,
            mutable,
            region,
            span,
        };

        self.side_table.map_local_source(&local);
        self.register_local_in_block(block_id, local)?;

        self.locals_by_name.insert(name, local_id);
        self.side_table.bind_local_name(local_id, name);
        self.side_table
            .bind_local_origin(local_id, HirLocalOriginKind::User, None, None);
        self.side_table
            .map_ast_to_hir(span, HirLocation::Local(local_id));

        Ok(local_id)
    }
}
