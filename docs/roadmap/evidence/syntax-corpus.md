# Syntax cutover corpus

## Inventory

Compare the [activation revision](syntax-activation-baseline.md#no-loss-migration-ledger) `c62a51bbd` with `a590972a75`. Read `tests/cases/manifest.toml` and each registered `expect.toml`, keyed by case ID and backend, not folder spelling. `moth tests --list` and `moth tests --audit` agree with the manifest on ordered IDs and expanded modes. The audit also agrees on paths, tags, contracts and roles. Of 3,576 original IDs, 3,498 survive and 78 changed or retired. There are 325 additions. No surviving ID lost a backend. The 88 displaced blocks were development cases. Ten had a second HTML-Wasm target, all in the template families below.

| Target | Development success / refusal | Release success / refusal |
|---|---:|---:|
| HTML | 1,725 / 1,969 | 75 / 40 |
| HTML-Wasm | 165 / 432 | 8 / 38 |

The manifest and typed expectations own exact locations, multiplicity, outputs and target differences. These counts are a comparison, not a test threshold. Of the retained blocks, only `function_trailing_comma_returns` switched mode. Trailing return commas now work and the result includes `result=42; sizes=3`. `callable_never_trailing_comma_rejected` keeps the separate Never rule.

## Source and editor witnesses

Use the case ID in `moth tests --case ID --terse` or the named Rust test as a Cargo filter. These are compiler and codec inputs for [editor activation](../../../editors/roadmap.md), not a claim of editor compatibility. The cases below run on HTML development unless noted. A deferred diagnostic means the syntax reached its capability check, not that execution works.

| Original family | Positive and negative witnesses after migration |
|---|---|
| Callable parentheses, callback pipes, colon bodies and semicolon closers | `function_trailing_comma_returns` and `callable_multiline_inline_closer` exercise braced signatures. `diagnostic_signature_paren_parameters` rejects the parenthesis at a signature member. `callable_retired_pipe_head_rejected` fails at the type. `callback_parameter_deferred` reaches the callback boundary. `callable_stray_semicolon_rejected` and `diagnostic_statement_semicolon_before_return_rejected` reject the semicolon, not a missing closing brace. `diagnostic_missing_function_closer_labels_opening_brace` and `diagnostic_unclosed_trait_labels_opening_brace` retain the actual opening sites. |
| Trait declaration versus conformance | `empty_marker_trait_declaration_is_a_valid_header` accepts `MARKER = {}`. `omitting_trait_assignment_leaves_a_callable_not_a_trait` rejects the callable name. `must_requires_a_relation_not_a_trait_body` prohibits the former declaration introducer. `trait_conformance_headers_parse_single_and_continued_trait_lists` keeps relations. |
| Outer match `is`, `=>`, braced control heads and colon-prefixed scopes | `retired_braced_control_and_outer_match_is_reject_at_the_authored_boundary`, `legacy_arm_arrow_is_not_code_punctuation_but_remains_literal_text` and `retired_named_region_brace_spellings_reject_the_colon` distinguish code from literal text. `braced_nested_option_match_paths` keeps nested exits. `diagnostic_value_match_arm_missing_colon` and `diagnostic_value_match_else_missing_colon` reverse the old separator cases. `nested_inline_scope_success` accepts inline siblings within the layout rules. |
| Predicate, offer and loop heads | `braced_ordered_const_and_scope` and `if_subjectless_missing_arm_rejected` distinguish predicates from empty selection. `channel_receive_capability` reaches deferral. `channel_mixed_mode_rejected` and `channel_guard_leak_rejected` do not. `parses_inclusive_range_after_a_continued_header` accepts `through`. `rejects_retired_inclusive_range_marker_at_ampersand` rejects `to &`. `ordinary_control_names_success` replaces the `async` and `checked` block and keyword refusals. Keep `select` in `runtime_call_copy_generated_forward`, `on` in `function_typed_true_loop_terminality_acceptance` and `On` in `benchmarks/environment-stress.moth`. |
| Names, host annotations and quoted words | `case_identifier_reserved_rejected` rejects `_CASE` while `template_case_literal_word_success` preserves data. `identifier_naming_mixed_categories` and the `dependency_clause`, `external_import` and `source_dependency` alias-case rejections replace warning-only contracts. `html_js_provider_rejects_invalid_authored_names_before_import_binding` links the foreign name and import. `source_and_mon_reserved_name_and_word_role_parity` checks freed names and quoted map keys including `if`, `true` and the six structural words. |
| Entry fragments and regions | `top_level_fragment_mixed_const_runtime_order`, `retired_tilde_prefix_does_not_mark_runtime_fragments`, `html_builder_root_slot_runtime_rejected` and `declared_region_deferred` distinguish const output, forced runtime, named slots and the region capability boundary. The two brace-label forms and statement `{: ...}` are not alternatives. |
| Shapes and patterns | The `const_record_*_rejected` whole-value, collection, argument, return, nested-field and projected/imported copy families now execute under `custom_type_*` with the corresponding operation. `custom_type_nominal_runtime_method`, `custom_type_body_local_used_as_value` and `anonymous_const_record_success` keep runtime methods, local constants and empty values. Local type declarations fail before construction in `body_local_struct_construction_rejected` and `body_local_struct_const_reference_rejected`. `custom_type_unreceived_nested_empty_rejected` requires a receiver even at a nested leaf. |
| Variant defaults, guards and capture counts | `custom_type_payload_field_defaults` accepts field defaults. `custom_type_bare_variant_default_rejected` and `custom_type_payload_variant_default_rejected` reject variant defaults. `choice_match_guard_complete` and `choice_payload_match_incomplete_guard_rejected` replace blanket fallback requirements. `match_guard_prelude_success` and `match_guard_prelude_cfg_sibling_success` exercise guarded control flow. `pattern_after_else_rejected` replaces an unreachable warning. Selective capture is legal, but `choice_payload_match_unknown_after_valid_rejected` rejects an unknown field. `custom_type_nested_field_equality` and `choice_equality_payload_unsupported_collection_rejected` distinguish nested comparison from an unsupported leaf. |

Two former HTML development refusals changed semantic owner:

- `match_generic_struct_zero_arms_rejected` expected `MOTH-RULE-0050`. Without a leading `case`, `if boxed {}` now checks a Bool condition. `generic_struct_empty_if_non_bool_rejected` expects `MOTH-TYPE-0001`. A real match with an uncovered variant still reports `MOTH-RULE-0050` in `choice_match_non_exhaustive_failure`.
- `const_runtime_graph_guard_effect_rejected` expected `MOTH-RULE-0088` for an effectful guard prelude. `const_runtime_graph_guard_effect_success` prints `graph 1/1` twice, then `result=3/2/4`. A matching subject runs the guard whether it accepts or rejects. A different subject skips it.

## Bracket and publication matrix

- **A, grammar and inference.** `retired_brace_collection_and_map_literals_reject_at_the_opener` pairs real source brackets with malformed braces. `ordinary_empty_body_is_not_text_even_with_a_receiver` checks the colon at argument, return, field, slot and both entry positions. `template_settled_empty_reads` preserves explicit applications on both targets. `rejects_capacity_without_element_for_new_and_visible_body_bindings` covers nonempty, empty and call initialisers. `fixed_collection_local_capacity_success` keeps explicit element types. `hashmap_const_folded_runtime` replaces the blanket map refusal.
- **B, membership and bounds.** `collection_spread_parity`, `ordered_construction_runtime_parity`, `ordered_construction_generic_roles` and `runtime_aggregate_operand_capture` check composition, storage, generic roles and effect order. `ordered_construction_retained_row_conflict` checks live access. `fixed_collection_literal_success` includes Unicode and repeated fills. `fixed_collection_bound_overflow_rejected` rejects on both targets. `fixed_char_construction_counts_each_routed_slot_emission` checks the exact and overflowing totals and rejects unresolved site-root width through a conditional and repeated fill.
- **C, composition.** See [slot-loop retirements](structural-slot-loops.md#phase-8b-results). `template_slot_loop_named_slot_per_element`, `template_control_flow_body_leading_slot_loop`, `template_control_flow_slot_loop_skipped_when_no_output`, `template_runtime_nested_wrapper_named_slot` and `template_stored_{projected_wrapper,projected_wrapper_constant,wrapper_reexport,template_constant_composition}` retain both targets. The former fresh-child and supplied-wrapper controls now use explicit siblings and conditional markup in `template_supplied_presence_only_laziness` on both targets. `slot_loop_runtime_wasm_rejected` checks HTML output and the Wasm collection refusal. `template_runtime_helper_const_call_argument_rejected` rejects an insert at the helper before const evaluation. `const_function_runtime_argument_rejected` retains the ordinary const-call failure.
- **D, publication and execution.** `typed_slot_publication`, `template_settlement_publication` and `template_frozen_structural_consumers` cover imported receivers, retained output and frozen selection. `text_collection_deferred_spread` checks two route depths. `one_planned_origin_renders_relative_to_each_consuming_page` renders the same origin with `./` and `../`. Exact rendered payloads replace obsolete JS field spellings in the choice shape cases. `mixed_choice_fields_use_safe_keys_for_places_payloads_copy_and_equality` exercises the current layout, `choice_match_lowers_to_structured_if_with_choice_tags` checks tag tests and `structured_assertion_message_is_lowered_once_and_selected` checks message evaluation independently of generated variable spelling.
- **E, consumers.** `string_alias_transparency`, `text_collection_unicode`, `text_collection_mutation`, `project_globals_optional_input_values`, `string_alias_{bootstrap,source}_config_user_alias_rejected`, `core_text_runtime_parity`, `io_coerce_to_string` and `external_string_content_success` cover shared text identity, scalar edits, empty equality, config domains and host text. `text_collection_wasm_get_rejected` preserves HTML execution and a Wasm refusal. MON's `rejects_numeric_categories_and_container_kind_changes` checks malformed map and list openers. `wide_unique_map_decodes_in_insertion_order`, `duplicate_map_keys_compare_decoded_string_and_integer_values` and `enforces_decoder_budgets_and_schema_eligibility` retain codec boundaries.

## Packages and examples

`slot_loop_table` and `slot_loop_ordering` compile the Core HTML and CSS package roots through real consumers. `web_site_static_urls`, `web_page_reachable` and `web_canvas_direct_selection_alias_free_function_call` cover Builder Web source and JS providers, including reachable Wasm external-call refusals. `html_builder_slot_stylesheets_dedup`, `html_builder_slot_head_dedup` and `html_builder_root_slot_resource_liveness` check origin identity, order and emitted assets. `moth_template_project_package_center_keeps_official_prelude` and `html_markdown_plain_not_moth` distinguish `.mtf` and `.md` ownership.

The emitted `moth new html` project built for HTML and HTML-Wasm. README composition and mutation, Getting Started configuration, Basic overview and component examples built separately. The docs release produced 95 files. The local route check resolved 5,612 links and asset references across 89 HTML documents under the configured `/moth` origin. Regeneration of all 33 numeric-scaling sources matched byte for byte. `just bench-validate` preflighted 152 cases including the root single-file runtime fragment. This is not a timing comparison.

Declaration-local `type` remains executable pending the separate reusable generics work. Closure and channel execution, declared-region lifetimes and full Wasm aggregate support remain outside this cutover.

## Integrated qualification

The post-corpus inventory adds four refusal cases on both HTML and HTML-Wasm: `template_imported_insert_default_rejected`, `template_reexported_insert_default_rejected`, `template_imported_projected_insert_default_rejected` and `template_imported_insert_wrong_receiver_rejected`. No Phase 13 ID or target was retired. The resulting manifest contains 3,827 IDs and 4,460 backend expectations.

### Structural and rebuild controls

The development and release replay covers 37 registered cases and ten isolated controls (66 backend outcomes per profile), including `typed_slot_publication`, `aggregate_collection_loop_leaf_runtime`, `custom_type_state_machine` and `custom_type_pattern_hosts`. The extra controls check dormant and instantiated generic returns with constant and dynamic payloads at `in`, one rendered generic application and body-local escapes by return, call, operator, sequence and map. Permanent owners:

- `braced_nested_option_match_paths` checks both option arms, the next explicit outer arm and fallback. Malformed arm and closer checks stay with the statement parser.
- `template_stored_insert_direct_composition`, `template_settlement_publication` and `template_stored_wrapper_reexport` exercise local, projected, namespaced and re-exported composition. The nested runtime, helper escape and active constraint refusals distinguish direct contributions from ordinary expressions. `standalone_insert_is_rejected_in_dormant_and_instantiated_generics` checks the keyword even without callers.
- `structural_templates_cannot_escape_at_storage_positions` checks unresolved wrappers and inserts before publication. `template_stored_insert_collection_const_shape_success` covers completed elements. The three invalid defaults check the consumer reference and donor keyword separately. The wrong-receiver case checks `MOTH-RULE-0052` at the application. Diagnostic sites do not participate in public value equality.
- `flat_bracket_arguments_do_not_allocate_template_nodes_or_slot_plans` checks the ordinary path for lists, maps and typed empties. Only structural construction enters template preparation. Numeric entries keep the enclosing retention policy until the receiving shape is selected.

In both profiles, compared clean output, writes and the development server over twelve watcher generations, executing the generic result with Node. Edits changed a field default, a hidden child, a slot-only capacity, a private wrapper used only by a generic and an exported slot default. Direct and re-exported readers agreed. The private-only edit changed the generic output from `GENERIC=<q>` to `GENERIC=<r>` without changing the public wrapper. An undersized slot, a slot-only private nominal type and a missing inactive dependency failed with `MOTH-SYNTAX-0016`, `MOTH-RULE-0082` and `MOTH-IMPORT-0005` respectively. Each preserved the last good files and recovered after repair. These are live rebuilds, not persistent warm-cache evidence.

### Preparation handoff

Keep the [post-syntax preparation work](../plans/frontend-preparation-after-syntax-plan.md) separate. In the eight D1 controls, reuse after a child scope and independent sibling declarations remain valid; forward, self and escaped reads, duplicate or shadowing declarations and a same-file constant read before declaration remain refused. The supplied D2 call still reports `MOTH-RULE-0033` like the omitted-default cycle; only the latter is a genuine cycle. The selected capacity signature still reports `MOTH-RULE-0047`, distinct from the real capacity cycle (`MOTH-RULE-0033`). The early fixed operand still reports `MOTH-TYPE-0001` at 3:28 while late placement renders `65535` in both profiles. The missing prerequisite and independent field still report the unknown constant, and the unpublished alias reports `MOTH-RULE-0053`. Repairing the prerequisite exposes `missing_default` at 2:35 or the independent field mismatch at 2:20. Do not infer exact prerequisite readiness from a passing late placement. Later declaration defaults and shells, whole-body preparation and collection-item or map-key fragments remain with that work.

### Matched measurements

Repeat the [activation probe](syntax-activation-baseline.md) with four Rayon threads, one warmup and five fresh serial samples. Time is frontend milliseconds, peak is the median allocator delta in bytes and drop is median report destruction in nanoseconds. Release HTML is measured separately. The last four rows are new controls, not before/after pairs: `ordered_construction_runtime_parity`, `fixed_collection_js_runtime_capacity`, `ordered_named_slot_replay` and `struct_default_pending_constructor_success`.

| Cohort | Activation ms | Migrated ms (range) | Peak bytes | Drop ns | HTML bytes |
|---|---:|---:|---:|---:|---:|
| collection-stress | 231.888 | 239.74 (239.21–239.94) | 9,434,758 | 16,292 | 119,614 → 125,917 |
| template-stress | 35.351 | 43.42 (43.35–43.61) | 1,164,992 | 16,500 | 14,248 → 30,574 |
| pattern-stress | 55.970 | 58.72 (58.21–59.30) | 1,656,741 | 16,833 | 50,275 → 57,743 |
| fold-stress | 36.650 | 34.12 (33.96–34.90) | 1,823,627 | 16,458 | 22,848 → 19,443 |
| constant-chain-32 | 15.556 | 15.68 (15.61–16.41) | 595,276 | 16,292 | 12,083 → 17,368 |
| constant-chain-128 | 21.712 | 22.64 (22.52–23.09) | 1,088,302 | 17,042 | 12,086 → 17,371 |
| generic-scaling-20 | 176.419 | 180.25 (178.64–181.05) | 6,784,347 | 83,250 | 797,245 → 1,353,502 |
| generic-scaling-40 | 336.419 | 345.08 (343.98–345.96) | 14,168,059 | 148,583 | 1,580,681 → 2,687,638 |
| import-fanout | 39.230 | 43.22 (42.82–43.37) | 1,069,521 | 31,375 | 19,975 → 25,407 |
| repeated-slot | 25.384 | 26.58 (26.44–26.68) | 885,212 | 29,958 | 14,073 → 19,476 |
| deep-malformed | 11.860 | 12.51 (11.84–12.98) | 446,081 | 12,917 | 0 → 0 |
| ordered-parity | — | 69.46 (69.08–71.47) | 1,673,043 | 27,208 | 48,662 |
| bound | — | 47.85 (47.72–47.97) | 2,654,774 | 30,083 | 28,032 |
| typed-slots | — | 7109.88 (7073.39–7144.62) | 1,368,804,252 | 34,875 | 296,328 |
| nested-defaults | — | 24.37 (24.26–24.51) | 886,464 | 29,917 | 17,380 |

Template stress spends 15.8 rather than 10.2 ms in borrow convergence. Statement visits increased from 130 to 264 and conflict checks from 251 to 481; AST time changed from 9.6 to 10.7 ms. The large typed-slot case spends 6.96 s in borrow convergence, including 6.29 s in first extraction. This is a current cost, not a measured regression against an equivalent activation input. See [nested ordered construction scaling](../../bug-reports.md#runtime-borrow-validation-slows-sharply-with-nested-ordered-constructions).

Generic scaling retains nearly linear growth from 20 to 40. Script bytes account for the HTML increase: the 40 case emits 201 copies each of 18 additional binding, text and collection support functions. Template stress also emits more script (10,141 to 26,467 bytes); non-script size is unchanged in both comparisons. These figures measure the emitted support, not additional generic instances. Successful matched reports retain fewer live bytes than at activation despite higher peaks. After report destruction the matched deltas are 3,165–3,204 bytes. The malformed input reports a missing right operand and emits nothing.

The five Custom Type checks used `moth check --terse`, with one fresh-process warmup and five serial runs per case. The qualification samples overlapped a compiler validation run; these are end-to-end observations, not isolated stage regressions. The identity, copy, imported graph, default and guarded capture assertions remain in the executable cases.

| Case | Activation median ms | Qualification median ms |
|---|---:|---:|
| `const_runtime_shared_graph_identity_success` | 41.26 | 47.65 |
| `struct_default_pending_constructor_success` | 31.34 | 34.18 |
| `const_runtime_shared_graph_copy_success` | 34.34 | 36.82 |
| `const_function_imported_nominal_graph_success` | 35.20 | 39.09 |
| `choice_payload_match_guard_uses_capture_success` | 31.53 | 34.61 |
