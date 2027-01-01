//! Retained callable heads and shared record and trait member parsing.
//!
//! WHAT: parses function parameters, function returns, common fields and variant payload fields
//! into syntax shells that preserve declared types, nested callbacks and default token ranges.
//! WHY: header parsing owns declaration-shell discovery, but AST owns type resolution and
//! expression parsing. Keeping this module AST-free preserves that stage boundary.

use super::DeclarationCursor;
use super::custom_type::{CustomTypeSyntax, UntypedFieldReference, parse_custom_type_nested};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::documentation;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::trait_keyword_diagnostics::{
    reserved_trait_keyword_error, reserved_trait_keyword_or_dispatch_mismatch_for_tag,
};
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, CommonSyntaxMistakeReason, DiagnosticToken, InvalidConstraintUseReason,
    InvalidDeclarationReason, InvalidFunctionSignatureReason, InvalidSignatureMemberReason,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::type_syntax::{
    TypeAnnotationContext, TypeLineBreaks, parse_type_annotation_cursor,
};
use crate::compiler_frontend::execution_constraints::{AuthoredConstraint, RequiredConstraints};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_bindable_name, ensure_not_keyword_shadow_identifier,
    reject_reserved_word_token, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathIdRemap, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap, StringTable};
use crate::compiler_frontend::syntax_errors::expression_position::separator_equality_mistake;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenRange, TokenSequenceId, TokenSequenceView, TokenTag,
};
use crate::compiler_frontend::utilities::token_scan::{
    NestingDepth, TokenFactView, UnclosedDelimiter, innermost_unclosed_delimiter,
    scanned_symbol_is_qualified_selection, unclosed_delimiter_eof_diagnostic,
};
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;

/// A non-identifier path segment separates a receiver method from every other declaration.
///
/// WHAT: a method's path is `<file>/<receiver spelling>/::this/<method>`.
/// WHY: no authored name can spell this segment, so a method cannot share a path with a function,
///      field or nested type. It follows the receiver because that spelling varies in length:
///      `types.Point` must not meet a method called `Point` on `types`.
pub(crate) const RECEIVER_METHOD_NAMESPACE: &str = "::this";

/// Two-lane result for signature member/parameter parsing.
///
/// WHAT: keeps parameter and member shell parsing on one small error boundary while
///       preserving structured diagnostics for header and AST callers, with infrastructure
///       failures aborting through the typed lane.
/// WHY: these connected parsers otherwise carry the large diagnostic value
///      through every successful header parse. Plain callers extract the
///      inline diagnostic lane once.
type SignatureMemberParseResult<T> = Result<T, HeaderParseFailure>;

fn current_diagnostic_token(
    token_stream: &DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> SignatureMemberParseResult<Option<DiagnosticToken>> {
    token_stream
        .current_diagnostic_token(string_table)
        .map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::malformed_token_projection(
                "signature-member diagnostic projection",
                error,
            ))
        })
}

/// Declaration forms that share member parsing.
///
/// WHAT: `this` is valid only in function parameter lists, not in struct fields.
/// WHY: the shell parser is shared, but legal names and defaults differ by context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignatureMemberContext {
    FunctionParameter,
    CallbackParameter,
    TraitCallbackParameter,
    StructField,
    ChoicePayloadField,
    TraitRequirement,
}

impl SignatureMemberContext {
    fn ends_members(self, tag: TokenTag) -> bool {
        match self {
            Self::FunctionParameter => matches!(tag, TokenTag::ARROW | TokenTag::COLON),
            Self::CallbackParameter | Self::TraitCallbackParameter | Self::TraitRequirement => {
                matches!(tag, TokenTag::ARROW | TokenTag::CLOSE_CURLY)
            }
            Self::StructField | Self::ChoicePayloadField => {
                matches!(
                    tag,
                    TokenTag::CLOSE_PARENTHESIS | TokenTag::COLON | TokenTag::EOF
                )
            }
        }
    }

    fn ends_default(self, tag: TokenTag) -> bool {
        self.ends_members(tag)
            || (self.braced() && matches!(tag, TokenTag::COLON | TokenTag::CLOSE_CURLY))
    }

    fn braced(self) -> bool {
        matches!(self, Self::FunctionParameter | Self::TraitRequirement) || self.is_callback()
    }

    fn is_callback(self) -> bool {
        matches!(self, Self::CallbackParameter | Self::TraitCallbackParameter)
    }

    fn is_stored_field(self) -> bool {
        matches!(self, Self::StructField | Self::ChoicePayloadField)
    }

    fn hands_back_callback_interruption(self, tag: TokenTag) -> bool {
        (self.is_callback() || self == Self::TraitRequirement) && callback_head_interrupted(tag)
    }
}

/// One parsed parameter/field shell before AST type resolution.
#[derive(Clone, Debug)]
pub struct SignatureMemberSyntax {
    pub id: PathId,
    pub value_mode: ValueMode,
    pub kind: SignatureMemberKind,
    pub default: Option<SignatureDefaultTokens>,
    pub span: Option<SourceSpan>,
}

#[derive(Clone, Debug)]
pub enum SignatureMemberKind {
    DeclaredType(ParsedTypeRef),
    Callback(Box<CallbackSlotSyntax>),
    Inline(Box<CustomTypeSyntax>),
}

/// A head-only contract and its receiving slot's authored retention permission.
#[derive(Clone, Debug)]
pub struct CallbackSlotSyntax {
    pub opening: SourceSpan,
    pub constraints: RequiredConstraints,
    pub parameters: Vec<SignatureMemberSyntax>,
    pub return_contract: FunctionReturnContractSyntax,
    pub closing: SourceSpan,
    pub retention: Option<CallbackRetentionSyntax>,
}

#[derive(Clone, Copy, Debug)]
pub struct CallbackRetentionSyntax {
    pub destination: CallbackRetentionDestination,
    pub keyword_span: SourceSpan,
    pub destination_span: SourceSpan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallbackRetentionDestination {
    This,
    Parameter(StringId),
    Return,
}

pub(crate) enum SignatureDependency<'a> {
    Type(&'a ParsedTypeRef),
    Default(SignatureDefaultTokens),
}

/// A default retains one source-owned token window, with no duplicate authored range.
#[derive(Clone, Copy, Debug)]
pub enum SignatureDefaultTokens {
    Range(TokenRange),
    Sequence(TokenSequenceId),
}

#[derive(Clone, Copy)]
pub(crate) enum SignatureDefaultView<'a> {
    Range(TokenRange),
    Sequence(TokenSequenceView<'a>),
}

impl SignatureDefaultTokens {
    pub(crate) fn view(
        self,
        tokens: &SourceTokens,
    ) -> Result<SignatureDefaultView<'_>, InfrastructureFailure> {
        match self {
            Self::Range(range) => Ok(SignatureDefaultView::Range(range)),
            Self::Sequence(sequence) => tokens.token_sequence(sequence).map(SignatureDefaultView::Sequence)
                .map_err(|error| InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    format!("signature default token sequence is invalid for its source owner: {error:?}"),
                )),
        }
    }
}

impl SignatureDefaultView<'_> {
    pub(crate) fn source_extent(self) -> TokenRange {
        match self {
            Self::Range(range) => range,
            Self::Sequence(sequence) => sequence.source_extent(),
        }
    }
}

/// Transient work for the per-file publisher, which can mutate the source sequence store.
pub(crate) struct PendingSignatureDefault {
    // A token index identifies the default even when identical member names recur at another depth.
    pub(crate) start: TokenIndex,
    pub(crate) runs: Vec<TokenRange>,
}

/// Authored function return-channel syntax, retained until signature resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReturnChannelSyntax {
    Success,
    Error,
}

/// One parsed function return item before AST type resolution.
#[derive(Clone, Debug)]
pub struct FunctionReturnSyntax {
    pub type_annotation: ParsedTypeRef,
    pub span: Option<SourceSpan>,
}

#[derive(Clone, Debug)]
pub struct ReturnSlotSyntax {
    pub value: FunctionReturnSyntax,
    pub channel: ReturnChannelSyntax,
}

/// Authored whole return contract: ordinary slots or a bare `!` after `->`.
///
/// WHAT: keeps the two mutually exclusive return-contract spellings unrepresentable together.
/// WHY: `-> !` is not an empty slot list; a whole-contract enum stops later consumers from
///      rebuilding Never from omitted slots or mixing it with success and error returns.
#[derive(Clone, Debug)]
pub enum FunctionReturnContractSyntax {
    Returns(Vec<ReturnSlotSyntax>),
    Never,
}

impl Default for FunctionReturnContractSyntax {
    fn default() -> Self {
        Self::Returns(Vec::new())
    }
}

/// Parsed function signature shell.
#[derive(Clone, Debug, Default)]
pub struct FunctionSignatureSyntax {
    pub constraints: RequiredConstraints,
    pub parameters: Vec<SignatureMemberSyntax>,
    pub return_contract: FunctionReturnContractSyntax,
    /// Whether this callable runs only during compilation.
    pub evaluation: CallableEvaluation,
    /// Whether any parameter or nested callback default was authored.
    ///
    /// WHAT: retained at parse time so declaration preparation can skip parameter walks for
    ///       callables with no defaults.
    /// WHY: dependency and scheduler passes run for every function in a module; rescanning
    ///      zero-default parameter lists there is pure overhead.
    pub(crate) has_defaults: bool,
}

impl SignatureMemberSyntax {
    pub(crate) fn visit_dependencies<E>(
        &self,
        visit: &mut impl FnMut(SignatureDependency<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        match &self.kind {
            SignatureMemberKind::Inline(custom) => {
                for field in custom
                    .fields
                    .iter()
                    .chain(custom.variants.iter().flat_map(|variant| &variant.fields))
                {
                    field.visit_dependencies(visit)?;
                }
            }
            SignatureMemberKind::DeclaredType(annotation) => {
                visit(SignatureDependency::Type(annotation))?;
                if let Some(default) = self.default {
                    visit(SignatureDependency::Default(default))?;
                }
            }
            SignatureMemberKind::Callback(callback) => {
                for parameter in &callback.parameters {
                    parameter.visit_dependencies(visit)?;
                }
                if let FunctionReturnContractSyntax::Returns(slots) = &callback.return_contract {
                    for slot in slots {
                        visit(SignatureDependency::Type(&slot.value.type_annotation))?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn visit_type_annotations_mut<'a>(
        &'a mut self,
        visit: &mut impl FnMut(&'a mut ParsedTypeRef),
    ) {
        match &mut self.kind {
            SignatureMemberKind::Inline(custom) => {
                for field in custom.fields.iter_mut().chain(
                    custom
                        .variants
                        .iter_mut()
                        .flat_map(|variant| &mut variant.fields),
                ) {
                    field.visit_type_annotations_mut(visit);
                }
            }
            SignatureMemberKind::DeclaredType(annotation) => visit(annotation),
            SignatureMemberKind::Callback(callback) => {
                for parameter in &mut callback.parameters {
                    parameter.visit_type_annotations_mut(visit);
                }
                if let FunctionReturnContractSyntax::Returns(slots) = &mut callback.return_contract
                {
                    for slot in slots {
                        visit(&mut slot.value.type_annotation);
                    }
                }
            }
        }
    }

    pub(crate) fn visit_defaults_mut<E>(
        &mut self,
        visit: &mut impl FnMut(&mut SignatureDefaultTokens) -> Result<(), E>,
    ) -> Result<(), E> {
        match &mut self.kind {
            SignatureMemberKind::Inline(custom) => {
                for field in custom.fields.iter_mut().chain(
                    custom
                        .variants
                        .iter_mut()
                        .flat_map(|variant| &mut variant.fields),
                ) {
                    field.visit_defaults_mut(visit)?;
                }
            }
            SignatureMemberKind::DeclaredType(_) => {
                if let Some(default) = &mut self.default {
                    visit(default)?;
                }
            }
            SignatureMemberKind::Callback(callback) => {
                for parameter in &mut callback.parameters {
                    parameter.visit_defaults_mut(visit)?;
                }
            }
        }
        Ok(())
    }

    /// Remap member names and type references into a merged string table.
    ///
    /// Source-owned default ranges are identity-qualified and need no remap.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        match &mut self.kind {
            SignatureMemberKind::Inline(custom) => custom.remap_string_ids(remap),
            SignatureMemberKind::DeclaredType(annotation) => annotation.remap_string_ids(remap),
            SignatureMemberKind::Callback(callback) => {
                for parameter in &mut callback.parameters {
                    parameter.remap_string_ids(remap);
                }
                if let FunctionReturnContractSyntax::Returns(slots) = &mut callback.return_contract
                {
                    for slot in slots {
                        slot.value.remap_string_ids(remap);
                    }
                }
                if let Some(CallbackRetentionSyntax {
                    destination: CallbackRetentionDestination::Parameter(name),
                    ..
                }) = &mut callback.retention
                {
                    *name = remap.get(*name);
                }
            }
        }
    }

    /// Remap the member path identity after its path fork merges.
    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.id = remap.get(self.id);
        match &mut self.kind {
            SignatureMemberKind::Inline(custom) => custom.remap_path_ids(remap),
            SignatureMemberKind::DeclaredType(_) => {}
            SignatureMemberKind::Callback(callback) => {
                for parameter in &mut callback.parameters {
                    parameter.remap_path_ids(remap);
                }
            }
        }
    }

    pub fn validate_required_source_prefix(
        &self,
        provisional_source_file: PathId,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        if !path_fork.starts_with(self.id, provisional_source_file) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "source-owned retained path is missing its provisional source prefix",
            ));
        }
        match &self.kind {
            SignatureMemberKind::Inline(custom) => {
                custom.validate_required_source_prefixes(provisional_source_file, path_fork)?;
            }
            SignatureMemberKind::DeclaredType(_) => {}
            SignatureMemberKind::Callback(callback) => {
                for parameter in &callback.parameters {
                    parameter
                        .validate_required_source_prefix(provisional_source_file, path_fork)?;
                }
            }
        }
        Ok(())
    }
}

impl FunctionReturnSyntax {
    /// Remap return type references and source locations into the merged string table.
    // Called by per-file frontend output remapping before module-wide dependency sorting.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.type_annotation.remap_string_ids(remap);
    }
}

impl FunctionSignatureSyntax {
    /// Ordinary authored return slots.
    ///
    /// WHAT: yields the `Returns` payload, or no slots when the signature is Never.
    /// WHY: header bookkeeping that only walks authored type references has nothing to visit for
    ///      a whole `-> !` contract. Resolved consumers must not use this query to encode Never
    ///      as no-value returns; `FunctionReturnContract::ordinary` is the decision point there.
    pub(crate) fn ordinary_return_slots(&self) -> &[ReturnSlotSyntax] {
        match &self.return_contract {
            FunctionReturnContractSyntax::Returns(return_slots) => return_slots,
            FunctionReturnContractSyntax::Never => &[],
        }
    }

    /// Remap all interned string IDs in the signature shell.
    // Called by per-file frontend output remapping before module-wide dependency sorting.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        for parameter in &mut self.parameters {
            parameter.remap_string_ids(remap);
        }
        if let FunctionReturnContractSyntax::Returns(return_slots) = &mut self.return_contract {
            for return_slot in return_slots {
                return_slot.value.remap_string_ids(remap);
            }
        }
    }

    /// Remap member path identities after the path fork merges.
    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        for parameter in &mut self.parameters {
            parameter.remap_path_ids(remap);
        }
    }

    pub fn validate_required_source_prefixes(
        &self,
        provisional_source_file: PathId,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        for parameter in &self.parameters {
            parameter.validate_required_source_prefix(provisional_source_file, path_fork)?;
        }
        Ok(())
    }
}

/// Parse the constraint prefix that opens a callable head, closure literal or trait.
///
/// ENTRY INVARIANT: the stream is positioned immediately after the head's opening `{`.
/// EXIT INVARIANT: the stream is positioned on the first token after the last constraint and its
///                 comma, or after leading newlines when the head has no constraint.
///
/// WHAT: reads each `must NAME` item and its separating comma, rejecting a repeated name.
/// WHY: functions, callback signatures, closures, traits and their requirements share one prefix
///      grammar. The caller's own parser still reports any later boundary it does not accept.
pub(crate) fn parse_head_constraints(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> Result<RequiredConstraints, HeaderParseFailure> {
    let mut required = RequiredConstraints::default();
    token_stream.skip_newlines();
    while token_stream.current_tag() == TokenTag::MUST {
        let authored = parse_head_constraint(token_stream, string_table)?;
        if let Err(earlier) = required.require(authored.constraint, authored.span) {
            return Err(authored
                .rejected(InvalidConstraintUseReason::Duplicate)
                .with_label(Some(earlier), Some(LabelDraftMessage::EarlierConstraint))
                .into());
        }

        token_stream.skip_newlines();
        match token_stream.current_tag() {
            TokenTag::COMMA => {
                token_stream.advance();
                token_stream.skip_newlines();
            }
            TokenTag::ARROW | TokenTag::COLON | TokenTag::CLOSE_CURLY => break,
            tag if callback_head_interrupted(tag) => break,
            _ => {
                let found = current_diagnostic_token(token_stream, string_table)?;
                return Err(token_lexical::expected_token_from_projections(
                    DiagnosticToken::from_static_tag(TokenTag::COMMA),
                    found,
                    current_source_span(token_stream),
                )
                .into());
            }
        }
    }
    Ok(required)
}

/// Parse one `must NAME` item. Newlines inside a head are free.
///
/// ENTRY INVARIANT: the stream is positioned on `must`.
/// EXIT INVARIANT: the stream is positioned immediately after the name.
fn parse_head_constraint(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> SignatureMemberParseResult<AuthoredConstraint> {
    let must_span = current_source_span(token_stream).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "head constraint has no `must` span",
        )
    })?;
    token_stream.advance();
    token_stream.skip_newlines();
    let name = token_stream
        .current_string_id_in(string_table)
        .map_err(HeaderParseFailure::Infrastructure)?
        .zip(current_source_span(token_stream));
    let authored = AuthoredConstraint::classify(must_span, name, string_table)?;
    token_stream.advance();
    Ok(authored)
}

/// Report a constraint written after the head prefix, among the parameters or results.
///
/// ENTRY INVARIANT: the stream is positioned on `must`.
pub(crate) fn misplaced_head_constraint(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> HeaderParseFailure {
    misplaced_constraint(
        token_stream,
        string_table,
        InvalidConstraintUseReason::AfterParameters,
    )
}

/// Report a constraint written outside its prefix, unless its name is itself invalid.
///
/// ENTRY INVARIANT: the stream is positioned on `must`.
pub(crate) fn misplaced_constraint(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    reason: InvalidConstraintUseReason,
) -> HeaderParseFailure {
    match parse_head_constraint(token_stream, string_table) {
        Ok(authored) => authored.rejected(reason).into(),
        Err(failure) => failure,
    }
}

/// Parse a named callable head from `{constraints, parameters -> returns:`.
///
/// A leading `this` moves the callable into its receiver's method namespace. Every parameter path
/// is a child of the settled callable path.
///
/// ENTRY INVARIANT: the stream is positioned on the opening `{`.
/// EXIT INVARIANT: the stream is positioned immediately after the body separator `:`.
pub(crate) fn parse_function_signature_syntax_with_evaluation(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    function_path: PathId,
    path_fork: &mut PathInternerFork,
    evaluation: CallableEvaluation,
    pending_defaults: &mut Vec<PendingSignatureDefault>,
) -> SignatureMemberParseResult<FunctionSignatureSyntax> {
    token_stream.advance();
    token_stream.skip_newlines();
    if evaluation == CallableEvaluation::Const && token_stream.current_tag() == TokenTag::MUST {
        return Err(parse_head_constraint(token_stream, string_table)?
            .rejected(InvalidConstraintUseReason::CompileTimeTarget)
            .into());
    }
    let constraints = parse_head_constraints(token_stream, string_table)?;

    let mut outputs = SignatureMemberParseOutputs {
        path_fork,
        pending_defaults,
        has_defaults: false,
        untyped_field_reference: None,
    };
    let parameters = parse_signature_members_syntax(
        token_stream,
        string_table,
        &mut outputs,
        SignatureMemberContext::FunctionParameter,
        function_path,
        0,
    )?;
    let has_defaults = outputs.has_defaults;
    let return_contract = if token_stream.current_tag() == TokenTag::ARROW {
        parse_return_contract_syntax(token_stream, string_table, ReturnContractEnd::FunctionBody)?
    } else {
        token_stream.advance(); // past the head/body colon
        FunctionReturnContractSyntax::Returns(Vec::new())
    };
    Ok(FunctionSignatureSyntax {
        constraints,
        parameters,
        return_contract,
        evaluation,
        has_defaults,
    })
}

/// The authored receiver spelling, without generic arguments.
///
/// Arguments never distinguish methods, and a receiver with no nominal head is rejected by AST.
fn receiver_spelling(receiver: &ParsedTypeRef) -> &[StringId] {
    match receiver {
        ParsedTypeRef::Named { name, .. } => std::slice::from_ref(name),
        ParsedTypeRef::Qualified { path, .. } => path,
        ParsedTypeRef::Applied { base, .. } => receiver_spelling(base),
        _ => &[],
    }
}

/// Move a callable's `<file>/<name>` path into its receiver's method namespace.
///
/// This is provisional module-local identity. One spelling has one binding per file, so equal paths
/// are duplicates, but AST still decides uniqueness across aliases and files.
fn receiver_method_path(
    function_path: PathId,
    receiver: &ParsedTypeRef,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Option<PathId> {
    let method_name = path_fork.component(function_path)?;
    let mut path = path_fork.parent(function_path)?;
    for component in receiver_spelling(receiver) {
        path = path_fork.try_intern_child(path, *component)?;
    }
    let namespace = string_table.intern(RECEIVER_METHOD_NAMESPACE);
    let path = path_fork.try_intern_child(path, namespace)?;
    path_fork.try_intern_child(path, method_name)
}

/// Side outputs shared by a declaration's whole member tree, including nested callbacks.
pub(super) struct SignatureMemberParseOutputs<'a> {
    pub(super) path_fork: &'a mut PathInternerFork,
    pub(super) pending_defaults: &'a mut Vec<PendingSignatureDefault>,
    pub(super) has_defaults: bool,
    pub(super) untyped_field_reference: Option<UntypedFieldReference>,
}

/// Parses callable and trait head members or parenthesised fields, leaving their terminator in place.
pub(super) fn parse_signature_members_syntax(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    outputs: &mut SignatureMemberParseOutputs<'_>,
    member_context: SignatureMemberContext,
    mut owner_path: PathId,
    callback_depth: u8,
) -> SignatureMemberParseResult<Vec<SignatureMemberSyntax>> {
    let mut members = Vec::with_capacity(1);
    let mut expecting_member = true;
    let mut seen_member_names: FxHashMap<StringId, SourceSpan> = FxHashMap::default();

    fn ensure_member_slot(
        expecting_member: bool,
        token_stream: &DeclarationCursor<'_>,
        string_table: &mut StringTable,
    ) -> SignatureMemberParseResult<()> {
        if !expecting_member {
            let found = current_diagnostic_token(token_stream, string_table)?;
            return Err(token_lexical::expected_token_from_projections(
                crate::compiler_frontend::compiler_messages::DiagnosticToken::from_static_tag(
                    TokenTag::COMMA,
                ),
                found,
                current_source_span(token_stream),
            )
            .into());
        }

        Ok(())
    }

    while token_stream.index < token_stream.length {
        match token_stream.current_tag() {
            // The slot owns the missing-closer diagnostic because it knows its opening brace.
            tag if member_context.ends_members(tag)
                || member_context.hands_back_callback_interruption(tag) =>
            {
                return Ok(members);
            }

            TokenTag::COLON if member_context == SignatureMemberContext::TraitRequirement => {
                return Err(
                    token_lexical::unexpected_token_in_declaration(current_source_span(
                        token_stream,
                    ))
                    .into(),
                );
            }
            TokenTag::CLOSE_CURLY | TokenTag::EOF | TokenTag::END
                if member_context == SignatureMemberContext::FunctionParameter =>
            {
                return Err(generics_traits_api::invalid_function_signature(
                    InvalidFunctionSignatureReason::UnexpectedEndAfterParameters,
                    current_source_span(token_stream),
                )
                .into());
            }

            TokenTag::END => {
                return Err(token_lexical::unexpected_end_of_file(
                    None,
                    current_source_span(token_stream),
                )
                .into());
            }

            TokenTag::ARROW | TokenTag::COLON => {
                let Some(found) = current_diagnostic_token(token_stream, string_table)? else {
                    return Err(token_lexical::unexpected_end_of_file(
                        None,
                        current_source_span(token_stream),
                    )
                    .into());
                };
                return Err(token_lexical::unexpected_token_from_tag(
                    found,
                    current_source_span(token_stream),
                )
                .into());
            }

            tag if member_context.braced()
                && !expecting_member
                && (tag.is_builtin_scalar_type_name() || tag == TokenTag::DATATYPE_NONE
                    // A lone name before the body colon cannot start another typed parameter.
                    || (tag == TokenTag::SYMBOL && member_context == SignatureMemberContext::FunctionParameter
                        && {
                            let mut cursor = token_stream.canonical_cursor();
                            cursor.advance();
                            advance_to_non_newline(&mut cursor) == Some(TokenTag::COLON)
                        })) =>
            {
                if member_context.is_callback()
                    || member_context == SignatureMemberContext::TraitRequirement
                {
                    return Err(names_declarations::invalid_signature_member(
                        InvalidSignatureMemberReason::ExpectedHeadMemberBoundary,
                        current_source_span(token_stream),
                    )
                    .into());
                }
                let found =
                    current_diagnostic_token(token_stream, string_table)?.ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::HeaderParsing,
                            "signature diagnostic requested without a current token",
                        )
                    })?;
                return Err(generics_traits_api::invalid_function_signature(
                    InvalidFunctionSignatureReason::MissingArrowOrColon { found },
                    current_source_span(token_stream),
                )
                .into());
            }

            TokenTag::SYMBOL => {
                ensure_member_slot(expecting_member, token_stream, string_table)?;
                let Some(member_name) = token_stream
                    .current_string_id_in(string_table)
                    .map_err(HeaderParseFailure::Infrastructure)?
                else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        "symbol token is missing its string payload",
                    )
                    .into());
                };

                let member_path = outputs
                    .path_fork
                    .try_intern_child(owner_path, member_name)
                    .ok_or_else(|| {
                        HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                            CapacityResource::PathNodes,
                            current_source_span(token_stream),
                        ))
                    })?;
                let member = parse_signature_member_syntax(
                    token_stream,
                    member_path,
                    string_table,
                    outputs,
                    false,
                    member_context,
                    callback_depth,
                )?;

                if let Some(member) = member {
                    record_ordinary_member_name(
                        &mut seen_member_names,
                        &member,
                        outputs.path_fork,
                    )?;
                    members.push(member);
                }
                if outputs.untyped_field_reference.is_some() {
                    // Binding will diagnose this field. Its owning type recovers the rest.
                    return Ok(members);
                }
                expecting_member = false;
            }

            TokenTag::THIS if member_context == SignatureMemberContext::FunctionParameter => {
                ensure_member_slot(expecting_member, token_stream, string_table)?;

                let this_span = current_source_span(token_stream);
                let path_capacity = || {
                    HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                        CapacityResource::PathNodes,
                        this_span,
                    ))
                };
                let this_id = string_table.intern("this");
                let this_path = outputs
                    .path_fork
                    .try_intern_child(owner_path, this_id)
                    .ok_or_else(path_capacity)?;
                let mut member = parse_signature_member_syntax(
                    token_stream,
                    this_path,
                    string_table,
                    outputs,
                    true,
                    member_context,
                    callback_depth,
                )?;

                // The receiver type names the namespace, so the path settles once it is parsed
                // and before any later parameter path exists.
                if members.is_empty()
                    && let Some(SignatureMemberSyntax {
                        id,
                        kind: SignatureMemberKind::DeclaredType(receiver),
                        ..
                    }) = &mut member
                {
                    owner_path =
                        receiver_method_path(owner_path, receiver, string_table, outputs.path_fork)
                            .ok_or_else(path_capacity)?;
                    *id = outputs
                        .path_fork
                        .try_intern_child(owner_path, this_id)
                        .ok_or_else(path_capacity)?;
                }

                members.extend(member);
                expecting_member = false;
            }

            TokenTag::THIS => {
                return Err(names_declarations::invalid_signature_member(
                    InvalidSignatureMemberReason::ThisNotAllowed,
                    current_source_span(token_stream),
                )
                .into());
            }

            TokenTag::TRAIT_THIS if member_context == SignatureMemberContext::TraitRequirement => {
                ensure_member_slot(expecting_member, token_stream, string_table)?;

                if !members.is_empty() {
                    return Err(names_declarations::invalid_signature_member(
                        InvalidSignatureMemberReason::TraitBareThisOnlyReceiver,
                        current_source_span(token_stream),
                    )
                    .into());
                }

                let this_id = string_table.intern("This");
                let this_path = outputs
                    .path_fork
                    .try_intern_child(owner_path, this_id)
                    .ok_or_else(|| {
                        HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                            CapacityResource::PathNodes,
                            current_source_span(token_stream),
                        ))
                    })?;
                let member = parse_trait_this_member_syntax(
                    token_stream,
                    this_path,
                    ValueMode::ImmutableOwned,
                );

                members.push(member);
                expecting_member = false;
            }

            TokenTag::MUTABLE if member_context == SignatureMemberContext::TraitRequirement => {
                ensure_member_slot(expecting_member, token_stream, string_table)?;

                token_stream.advance();

                if token_stream.current_tag() != TokenTag::TRAIT_THIS {
                    return Err(names_declarations::invalid_signature_member(
                        InvalidSignatureMemberReason::TraitReceiverMustBeThis,
                        current_source_span(token_stream),
                    )
                    .into());
                }

                if !members.is_empty() {
                    return Err(names_declarations::invalid_signature_member(
                        InvalidSignatureMemberReason::TraitMutableThisOnlyFirstParameter,
                        current_source_span(token_stream),
                    )
                    .into());
                }

                let this_id = string_table.intern("This");
                let this_path = outputs
                    .path_fork
                    .try_intern_child(owner_path, this_id)
                    .ok_or_else(|| {
                        HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                            CapacityResource::PathNodes,
                            current_source_span(token_stream),
                        ))
                    })?;
                let member = parse_trait_this_member_syntax(
                    token_stream,
                    this_path,
                    ValueMode::MutableOwned,
                );

                members.push(member);
                expecting_member = false;
            }

            TokenTag::COMMA => {
                if expecting_member {
                    return Err(names_declarations::invalid_signature_member(
                        InvalidSignatureMemberReason::ExpectedParameter,
                        current_source_span(token_stream),
                    )
                    .into());
                }
                token_stream.advance();
                expecting_member = true;
            }

            // The head's constraint prefix is already consumed.
            TokenTag::MUST if member_context.braced() => {
                return Err(misplaced_head_constraint(token_stream, string_table));
            }

            TokenTag::MUST | TokenTag::TRAIT_THIS => {
                let keyword = reserved_trait_keyword_or_dispatch_mismatch_for_tag(
                    token_stream.current_tag(),
                    CompilerStage::HeaderParsing,
                    "signature member parsing",
                )?;

                return Err(reserved_trait_keyword_error(
                    keyword,
                    current_source_span(token_stream),
                )
                .into());
            }

            TokenTag::NEWLINE => {
                token_stream.advance();
            }

            TokenTag::EOF => {
                return Err(token_lexical::unexpected_end_of_file(
                    None,
                    current_source_span(token_stream),
                )
                .into());
            }
            TokenTag::OPEN_PARENTHESIS if member_context.braced() => {
                ensure_member_slot(expecting_member, token_stream, string_table)?;
                return Err(names_declarations::invalid_signature_member(
                    InvalidSignatureMemberReason::ExpectedParameter,
                    current_source_span(token_stream),
                )
                .into());
            }

            _ => {
                if token_stream.current_tag() == TokenTag::AS {
                    return Err(token_lexical::common_syntax_mistake(
                        CommonSyntaxMistakeReason::SignatureAsKeyword,
                        current_source_span(token_stream),
                    )
                    .into());
                }

                // A reserved word where a member name belongs is an authored name attempt.
                // Report the collision at the word instead of a generic unexpected token.
                if expecting_member
                    && let Some(diagnostic) = reject_reserved_word_token(
                        token_stream.current_tag(),
                        current_source_span(token_stream),
                        string_table,
                    )
                {
                    return Err(diagnostic.into());
                }

                // A recognised directive where a member belongs is a placement error; every
                // other token keeps the generic unexpected-token report.
                return Err(
                    super::declaration_shell_token_error(token_stream, string_table)?.into(),
                );
            }
        }
    }

    Ok(members)
}

/// Reject a duplicate name in one signature member list.
///
/// WHAT: the current member is primary and the first member is secondary, reusing
/// `DuplicateDeclaration` (`MOTH-RULE-0002`) so ordinary function parameters, struct fields,
/// choice payload fields and ordinary trait-requirement parameters share one owner. Reserved
/// receivers keep their receiver-specific validation.
/// WHY: keeping duplicate-name detection in the shared signature-member parser prevents
/// duplicate members from reaching HIR or infrastructure invariants, and avoids
/// function-, struct- or choice-specific duplicate validators.
fn record_ordinary_member_name(
    seen_member_names: &mut FxHashMap<StringId, SourceSpan>,
    member: &SignatureMemberSyntax,
    path_fork: &PathInternerFork,
) -> SignatureMemberParseResult<()> {
    let Some(member_name) = path_fork.component(member.id) else {
        return Ok(());
    };

    if let Some(first_span) = seen_member_names.get(&member_name) {
        return Err(names_declarations::duplicate_declaration(member_name, member.span).with_label(Some(*first_span), Some(crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage::PreviousDeclaration))
        .into());
    }

    if let Some(member_span) = member.span {
        seen_member_names.insert(member_name, member_span);
    }
    Ok(())
}

/// Recognise the boundary of one bare field RHS without reading any later member.
pub(crate) fn bare_field_reference_end(mut cursor: TokenCursor<'_>) -> Option<TokenCursor<'_>> {
    while cursor
        .current()
        .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
    {
        cursor.advance();
    }
    matches!(
        cursor.current().map(|token| token.tag()),
        Some(TokenTag::COMMA | TokenTag::CLOSE_PARENTHESIS | TokenTag::COLON)
    )
    .then_some(cursor)
}

fn parse_signature_member_syntax(
    token_stream: &mut DeclarationCursor<'_>,
    full_name: PathId,
    string_table: &mut StringTable,
    outputs: &mut SignatureMemberParseOutputs<'_>,
    allow_reserved_this: bool,
    member_context: SignatureMemberContext,
    callback_depth: u8,
) -> SignatureMemberParseResult<Option<SignatureMemberSyntax>> {
    let member_span = current_source_span(token_stream);
    let member_name = outputs.path_fork.component(full_name);
    let is_stored_field = member_context.is_stored_field();
    if !allow_reserved_this && let Some(name_id) = member_name {
        if is_stored_field {
            ensure_not_keyword_shadow_identifier(name_id, member_span, string_table)?;
        } else {
            ensure_bindable_name(name_id, member_span, string_table)?;
        }
    }

    token_stream.advance();
    token_stream.skip_newlines();
    if is_stored_field && token_stream.current_tag() == TokenTag::ASSIGN {
        let mut rhs = token_stream.canonical_cursor();
        rhs.advance();
        let rhs_tag = advance_to_non_newline(&mut rhs);
        if rhs_tag == Some(TokenTag::OPEN_CURLY) {
            if advance_to_non_newline(&mut rhs) == Some(TokenTag::CLOSE_CURLY) {
                return Err(names_declarations::invalid_declaration(
                    InvalidDeclarationReason::GenericRequiresFileScope,
                    member_name,
                    member_span,
                )
                .into());
            }
        } else if rhs_tag == Some(TokenTag::SYMBOL)
            && let Some(reference_token) = rhs.parser_previous()
            && let Some(end) = bare_field_reference_end(rhs)
            && let Some(name) = member_name
        {
            if reference_token
                .string_id()
                .and_then(|id| NumericFamily::from_name(string_table.resolve(id)))
                .is_some()
            {
                return Err(names_declarations::invalid_declaration(
                    InvalidDeclarationReason::GenericRequiresFileScope,
                    member_name,
                    member_span,
                )
                .into());
            }
            // This is invalid even as a value field, but only binding can choose its reason.
            if outputs.untyped_field_reference.is_none() {
                let reference = token_stream
                    .diagnostic_token_from_ref(reference_token, string_table)
                    .map_err(|error| {
                        InfrastructureFailure::malformed_token_projection(
                            "untyped field reference",
                            error,
                        )
                    })?;
                outputs.untyped_field_reference = Some(UntypedFieldReference {
                    name,
                    name_span: member_span,
                    reference,
                    reference_span: Some(reference_token.source_span()),
                });
            }
            *token_stream.canonical_cursor_mut() = end;
            token_stream.refresh();
            return Ok(None);
        }
    }
    if let Some(name_id) = member_name {
        let naming_kind = if is_stored_field {
            IdentifierNamingKind::Field
        } else {
            IdentifierNamingKind::ValueLike
        };
        validate_identifier_naming(name_id, member_span, naming_kind, string_table)?;
    }

    let mut value_mode = ValueMode::ImmutableOwned;
    if token_stream.current_tag() == TokenTag::MUTABLE {
        if is_stored_field {
            return Err(names_declarations::invalid_signature_member(
                InvalidSignatureMemberReason::MutableField,
                current_source_span(token_stream),
            )
            .into());
        }
        token_stream.advance();
        value_mode = ValueMode::MutableOwned;
    }

    if token_stream.current_tag() == TokenTag::HASH {
        return Err(names_declarations::invalid_signature_member(
            InvalidSignatureMemberReason::CompileTimeParameterDeferred,
            current_source_span(token_stream),
        )
        .into());
    }

    token_stream.skip_newlines();

    if is_stored_field && token_stream.current_tag() == TokenTag::ASSIGN {
        token_stream.advance();
        token_stream.skip_newlines();
        if token_stream.current_tag() != TokenTag::OPEN_PARENTHESIS {
            return Err(super::declaration_shell_token_error(token_stream, string_table)?.into());
        }
        let custom = parse_custom_type_nested(
            token_stream,
            string_table,
            outputs,
            full_name,
            callback_depth + 1,
        )?;
        return Ok(Some(SignatureMemberSyntax {
            id: full_name,
            value_mode,
            kind: SignatureMemberKind::Inline(Box::new(custom)),
            default: None,
            span: member_span,
        }));
    }

    if token_stream.current_tag() == TokenTag::OPEN_CURLY && !allow_reserved_this {
        let callback = parse_callback_slot(
            token_stream,
            string_table,
            outputs,
            full_name,
            callback_depth,
            member_context,
        )?;
        return Ok(Some(SignatureMemberSyntax {
            id: full_name,
            value_mode,
            kind: SignatureMemberKind::Callback(Box::new(callback)),
            default: None,
            span: member_span,
        }));
    }

    let type_annotation = if is_stored_field {
        super::type_syntax::parse_field_type_annotation_cursor(token_stream, string_table)?
    } else {
        parse_type_annotation_cursor(
            token_stream,
            type_annotation_context_for_member(member_context),
            string_table,
            TypeLineBreaks::Whitespace,
        )?
    };
    if member_context.braced() {
        token_stream.skip_newlines();
    }
    let mut default_runs = Vec::new();
    let default_range = match token_stream.current_tag() {
        TokenTag::ASSIGN => {
            if let Some(diagnostic) = separator_equality_mistake(
                token_stream.current_token_ref(),
                token_stream.token_ref_at_offset(1),
                token_stream.token_ref_at_offset(2),
            ) {
                return Err(diagnostic.into());
            }
            token_stream.advance();
            if member_context == SignatureMemberContext::TraitRequirement {
                return Err(names_declarations::invalid_signature_member(
                    InvalidSignatureMemberReason::TraitRequirementDefaultValue,
                    current_source_span(token_stream),
                )
                .into());
            }
            Some(collect_member_default_range(
                token_stream,
                string_table,
                member_context,
                &mut default_runs,
            )?)
        }
        TokenTag::COMMA | TokenTag::EOF | TokenTag::NEWLINE => None,
        tag if member_context.ends_default(tag)
            || member_context.hands_back_callback_interruption(tag) =>
        {
            None
        }
        TokenTag::SYMBOL | TokenTag::THIS | TokenTag::END if member_context.braced() => None,
        // The member loop reports a constraint written after a parameter.
        TokenTag::MUST if member_context.braced() => None,
        tag if member_context.braced()
            && (tag.is_builtin_scalar_type_name() || tag == TokenTag::DATATYPE_NONE) =>
        {
            None
        }

        _ => {
            // A directive after the member's type is still inside the field/parameter shell.
            return Err(super::declaration_shell_token_error(token_stream, string_table)?.into());
        }
    };

    if let Some(range) = default_range {
        outputs.has_defaults = true;
        if !default_runs.is_empty() {
            outputs.pending_defaults.push(PendingSignatureDefault {
                start: range.start(),
                runs: default_runs,
            });
        }
    }
    Ok(Some(SignatureMemberSyntax {
        id: full_name,
        value_mode,
        kind: SignatureMemberKind::DeclaredType(type_annotation),
        default: default_range.map(SignatureDefaultTokens::Range),
        span: member_span,
    }))
}

// Bound native-stack use in both the parser and subsequent retained-head walks.
const MAX_CALLBACK_DEPTH: u8 = 32;

fn callback_head_interrupted(tag: TokenTag) -> bool {
    tag == TokenTag::EOF || is_wrong_callback_closer(tag)
}

pub(crate) fn is_wrong_callback_closer(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::END
            | TokenTag::TYPE_PARAMETER_BRACKET
            | TokenTag::CLOSE_PARENTHESIS
            | TokenTag::TEMPLATE_CLOSE
    )
}

fn parse_callback_slot(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    outputs: &mut SignatureMemberParseOutputs<'_>,
    owner_path: PathId,
    depth: u8,
    receiving_context: SignatureMemberContext,
) -> SignatureMemberParseResult<CallbackSlotSyntax> {
    let opening = token_stream.current_span().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "callback opener has no source span",
        )
    })?;
    if depth == MAX_CALLBACK_DEPTH {
        return Err(names_declarations::invalid_signature_member(
            InvalidSignatureMemberReason::CallbackNestingLimit,
            Some(opening),
        )
        .into());
    }

    let trait_local = matches!(
        receiving_context,
        SignatureMemberContext::TraitRequirement | SignatureMemberContext::TraitCallbackParameter
    );
    let context = if trait_local {
        SignatureMemberContext::TraitCallbackParameter
    } else {
        SignatureMemberContext::CallbackParameter
    };
    token_stream.advance();
    let constraints = parse_head_constraints(token_stream, string_table)?;
    let parameters = parse_signature_members_syntax(
        token_stream,
        string_table,
        outputs,
        context,
        owner_path,
        depth + 1,
    )?;
    let return_contract = if token_stream.current_tag() == TokenTag::ARROW {
        parse_return_contract_syntax(
            token_stream,
            string_table,
            ReturnContractEnd::Callback { trait_local },
        )?
    } else {
        FunctionReturnContractSyntax::default()
    };
    let closing = close_signature_head(token_stream, string_table, opening)?;
    if receiving_context.braced() {
        token_stream.skip_newlines();
    }

    let retention = if token_stream.current_tag() == TokenTag::INTO {
        let keyword_span = token_stream.current_span().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "callback retention keyword has no source span",
            )
        })?;
        if receiving_context.is_stored_field() {
            return Err(super::declaration_shell_token_error(token_stream, string_table)?.into());
        }
        token_stream.advance();
        token_stream.skip_newlines();
        let destination = match token_stream.current_tag() {
            TokenTag::THIS => CallbackRetentionDestination::This,
            TokenTag::RETURN => CallbackRetentionDestination::Return,
            TokenTag::SYMBOL => {
                let name = token_stream
                    .current_string_id_in(string_table)
                    .map_err(HeaderParseFailure::Infrastructure)?
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::HeaderParsing,
                            "callback retention destination has no name",
                        )
                    })?;
                CallbackRetentionDestination::Parameter(name)
            }
            _ => {
                return Err(
                    super::declaration_shell_token_error(token_stream, string_table)?.into(),
                );
            }
        };
        let destination_span = token_stream.current_span().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "callback retention destination has no source span",
            )
        })?;
        token_stream.advance();
        token_stream.skip_newlines();
        Some(CallbackRetentionSyntax {
            destination,
            keyword_span,
            destination_span,
        })
    } else {
        None
    };
    if matches!(
        token_stream.current_tag(),
        TokenTag::ASSIGN | TokenTag::QUESTION_MARK
    ) {
        return Err(super::declaration_shell_token_error(token_stream, string_table)?.into());
    }
    Ok(CallbackSlotSyntax {
        opening,
        constraints,
        parameters,
        return_contract,
        closing,
        retention,
    })
}

fn type_annotation_context_for_member(
    member_context: SignatureMemberContext,
) -> TypeAnnotationContext {
    match member_context {
        SignatureMemberContext::TraitRequirement
        | SignatureMemberContext::TraitCallbackParameter => TypeAnnotationContext::TraitRequirement,
        SignatureMemberContext::FunctionParameter
        | SignatureMemberContext::CallbackParameter
        | SignatureMemberContext::StructField
        | SignatureMemberContext::ChoicePayloadField => TypeAnnotationContext::SignatureParameter,
    }
}

/// Parse a `This` receiver parameter in a trait requirement.
///
/// ENTRY INVARIANT: the stream is positioned on `This` (TraitThis).
/// EXIT INVARIANT: the stream is positioned on the token after `This`.
fn parse_trait_this_member_syntax(
    token_stream: &mut DeclarationCursor<'_>,
    full_name: PathId,
    value_mode: ValueMode,
) -> SignatureMemberSyntax {
    let member_span = current_source_span(token_stream);

    token_stream.advance(); // past This

    // Trait receiver parameters have no explicit type annotation. The type is implicitly
    // the implementing concrete type and requirements cannot carry defaults.
    let type_annotation = ParsedTypeRef::This { span: member_span };

    SignatureMemberSyntax {
        id: full_name,
        value_mode,
        kind: SignatureMemberKind::DeclaredType(type_annotation),
        default: None,
        span: member_span,
    }
}

/// Capture a default without consuming its enclosing head's arrow, colon or closer.
fn collect_member_default_range(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    member_context: SignatureMemberContext,
    runs: &mut Vec<TokenRange>,
) -> SignatureMemberParseResult<TokenRange> {
    // A member/EOF boundary before any expression token is a missing default, not an empty
    // one, so report it here rather than letting a newline reach the infrastructure lane.
    token_stream.skip_newlines();
    let first = token_stream.current_tag();
    if member_context.ends_default(first)
        || matches!(
            first,
            TokenTag::COMMA | TokenTag::NEWLINE | TokenTag::END | TokenTag::EOF
        )
    {
        return Err(names_declarations::invalid_signature_member(
            InvalidSignatureMemberReason::MissingDefaultValue,
            current_source_span(token_stream),
        )
        .into());
    }

    let start = token_stream.canonical_cursor().position();
    let mut depth = NestingDepth::default();
    let callable = true;
    let mut run_start = start;
    let mut first_run = None;
    let mut previous = None;
    let mut control_header = None;
    let mut inline_if_elses = 0usize;

    while let Some(current) = token_stream.current_token_ref() {
        let tag = current.tag();
        if tag == TokenTag::EOF {
            if depth.is_top_level() {
                break;
            }
            let cursor = token_stream.canonical_cursor();
            return Err(unclosed_delimiter_eof_diagnostic(
                innermost_unclosed_delimiter(cursor.source_tokens(), start, cursor.position()),
                Some(current.source_span()),
                None,
                string_table,
            )
            .into());
        }

        if depth.is_top_level() {
            if tag == TokenTag::COMMA
                || member_context.ends_default(tag)
                || (member_context.is_callback()
                    && is_wrong_callback_closer(tag)
                    && !(tag == TokenTag::TYPE_PARAMETER_BRACKET && control_header.is_some()))
            {
                break;
            }
            // The marker completes no operand, so nothing below would stop at it.
            if let Some(misplaced) =
                documentation::misplaced_documentation(tag, Some(current.source_span()))
            {
                return Err(misplaced.into());
            }

            if callable {
                let cursor = token_stream.canonical_cursor();
                if previous.is_some_and(completes_default_operand)
                    && control_header.is_none()
                    && !(previous == Some(TokenTag::PATH)
                        && tag == TokenTag::SYMBOL
                        && scanned_symbol_is_qualified_selection(
                            TokenFactView::from_source(cursor.source_tokens()),
                            cursor.position().index(),
                        ))
                    && !continues_completed_default(tag, cursor, inline_if_elses > 0)
                {
                    if tag == TokenTag::MUST && member_context.braced() {
                        return Err(misplaced_head_constraint(token_stream, string_table));
                    }
                    return Err(token_lexical::expected_token_from_projections(
                        DiagnosticToken::from_static_tag(TokenTag::COMMA),
                        current_diagnostic_token(token_stream, string_table)?,
                        Some(current.source_span()),
                    )
                    .into());
                }

                // Inline heads may own capture pipes. Braced bodies own all punctuation below
                // this depth without a second control grammar in the default scanner.
                match tag {
                    TokenTag::IF | TokenTag::CATCH => control_header = Some(tag),
                    TokenTag::THEN => {
                        if control_header.take() == Some(TokenTag::IF) {
                            inline_if_elses += 1;
                        }
                    }
                    TokenTag::OPEN_CURLY => control_header = None,
                    TokenTag::ELSE => inline_if_elses = inline_if_elses.saturating_sub(1),
                    _ => {}
                }
            }
        }

        if callable && tag == TokenTag::NEWLINE && !depth.in_brace_or_bracket() {
            record_default_run(
                &mut first_run,
                runs,
                current.source(),
                run_start,
                current.index(),
            );
            run_start = TokenIndex::from_raw(current.index().raw() + 1);
        }
        if tag != TokenTag::NEWLINE {
            previous = Some(tag);
        }
        depth.step_tag(tag);
        token_stream.advance();
    }

    let end = token_stream.canonical_cursor().position();
    if run_start != start {
        record_default_run(
            &mut first_run,
            runs,
            token_stream.canonical_cursor().source_tokens().source(),
            run_start,
            end,
        );
    }
    let range = TokenRange::try_new_for(
        token_stream.canonical_cursor().source_tokens(),
        start,
        end,
    )
    .map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!(
                "signature member default range exceeded its canonical source owner: {error:?}",
            ),
        ))
    })?;
    if range.is_empty() {
        let span = current_source_span(token_stream);
        let Some(found) = current_diagnostic_token(token_stream, string_table)? else {
            return Err(token_lexical::unexpected_end_of_file(None, span).into());
        };
        return Err(token_lexical::unexpected_token_from_tag(found, span).into());
    }

    Ok(first_run.unwrap_or(range))
}

fn record_default_run(
    first_run: &mut Option<TokenRange>,
    runs: &mut Vec<TokenRange>,
    source: SourceId,
    start: TokenIndex,
    end: TokenIndex,
) {
    if start < end {
        let range = TokenRange::new(source, start, end).expect("scanned default run is ordered");
        if let Some(first) = first_run.take() {
            runs.extend([first, range]);
        } else if runs.is_empty() {
            *first_run = Some(range);
        } else {
            runs.push(range);
        }
    }
}

fn advance_to_non_newline(cursor: &mut TokenCursor<'_>) -> Option<TokenTag> {
    while let Some(token) = cursor.advance() {
        if token.tag() != TokenTag::NEWLINE {
            return Some(token.tag());
        }
    }
    None
}

fn completes_default_operand(tag: TokenTag) -> bool {
    // A file path is a complete value here. The lexer's expression-end classification
    // deliberately has a different job: recognising operator spellings and spacing.
    tag == TokenTag::PATH || tag.can_end_expression()
}

fn continues_completed_default(
    tag: TokenTag,
    mut cursor: TokenCursor<'_>,
    inline_if_needs_else: bool,
) -> bool {
    match tag {
        TokenTag::SYMBOL => {
            cursor.advance();
            advance_to_non_newline(&mut cursor) == Some(TokenTag::BANG)
        }
        TokenTag::ELSE => inline_if_needs_else,
        TokenTag::NEWLINE
        | TokenTag::OPEN_PARENTHESIS
        | TokenTag::DOT
        | TokenTag::DOUBLE_COLON
        | TokenTag::BANG
        | TokenTag::QUESTION_MARK
        | TokenTag::CATCH
        | TokenTag::AS => true,
        _ => tag.is_binary_expression_operator() || tag.is_assignment_operator(),
    }
}

fn close_signature_head(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    opening: SourceSpan,
) -> SignatureMemberParseResult<SourceSpan> {
    let closing = match token_stream.current_token_ref() {
        Some(token) if token.tag() == TokenTag::CLOSE_CURLY => token.source_span(),
        Some(token) if token.tag() != TokenTag::EOF => {
            return Err(token_lexical::missing_closing_delimiter(
                string_table.intern("}"),
                Some(token.source_span()),
            )
            .with_label(
                Some(opening),
                Some(LabelDraftMessage::UnclosedDelimiterStartsHere),
            )
            .into());
        }
        _ => {
            return Err(unclosed_delimiter_eof_diagnostic(
                Some(UnclosedDelimiter::Brace(opening)),
                current_source_span(token_stream),
                None,
                string_table,
            )
            .into());
        }
    };
    token_stream.advance();
    Ok(closing)
}

/// Parse a bodyless trait method at its opening brace, leaving the next member to the trait.
pub(crate) fn parse_trait_requirement_signature_syntax(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    method_path: PathId,
    path_fork: &mut PathInternerFork,
    pending_defaults: &mut Vec<PendingSignatureDefault>,
) -> SignatureMemberParseResult<FunctionSignatureSyntax> {
    let opening = token_stream.current_span().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "trait method opener has no source span",
        )
    })?;
    token_stream.advance();
    let constraints = parse_head_constraints(token_stream, string_table)?;
    let mut outputs = SignatureMemberParseOutputs {
        path_fork,
        pending_defaults,
        has_defaults: false,
        untyped_field_reference: None,
    };
    let parameters = parse_signature_members_syntax(
        token_stream,
        string_table,
        &mut outputs,
        SignatureMemberContext::TraitRequirement,
        method_path,
        0,
    )?;
    let has_defaults = outputs.has_defaults;

    let return_contract = if token_stream.current_tag() == TokenTag::ARROW {
        parse_return_contract_syntax(
            token_stream,
            string_table,
            ReturnContractEnd::TraitRequirement,
        )?
    } else {
        FunctionReturnContractSyntax::Returns(Vec::new())
    };

    close_signature_head(token_stream, string_table, opening)?;
    Ok(FunctionSignatureSyntax {
        constraints,
        parameters,
        return_contract,
        evaluation: CallableEvaluation::Runtime,
        has_defaults,
    })
}

/// Report a missing return type when the token after an authored `->` cannot start one.
///
/// Head-internal newlines are whitespace.
fn missing_return_type_after_arrow(
    token_stream: &DeclarationCursor<'_>,
    reason: InvalidFunctionSignatureReason,
) -> Option<DiagnosticDraft> {
    match token_stream.current_tag() {
        TokenTag::COLON
        | TokenTag::CLOSE_CURLY
        | TokenTag::NEWLINE
        | TokenTag::END
        | TokenTag::EOF => Some(generics_traits_api::invalid_function_signature(
            reason,
            current_source_span(token_stream),
        )),
        _ => None,
    }
}

/// Token that closes an authored return contract.
///
/// Functions consume their colon. Head-only signatures leave their brace for its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReturnContractEnd {
    FunctionBody,
    Callback { trait_local: bool },
    TraitRequirement,
}

impl ReturnContractEnd {
    fn ends_head_only_results(self, tag: TokenTag) -> bool {
        self != Self::FunctionBody
            && (tag == TokenTag::CLOSE_CURLY || callback_head_interrupted(tag))
    }
}

/// Parse the whole return contract after an authored `->`.
///
/// ENTRY INVARIANT: the stream is positioned on the `->` arrow.
/// EXIT INVARIANT: a function consumes its `:`; callbacks and trait requirements leave their
///                 boundary token for their callers.
fn parse_return_contract_syntax(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    end: ReturnContractEnd,
) -> SignatureMemberParseResult<FunctionReturnContractSyntax> {
    token_stream.advance(); // past ->
    token_stream.skip_newlines();

    if matches!(end, ReturnContractEnd::Callback { .. })
        && callback_head_interrupted(token_stream.current_tag())
    {
        // The slot can label the missing closer with its own opening brace.
        return Ok(FunctionReturnContractSyntax::default());
    }
    if token_stream.current_tag() == TokenTag::BANG {
        token_stream.advance();
        token_stream.skip_newlines();
        return finish_never_return_contract(token_stream, string_table, end);
    }

    let missing_type_reason = match end {
        ReturnContractEnd::FunctionBody | ReturnContractEnd::Callback { .. } => {
            InvalidFunctionSignatureReason::MissingReturnType
        }
        ReturnContractEnd::TraitRequirement => {
            InvalidFunctionSignatureReason::MissingTraitRequirementReturnType
        }
    };
    if !matches!(end, ReturnContractEnd::Callback { .. })
        && let Some(diagnostic) = missing_return_type_after_arrow(token_stream, missing_type_reason)
    {
        return Err(diagnostic.into());
    }

    let type_context = match end {
        ReturnContractEnd::FunctionBody | ReturnContractEnd::Callback { trait_local: false } => {
            TypeAnnotationContext::SignatureReturn
        }
        ReturnContractEnd::Callback { trait_local: true } | ReturnContractEnd::TraitRequirement => {
            TypeAnnotationContext::TraitRequirement
        }
    };

    let mut return_slots = Vec::new();
    loop {
        if matches!(end, ReturnContractEnd::Callback { .. })
            && token_stream.current_tag() == TokenTag::COLON
        {
            return Err(super::declaration_shell_token_error(token_stream, string_table)?.into());
        }
        if token_stream.current_tag() == TokenTag::BANG {
            return Err(never_cannot_combine(token_stream, string_table));
        }
        if token_stream.current_tag() == TokenTag::MUST {
            return Err(misplaced_head_constraint(token_stream, string_table));
        }

        return_slots.push(parse_value_return_type_syntax(
            token_stream,
            string_table,
            type_context,
            TypeLineBreaks::Whitespace,
        )?);
        token_stream.skip_newlines();

        let boundary = token_stream.current_tag();
        if boundary == TokenTag::COMMA {
            let comma_span = current_source_span(token_stream);
            token_stream.advance();
            token_stream.skip_newlines();
            match (end, token_stream.current_tag()) {
                (ReturnContractEnd::FunctionBody, TokenTag::COLON) => break,
                (_, tag) if end.ends_head_only_results(tag) => break,
                (
                    ReturnContractEnd::FunctionBody,
                    TokenTag::END | TokenTag::EOF | TokenTag::CLOSE_CURLY,
                ) => return Err(missing_colon_after_returns(token_stream)),
                (_, TokenTag::NEWLINE | TokenTag::END | TokenTag::EOF | TokenTag::CLOSE_CURLY) => {
                    return Err(token_lexical::unexpected_trailing_comma(comma_span).into());
                }
                _ => continue,
            }
        }

        match boundary {
            TokenTag::MUST => {
                return Err(misplaced_head_constraint(token_stream, string_table));
            }
            TokenTag::SYMBOL
                if token_stream
                    .current_string_id_in(string_table)
                    .map_err(HeaderParseFailure::Infrastructure)?
                    .is_some_and(|symbol| string_table.resolve(symbol) == "where") =>
            {
                return Err(generics_traits_api::invalid_function_signature(
                    InvalidFunctionSignatureReason::GenericWhereConstraintsUnsupported,
                    current_source_span(token_stream),
                )
                .into());
            }
            TokenTag::COLON if end == ReturnContractEnd::FunctionBody => break,
            tag if end.ends_head_only_results(tag) => break,
            TokenTag::COLON if end != ReturnContractEnd::FunctionBody => {
                return Err(
                    super::declaration_shell_token_error(token_stream, string_table)?.into(),
                );
            }
            TokenTag::EOF | TokenTag::END | TokenTag::CLOSE_CURLY
                if end == ReturnContractEnd::FunctionBody =>
            {
                return Err(missing_colon_after_returns(token_stream));
            }
            TokenTag::ARROW => {
                return Err(generics_traits_api::invalid_function_signature(
                    InvalidFunctionSignatureReason::UnexpectedArrowInReturns,
                    current_source_span(token_stream),
                )
                .into());
            }
            unexpected => {
                if let Some(misplaced) = documentation::misplaced_documentation(
                    unexpected,
                    current_source_span(token_stream),
                ) {
                    return Err(misplaced.into());
                }
                let found =
                    current_diagnostic_token(token_stream, string_table)?.ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::HeaderParsing,
                            "signature diagnostic requested without a current token",
                        )
                    })?;
                if end != ReturnContractEnd::FunctionBody {
                    return Err(token_lexical::expected_token_from_projections(
                        DiagnosticToken::from_static_tag(TokenTag::COMMA),
                        Some(found),
                        current_source_span(token_stream),
                    )
                    .into());
                }
                return Err(generics_traits_api::invalid_function_signature(
                    InvalidFunctionSignatureReason::MissingCommaOrColon { found },
                    current_source_span(token_stream),
                )
                .into());
            }
        }
    }

    if end == ReturnContractEnd::FunctionBody {
        token_stream.advance(); // past the head/body colon
    }
    validate_return_slots_syntax(&return_slots)?;
    Ok(FunctionReturnContractSyntax::Returns(return_slots))
}

fn missing_colon_after_returns(token_stream: &DeclarationCursor<'_>) -> HeaderParseFailure {
    generics_traits_api::invalid_function_signature(
        InvalidFunctionSignatureReason::MissingColonAfterReturns,
        current_source_span(token_stream),
    )
    .into()
}

/// Finish a whole Never contract after the bare `!` has been consumed.
///
/// WHAT: accepts only the terminator the owning signature spelling allows.
/// WHY: `-> !` is a whole contract. A following success type, error slot, optional suffix or
///      second `!` must be rejected as a combination instead of being parsed as another slot.
fn finish_never_return_contract(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    end: ReturnContractEnd,
) -> SignatureMemberParseResult<FunctionReturnContractSyntax> {
    match (end, token_stream.current_tag()) {
        (_, tag) if end.ends_head_only_results(tag) => Ok(FunctionReturnContractSyntax::Never),
        (ReturnContractEnd::Callback { .. }, TokenTag::COLON) => {
            Err(super::declaration_shell_token_error(token_stream, string_table)?.into())
        }
        (ReturnContractEnd::FunctionBody, TokenTag::COLON) => {
            token_stream.advance();
            Ok(FunctionReturnContractSyntax::Never)
        }
        (_, TokenTag::MUST) => Err(misplaced_head_constraint(token_stream, string_table)),
        (
            ReturnContractEnd::FunctionBody,
            TokenTag::CLOSE_CURLY | TokenTag::END | TokenTag::EOF,
        ) => Err(missing_colon_after_returns(token_stream)),
        _ => Err(never_cannot_combine(token_stream, string_table)),
    }
}

/// Build the targeted diagnostic for syntax attached to a whole Never contract.
fn never_cannot_combine(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> HeaderParseFailure {
    match current_diagnostic_token(token_stream, string_table) {
        Ok(Some(found)) => generics_traits_api::invalid_function_signature(
            InvalidFunctionSignatureReason::NeverCannotCombine { found },
            current_source_span(token_stream),
        )
        .into(),
        Ok(None) => {
            token_lexical::unexpected_end_of_file(None, current_source_span(token_stream)).into()
        }
        Err(failure) => failure,
    }
}

fn parse_value_return_type_syntax(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
    type_context: TypeAnnotationContext,
    line_breaks: TypeLineBreaks,
) -> SignatureMemberParseResult<ReturnSlotSyntax> {
    let span = current_source_span(token_stream);
    let type_annotation =
        parse_type_annotation_cursor(token_stream, type_context, string_table, line_breaks)?;
    if line_breaks == TypeLineBreaks::Whitespace {
        token_stream.skip_newlines();
    }

    if parsed_type_ref_is_void(&type_annotation, string_table) {
        return Err(generics_traits_api::invalid_function_signature(
            InvalidFunctionSignatureReason::VoidNotAllowed,
            span,
        )
        .into());
    }

    let channel = if token_stream.current_tag() == TokenTag::BANG {
        token_stream.advance();
        ReturnChannelSyntax::Error
    } else {
        ReturnChannelSyntax::Success
    };

    Ok(ReturnSlotSyntax {
        value: FunctionReturnSyntax {
            type_annotation,
            span,
        },
        channel,
    })
}

fn validate_return_slots_syntax(returns: &[ReturnSlotSyntax]) -> SignatureMemberParseResult<()> {
    let mut errors = returns
        .iter()
        .enumerate()
        .filter(|(_, slot)| slot.channel == ReturnChannelSyntax::Error);
    let Some((index, first)) = errors.next() else {
        return Ok(());
    };
    if let Some((_, duplicate)) = errors.next() {
        return Err(generics_traits_api::invalid_function_signature(
            InvalidFunctionSignatureReason::MultipleErrorReturnSlots,
            duplicate.value.span,
        )
        .with_label(
            first.value.span,
            Some(LabelDraftMessage::PreviousDeclaration),
        )
        .into());
    }
    if index + 1 != returns.len() {
        return Err(generics_traits_api::invalid_function_signature(
            InvalidFunctionSignatureReason::ErrorSlotNotLast,
            first.value.span,
        )
        .into());
    }
    Ok(())
}

fn parsed_type_ref_is_void(type_ref: &ParsedTypeRef, string_table: &StringTable) -> bool {
    matches!(
        type_ref,
        ParsedTypeRef::Named { name, .. } if string_table.resolve(*name) == "Void"
    )
}

fn current_source_span(token_stream: &DeclarationCursor<'_>) -> Option<SourceSpan> {
    token_stream.current_span()
}
#[cfg(test)]
#[path = "tests/signature_member_duplicate_tests.rs"]
mod signature_member_duplicate_tests;
#[cfg(test)]
#[path = "tests/signature_return_contract_tests.rs"]
mod signature_return_contract_tests;
