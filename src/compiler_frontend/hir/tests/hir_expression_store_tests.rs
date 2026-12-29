//! Dense HIR expression-store invariants.
//!
//! WHAT: checks row identity, typed side ranges, growth, freezing and scalar remapping.
//! WHY: every durable expression edge and variable payload must stay in one module-owned store.

use crate::compiler_frontend::ast::const_values::store::ConstStringPiece;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::CompilerCapacityExceededView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, DiagnosticBag, HirCapacityResource,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expression_store::{
    HirConstructionFailure, HirExpressionStore, HirExpressionStoreTestLimits, HirMapEntryRange,
    HirProjection, HirProjectionRange, HirStringPieceRange, HirStructFieldRange, HirValueRange,
    HirVariantFieldRange,
};
use crate::compiler_frontend::hir::expressions::{
    HirExpression, HirExpressionKind, HirMapEntry, HirVariantCarrier, HirVariantField,
    OPTION_SOME_VARIANT_INDEX, ValueKind,
};
use crate::compiler_frontend::hir::ids::{
    ChoiceId, FieldId, FunctionId, HirValueId, LocalId, RegionId,
};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_tests::test_support::run_stack_budgeted_child;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

fn row(kind: HirExpressionKind) -> HirExpression {
    HirExpression {
        kind,
        ty: TypeId(0),
        value_kind: ValueKind::RValue,
        region: RegionId(0),
        span: None,
    }
}

/// One exact `I32` payload for store rows.
///
/// WHY: store mechanics tests only need a stable literal payload, so they pin the `I32` width here.
fn i32_kind(value: i64) -> HirExpressionKind {
    HirExpressionKind::FixedScalar(
        FixedScalarValue::signed(FixedScalar::I32, value).expect("test literal fits I32"),
    )
}

fn assert_capacity_diagnostic<T>(
    result: Result<T, HirConstructionFailure>,
    resource: HirCapacityResource,
    span: SourceSpan,
) {
    let diagnostic = match result {
        Err(HirConstructionFailure::Diagnosed(diagnostic)) => diagnostic,
        Err(HirConstructionFailure::Infrastructure(error)) => {
            panic!("expected HIR capacity diagnostic, got infrastructure error: {error:?}")
        }
        Ok(_) => panic!("expected HIR capacity diagnostic"),
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = diagnostics.first().expect("capacity draft should compact");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0037");
    assert!(matches!(diagnostic.primary_site(), SiteRef::Local(actual) if actual == span));
    let capacity = diagnostic
        .family_view::<CompilerCapacityExceededView>()
        .expect("capacity diagnostic should retain its typed resource");
    assert_eq!(capacity.resource, CapacityResource::from(resource));
}

fn nonempty_test_span() -> SourceSpan {
    test_span(1, 9)
}

fn test_span(source_index: usize, start: u32) -> SourceSpan {
    let mut extended = crate::compiler_frontend::source::ExtendedSpanBuilder::new();
    let local = LocalSpan::exact(start, 4, &mut extended).expect("short test span should fit");
    SourceSpan::new(SourceId::from_index(source_index), local)
}

fn is_infrastructure<T>(result: Result<T, HirConstructionFailure>) -> bool {
    matches!(result, Err(HirConstructionFailure::Infrastructure(_)))
}

#[test]
fn module_store_issues_row_positions_including_zero() {
    let mut module = HirModule::new();
    let first = module
        .expressions
        .append_expression(row(i32_kind(12)))
        .expect("first row should fit");
    let second = module
        .expressions
        .append_expression(row(HirExpressionKind::Bool(true)))
        .expect("second row should fit");

    assert_eq!(first, HirValueId(0));
    assert_eq!(second, HirValueId(1));
    assert!(matches!(
        &module.expressions.expression(first).kind,
        HirExpressionKind::FixedScalar(value) if value.as_i64() == Some(12)
    ));
    assert!(matches!(
        &module.expressions.expression(second).kind,
        HirExpressionKind::Bool(true)
    ));
}

#[test]
fn typed_ranges_read_empty_and_nonempty_payloads() {
    let mut store = HirExpressionStore::default();
    let child = store
        .append_expression(row(i32_kind(7)))
        .expect("expression row should fit");

    assert!(store.values(HirValueRange::empty()).is_empty());
    let empty_struct_fields = store.append_struct_fields(&[], None).unwrap();
    assert!(store.struct_fields(empty_struct_fields).is_empty());
    assert!(
        store
            .variant_fields(HirVariantFieldRange::empty())
            .is_empty()
    );
    let empty_map_entries = store.append_map_entries(&[], None).unwrap();
    assert!(store.map_entries(empty_map_entries).is_empty());
    let empty_string_pieces = store.append_string_pieces(&[], None).unwrap();
    assert!(store.string_pieces(empty_string_pieces).is_empty());
    assert!(store.projections(HirProjectionRange::empty()).is_empty());

    let value_range = store
        .append_values(&[child], None)
        .expect("value range should fit");
    let field_range = store
        .append_struct_fields(&[(FieldId(3), child)], None)
        .expect("field range should fit");
    let variant_range = store
        .append_variant_fields(
            &[HirVariantField {
                name: Some(StringId::from_index(4)),
                value: child,
            }],
            None,
        )
        .expect("variant range should fit");
    let entry_range = store
        .append_map_entries(
            &[HirMapEntry {
                key: child,
                value: child,
            }],
            None,
        )
        .expect("map entry range should fit");
    let piece_range = store
        .append_string_pieces(
            &[
                ConstStringPiece::Text(StringId::from_index(5)),
                ConstStringPiece::SiteRoot(0),
            ],
            None,
        )
        .expect("string piece range should fit");
    let prefix = store
        .extend_projections(
            HirProjectionRange::empty(),
            HirProjection::Field(FieldId(6)),
            None,
        )
        .expect("field fits");
    let projection_range = store
        .extend_projections(prefix, HirProjection::Index(child), None)
        .expect("projection range should fit");

    assert_eq!(store.values(value_range), &[child]);
    assert_eq!(store.struct_fields(field_range), &[(FieldId(3), child)]);
    assert_eq!(store.variant_fields(variant_range)[0].value, child);
    assert_eq!(store.map_entries(entry_range)[0].key, child);
    assert_eq!(store.map_entries(entry_range)[0].value, child);
    assert_eq!(
        store.string_pieces(piece_range),
        &[
            ConstStringPiece::Text(StringId::from_index(5)),
            ConstStringPiece::SiteRoot(0)
        ]
    );
    assert_eq!(
        store.projections(projection_range),
        &[
            HirProjection::Field(FieldId(6)),
            HirProjection::Index(child),
        ]
    );
}

#[test]
fn growth_preserves_row_ids_and_previous_ranges() {
    let mut store = HirExpressionStore::with_capacity(1, 1);
    let first = store
        .append_expression(row(i32_kind(1)))
        .expect("first row should fit");
    let first_values = store
        .append_values(&[first], None)
        .expect("first value range should fit");
    let first_fields = store
        .append_struct_fields(&[(FieldId(1), first)], None)
        .expect("first struct field range should fit");
    let first_variant_fields = store
        .append_variant_fields(
            &[HirVariantField {
                name: Some(StringId::from_index(1)),
                value: first,
            }],
            None,
        )
        .expect("first variant field range should fit");
    let first_map_entries = store
        .append_map_entries(
            &[HirMapEntry {
                key: first,
                value: first,
            }],
            None,
        )
        .expect("first map entry range should fit");
    let first_string_pieces = store
        .append_string_pieces(&[ConstStringPiece::Text(StringId::from_index(1))], None)
        .expect("first string piece range should fit");
    let first_projections = store
        .extend_projections(
            HirProjectionRange::empty(),
            HirProjection::Index(first),
            None,
        )
        .expect("first projection range should fit");

    for value in 2..=32 {
        let value_id = store
            .append_expression(row(i32_kind(i64::from(value))))
            .expect("growth should preserve valid row IDs");
        store
            .append_values(&[value_id], None)
            .expect("growth should preserve valid value ranges");
        store
            .append_struct_fields(&[(FieldId(value as u32), value_id)], None)
            .expect("growth should preserve valid struct field ranges");
        store
            .append_variant_fields(
                &[HirVariantField {
                    name: Some(StringId::from_index(value as u32)),
                    value: value_id,
                }],
                None,
            )
            .expect("growth should preserve valid variant field ranges");
        store
            .append_map_entries(
                &[HirMapEntry {
                    key: value_id,
                    value: value_id,
                }],
                None,
            )
            .expect("growth should preserve valid map entry ranges");
        store
            .append_string_pieces(
                &[ConstStringPiece::Text(StringId::from_index(value as u32))],
                None,
            )
            .expect("growth should preserve valid string piece ranges");
        store
            .extend_projections(
                HirProjectionRange::empty(),
                HirProjection::Index(value_id),
                None,
            )
            .expect("growth should preserve valid projection ranges");
    }

    assert!(matches!(
        &store.expression(first).kind,
        HirExpressionKind::FixedScalar(value) if value.as_i64() == Some(1)
    ));
    assert_eq!(store.values(first_values), &[first]);
    assert_eq!(store.struct_fields(first_fields), &[(FieldId(1), first)]);
    assert_eq!(store.variant_fields(first_variant_fields)[0].value, first);
    assert_eq!(store.map_entries(first_map_entries)[0].key, first);
    assert_eq!(
        store.string_pieces(first_string_pieces),
        &[ConstStringPiece::Text(StringId::from_index(1))]
    );
    assert_eq!(
        store.projections(first_projections),
        &[HirProjection::Index(first)]
    );
    let measurements = store.measurements();
    assert!(measurements.rows.growth_events > 0);
    assert!(measurements.values.growth_events > 0);
    assert!(measurements.struct_fields.growth_events > 0);
    assert!(measurements.variant_fields.growth_events > 0);
    assert!(measurements.map_entries.growth_events > 0);
    assert!(measurements.string_pieces.growth_events > 0);
    assert!(measurements.projections.growth_events > 0);
}

#[test]
fn test_limits_reject_each_append_without_mutating_the_store() {
    let mut store = HirExpressionStore::with_test_limits(HirExpressionStoreTestLimits {
        rows: 1,
        values: 1,
        struct_fields: 1,
        variant_fields: 1,
        map_entries: 1,
        string_pieces: 1,
        projections: 1,
    });
    let child = HirValueId(0);

    let row_id = store
        .append_expression(row(i32_kind(0)))
        .expect("first row should fit below the test limit");
    assert_eq!(row_id, child);
    store
        .append_values(&[child], None)
        .expect("first value range should fit below the test limit");
    store
        .append_struct_fields(&[(FieldId(1), child)], None)
        .expect("first field range should fit below the test limit");
    store
        .append_variant_fields(
            &[HirVariantField {
                name: None,
                value: child,
            }],
            None,
        )
        .expect("first variant range should fit below the test limit");
    store
        .append_map_entries(
            &[HirMapEntry {
                key: child,
                value: child,
            }],
            None,
        )
        .expect("first map entry should fit below the test limit");
    store
        .append_string_pieces(&[ConstStringPiece::SiteRoot(0)], None)
        .expect("first string piece should fit below the test limit");
    store
        .extend_projections(
            HirProjectionRange::empty(),
            HirProjection::Field(FieldId(1)),
            None,
        )
        .expect("first projection should fit below the test limit");
    let before_rejected_appends = store.measurements();
    let span = nonempty_test_span();

    let mut rejected_row = row(i32_kind(1));
    rejected_row.span = Some(span);
    assert_capacity_diagnostic(
        store.append_expression(rejected_row),
        HirCapacityResource::ExpressionRows,
        span,
    );
    assert_capacity_diagnostic(
        store.append_values(&[child], Some(span)),
        HirCapacityResource::ValueEdges,
        span,
    );
    assert_capacity_diagnostic(
        store.append_struct_fields(&[(FieldId(1), child)], Some(span)),
        HirCapacityResource::StructFields,
        span,
    );
    assert_capacity_diagnostic(
        store.append_variant_fields(
            &[HirVariantField {
                name: None,
                value: child,
            }],
            Some(span),
        ),
        HirCapacityResource::VariantFields,
        span,
    );
    assert_capacity_diagnostic(
        store.append_map_entries(
            &[HirMapEntry {
                key: child,
                value: child,
            }],
            Some(span),
        ),
        HirCapacityResource::MapEntries,
        span,
    );
    assert_capacity_diagnostic(
        store.append_string_pieces(&[ConstStringPiece::SiteRoot(0)], Some(span)),
        HirCapacityResource::StringPieces,
        span,
    );
    assert_capacity_diagnostic(
        store.extend_projections(
            HirProjectionRange::empty(),
            HirProjection::Field(FieldId(1)),
            Some(span),
        ),
        HirCapacityResource::PlaceProjections,
        span,
    );

    assert_eq!(store.measurements(), before_rejected_appends);
}

#[test]
fn checked_side_ranges_accept_exact_u32_bounds_and_reject_overflow() {
    let store = HirExpressionStore::default();
    let span = nonempty_test_span();

    let empty_at_maximum_start: HirValueRange = store
        .checked_side_range(
            u32::MAX as usize,
            0,
            HirCapacityResource::ValueEdges,
            None,
            None,
        )
        .expect("an empty range may start at the maximum u32 coordinate");
    assert_eq!(empty_at_maximum_start.start, u32::MAX);
    assert_eq!(empty_at_maximum_start.length, 0);

    let maximum_length: HirValueRange = store
        .checked_side_range(
            0,
            u32::MAX as usize,
            HirCapacityResource::ValueEdges,
            None,
            None,
        )
        .expect("a half-open range may end exactly at the maximum u32 coordinate");
    assert_eq!(maximum_length.start, 0);
    assert_eq!(maximum_length.length, u32::MAX);

    let resource = HirCapacityResource::ValueEdges;
    assert_capacity_diagnostic(
        store.checked_side_range::<HirValueRange>(u32::MAX as usize, 1, resource, Some(span), None),
        resource,
        span,
    );
    assert_capacity_diagnostic(
        store.checked_side_range::<HirValueRange>(usize::MAX, 1, resource, Some(span), None),
        resource,
        span,
    );
}

#[test]
fn checked_range_accessors_reject_out_of_bounds_and_overflowing_ranges() {
    let mut store = HirExpressionStore::default();
    let value = store
        .append_expression(row(i32_kind(1)))
        .expect("expression row should fit");
    let values = store
        .append_values(&[value], None)
        .expect("value range should fit");
    let struct_fields = store
        .append_struct_fields(&[(FieldId(1), value)], None)
        .expect("struct field range should fit");
    let variant_fields = store
        .append_variant_fields(&[HirVariantField { name: None, value }], None)
        .expect("variant field range should fit");
    let map_entries = store
        .append_map_entries(&[HirMapEntry { key: value, value }], None)
        .expect("map entry range should fit");
    let string_pieces = store
        .append_string_pieces(&[ConstStringPiece::SiteRoot(0)], None)
        .expect("string piece range should fit");
    let projections = store
        .extend_projections(
            HirProjectionRange::empty(),
            HirProjection::Field(FieldId(1)),
            None,
        )
        .expect("projection range should fit");

    assert!(store.get_values(values).is_some());
    assert!(store.get_struct_fields(struct_fields).is_some());
    assert!(store.get_variant_fields(variant_fields).is_some());
    assert!(store.get_map_entries(map_entries).is_some());
    assert!(store.get_string_pieces(string_pieces).is_some());
    assert!(store.get_projections(projections).is_some());

    assert!(
        store
            .get_values(HirValueRange::from_checked_parts(1, 1))
            .is_none()
    );
    assert!(
        store
            .get_struct_fields(HirStructFieldRange::from_checked_parts(1, 1))
            .is_none()
    );
    assert!(
        store
            .get_variant_fields(HirVariantFieldRange::from_checked_parts(1, 1))
            .is_none()
    );
    assert!(
        store
            .get_map_entries(HirMapEntryRange::from_checked_parts(1, 1))
            .is_none()
    );
    assert!(
        store
            .get_string_pieces(HirStringPieceRange::from_checked_parts(1, 1))
            .is_none()
    );
    assert!(
        store
            .get_projections(HirProjectionRange::from_checked_parts(1, 1))
            .is_none()
    );

    assert!(
        store
            .get_values(HirValueRange::from_checked_parts(u32::MAX, 1))
            .is_none()
    );
    assert!(
        store
            .get_struct_fields(HirStructFieldRange::from_checked_parts(u32::MAX, 1))
            .is_none()
    );
    assert!(
        store
            .get_variant_fields(HirVariantFieldRange::from_checked_parts(u32::MAX, 1))
            .is_none()
    );
    assert!(
        store
            .get_map_entries(HirMapEntryRange::from_checked_parts(u32::MAX, 1))
            .is_none()
    );
    assert!(
        store
            .get_string_pieces(HirStringPieceRange::from_checked_parts(u32::MAX, 1))
            .is_none()
    );
    assert!(
        store
            .get_projections(HirProjectionRange::from_checked_parts(u32::MAX, 1))
            .is_none()
    );
}

#[test]
fn places_keep_flat_root_outward_field_and_index_order() {
    let mut store = HirExpressionStore::default();
    let index = store
        .append_expression(row(i32_kind(2)))
        .expect("index expression should fit");
    let place = HirPlace::local(LocalId(9))
        .with_field(FieldId(2), &mut store, None)
        .expect("field projection should fit")
        .with_index(index, &mut store, None)
        .expect("index projection should fit");
    let extended_place = place
        .with_field(FieldId(8), &mut store, None)
        .expect("extended field projection should fit");

    assert_eq!(
        store.projections(extended_place.projections),
        &[
            HirProjection::Field(FieldId(2)),
            HirProjection::Index(index),
            HirProjection::Field(FieldId(8)),
        ]
    );
    assert_eq!(extended_place.root, LocalId(9));
    assert_eq!(
        store.projections(place.projections),
        &[
            HirProjection::Field(FieldId(2)),
            HirProjection::Index(index)
        ]
    );
}

#[test]
fn place_index_values_iterate_projection_order_from_either_end() {
    let mut store = HirExpressionStore::default();
    let first = store
        .append_expression(row(i32_kind(1)))
        .expect("first index expression should fit");
    let second = store
        .append_expression(row(i32_kind(2)))
        .expect("second index expression should fit");
    let third = store
        .append_expression(row(i32_kind(3)))
        .expect("third index expression should fit");
    let place = HirPlace::local(LocalId(9))
        .with_index(first, &mut store, None)
        .expect("first index projection should fit")
        .with_field(FieldId(4), &mut store, None)
        .expect("field projection should fit")
        .with_projection(
            HirProjection::Payload {
                choice: ChoiceId(1),
                variant: 2,
                field: 3,
            },
            &mut store,
            None,
        )
        .expect("payload projection should fit")
        .with_projection(HirProjection::OptionInner, &mut store, None)
        .expect("option projection should fit")
        .with_index(second, &mut store, None)
        .expect("second index projection should fit")
        .with_index(third, &mut store, None)
        .expect("third index projection should fit");

    assert_eq!(
        store.place_index_values(place).collect::<Vec<_>>(),
        vec![first, second, third]
    );
    assert_eq!(
        store.place_index_values(place).rev().collect::<Vec<_>>(),
        vec![third, second, first]
    );

    // WHY: both ends consume one shared cursor, so mixed-end reads must never revisit an index.
    let mut indexes = store.place_index_values(place);
    assert_eq!(indexes.next(), Some(first));
    assert_eq!(indexes.next_back(), Some(third));
    assert_eq!(indexes.next(), Some(second));
    assert_eq!(indexes.next(), None);
    assert_eq!(indexes.next_back(), None);
}

#[test]
fn branched_place_prefixes_survive_store_growth_and_extension() {
    let mut store = HirExpressionStore::default();
    let index = store
        .append_expression(row(i32_kind(2)))
        .expect("index expression should fit");
    let prefix = HirPlace::local(LocalId(9))
        .with_field(FieldId(2), &mut store, None)
        .expect("first field projection should fit");

    for offset in 0..32 {
        HirPlace::local(LocalId(100 + offset))
            .with_field(FieldId(offset), &mut store, None)
            .expect("unrelated place should grow the projection store");
    }
    assert!(store.measurements().projections.growth_events > 0);

    let extended = prefix
        .with_index(index, &mut store, None)
        .expect("branched prefix should survive store growth");
    let tail_prefix = HirPlace::local(LocalId(20))
        .with_field(FieldId(3), &mut store, None)
        .expect("new path should append at the store tail");
    let tail_extended = tail_prefix
        .with_field(FieldId(5), &mut store, None)
        .expect("tail-contiguous extension should fit");
    let sibling = HirPlace::local(LocalId(10))
        .with_field(FieldId(8), &mut store, None)
        .expect("sibling path should fit");
    let branch = prefix
        .with_field(FieldId(4), &mut store, None)
        .expect("branched extension should copy its prefix");

    assert_eq!(
        store.projections(prefix.projections),
        &[HirProjection::Field(FieldId(2))]
    );
    assert_eq!(
        store.projections(extended.projections),
        &[
            HirProjection::Field(FieldId(2)),
            HirProjection::Index(index)
        ]
    );
    assert_eq!(
        store.projections(tail_prefix.projections),
        &[HirProjection::Field(FieldId(3))]
    );
    assert_eq!(
        store.projections(tail_extended.projections),
        &[
            HirProjection::Field(FieldId(3)),
            HirProjection::Field(FieldId(5))
        ]
    );
    assert_eq!(
        store.projections(sibling.projections),
        &[HirProjection::Field(FieldId(8))]
    );
    assert_eq!(
        store.projections(branch.projections),
        &[
            HirProjection::Field(FieldId(2)),
            HirProjection::Field(FieldId(4))
        ]
    );
}

#[test]
fn tail_place_extension_checks_capacity_before_appending() {
    let span = nonempty_test_span();
    let mut store = HirExpressionStore::with_test_limits(HirExpressionStoreTestLimits {
        projections: 1,
        ..HirExpressionStoreTestLimits::default()
    });
    let prefix = HirPlace::local(LocalId(9))
        .with_field(FieldId(2), &mut store, None)
        .expect("first projection should fit");
    let before_rejected_append = store.measurements();

    assert_capacity_diagnostic(
        prefix.with_field(FieldId(4), &mut store, Some(span)),
        HirCapacityResource::PlaceProjections,
        span,
    );

    assert_eq!(store.measurements(), before_rejected_append);
    assert_eq!(
        store.projections(prefix.projections),
        &[HirProjection::Field(FieldId(2))]
    );
}

#[test]
fn linear_place_chains_retain_only_their_current_projections() {
    for depth in [1usize, 8, 64, 256] {
        let mut store = HirExpressionStore::default();
        let mut place = HirPlace::local(LocalId(9));
        let mut prefixes = Vec::with_capacity(depth);

        for field in 0..depth {
            place = place
                .with_field(FieldId(field as u32), &mut store, None)
                .expect("place projection should fit");
            prefixes.push(place.projections);
        }

        for (length, prefix) in prefixes.into_iter().enumerate() {
            let expected: Vec<_> = (0..=length)
                .map(|field| HirProjection::Field(FieldId(field as u32)))
                .collect();
            assert_eq!(store.projections(prefix), expected);
        }

        store.freeze();
        let projections = store.measurements().projections;
        assert_eq!(projections.len, depth);
        assert_eq!(projections.retained_capacity, depth);
        let frozen_bytes = projections.retained_capacity * std::mem::size_of::<HirProjection>();
        assert_eq!(frozen_bytes, depth * std::mem::size_of::<HirProjection>());
    }
}

#[test]
fn freeze_keeps_exact_capacity_and_rejects_every_append_family() {
    let mut store = HirExpressionStore::with_test_limits(HirExpressionStoreTestLimits {
        rows: 1,
        values: 1,
        struct_fields: 1,
        variant_fields: 1,
        map_entries: 1,
        string_pieces: 1,
        projections: 1,
    });
    let value = store
        .append_expression(row(i32_kind(1)))
        .expect("expression row should fit");
    let value_range = store
        .append_values(&[value], None)
        .expect("value range should fit");
    let field_range = store
        .append_struct_fields(&[(FieldId(2), value)], None)
        .expect("field range should fit");
    let variant_range = store
        .append_variant_fields(
            &[HirVariantField {
                name: Some(StringId::from_index(3)),
                value,
            }],
            None,
        )
        .expect("variant range should fit");
    let entry_range = store
        .append_map_entries(&[HirMapEntry { key: value, value }], None)
        .expect("map entry range should fit");
    let piece_range = store
        .append_string_pieces(&[ConstStringPiece::SiteRoot(0)], None)
        .expect("string piece range should fit");
    let projection_range = store
        .extend_projections(
            HirProjectionRange::empty(),
            HirProjection::Index(value),
            None,
        )
        .expect("projection range should fit");

    store.freeze();
    assert!(store.is_frozen());
    let frozen = store.measurements();
    for buffer in [
        frozen.rows,
        frozen.values,
        frozen.struct_fields,
        frozen.variant_fields,
        frozen.map_entries,
        frozen.string_pieces,
        frozen.projections,
    ] {
        assert_eq!(buffer.retained_capacity, buffer.len);
    }
    assert_eq!(store.values(value_range), &[value]);
    assert_eq!(store.struct_fields(field_range), &[(FieldId(2), value)]);
    assert_eq!(store.variant_fields(variant_range)[0].value, value);
    assert_eq!(store.map_entries(entry_range)[0].value, value);
    assert_eq!(
        store.string_pieces(piece_range),
        &[ConstStringPiece::SiteRoot(0)]
    );
    assert_eq!(
        store.projections(projection_range),
        &[HirProjection::Index(value)]
    );

    assert!(is_infrastructure(
        store.append_expression(row(HirExpressionKind::Bool(true)))
    ));
    assert!(is_infrastructure(store.append_values(&[value], None)));
    assert!(is_infrastructure(
        store.append_struct_fields(&[(FieldId(4), value)], None)
    ));
    assert!(is_infrastructure(store.append_variant_fields(
        &[HirVariantField { name: None, value }],
        None
    )));
    assert!(is_infrastructure(
        store.append_map_entries(&[HirMapEntry { key: value, value }], None)
    ));
    assert!(is_infrastructure(
        store.append_string_pieces(&[ConstStringPiece::SiteRoot(0)], None)
    ));
    assert!(is_infrastructure(store.extend_projections(
        HirProjectionRange::empty(),
        HirProjection::Field(FieldId(4)),
        None
    )));
    assert_eq!(store.measurements(), frozen);
}

#[test]
fn scalar_remapping_preserves_ids_and_ranges_before_and_after_freeze() {
    for freeze_before_remap in [false, true] {
        let mut source = StringTable::new();
        let old_name = source.intern("old-field-name");
        let mut destination = StringTable::new();
        destination.intern("destination-prefix");
        let remap = destination.merge_from(&source);
        let remapped_name = remap.get(old_name);
        assert_ne!(old_name, remapped_name);

        let mut store = HirExpressionStore::default();
        let value = store
            .append_expression(row(i32_kind(1)))
            .expect("expression row should fit");
        let variant_range = store
            .append_variant_fields(
                &[HirVariantField {
                    name: Some(old_name),
                    value,
                }],
                None,
            )
            .expect("variant range should fit");
        let piece_range = store
            .append_string_pieces(&[ConstStringPiece::Text(old_name)], None)
            .expect("string piece range should fit");

        if freeze_before_remap {
            store.freeze();
        }
        store.remap_string_ids(&remap);

        assert!(matches!(
            &store.expression(value).kind,
            HirExpressionKind::FixedScalar(payload) if payload.as_i64() == Some(1)
        ));
        assert_eq!(
            store.variant_fields(variant_range)[0].name,
            Some(remapped_name)
        );
        assert_eq!(
            store.string_pieces(piece_range),
            &[ConstStringPiece::Text(remapped_name)]
        );
    }
}

#[test]
fn metadata_replacements_reuse_unchanged_roots_and_isolate_changed_rows() {
    let mut store = HirExpressionStore::with_test_limits(HirExpressionStoreTestLimits {
        rows: 3,
        values: 1,
        ..HirExpressionStoreTestLimits::default()
    });
    let child = store.append_expression(row(i32_kind(7))).unwrap();
    let elements = store.append_values(&[child], None).unwrap();
    let original_span = nonempty_test_span();
    let replacement_span = test_span(2, 17);
    let mut original_row = row(HirExpressionKind::Collection(elements));
    original_row.span = Some(original_span);
    original_row.value_kind = ValueKind::Const;
    let original = store.append_expression(original_row).unwrap();
    let before = store.measurements();

    let unchanged = store
        .copy_expression_with_metadata(original, Some(original_span), TypeId(0), RegionId(0))
        .unwrap();
    assert_eq!(unchanged, original);
    assert_eq!(store.measurements(), before);

    let replacement = store
        .copy_expression_with_metadata(original, Some(replacement_span), TypeId(1), RegionId(2))
        .unwrap();
    assert_ne!(replacement, original);
    for value in [original, replacement] {
        let expression = store.expression(value);
        assert_eq!(expression.value_kind, ValueKind::Const);
        let HirExpressionKind::Collection(actual) = expression.kind else {
            panic!("metadata replacement must preserve the operation");
        };
        assert_eq!(actual, elements);
        assert_eq!(store.values(actual), &[child]);
    }
    let original_row = store.expression(original);
    assert_eq!(original_row.span, Some(original_span));
    assert_eq!(original_row.ty, TypeId(0));
    assert_eq!(original_row.region, RegionId(0));
    let replacement_row = store.expression(replacement);
    assert_eq!(replacement_row.span, Some(replacement_span));
    assert_eq!(replacement_row.ty, TypeId(1));
    assert_eq!(replacement_row.region, RegionId(2));

    let before_rejection = store.measurements();
    assert_capacity_diagnostic(
        store.copy_expression_with_metadata(
            original,
            Some(replacement_span),
            TypeId(2),
            RegionId(3),
        ),
        HirCapacityResource::ExpressionRows,
        replacement_span,
    );
    assert_eq!(store.measurements(), before_rejection);

    store.freeze();
    assert_eq!(
        store
            .copy_expression_with_metadata(original, Some(original_span), TypeId(0), RegionId(0),)
            .unwrap(),
        original
    );
    assert!(is_infrastructure(store.copy_expression_with_metadata(
        original,
        Some(replacement_span),
        TypeId(1),
        RegionId(2),
    )));
}

#[test]
fn pushed_children_pop_in_source_order_after_the_returned_first_child() {
    let mut store = HirExpressionStore::default();
    let first = store
        .append_expression(row(i32_kind(1)))
        .expect("first element should fit");
    let second = store
        .append_expression(row(i32_kind(2)))
        .expect("second element should fit");
    let third = store
        .append_expression(row(i32_kind(3)))
        .expect("third element should fit");
    let elements = store
        .append_values(&[first, second, third], None)
        .expect("element list should fit");
    let parent = store
        .append_expression(row(HirExpressionKind::Collection(elements)))
        .expect("parent expression should fit");

    let mut deferred = Vec::new();
    let mut next = store.push_child_values_in_source_order(parent, &mut deferred, |child| child);
    let mut visited = Vec::new();
    while let Some(child) = next.take().or_else(|| deferred.pop()) {
        visited.push(child);
    }
    assert_eq!(visited, vec![first, second, third]);

    let mut leaf_deferred = Vec::new();
    assert_eq!(
        store.push_child_values_in_source_order(first, &mut leaf_deferred, |child| child),
        None
    );
    assert!(leaf_deferred.is_empty());
}

#[test]
fn retained_place_walk_has_bounded_native_stack_depth() {
    const CHILD_ENV: &str = "MOTH_HIR_RETAINED_PLACE_STACK_BUDGET_CHILD";
    if std::env::var_os(CHILD_ENV).is_none() {
        run_stack_budgeted_child(
            module_path!(),
            "retained_place_walk_has_bounded_native_stack_depth",
            CHILD_ENV,
            "deep retained-place traversal must fit a 1 MiB stack",
        );
        return;
    }

    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let mut store = HirExpressionStore::default();
            let place = HirPlace::local(LocalId(0));
            let leaf = store
                .append_expression(row(HirExpressionKind::Load(place)))
                .unwrap();
            let mut root = leaf;
            // Repeated wrap/extract pairs make a deep expression without a deep result type.
            for _ in 0..8_192 {
                let fields = store
                    .append_variant_fields(
                        &[HirVariantField {
                            name: None,
                            value: root,
                        }],
                        None,
                    )
                    .unwrap();
                let option = store
                    .append_expression(row(HirExpressionKind::VariantConstruct {
                        carrier: HirVariantCarrier::Option,
                        variant_index: OPTION_SOME_VARIANT_INDEX,
                        fields,
                    }))
                    .unwrap();
                root = store
                    .append_expression(row(HirExpressionKind::OptionPayloadGet { source: option }))
                    .unwrap();
            }

            let mut retained = None;
            store
                .try_visit_retained_places(root, &mut |place, value| {
                    assert!(retained.replace((*place, value)).is_none());
                    Ok::<_, ()>(())
                })
                .unwrap();
            assert_eq!(retained, Some((place, leaf)));
        })
        .expect("the bounded-stack traversal thread should spawn")
        .join()
        .expect("deep retained-place traversal should finish on a 1 MiB stack");
}

#[test]
fn retained_place_walk_preserves_order_duplicates_and_first_error() {
    let mut store = HirExpressionStore::default();
    let index = store
        .append_expression(row(HirExpressionKind::Load(HirPlace::local(LocalId(0)))))
        .unwrap();
    let first_place = HirPlace::local(LocalId(1))
        .with_index(index, &mut store, None)
        .unwrap();
    let first = store
        .append_expression(row(HirExpressionKind::Load(first_place)))
        .unwrap();
    let second_place = HirPlace::local(LocalId(2));
    let second = store
        .append_expression(row(HirExpressionKind::Load(second_place)))
        .unwrap();
    let last_place = HirPlace::local(LocalId(3));
    let last = store
        .append_expression(row(HirExpressionKind::Load(last_place)))
        .unwrap();

    let erased = store
        .append_expression(row(HirExpressionKind::Cast {
            source: second,
            policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
        }))
        .unwrap();
    let entries = store
        .append_map_entries(
            &[HirMapEntry {
                key: first,
                value: erased,
            }],
            None,
        )
        .unwrap();
    let map = store
        .append_expression(row(HirExpressionKind::MapLiteral(entries)))
        .unwrap();
    let captures = store.append_values(&[last], None).unwrap();
    let closure = store
        .append_expression(row(HirExpressionKind::Closure {
            body: FunctionId(0),
            captures,
            exclusive: 0,
            edits_text: 0,
        }))
        .unwrap();

    let copy = store
        .append_expression(row(HirExpressionKind::Copy(first_place)))
        .unwrap();
    let const_load = store
        .append_expression(HirExpression {
            value_kind: ValueKind::Const,
            ..row(HirExpressionKind::Load(second_place))
        })
        .unwrap();
    let computed = store
        .append_expression(row(HirExpressionKind::Cast {
            source: index,
            policy: BuiltinCastPolicyId::StringToError,
        }))
        .unwrap();
    let elements = store
        .append_values(&[map, copy, const_load, computed, first, closure], None)
        .unwrap();
    let root = store
        .append_expression(row(HirExpressionKind::Collection(elements)))
        .unwrap();

    let expected = [
        (first_place, first),
        (second_place, second),
        (first_place, first),
        (last_place, last),
    ];
    let mut visited = Vec::new();
    store
        .try_visit_retained_places(root, &mut |place, value| {
            visited.push((*place, value));
            Ok::<_, ()>(())
        })
        .unwrap();
    assert_eq!(visited.as_slice(), &expected);

    visited.clear();
    let mut saw_first = false;
    let result = store.try_visit_retained_places(root, &mut |place, value| {
        visited.push((*place, value));
        if value == first {
            if saw_first {
                return Err(value);
            }
            saw_first = true;
        }
        Ok(())
    });
    assert_eq!(result, Err(first));
    assert_eq!(visited.as_slice(), &expected[..3]);
}
