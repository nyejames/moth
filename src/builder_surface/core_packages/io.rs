//! `@core/io` package registration.
//!
//! WHAT: registers the lowercase `io` namespace surface provided by the core IO package:
//!       console output functions and the polling input handle and helpers.
//! WHY: centralizes the builtin `@core/io` surface so the frontend, prelude, and JS backend
//!       share the same canonical metadata.

use crate::compiler_frontend::external_packages::CORE_IO_PACKAGE_PATH;
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalAccessKind, ExternalFunctionDef, ExternalFunctionId,
    ExternalFunctionLowerings, ExternalJsLowering, ExternalNumericContract,
    ExternalPackageRegistry, ExternalReturnAlias, ExternalReturnSlot, ExternalSignatureType,
    ExternalSuspension, ExternalSymbolPath, ExternalTypeDef, IO_INPUT_EXTERNAL_TYPE_ID,
    external_returns, external_success_returns, trusted_numeric_contract,
};
use moth_lexical::numeric::fixed_scalar::FixedScalar;

struct IoConsoleFunctionSpec {
    id: ExternalFunctionId,
    path: &'static str,
    js_helper: &'static str,
    numeric_contract: ExternalNumericContract,
}

const IO_CONSOLE_FUNCTIONS: &[IoConsoleFunctionSpec] = &[
    IoConsoleFunctionSpec {
        id: ExternalFunctionId::IoPrint,
        path: "print",
        js_helper: "__moth_io_print",
        // Console output converts a Moth string with `String` and calls a console method. Neither
        // step selects fast arithmetic, raises a Moth trap or returns a recoverable error.
        numeric_contract: trusted_numeric_contract(false, false, false),
    },
    IoConsoleFunctionSpec {
        id: ExternalFunctionId::IoLine,
        path: "line",
        js_helper: "__moth_io_line",
        numeric_contract: trusted_numeric_contract(false, false, false),
    },
    IoConsoleFunctionSpec {
        id: ExternalFunctionId::IoDebug,
        path: "debug",
        js_helper: "__moth_io_debug",
        numeric_contract: trusted_numeric_contract(false, false, false),
    },
    IoConsoleFunctionSpec {
        id: ExternalFunctionId::IoWarn,
        path: "warn",
        js_helper: "__moth_io_warn",
        numeric_contract: trusted_numeric_contract(false, false, false),
    },
    IoConsoleFunctionSpec {
        id: ExternalFunctionId::IoError,
        path: "error",
        js_helper: "__moth_io_error",
        numeric_contract: trusted_numeric_contract(false, false, false),
    },
];

struct IoInputFunctionSpec {
    id: ExternalFunctionId,
    path: &'static str,
    parameters: Vec<(ExternalSignatureType, ExternalAccessKind)>,
    returns: Vec<ExternalReturnSlot>,
    error_return_type: Option<ExternalSignatureType>,
    /// Polling reads and lifecycle calls inspect or mutate a valid handle and stay total. `new` is
    /// the only fallible input callable because an unsupported host returns a recoverable error.
    numeric_contract: ExternalNumericContract,
}

fn input_handle_param() -> Vec<(ExternalSignatureType, ExternalAccessKind)> {
    vec![(
        ExternalSignatureType::External(IO_INPUT_EXTERNAL_TYPE_ID),
        ExternalAccessKind::Shared,
    )]
}

fn input_mutable_handle_param() -> Vec<(ExternalSignatureType, ExternalAccessKind)> {
    vec![(
        ExternalSignatureType::External(IO_INPUT_EXTERNAL_TYPE_ID),
        ExternalAccessKind::Mutable,
    )]
}

fn string_param() -> Vec<(ExternalSignatureType, ExternalAccessKind)> {
    vec![(
        ExternalSignatureType::Abi(ExternalAbiType::Utf8Str),
        ExternalAccessKind::Shared,
    )]
}

fn input_handle_and_string_param() -> Vec<(ExternalSignatureType, ExternalAccessKind)> {
    let mut parameters = input_handle_param();
    parameters.extend(string_param());
    parameters
}

fn io_input_functions() -> Vec<IoInputFunctionSpec> {
    vec![
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputNew,
            path: "new",
            parameters: Vec::new(),
            returns: vec![ExternalReturnSlot::fresh(ExternalSignatureType::External(
                IO_INPUT_EXTERNAL_TYPE_ID,
            ))],
            error_return_type: Some(ExternalSignatureType::BuiltinError),
            // `new` returns a recoverable `Unsupported` error when the host lacks the required
            // browser input APIs. A supported host installs listeners without selecting fast
            // arithmetic or raising a Moth trap.
            numeric_contract: trusted_numeric_contract(false, false, true),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputUpdate,
            path: "update",
            parameters: input_mutable_handle_param(),
            returns: external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh),
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputClose,
            path: "close",
            parameters: input_mutable_handle_param(),
            returns: external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh),
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputKeyDown,
            path: "key_down",
            parameters: input_handle_and_string_param(),
            returns: external_success_returns(ExternalAbiType::Bool, ExternalReturnAlias::Fresh),
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputKeyPressed,
            path: "key_pressed",
            parameters: input_handle_and_string_param(),
            returns: external_success_returns(ExternalAbiType::Bool, ExternalReturnAlias::Fresh),
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputKeyReleased,
            path: "key_released",
            parameters: input_handle_and_string_param(),
            returns: external_success_returns(ExternalAbiType::Bool, ExternalReturnAlias::Fresh),
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputPointerX,
            path: "pointer_x",
            parameters: input_handle_param(),
            returns: external_success_returns(
                ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64)),
                ExternalReturnAlias::Fresh,
            ),
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputPointerY,
            path: "pointer_y",
            parameters: input_handle_param(),
            returns: external_success_returns(
                ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64)),
                ExternalReturnAlias::Fresh,
            ),
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputPointerDown,
            path: "pointer_down",
            parameters: input_handle_and_string_param(),
            returns: external_success_returns(ExternalAbiType::Bool, ExternalReturnAlias::Fresh),
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputPointerPressed,
            path: "pointer_pressed",
            parameters: input_handle_and_string_param(),
            returns: external_success_returns(ExternalAbiType::Bool, ExternalReturnAlias::Fresh),
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputPointerReleased,
            path: "pointer_released",
            parameters: input_handle_and_string_param(),
            returns: external_success_returns(ExternalAbiType::Bool, ExternalReturnAlias::Fresh),
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputLastKeyPressed,
            path: "last_key_pressed",
            parameters: input_handle_param(),
            returns: vec![ExternalReturnSlot::fresh(ExternalSignatureType::Optional(
                Box::new(ExternalSignatureType::Abi(ExternalAbiType::Utf8Str)),
            ))],
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputLastKeyReleased,
            path: "last_key_released",
            parameters: input_handle_param(),
            returns: vec![ExternalReturnSlot::fresh(ExternalSignatureType::Optional(
                Box::new(ExternalSignatureType::Abi(ExternalAbiType::Utf8Str)),
            ))],
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputLastPointerPressed,
            path: "last_pointer_pressed",
            parameters: input_handle_param(),
            returns: vec![ExternalReturnSlot::fresh(ExternalSignatureType::Optional(
                Box::new(ExternalSignatureType::Abi(ExternalAbiType::Utf8Str)),
            ))],
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
        IoInputFunctionSpec {
            id: ExternalFunctionId::IoInputLastPointerReleased,
            path: "last_pointer_released",
            parameters: input_handle_param(),
            returns: vec![ExternalReturnSlot::fresh(ExternalSignatureType::Optional(
                Box::new(ExternalSignatureType::Abi(ExternalAbiType::Utf8Str)),
            ))],
            error_return_type: None,
            numeric_contract: trusted_numeric_contract(false, false, false),
        },
    ]
}

pub fn register_core_io_package(registry: &mut ExternalPackageRegistry) {
    let package_id = registry
        .register_package(
            CORE_IO_PACKAGE_PATH,
            crate::builder_surface::PackageOrigin::Core,
        )
        .expect("builtin package registration should not collide");

    for spec in IO_CONSOLE_FUNCTIONS {
        register_io_console_function(registry, package_id, spec);
    }

    // The namespace and signature are available before the task scheduler.
    // A well-formed call stops at the Channels capability check in the frontend.
    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_components(vec!["task".to_owned(), "yield".to_owned()]),
            ExternalFunctionId::IoTaskYield,
            ExternalFunctionDef {
                name: "yield".to_owned(),
                parameters: Vec::new(),
                return_contract: external_returns(
                    external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh),
                    None,
                ),
                const_eval: None,
                numeric_contract: trusted_numeric_contract(false, false, false),
                // Yielding hands the turn to another task or the host, so it is a wait by definition.
                suspension: ExternalSuspension::Possible,
                lowerings: ExternalFunctionLowerings { js: None },
            },
        )
        .expect("builtin io.task.yield registration should not collide");

    register_io_input_type(registry, package_id);

    for spec in io_input_functions() {
        register_io_input_function(registry, package_id, spec);
    }
}

fn register_io_console_function(
    registry: &mut ExternalPackageRegistry,
    package_id: crate::compiler_frontend::external_packages::ExternalPackageId,
    spec: &IoConsoleFunctionSpec,
) {
    let path = ExternalSymbolPath::from_single(spec.path);
    let function = ExternalFunctionDef {
        name: spec.path.to_owned(),
        parameters: vec![
            crate::compiler_frontend::external_packages::ExternalParameter {
                language_type: ExternalSignatureType::StringContent,
                access_kind: ExternalAccessKind::Shared,
            },
        ],
        return_contract: external_returns(
            external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh),
            None,
        ),
        const_eval: None,
        numeric_contract: spec.numeric_contract,
        suspension: ExternalSuspension::Never,
        lowerings: ExternalFunctionLowerings {
            js: Some(ExternalJsLowering::RuntimeFunction(
                spec.js_helper.to_owned(),
            )),
        },
    };

    registry
        .register_function_at_path(package_id, path, spec.id, function)
        .expect("builtin console function registration should not collide");
}

fn register_io_input_type(
    registry: &mut ExternalPackageRegistry,
    package_id: crate::compiler_frontend::external_packages::ExternalPackageId,
) {
    let path = ExternalSymbolPath::from_components(vec!["input".to_owned(), "Input".to_owned()]);
    let type_def = ExternalTypeDef {
        name: "Input".to_owned(),
        package_id,
        abi_type: ExternalAbiType::Handle,
    };

    registry
        .register_type_at_path(package_id, path, IO_INPUT_EXTERNAL_TYPE_ID, type_def)
        .expect("builtin io.input.Input type registration should not collide");
}

fn register_io_input_function(
    registry: &mut ExternalPackageRegistry,
    package_id: crate::compiler_frontend::external_packages::ExternalPackageId,
    spec: IoInputFunctionSpec,
) {
    let path = ExternalSymbolPath::from_components(vec!["input".to_owned(), spec.path.to_owned()]);
    let function = ExternalFunctionDef {
        name: spec.path.to_owned(),
        parameters: spec
            .parameters
            .iter()
            .map(|(language_type, access_kind)| {
                crate::compiler_frontend::external_packages::ExternalParameter {
                    language_type: language_type.clone(),
                    access_kind: *access_kind,
                }
            })
            .collect(),
        return_contract: external_returns(spec.returns, spec.error_return_type),
        const_eval: None,
        numeric_contract: spec.numeric_contract,
        suspension: ExternalSuspension::Never,
        lowerings: ExternalFunctionLowerings {
            js: Some(ExternalJsLowering::RuntimeFunction(
                spec.id.name().to_owned(),
            )),
        },
    };

    registry
        .register_function_at_path(package_id, path, spec.id, function)
        .expect("builtin io.input function registration should not collide");
}
