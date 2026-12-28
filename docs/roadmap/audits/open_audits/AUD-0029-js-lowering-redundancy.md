# AUD-0029: JS lowering redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `backends.js.lowering` - top-level JS backend lowering modules `src/backends/js/*.rs` (emitter, js_statement, js_expr, js_function, js_calls, reachability, value_use, symbols, identifiers, lookups, output, mod), excluding `runtime/**`, `package_bindings/**`, `numeric_carrier.rs` and `tests/**`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit.` Equivalence claims below were established by reading code paths, not by diffing emitted output. The `RouteConstruct` arm of `lower_expr` is Wire/Route-only and was excluded under the sweep's syntax-migration exclusion.

## What was inspected

Read in full:

- `src/backends/js/mod.rs`
- `src/backends/js/emitter.rs`
- `src/backends/js/js_statement.rs`
- `src/backends/js/js_expr.rs`
- `src/backends/js/js_function.rs`
- `src/backends/js/js_calls.rs`
- `src/backends/js/reachability.rs`
- `src/backends/js/value_use.rs`
- `src/backends/js/symbols.rs`
- `src/backends/js/identifiers.rs`
- `src/backends/js/lookups.rs`
- `src/backends/js/output.rs`

Context read but not audited:

- `src/backends/js/numeric_carrier.rs`: the `classify` signatures and `fixed_literal`, to confirm error returns and literal behaviour.
- `src/compiler_frontend/hir/utils.rs` (public helper list), `src/compiler_frontend/hir/patterns.rs` (`HirPattern`), `src/compiler_frontend/hir/module.rs` (stable-identity maps and accessors) and `src/compiler_frontend/hir/statements.rs` (helper list).
- `src/backends/backend_feature_validation.rs`: its statement and terminator walkers, used as comparison evidence for F03.
- Tests, read only as caller evidence: `src/backends/js/tests/{symbols,test_symbol_helpers,value_use,inline_expressions,support}.rs`.
- Repository-wide `grep` for callers of `lower_expression_for_use`, `lower_moth_return_value`, `JsValueUse::*`, `sanitize_identifier`, `is_js_reserved`, `assign_unique_identifier`, `escape_js_*`, `current_function`, `JsEmitter::new` and `external_module_export_glue_function_name`.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full) and the cheatsheet structure.
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md` and `docs/roadmap/audit-kinds/redundancy.md`.
- `docs/compiler-design-overview.md`: the opening authority text, `Architectural invariants`, `Per-function link facts`, `Target-contract validation` and `Backend-facing compiler handoff` (including `Numeric scalar storage and carriers`).
- `docs/developer-docs/memory-management/runtime-and-backend-lowering/runtime-and-backend-lowering.mtf` > `JavaScript lowering`, because F01 touches Load/Copy value lowering.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md` has no `backends.js.lowering` row. The `analysis.numeric_proofs` row (AUD-0022 to AUD-0025) covered only the proof queries in `reachability.rs`, `js_statement.rs`, `emitter.rs` and `js_function.rs`. None of the findings here repeat those.
- `docs/roadmap/open-audit-findings.md` has no candidate, accepted or blocked findings. AUD-0031/0032 (JS runtime) are concurrent and cover `runtime/**`, which this run excludes.
- `docs/roadmap/completed_audits_log.md` and the closed reports (AUD-0020 backend feature validation, AUD-0022 to AUD-0026) contain no JS-lowering redundancy resolution.
- `docs/bug-reports.md` has no entry for JS lowering.

## Findings

### AUD-0029-F01: Three of the four value-use contexts and the return helper are all just `lower_expr`

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `lower_expression_for_use` routes three of four contexts to `lower_concrete_value`, `lower_moth_return_value` repeats its arms verbatim, and grep finds only the cited callers.

#### Evidence

- `src/backends/js/value_use.rs:49-60`: `lower_expression_for_use` routes `PlainExpression`, `AssignmentValue` and `HostCallArgument` to `lower_concrete_value`. Only `MothCallArgument` differs.
- `src/backends/js/value_use.rs:89-105`: `lower_concrete_value` handles `Load` as `__moth_read(place)` and `Copy` as `__moth_clone_value(__moth_read(place))`, and sends everything else to `lower_expr`.
- `src/backends/js/js_expr.rs:76-78`: `lower_expr` sends `Load | Copy` back through `lower_expression_for_use(.., PlainExpression)`, which is `lower_concrete_value`. For every expression, `lower_concrete_value(id)` and `lower_expr(id)` therefore produce the same string.
- `src/backends/js/value_use.rs:68-87`: `lower_moth_return_value` repeats `lower_concrete_value` arm for arm and string for string. Its only caller is `js_statement.rs:948`.
- Callers: `AssignmentValue` at `js_statement.rs:213,718,752,759`, `PlainExpression` only from `js_expr.rs:77`, and `HostCallArgument`/`MothCallArgument` at `js_calls.rs:153-161`.
- The module header at `value_use.rs:7-8` says explicit contexts "prevent duplicated `Load`/`Copy` branches". The module itself holds two copies of those branches.

#### Counter-explanation tested

Named contexts document the ABI boundary between Moth binding references and raw host values, and host arguments, assignments or returns might later need a different policy. This fails on two counts:

- No context differs today except `MothCallArgument`.
- `AGENTS.md` rules out speculative extension points.

The ABI distinction that matters, between binding-reference arguments and raw values, survives as one named function. A return context that diverges later can add its own function when that requirement exists. The memory authority's `JavaScript lowering` rules (host references realise validated aliases, and explicit copy stays graph-independent) are carried by the `Load`/`Copy` arms themselves, not by the enum.

#### Violated contract or cost

`AGENTS.md`: "Avoid wrapper types, forwarding helpers ... whose main effect is another navigation step" and "Keep one owner for each fact and rule". The `Load`/`Copy` lowering rule exists twice (`lower_concrete_value` and `lower_moth_return_value`), so a change to read or clone policy must be made in both places. A reader also has to follow `lower_expr` → `lower_expression_for_use` → `lower_concrete_value` → back to `lower_expr` to learn that nothing differs.

#### Root owner

`src/backends/js/value_use.rs` and `lower_expr` in `src/backends/js/js_expr.rs`.

#### Suggested correction

Non-authorising. Lower `Load`/`Copy` directly in `lower_expr`. Keep one named function for the Moth call-argument binding ABI (the current `lower_call_argument_value`). Delete `JsValueUse`, `lower_expression_for_use`, `lower_concrete_value` and `lower_moth_return_value`, and point their callers at `lower_expr` or the call-argument function. Move the ABI explanation to the surviving function.

#### Fix scope and preserved invariants

Emitted JavaScript must stay byte-identical. Preserve the binding-reference argument ABI, raw-value returns and the rule that only source `copy` deep-clones.

#### Required validation

`src/backends/js/tests/value_use.rs` and the JS integration cases under `tests/cases/` that cover copies, returns and host calls.

#### Linked findings

None.

### AUD-0029-F02: JS reserved-word escaping and two identifier fallbacks cannot fire

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - every `assign_unique_identifier` input comes from `build_symbol_raw` (`b_`/`moth_` prefixes), `sanitize_identifier` never returns an empty string and already forces a valid first character, and the cited test asserts the unprefixed `moth_for_fn0`.

#### Evidence

- `src/backends/js/symbols.rs:154-163`: `assign_unique_identifier` prefixes `_` when `is_js_reserved` matches, then replaces an empty identifier with `_value`.
- The only inputs are `build_symbol_raw` results (`symbols.rs:88-89,105-106,116`). They are always `b_{tag}{id}` or `moth_{hint}_{tag}{id}` (`symbols.rs:208-219`). After `sanitize_identifier`, such a name starts with `b_` or `moth_`, so it can never equal a reserved word or be empty. The 70-entry table at `identifiers.rs:58-129` can therefore never return true for a current input.
- `src/backends/js/identifiers.rs:45-53`: after sanitising, `sanitize_identifier` checks for a leading ASCII digit. The loop at lines 31-43 has already turned any non-`_`/`$`/alphabetic first character into `_`, so this branch is unreachable.
- Test evidence: `src/backends/js/tests/symbols.rs:66-77` is named `reserved_word_function_name_gets_underscore_prefix`, but it asserts the unprefixed name `moth_for_fn0`. The test confirms the escape never applies.
- Grep: `is_js_reserved` and `assign_unique_identifier` have no other callers in `src/`, `crates/` or `xtask/`.

#### Counter-explanation tested

This might be defence in case a future raw-name shape drops the prefix. No such shape exists, and `AGENTS.md` forbids keeping fallback paths for unsupported requirements. Build-owned names from `JsLoweringConfig` (`symbols.rs:53-79`) skip `assign_unique_identifier` altogether, so the table does not protect them either. The empty-input `_value` branch of `sanitize_identifier` (line 45-46) is not claimed dead in this finding, because `next_temp_identifier` callers pass prefixes and a future empty prefix would reach it. Only the post-sanitise empty check in `symbols.rs` is dead.

#### Violated contract or cost

`AGENTS.md`: "Remove ... dead code" and keep fallbacks only where a supported requirement needs them. The table and test mislead readers into thinking reserved-word collisions are possible and handled. A maintainer who changes naming could rely on a guard whose test never exercised it.

#### Root owner

`src/backends/js/identifiers.rs` and `assign_unique_identifier` in `src/backends/js/symbols.rs`.

#### Suggested correction

Non-authorising. Delete `is_js_reserved`, the reserved and empty branches in `assign_unique_identifier`, and the leading-digit branch in `sanitize_identifier`. If reserved-word safety is wanted as an invariant, state the prefix guarantee once at `build_symbol_raw`. The misnamed test belongs to the incidental lead below and should be renamed or removed in the same fix.

#### Fix scope and preserved invariants

Emitted names unchanged. Preserve sanitising of non-ASCII source leaves and the uniqueness suffix loop.

#### Required validation

`src/backends/js/tests/symbols.rs` and the JS golden cases that pin symbol names.

#### Linked findings

None.

#### Resolution 2026-12-03

Unique function and binding symbols keep their assigned prefixes and collision suffixes. Removed branches required names that these producers cannot emit. Six symbol tests passed, including the authored keyword hint. Three HTML release output comparisons matched byte for byte.

### AUD-0029-F03: Map-use and cast-policy demand scans each re-enumerate every statement and terminator operand

- State: `closed`
- Resolution: Accepted the JS-local change and verified it independently after structural matching. One live operand walk now collects map and cast demand. Numeric classification and declaration storage remain independent. Across 333 outputs, the combined walk matched the old full cast walk for every module (581 block and 884 expression visits). Emitted JS and 16 development and release HTML outputs matched byte for byte. All 368 backend tests passed, including nested map and write-index casts.
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the map-use and cast-policy walkers enumerate identical per-variant operand sets (differing only at `MapOp`/`CastOp` leaves) and HIR offers no statement or terminator operand visitor.

#### Evidence

- `src/backends/js/emitter.rs:412-465` (`statement_uses_maps`, `numeric_operands_use_maps`) and `517-608` (`terminator_uses_maps`, `pattern_uses_maps`, `expression_uses_maps`, `place_uses_maps`) list every root `HirValueId` of each `HirStatementKind` and `HirTerminator` variant, then walk each expression tree with `push_child_values_in_source_order`.
- `src/backends/js/emitter.rs:611-775` (`collect_statement_cast_policies`, `collect_terminator_cast_policies`, `collect_pattern_cast_policies`, `collect_expression_cast_policies`, `collect_place_cast_policies`) repeats the same per-variant operand enumeration with the same explicit work-list walk (`expression_uses_maps` at 580-601 against `collect_expression_cast_policies` at 747-765). The two even share the comment text "scans in source pre-order with an explicit work list".
- Both are driven over the same `FunctionEmission::live_blocks` (`emitter.rs:389-406` and `479-512`). The variant lists match except for leaf behaviour: map `MapOp` short-circuits to `true`, and the cast scan walks `MapOp` operands and inserts the `CastOp` policy.
- The same per-variant operand list also exists in `src/backends/backend_feature_validation.rs:1230-1278` and in the terminator walker that follows it. HIR offers `push_child_values_in_source_order` for expressions and `for_each_statement_result` for results (`hir/statements.rs:311`), but no visitor for statement or terminator operands.

#### Counter-explanation tested

- **The scans compute different facts.** True, but they differ only at the leaves. The enumeration itself, meaning which values each variant owns, is identical, and it is the part that must track new HIR variants.
- **The proven-narrowing special case at `emitter.rs:493-504` needs its own terminator handling.** It is one guard before the generic operand walk and survives consolidation.
- **Short-circuiting the map scan is cheaper.** A shared visitor can still stop early.

Similar text alone would not be enough here. The responsibility, "the operand set of a HIR statement or terminator", is genuinely the same in both places.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule" and "Reuse existing utilities". Adding a HIR statement or terminator variant, or an operand to an existing one, requires coordinated edits in two JS walkers (plus `backend_feature_validation.rs`). Missing one silently drops prelude helper demand, so the emitted code calls a helper that was never emitted. No speedup is claimed.

#### Root owner

The operand enumeration of HIR statements and terminators. It belongs with HIR (`src/compiler_frontend/hir/`), beside `push_child_values_in_source_order`. Failing that, it belongs in one local JS helper in `emitter.rs`.

#### Suggested correction

Non-authorising. Either add one HIR-owned operand visitor (statement and terminator root values in source order, including place index values) and have both JS scans supply only their leaf predicate, or consolidate locally into a single emitter walk that records map use and cast policies together. The first option also lets `backend_feature_validation.rs` drop its copy, but that file is outside this area and would need its own triage.

#### Fix scope and preserved invariants

Same helper-demand sets for every program. Keep the proven-narrowing exclusion, keep pruned failure blocks out of demand, and keep the explicit work list (no native frame per expression level).

#### Required validation

`src/backends/js/tests/{prelude,runtime_helpers,map_statements,numeric_proofs}.rs` and the JS golden cases that pin prelude contents.

#### Linked findings

None.

### AUD-0029-F04: Statement and Invoke paths each render the same fallible helper calls

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the three helper-call renderings are duplicated at the cited lines and the `"binary-float validation"` versus `"ValidateFloat"` label drift is present.

#### Evidence

- Loop-step failure: `src/backends/js/js_statement.rs:154-160` and `817-824` both build `__moth_error_result({default_message:?}, {code})` from `cause.builtin_error_code()`.
- Float formatting: `emit_format_float_statement` at `js_statement.rs:599-604` and `prepare_invoke` at `825-831` both lower the source, call `float_source_scalar` and format `__moth_format_float({value}, {bits}, "{scalar}")`.
- Float validation: `emit_validate_float_statement` at `js_statement.rs:619-624` and `prepare_invoke` at `833-839` both format `__moth_float_validate({value}, {bits})`.
- The copies have already drifted in their diagnostic labels: the statement passes `"binary-float validation"` (line 620) and the Invoke passes `"ValidateFloat"` (line 835) for the same `float_source_scalar` invariant.
- The statement forms differ only in wrapping the identical call in `__moth_numeric_trap(...)` through `emit_numeric_carrier_assignment` (line 657-664). The Invoke form captures the same call into `__invoke_result`.

#### Counter-explanation tested

Statement and Invoke delivery are deliberately different: trap versus recoverable edge. That difference is real, but it sits entirely in the delivery wrapper. Numeric operations already show the intended split, with `lower_numeric_operation` (line 340-368) shared by `emit_numeric_op_statement` and `prepare_invoke`. Cast lowering similarly shares `js_cast_expression_for_policy`. These three operations never received the same treatment.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule". The runtime helper ABI (argument order, precision bits, scalar name) for three helpers is spelled out twice. A change to `__moth_format_float` or `__moth_error_result` arguments must be made in two places, and the label drift shows the copies are already diverging.

#### Root owner

`src/backends/js/js_statement.rs`.

#### Suggested correction

Non-authorising. Add one call-rendering function per operation (or one `lower_fallible_helper_call` over a small enum), used by both the statement path and `prepare_invoke`. Delivery stays at each caller. Use one diagnostic label per invariant.

#### Fix scope and preserved invariants

Byte-identical output. Preserve operand evaluation order (source lowered before precision lookup has no side effect), statement trap delivery, Invoke capture and slot clearing, and fast loop-guard throwing.

#### Required validation

`src/backends/js/tests/{numeric_statements,results,fast_numeric_runtime}.rs` and the JS float formatting and validation cases.

#### Linked findings

None.

### AUD-0029-F05: Return terminators each rediscover the current function by linear scan

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `current_function` is read only by the two return terminators, each re-scans `hir.functions` with divergent `compiler_bug!` text, and the caller already holds `emission.function: &'hir HirFunction`.

#### Evidence

- `src/backends/js/js_function.rs:55-62`: `emit_function` already holds `&HirFunction` but stores only `current_function: Option<FunctionId>`.
- `src/backends/js/js_statement.rs:911-927` (`emit_return_terminator`) and `969-985` (`emit_error_return_terminator`) each turn that ID back into the function with `self.hir.functions.iter().find(...)`, using two different "missing function" `compiler_bug!` messages and two different `Option` idioms.
- These two methods are the only readers of `current_function` (grep). Both need only `function.return_contract`.

#### Counter-explanation tested

The ID might be stored to avoid lifetime coupling between the emitter and the function. But `FunctionEmission` already carries `&'hir HirFunction` (`emitter.rs:88-93`) and `JsEmitter` already holds `&'hir HirModule`, so a stored `&'hir HirFunction` or return contract adds no new lifetime. The scan is not semantic validation. It only reconstructs a value the caller had.

#### Violated contract or cost

The redundancy guide's "consumer repeats a lookup because an earlier owner does not publish the needed fact". The same reconstruction appears twice with divergent failure text, and every `Return` and `ReturnError` scans the function list. No speedup is claimed.

#### Root owner

`emit_function` in `src/backends/js/js_function.rs`, with the `current_function` field in `emitter.rs`.

#### Suggested correction

Non-authorising. Store the current function's `&'hir HirFunction` (or its return contract) instead of the ID. Pass `emission.function` with its `'hir` lifetime into `emit_function` and delete both scans.

#### Fix scope and preserved invariants

Keep the defensive return-slot and error-slot checks and their `compiler_bug!` lane.

#### Required validation

`src/backends/js/tests/{results,never_calls,control_flow}.rs`.

#### Linked findings

None.

#### Resolution 2026-12-03

The emitter retains the active HIR function reference through body emission. Both return terminators read that contract directly. Active-function and result-slot invariant checks remain in the same emission paths.

### AUD-0029-F06: `escape_js_char` duplicates the per-character loop of `escape_js_string`

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `escape_js_char` repeats `escape_js_string`'s match arms exactly and has one caller at `js_expr.rs:70`.

#### Evidence

`src/backends/js/js_expr.rs:734-752` (`escape_js_char`) repeats the match arms of `escape_js_string` at `js_expr.rs:640-659` exactly: backslash, quote, `\n`, `\r`, `\t`, `\0`, other controls as `\uXXXX`, and quoting. Its only caller is `js_expr.rs:70`. Grep finds no other JS string escaper in `src/`, `crates/` or `xtask/`.

#### Counter-explanation tested

A `char` entry point avoids allocating a temporary string. `char::encode_utf8` into a stack buffer gives `escape_js_string` a `&str` with no heap allocation. The escaping rules for a `Char` literal and a string literal are the same, since both lower to JS string carriers.

#### Violated contract or cost

`AGENTS.md`: "Don't re-implement what's a few files over." Any change to escaping, such as handling U+2028 and U+2029, must be made twice, or `Char` and `String` literals will escape differently.

#### Root owner

`src/backends/js/js_expr.rs`.

#### Suggested correction

Non-authorising. Delete `escape_js_char` and lower `Char` with `escape_js_string(value.encode_utf8(&mut [0; 4]))`.

#### Fix scope and preserved invariants

Byte-identical literals.

#### Required validation

`src/backends/js/tests/expressions.rs` and the char literal cases.

#### Linked findings

None.

#### Resolution 2026-12-03

The Char expression uses the string escaper for non-NUL characters and retains its standalone NUL spelling. The expression test covers the distinct Char and String NUL encodings, quotes, reverse solidus, controls and Unicode. The HTML character cases and normal special-character rendering passed.

## Checked and clean

- `reachability.rs`: one liveness owner (`invoke_failure_edge_is_live`) shared by emission, cycle detection, branch inspection and all demand scans. The two closures (`collect_declaration_blocks` unpruned, `collect_reachable_blocks` pruned) serve deliberately different contracts and share `hir::utils::collect_reachable_blocks` and one sort.
- `classify_numeric_operation`, `collect_numeric_operation_helpers` and `proven_integer_narrowing`: one owner shared by lowering and demand. The pre-emission demand scan is a necessary second pass, because the prelude is written before the bodies, not a duplicate owner.
- `lookups.rs`: one checked lookup per symbol domain. `output.rs`: one indentation owner.
- `js_calls.rs`: the three stable-identity name lookups (`CrossModule`, `ModulePrivate`, `Generated`) read three separate build-owned maps keyed by distinct identity domains. Keeping them as separate arms is clearer than a generic helper. `substitute_inline_expression` is the only placeholder validator (grep).
- `external_module_export_glue_function_name` in `mod.rs` is the single naming owner shared with `projects/html_project/external_js/runtime_glue/{mod,source}.rs`.
- `JsLoweringConfig` constructors: `html_page_bundle` and `html_wasm_companion` derive from `direct_js`, so there is no parallel default.
- `js_function.rs`: `inspect_branch_pair` already consolidates the `If` and live-Invoke join logic. Structured emission and the dispatcher share `prepare_invoke`, the transfer helpers, `lower_match_arm_condition` and the terminator emitters.
- `lower_ordered_comparison` and `lower_typed_equality` are shared by binary operators, option equality and match patterns.
- `build_field_symbol_raw` is the single field-name owner used by source fields and the builtin `Error` field-name exports.

## Limitations

- Static inspection only. Equivalence claims (F01, F04, F06) rest on reading code paths, and emitted output was not diffed.
- `runtime/**`, `package_bindings/**`, `numeric_carrier.rs` and `tests/**` are excluded by assignment. `numeric_carrier.rs` was read only for signatures.
- `RouteConstruct` lowering (Wire/Route) was excluded under the syntax-migration exclusion.
- F03's proposed HIR-owned visitor would also touch `src/backends/backend_feature_validation.rs`, which is outside this area. That file's copy was read only as comparison evidence.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited `path:line` in `value_use.rs`, `js_expr.rs`, `js_statement.rs`, `js_function.rs`, `emitter.rs`, `symbols.rs`, `identifiers.rs` and `backend_feature_validation.rs`; grepped `src`, `crates` and `xtask` (including `src/backends/js/tests`) for every claimed caller; checked `docs/bug-reports.md`, the open-findings index, closed reports and active plans for overlap.
- Result: 6 confirmed (F01-F06), 0 corrected, 0 rejected.
- Limitation: static verification only. No builds, tests or emitted-output diffs were run, so byte-identical-output claims remain reading-based.
