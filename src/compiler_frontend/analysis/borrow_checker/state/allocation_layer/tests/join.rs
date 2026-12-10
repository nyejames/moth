use super::super::super::StoredValue;
use super::super::super::{BorrowState, CapturedValue};
use super::super::identity::FieldKey;

#[test]
fn join_interns_missing_children_in_predecessor_order_for_readonly_attribution() {
    for preinterned in [false, true] {
        for left_is_higher in [false, true] {
            let mut base = BorrowState::new_uninitialized(3);
            for local in 0..3 {
                base.initialize_parameter(local);
            }
            let [low, high, result] = [0, 1, 2].map(|local| base.local_alloc_ids(local).0[0]);
            let (left, right) = if left_is_higher {
                (high, low)
            } else {
                (low, high)
            };
            let field = FieldKey::Field(0);
            if preinterned {
                base.alloc_child(right, field);
                base.alloc_child(left, field);
            }
            let mut first = base.clone();
            let mut second = base;
            let member = StoredValue {
                id: result,
                writable: true,
            };
            first.record_constructed_value(
                left,
                field,
                &CapturedValue::new(vec![member], Vec::new()),
                true,
            );
            second.record_constructed_value(
                right,
                field,
                &CapturedValue::new(vec![member], Vec::new()),
                true,
            );
            first.join_in_place(&second);
            let a = first.alloc_child(left, field);
            let b = first.alloc_child(right, field);
            assert_eq!(
                a < b,
                !preinterned,
                "fresh children must follow predecessor order"
            );
            first.record_constructed_value(
                result,
                field,
                &CapturedValue::new(
                    vec![StoredValue {
                        id: a,
                        writable: false,
                    }],
                    Vec::new(),
                ),
                true,
            );
            first.record_constructed_value(
                result,
                field,
                &CapturedValue::new(
                    vec![StoredValue {
                        id: b,
                        writable: false,
                    }],
                    Vec::new(),
                ),
                true,
            );
            let mut resolved = first.resolve_local_allocs(2);
            first.step_resolved(&mut resolved, field, &[false, false, true]);
            let expected_origin = usize::from(left_is_higher != preinterned);
            assert_eq!(resolved.readonly_source, Some(expected_origin));
        }
    }
}
