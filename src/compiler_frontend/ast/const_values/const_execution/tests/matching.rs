//! Guard-result validation over actual interpreter storage and selected captures.

use super::*;
use crate::compiler_frontend::ast::const_values::const_execution::budget::ExecutionBudget;
use crate::compiler_frontend::ast::const_values::const_execution::state::{
    ConstExecutionServices, ExecutionState,
};
use crate::compiler_frontend::ast::const_values::const_execution::storage::AccessSite;
use crate::compiler_frontend::ast::const_values::const_execution::tests::empty_module_scope;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use rustc_hash::FxHashMap;

#[test]
fn guard_edges_reject_invalidated_selection_and_allow_disjoint_later_capture() {
    // Exercise both outcomes at the interpreter's actual guard-result boundary.
    // The third case leaves the selected capture valid and tests a later attempt.
    for accepted in [false, true] {
        for mutation in ["subject", "capture", "sibling"] {
            let mut builder = AstExpressionBuilder::new().expect("builder");
            let mut constants = ConstValueStore::default();
            let false_shape = constants
                .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(false), None)
                .expect("false value");
            let true_shape = constants
                .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
                .expect("true value");
            let subject_shape = constants
                .insert_resolved(
                    builtin_type_ids::BOOL,
                    ConstValuePayload::OptionSome(false_shape),
                    None,
                )
                .expect("subject shape");
            let mut strings = StringTable::new();
            let scope = empty_module_scope();
            let types = TypeEnvironment::default();
            let paths = PathInternerFork::empty();
            let executables = FxHashMap::default();
            let mut state = ExecutionState::default();
            let mut budget = ExecutionBudget::new(constants.execution_meter());
            let mut services = ConstExecutionServices {
                builder: &mut builder,
                constants: &mut constants,
                executables: &executables,
                scope: &scope,
                string_table: &mut strings,
                types: &types,
                path_fork: &paths,
            };
            let mut interpreter = services.interpreter(&mut budget, &mut state);
            let site = AccessSite::default();
            let scalar = LiveValue::leaf(false_shape, Permission::Writable);
            let subject = interpreter
                .state
                .storage
                .allocate(
                    subject_shape,
                    [scalar, scalar].into_iter(),
                    interpreter.budget,
                )
                .expect("subject");
            let root = interpreter
                .state
                .storage
                .bind_slot(subject, Permission::Writable, site, interpreter.budget)
                .expect("subject binding");
            let value = interpreter
                .state
                .storage
                .read(root.place(), site, interpreter.budget)
                .ok()
                .expect("subject value");
            let (value, outer) = interpreter
                .state
                .storage
                .select(value, Some(root.place()), site, interpreter.budget)
                .ok()
                .expect("outer witness");
            let (value, inner) = interpreter
                .state
                .storage
                .select(value, None, site, interpreter.budget)
                .ok()
                .expect("inner witness");
            let capture_path = PathId::try_from_index(1).expect("capture path");
            let pattern = MatchPattern::OptionPresentCapture {
                binding_path: capture_path,
                inner_type_id: builtin_type_ids::BOOL,
                mutable: false,
                span: None,
                binding_span: None,
            };
            let mut bindings = FrameBindings::default();
            let mut captures = ScratchVec::new();
            assert!(
                interpreter
                    .pattern_matches(&pattern, value, &mut bindings, &mut captures)
                    .expect("matching pattern")
            );
            let target = match mutation {
                "subject" => root.place(),
                "capture" => interpreter
                    .state
                    .storage
                    .project(value, 0)
                    .expect("projection")
                    .expect("capture"),
                _ => interpreter
                    .state
                    .storage
                    .project(value, 1)
                    .expect("projection")
                    .expect("sibling"),
            };
            let replacement = if mutation == "subject" {
                subject
            } else {
                LiveValue::leaf(true_shape, Permission::Writable)
            };
            assert!(matches!(
                interpreter
                    .state
                    .storage
                    .replace(target, replacement, site, interpreter.budget,),
                Ok(true)
            ));
            let outcome = interpreter.finish_match_guard(Some(accepted), outer, inner, &captures);
            if mutation != "sibling" {
                assert!(
                    matches!(outcome, Err(ConstantFoldError::Diagnostic(_))),
                    "{mutation}, {accepted}"
                );
                continue;
            }
            assert!(matches!(outcome, Ok(Some(result)) if result == accepted));
            if !accepted {
                let mut later = ScratchVec::new();
                assert!(
                    interpreter
                        .pattern_matches(&pattern, value, &mut bindings, &mut later)
                        .expect("later arm")
                );
                let captured = bindings.get(&capture_path).expect("later capture").place();
                let captured = interpreter
                    .state
                    .storage
                    .read(captured, site, interpreter.budget)
                    .ok()
                    .expect("later value");
                assert_eq!(captured.shape, false_shape);
                let sibling = interpreter
                    .state
                    .storage
                    .project(value, 1)
                    .expect("projection")
                    .expect("sibling");
                let sibling = interpreter
                    .state
                    .storage
                    .read(sibling, site, interpreter.budget)
                    .ok()
                    .expect("sibling value");
                assert_eq!(sibling.shape, true_shape);
            }
        }
    }
}
