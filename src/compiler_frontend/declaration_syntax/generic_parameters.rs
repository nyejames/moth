//! Ordered reusable-generic names in a nominal declaration's `of` clause.
//!
//! This shell records authored order and sites. Binding the names to limits belongs to the
//! nominal declaration owner, after file-level visibility is complete.

use super::{DeclarationCursor, declaration_shell_token_error};
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    InvalidDeclarationReason, InvalidGenericParameterReason,
};
use crate::compiler_frontend::datatypes::generic_parameters::{
    GenericParameter, GenericParameterList, TypeParameterId,
};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use rustc_hash::FxHashMap;

pub(crate) fn parse_nominal_generic_names(
    cursor: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> Result<GenericParameterList, HeaderParseFailure> {
    cursor.advance(); // `of`
    let mut parameters = Vec::new();
    let mut seen = FxHashMap::default();
    loop {
        cursor.skip_newlines();
        let Some(name) = cursor.current_string_id_in(string_table)? else {
            if let Some(spelling) =
                super::type_syntax::builtin_scalar_type_name_for_tag(cursor.current_tag())
            {
                return Err(names_declarations::invalid_declaration(
                    InvalidDeclarationReason::ExpectedReusableGenericParameter {
                        parameter_name: string_table.intern(spelling),
                    },
                    None,
                    cursor.current_span(),
                )
                .into());
            }
            if parameters.is_empty()
                && matches!(cursor.current_tag(), TokenTag::ASSIGN | TokenTag::EOF)
            {
                return Err(generics_traits_api::invalid_generic_parameter(
                    InvalidGenericParameterReason::EmptyParameterList,
                    cursor.current_span(),
                )
                .into());
            }
            return Err(declaration_shell_token_error(cursor, string_table)?.into());
        };
        let span = cursor.current_span();
        if let Some(earlier) = seen.insert(name, span) {
            return Err(names_declarations::invalid_declaration(
                InvalidDeclarationReason::DuplicateGenericParameter {
                    parameter_name: name,
                },
                None,
                span,
            )
            .with_label(earlier, Some(LabelDraftMessage::PreviousDeclaration))
            .into());
        }
        // A list cannot contain more names than the source's u32-addressed tokens.
        parameters.push(GenericParameter {
            id: TypeParameterId(parameters.len() as u32),
            name,
            span,
            limit: Default::default(),
            limit_span: None,
        });
        cursor.advance();
        match cursor.current_tag() {
            TokenTag::ASSIGN => return Ok(GenericParameterList { parameters }),
            TokenTag::COMMA => cursor.advance(),
            _ => return Err(declaration_shell_token_error(cursor, string_table)?.into()),
        }
    }
}
