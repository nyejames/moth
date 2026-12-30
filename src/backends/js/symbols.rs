//! Symbol map construction for the JavaScript backend.
//!
//! Builds deterministic JS identifier names for selected HIR functions, locals and fields before
//! code emission begins.

use crate::backends::js::JsEmitter;
use crate::backends::js::identifiers::sanitize_identifier;
use crate::compiler_frontend::builtins::error_type::{ERROR_FIELD_CODE, ERROR_FIELD_MESSAGE};
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, compiler_errors::InfrastructureFailure,
};

/// Deterministic JS field name for the builtin `Error.message` field.
///
/// WHAT: mirrors the symbol shape generated for the canonical builtin `Error` struct field.
/// WHY: backend-created `Error` values must use the same lowered field names as source-authored
/// `Error(...)` structs, including compact release symbols.
pub(crate) fn builtin_error_message_js_field_name(release_build: bool) -> String {
    build_field_symbol_raw(ERROR_FIELD_MESSAGE, release_build)
}

/// Deterministic JS field name for the builtin `Error.code` field.
pub(crate) fn builtin_error_code_js_field_name(release_build: bool) -> String {
    build_field_symbol_raw(ERROR_FIELD_CODE, release_build)
}

impl<'hir> JsEmitter<'hir> {
    pub(crate) fn build_symbol_maps(&mut self) -> Result<(), InfrastructureFailure> {
        self.build_function_symbols();
        self.build_local_symbols();
        self.build_field_symbols()?;
        Ok(())
    }

    fn build_function_symbols(&mut self) {
        let mut function_ids = self
            .hir
            .functions
            .iter()
            .filter(|function| self.config.function_emission_policy.includes(function.id))
            .map(|function| function.id)
            .collect::<Vec<_>>();
        function_ids.sort_by_key(|function_id| function_id.0);

        for function_id in function_ids {
            if let Some((origin, _)) = self
                .hir
                .function_ids_by_origin
                .iter()
                .find(|(_, local_function_id)| **local_function_id == function_id)
                && let Some(name) = self.config.source_function_names.get(origin)
            {
                self.used_identifiers.insert(name.clone());
                self.function_name_by_id.insert(function_id, name.clone());
                continue;
            }
            if let Some((identity, _)) = self
                .hir
                .function_ids_by_private_origin
                .iter()
                .find(|(_, local_function_id)| **local_function_id == function_id)
                && let Some(name) = self.config.module_private_function_names.get(identity)
            {
                self.used_identifiers.insert(name.clone());
                self.function_name_by_id.insert(function_id, name.clone());
                continue;
            }
            if let Some((identity, _)) = self
                .hir
                .function_ids_by_generated
                .iter()
                .find(|(_, local_function_id)| **local_function_id == function_id)
            {
                let Some(name) = self.config.generated_function_names.get(identity).cloned() else {
                    continue;
                };
                self.used_identifiers.insert(name.clone());
                self.function_name_by_id.insert(function_id, name);
                continue;
            }
            let leaf_name_hint = self
                .hir
                .side_table
                .function_name_path(function_id)
                .and_then(|path| self.path_table.component(path))
                .map(|component| self.string_table.resolve(component))
                .unwrap_or("fn");
            let raw_name = self.build_symbol_raw("fn", function_id.0, leaf_name_hint);
            let js_name = self.assign_unique_identifier(&raw_name);
            self.function_name_by_id.insert(function_id, js_name);
        }
    }

    fn build_local_symbols(&mut self) {
        let mut local_specs = Vec::new();

        for block in &self.hir.blocks {
            for local in &block.locals {
                let raw_name = self
                    .hir
                    .side_table
                    .local_name_path(local.id)
                    .and_then(|path| self.path_table.component(path))
                    .map(|component| self.string_table.resolve(component))
                    .map(|leaf_name| self.build_symbol_raw("l", local.id.0, leaf_name))
                    .unwrap_or_else(|| self.build_symbol_raw("l", local.id.0, "local"));

                local_specs.push((local.id, local.ty, raw_name));
            }
        }

        local_specs.sort_by_key(|(local_id, _, _)| local_id.0);
        local_specs.dedup_by_key(|(local_id, _, _)| local_id.0);

        for (local_id, ty, raw_name) in local_specs {
            let js_name = self.assign_unique_identifier(&raw_name);
            self.local_symbols.insert(local_id, (js_name, ty));
        }
    }

    fn build_field_symbols(&mut self) -> Result<(), InfrastructureFailure> {
        let mut field_specs = Vec::new();
        let release_symbol_names = self.use_release_symbol_names();

        let field_ids = self
            .hir
            .structs
            .iter()
            .flat_map(|item| item.fields.iter().map(|field| field.id))
            .chain(
                self.hir
                    .choices
                    .iter()
                    .flat_map(|item| item.common_fields.iter().map(|field| field.id)),
            );
        for field_id in field_ids {
            let leaf_name = self
                .hir
                .side_table
                .field_name_path(field_id)
                .and_then(|path| self.path_table.component(path))
                .map(|component| self.string_table.resolve(component))
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::BackendLowering,
                        format!(
                            "JavaScript field symbol generation has no source name for FieldId({})",
                            field_id.0
                        ),
                    )
                })?;
            let raw_name = build_field_symbol_raw(leaf_name, release_symbol_names);
            field_specs.push((field_id, raw_name));
        }

        field_specs.sort_by_key(|(field_id, _)| field_id.0);
        field_specs.dedup_by_key(|(field_id, _)| field_id.0);

        for (field_id, raw_name) in field_specs {
            self.field_name_by_id.insert(field_id, raw_name);
        }
        Ok(())
    }

    fn assign_unique_identifier(&mut self, raw: &str) -> String {
        let identifier = sanitize_identifier(raw);

        let mut candidate = identifier.clone();
        let mut suffix = 1usize;

        while self.used_identifiers.contains(&candidate) {
            candidate = format!("{identifier}_{suffix}");
            suffix += 1;
        }

        self.used_identifiers.insert(candidate.clone());
        candidate
    }

    fn build_symbol_raw(&self, kind_tag: &str, id: u32, leaf_name_hint: &str) -> String {
        build_symbol_raw(
            kind_tag,
            id,
            leaf_name_hint,
            self.use_release_symbol_names(),
        )
    }

    fn use_release_symbol_names(&self) -> bool {
        !self.config.pretty
    }
}

/// Field names form a cross-module ABI and therefore derive from source spelling, never a
/// module-local `FieldId`. Reusing one property name across unrelated nominal types is harmless
/// in JavaScript and keeps values readable by every independently compiled module.
pub(super) fn build_field_symbol_raw(leaf_name: &str, release_build: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(leaf_name.len().saturating_mul(2));
    for byte in leaf_name.as_bytes() {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    if release_build {
        format!("f_{encoded}")
    } else {
        format!("moth_field_{encoded}")
    }
}

/// The fixed prefixes keep locally assigned symbols outside the JavaScript keyword set.
fn build_symbol_raw(
    kind_tag: &str,
    id: u32,
    leaf_name_hint: &str,
    release_symbol_names: bool,
) -> String {
    if release_symbol_names {
        format!("b_{kind_tag}{id}")
    } else {
        format!("moth_{leaf_name_hint}_{kind_tag}{id}")
    }
}
