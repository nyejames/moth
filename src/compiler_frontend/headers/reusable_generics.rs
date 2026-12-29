//! Retained file-local generic candidates and the completed binding facts.
//!
//! A bare RHS cannot be classified by the preparation walk: a trait may be declared later
//! or selected from a completed provider interface. Ordinary entry reads remain runtime syntax.

use super::binding_environment::{FileVisibility, HeaderBindingEnvironment};
use super::types::{FileRole, Header, HeaderKind, RetainedDocument, SourceTokenOwners};
use crate::compiler_frontend::builtins::casts::traits::is_core_cast_trait_name;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    names_declarations, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, CompilerStage, DiagnosticDraft, InvalidDeclarationReason,
};
use crate::compiler_frontend::datatypes::generic_parameters::{GenericLimit, NumericFamily};
use crate::compiler_frontend::module_metadata::DocumentationTarget;
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::style_directives::{
    PrefixAnnotation, PrefixAnnotationKind, PreparedEntryRun, SourceDirectiveKind,
    SourceDirectiveOperand,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathIdRemap, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap, StringTable};
use crate::compiler_frontend::tokenizer::tokens::{TokenCursor, TokenIndex, TokenRange, TokenTag};
use crate::compiler_frontend::traits::environment::DISPLAYABLE_TRAIT_NAME;
use crate::compiler_frontend::utilities::token_scan::logical_line_continues;
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReusableGenericDeclaration {
    pub(crate) name: StringId,
    pub(crate) span: SourceSpan,
    pub(crate) limit_span: SourceSpan,
    pub(crate) limit: ReusableGenericLimit,
}

pub(crate) type ReusableGenericLimit = GenericLimit<StringId>;

pub(crate) fn classify_named_limit(
    name: StringId,
    visibility: &FileVisibility,
    string_table: &StringTable,
) -> Option<ReusableGenericLimit> {
    let spelling = string_table.resolve(name);
    if let Some(family) = NumericFamily::from_name(spelling) {
        return Some(ReusableGenericLimit::Numeric(family));
    }
    is_visible_trait(name, visibility, string_table).then_some(ReusableGenericLimit::Trait {
        identity: name,
        direct: false,
    })
}

pub(super) fn is_visible_trait(
    name: StringId,
    visibility: &FileVisibility,
    strings: &StringTable,
) -> bool {
    if visibility.visible_trait_names.contains_key(&name) {
        return true;
    }
    let spelling = strings.resolve(name);
    // Implicit core contracts are a fallback, just as in type resolution. Unlike
    // reserved cast traits, DISPLAYABLE can also name an ordinary visible type.
    is_core_cast_trait_name(spelling)
        || (spelling == DISPLAYABLE_TRAIT_NAME
            && !visibility.visible_source_names.contains_key(&name)
            && !visibility.visible_type_alias_names.contains_key(&name)
            && !visibility.visible_external_symbols.contains_key(&name))
}

#[derive(Clone, Debug, Default)]
pub(super) struct PreparedReusableGenerics {
    pub(super) candidates: Vec<ReusableGenericCandidate>,
    pub(super) other_runtime: Option<(TokenIndex, SourceSpan)>,
    /// The first duplicate ordinary header when an earlier candidate could
    /// change the two reported sites. Binding decides whether it did.
    pub(super) duplicate_header: Option<(StringId, SourceSpan, SourceSpan)>,
    /// The original ordered entry ranges, waiting for candidates to settle before registration.
    pub(super) entry_ranges: Option<Vec<TokenRange>>,
}

#[derive(Clone, Debug)]
pub(super) struct ReusableGenericCandidate {
    pub(super) name: StringId,
    pub(super) span: SourceSpan,
    pub(super) limit: CandidateLimit,
    /// A same-file header already owned this name when the candidate was read.
    /// Binding cannot resolve extended byte spans to recover authored order.
    pub(super) follows_header: bool,
    pub(super) modifier: Option<SourceSpan>,
    /// The statement and its prefixes in the tentative body, if this syntax can be a value binding.
    pub(super) statement: Option<TokenRange>,
    pub(super) prefix_range: Option<TokenRange>,
    pub(super) annotations: Vec<PrefixAnnotation>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum CandidateLimit {
    Unrestricted {
        span: SourceSpan,
    },
    Name {
        name: StringId,
        span: SourceSpan,
        separator: Option<SourceSpan>,
    },
}

impl CandidateLimit {
    pub(super) fn empty_braces(mut cursor: TokenCursor<'_>) -> Option<(Self, TokenIndex)> {
        while cursor
            .current()
            .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
        {
            cursor.advance();
        }
        let opener = cursor.advance()?;
        if opener.tag() != TokenTag::OPEN_CURLY {
            return None;
        }
        while cursor
            .current()
            .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
        {
            cursor.advance();
        }
        (cursor.advance()?.tag() == TokenTag::CLOSE_CURLY).then(|| {
            (
                Self::Unrestricted {
                    span: opener.source_span(),
                },
                cursor.position(),
            )
        })
    }

    pub(super) fn from_single_token(
        source: &crate::compiler_frontend::tokenizer::tokens::SourceTokens,
        range: TokenRange,
    ) -> Option<Self> {
        if range.len() != 1 {
            return None;
        }
        // The declaration shell built the initializer range against this source.
        let token = source
            .token(range.start())
            .expect("a retained initializer belongs to its source");
        if token.tag() != TokenTag::SYMBOL {
            return None;
        }
        Some(Self::Name {
            name: token.string_id()?,
            span: token.source_span(),
            separator: None,
        })
    }

    /// A bare name ends at the logical statement boundary. The excluded limit separators are
    /// retained for diagnosis only if the name does resolve as a limit.
    pub(super) fn named_at(mut cursor: TokenCursor<'_>) -> Option<(Self, TokenIndex)> {
        while cursor
            .current()
            .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
        {
            cursor.advance();
        }
        let token = cursor.advance()?;
        if token.tag() != TokenTag::SYMBOL {
            return None;
        }
        let name = token.string_id()?;
        let end = cursor.position();
        let mut next = cursor.current()?;
        if next.tag() == TokenTag::NEWLINE {
            while cursor
                .current()
                .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
            {
                cursor.advance();
            }
            if let Some(follower) = cursor.current()
                && logical_line_continues(Some(token.tag()), Some(follower.tag()))
            {
                next = follower;
            }
        }
        let separator = match next.tag() {
            TokenTag::NEWLINE | TokenTag::EOF | TokenTag::END => None,
            TokenTag::COMMA | TokenTag::AND | TokenTag::OR => Some(next.source_span()),
            _ => return None,
        };
        Some((
            Self::Name {
                name,
                span: token.source_span(),
                separator,
            },
            end,
        ))
    }
}

impl ReusableGenericCandidate {
    pub(super) fn declaration(
        &self,
        visibility: &FileVisibility,
        string_table: &StringTable,
    ) -> Option<ReusableGenericDeclaration> {
        let (limit, limit_span) = match self.limit {
            CandidateLimit::Unrestricted { span } => (ReusableGenericLimit::Unrestricted, span),
            CandidateLimit::Name { name, span, .. } => {
                (classify_named_limit(name, visibility, string_table)?, span)
            }
        };
        Some(ReusableGenericDeclaration {
            name: self.name,
            span: self.span,
            limit_span,
            limit,
        })
    }

    pub(super) fn is_bound(&self, visibility: &FileVisibility) -> bool {
        visibility
            .reusable_generics
            .get(&self.name)
            .is_some_and(|declaration| declaration.span == self.span)
    }

    pub(super) fn diagnostic(&self, file_role: FileRole) -> Option<DiagnosticDraft> {
        let (reason, span) = if let Some(span) = self.modifier {
            (InvalidDeclarationReason::GenericRequiresEquals, span)
        } else if let CandidateLimit::Name {
            separator: Some(span),
            ..
        } = self.limit
        {
            (InvalidDeclarationReason::GenericRequiresSingleLimit, span)
        } else if file_role == FileRole::ConfigBootstrap {
            (
                InvalidDeclarationReason::GenericRequiresFileScope,
                self.span,
            )
        } else if let Some(export) = self
            .annotations
            .iter()
            .find(|prefix| prefix.is_directive(SourceDirectiveKind::Export))
        {
            (InvalidDeclarationReason::GenericMustBePrivate, export.span)
        } else {
            return self.annotations.iter().find_map(|annotation| {
                if matches!(annotation.kind, PrefixAnnotationKind::Documentation { .. }) {
                    None
                } else {
                    Some(annotation.wrong_target())
                }
            });
        };
        Some(names_declarations::invalid_declaration(
            reason,
            Some(self.name),
            Some(span),
        ))
    }

    pub(super) fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.name = remap.get(self.name);
        if let CandidateLimit::Name { name, .. } = &mut self.limit {
            *name = remap.get(*name);
        }
        for annotation in &mut self.annotations {
            annotation.remap_string_ids(remap);
        }
    }

    pub(super) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        for annotation in &mut self.annotations {
            if let PrefixAnnotationKind::Directive {
                operand: SourceDirectiveOperand::PublicRoute(route),
                ..
            } = &mut annotation.kind
            {
                route.path = remap.get(route.path);
            }
        }
    }

    pub(super) fn rebind_source_identity(&mut self, source: SourceId) {
        let remap_span = |span: &mut SourceSpan| *span = SourceSpan::new(source, span.local());
        remap_span(&mut self.span);
        if let Some(span) = &mut self.modifier {
            remap_span(span);
        }
        match &mut self.limit {
            CandidateLimit::Unrestricted { span } => remap_span(span),
            CandidateLimit::Name {
                span, separator, ..
            } => {
                remap_span(span);
                if let Some(span) = separator {
                    remap_span(span);
                }
            }
        }
        if let Some(statement) = &mut self.statement {
            *statement = statement.rebind_source(source);
        }
        if let Some(prefix) = &mut self.prefix_range {
            *prefix = prefix.rebind_source(source);
        }
        for annotation in &mut self.annotations {
            annotation.rebind_source_identity(source);
            if let PrefixAnnotationKind::Directive {
                operand: SourceDirectiveOperand::PublicRoute(route),
                ..
            } = &mut annotation.kind
            {
                remap_span(&mut route.span);
            }
        }
    }
}

/// Strip resolved metadata from the tentative entry body without reading its tokens again.
/// Candidate ranges are in authored order and never overlap. Only files with excluded ranges
/// need to rebuild a segmented body; ordinary entry bindings retain their original ranges.
pub(super) fn finish_reusable_generic_headers(
    syntax: FxHashMap<PathId, PreparedReusableGenerics>,
    headers: &mut [Header],
    binding_environment: &HeaderBindingEnvironment,
    owners: &mut SourceTokenOwners,
    documents: &mut Vec<RetainedDocument>,
    path_fork: &mut PathInternerFork,
) -> Result<(), super::HeaderParseFailure> {
    let mut excluded = Vec::new();
    let document_count = documents.len();
    for (file, syntax) in syntax {
        let visibility = binding_environment.visibility_for(&file)?;
        excluded.clear();
        let mut ordinary_entry_prefixes = Vec::new();
        for candidate in syntax.candidates {
            if !candidate.is_bound(visibility) {
                if let Some(range) = candidate.prefix_range {
                    ordinary_entry_prefixes.push(PreparedEntryRun {
                        range,
                        annotations: candidate.annotations,
                    });
                }
                continue;
            }
            excluded.extend(candidate.statement);
            for annotation in candidate.annotations {
                if let PrefixAnnotationKind::Documentation { template } = annotation.kind {
                    let path = path_fork
                        .try_intern_child(file, candidate.name)
                        .ok_or_else(|| {
                            token_lexical::compiler_capacity_exceeded(
                                CapacityResource::PathNodes,
                                Some(candidate.span),
                            )
                        })?;
                    documents.push(RetainedDocument {
                        template,
                        target: DocumentationTarget::Declaration(path),
                    });
                }
            }
        }
        let Some(ranges) = syntax.entry_ranges else {
            continue;
        };
        let start = headers
            .iter_mut()
            .find(|header| {
                header.declaration_path == file
                    && matches!(header.kind, HeaderKind::StartFunction { .. })
            })
            .ok_or_else(invalid_entry_ranges)?;
        let source = start.tokens.source();
        let owner = owners.get_mut(&source).ok_or_else(invalid_entry_ranges)?;
        let retained = if excluded.is_empty() {
            ranges
        } else {
            remove_generic_ranges(source, ranges, &excluded)?
        };
        start.token_sequence = Some(owner.register_token_sequence(&retained)?);
        owner.freeze_token_sequences()?;
        if !ordinary_entry_prefixes.is_empty()
            && let HeaderKind::StartFunction { runs } = &mut start.kind
        {
            runs.append(&mut ordinary_entry_prefixes);
            runs.sort_by_key(|run| run.range.start());
        }
    }
    if documents.len() != document_count {
        documents.sort_by_key(|document| {
            (
                document.template.source().index(),
                document.template.start(),
            )
        });
    }
    Ok(())
}

fn remove_generic_ranges(
    source: SourceId,
    ranges: Vec<TokenRange>,
    excluded: &[TokenRange],
) -> Result<Vec<TokenRange>, InfrastructureFailure> {
    let mut retained = Vec::with_capacity(ranges.len() + excluded.len());
    let mut holes = excluded.iter().peekable();
    for range in ranges {
        let mut cursor = range.start();
        while let Some(hole) = holes.next_if(|hole| hole.start() < range.end()) {
            if hole.start() < cursor || hole.end() > range.end() {
                return Err(invalid_entry_ranges());
            }
            if cursor != hole.start() {
                retained.push(
                    TokenRange::new(source, cursor, hole.start())
                        .ok_or_else(invalid_entry_ranges)?,
                );
            }
            cursor = hole.end();
        }
        if cursor != range.end() {
            retained.push(
                TokenRange::new(source, cursor, range.end()).ok_or_else(invalid_entry_ranges)?,
            );
        }
    }
    if holes.next().is_some() {
        return Err(invalid_entry_ranges());
    }
    Ok(retained)
}

fn invalid_entry_ranges() -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::HeaderParsing,
        "reusable declaration range escaped its retained entry body",
    )
}
