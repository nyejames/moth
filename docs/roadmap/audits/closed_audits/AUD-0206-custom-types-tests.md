# AUD-0206: Custom Types — Tests

- State: `closed`
- Kind: `Tests`
- Area: `frontend.custom_types` - Retained traits and nominal declarations, common and payload members, construction and defaults, constant and public transport, pattern resolution and execution, guards, capture access, receiver replacement, equality, graph copy and affected consumers. Excludes the Phase 11 MON codec and later corpus reconciliation.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `3ac3178138` against `33a4b41bd5`. `just validate` passed (10,321 Rust, 4,445 project outcomes and docs), as did `just clippy-features`, `just boracle` and `just test-honesty-audit` (338 advisory, no hard or integrity findings). The final JS fixture-only correction passed all six choice tests.

## What was inspected

`tmp/syntax10/{ct-ledger.json,capture-ledger.json,validate-38.log,boracle-38.log,test-honesty-audit-38.log,projects38.log}`, `target/test-reports/integration_suite_inventory.json`, `tests/cases/manifest.toml`, all changed `custom_type_*` project sources/expectations, changed `generic_constructed_numeric_*` witnesses and selected trait, alias, choice, constructor, anonymous and option controls. Runner `runner.rs`, `assertions/{mod,diagnostics}.rs`; frontend paths above plus `headers/tests/parse_file_headers_trait_tests.rs`, `ast/{expressions/custom_type_constructor.rs,expressions/tests/cast_boundary_tests.rs,statements/match_patterns/option.rs,statements/tests/branching_tests.rs,const_values/const_execution/tests/matching.rs,tests/import_projection_tests.rs}`, `datatypes/environment.rs`, `type_coercion/tests/compatibility_tests.rs`, diagnostic reason keys/families; build `compile_project_frontend_tests/{profile_parity_tests,package_materialisation_tests,public_export_route_tests}.rs`; `backends/{js/tests/choices,tests/backend_feature_validation_tests}.rs`. Frontend paths are relative to `src/compiler_frontend/` unless otherwise qualified.

## Authorities read

Root rules, audit guide, Tests checklist, report schema, style and routed language and compiler authorities. CT-01 through CT-11, testing and validation references, AUD-0199.

## Existing findings and active plans checked

Compared the audit log, open findings and bug queue with the syntax Phase 10 and Custom Types plans. MON codecs remain a Phase 11 handoff; Phase 13 owns wider corpus reconciliation.

## Findings

### AUD-0206-F01: Protect required inline variant selection

- State: `closed`
- Kind: `Tests`
- Evidence and cost: `src/compiler_frontend/ast/module_ast/environment/type_resolution.rs:1532–1541` limits derived defaults to variant-free children. CT-03 explicitly requires an inline single-variant field to remain required. `tests/cases/custom_type_nested_defaults/input/@entry.moth:1–10` and `custom_type_inline_missing_default_rejected` exercise field-only descendants. The inline variant witnesses in `declaration_syntax/tests/signature_member_duplicate_tests.rs:436–472` and `arena/tests/header_stats_tests.rs:30` stop before constructor checking. Removing the variant exclusion would let an empty common-field list satisfy `all(...)` without a semantic regression witness. Extend the construction family with `Holder = (state = (: Ready))`, reject `Holder()` with `MOTH-RULE-0054`, `invalid_call_shape.missing_argument` and constructor site; execute `Holder(state = ::Ready)` and observe the selected tag. Include a named child whose own fields all default but whose containing field does not, another CT-03 boundary not covered by the scalar required-field tests.
- Counter-explanation tested: See adjacent controls above; none distinguishes the missing boundary.
- Root owner, correction and preserved scope: Extend the identified primary families, preserving existing cases and target coverage.
- Required validation: both new controls and existing nested/default cases.

### AUD-0206-F02: Reject cross-specialisation assignments of concrete hidden children

- State: `closed`
- Kind: `Tests`
- Evidence and cost: `tests/cases/custom_type_generic_members/input/@entry.moth:22–23` constructs `Envelope of String` and `Envelope of I32`, but line 74 reads only their distinct payloads and identical `settings.limit` values. `ast/module_ast/environment/type_resolution.rs:175–184` intentionally carries *all* enclosing arguments into hidden identity. A regression eliding unused parameters from the all-concrete `settings` child would preserve every observed value. `ast/const_values/tests/store_tests.rs:834–929` checks one concrete instantiation against its own projected type; `hir/tests/hir_expression_lowering_tests.rs:4002–4062` checks generic parents; `custom_type_const_site_mismatch_rejected` checks literal sites, not inherited specialisations. Add a negative assignment between the two projected `settings` children and a same-specialisation positive, keeping explicit enclosing receivers.
- Counter-explanation tested: See adjacent controls above; none distinguishes the missing boundary.
- Root owner, correction and preserved scope: Extend the identified primary families, preserving existing cases and target coverage.
- Required validation: exact type mismatch and source site, plus the positive projected result and the two existing Rust controls. CT-04/06, plan §§4.6, 14.2.

### AUD-0206-F03: Exercise standalone hidden-type rejection beyond lists

- State: `closed`
- Kind: `Tests`
- Evidence and cost: `src/compiler_frontend/ast/expressions/generic_nominal_inference.rs:219–226`, `ast/generic_functions/calls.rs:1308–1313` and `ast/statements/collections.rs:2615–2623` independently enforce CT-04’s prohibition on inferred hidden generic arguments and map entries. The only `MOTH-TYPE-0008` assertion is `tests/cases/anonymous_const_record_collection_element_rejected/expect.toml:4`, exercising the separate list builder at `collections.rs:2576–2582`. `anonymous_const_record_argument_rejected` passes a record to `String` and expects ordinary `MOTH-TYPE-0001`; it cannot catch deletion of the generic checks. Extend the rejection family with an established hidden value used as an inferred map value, generic function argument and generic constructor argument, asserting `0008` at each independent site; pair with a named parent containing that same child accepted at these boundaries.
- Counter-explanation tested: See adjacent controls above; none distinguishes the missing boundary.
- Root owner, correction and preserved scope: Extend the identified primary families, preserving existing cases and target coverage.
- Required validation: focused HTML runs and exact occurrence/path assertions. Preserve the plan §4.6 checkpoint’s existing generic inference until reusable generics.

### AUD-0206-F04: Distinguish mutable capture refusal from unrelated match failures

- State: `closed`
- Kind: `Tests`
- Evidence and cost: `tests/cases/custom_type_capture_access_rejected/expect.toml:4–6` checks only three interchangeable `MOTH-RULE-0049` codes plus `0044` across four source entries. The immutable subject and computed temporary must reach `invalid_match_pattern.mutable_capture_requires_place` (`ast/statements/match_headers.rs:262–289`), whereas `input/common/@entry.moth:3` must report `unknown_selected_field` (`match_patterns/choice.rs:274–282`). A parser rejecting the mutable selector as an unknown field on either denied subject would still pass. No other test asserts `mutable_capture_requires_place`; `custom_type_guard_readonly_rejected` covers later guard access instead. Retain exact multiplicity and add occurrence-specific reason/path/line assertions for the three match diagnostics and the shared receiver’s immutable assignment.
- Counter-explanation tested: See adjacent controls above; none distinguishes the missing boundary.
- Root owner, correction and preserved scope: Extend the identified primary families, preserving existing cases and target coverage.
- Required validation: the case with `custom_type_guard_readonly_rejected`, `custom_type_state_machine` and `custom_type_pattern_hosts`.

### AUD-0206-F05: Give the default-cycle boundaries their primary contract

- State: `closed`
- Kind: `Tests`
- Evidence and cost: `tests/cases/manifest.toml:17161–17172,17182–17186` assigns the callable and local default cycle boundaries to `language.custom_types.default_cycle` but the direct-cycle primary to `language.custom_types.default_cycle_rejected`. The stored inventory explicitly emits `primary_less_contract_mixed` for the former. `src/compiler_tests/integration_test_runner/runner.rs:266–283` filters by exact equality, so neither contract selects all three paths. The mechanisms are distinct but all three reject default dependency cycles with `MOTH-RULE-0033`; this is not a backend-only or adversarial-only family. Align the boundary contracts with their primary, retaining all three sources.
- Counter-explanation tested: See adjacent controls above; none distinguishes the missing boundary.
- Root owner, correction and preserved scope: Extend the identified primary families, preserving existing cases and target coverage.
- Required validation: `tests --list --contract language.custom_types.default_cycle_rejected`, execute the three HTML cases and check the inventory advisory disappears.

## Triage

Accepted after comparing the cited producer with its consumer. Limit implementation to the named owners and their direct contracts. Verify independently before closure.

## Checked and clean

CT-01 trait/empty shell classification, callback/member distinctions and delimiter sites; CT-02 actual primary `runtime_named_constructor_operand_order` observes `231/231`, completed common/payload slots and guard outcomes, despite the preliminary ledger’s non-manifest `custom_type_construction_order` name. CT-03 optional omission versus explicit `none`, nested values, deferred/interpreted independent defaults and sharing. CT-04/05 direct/imported/re-exported projections, generated subset, separate const sites and package graph outputs `1 4 3 8 9 1` under debug/release. CT-06 retained numeric, generic refresh and HIR selector controls. CT-07–09 selective/omitted retirement replacements, guard trace `12/6/34/9/7`, overlap/disjoint and held captures, failed replacement effects, repeated loop and template traces, const generation checks. CT-10 graph sharing and changed common/tag/payload equality. CT-11 HTML keys, alias/replacement and equality; exact reachable Wasm refusal, dormant/selected operation and JS acceptance controls. Retiring old JS object snippets in favour of observable output is justified by the new safe-key JS execution test in both pretty/minified forms.

## Limitations

Stored inventory referenced 825e525355; corroborated with current manifest and validation logs. Not exhaustive across unrelated corpus or operating systems.

## Resolution and verification

Required inline and named children, hidden specialisations, map and generic boundaries, precise capture reasons and cycle-family selection have independent controls.

VerifyCases and FinalCTUse traced the CT-01–11 witnesses and replacement ledger. The exact cycle contract listed and executed all three cases; the refreshed inventory has no orphan cycle contract. Supplemental inspection completed the changed handoffs, not unrelated corpus or future codec work. Accepted findings were fixed and independently verified at `d1febb4dd6`. See the [completed audits log](../../completed_audits_log.md) for execution evidence.
