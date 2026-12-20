//! Required service accessors for AST scope contexts.
//!
//! ## Diagnostic boundary
//!
//! `InfrastructureFailure` in this module means a missing compiler setup service or internal
//! infrastructure failure. These are not user-facing diagnostics.

use super::lookup::ScopeDeclarationRef;
use super::*;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::const_values::store::{ConstValueId, ConstValueStore};
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::build_config::BuildConfigValueOrigin;
use crate::compiler_frontend::headers::binding_environment::NamespaceValueMember;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::traits::definitions::TraitVisibility;
use crate::compiler_frontend::traits::ids::TraitId;

impl ScopeContext {
    pub(crate) fn trait_environment(&self) -> &TraitEnvironment {
        self.shared.trait_environment.as_ref()
    }

    pub(crate) fn trait_evidence_environment(&self) -> &TraitEvidenceEnvironment {
        self.shared.trait_evidence_environment.as_ref()
    }

    pub(crate) fn trait_id_is_visible(&self, trait_id: TraitId) -> bool {
        let Some(trait_definition) = self.trait_environment().get(trait_id) else {
            return false;
        };

        if matches!(trait_definition.visibility, TraitVisibility::Core) {
            return true;
        }

        let Some(file_visibility) = &self.shared.file_visibility else {
            // Synthetic test contexts may omit file visibility. Keep those contexts permissive;
            // production scopes are built from header visibility and take the branch below.
            return true;
        };

        file_visibility.visible_trait_names.values().any(|target| {
            self.trait_environment()
                .has_path(trait_id, target.local_path())
        })
    }

    /// Resolve a visible module constant's canonical content, never its executable occurrence.
    pub(crate) fn resolved_module_constant_value(
        &self,
        path: &PathId,
        const_values: &ConstValueStore,
    ) -> Option<ConstValueId> {
        let declaration = self
            .shared
            .top_level_declarations
            .get_visible_resolved_by_path(path, self.visible_declaration_ids.as_deref())?;
        if !self.is_explicit_compile_time_constant(declaration) {
            return None;
        }
        const_values.value_for_path(path)
    }

    /// Read a canonical module path already resolved in the declaring file.
    /// A namespace member need not be visible as a bare name, and a prepared
    /// body can execute in a different caller scope. Neither changes its binding.
    pub(crate) fn prepared_module_constant_value(
        &self,
        path: &PathId,
        const_values: &ConstValueStore,
    ) -> Option<ConstValueId> {
        let declaration = self.shared.top_level_declarations.get_by_path(path)?;
        self.is_explicit_compile_time_constant(declaration)
            .then(|| const_values.value_for_path(path))
            .flatten()
    }

    /// Recognise a canonical constant header before its value has been published.
    pub(crate) fn pending_module_constant(&self, path: &PathId) -> bool {
        self.shared
            .top_level_declarations
            .get_by_path(path)
            .is_some_and(|declaration| self.is_unresolved_constant_placeholder(declaration))
    }

    /// Constructor omissions retain the canonical field path, never its source spelling.
    fn constructor_field(&self, path: PathId, paths: &PathInternerFork) -> Option<&Declaration> {
        let parent = paths.try_parent(path)?;
        let fields =
            if let Some(fields) = self.resolved_struct_fields_by_path.as_ref()?.get(&parent) {
                fields.as_slice()
            } else {
                let name = paths.component(parent)?;
                self.choice_variant_shells_by_path
                    .as_ref()?
                    .get(&paths.parent(parent)?)?
                    .iter()
                    .find(|variant| variant.id == name)?
                    .fields()
            };
        fields.iter().find(|field| field.id == path)
    }

    pub(crate) fn published_field_default(
        &self,
        path: PathId,
        paths: &PathInternerFork,
    ) -> Option<ConstValueId> {
        self.constructor_field(path, paths)?.value.default()
    }

    /// An omission depends on its selected field, never on defaults of supplied siblings.
    pub(crate) fn pending_value_owner(
        &self,
        path: PathId,
        paths: &PathInternerFork,
    ) -> Option<PathId> {
        if self.pending_module_constant(&path) {
            return Some(path);
        }
        let field = self.constructor_field(path, paths)?;
        if !matches!(
            field.value,
            DeclarationValue::PendingDefault | DeclarationValue::Initializer(_)
        ) {
            return None;
        }
        Some(path)
    }

    /// Apply source visibility and authored `#` provenance before reading folded content.
    pub(crate) fn explicit_constant_value(
        &self,
        path: &PathId,
        path_fork: &PathInternerFork,
        const_values: &ConstValueStore,
    ) -> Option<ConstValueId> {
        if let Some(value) = self.resolved_module_constant_value(path, const_values) {
            return Some(value);
        }

        // A namespace-only constant may be re-exported under a different
        // spelling. Only a visible member targeting this declaration admits it.
        if let Some(value) = self.prepared_module_constant_value(path, const_values)
            && let Some(visibility) = &self.shared.file_visibility
            && visibility.visible_namespace_records.values().any(|record| {
                record.value_members.values().any(|member| {
                    matches!(member, NamespaceValueMember::SourceDeclaration(target) if target.local_path() == path)
                })
            })
        {
            return Some(value);
        }

        let name = path_fork.component(*path)?;
        let declaration = self.get_reference(&name)?;
        let is_explicit = match declaration {
            ScopeDeclarationRef::Local { declaration, .. } => {
                declaration.id == *path && self.is_explicit_compile_time_constant(&declaration)
            }
            ScopeDeclarationRef::Shared(declaration) => {
                declaration.id == *path && self.is_explicit_compile_time_constant(declaration)
            }
            ScopeDeclarationRef::PendingNumeric { .. } => false,
        };
        is_explicit
            .then(|| const_values.value_for_path(path))
            .flatten()
    }

    /// Resolve retained source-`$config` provenance from the complete map or bootstrap records.
    pub(crate) fn source_config_diagnostic_origin(
        &self,
        input_name: &str,
    ) -> Option<(BuildConfigValueOrigin, Option<SourceSpan>)> {
        let resolved_map_origin = self
            .shared
            .source_build_config_values
            .as_ref()
            .and_then(|values| values.diagnostic_origin_and_span(input_name));
        if let Some((origin, Some(span))) = resolved_map_origin.as_ref() {
            return Some((*origin, Some(*span)));
        }

        let bootstrap_origin = self
            .shared
            .config_resolution
            .as_ref()
            .and_then(|services| services.diagnostic_source_config_origin(input_name));

        match (resolved_map_origin, bootstrap_origin) {
            (Some((map_origin, map_span)), Some((bootstrap_origin, bootstrap_span)))
                if map_origin == bootstrap_origin =>
            {
                Some((map_origin, bootstrap_span.or(map_span)))
            }
            (Some(map_origin), None) => Some(map_origin),
            (None, Some(bootstrap_origin)) => Some(bootstrap_origin),
            _ => None,
        }
    }

    /// Build the narrow TIR fold state for the current AST scope.
    pub fn new_tir_fold_context<'b>(
        &'b self,
        string_table: &'b mut StringTable,
        expression_builder: &'b mut AstExpressionBuilder,
        const_values: &'b mut ConstValueStore,
    ) -> TirFoldContext<'b> {
        TirFoldContext {
            string_table,
            expression_builder,
            const_values,
            eager_ordered_types: None,
            template_const_loop_iteration_limit: self.shared.template_const_loop_iteration_limit,
            template_output_limits: None,
            binding_charge: None,
            template_work: None,
            bindings: Vec::new(),
            source_scope: Some(self),
            external_package_registry: Some(self.shared.external_package_registry.as_ref()),
            required_call_rewriter: None,
            open_slot_loops: 0,
        }
    }
}
