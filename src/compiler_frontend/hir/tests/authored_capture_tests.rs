//! Synthetic schedules for authored call-operand validation and preservation.

use super::{append_hir_expression, minimal_lowered_hir_module};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalPackageRegistry};
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::{
    CatchHandlerRecord, CatchHandlerTarget, CatchProtectedCall, validate_module_for_tests,
};
use crate::compiler_frontend::hir::hir_display::{HirDisplayContext, HirDisplayOptions};
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandCallee, CallOperandDispatch, CallOperandEdge, CallOperandStage,
    CallOperandStageKind, CallOperandSuccessor, HirLocalOriginKind,
};
use crate::compiler_frontend::hir::ids::{
    BlockId, FieldId, FunctionId, HirNodeId, HirValueId, LocalId,
};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    CallOperandKey, CallOperandSiteId, HirStatement, HirStatementKind,
};
use crate::compiler_frontend::hir::terminators::{HirJumpArgument, HirTerminator};
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

struct Fixture {
    strings: StringTable,
    paths: PathInternerFork,
    module: HirModule,
    types: crate::compiler_frontend::datatypes::environment::TypeEnvironment,
    owner: FunctionId,
    entry: BlockId,
    slot: LocalId,
    ty: crate::compiler_frontend::datatypes::ids::TypeId,
    span: SourceSpan,
}

impl Fixture {
    fn new() -> Self {
        let (strings, module, types) = minimal_lowered_hir_module();
        let owner = module.start_function.expect("entry");
        let entry = module.functions[owner.0 as usize].entry;
        let ty = builtin_type_ids::fixed_scalar(FixedScalar::I32);
        let mut span_builder = ExtendedSpanBuilder::new();
        let span = SourceSpan::new(
            SourceId::from_index(1),
            LocalSpan::exact(4, 3, &mut span_builder).expect("span"),
        );
        let mut fixture = Self {
            strings,
            paths: PathInternerFork::empty(),
            module,
            types,
            owner,
            entry,
            slot: LocalId(20),
            ty,
            span,
        };
        let region = fixture.module.blocks[entry.0 as usize].region;
        fixture.module.blocks[entry.0 as usize].locals.push(
            crate::compiler_frontend::hir::blocks::HirLocal {
                id: fixture.slot,
                ty,
                mutable: true,
                region,
                span: Some(span),
            },
        );
        fixture.module.functions[owner.0 as usize]
            .params
            .push(fixture.slot);
        fixture
    }

    fn value(&mut self, root: LocalId, projected: bool, kind: ValueKind) -> HirValueId {
        let mut place = HirPlace::local(root);
        if projected {
            place = place
                .with_field(FieldId(1), &mut self.module.expressions, Some(self.span))
                .expect("projection");
        }
        let region = self.module.blocks[self.entry.0 as usize].region;
        append_hir_expression(
            &mut self.module,
            HirExpressionKind::Load(place),
            self.ty,
            region,
            kind,
        )
    }

    fn statement(&mut self, id: u32, kind: HirStatementKind, authored: bool) -> HirNodeId {
        let statement = HirStatement {
            id: HirNodeId(id),
            kind,
            span: authored.then_some(self.span),
        };
        self.module
            .side_table
            .map_statement(statement.span, &statement);
        self.module.blocks[self.entry.0 as usize]
            .statements
            .push(statement);
        HirNodeId(id)
    }

    fn local(&mut self, id: u32, mutable: bool, origin: Option<HirLocalOriginKind>) -> LocalId {
        let local = LocalId(id);
        let region = self.module.blocks[self.entry.0 as usize].region;
        self.module.blocks[self.entry.0 as usize].locals.push(
            crate::compiler_frontend::hir::blocks::HirLocal {
                id: local,
                ty: self.ty,
                mutable,
                region,
                span: None,
            },
        );
        if let Some(kind) = origin {
            self.module
                .side_table
                .bind_local_origin(local, kind, None, Some(1));
        }
        local
    }

    fn site(
        &mut self,
        arity: u32,
        slots: Option<&[u32]>,
        callee: Option<FunctionId>,
    ) -> CallOperandSiteId {
        self.module
            .side_table
            .call_operands_mut()
            .insert_site(
                self.owner,
                CallOperandCallee::Callable(CallTarget::Local(callee.unwrap_or(self.owner))),
                arity,
                slots.map(|slots| slots.to_vec().into_boxed_slice()),
            )
            .expect("site")
    }

    fn stage(
        &mut self,
        site: CallOperandSiteId,
        slot: u32,
        statement: HirNodeId,
        kind: CallOperandStageKind,
        presentation: HirValueId,
    ) {
        self.module
            .side_table
            .call_operands_mut()
            .insert_stage(CallOperandStage {
                key: CallOperandKey {
                    site,
                    abi_slot: slot,
                },
                statement,
                kind,
                presentation,
            })
            .expect("stage");
    }

    fn dispatch(&mut self, site: CallOperandSiteId, at: CallOperandDispatch) {
        self.module
            .side_table
            .call_operands_mut()
            .set_dispatch(site, at)
            .expect("dispatch");
    }

    fn exits(
        &mut self,
        source: BlockId,
        successor: CallOperandSuccessor,
        sites: &[CallOperandSiteId],
    ) {
        self.module
            .side_table
            .call_operands_mut()
            .set_exits(CallOperandEdge { source, successor }, sites)
            .expect("exits");
    }

    fn validate(
        &self,
    ) -> Result<(), crate::compiler_frontend::compiler_errors::InfrastructureFailure> {
        validate_module_for_tests(
            &self.module,
            &self.strings,
            &self.types,
            &ExternalPackageRegistry::new(),
        )
    }
}

fn block(
    module: &mut HirModule,
    id: u32,
    region: crate::compiler_frontend::hir::ids::RegionId,
    terminator: HirTerminator,
) -> BlockId {
    let id = BlockId(id);
    module.blocks.push(HirBlock {
        id,
        region,
        locals: vec![],
        statements: vec![],
        terminator,
    });
    id
}

#[test]
fn reused_value_ids_keep_distinct_reordered_occurrences() {
    let mut fixture = Fixture::new();
    let second_parameter = fixture.local(21, true, None);
    fixture.module.functions[fixture.owner.0 as usize]
        .params
        .push(second_parameter);
    let whole = fixture.value(fixture.slot, false, ValueKind::Place);
    let site = fixture.site(2, Some(&[1, 0]), None);
    let reserve = fixture.statement(
        30,
        HirStatementKind::ReserveCallOperand {
            key: CallOperandKey { site, abi_slot: 1 },
            operand: whole,
        },
        true,
    );
    fixture.stage(site, 1, reserve, CallOperandStageKind::Whole, whole);
    let args = fixture
        .module
        .expressions
        .append_values(&[whole, whole], Some(fixture.span))
        .expect("args");
    let call = fixture.statement(
        31,
        HirStatementKind::Call {
            target: CallTarget::Local(fixture.owner),
            args,
            results: vec![],
        },
        true,
    );
    fixture.dispatch(site, CallOperandDispatch::Statement(call));
    fixture
        .validate()
        .expect("one value may occupy two distinct operand occurrences");
    let marker = fixture.module.blocks[fixture.entry.0 as usize]
        .statements
        .iter()
        .find(|statement| statement.id == reserve)
        .expect("the staged reservation is retained");
    let rendered = HirDisplayContext::new(&fixture.strings, &fixture.paths)
        .with_options(HirDisplayOptions {
            include_ids: false,
            include_types: false,
            include_value_kinds: false,
            include_regions: false,
            multiline_match_arms: false,
        })
        .render_statement_kind(&marker.kind, &fixture.module.expressions);
    assert!(
        rendered.starts_with("reserve_call_operand 0:1 "),
        "{rendered}"
    );
}

#[test]
fn stage_anchor_mismatch_is_rejected() {
    let mut fixture = Fixture::new();
    let whole = fixture.value(fixture.slot, false, ValueKind::Place);
    let other = fixture.value(fixture.slot, false, ValueKind::Place);
    let site = fixture.site(1, None, None);
    let reserve = fixture.statement(
        30,
        HirStatementKind::ReserveCallOperand {
            key: CallOperandKey { site, abi_slot: 0 },
            operand: other,
        },
        true,
    );
    fixture.stage(site, 0, reserve, CallOperandStageKind::Whole, whole);
    fixture
        .validate()
        .expect_err("the marker and its stage must name one operand");
}

#[test]
fn no_dispatch_requires_abandonment_and_mixed_exits_keep_outer_scope() {
    let mut fixture = Fixture::new();
    let region = fixture.module.blocks[fixture.entry.0 as usize].region;
    let outer = fixture.site(1, None, None);
    let inner = fixture.site(1, None, None);
    let outer_value = fixture.value(fixture.slot, false, ValueKind::Place);
    let inner_value = fixture.value(fixture.slot, false, ValueKind::Place);
    let producer_value = fixture.value(fixture.slot, false, ValueKind::RValue);
    let outer_stage = fixture.statement(
        30,
        HirStatementKind::ReserveCallOperand {
            key: CallOperandKey {
                site: outer,
                abi_slot: 0,
            },
            operand: outer_value,
        },
        true,
    );
    let inner_stage = fixture.statement(
        31,
        HirStatementKind::ReserveCallOperand {
            key: CallOperandKey {
                site: inner,
                abi_slot: 0,
            },
            operand: inner_value,
        },
        true,
    );
    fixture.stage(
        outer,
        0,
        outer_stage,
        CallOperandStageKind::Whole,
        outer_value,
    );
    fixture.stage(
        inner,
        0,
        inner_stage,
        CallOperandStageKind::Whole,
        inner_value,
    );
    let arguments = fixture
        .module
        .expressions
        .append_values(&[producer_value], None)
        .expect("args");
    let producer = fixture.statement(
        32,
        HirStatementKind::Call {
            target: CallTarget::Local(fixture.owner),
            args: arguments,
            results: vec![],
        },
        false,
    );
    let condition = append_hir_expression(
        &mut fixture.module,
        HirExpressionKind::Bool(true),
        fixture.types.builtins().bool,
        region,
        ValueKind::RValue,
    );
    let results = fixture
        .module
        .expressions
        .append_values(&[], None)
        .expect("return");
    let recover = block(
        &mut fixture.module,
        8,
        region,
        HirTerminator::Return(results),
    );
    let abandon = block(
        &mut fixture.module,
        9,
        region,
        HirTerminator::Return(results),
    );
    fixture.module.blocks[fixture.entry.0 as usize].terminator = HirTerminator::If {
        condition,
        then_block: recover,
        else_block: abandon,
    };
    fixture.exits(fixture.entry, CallOperandSuccessor::Else, &[inner, outer]);
    fixture.exits(fixture.entry, CallOperandSuccessor::Then, &[inner]);
    fixture.exits(recover, CallOperandSuccessor::Terminal, &[outer]);
    fixture.module.catch_handlers.push(CatchHandlerRecord {
        owner: fixture.owner,
        scope: None,
        handler: CatchHandlerTarget {
            block: recover,
            error_local: fixture.slot,
            error_type: fixture.ty,
        },
    });
    fixture
        .module
        .catch_protected_calls
        .push(CatchProtectedCall {
            statement: producer,
            owner: fixture.owner,
            handler: CatchHandlerTarget {
                block: recover,
                error_local: fixture.slot,
                error_type: fixture.ty,
            },
        });
    fixture
        .module
        .side_table
        .call_operands_mut()
        .note_implicit_failure_exits(producer, &[inner])
        .expect("annotation");
    fixture
        .validate()
        .expect("recovery keeps the outer scope while the else edge abandons both");
}

#[test]
fn inner_recovery_retains_scope_and_reentry_is_rejected() {
    let mut fixture = Fixture::new();
    let region = fixture.module.blocks[fixture.entry.0 as usize].region;
    let site = fixture.site(1, None, None);
    let value = fixture.value(fixture.slot, false, ValueKind::Place);
    let stage = fixture.statement(
        30,
        HirStatementKind::ReserveCallOperand {
            key: CallOperandKey { site, abi_slot: 0 },
            operand: value,
        },
        true,
    );
    fixture.stage(site, 0, stage, CallOperandStageKind::Whole, value);
    let again = block(
        &mut fixture.module,
        8,
        region,
        HirTerminator::Jump {
            target: fixture.entry,
            args: vec![],
        },
    );
    fixture.module.blocks[fixture.entry.0 as usize].terminator = HirTerminator::Jump {
        target: again,
        args: vec![],
    };
    fixture
        .validate()
        .expect_err("a second start cannot re-enter the active site");
}

#[test]
fn generated_identity_and_never_receiver_need_no_schedule() {
    let mut fixture = Fixture::new();
    let receiver = fixture.value(fixture.slot, false, ValueKind::Place);
    let args = fixture
        .module
        .expressions
        .append_values(&[receiver], None)
        .expect("args");
    fixture.module.blocks[fixture.entry.0 as usize].terminator = HirTerminator::NeverCall {
        target: CallTarget::Local(fixture.owner),
        args,
    };
    fixture.module.functions[fixture.owner.0 as usize].return_contract =
        crate::compiler_frontend::hir::functions::HirFunctionReturnContract::Never;
    assert!(fixture.module.side_table.call_operands().is_empty());
    fixture
        .validate()
        .expect("generated identity and a receiver-slot NeverCall need no schedule");
}

#[test]
fn private_installer_moves_dispatch_and_prunes_abandoned_stage() {
    let mut fixture = Fixture::new();
    let region = fixture.module.blocks[fixture.entry.0 as usize].region;
    let outer = fixture.site(1, None, None);
    let abandoned = fixture.site(1, None, None);
    let kept = fixture.value(fixture.slot, false, ValueKind::Place);
    let dropped = fixture.value(fixture.slot, false, ValueKind::Place);
    let kept_stage = fixture.statement(
        30,
        HirStatementKind::ReserveCallOperand {
            key: CallOperandKey {
                site: outer,
                abi_slot: 0,
            },
            operand: kept,
        },
        true,
    );
    let dropped_stage = fixture.statement(
        31,
        HirStatementKind::ReserveCallOperand {
            key: CallOperandKey {
                site: abandoned,
                abi_slot: 0,
            },
            operand: dropped,
        },
        true,
    );
    fixture.stage(outer, 0, kept_stage, CallOperandStageKind::Whole, kept);
    fixture.stage(
        abandoned,
        0,
        dropped_stage,
        CallOperandStageKind::Whole,
        dropped,
    );
    let arguments = fixture
        .module
        .expressions
        .append_values(&[kept], None)
        .expect("args");
    let producer = fixture.statement(
        32,
        HirStatementKind::Call {
            target: CallTarget::Local(fixture.owner),
            args: arguments,
            results: vec![],
        },
        false,
    );
    fixture.dispatch(outer, CallOperandDispatch::Statement(producer));
    let suffix = block(
        &mut fixture.module,
        8,
        region,
        HirTerminator::Jump {
            target: fixture.entry,
            args: vec![HirJumpArgument {
                source: fixture.slot,
                destination: fixture.slot,
            }],
        },
    );
    fixture.module.blocks[fixture.entry.0 as usize].terminator = HirTerminator::Jump {
        target: suffix,
        args: vec![],
    };
    fixture.exits(fixture.entry, CallOperandSuccessor::Jump, &[abandoned]);
    fixture
        .module
        .side_table
        .call_operands_mut()
        .note_implicit_failure_exits(producer, &[outer])
        .expect("pending");

    let schedule = fixture.module.side_table.call_operands_mut();
    schedule.split_producer(producer, fixture.entry, suffix);
    let removed = rustc_hash::FxHashSet::from_iter([suffix]);
    let live = rustc_hash::FxHashSet::from_iter([kept_stage, producer]);
    fixture.module.blocks.retain(|block| block.id != suffix);
    fixture.module.side_table.retain_live_locals_and_statements(
        &rustc_hash::FxHashSet::from_iter([fixture.slot]),
        &live,
        &removed,
    );
    let operands = fixture.module.side_table.call_operands();
    assert_eq!(
        operands.at_dispatch(CallOperandDispatch::Terminator(fixture.entry)),
        Some(outer)
    );
    assert_eq!(
        operands.at_dispatch(CallOperandDispatch::Statement(producer)),
        None
    );
    assert!(operands.at_stage(dropped_stage).is_none());
    assert_eq!(
        operands.exits(CallOperandEdge {
            source: fixture.entry,
            successor: CallOperandSuccessor::InvokeFailure
        }),
        &[outer]
    );
    assert!(
        operands
            .exits(CallOperandEdge {
                source: suffix,
                successor: CallOperandSuccessor::Jump
            })
            .is_empty()
    );
}
