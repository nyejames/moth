//! Validates the exact emitted Wasm bytes and resolves binary imports and export indices.

use super::annotation::matches_carriers;
use super::source::SourceSites;
use super::{HelperImport, InvalidWatModuleCode, WatError, wat_error};
use std::ops::Range;
use wasmparser::types::{Types, TypesRef};
use wasmparser::{
    BinaryReaderError, Export, FuncType, Import, Parser, Payload, TypeRef, ValidPayload, Validator,
    WasmFeatures,
};
use wast::core::{FuncKind, ImportItems, Instruction, ItemKind, ModuleField, TagType};
use wast::token::{Index, Span};

pub(super) struct ValidatedModule<'a> {
    pub(super) types: Types,
    pub(super) exports: Vec<Export<'a>>,
    pub(super) uses_helper: bool,
}

/// The encoder preserves relative order within each emitted section. This map connects each
/// binary entry and each function body to the declaration from which `wast` emitted it.
pub(super) struct BinarySites<'fields, 'source> {
    fields: &'fields [ModuleField<'source>],
    source: &'fields SourceSites,
    pub(super) imports: Vec<Range<usize>>,
    pub(super) definitions: Vec<Range<usize>>,
    pub(super) exports: Vec<Range<usize>>,
}

impl<'fields, 'source> BinarySites<'fields, 'source> {
    pub(super) fn from_resolved_fields(
        fields: &'fields [ModuleField<'source>],
        sites: &'fields SourceSites,
    ) -> Self {
        let mut result = Self {
            fields,
            source: sites,
            imports: Vec::new(),
            definitions: Vec::new(),
            exports: Vec::new(),
        };
        for field in fields {
            match field {
                ModuleField::Import(import) => result.imports.push(sites.declaration(import.span)),
                ModuleField::Func(function) => {
                    result.definitions.push(sites.declaration(function.span))
                }
                ModuleField::Export(export) => result.exports.push(sites.declaration(export.span)),
                _ => {}
            }
        }
        result
    }

    pub(super) fn function_index(&self, declaration: &Range<usize>) -> Option<u32> {
        // All admitted imports are functions. Wasm puts them before the local definitions.
        if let Ok(index) = self
            .imports
            .binary_search_by_key(&declaration.start, |range| range.start)
        {
            return Some(index as u32);
        }
        self.definitions
            .binary_search_by_key(&declaration.start, |range| range.start)
            .ok()
            .map(|index| (self.imports.len() + index) as u32)
    }

    fn validation_error(
        &self,
        error: &BinaryReaderError,
        payload: &Payload<'_>,
        next_body: usize,
    ) -> WatError {
        let primary = match payload {
            Payload::CodeSectionEntry(_) => self.definitions.get(next_body),
            Payload::FunctionSection(section) => {
                locate_entry(error.offset(), section.clone().into_iter_with_offsets())
                    .and_then(|entry| self.definitions.get(entry))
            }
            Payload::ImportSection(section) => {
                locate_entry(error.offset(), section.clone().into_iter_with_offsets())
                    .and_then(|entry| self.imports.get(entry))
            }
            Payload::ExportSection(section) => {
                locate_entry(error.offset(), section.clone().into_iter_with_offsets())
                    .and_then(|entry| self.exports.get(entry))
            }
            Payload::TypeSection(section) => {
                locate_entry(error.offset(), section.clone().into_iter_with_offsets())
                    .and_then(|entry| self.type_declaration(entry))
            }
            _ => None,
        };
        binary_error(error, primary.unwrap_or(&self.source.module).clone())
    }

    fn type_declaration(&self, mut entry: usize) -> Option<&Range<usize>> {
        // A recursion group is one section entry, but its members occupy separate type indices.
        let mut type_index = 0;
        for field in self.fields {
            let (span, count) = match field {
                ModuleField::Type(ty) => (ty.span, 1),
                ModuleField::Rec(group) => (group.span, group.types.len()),
                _ => continue,
            };
            if entry == 0 {
                let span = if span.offset() == 0 {
                    synthesized_type_use(self.fields, type_index)?
                } else {
                    span
                };
                return self.source.field(span).map(|site| &site.declaration);
            }
            entry -= 1;
            type_index += count;
        }
        None
    }
}

fn locate_entry<T>(
    offset: usize,
    entries: impl Iterator<Item = Result<(usize, T), BinaryReaderError>>,
) -> Option<usize> {
    let mut containing = None;
    for (index, entry) in entries.enumerate() {
        match entry {
            Ok((start, _)) if start <= offset => containing = Some(index),
            Err(error) if error.offset() == offset => return Some(index),
            _ => break,
        }
    }
    containing
}

fn synthesized_type_use(fields: &[ModuleField<'_>], type_index: usize) -> Option<Span> {
    // `wast` assigns offset zero to the synthesized type and to all implicit indices that use
    // it. Ignore authored references to that index: they did not supply the invalid signature.
    let uses_type = |index| {
        matches!(index, Some(Index::Num(index, span))
            if index as usize == type_index && span.offset() == 0)
    };
    for field in fields {
        match field {
            ModuleField::Func(function) => {
                if uses_type(function.ty.index)
                    || matches!(&function.kind, FuncKind::Inline { expression, .. }
                    if expression.instrs.iter().any(|instruction| {
                        uses_type(instruction_type_index(instruction))
                    }))
                {
                    return Some(function.span);
                }
            }
            ModuleField::Import(import) => {
                let ImportItems::Single { sig, .. } = &import.items else {
                    continue;
                };
                let signature = match &sig.kind {
                    ItemKind::Func(ty)
                    | ItemKind::FuncExact(ty)
                    | ItemKind::Tag(TagType::Exception(ty)) => ty,
                    _ => continue,
                };
                if uses_type(signature.index) {
                    return Some(import.span);
                }
            }
            _ => {}
        }
    }
    None
}

fn instruction_type_index<'a>(instruction: &Instruction<'a>) -> Option<Index<'a>> {
    match instruction {
        Instruction::block(block)
        | Instruction::loop_(block)
        | Instruction::if_(block)
        | Instruction::try_(block) => block.ty.index,
        Instruction::try_table(table) => table.block.ty.index,
        Instruction::call_indirect(call) | Instruction::return_call_indirect(call) => call.ty.index,
        _ => None,
    }
}

pub(super) fn validate<'a>(
    bytes: &'a [u8],
    sites: &BinarySites<'_, '_>,
    helper: Option<&HelperImport>,
) -> Result<ValidatedModule<'a>, WatError> {
    // Core scalar MVP with integer and floating-point operations. No feature defaults:
    // proposals accepted by the browser or assembler do not widen Moth's profile.
    let features = WasmFeatures::FLOATS;
    let mut parser = Parser::new(0);
    parser.set_features(features);
    let mut validator = Validator::new_with_features(features);
    let mut allocations = Default::default();
    let mut imports = Vec::new();
    let mut exports = Vec::new();
    let mut next_body = 0;

    for payload in parser.parse_all(bytes) {
        let payload = payload.map_err(|error| binary_error(&error, sites.source.module.clone()))?;
        let validation = validator
            .payload(&payload)
            .map_err(|error| sites.validation_error(&error, &payload, next_body))?;
        match validation {
            ValidPayload::Func(function, body) => {
                let mut function_validator = function.into_validator(allocations);
                function_validator
                    .validate(&body)
                    .map_err(|error| sites.validation_error(&error, &payload, next_body))?;
                allocations = function_validator.into_allocations();
                next_body += 1;
            }
            ValidPayload::End(types) => {
                let uses_helper = validate_imports(&imports, types.as_ref(), sites, helper)?;
                return Ok(ValidatedModule {
                    types,
                    exports,
                    uses_helper,
                });
            }
            _ => {}
        }
        match payload {
            Payload::ImportSection(section) => {
                for import in section.into_imports() {
                    imports.push(
                        import
                            .map_err(|error| binary_error(&error, sites.source.module.clone()))?,
                    );
                }
            }
            Payload::ExportSection(section) => {
                for export in section {
                    exports.push(
                        export
                            .map_err(|error| binary_error(&error, sites.source.module.clone()))?,
                    );
                }
            }
            _ => {}
        }
    }
    Err(wat_error(
        InvalidWatModuleCode::BinaryValidation,
        "Wasm validation failed: incomplete module.",
        sites.source.module.clone(),
        None,
    ))
}

fn validate_imports(
    imports: &[Import<'_>],
    types: TypesRef<'_>,
    sites: &BinarySites<'_, '_>,
    helper: Option<&HelperImport>,
) -> Result<bool, WatError> {
    for (index, import) in imports.iter().enumerate() {
        let site = sites.imports.get(index).unwrap_or(&sites.source.module);
        let module = import.module;
        let name = import.name;
        let Some(helper) = helper.filter(|helper| helper.module == module && helper.export == name)
        else {
            return Err(wat_error(
                InvalidWatModuleCode::UnregisteredImport,
                format!(
                    "An unregistered Wasm import `{module}` `{name}` is not available in the scalar WAT profile."
                ),
                site.clone(),
                None,
            ));
        };
        let signature = if let TypeRef::Func(type_index) = import.ty {
            // Wasm validation proved this is an in-bounds type index of a function type.
            let type_id = types.core_type_at_in_module(type_index);
            Some(types[type_id].unwrap_func())
        } else {
            None
        };
        if !signature
            .is_some_and(|signature| matches_carriers(helper.parameters, helper.result, signature))
        {
            let actual = signature.map_or_else(
                || "a non-function import".to_owned(),
                |signature| {
                    format!(
                        "binary parameters {:?}, results {:?}",
                        signature.params(),
                        signature.results()
                    )
                },
            );
            return Err(wat_error(
                InvalidWatModuleCode::InvalidImport,
                format!(
                    "Wasm import `{module}` `{name}` does not match the registered helper signature (found {actual})."
                ),
                site.clone(),
                None,
            ));
        }
        if index != 0 {
            return Err(wat_error(
                InvalidWatModuleCode::InvalidImport,
                format!("Wasm import `{module}` `{name}` is declared more than once."),
                site.clone(),
                sites.imports.first().cloned(),
            ));
        }
    }
    Ok(!imports.is_empty())
}

pub(super) fn function_type(types: &Types, index: u32) -> &FuncType {
    // This index comes from the binary's validated function export, never from a raw WAT index.
    let type_id = types.as_ref().core_function_at(index);
    types[type_id].unwrap_func()
}

fn binary_error(error: &BinaryReaderError, site: Range<usize>) -> WatError {
    wat_error(
        InvalidWatModuleCode::BinaryValidation,
        format!("Wasm validation failed: {}.", error.message()),
        site,
        None,
    )
}
