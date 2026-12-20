//! Runtime template pattern selection and branch-local capture aliases.

use crate::compiler_frontend::ast::expressions::expression_store::ExpressionView;
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_statement::CapturePhase;
use crate::compiler_frontend::hir::patterns::{HirMatchArm, HirPattern};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::source::SourceSpan;

impl<'a> HirBuilder<'a> {
    pub(super) fn append_runtime_pattern_template_branch(
        &mut self,
        scrutinee: ExpressionView<'_>,
        pattern: &MatchPattern,
        span: &Option<SourceSpan>,
        append_present: impl FnOnce(&mut HirBuilder<'a>) -> Result<(), HirConstructionFailure>,
    ) -> Result<(), HirConstructionFailure> {
        let subject_type = scrutinee.value_type_id()?;
        let value = self.lower_expression_value_to_current_block(scrutinee)?;
        let (value, place) = self.match_subject_place(value, *span)?;
        let hir_pattern = self.lower_match_pattern(scrutinee.store(), pattern, subject_type)?;
        let match_block = self.current_block_id_or_error()?;
        let parent = self.current_region_or_error()?;
        let present_region = self.create_child_region(parent);
        let absent_region = self.create_child_region(parent);
        let present = self.create_block(present_region, span, "template-if-pattern-present");
        let absent = self.create_block(absent_region, span, "template-if-pattern-absent");
        self.emit_terminator(
            match_block,
            HirTerminator::Match {
                scrutinee: value,
                arms: vec![
                    HirMatchArm {
                        pattern: hir_pattern,
                        body: present,
                    },
                    HirMatchArm {
                        pattern: HirPattern::Wildcard,
                        body: absent,
                    },
                ],
            },
            span,
        )?;

        self.set_current_block(present)?;
        let locals = self.register_pattern_capture_locals(pattern, CapturePhase::Body)?;
        self.emit_pattern_capture_assignments(pattern, &locals, place, subject_type, None)?;
        self.with_pattern_capture_bindings(pattern, &locals, append_present)?;
        let tail = self.current_block_id_or_error()?;
        let terminated = self.block_has_explicit_terminator(tail)?;
        let merge = self.create_block(parent, span, "template-if-pattern-merge");
        if !terminated {
            self.emit_jump_to(tail, merge, span, "template-if-pattern.present.merge")?;
        }
        self.set_current_block(absent)?;
        self.emit_jump_to(absent, merge, span, "template-if-pattern.absent.merge")?;
        self.set_current_block(merge)?;
        Ok(())
    }
}
