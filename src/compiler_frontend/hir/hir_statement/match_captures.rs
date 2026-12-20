//! Pattern capture locals and projected-place bindings shared by HIR control-flow hosts.

use crate::compiler_frontend::ast::statements::match_patterns::{CaptureSelector, MatchPattern};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expression_store::{HirConstructionFailure, HirProjection};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_side_table::GuardCapture;
use crate::compiler_frontend::hir::ids::{ChoiceId, HirValueId, LocalId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;

impl<'a> HirBuilder<'a> {
    /// Register fresh capture locals in the current block, without extending name scope.
    pub(crate) fn register_pattern_capture_locals(
        &mut self,
        pattern: &MatchPattern,
        readonly: bool,
    ) -> Result<Vec<LocalId>, HirConstructionFailure> {
        let mut locals = Vec::new();
        match pattern {
            MatchPattern::Custom { captures, .. } => {
                for capture in captures {
                    locals.push(self.register_pattern_capture_local(
                        capture.binding_path,
                        capture.type_id,
                        capture.mutable && !readonly,
                        capture.binding_span,
                    )?);
                }
            }
            MatchPattern::OptionPresentCapture {
                binding_path,
                inner_type_id,
                mutable,
                binding_span,
                ..
            } => {
                locals.push(self.register_pattern_capture_local(
                    *binding_path,
                    *inner_type_id,
                    *mutable && !readonly,
                    *binding_span,
                )?);
            }
            _ => {}
        }
        Ok(locals)
    }

    fn register_pattern_capture_local(
        &mut self,
        path: PathId,
        type_id: TypeId,
        mutable: bool,
        span: Option<SourceSpan>,
    ) -> Result<LocalId, HirConstructionFailure> {
        let ty = self.lower_type_id(type_id)?;
        self.register_authored_local(path, ty, mutable, span, span)
    }

    /// Materialise a computed subject once; an authored place remains the original place.
    pub(crate) fn match_subject_place(
        &mut self,
        mut value: HirValueId,
        span: Option<SourceSpan>,
    ) -> Result<(HirValueId, HirPlace), HirConstructionFailure> {
        if !matches!(
            self.module.expressions.expression(value).kind,
            HirExpressionKind::Load(_)
        ) {
            let mut prelude = Vec::new();
            (_, value) = self.stage_operand_value(&mut prelude, value, span)?;
            self.flush_expression_prelude(&mut prelude)?;
        }
        let HirExpressionKind::Load(place) = self.module.expressions.expression(value).kind else {
            return Err(InfrastructureFailure::hir_transformation(
                "Match subject did not materialise as a place",
            )
            .into());
        };
        Ok((value, place))
    }

    /// Define aliases to selected storage, never copies of the selected values.
    pub(crate) fn emit_pattern_capture_assignments(
        &mut self,
        pattern: &MatchPattern,
        locals: &[LocalId],
        subject: HirPlace,
        subject_type: TypeId,
        mut guard_captures: Option<&mut Vec<GuardCapture>>,
    ) -> Result<(), HirConstructionFailure> {
        match pattern {
            MatchPattern::Custom { tag, captures, .. } => {
                debug_assert_eq!(captures.len(), locals.len());
                for (capture, &local) in captures.iter().zip(locals) {
                    let projection = match capture.selector {
                        CaptureSelector::Common(index) => {
                            let index = u32::try_from(index).map_err(|_| {
                                InfrastructureFailure::hir_transformation(
                                    "Common field selector exceeds HIR index capacity",
                                )
                            })?;
                            HirProjection::Field(self.common_field_id_for_type(
                                subject_type,
                                index,
                                capture.type_id,
                            )?)
                        }
                        CaptureSelector::Payload(field) => HirProjection::Payload {
                            choice: self.choice_id_for_type(subject_type)?,
                            variant: tag.ok_or_else(|| {
                                InfrastructureFailure::hir_transformation(
                                    "Payload capture without variant",
                                )
                            })?,
                            field,
                        },
                    };
                    if let Some(output) = &mut guard_captures {
                        output.push(GuardCapture { projection });
                    }
                    self.emit_capture_alias(
                        local,
                        subject,
                        projection,
                        capture.type_id,
                        capture.span,
                        capture.binding_span,
                    )?;
                }
            }
            MatchPattern::OptionPresentCapture {
                inner_type_id,
                span,
                binding_span,
                ..
            } => {
                if let Some(&local) = locals.first() {
                    let projection = HirProjection::OptionInner;
                    if let Some(output) = &mut guard_captures {
                        output.push(GuardCapture { projection });
                    }
                    self.emit_capture_alias(
                        local,
                        subject,
                        projection,
                        *inner_type_id,
                        *span,
                        *binding_span,
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn emit_capture_alias(
        &mut self,
        local: LocalId,
        subject: HirPlace,
        projection: HirProjection,
        type_id: TypeId,
        span: Option<SourceSpan>,
        binding_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let place = subject.with_projection(projection, &mut self.module.expressions, span)?;
        let ty = self.lower_type_id(type_id)?;
        let region = self.current_region_or_error()?;
        let value = self.make_expression(
            &span,
            HirExpressionKind::Load(place),
            ty,
            ValueKind::Place,
            region,
        )?;
        self.emit_statement_kind_with_span(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local),
                value,
            },
            &span,
            binding_span.or(span),
        )?;
        self.side_table
            .record_pattern_capture_subject(local, subject);
        Ok(())
    }

    pub(crate) fn with_pattern_capture_bindings<T>(
        &mut self,
        pattern: &MatchPattern,
        locals: &[LocalId],
        f: impl FnOnce(&mut Self) -> Result<T, HirConstructionFailure>,
    ) -> Result<T, HirConstructionFailure> {
        let bindings: Vec<_> = match pattern {
            MatchPattern::Custom { captures, .. } => captures
                .iter()
                .zip(locals)
                .map(|(capture, &local)| (capture.binding_path, local))
                .collect(),
            MatchPattern::OptionPresentCapture { binding_path, .. } => locals
                .first()
                .map(|&local| vec![(*binding_path, local)])
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        self.with_temporary_local_bindings(bindings, f)
    }

    pub(super) fn choice_id_for_scrutinee_type(
        &mut self,
        _nominal_path: &PathId,
        scrutinee_type_id: TypeId,
        _span: &Option<SourceSpan>,
    ) -> Result<ChoiceId, HirConstructionFailure> {
        if !self
            .type_environment
            .custom_type_for(scrutinee_type_id)
            .is_some_and(|definition| definition.has_variants())
        {
            return Err(InfrastructureFailure::hir_transformation(
                "Choice pattern used with non-choice scrutinee type",
            )
            .into());
        }
        self.choice_id_for_type(scrutinee_type_id)
    }
}
