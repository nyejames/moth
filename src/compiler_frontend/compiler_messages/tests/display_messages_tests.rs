//! Diagnostic guidance presentation contracts.

use crate::compiler_frontend::compiler_errors::{InfrastructureDetail, InfrastructureFailure};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::render::infrastructure::format_error_guidance_lines;

#[test]
fn guidance_lines_name_the_stage_then_each_rendered_detail() {
    let error =
        InfrastructureFailure::internal(CompilerStage::AstConstruction, "bad compiler state")
            .with_detail(InfrastructureDetail::PrimarySuggestion(
                "Do the thing".into(),
            ))
            .with_detail(InfrastructureDetail::OutputRejectionReason(
                "kept for diagnostics only".into(),
            ));

    assert_eq!(
        format_error_guidance_lines(&error),
        ["Stage: AST construction", "Do the thing"]
    );
}

#[test]
fn guidance_lines_name_the_stage_without_details() {
    let error =
        InfrastructureFailure::internal(CompilerStage::BorrowChecking, "bad compiler state");
    assert_eq!(
        format_error_guidance_lines(&error),
        ["Stage: Borrow checking"]
    );
}
