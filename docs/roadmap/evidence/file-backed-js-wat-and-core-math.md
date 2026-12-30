# File-backed JavaScript, WAT and generic Core Math: qualification

At the implementation checkpoint, the suite inventory grew from 4,384 cases and 5,050 backend expectations on `ed4df2387` to 4,414 and 5,087. No case disappeared. The only existing inventory entry whose assertion disposition changed, `core_inline_expression_lowering`, gained artifact checks. The other migrated fixtures kept their assertions while adapting calls to the new `abs` contract.

The first witness for each acceptance ID is primary. Names identify `tests/cases/` directories or Rust tests. Each result is an observed disposition, not necessarily a successful execution. In particular, the HTML-JS builder runs Wasm assets; that does not give the direct HTML-Wasm backend a linker or an Error ABI.

## Shared annotations and ordinary JavaScript

| ID | Witness | Outcome | Observation |
|---|---|---|---|
| A01 | `wat_and_js_extract_the_same_typed_head_and_exact_crlf_utf8_ranges` | signature/registry | same neutral signatures and byte ranges |
| A02 | `delivered_fixed_scalar_signatures_parse_parameters_and_both_result_lanes` | signature/registry | ordinary, trailing Error! and Never heads retained |
| A02 | `parsed_never_contract_registers` | registration | Never contract retained |
| A03 | `option_type_in_signature_rejected` | source diagnostic | optional slots refused by the ordinary profile |
| A03 | `generic_external_function_signature_rejected` | source diagnostic | generic JS declaration rejected |
| A03 | `html_js_provider_receiver_method_in_project_local_js_rejected` | source diagnostic | unregistered receiver rejected |
| A04 | `html_js_binding_runtime_topology` | signature/registry | bound by authored name, host name retained |
| A05 | `duplicate_binding_annotations_cannot_move_to_the_next_export` | source diagnostic | duplicate and orphaned annotations rejected before registration |
| A06 | `js_wraps_typed_signature_issues_without_changing_their_byte_ranges` | signature/registry | UTF-8/CRLF ranges agree |
| A07 | `export_keywords_inside_comments_and_strings_are_ignored` | signature/registry | decoys ignored |
| A08 | `const_arrow_export_parsed` | signature/registry | function and block arrow bind; default, re-export and expression arrow rejected |
| A09 | `external_const_u32_static_emission` | runtime | U32 literal folded without asset in constant-only use; mixed use preserved |
| A10 | `html_js_reexport_linking` | signature/registry | opaque identity and mutable access retained |
| A11 | `fixed_i64_wrapper_bridges_only_exact_safe_javascript_numbers` | runtime | ordinary I64/U64 accepts safe Number only |
| A11 | `external_native_uint64_roundtrip` | runtime | safe U64 values through the foreign Number adapter |
| A12 | `fixed_u32_and_f32_boundaries_are_exact_on_every_wrapper_lane` | runtime | U32 and F32 boundary and rounding checks held across wrapper lanes |
| A12 | `external_native_float64_nonfinite` | Error | F64 receiving checks delivered 304 without losing foreign errors |
| A13 | `runtime_error_code_exports_are_exact_named_imports` | signature/registry | explicit imports, helper inventory and authoritative Error codes |
| A14 | `linked_scalar_helper_demands_share_projection_and_preserve_checked_carriers` | runtime | trusted BigInt kernels outside foreign Number profile |
| A14 | `scalar_binding_wrapped_runtime` | runtime | trusted selection through a wrapper |

## WAT preparation and hosted execution

| ID | Witness | Outcome | Observation |
|---|---|---|---|
| W01 | `external_wat_scalar_runtime` | runtime | generated module executed, including signed and unsigned edges |
| W02 | `inline_and_explicit_exports_use_validated_binary_function_indices` | signature/registry | inline and explicit validated indices match |
| W03 | `external_wat_helper_runtime` | signature/registry | type use and imported index offset resolved |
| W04 | `external_wat_invalid_module_rejected` | source diagnostic | invalid body rejected by binary validator |
| W05 | `external_wat_signature_mismatch_rejected` | source diagnostic | typed signature mismatch at both WAT sites |
| W06 | `external_wat_scalar_runtime` | runtime | exact extrema and unsigned upper half |
| W07 | `external_wat_scalar_runtime` | runtime | full signed and unsigned bits without Number transport |
| W08 | `external_wat_scalar_runtime` | runtime | subnormal and signed-zero results retained |
| W09 | `external_wat_nonfinite_runtime` | Error | declared receiving boundary produced 304 |
| W09 | `discarded_wasm_float_success_is_still_a_fatal_integrity_fault` | integrity | fatal even when discarded |
| W10 | `external_wat_error_adapter_rejected` | capability rejection | MOTH-IMPORT-0031: no registered Error adapter |
| W11 | `external_wat_trap_runtime` | trap | recoverable Error followed by a distinct native unreachable trap |
| W11 | `wasm_glue_attributes_native_traps_only_in_development` | trap | native identity; location moves on comment edit in dev only |
| W12 | `binary_import_must_have_exact_registered_name_kind_and_type` | source diagnostic | wrong name, kind and type rejected |
| W13 | `helper_only_changes_invalidate_consumers_even_when_their_assembly_is_identical` | invalidation | same consumer Wasm; distinct helper, annotation and adapter fingerprints |
| W13 | `wat_provider_rebuild_owns_the_prepared_bytes_and_rejects_a_removed_export` | invalidation | implementation edits change bytes and glue, moved annotation only glue; removed export diagnosed |
| W14 | `profile_rejects_lifecycle_facilities_at_their_source_fields` | source diagnostic | undeclared lifecycle facilities rejected |
| W15 | `scalar_signature_does_not_grant_unregistered_access_or_abi_adapters` | capability rejection | no registered Dec/managed ABI; annotation rejected |
| W16 | `disabled_wasm_types_label_the_authored_declaration` | source diagnostic | non-core and disabled features rejected |
| W17 | `quoted_names_and_nested_comments_cannot_create_or_redirect_annotations` | signature/registry | only authored annotations bound |
| W18 | `wat_provider_checks_unused_input_bytes_before_publication` | source diagnostic | over 1 MiB and malformed UTF-8 rejected as MOTH-IMPORT-0031 |
| W18 | `authored_wat_has_bounded_source_annotation_and_nesting_and_typed_text_errors` | source diagnostic | malformed text and source, annotation and nesting limits |
| W18 | `function_type_lookup_work_is_bounded_before_assembly` | source diagnostic | type-use work bounded before assembly |
| W18 | `vanished_wat_source_is_an_operational_read_failure_not_a_signature_error` | operational failure | missing file → infrastructure failure, not a user diagnostic |
| W19 | `wat_provider_synthetic_cache_hit_uses_the_final_consumer_span` | cache reuse | Stage 0 cache hit rebinds to the final consumer span |
| W19 | `external_wat_helper_runtime` | runtime | shared helper executes, arguments once |
| W19 | `wasm_glue_awaits_shared_assets_and_preserves_scalar_carriers` | runtime | one fetch and instantiation per selected asset |
| W19 | `external_wat_file_identity` | runtime | same stems on distinct paths return 1/2/3/4 |
| W20 | `provider_assets_in_hir_only_handler_do_not_reach_page` | liveness | no stale output or runtime import; unused malformed source diagnosed |
| W20 | `external_wat_unused_malformed_rejected` | source diagnostic | malformed unused dependency rejected |
| W21 | `linked_core_math_and_ordinary_wat_share_page_readiness_without_sharing_bindings` | startup | each demanded asset ready once before page calls |
| W21 | `wasm_glue_startup_failure_reports_once_and_stops_the_importing_entry` | startup failure | missing and invalid assets stop entry |
| W22 | `external_wat_direct_wasm_rejected` | capability rejection | direct Wasm: MOTH-RULE-0058 |
| W22 | `external_wat_scalar_runtime` | runtime | real hosted module execution |

## Core Math

| ID | Witness | Outcome | Observation |
|---|---|---|---|
| M01 | `core_math_generic_integers_runtime` | runtime | all eight fixed integer types, exact extrema |
| M02 | `core_math_generic_floats_runtime` | runtime | all three float widths, finite values and zero policy |
| M03 | `core_math_generic_decimals_runtime` | runtime | exact Dec0, fractional and Dec256 coefficients |
| M04 | `core_math_generic_integers_runtime` | runtime | below, in-range and above exact limits |
| M05 | `core_math_generic_integers_runtime` | runtime | upper won for reversed limits |
| M06 | `core_math_conflict_integer_widths` | source diagnostic | different concrete integer widths rejected |
| M06 | `core_math_conflict_decimal_scales` | source diagnostic | different decimal scales rejected |
| M07 | `core_math_abs_signed_overflow` | Error | recoverable IntOverflow 301, caught and propagated |
| M08 | `core_math_generic_integers_runtime` | runtime | exact signed magnitudes and unsigned identities |
| M09 | `core_math_generic_floats_runtime` | runtime | finite magnitudes exact at each binary precision |
| M09 | `core_math_generic_decimals_runtime` | runtime | exact decimal magnitude |
| M10 | `core_math_abs_unsigned_unhandled` | source diagnostic | unhandled unsigned Error! rejected |
| M10 | `core_math_abs_decimal_unhandled` | source diagnostic | unhandled decimal Error! rejected |
| M10 | `core_math_abs_float_unhandled` | source diagnostic | unhandled float Error! rejected |
| M11 | `core_math_abs_signed_overflow` | Error | recoverable IntOverflow 301, caught and propagated |
| M12 | `core_math_argument_order` | runtime | source-order calls exactly once |
| M13 | `core_math_wrapper_packages` | runtime | all four calls through constrained source wrappers |
| M14 | `core_math_wrapper_packages` | runtime | cross-package aliases, nested contexts and exact typed results |
| M14 | `frozen_qualified_scalar_call_rebases_to_the_active_registry` | registry | qualified instance rebased |
| M15 | `core_math_wrapper_universal_literal` | source diagnostic | literal 128 not universal for a family containing I8 |
| M15 | `core_math_conflict_narrow_literal` | source diagnostic | out-of-range narrow argument rejected |
| M16 | `hosted_math_kernels_execute_with_exact_results_in_both_profiles` | runtime | all 18 native exports called in dev and release; exact integration results |
| M16 | `linked_core_math_and_ordinary_wat_share_page_readiness_without_sharing_bindings` | runtime | all three F64 substitutions affect only Core results |
| M16 | `late_math_handler_pruning_drops_requests_facts_and_artifacts` | runtime | U32 replacement leaves narrow JS result unchanged; pruned handler has no Math demand or stale borrow and proof facts |
| M17 | `core_math_target_abs_signed` | capability rejection | HTML JS abs with Error!; native Wasm rejected at reachable call, MOTH-RULE-0058 |
| M17 | `core_math_target_abs_unsigned` | capability rejection | U32 abs still needs the Error adapter |
| M18 | `core_math_target_decimal` | capability rejection | exact Dec under HTML-JS, live direct Wasm MOTH-RULE-0058 |
| M18 | `core_math_target_unreachable` | runtime | unused calls do not reject direct target |
| M18 | `core_math_target_f16` | capability rejection | no direct F16 adapter |
| M18 | `core_math_target_hosted` | capability rejection | hosted capability does not grant direct linking |
| M19 | `core_math_generic_decimals_runtime` | runtime | Dec selection remains live after source scope exits |
| M20 | `core_math_constants` | runtime | six F64 values unchanged |
| M20 | `core_math_registers_ordinary_and_fast_f64_contracts` | registry | unchanged ordinary and Fast contracts |
| M20 | `core_math_float_boundary_validation` | Error | finite results and error 304 checks retained |
| M20 | `core_math_transcendental_functions` | runtime | unchanged approximation checks |

## Matched costs

Five independent rounds on macOS arm64 used Rust 1.99.0, Node 24.21.0, dev compiler binaries with `timers`, serial workers, warm dependency caches and fresh generated outputs. Round order alternated. Values are medians of round medians after a warmup and ten measured builds. Startup measures one fresh Node process per artifact from script loading to entry, not process startup or browser loading. Warm execution repeats the whole entry without fetching modules again. The ordinary WAT probe had no supported baseline.

| Workload | Build wall (ms) | Pre-entry (ms) | Warm entry (ms) | Output bytes |
|---|---:|---:|---:|---:|
| External JS, baseline | 41.29 | 2.24 | 0.00094 | 28,803 |
| External JS, candidate | 42.05 | 2.38 | 0.00092 | 28,803 |
| F64 Math, baseline | 43.92 | 0.44 | 3.71 | 35,494 |
| F64 Math, candidate | 48.55 | 13.26 | 4.82 | 43,634 |
| Ordinary WAT, candidate | 40.22 | 12.76 | 1.28 | 23,778 |

The Math entry runs 10,000 dynamic steps of all four operations in two directions. The same sums passed before and after adding explicit `abs` propagation. The comparison includes both the new failure path and hosted selection. Borrow convergence rose from 5.59 to 7.42 ms. No compiler stage met both drift thresholds (5% and 10 ms). The old page used a classic script, the new page a module. In a separate checkpoint probe with Node's Fetch API initialised separately, candidate pre-entry took 3.59 ms, including 0.20 ms for instantiation. This does not isolate the recurring cost of any one kernel.

Five isolated candidate probes measured median JS annotation/module parsing at 148 µs, WAT assembly and validation at 28 µs (32 µs with a registered helper import), cached tuple and signature lookup at 155 ns, repeated I64 helper closure at 936 ns and shared assembly lookup at 14 ns. Untimed paired builds produced identical counter streams on all four workloads after output directories existed. The package-wrapper workload made nine concrete requests for seven instances. Two generated pages shared one copy of each of three Wasm assets. A live-to-pruned rebuild dropped the unused JS, runtime and Wasm files and replaced the glue, leaving three managed outputs instead of six.
