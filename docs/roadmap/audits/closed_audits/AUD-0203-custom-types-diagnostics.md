# AUD-0203: Custom Types — Diagnostics

- State: `closed`
- Kind: `Diagnostics`
- Area: `frontend.custom_types` - Retained traits and nominal declarations, common and payload members, construction and defaults, constant and public transport, pattern resolution and execution, guards, capture access, receiver replacement, equality, graph copy and affected consumers. Excludes the Phase 11 MON codec and later corpus reconciliation.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `3ac3178138` against `33a4b41bd5`. `just validate` passed (10,321 Rust, 4,445 project outcomes and docs), as did `just clippy-features`, `just boracle` and `just test-honesty-audit` (338 advisory, no hard or integrity findings). The final JS fixture-only correction passed all six choice tests.

## What was inspected

Typed producers, diagnostic schemas, renderers and selected fixture paths below. Evidence reconstructed statically except for prior gate evidence. Frontend paths are relative to `src/compiler_frontend/` unless otherwise qualified.

## Authorities read

Root rules, audit guide, Diagnostics checklist, report schema, style and routed language and compiler authorities. root AGENTS, code-review skill, audit guide/checklist/report schema, style/testing/validation routes, cheatsheet, compiler/data-layout/build diagnostic and handoff sections, Custom Type declaration/construction/variant/anonymous/payload and constant references, generic limits, trait declaration, access/borrow/backend memory routes, progress matrix, roadmap, syntax Phase 10 and CT §§4–7, 12, 14. Checked audit log, open findings, bug queue and AUD-0196; its closed guard and trait fixes do not cover these new surfaces. No prior `frontend.custom_types` coverage found.

## Existing findings and active plans checked

Compared the audit log, open findings and bug queue with the syntax Phase 10 and Custom Types plans. MON codecs remain a Phase 11 handoff; Phase 13 owns wider corpus reconciliation.

## Findings

### AUD-0203-F01: Preserve both anonymous nominal origins in mismatch reports

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: `src/compiler_frontend/datatypes/display.rs:187-191` `custom_type_const_site_mismatch_rejected` creates independent `left` and `right` constants, then assigns `~value = right` on line 4. Both types become `AnonymousCustomType`, which `compiler_messages/diagnostic_types/type_display_snapshot_builder.rs:248` freezes as an empty leaf and `datatypes/display.rs:425` renders identically. `MOTH-TYPE-0001` consequently says “expected anonymous Custom Type, found anonymous Custom Type”; `render/payload.rs:153-175` repeats both spellings, and `diagnostics/families/types_borrows_targets.rs:192-203` carries no origin labels. Semantic identity remains distinct, so this is not a structural-typing defect. The literal owner already establishes separate sites in `ast/expressions/anonymous_const_record.rs:78-87,162-195`. Preserve meaningful origin names and sites through the display snapshot and mismatch labels, including same-named inline children and imported/generated specialisations.
- Counter-explanation tested: The semantic types are distinct despite identical displays.
- Root owner, correction and preserved scope: Correct the named producer and consumers; retain source vs infrastructure classification.
- Required validation: the existing case with both declaration locations, plus equal-shape different-owner children, cross-module re-exports and same-origin positive controls. Required by data layout § Diagnostic type-display snapshots and CT §14.

### AUD-0203-F02: Retain the earlier selected field and capture binding site

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: `src/compiler_frontend/ast/statements/match_patterns/choice.rs:245-254` `choice_payload_match_duplicate_capture_rejected` line 12 column 32 correctly produces `MOTH-RULE-0049`, `invalid_match_pattern.duplicate_selected_field`, “Field 'retry_count' is selected more than once in this pattern.” The first `retry_count` is not labelled. `choice_payload_match_rename_duplicate_binding_rejected` likewise loses the first `value` in `|left as value, right as value|` (lines 255–262). The two sets store names only; the schema at `choices_control_flow.rs:834-853` permits no related role. This is not the ordinary shadowing path, which already preserves the prior declaration, nor the new constructor duplicate-argument path, which retains both supplies. Store the first field/binding span per name and add a permitted descriptive label. Assert both spans for repeated source with different aliases, repeated alias on different sources, bare and mutable captures, including the retained generic parser. CT §14 explicitly requires the earlier site.
- Counter-explanation tested: Ordinary shadowing does not own this rejection.
- Root owner, correction and preserved scope: Correct the named producer and consumers; retain source vs infrastructure classification.
- Required validation: Check the cited positive and negative controls and exact diagnostic sites.

### AUD-0203-F03: Diagnose named capture assignment as invalid current syntax

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: `src/compiler_frontend/ast/statements/match_patterns/choice.rs:231-237` `choice_payload_match_named_assignment_rejected` line 11 uses `|message = text|`. The new parser sends `=` to `MOTH-DEFERRED-0001`, `deferred_feature.named_payload_pattern_assignment`. `render/mod.rs:1211-1213` says “Named payload pattern assignment is deferred. Use positional capture with the field name.” Named selective captures are expressly non-positional; the supported rename is `|message as text|`. The original positional grammar is gone, and genuinely deferred nested patterns are a separate branch. Use a current invalid-pattern reason with `as` guidance, removing the obsolete deferred reason and codec/key where unused.
- Counter-explanation tested: Nested patterns, not renaming, remain deferred.
- Root owner, correction and preserved scope: Correct the named producer and consumers; retain source vs infrastructure classification.
- Required validation: common and payload assignment, successful renamed/reordered equivalents and unchanged nested-pattern deferral. Update the migrated fixture’s stale deferred-code expectation.

### AUD-0203-F04: Avoid option-specific guidance for malformed Custom Type pipes

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: `src/compiler_frontend/ast/statements/match_patterns/choice.rs:290-301` For `Position = (x I32, y I32)` and `if position is |x y| { … }`, the second field triggers `MOTH-RULE-0049`, `invalid_match_pattern.missing_closing_pipe`, “Expected `|` to close the optional-present capture.” The subject is not optional and a comma is also a valid continuation. `render/control_flow.rs:305-307` still assumes the option-only consumer in `match_patterns/option.rs:164`. Split the typed continuation reason or provide accurate context-neutral guidance;
- Counter-explanation tested: Option grammar differs.
- Root owner, correction and preserved scope: Correct the named producer and consumers; retain source vs infrastructure classification.
- Required validation: missing comma, missing closing pipe at the body boundary, common and tagged patterns and the existing option grammar. Preserve the exact unexpected token span.

### AUD-0203-F05: Explain constructor parentheses using total selected fields

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: `src/compiler_frontend/ast/expressions/custom_type_constructor.rs:290-299` `Status = (retry_count I32 = 0 : Ready)` followed by `status = Status::Ready` enters `MOTH-RULE-0029`, `invalid_choice_variant.payload_variant_missing_arguments`. The renderer at `render/mod.rs:1093-1097` says “Payload variant 'Status::Ready' requires constructor arguments.” `Ready` has no payload and every argument may be omitted: `Status::Ready()` is correct. The producer also attaches the cursor **after** the variant, rather than the saved variant span. The old description cannot cover the new common-only/defaulted branch. Describe required parentheses, use the saved selector site and distinguish actual missing required slots through ordinary call validation.
- Counter-explanation tested: A unit variant can still require common slots.
- Root owner, correction and preserved scope: Correct the named producer and consumers; retain source vs infrastructure classification.
- Required validation: common-only defaulted, payload-only defaulted, required fields, `choice_payload_constructor_without_args_rejected`, genuinely fieldless variants and contextual construction.

### AUD-0203-F06: Keep hidden field names out of variant qualifiers

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: `src/compiler_frontend/ast/expressions/custom_type_constructor.rs:225-234` `Event = (state = (: Ready, Busy))`, then `event = Event(state = ::Readi)` produces `MOTH-RULE-0029` at `Readi` naming `state::Readi`, not the authored contextual selector. The unknown-pattern route likewise uses `choice_visible_name(...).or(canonical)` (`match_patterns/choice.rs:68-72,448-459`); `render/control_flow.rs:331-365` can recommend `state::Ready`. `state` is a member path, never a source type binding. A const literal’s synthetic path is even built from `<literal:{ordinal}>` (`anonymous_const_record.rs:78-87`), which must not be used as a pattern qualifier. This is distinct from ordinary dependency aliases, whose visible name is valid. Preserve authored/visible qualifier facts, omit the qualifier for hidden patterns and render contextual constructor names with `::`; apply the same policy to unit/arity errors and `CallDiagnosticName::ChoiceVariant` at constructor lines 261–265.
- Counter-explanation tested: The field path is not a source binding.
- Root owner, correction and preserved scope: Correct the named producer and consumers; retain source vs infrastructure classification.
- Required validation: inline typo, misspelled arm, hidden field-only subject, imported alias and generated/const paths without internal names. Separately flag the potential legality lead below.

### AUD-0203-F07: Explain payload projection and distinguish unknown fields

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: `src/compiler_frontend/ast/field_access/field_member.rs:491-513` The new common-index resolution correctly prevents folded payloads becoming dot fields. However, both `parse_chain.rs:832-861` and `retained_postfix.rs:2731-2758` classify *every* unmatched non-call on a variant-bearing type as payload access solely from `has_variants()`. `custom_type_constant_payload_dot_rejected` line 3 therefore reaches `MOTH-RULE-0048`, “Choice payload field access is deferred. Use pattern matching to extract payload fields.” A typo of its common field `failure.cod` gets the same false payload diagnosis. The write branch in `choice_payload_field_mutation_rejected` line 4 says “Choice payload fields are immutable. Mutation is not supported.” Mutable capture writes are now supported (`custom_type_state_machine`), but direct payload dots are not. Check actual payload membership in the substituted view and distinguish unknown names from known payloads; suggest matching, and mutable capture on an eligible mutable subject for writes.
- Counter-explanation tested: Misspellings need not be payloads.
- Root owner, correction and preserved scope: Correct the named producer and consumers; retain source vs infrastructure classification.
- Required validation: common-field typos, unknown member, folded payload, direct and retained generic chains, mutable capture and ordinary common access. Do not change legality.

### AUD-0203-F08: Explain why unrestricted generic values cannot be copied

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: `src/compiler_frontend/ast/expressions/parse_expression_dispatch.rs:1302-1310` `generic_function_body_copy_rejected` line 2 column 12 reports `MOTH-RULE-0056`, `invalid_copy_target.non_copyable_type`: “This value's type is not copyable. Every common field and every possible variant payload must be copyable, including inactive variants. Copy an eligible field instead.” `T` is unrestricted and promises neither copyability nor fields. `datatypes/environment.rs:1635-1657` returns the same Boolean for a generic parameter and a concrete aggregate with a noncopyable component. `calls_data.rs:66-72` and `render/calls.rs:838-840` discard that distinction. Retain the reason for failed eligibility, explain the missing generic guarantee and avoid unestablished field advice.
- Counter-explanation tested: ANY promises no copy proof.
- Root owner, correction and preserved scope: Correct the named producer and consumers; retain source vs infrastructure classification.
- Required validation: unrestricted `T`, nested parameter-dependent types and concrete inactive-payload failures, including the unused generic body and a concrete copyable positive. The generic syntax migration is not needed for this correction.

### AUD-0203-F09: Name aggregate copy and equality in Wasm refusals

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: `src/backends/backend_feature_validation.rs:1409-1417` The new copy branch and equality branch at 1428–1436 report `MOTH-RULE-0064`, `unsupported_backend_feature.struct_range_variant_payload_expressions`. The selected-HIR witness `wasm_rejects_selected_custom_equality_and_copy_but_not_dormant_operations` (`src/backends/tests/backend_feature_validation_tests.rs:79-199`) passes only a parameter load, equality/inequality or copy at `test_source_span(50)`, including optional aggregates. The renderer (`diagnostics/reasons.rs:368-370`, `render/mod.rs:997-1018`) says “Backend 'Wasm' does not support struct literals, ranges, and variant payload reads yet.” None occurs in the witness. The lowerer needs an aggregate capability refusal, not a different acceptance policy. Give copy and equality accurate typed reasons under the existing family, preserving authored occurrence preference, JS acceptance and dormant selections. Replace the test’s old reason assertion with operation-specific facts, span and rendered meaning.
- Counter-explanation tested: The rejected operation need not read a payload.
- Root owner, correction and preserved scope: Correct the named producer and consumers; retain source vs infrastructure classification.
- Required validation: Check the cited positive and negative controls and exact diagnostic sites.

### AUD-0203-F10: Attribute imported graph budget exhaustion to its consumer

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: `src/compiler_frontend/ast/module_ast/environment/builder/import_projection/values.rs:235-244` Production imported constants call `import_folded_value(..., None, root)` and defaults call `materialize_folded_value(..., None)` at 274–292, reached from `nominal.rs:636-665`. `values.rs:563-564`, `const_execution/budget.rs:72-81,378-402`, `const_eval/mod.rs:100-143` propagate that absent span without call sites. `builder.rs:569-572,1416-1438` captures the diagnostic without adding a consumer site. Existing `imported_payload_memory_limit_refunds_failed_candidates` (`ast/tests/imported_constant_projection_tests.rs:1427-1525`) demonstrates an oversized imported payload and explicitly constructs the expected spanless memory refusal. `MOTH-RULE-0053` says “Const function execution exhausted `const_memory_limit_mb` …” and advises reducing “the call's retained values” even for a folded constant/default import with no call. Correct lane and atomic refund are preserved; the absence of donor spans in the semantic graph does not eliminate the authored consumer dependency. Carry an import/use-site witness into the budget separately from resource-origin metadata and use accurate non-call wording.
- Counter-explanation tested: The failing budget belongs to the consumer, not the exporter.
- Root owner, correction and preserved scope: Correct the named producer and consumers; retain source vs infrastructure classification.
- Required validation: direct, re-exported, nested default and generated import limits, source ownership, no partial publication and malformed-contract infrastructure controls. CT Task 4B explicitly requires a source/default/use-site diagnostic.

## Triage

Accepted after comparing the cited producer with its consumer. Limit implementation to the named owners and their direct contracts. Verify independently before closure.

## Checked and clean

- Trait `=`/`must` dispatch, braced requirement separator and EOF opener labels (`headers/header_dispatch.rs`, `trait_headers.rs`, signature members, lexical reason codecs and `render/syntax.rs`); duplicate declarations and common/payload collisions preserve previous declarations. Mutable-field rejection identifies `~` and gives valid guidance. Custom nesting capacity encodes and decodes its dedicated resource.
- `call_arguments.rs`, `call_validation.rs`, `custom_type_constructor.rs` retain duplicate supply spans and nested omission names. `custom_type_inline_missing_default_rejected` asserts `settings.bounds.width`; argument omission and actual parentheses are separate failures.
- Immediate and pending patterns share `match_headers.rs`/`match_patterns/choice.rs`. Authored capture spans and selectors reach `hir/hir_statement/{control_flow,match_captures}.rs`, the const interpreter’s `matching.rs`, template preparation/folding and JS `js_expr.rs`/`js_statement.rs`. Const guards validate both outcomes before mutation. `hir_side_table.rs` and `analysis/borrow_checker/diagnostics.rs` avoid synthetic storage names while retaining authored operand displays.
- Imported canonical origins and shell/member/default ordering were checked in `import_projection/{nominal,values}.rs`; generated `nominal_blueprints.rs` retains real field sites when supplied. The blanket import diagnostic-to-infrastructure conversion is test-only. Wasm rejects selected operations before `wasm/hir_to_lir/expr.rs`; JS and dormant controls deliberately differ.

## Limitations

static producer-to-renderer and selected executable fixture review, not exhaustive cross-command presentation, all malformed permutations, runtime reproduction, every generated/foreign identity path or the whole migration corpus. Excludes Phase 11 MON internals, later roles/naming/corpus tasks and unrelated subsystems. No files changed.

## Resolution and verification

Preserved source-owned declaration labels and bounded imported or generated origin names, earlier capture sites, authored variant spellings, operation-specific guidance, and consumer-side budget attribution. Imported donor fields without an owned site carry names rather than fabricated labels.

VerifyOrigins, VerifyPatterns, VerifyImports, VerifyAccess and VerifyGetter checked ownership, codes and rendering. Registered re-exports, foreign requester collisions, independent facade roots and source-backed identity labels were exercised. Supplemental inspection completed the changed handoffs, not unrelated corpus or future codec work. Accepted findings were fixed and independently verified at `d1febb4dd6`. See the [completed audits log](../../completed_audits_log.md) for execution evidence.
