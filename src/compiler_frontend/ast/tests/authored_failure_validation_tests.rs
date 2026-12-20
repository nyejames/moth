//! Tests the typed AST handoff before executable requests are registered.

use super::AuthoredFailureCallee;
use crate::compiler_frontend::ast::ast_nodes::{AstFunctionIdentity, NodeKind};
use crate::compiler_frontend::ast::expressions::failure_facts::ImplicitFailureSource;
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::tests::ast_fixture_support::function_node_by_name;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast_build_result;

#[test]
fn typed_ast_detaches_only_referenced_inactive_failure_demand() {
    let (build, paths, strings) = parse_single_file_ast_build_result(
        "selected #= false

identity type T {value T  -> T:
    return value
}

typed_identity type T {value T  -> T, Error!:
    return value
}

relay {value I32  -> I32:
    return value * 2
}

recover {value I32  -> I32:
    if selected {
        typed_value = typed_identity(value) catch then 0
        return identity(value) catch then 0
    }
    return relay(value)
}
",
    )
    .expect("both authored branches type-check");
    assert!(build.deferred_generic_requests.is_empty());
    assert!(build.assertion_validation_generic_requests.is_empty());
    let NodeKind::Function(recover, _, _) =
        &function_node_by_name(&build.ast, &paths, &strings, "recover").kind
    else {
        panic!("fixture has its selected callable");
    };
    let validation = build
        .authored_failure_validation
        .expect("static choices need detached facts");
    let equation = &validation.equations[&AstFunctionIdentity::Authored(*recover)];
    assert_eq!(validation.callees.len(), 2);
    let [check] = equation.inactive_catches.as_slice() else {
        panic!("one deferred catch in the discarded arm")
    };
    let [call] = check.check.candidates.as_slice() else {
        panic!("one deferred private call")
    };
    let ImplicitFailureSource::PrivateCall(path) = call.source else {
        panic!("the diagnostic candidate is a call")
    };
    let AuthoredFailureCallee::Generated(rows) = &validation.callees[&path] else {
        panic!("the inactive generic target is retained")
    };
    let [row] = rows.as_slice() else {
        panic!("one concrete call occurrence")
    };
    assert_eq!(row.instance_path, path);
    assert_eq!(row.call_span, call.span);
    assert_eq!(
        strings.resolve(paths.component(row.key.function_path).unwrap()),
        "identity"
    );

    let NodeKind::Function(relay, _, _) =
        &function_node_by_name(&build.ast, &paths, &strings, "relay").kind
    else {
        panic!("fixture has its local target")
    };
    let AuthoredFailureCallee::Bound {
        target: SourceFunctionTarget::Local(local),
        imported_escape,
    } = &validation.callees[relay]
    else {
        panic!("the selected call binds to its exact local owner")
    };
    assert_eq!(local, relay);
    assert_eq!(*imported_escape, None);
}

#[test]
fn typed_ast_retains_equations_only_when_a_static_or_generated_owner_is_possible() {
    let (ordinary, _, _) =
        parse_single_file_ast_build_result("relay {value I32  -> I32:\n    return value\n}\n")
            .unwrap();
    assert!(ordinary.authored_failure_validation.is_none());

    let (generic, _, _) = parse_single_file_ast_build_result(
        "identity type T {value T  -> T:\n    return value\n}\nreturned = identity(3)\n",
    )
    .unwrap();
    assert_eq!(generic.deferred_generic_requests.len(), 1);
    assert!(generic.authored_failure_validation.is_some());
}

#[test]
fn typed_ast_retains_ordinary_no_error_return_boundary() {
    let (build, paths, strings) = parse_single_file_ast_build_result(
        "selected #= false

LocalError = (:
    Rejected,
)

ordinary {  -> I32:
    if selected {
        return 1
    }
    return 2
}
builtin_error {  -> I32, Error!:
    return 2
}

custom_error {  -> I32, LocalError!:
    return 2
}

halt {  -> !:
    assert(false, \"stopped\")
}
",
    )
    .unwrap();
    let validation = build.authored_failure_validation.as_ref().unwrap();
    for (name, ordinary_no_error) in [
        ("ordinary", true),
        ("builtin_error", false),
        ("custom_error", false),
        ("halt", false),
    ] {
        let NodeKind::Function(path, _, _) =
            &function_node_by_name(&build.ast, &paths, &strings, name).kind
        else {
            panic!("the fixture retains {name}");
        };
        assert_eq!(
            validation.equations[&AstFunctionIdentity::Authored(*path)]
                .has_ordinary_no_error_return,
            ordinary_no_error,
            "{name}"
        );
    }
}
