//! Diagnoses a misplaced `as` in a body-local binding declaration.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::compiler_messages::CommonSyntaxMistakeReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;

pub(crate) fn misplaced_binding_as(token_stream: &AstCursor) -> Option<DiagnosticDraft> {
    (token_stream.current_tag() == TokenTag::AS).then(|| {
        token_lexical::common_syntax_mistake(
            CommonSyntaxMistakeReason::SignatureAsKeyword,
            Some(token_stream.current_span()),
        )
    })
}
