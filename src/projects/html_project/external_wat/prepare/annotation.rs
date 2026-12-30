//! Parses signature comment payloads with the shared grammar and selects scalar WAT carriers.

use super::source::SIGNATURE_DIRECTIVE;
use super::{InvalidWatModuleCode, WatError, wat_error};
use crate::compiler_frontend::symbols::identifier_policy::IdentifierNamingKind;
use crate::projects::html_project::annotation_signature::{
    AnnotationNameError, ParsedReturnClause, ParsedSignature, SignatureDiagnosticKind,
    SignatureParseInput, check_annotation_name, parse_signature, split_signature_payload,
};
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::ops::Range;
use wasmparser::{FuncType, ValType};

pub(super) fn parse_head<'a>(
    source: &'a str,
    annotation: &Range<usize>,
    declaration: &Range<usize>,
) -> Result<(&'a str, ParsedSignature), WatError> {
    let payload_start = annotation.start + SIGNATURE_DIRECTIVE.len();
    let payload = split_signature_payload(&source[payload_start..annotation.end], payload_start)
        .ok_or_else(|| {
            wat_error(
                InvalidWatModuleCode::InvalidAnnotation,
                "Expected a Moth function name after `@moth.sig`.",
                annotation.clone(),
                Some(declaration.clone()),
            )
        })?;
    if let Some(error) = check_annotation_name(payload.name, IdentifierNamingKind::ValueLike) {
        let name = payload.name_start..payload.name_start + payload.name.len();
        return Err(wat_error(
            InvalidWatModuleCode::InvalidAnnotation,
            name_error(error),
            name,
            Some(declaration.clone()),
        ));
    }

    let parsed = parse_signature(SignatureParseInput {
        text: payload.head,
        head_start: payload.head_start,
        directive_start: annotation.start,
    });
    if let Some(diagnostic) = parsed.diagnostics.into_iter().next() {
        let reason = match &diagnostic.kind {
            SignatureDiagnosticKind::CollectionType
            | SignatureDiagnosticKind::CallbackType
            | SignatureDiagnosticKind::OptionalType => InvalidWatModuleCode::MissingScalarAdapter,
            _ => InvalidWatModuleCode::InvalidAnnotation,
        };
        return Err(wat_error(
            reason,
            signature_error(diagnostic.kind),
            diagnostic.range,
            Some(declaration.clone()),
        ));
    }
    // The shared parser always either recovers a head or reports the missing opening brace.
    let signature = parsed.signature.ok_or_else(|| {
        wat_error(
            InvalidWatModuleCode::InvalidAnnotation,
            "Expected `{` to open the WAT signature head.",
            annotation.clone(),
            Some(declaration.clone()),
        )
    })?;
    Ok((payload.name, signature))
}

pub(super) struct ScalarSignature {
    pub(super) parameters: Vec<FixedScalar>,
    pub(super) result: Option<FixedScalar>,
}

pub(super) fn select_carriers(
    signature: ParsedSignature,
    annotation: &Range<usize>,
    declaration: &Range<usize>,
) -> Result<ScalarSignature, WatError> {
    let capability_error = |reason, message| {
        wat_error(
            reason,
            message,
            annotation.clone(),
            Some(declaration.clone()),
        )
    };
    let ParsedReturnClause::Returns {
        returns,
        has_error_return,
    } = signature.return_clause
    else {
        return Err(capability_error(
            InvalidWatModuleCode::UnsupportedProfile,
            "The scalar WAT profile does not support Never (`-> !`).".to_owned(),
        ));
    };
    if has_error_return {
        return Err(capability_error(
            InvalidWatModuleCode::MissingErrorAdapter,
            "The scalar WAT profile has no registered Error! adapter.".to_owned(),
        ));
    }

    let mut parameters = Vec::with_capacity(signature.parameters.len());
    for parameter in signature.parameters {
        if parameter.is_receiver || parameter.is_mutable {
            return Err(capability_error(
                InvalidWatModuleCode::UnsupportedProfile,
                format!(
                    "The scalar WAT profile only supports shared positional parameters. `{}` is a receiver or mutable parameter.",
                    parameter.name,
                ),
            ));
        }
        parameters.push(select_scalar(&parameter.type_name).map_err(|message| {
            capability_error(InvalidWatModuleCode::MissingScalarAdapter, message)
        })?);
    }
    let result = returns
        .first()
        .map(|result| select_scalar(&result.type_name))
        .transpose()
        .map_err(|message| capability_error(InvalidWatModuleCode::MissingScalarAdapter, message))?;
    Ok(ScalarSignature { parameters, result })
}

fn select_scalar(name: &str) -> Result<FixedScalar, String> {
    FixedScalar::from_name(name)
        .filter(|&scalar| wasm_carrier(scalar).is_some())
        .ok_or_else(|| {
            format!("Type `{name}` has no scalar WAT adapter. Use I32, U32, I64, U64, F32 or F64.")
        })
}

fn wasm_carrier(scalar: FixedScalar) -> Option<ValType> {
    match scalar {
        FixedScalar::I32 | FixedScalar::U32 => Some(ValType::I32),
        FixedScalar::I64 | FixedScalar::U64 => Some(ValType::I64),
        FixedScalar::F32 => Some(ValType::F32),
        FixedScalar::F64 => Some(ValType::F64),
        _ => None,
    }
}

pub(super) fn matches_carriers(
    parameters: &[FixedScalar],
    result: Option<FixedScalar>,
    actual: &FuncType,
) -> bool {
    parameters.len() == actual.params().len()
        && parameters
            .iter()
            .zip(actual.params())
            .all(|(&scalar, &physical)| wasm_carrier(scalar) == Some(physical))
        && match (result, actual.results()) {
            (None, []) => true,
            (Some(scalar), [physical]) => wasm_carrier(scalar) == Some(*physical),
            _ => false,
        }
}

fn name_error(error: AnnotationNameError) -> String {
    match error {
        AnnotationNameError::Naming { name, .. } => {
            format!(
                "Invalid Moth name `{name}` in the WAT signature. Use snake_case without a leading underscore."
            )
        }
        AnnotationNameError::Reserved { name, .. } => {
            format!("Moth name `{name}` is reserved and cannot be used in a WAT signature.")
        }
    }
}

fn signature_error(kind: SignatureDiagnosticKind) -> String {
    use SignatureDiagnosticKind::*;
    match kind {
        Name(error) => return name_error(error),
        MissingHeadOpen => "Expected `{` to open the WAT signature head.",
        MissingHeadClose => "Expected `}` to close the WAT signature head.",
        TrailingSyntax => "Unexpected syntax after the WAT signature head.",
        MissingParameterSeparator => "Separate WAT signature parameters with commas.",
        RestParameter => "WAT signatures do not support rest parameters.",
        DestructuringParameter => "WAT signatures do not support destructured parameters.",
        MissingParameterName => "Expected a parameter name in the WAT signature.",
        OptionalParameter => "WAT signatures do not support optional parameters.",
        MissingParameterType => "Expected a type for the WAT signature parameter.",
        ReceiverNotFirst | DuplicateReceiver => {
            "WAT signatures do not support receiver parameters."
        }
        CollectionType => "Collection types have no scalar WAT adapter.",
        CallbackType => "Callback types have no scalar WAT adapter.",
        MissingTypeCloser(closer) => {
            return format!("Expected `{closer}` to close the type annotation.");
        }
        OptionalType => "Optional types have no scalar WAT adapter.",
        VoidReturn => "Omit `->` to declare no success result in the WAT signature.",
        ErrorReturnNotFinal => "`Error!` must be the final return slot.",
        MultiSuccessReturn => "A WAT signature may declare at most one success result.",
        UnexpectedReturnSyntax => "Unexpected syntax in the WAT signature result list.",
        MissingReturnType => "Expected a WAT signature return type after `->`.",
        MixedNeverReturnContract => {
            "Never (`-> !`) cannot be mixed with other WAT signature results."
        }
    }
    .to_owned()
}
