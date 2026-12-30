//! Source-to-HIR coverage for byte operations in imported generic bodies.

use super::compile_owned_service_fixture;
use crate::build_system::create_project_modules::ProjectFrontendCompilation;
use crate::compiler_frontend::builtins::ByteOrder::{Big, Little};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::render::terse::format_terse_diagnostic_reports;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
use crate::compiler_frontend::hir::expression_store::HirValueRange;
use crate::compiler_frontend::hir::ids::LocalId;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::module_compilation::artefact::ModuleExecutable;
use crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

#[test]
fn imported_generic_byte_bodies_preserve_scalar_order_and_reuse() {
    let frontend = compile_modules(
        r#"@relay prime, replace_le as replace_little, replace_be as replace_big

zero U8 = 0
buffer ~[Byte] = [cast zero, cast zero, cast zero, cast zero, cast zero]
word U16 = 513
wide U32 = 65537
primed U16 = prime(~buffer, word) catch then 0
first U16 = replace_little(~buffer, 1, word) catch then 0
second U16 = replace_little(~buffer, 1, word) catch then 0
wider U32 = replace_little(~buffer, 1, wide) catch then 0
reordered U16 = replace_big(~buffer, 1, word) catch then 0
"#,
        &[
            (
                "relay/codec/@mod.moth",
                r#"Word = INTEGER

$export
replace_le {
    data ~[Byte], offset I32, value Word -> Word, Error!
:
    ~data.set_le(offset, value)!
    return data.get_le(offset)!
}

$export
replace_be {
    data ~[Byte], offset I32, value Word -> Word, Error!
:
    ~data.set_be(offset, value)!
    return data.get_be(offset)!
}
"#,
            ),
            (
                "relay/@mod.moth",
                r#"$export
@codec replace_le, replace_be

$export
prime {
    data ~[Byte], value U16 -> U16, Error!
:
    return replace_le(~data, 1, value)!
}
"#,
            ),
        ],
    );
    let relay = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .map(|artifact| &artifact.module.executable.hir)
        .find(|hir| {
            hir.function_ids_by_origin
                .keys()
                .any(|origin| origin.defining_name() == "prime")
        })
        .expect("the intermediate consumer publishes prime");
    let entry = entry_hir(&frontend);
    assert_eq!(generated_invokes(entry).count(), 4);
    assert_eq!(generated_invokes(relay).count(), 1);
    assert_eq!(frontend.project.generated.sidecars().count(), 3);

    for (name, scalar, order, entry_calls, relay_calls) in [
        ("replace_le", FixedScalar::U16, Little, 2, 1),
        ("replace_le", FixedScalar::U32, Little, 1, 0),
        ("replace_be", FixedScalar::U16, Big, 1, 0),
    ] {
        let type_argument =
            CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(scalar));
        let sidecar = frontend
            .project
            .generated
            .sidecars()
            .find(|sidecar| {
                sidecar.identity.declaration().defining_name() == name
                    && sidecar.identity.type_arguments() == std::slice::from_ref(&type_argument)
            })
            .unwrap_or_else(|| panic!("missing {name}<{scalar:?}> sidecar"));
        // The relay materialises U16 little-endian first. Neither the re-export nor repeated
        // entry calls may create a different target for that same executable.
        assert_eq!(
            sidecar
                .identity
                .declaration()
                .module_origin()
                .logical_module_path(),
            "src/relay/codec"
        );
        for (hir, expected_calls) in [(entry, entry_calls), (relay, relay_calls)] {
            assert_eq!(
                generated_invokes(hir)
                    .filter(|&target| target == &sidecar.identity)
                    .count(),
                expected_calls,
                "{name}<{scalar:?}> must share its exact generated target"
            );
        }

        let executable = &sidecar.module.executable;
        assert_byte_invoke(
            executable,
            ExternalFunctionId::CollectionByteSet(order),
            None,
            &[FixedScalar::I32, scalar],
            None,
        );
        assert_byte_invoke(
            executable,
            ExternalFunctionId::CollectionByteGet(order),
            None,
            &[FixedScalar::I32],
            Some(scalar),
        );
    }
}

#[test]
fn imported_byte_append_requirements_keep_concrete_failure_channels() {
    let frontend = compile_modules(
        r#"@headers append_headers

fixed ~[8 Byte] = []
growing ~[Byte] = []
word U16 = 513
append_headers(~fixed, ~growing, word) catch {
}
"#,
        &[(
            "headers/@mod.moth",
            r#"$export
FIXED_HEADER = {
    push_be {~This, value U16 -> Error!},
}

$export
GROWABLE_HEADER = {
    push_be {~This, value U16},
}

$export
append_headers {
    fixed ~FIXED_HEADER, growing ~GROWABLE_HEADER, value U16 -> Error!
:
    ~fixed.push_be(value)!
    ~growing.push_be(value)
}
"#,
        )],
    );
    let mut sidecars = frontend.project.generated.sidecars();
    let sidecar = sidecars
        .next()
        .expect("the imported structural call has a sidecar");
    assert!(sidecars.next().is_none());
    assert_eq!(
        sidecar.identity.declaration().defining_name(),
        "append_headers"
    );
    let type_arguments = sidecar.identity.type_arguments();
    let [
        CanonicalTypeIdentity::Collection {
            element: fixed_element,
            fixed_capacity: Some(8),
        },
        CanonicalTypeIdentity::Collection {
            element: growable_element,
            fixed_capacity: None,
        },
    ] = type_arguments
    else {
        panic!("append_headers must specialise distinct collection shapes: {type_arguments:?}");
    };
    let byte_type =
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(FixedScalar::Byte));
    assert_eq!(fixed_element.as_ref(), &byte_type);
    assert_eq!(growable_element.as_ref(), &byte_type);
    assert!(generated_invokes(entry_hir(&frontend)).eq([&sidecar.identity]));

    let executable = &sidecar.module.executable;
    assert_byte_invoke(
        executable,
        ExternalFunctionId::CollectionBytePushFixed(Big),
        Some(8),
        &[FixedScalar::U16],
        None,
    );
    let (args, results) = executable
        .hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .find_map(|statement| match &statement.kind {
            HirStatementKind::Call {
                target: CallTarget::External(ExternalFunctionId::CollectionBytePushGrowable(Big)),
                args,
                results,
            } => Some((*args, results)),
            _ => None,
        })
        .expect("the growable append must be an infallible call");
    assert!(results.is_empty(), "append has no success value");
    assert_byte_operands(executable, args, None, &[FixedScalar::U16]);
}

fn compile_modules(source: &str, module_sources: &[(&str, &str)]) -> ProjectFrontendCompilation {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let (outcome, _) = compile_owned_service_fixture(source, false, module_sources);
    match outcome {
        CompilationOutcome::Success { value, .. } => value,
        CompilationOutcome::Diagnosed(reports) => panic!(
            "the byte-encoding module fixture must compile: {}",
            format_terse_diagnostic_reports(&reports).join("\n")
        ),
    }
}

fn entry_hir(frontend: &ProjectFrontendCompilation) -> &HirModule {
    frontend
        .project
        .successful_artefacts_in_module_id_order()
        .find(|artifact| artifact.module.metadata.entry.is_some())
        .map(|artifact| &artifact.module.executable.hir)
        .expect("the project publishes an entry module")
}

fn generated_invokes(hir: &HirModule) -> impl Iterator<Item = &GeneratedFunctionIdentity> {
    hir.blocks
        .iter()
        .filter_map(|block| match &block.terminator {
            HirTerminator::Invoke {
                operation:
                    HirFallibleOperation::Call {
                        target: CallTarget::Generated(identity),
                        ..
                    },
                ..
            } => Some(identity.as_ref()),
            _ => None,
        })
}

#[track_caller]
fn assert_byte_invoke(
    executable: &ModuleExecutable,
    function: ExternalFunctionId,
    capacity: Option<usize>,
    argument_types: &[FixedScalar],
    success_type: Option<FixedScalar>,
) {
    let hir = &executable.hir;
    let mut invokes = hir
        .blocks
        .iter()
        .filter_map(|block| match &block.terminator {
            HirTerminator::Invoke {
                operation:
                    HirFallibleOperation::Call {
                        target: CallTarget::External(actual),
                        args,
                    },
                success_results,
                error_result,
                ..
            } if *actual == function => Some((*args, success_results, *error_result)),
            _ => None,
        });
    let (args, success_results, error_result) = invokes
        .next()
        .unwrap_or_else(|| panic!("{function:?} must keep its fallible call"));
    assert!(invokes.next().is_none(), "duplicate {function:?} call");
    assert_byte_operands(executable, args, capacity, argument_types);

    let error_type = executable
        .type_environment
        .type_id_for_canonical_identity(&CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::Error,
        ))
        .expect("the generated environment contains builtin Error");
    assert_eq!(local_type(hir, error_result), error_type);
    let mut success_types = success_results.iter().map(|&local| local_type(hir, local));
    assert_eq!(
        success_types.next(),
        success_type.map(builtin_type_ids::fixed_scalar)
    );
    assert_eq!(
        success_types.next(),
        None,
        "unexpected second success value"
    );
}

#[track_caller]
fn assert_byte_operands(
    executable: &ModuleExecutable,
    args: HirValueRange,
    capacity: Option<usize>,
    argument_types: &[FixedScalar],
) {
    let expressions = &executable.hir.expressions;
    let (receiver, arguments) = expressions
        .values(args)
        .split_first()
        .expect("byte receiver");
    let shape = executable
        .type_environment
        .collection_shape(expressions.expression(*receiver).ty)
        .expect("the lowered receiver must remain a collection");
    assert_eq!(
        shape.element_type,
        builtin_type_ids::fixed_scalar(FixedScalar::Byte)
    );
    assert_eq!(shape.fixed_capacity, capacity);
    assert_eq!(arguments.len(), argument_types.len());
    for (&argument, &expected_type) in arguments.iter().zip(argument_types) {
        assert_eq!(
            expressions.expression(argument).ty,
            builtin_type_ids::fixed_scalar(expected_type)
        );
    }
}

fn local_type(hir: &HirModule, local: LocalId) -> TypeId {
    hir.blocks
        .iter()
        .flat_map(|block| &block.locals)
        .find(|declaration| declaration.id == local)
        .expect("the call destination has a typed declaration")
        .ty
}
