//! Header-stage visible-name registry.
//!
//! WHAT: tracks which names are visible in one source file, classifies their binding kind,
//! and detects collisions.
//! WHY: same-file declarations, dependency clauses, aliases, builtins, and prelude symbols share one
//! namespace; silent shadowing must be rejected before AST body parsing.
//! MUST NOT: resolve dependency paths to files or external packages (that belongs in target
//! and public export resolution).

use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::external_packages::ExternalSymbolId;
use crate::compiler_frontend::headers::binding_environment::NamespaceRecordSource;
use crate::compiler_frontend::headers::binding_environment::diagnostics;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::compiler_owned_name_collision;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use rustc_hash::FxHashMap;

/// Classification of a visible name binding.
///
/// WHY: collision logic depends on whether two bindings refer to the same underlying target.
/// Enums make the resolution path explicit in type names and match arms.
pub(crate) enum VisibleNameBinding {
    SameFileDeclaration {
        declaration_path: PathId,
    },
    SourceDependency {
        canonical_path: PathId,
    },
    TypeAlias {
        canonical_path: PathId,
    },
    Trait {
        canonical_path: PathId,
    },
    ReusableGeneric,
    ExternalImport {
        symbol_id: ExternalSymbolId,
    },
    Builtin,
    Prelude {
        symbol_id: ExternalSymbolId,
    },
    NamespaceRecord {
        record_source: NamespaceRecordSource,
    },
}

/// Stored entry for a registered visible name, including the binding and its authored span.
///
/// WHY: preserving the original span lets collision diagnostics emit secondary labels pointing
/// to the first declaration or dependency.
struct VisibleNameEntry {
    binding: VisibleNameBinding,
    span: Option<SourceSpan>,
}

/// Per-file registry of visible names.
///
/// WHAT: maintains a map from local spelling to its binding classification and authored span.
/// WHY: centralizing collision checks prevents drift between same-file declarations, dependencies,
/// builtins, and prelude symbols.
pub(crate) struct VisibleNameRegistry {
    names: FxHashMap<StringId, VisibleNameEntry>,
}

impl VisibleNameRegistry {
    pub(crate) fn new() -> Self {
        Self {
            names: FxHashMap::default(),
        }
    }

    /// Attempt to register a visible name while retaining its exact authored span.
    ///
    /// WHY: same target from two sources (e.g., re-binding the same symbol) is harmless. Different
    /// targets with the same local spelling are a collision.
    ///
    /// Returns `Ok(())` when the name is registered or already present with the same target.
    /// Returns `Err` with a structured diagnostic when the name collides with a different target
    /// or claims a compiler-owned name.
    pub(crate) fn register(
        &mut self,
        local_name: StringId,
        binding: VisibleNameBinding,
        span: Option<SourceSpan>,
        string_table: &StringTable,
    ) -> Result<(), DiagnosticDraft> {
        if let Some(diagnostic) = compiler_owned_name_collision(local_name, span, string_table) {
            return Err(diagnostic);
        }
        if let Some(entry) = self.names.get(&local_name) {
            if is_same_target(&entry.binding, &binding) {
                return Ok(());
            }
            let diagnostic = diagnostics::dependency_name_collision(local_name, span, entry.span);
            return Err(diagnostic);
        }
        self.names
            .insert(local_name, VisibleNameEntry { binding, span });
        Ok(())
    }

    /// Retrieve the binding for a name, if any.
    pub(crate) fn get(&self, name: StringId) -> Option<&VisibleNameBinding> {
        self.names.get(&name).map(|entry| &entry.binding)
    }

    pub(super) fn authored_span(&self, name: StringId) -> Option<SourceSpan> {
        self.names.get(&name)?.span
    }

    /// Remove a generated same-file declaration that is not part of the source-visible surface.
    ///
    /// WHAT: keeps the registry aligned with the visibility maps when synthetic source files
    ///       hide their generated self constants before implicit providers are registered.
    /// WHY: the registry is the collision authority; leaving the removed declaration behind
    ///      would make a hidden implementation detail collide with a valid implicit export.
    pub(crate) fn remove_same_file_declaration(
        &mut self,
        local_name: StringId,
        declaration_path: &PathId,
    ) {
        let should_remove = self.names.get(&local_name).is_some_and(|entry| {
            matches!(
                &entry.binding,
                VisibleNameBinding::SameFileDeclaration {
                    declaration_path: registered_path
                } if registered_path == declaration_path
            )
        });
        if should_remove {
            self.names.remove(&local_name);
        }
    }
}

/// Determine whether two bindings refer to the same underlying target.
///
/// WHY: binding the same symbol twice (without alias, or with the same alias) is not an error.
fn is_same_target(a: &VisibleNameBinding, b: &VisibleNameBinding) -> bool {
    match (a, b) {
        (
            VisibleNameBinding::SameFileDeclaration {
                declaration_path: a_path,
            }
            | VisibleNameBinding::SourceDependency {
                canonical_path: a_path,
            }
            | VisibleNameBinding::TypeAlias {
                canonical_path: a_path,
            }
            | VisibleNameBinding::Trait {
                canonical_path: a_path,
            },
            VisibleNameBinding::SameFileDeclaration {
                declaration_path: b_path,
            }
            | VisibleNameBinding::SourceDependency {
                canonical_path: b_path,
            }
            | VisibleNameBinding::TypeAlias {
                canonical_path: b_path,
            }
            | VisibleNameBinding::Trait {
                canonical_path: b_path,
            },
        ) => a_path == b_path,
        (
            VisibleNameBinding::ExternalImport { symbol_id: a_id },
            VisibleNameBinding::ExternalImport { symbol_id: b_id },
        ) => a_id == b_id,
        (
            VisibleNameBinding::Prelude { symbol_id: a_id },
            VisibleNameBinding::Prelude { symbol_id: b_id },
        ) => a_id == b_id,
        (
            VisibleNameBinding::ExternalImport { symbol_id: a_id },
            VisibleNameBinding::Prelude { symbol_id: b_id },
        )
        | (
            VisibleNameBinding::Prelude { symbol_id: a_id },
            VisibleNameBinding::ExternalImport { symbol_id: b_id },
        ) => a_id == b_id,
        (
            VisibleNameBinding::NamespaceRecord {
                record_source: a_src,
            },
            VisibleNameBinding::NamespaceRecord {
                record_source: b_src,
            },
        ) => a_src == b_src,
        _ => false,
    }
}
