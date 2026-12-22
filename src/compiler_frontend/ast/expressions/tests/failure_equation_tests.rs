//! Exercises the detached failure equation on actual typed recursive and handler bodies.

use super::{AuthoredFailureEquation, EquationPredicate, PredicateNode};
use crate::compiler_frontend::ast::ast_nodes::{AstFunctionIdentity, NodeKind};
use crate::compiler_frontend::ast::authored_failure_validation::AuthoredFailureCallee;
use crate::compiler_frontend::ast::expressions::failure_classification::project_failure_equation;
use crate::compiler_frontend::ast::statements::control_flow_exits::{
    StaticIfArm, StaticIfSelections, StaticIfSite,
};
use crate::compiler_frontend::ast::templates::tir::TemplateIrStore;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::tests::ast_fixture_support::function_node_by_name;
use crate::compiler_frontend::tests::parse_support::{
    parse_single_file_ast, parse_single_file_ast_build_result,
};
use std::collections::HashSet;

#[test]
fn authored_failure_equation_closes_recursive_calls_and_gates_the_handler_tail() {
    let source = "routed #= ROUTED

probe {value I32, again Bool  -> I32:
    if again {
        return relay(value)
    }
    if routed {
        return value * 2
    }
    return value
}

relay {value I32  -> I32:
    return probe(value, false)
}

helper {value I32  -> I32:
    loop true {
        matches = probe(value, false) is relay(value) catch {
            break
        }
    }
    return value * 3
}

handler {value I32  -> I32:
    matches = probe(value, false) is relay(value) catch {
        product = value * 5
        then product is 1
    }
    return value
}
";

    for routed in [false, true] {
        let (ast, path_fork, strings) =
            parse_single_file_ast(&source.replace("ROUTED", if routed { "true" } else { "false" }));
        let mut equations = Vec::new();
        let mut names = Vec::new();
        for node in &ast.nodes {
            let NodeKind::Function(path, signature, body) = &node.kind else {
                continue;
            };
            let name = path_fork
                .component(*path)
                .expect("the fixture function has a name");
            names.push(strings.resolve(name));
            equations.push((
                *path,
                project_failure_equation(
                    body,
                    &signature.return_contract,
                    &TemplateIrStore::new(),
                    &ast.const_values,
                    &ast.expressions,
                    &StaticIfSelections::default(),
                )
                .expect("the fixture has a typed body"),
            ));
        }
        names.sort_unstable();
        assert_eq!(names, ["handler", "helper", "probe", "relay"]);

        let mut active = HashSet::new();
        loop {
            let next = equations
                .iter()
                .filter_map(|(path, equation)| {
                    equation
                        .evaluate_for_test(&[], |target| active.contains(&target))
                        .0
                        .then_some(*path)
                })
                .collect::<HashSet<_>>();
            if next == active {
                break;
            }
            assert!(
                active.is_subset(&next),
                "a recursive equation only adds escaping paths"
            );
            active = next;
        }
        assert_eq!(active.len(), if routed { 4 } else { 0 });
    }
}

#[test]
fn failure_equation_demands_generic_calls_only_through_selected_routes() {
    let (build, paths, strings) = parse_single_file_ast_build_result(
        "excluded #= false

left_probe {value I32  -> I32:
    return value * 2
}

right_probe {value I32  -> I32:
    return value * 3
}

handler_identity type T {value T  -> T:
    return value
}

discarded_identity type T {value T  -> T:
    return value
}

recover {value I32  -> I32:
    matches = left_probe(value) is right_probe(value) catch {
        if excluded {
            then discarded_identity(\"discarded\") is \"ignored\"
        }
        then handler_identity(\"handled\") is \"ok\"
    }
    return value
}
",
    )
    .unwrap();
    let find_function = |name| match &function_node_by_name(&build.ast, &paths, &strings, name).kind
    {
        NodeKind::Function(path, _, _) => *path,
        _ => panic!("the fixture name is an authored callable"),
    };
    let left = find_function("left_probe");
    let right = find_function("right_probe");
    let captures = build.authored_failure_validation.as_ref().unwrap();
    let equation = &captures.equations[&AstFunctionIdentity::Authored(find_function("recover"))];
    let (handler, handler_span) = captures
        .callees
        .iter()
        .find_map(|(path, callee)| {
            let AuthoredFailureCallee::Generated(rows) = callee else {
                return None;
            };
            rows.iter()
                .find(|row| {
                    strings.resolve(paths.component(row.key.function_path).unwrap())
                        == "handler_identity"
                })
                .map(|row| (*path, row.call_span))
        })
        .expect("the concrete handler call is a failure leaf");

    let mut demanded = Vec::new();
    let closed = equation
        .evaluator(&[], |path, span: Option<SourceSpan>| {
            assert!(span.is_some(), "fixture calls have authored spans");
            demanded.push((path, span));
            if path == left || path == right {
                Ok(false)
            } else {
                Err(path)
            }
        })
        .escape();
    assert_eq!(closed, Ok(false));
    let [(first, first_span), (second, _)] = demanded.as_slice() else {
        panic!("only the two protected calls are demanded")
    };
    assert_eq!((*first, *second), (left, right));
    let first_span = *first_span;

    demanded.clear();
    let open = equation
        .evaluator(&[], |path, span| {
            demanded.push((path, span));
            if path == left || path == handler {
                Ok(true)
            } else {
                Err(path)
            }
        })
        .escape();
    assert_eq!(open, Ok(true));
    assert_eq!(demanded, [(left, first_span), (handler, handler_span)]);
}

#[test]
fn failure_equation_memoises_a_path_at_its_first_visited_call_span() {
    let path = PathId::ROOT;
    let mut spans = ExtendedSpanBuilder::new();
    let mut span = |start| {
        Some(SourceSpan::new(
            SourceId::from_index(0),
            LocalSpan::exact(start, 3, &mut spans).unwrap(),
        ))
    };
    let skipped = span(10);
    let first = span(20);
    let second = span(30);
    let node = EquationPredicate::Node;
    let equation = AuthoredFailureEquation {
        predicates: vec![
            PredicateNode::StaticArm {
                arm: StaticIfArm {
                    site: StaticIfSite::Statement(path),
                    then_branch: true,
                },
                selected_then: false,
            },
            PredicateNode::Call {
                target: path,
                span: skipped,
            },
            PredicateNode::Through(node(0), node(1)),
            PredicateNode::Call {
                target: path,
                span: first,
            },
            PredicateNode::Call {
                target: path,
                span: second,
            },
            PredicateNode::Through(node(3), node(4)),
            PredicateNode::Either(node(2), node(5)),
        ],
        escape: node(6),
        has_ordinary_no_error_return: true,
        inactive_catches: Vec::new(),
        inactive_assertions: Vec::new(),
    };
    let mut lookups = Vec::new();
    let mut evaluation = equation.evaluator(&[], |target, span| {
        lookups.push((target, span));
        if lookups.len() == 1 {
            Err(span)
        } else {
            Ok(true)
        }
    });
    assert_eq!(evaluation.escape(), Err(first));
    assert_eq!(evaluation.escape(), Ok(true));
    drop(evaluation);
    assert_eq!(lookups, [(path, first), (path, first)]);
}
