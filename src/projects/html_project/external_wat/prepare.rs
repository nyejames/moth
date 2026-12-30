//! Prepares ordinary and trusted scalar WAT files for binding registration and asset emission.
//!
//! The `wast` AST owns text syntax and assembly. Exact comment/declaration sites come from
//! its lexer. Only validated binary export indices and types can produce prepared bindings.

mod annotation;
mod binary;
mod source;
#[cfg(test)]
mod tests;

use super::{
    HelperImport, InvalidWatModuleCode, MAX_WAT_BYTES, PreparedModule, WatError, WatFunction,
};
use annotation::{ScalarSignature, matches_carriers, parse_head, select_carriers};
use binary::{BinarySites, ValidatedModule, function_type};
use source::{SourceSites, dangling_annotation, expected_module, require_profile, text_error};
use std::collections::HashMap;
use std::ops::Range;
use wasmparser::ExternalKind;
use wast::Wat;
use wast::core::{ExportKind, ModuleField, ModuleKind};
use wast::parser::{self, ParseBuffer};

pub(super) fn prepare(
    source: &str,
    helper: Option<&HelperImport>,
) -> Result<PreparedModule, WatError> {
    if source.len() > MAX_WAT_BYTES {
        return Err(wat_error(
            InvalidWatModuleCode::ResourceLimit,
            format!("A WAT source file may contain at most {MAX_WAT_BYTES} bytes."),
            0..0,
            None,
        ));
    }

    let sites = SourceSites::scan(source)?;
    let syntax_error = |error| {
        text_error(
            source,
            InvalidWatModuleCode::InvalidText,
            "WAT syntax error",
            &error,
        )
    };
    let buffer = ParseBuffer::new(source).map_err(syntax_error)?;
    let parsed = parser::parse::<Wat>(&buffer).map_err(syntax_error)?;
    let Wat::Module(mut module) = parsed else {
        return Err(expected_module(sites.module));
    };
    let ModuleKind::Text(fields) = &module.kind else {
        return Err(wat_error(
            InvalidWatModuleCode::UnsupportedProfile,
            "A binary literal is not a text-authored core WAT module.",
            sites.module,
            None,
        ));
    };

    let associations = associate_annotations(source, fields, &sites)?;
    require_profile(fields, &sites)?;
    let bytes = module.encode().map_err(|error| {
        text_error(
            source,
            InvalidWatModuleCode::InvalidAssembly,
            "WAT assembly failed",
            &error,
        )
    })?;
    // The encoder resolves inline imports and exports into ordinary module fields. Capture
    // their binary-order source sites once, while the assembly's AST is still available.
    let ModuleKind::Text(fields) = &module.kind else {
        return Err(expected_module(sites.module));
    };
    let binary_sites = BinarySites::from_resolved_fields(fields, &sites);
    let validated = binary::validate(&bytes, &binary_sites, helper).map_err(|mut error| {
        // wasmparser exposes no structured feature-error kind. Only on a strict binary
        // failure, distinguish a valid newer module from invalid Wasm. Never publish
        // types or bytes from this diagnostic-only pass.
        if error.reason == InvalidWatModuleCode::BinaryValidation
            && wasmparser::Validator::new_with_features(wasmparser::WasmFeatures::all())
                .validate_all(&bytes)
                .is_ok()
        {
            error.reason = InvalidWatModuleCode::UnsupportedProfile;
        }
        error
    })?;
    let functions = resolve_bindings(associations, &validated, &binary_sites)?;
    Ok(PreparedModule {
        uses_helper: validated.uses_helper,
        export_count: validated.exports.len(),
        bytes,
        functions,
    })
}

struct Association<'a> {
    name: &'a str,
    target: Target<'a>,
    signature: ScalarSignature,
    annotation: Range<usize>,
    declaration: Range<usize>,
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Function,
    Export(&'a str),
}

fn associate_annotations<'a>(
    source: &'a str,
    fields: &[ModuleField<'a>],
    sites: &SourceSites,
) -> Result<Vec<Association<'a>>, WatError> {
    let mut targets = HashMap::new();
    for field in fields {
        let (span, target) = match field {
            ModuleField::Func(function) => (function.span, Target::Function),
            ModuleField::Export(export) if export.kind == ExportKind::Func => {
                (export.span, Target::Export(export.name))
            }
            _ => continue,
        };
        if sites
            .field(span)
            .is_some_and(|site| site.annotation.is_some())
        {
            targets.insert(span.offset(), target);
        }
    }

    let mut annotations = Vec::with_capacity(targets.len());
    for site in &sites.fields {
        let Some(annotation) = &site.annotation else {
            continue;
        };
        let declaration = &site.declaration;
        let Some(target) = site.keyword.and_then(|keyword| targets.remove(&keyword)) else {
            return Err(dangling_annotation(
                annotation.clone(),
                Some(declaration.clone()),
            ));
        };
        let (name, head) = parse_head(source, annotation, declaration)?;
        let signature = select_carriers(head, annotation, declaration)?;
        annotations.push(Association {
            name,
            target,
            signature,
            annotation: annotation.clone(),
            declaration: declaration.clone(),
        });
    }
    Ok(annotations)
}

struct FunctionExports {
    first: usize,
    second: Option<usize>,
}

fn resolve_bindings(
    annotations: Vec<Association<'_>>,
    validated: &ValidatedModule<'_>,
    sites: &BinarySites<'_, '_>,
) -> Result<Vec<WatFunction>, WatError> {
    if annotations.is_empty() {
        return Ok(Vec::new());
    }

    let mut by_name = HashMap::new();
    let mut by_function = HashMap::<_, FunctionExports>::new();
    for (ordinal, export) in validated.exports.iter().enumerate() {
        if export.kind != ExternalKind::Func {
            continue;
        }
        by_name.insert(export.name, export.index);
        if let Some(previous) = by_function.get_mut(&export.index) {
            previous.second.get_or_insert(ordinal);
        } else {
            by_function.insert(
                export.index,
                FunctionExports {
                    first: ordinal,
                    second: None,
                },
            );
        }
    }

    let mut names = HashMap::new();
    let mut annotated = HashMap::new();
    let mut functions = Vec::with_capacity(annotations.len());
    for association in annotations {
        let Association {
            name,
            target,
            signature,
            annotation,
            declaration,
        } = association;
        let function_index = match target {
            Target::Function => sites.function_index(&declaration),
            Target::Export(export_name) => by_name.get(export_name).copied(),
        };
        let Some((index, exports)) = function_index
            .and_then(|index| by_function.get(&index).map(|exports| (index, exports)))
        else {
            return Err(wat_error(
                InvalidWatModuleCode::InvalidBinding,
                "The annotated WAT function has no Wasm function export.",
                annotation,
                Some(declaration),
            ));
        };
        if let Some(second) = exports.second {
            let first = &validated.exports[exports.first];
            let second_export = &validated.exports[second];
            let other_export = match target {
                Target::Export(name) if name == second_export.name => exports.first,
                _ => second,
            };
            return Err(wat_error(
                InvalidWatModuleCode::InvalidBinding,
                format!(
                    "The annotated WAT function has more than one export (`{}` and `{}`).",
                    first.name, second_export.name
                ),
                annotation,
                sites.exports.get(other_export).cloned(),
            ));
        }
        let export = &validated.exports[exports.first];
        if let Some(previous) = annotated.insert(index, annotation.clone()) {
            return Err(wat_error(
                InvalidWatModuleCode::InvalidBinding,
                format!(
                    "Wasm function export `{}` already has a signature annotation.",
                    export.name
                ),
                annotation,
                Some(previous),
            ));
        }
        if let Some(previous) = names.insert(name, annotation.clone()) {
            return Err(wat_error(
                InvalidWatModuleCode::InvalidBinding,
                format!("Moth function name `{name}` already has a signature annotation."),
                annotation,
                Some(previous),
            ));
        }

        let actual = function_type(&validated.types, index);
        if !matches_carriers(&signature.parameters, signature.result, actual) {
            return Err(wat_error(
                InvalidWatModuleCode::SignatureMismatch,
                format!(
                    "The annotation for `{name}` does not match the Wasm function signature of export `{}` (binary parameters {:?}, results {:?}).",
                    export.name,
                    actual.params(),
                    actual.results()
                ),
                annotation,
                Some(declaration),
            ));
        }
        functions.push(WatFunction {
            name: name.to_owned(),
            export: export.name.to_owned(),
            parameters: signature.parameters,
            result: signature.result,
            annotation,
            declaration,
        });
    }
    Ok(functions)
}

fn wat_error(
    reason: InvalidWatModuleCode,
    message: impl Into<String>,
    primary: Range<usize>,
    related: Option<Range<usize>>,
) -> WatError {
    WatError {
        reason,
        message: message.into(),
        primary,
        related,
    }
}
