//! Namespace leaf resolution for value-position access.
//!
//! WHAT: turns the final member of a dotted namespace path into an expression node.
//! WHY: terminal members dispatch to the same source-callable, source-reference,
//! external-function-call, and external-constant paths used by bare identifiers,
//! so namespace access does not duplicate call/constant lowering semantics.
//! BOUNDARY: this module only resolves value leaves; type leaves are reported as
//! misuse by the orchestration layer and never reach here.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::expressions::parse_expression_dispatch::{
    ExpressionOperandInput, push_expression_operand_with_span,
};
use crate::compiler_frontend::ast::expressions::parse_expression_identifiers::{
    lower_external_constant_expression, lower_external_function_expression,
};
use crate::compiler_frontend::ast::expressions::source_function_calls::{
    SourceCallableMemberInput, parse_source_callable_member,
};
use crate::compiler_frontend::ast::field_access::{
    StoredTemplateUse, reference_expression_from_declaration,
};
use crate::compiler_frontend::ast::generic_functions::GenericCallExpectedContext;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::external_packages::ExternalSymbolId;
use crate::compiler_frontend::headers::binding_environment::NamespaceValueMember;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;

/// Shared mutable state passed to leaf resolution helpers.
///
/// WHAT: bundles the token stream, scope context, type interner, expression buffer,
/// boundary-catch flag, and string table so each helper signature stays small.
/// WHY: every leaf resolver needs the same parser state; a context struct avoids
/// repeating the same long argument list in three functions.
pub(super) struct LeafDispatchContext<'a, 'env, 'tokens> {
    pub(super) token_stream: &'a mut AstCursor<'tokens>,
    pub(super) context: &'a ScopeContext,
    pub(super) type_interner: &'a mut AstTypeInterner<'env>,
    pub(super) expression_builder: &'a mut AstExpressionBuilder,
    pub(super) const_values: &'a mut ConstValueStore,
    pub(super) expression: &'a mut Vec<ExpressionRpnItem>,
    pub(super) allow_boundary_catch: bool,
    pub(super) stored_template_use: StoredTemplateUse,
    pub(super) string_table: &'a mut StringTable,
    pub(super) path_fork: &'a mut PathInternerFork,
}

/// Resolve the final value member of a dotted namespace path.
///
/// WHAT: dispatches source declarations to the shared source callable/reference path
/// and external symbols to the shared external function/constant path.
/// WHY: namespace access must produce the same AST expression shapes as bare
/// identifiers so later stages see a single, consistent representation.
/// BOUNDARY: the caller has already verified the path ends at this value member;
/// this function only handles expression production for the leaf.
pub(super) fn resolve_namespace_value_member(
    context: &mut LeafDispatchContext<'_, '_, '_>,
    value_member: &NamespaceValueMember,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    generic_call_expected_context: GenericCallExpectedContext<'_>,
) -> Result<(), ExpressionParseError> {
    match value_member {
        NamespaceValueMember::SourceDeclaration(symbol_path) => resolve_source_value_member(
            context,
            symbol_path,
            member_name,
            member_span,
            generic_call_expected_context,
        ),

        NamespaceValueMember::ExternalSymbol(symbol_id) => resolve_external_value_member(
            context,
            *symbol_id,
            member_name,
            member_span,
            generic_call_expected_context,
        ),
    }
}

/// Resolve a terminal source value member.
///
/// WHAT: emits either a source function call (if the declaration is callable) or a
/// declaration reference for the final dotted name.
/// WHY: source namespace members share the same call/reference logic as bare source
/// identifiers, so generic functions, non-generic calls, and value references behave
/// consistently.
/// BOUNDARY: the caller has already positioned `token_stream` on the member name and
/// has verified that no further dot follows; this function only handles the leaf.
fn resolve_source_value_member(
    context: &mut LeafDispatchContext<'_, '_, '_>,
    symbol_path: &PathId,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    generic_call_expected_context: GenericCallExpectedContext<'_>,
) -> Result<(), ExpressionParseError> {
    let LeafDispatchContext {
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        expression,
        allow_boundary_catch,
        stored_template_use,
        string_table,
        path_fork,
    } = context;

    let Some(declaration) = context
        .shared
        .top_level_declarations
        .get_by_path(symbol_path)
    else {
        return Err(names_declarations::unknown_value_name(member_name, member_span).into());
    };

    // Namespace fields are not first-class function values. A function member must
    // continue through the normal call parser so missing `(...)` reports at the call
    // boundary instead of lowering a function declaration shell as a value.
    if let Some((signature, evaluation)) = context.source_callable_contract(declaration) {
        let generic_template = context.lookup_generic_function_template(symbol_path);
        parse_source_callable_member(SourceCallableMemberInput {
            token_stream,
            function_path: symbol_path,
            signature: signature.as_ref(),
            evaluation,
            generic_template,
            visible_name: member_name,
            call_span: member_span,
            context,
            expression,
            allow_boundary_catch: *allow_boundary_catch,
            generic_call_expected_context,
            type_interner,
            expression_builder,
            const_values,
            path_fork,
            string_table,
        })
    } else {
        if context.const_body_rejects_runtime_declaration(declaration) {
            return Err(choices_control_flow::const_body_runtime_operation(
                Some(member_name),
                member_span,
                context.const_declaration_span(),
            )
            .into());
        }
        let reference_expression = reference_expression_from_declaration(
            declaration,
            None,
            context,
            expression_builder,
            const_values,
            string_table,
            path_fork,
            type_interner.environment(),
            member_span,
            StoredTemplateUse::at_reference(token_stream, *stored_template_use),
        )?;
        token_stream.advance();

        push_expression_operand_with_span(
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            expression,
            *allow_boundary_catch,
            ExpressionOperandInput {
                result_context: generic_call_expected_context,
                operand: reference_expression,
                wrapper_span: member_span,
                stored_template_use: *stored_template_use,
            },
            path_fork,
        )
    }
}

/// Check dotted access before handing the registered member to identifier lowering.
/// Leave the cursor on the member so lowering captures its span before advancing.
fn resolve_external_value_member(
    context: &mut LeafDispatchContext<'_, '_, '_>,
    symbol_id: ExternalSymbolId,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    generic_call_expected_context: GenericCallExpectedContext<'_>,
) -> Result<(), ExpressionParseError> {
    let LeafDispatchContext {
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        expression,
        allow_boundary_catch,
        string_table,
        path_fork,
        ..
    } = context;

    match symbol_id {
        ExternalSymbolId::Function(function_id) => {
            if token_stream.peek_next_tag() != Some(TokenTag::OPEN_PARENTHESIS) {
                return Err(
                    names_declarations::unknown_value_name(member_name, member_span).into(),
                );
            }

            let Some(definition) = context
                .external_package_registry
                .get_function_by_id(function_id)
            else {
                return Err(
                    names_declarations::unknown_value_name(member_name, member_span).into(),
                );
            };

            lower_external_function_expression(
                function_id,
                definition,
                generic_call_expected_context,
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                expression,
                *allow_boundary_catch,
                string_table,
                path_fork,
            )
        }

        ExternalSymbolId::Constant(constant_id) => {
            let Some(definition) = context
                .external_package_registry
                .get_constant_by_id(constant_id)
            else {
                return Err(
                    names_declarations::unknown_value_name(member_name, member_span).into(),
                );
            };

            lower_external_constant_expression(
                generic_call_expected_context,
                definition,
                member_name,
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                expression,
                *allow_boundary_catch,
                string_table,
                path_fork,
            )
        }

        // The orchestration layer filters type symbols before calling the value leaf
        // resolver, so this branch is a proven internal invariant violation.
        ExternalSymbolId::Type(_) => {
            Err(names_declarations::unknown_value_name(member_name, member_span).into())
        }
    }
}
