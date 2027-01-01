//! Per-file header parser state and output assembly.
//!
//! WHAT: owns the accumulators used while one token stream is split into declaration headers,
//! dependency records, const-fragment metadata, and source ranges for the entry body.
//! WHY: keeping mutable file-local state behind one owner lets `file_parser` read as the
//! high-level header-state machine instead of a long list of unrelated vectors and counters.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::declaration_syntax::signature_members::PendingSignatureDefault;
use crate::compiler_frontend::headers::reusable_generics::PreparedReusableGenerics;
use crate::compiler_frontend::headers::types::{
    DependencySelection, FileFrontendPrepareError, FileFrontendPrepareOutput, FileRole, Header,
    HeaderKind, PreparedFilePathSyntax, ReceiverMethodSelection, RetainedDependencyClause,
    RetainedDocument, SourceTokenOwner, TopLevelConstFragment,
};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxTable;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::PreparedEntryRun;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenRange, TokenRef, TokenTag,
};
use crate::projects::settings::{
    MINIMUM_LIKELY_DECLARATIONS, TOKEN_TO_DECLARATION_RATIO, TOKEN_TO_HEADER_RATIO,
};
use rustc_hash::FxHashMap;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Mutable parser state for one source file during header splitting.
///
/// WHAT: groups every accumulator whose lifetime is exactly one file parse.
/// WHY: these values are consumed together when building the per-file output, and keeping them
/// together makes branch handlers explicit about which state they mutate.
pub(super) struct HeaderFileParseState {
    pub(super) headers: Vec<Header>,
    pub(super) pending_defaults: Vec<(usize, Vec<PendingSignatureDefault>)>,
    pub(super) encountered_symbols: HashMap<StringId, SourceSpan>,
    /// Receiver methods by declaration path. They reserve no ordinary name.
    pub(super) receiver_method_spans: FxHashMap<PathId, SourceSpan>,
    /// Statement heads already seen in the implicit root `start` body.
    ///
    /// WHAT: every top-level executable statement head keeps its token run under one header.
    /// WHY: repeated statements with the same head must not emit a second start header.
    pub(super) start_body_symbols: HashSet<StringId>,
    /// Names and authored spans of bindings introduced by the implicit root `start` body.
    ///
    /// WHAT: only a top-level runtime assignment records an entry here.
    /// WHY: constant contexts need to explain that such a name exists at runtime only, so the
    ///      declaration span travels with the name into file visibility.
    pub(super) start_body_binding_spans: FxHashMap<StringId, SourceSpan>,
    /// Source-local token runs retained for the active root's implicit `start` body.
    pub(super) start_body_ranges: Vec<TokenRange>,
    pub(super) entry_runs: Vec<PreparedEntryRun>,
    /// Documentation of this file and its declarations, in source order.
    pub(super) documents: Vec<RetainedDocument>,
    /// The `--` of the documentation that describes this file, for a repeat to cite.
    pub(super) file_documentation_marker: Option<SourceSpan>,
    pub(super) first_runtime_token: Option<(TokenIndex, SourceSpan)>,
    pub(super) reusable_generic_syntax: PreparedReusableGenerics,
    pub(super) file_dependency_clauses: Vec<RetainedDependencyClause>,
    pub(super) dependency_selections: Vec<DependencySelection>,
    pub(super) receiver_method_selections: Vec<ReceiverMethodSelection>,
    /// Ordinal of the next authored dependency clause in this file.
    ///
    /// WHAT: one `DependencyShellId` per authored clause regardless of selected leaf count;
    ///       every authored clause keeps its own retained shell.
    pub(super) dependency_clause_count: usize,
    pub(super) top_level_const_fragments: Vec<TopLevelConstFragment>,
    pub(super) runtime_fragment_count: usize,
    pub(super) const_template_count: usize,
    pub(super) token_count: usize,
}

impl HeaderFileParseState {
    pub(super) fn new(token_count: usize) -> Self {
        Self {
            headers: Vec::with_capacity(token_count / TOKEN_TO_HEADER_RATIO),
            pending_defaults: Vec::new(),
            encountered_symbols: HashMap::with_capacity(
                MINIMUM_LIKELY_DECLARATIONS + (token_count / TOKEN_TO_DECLARATION_RATIO),
            ),
            receiver_method_spans: FxHashMap::default(),
            start_body_symbols: HashSet::new(),
            start_body_binding_spans: FxHashMap::default(),
            start_body_ranges: Vec::new(),
            entry_runs: Vec::new(),
            documents: Vec::new(),
            file_documentation_marker: None,
            first_runtime_token: None,
            reusable_generic_syntax: PreparedReusableGenerics::default(),
            file_dependency_clauses: Vec::new(),
            dependency_selections: Vec::new(),
            receiver_method_selections: Vec::new(),
            dependency_clause_count: 0,
            top_level_const_fragments: Vec::new(),
            runtime_fragment_count: 0,
            const_template_count: 0,
            token_count,
        }
    }

    pub(super) fn record_start_body_token_ref(
        &mut self,
        token: TokenRef<'_>,
    ) -> Result<(), InfrastructureFailure> {
        let start = token.index();
        let end = TokenIndex::try_from_index(start.index().checked_add(1).ok_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::HeaderParsing,
                "start-body token index overflowed its source range",
            )
        })?)
        .ok_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::HeaderParsing,
                "start-body token end exceeded its checked domain",
            )
        })?;
        let range = TokenRange::new(token.source(), start, end).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::HeaderParsing,
                "start-body token range was reversed",
            )
        });
        self.record_start_body_range(range);
        self.observe_start_body_token_ref(token);
        Ok(())
    }

    pub(super) fn record_start_body_range(&mut self, range: TokenRange) {
        if let Some(previous) = self.start_body_ranges.last_mut()
            && previous.source() == range.source()
            && previous.end() == range.start()
        {
            *previous = TokenRange::new(previous.source(), previous.start(), range.end())
                .expect("merged ordered token ranges remain valid");
        } else {
            self.start_body_ranges.push(range);
        }
    }

    pub(super) fn record_start_body_source_range_from_source_tokens(
        &mut self,
        range: TokenRange,
        source: &SourceTokens,
    ) -> Result<(), InfrastructureFailure> {
        let cursor = source.cursor(range).map_err(|_| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "start-body range exceeds its source token owner",
            )
        })?;
        self.record_start_body_range(range);
        self.observe_start_body_cursor(cursor);
        Ok(())
    }

    pub(super) fn observe_start_body_cursor(&mut self, mut cursor: TokenCursor<'_>) {
        while let Some(token) = cursor.advance() {
            self.observe_start_body_token_ref(token);
            if token.is_eof() {
                break;
            }
        }
    }

    pub(super) fn observe_start_body_token_ref(&mut self, token: TokenRef<'_>) {
        let tag = token.tag();
        if tag != TokenTag::EOF && tag != TokenTag::NEWLINE && tag != TokenTag::MODULE_START {
            self.first_runtime_token
                .get_or_insert((token.index(), token.source_span()));
        }
    }

    /// Records one top-level executable statement head.
    pub(super) fn register_start_body_symbol(&mut self, name_id: StringId) {
        self.start_body_symbols.insert(name_id);
    }

    /// Records one top-level runtime binding name and its authored declaration span.
    ///
    /// The first authored binding keeps its span so a constant-context diagnostic labels the
    /// declaration the reader originally wrote.
    pub(super) fn register_start_body_binding(&mut self, name_id: StringId, span: SourceSpan) {
        self.start_body_binding_spans.entry(name_id).or_insert(span);
    }

    pub(super) fn register_header(&mut self, header: Header) {
        self.headers.push(header);
    }

    pub(super) fn register_top_level_const_fragment(
        &mut self,
        fragment: TopLevelConstFragment,
        header: Header,
    ) {
        self.top_level_const_fragments.push(fragment);
        self.headers.push(header);
    }

    pub(super) fn into_non_entry_output(
        self,
        owner: SourceTokenOwner,
        source_file: crate::compiler_frontend::symbols::path_interner::PathId,
        path_syntax: Arc<PathSyntaxTable>,
        file_role: FileRole,
    ) -> FileFrontendPrepareOutput {
        let file_id = owner.source_id();
        let token_stats = owner.token_stats();
        let source_token_stream = owner.into_tokens();
        FileFrontendPrepareOutput {
            source_file,
            file_id,
            path_syntax: PreparedFilePathSyntax::Preparing(path_syntax),
            token_count: self.token_count,
            token_stats,
            file_role,
            file_dependency_clauses: self.file_dependency_clauses,
            external_package_declarations: Vec::new(),
            structural_file_references: Default::default(),
            qualified_references: Default::default(),
            dependency_selections: self.dependency_selections,
            receiver_method_selections: self.receiver_method_selections,
            headers: self.headers,
            top_level_const_fragments: self.top_level_const_fragments,
            documents: self.documents,
            source_token_stream: Some(source_token_stream),
            const_template_count: self.const_template_count,
            runtime_fragment_count: self.runtime_fragment_count,
            start_body_binding_spans: self.start_body_binding_spans,
            reusable_generic_syntax: self.reusable_generic_syntax,
        }
    }

    pub(super) fn into_entry_output(
        mut self,
        mut owner: SourceTokenOwner,
        source_file: crate::compiler_frontend::symbols::path_interner::PathId,
        path_syntax: Arc<PathSyntaxTable>,
        end_index: TokenIndex,
        file_role: FileRole,
    ) -> Result<FileFrontendPrepareOutput, InfrastructureFailure> {
        let file_id = owner.source_id();
        use crate::compiler_frontend::headers::types::HeaderExportMode;

        // Retain the entry runs directly only when binding must first decide which belong to
        // runtime syntax. A source with no such candidates can publish its sequence immediately.
        let token_sequence = if self
            .reusable_generic_syntax
            .candidates
            .iter()
            .any(|candidate| candidate.statement.is_some())
        {
            self.reusable_generic_syntax.entry_ranges = Some(self.start_body_ranges);
            None
        } else {
            Some(owner.register_token_sequence(&self.start_body_ranges)?)
        };
        let start_range = TokenRange::new(file_id, end_index, end_index)
            .expect("equal token indexes always form a valid empty range");

        self.headers.push(Header {
            kind: HeaderKind::StartFunction {
                runs: self.entry_runs,
            },
            file_role,
            export_mode: HeaderExportMode::Private,
            local_ordering_hints: HashSet::new(),
            name_span: None,
            source_directives: Vec::new(),
            synthetic_content_payload: None,
            tokens: start_range,
            declaration_path: source_file,
            token_sequence,
            capacity_references: Vec::new(),
        });

        let token_stats = owner.token_stats();
        let source_token_stream = owner.into_tokens();
        Ok(FileFrontendPrepareOutput {
            source_file,
            file_id,
            path_syntax: PreparedFilePathSyntax::Preparing(path_syntax),
            token_count: self.token_count,
            source_token_stream: Some(source_token_stream),
            token_stats,
            file_role,
            file_dependency_clauses: self.file_dependency_clauses,
            external_package_declarations: Vec::new(),
            structural_file_references: Default::default(),
            qualified_references: Default::default(),
            dependency_selections: self.dependency_selections,
            receiver_method_selections: self.receiver_method_selections,
            headers: self.headers,
            top_level_const_fragments: self.top_level_const_fragments,
            documents: self.documents,
            const_template_count: self.const_template_count,
            runtime_fragment_count: self.runtime_fragment_count,
            start_body_binding_spans: self.start_body_binding_spans,
            reusable_generic_syntax: self.reusable_generic_syntax,
        })
    }

    pub(super) fn into_error(self, diagnostic: DiagnosticDraft) -> FileFrontendPrepareError {
        FileFrontendPrepareError { diagnostic }
    }
}
