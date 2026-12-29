//! Header parsing stage modules.
//!
//! WHAT: extracts file-level declarations, dependency clauses and start-function boundaries before AST build.
//! Header parsing also owns top-level symbol collection (`module_symbols`), so dependency sorting
//! and AST construction receive a pre-built symbol package without a separate manifest stage.

pub(crate) mod binding_environment;
mod const_fragments;
mod constant_dependencies;
pub(crate) use constant_dependencies::hint_span_order_range;
mod dependency_canonicalization;
pub(crate) use dependency_canonicalization::{
    VisibleNamedTypeResolution, resolve_visible_named_type_path,
};
pub(crate) mod dependency_clause_syntax;
mod dependency_paths;
pub(crate) mod dependency_target;
mod file_dependency_clauses;
mod file_parser;
mod file_state;
mod generic_parameters;
mod header_dispatch;
pub(crate) mod module_symbols;
pub(crate) mod moth_template_prepare;
mod ordering_hints;
pub(crate) mod parse_file_headers;
pub(crate) mod plain_markdown_prepare;
pub(crate) mod public_export_route_conflicts;
mod public_exports;
pub(crate) mod qualified_references;
pub(crate) mod reusable_generics;
mod start_capture;
mod symbol_collection;
pub(crate) mod synthetic_content_header;
mod top_level_classifier;
pub(crate) use top_level_classifier::starts_custom_members;
mod trait_headers;
mod types;
pub(crate) use types::SyntheticContentPayload;
pub(crate) use types::{
    ExternalPackageDeclaration, HeaderParseFailure, RequiredDependency, RetainedDocument,
    SourceTokenOwner, SourceTokenOwners,
};
