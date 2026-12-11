//! Shared record-body parsing for declaration shells.
//!
//! WHAT: parses `| field Type [= default], ... |` bodies used by structs and choice payloads.
//! WHY: record bodies are a neutral declaration syntax concept, not struct-specific logic.

use super::DeclarationCursor;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    PendingSignatureDefault, SignatureMemberContext, SignatureMemberParseOutputs,
    SignatureMemberSyntax, parse_signature_members_syntax,
};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;

/// Two-lane result for record-body parsing.
///
/// WHAT: carries authored-source diagnostics separately from internal compiler-state failures.
/// WHY: record-body parsing otherwise carries the large diagnostic value
///      through every successful header parse. Each caller propagates both lanes.
type RecordBodyParseResult = Result<Vec<SignatureMemberSyntax>, HeaderParseFailure>;

pub(crate) fn parse_record_body(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    warnings: &mut DiagnosticBag,
    member_context: SignatureMemberContext,
    owner_path: PathId,
    path_fork: &mut PathInternerFork,
    pending_defaults: &mut Vec<PendingSignatureDefault>,
) -> RecordBodyParseResult {
    token_stream.advance();
    let fields = parse_signature_members_syntax(
        token_stream,
        string_table,
        &mut SignatureMemberParseOutputs {
            warnings,
            path_fork,
            pending_defaults,
        },
        member_context,
        owner_path,
        0,
    )?;

    token_stream.advance();

    Ok(fields)
}
