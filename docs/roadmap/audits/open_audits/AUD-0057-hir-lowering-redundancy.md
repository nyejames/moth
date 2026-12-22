# AUD-0057: HIR lowering redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.hir.lowering` - AST-to-HIR lowering in `src/compiler_frontend/hir/`: `hir_builder.rs`, `hir_builder/**`, `hir_expression.rs`, `hir_expression/**` except `hir_expression/templates/**`, `hir_statement.rs`, `hir_statement/**` and `expression_rewrite.rs`. Excludes HIR validation/constraints and borrow- or region-specific analysis.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Reachability and caller claims rest on whole-repository text search (src, tests, xtask, crates) plus reading the dispatch code. They are not compiler-checked.`

## What was inspected

Read in full:

- `src/compiler_frontend/hir/mod.rs` (module map, context only)
- `src/compiler_frontend/hir/hir_builder.rs`
- `src/compiler_frontend/hir/hir_builder/metadata.rs`
- `src/compiler_frontend/hir/hir_expression.rs`
- `src/compiler_frontend/hir/hir_expression/{calls,constraint_evidence,expression_walk,numeric,operators,option_propagation,places,types}.rs`
- `src/compiler_frontend/hir/hir_expression/fallible/{mod,catch,continuation,external,propagation}.rs`
- `src/compiler_frontend/hir/hir_expression/runtime/{mod,operation_lowering,short_circuit_cfg,temp_assignment}.rs`
- `src/compiler_frontend/hir/hir_statement.rs`
- `src/compiler_frontend/hir/hir_statement/{control_flow,declarations,entry_start,match_captures,never_call,returns,value_blocks}.rs`
- `src/compiler_frontend/hir/expression_rewrite.rs` (the HIR bottom-up rewriter; its only production caller is `match_captures.rs`)
- `src/compiler_frontend/hir/hir_statement/loop_lowering.rs` lines 1-1060, 1225-1475 and 2110-2244

Skimmed by search only, not read line by line: `loop_lowering.rs` lines 1060-1225 (range step emission) and 1475-2110 (collection-loop runtime, seed and step emission).

Context read but not audited: `hir/module.rs` `compact_block_ids`, `hir/hir_side_table.rs` name bindings, `hir/validation/{expressions,channels}.rs` (the `HirUnaryOp::Neg` rejection and the builtin `Error` lookup), `symbols/path_interner/fork.rs`, `builtins/casts/evidence.rs` `type_id_for_builtin_target`, `builtins/error_type.rs`, `datatypes/environment.rs` `type_id_for_canonical_identity`, `ast/statements/value_production/types.rs` `optional_cast_catch_target`, `ast/expressions/expression_rewrite.rs` (to confirm it is a separate AST-owned rewriter) and `backends/js/js_expr.rs` (`HirUnaryOp` consumer).

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, and `Stage 5: HIR and validation` in full (`Dense HIR ownership`, `Lowering boundary`, `Result channels`, `Never functions and terminating calls`, `Lazy assertion failure messages`, `HIR validation`, `Numeric ownership`, `Call targets`)

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md` has no `frontend.hir.lowering` row, and no earlier formal audit covers this area. `docs/roadmap/completed_audits_log.md` and `closed_audits/` have no HIR-lowering report.
- `docs/bug-reports.md` has no entry for any candidate below. The entry at line 146 ("Unresolved struct 'Error' during HIR lowering") is a different, correctness-level symptom near F07's struct resolution. It is not a duplicate.
- `docs/roadmap/open-audit-findings.md` has no HIR-lowering finding.
- Active plans: the `moth-new-syntax` migration rewrites parsing and template TIR/slots, not AST-to-HIR lowering. No plan in `docs/roadmap/plans/` owns or schedules deletion of any path named below. None is a named migration bridge.

## Findings

### AUD-0057-F01: The inner expression dispatcher keeps unreachable producer arms, two dead helpers and a copied error-typed branch

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `lower_expression_results` (`hir_expression.rs:124-185`) routes every producer, including error-typed collection and map builtins, away from `lower_default_expression_results`. The only other inner-dispatcher caller (`:1001`) passes a `Cast` root (`optional_cast_catch_target`), so the producer arms at `:435-441` and `:543-545` and their helpers are unreachable. The block at `:338-348` repeats `lower_error_typed_expression_results` (`:246-260`).

#### Evidence

`lower_expression_results` (`hir_expression.rs:124-185`) routes every producer before the generic dispatcher:

- `ValueBlock`, `Call`, `MethodCall` and `HandleFallible` always take their own arms (`:148-165`, `:171-173`).
- `CollectionBuiltin` and `MapBuiltin` take their own arms when `error_type` is `None` (`:159-170`). Otherwise they take the `_ if expr.error_type().is_some() && !Cast` arm (`:174-178`).
- Only the remaining operations, plus `Cast`, reach `lower_default_expression_results` (`:179`). That is the only caller of `lower_expression_with_root_cast_result_type(expr, None)` (`:269`).

The only other caller is `lower_value_block_catch` (`:1001`). It passes the protected expression only when `optional_cast_catch_target` returned `Some`, which requires a `Cast` root (`ast/statements/value_production/types.rs:449-455`).

So these arms in `lower_expression_with_root_cast_result_type` never run:

- `Call | MethodCall | CollectionBuiltin | MapBuiltin | HandleFallible => self.lower_single_result_expression(expr)` (`hir_expression.rs:435-441`)
- `ValueBlock(block) => self.lower_value_block_expression(expr, block)` (`:543-545`)

Their helpers `lower_single_result_expression` (`:581-591`) and `lower_value_block_expression` (`:595-605`) have no other callers anywhere in the repository. `lower_single_result_expression` is also a line-for-line copy of `lower_expression` (`:103-112`).

There is a second copy in the same file. `lower_bound_call_results` handles an unhandled error-typed call at `:338-348`. That branch is the body of `lower_error_typed_expression_results` (`:246-260`), copied verbatim with the same `emit_result_expression_to_current_block` call, the same active-catch selection and the same empty prelude.

#### Counter-explanation tested

- *The arms are defensive.* The neighbouring operator and raw-template arms (`:413-422`, `:460-466`) already show the module's defensive style: an explicit `hir_transformation` failure. The producer arms do something else. They silently re-enter `lower_expression_results`, which would run the entry bookkeeping (`log_expression_input` and `accumulate_function_provenance`, `:142-143` and `:393-395`) a second time for the same node if they were ever reached. They are not a safe fallback.
- *A template or test caller reaches the inner dispatcher.* Search finds only the two callers above. The function is private to `hir_expression.rs`.
- *The copied error-typed branch differs.* Both use the call expression's own span and the same delivery selection, and neither returns a prelude.

#### Violated contract or cost

`AGENTS.md`: "Keep one current implementation path". The dispatch for one AST operation is split across two matches. A maintainer who changes how a producer kind lowers must find both matches and decide which one is live. The dead arms suggest that `lower_expression` (via the inner dispatcher) is a second route for producers, which it is not.

#### Root owner

`src/compiler_frontend/hir/hir_expression.rs` expression dispatch.

#### Suggested correction

Non-authorising. Make the producer arms of `lower_expression_with_root_cast_result_type` an explicit `hir_transformation` invariant failure, like the operator arm. Alternatively, narrow the function's input so those operations cannot reach it. Delete `lower_single_result_expression` and `lower_value_block_expression`. Have `lower_bound_call_results` call `lower_error_typed_expression_results` instead of repeating it.

#### Fix scope and preserved invariants

`hir_expression.rs` only. Preserve exactly-once entry bookkeeping and provenance accumulation per authored node, and root-span restoration. Native producers must still route through `lower_expression_results`.

#### Required validation

HIR lowering unit tests (`src/compiler_frontend/hir/tests/`), the catch/cast integration cases under `tests/cases/` and `cargo clippy` for dead-code warnings.

#### Linked findings

AUD-0058-F04 (the same dispatcher's current-block scan).

### AUD-0057-F02: `some(value)` construction is hand-built in four places, and each interns the field name again

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the four cited sites each intern `"value"` and build `VariantConstruct { carrier: Option, variant_index: 1 }` with one named field. Two (`hir_expression.rs:503`, `continuation.rs:232`) use a literal `1` instead of `OPTION_SOME_VARIANT_INDEX`, and `calls.rs:722-760` and the two `none` constructions also repeat the shape. (`terminators.rs:234` has another literal `1` outside this area.)

#### Evidence

Each site below checks or assumes `option_inner_type(target) == Some(value_type)`. Each then interns `"value"`, appends one `HirVariantField { name: Some(value), value }` and makes a `VariantConstruct { carrier: Option, variant_index: 1 }` row:

- `hir_expression.rs:484-511`: the `Coerce` arm. It uses a literal `variant_index: 1`.
- `hir_expression.rs:1415-1458`: `wrap_value_to_optional_type`. It uses `OPTION_SOME_VARIANT_INDEX`.
- `hir_expression/fallible/continuation.rs:208-245`: `coerce_postfix_error_payload`. It uses a literal `variant_index: 1` and a `None` row span.
- `hir_statement/declarations.rs:243-264`: the const-store `OptionSome` visitor. This copy differs only in producing `ValueKind::Const`.

`hir_expression/calls.rs:722-760` (`rewrap_option_some`) rebuilds the same row from an existing wrapper's field name. The empty `none` row is also built twice, once with `append_variant_fields(&[])` (`option_propagation.rs:139-162`) and once with `HirVariantFieldRange::empty()` (`declarations.rs:266-275`). The `declarations.rs:244-245` comment says option payloads are named `value` "matching runtime `VariantConstruct` producers and `VariantPayloadGet` readers". That rule is maintained only by repetition.

#### Counter-explanation tested

- *The sites differ semantically.* The value kind (`Const` for store constants, `RValue` elsewhere) and the row span differ. The variant index, field name, carrier and field layout are identical, so a constructor taking the value kind and span keeps every distinction.
- *Each site fails differently when the type is not an option.* That holds for the check (error, `compiler_bug!` or fall-through). The construction step after the check is the same.

#### Violated contract or cost

The option payload layout (field name `value`, `OPTION_SOME_VARIANT_INDEX`) is a cross-stage contract read by backends and `VariantPayloadGet`. It is hand-maintained at five sites, two of which use a magic `1` instead of the named constant. Each call also re-interns `"value"` through the string table.

#### Root owner

HIR expression construction on `HirBuilder` in `hir_expression.rs`, beside `make_expression` and `make_local_load_expression`.

#### Suggested correction

Non-authorising. Add one `make_option_some(value, option_type, value_kind, span, region)` and one `make_option_none` constructor. Route the five sites through them, and keep each site's own wrappability check.

#### Fix scope and preserved invariants

The `hir_expression/**` and `hir_statement/declarations.rs` sites. Preserve the value kind per site, row spans and side-table mapping (`make_expression` maps the span), and the `VariantPayloadGet` field index 0.

#### Required validation

HIR snapshot and validation tests, option, catch-coercion and const-option cases under `tests/cases/`, and the JS and Wasm option lowering cases.

#### Linked findings

None.

### AUD-0057-F03: Value-join scaffolding has parallel copies of result-local allocation and place-to-value materialisation

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `materialize_value_block_result` (`value_blocks.rs:113-134`) and `materialize_short_circuit_result_value` (`temp_assignment.rs:26-52`) are the same Place-`Load` to RValue-`Load` rewrite, and `catch.rs:46-50` repeats the merge-block result-local loop of `allocate_value_block_result_locals` (`value_blocks.rs:142-157`).

#### Evidence

- `hir_statement/value_blocks.rs:113-134` (`materialize_value_block_result`) and `hir_expression/runtime/temp_assignment.rs:26-52` (`materialize_short_circuit_result_value`) are behaviourally identical. Each turns a `Load(place)` row with `ValueKind::Place` into a new `Load(place)` row with `ValueKind::RValue`, keeping its span, type and region. Any other row is returned unchanged.
- `hir_expression/fallible/catch.rs:43-50` allocates catch merge result locals the same way as `allocate_value_block_result_locals` (`value_blocks.rs:142-157`): switch to the merge block, then `lower_type_id` and `allocate_temp_local` per slot, then switch back. The only difference is that catch also allocates its error local first, in a different block.

#### Counter-explanation tested

- *Short-circuit and value-block joins are distinct concepts.* Both implement the Stage 5 rule that a produced value must not alias the source binding's cell ("materialising a produced value does not imply an independent copy" and "The value's resolved place/rvalue classification determines the incoming binding relationship"). One rule with two implementations can drift.
- *`snapshot_loop_operand` (`loop_lowering.rs:632-651`) and the `return!` copy (`returns.rs:96-114`) are further copies.* They produce `Copy`, not `Load`, and `return!` converts any `Load` regardless of value kind. These are deliberate distinctions, so they are not grouped here.

#### Violated contract or cost

`AGENTS.md`: "Before adding a helper ... search the current owner, adjacent modules ... Don't re-implement what's a few files over." Coordinated edits are needed if the binding-relationship rule for joins changes.

#### Root owner

The value-join protocol in `hir_statement/value_blocks.rs`, which `catch.rs` already consumes through `value_block_result_expressions`.

#### Suggested correction

Non-authorising. Keep one place-to-value materialiser and one result-local allocator, visible to `hir_expression`. Delete the short-circuit copy and the inline catch loop.

#### Fix scope and preserved invariants

Local-allocation order (HIR snapshots observe it, `loop_lowering.rs:597` documents this for loops), the block that owns each local, and the `ValueKind` of produced rows.

#### Required validation

HIR snapshot tests for `and`/`or`, value `if`/`match` and catch. Borrow-validation cases that read join locals.

#### Linked findings

None.

### AUD-0057-F04: `HirBuilder::region_index_by_id` is write-only state

- State: `closed`
- Resolution: Removed the unused map and its append-only forwarding helper. All region producers append directly to the existing module vector with the same IDs, ordering and parents.
- Remediation verification: Independent review confirmed no other callers or readers, and traced the unchanged validator and borrow consumers. Pinned formatting, `cargo check --locked -p moth` and all 437 HIR unit tests passed.
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - repository-wide search (`src`, `crates`, `xtask`, `tests`) finds `region_index_by_id` only at its declaration (`hir_builder.rs:343`), initialiser (`568`) and insert (`1050`). This is a builder index, not borrow or region analysis.

#### Evidence

`hir_builder.rs:343` declares `region_index_by_id: FxHashMap<RegionId, usize>`. `:568` initialises it and `push_region` (`:1048-1052`) inserts into it. Nothing reads it. A whole-repository search (src, tests, xtask, crates) finds only these three lines. Its siblings `block_index_by_id`, `function_index_by_id` and `local_index_by_id` all have readers.

#### Counter-explanation tested

A test or feature-gated path may read it. No `cfg` gate or test reference exists, and the field is `pub(super)` with no use in `hir/`.

#### Violated contract or cost

`AGENTS.md`: "Avoid leaving unused variables and dead code". This is a parallel index that never serves a lookup but is maintained for every region. Its presence under "Fast ID -> arena index maps" implies that regions are looked up by index, which they are not.

#### Root owner

`src/compiler_frontend/hir/hir_builder.rs`.

#### Suggested correction

Non-authorising. Delete the field, its initialiser and the insert in `push_region`.

#### Fix scope and preserved invariants

None beyond compiling. `module.regions` ordering is unchanged.

#### Required validation

`cargo check`, and the HIR unit tests.

#### Linked findings

AUD-0058 (performance) records the same per-region insert only as linked context, not as a separate finding.

### AUD-0057-F05: Pure forwarding layers and a constant-argument mapper remain in the lowering dispatch

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - every listed forwarder has one caller and adds nothing, and `lower_unary_op` is called only with `Operator::Not` (`operation_lowering.rs:157`). Correction: `emit_fallible_operation` has six callers, not seven.

#### Evidence

Each of these has exactly one caller and forwards its arguments unchanged, adding no check, state or name that the target lacks:

- `HirBuilder::process_ast_node` (`hir_builder.rs:1023-1029`) forwards to `lower_top_level_node`. Its single caller is `hir_builder.rs:836`.
- `lower_range_loop_statement` (`hir_statement.rs:663-682`) forwards to `lower_range_loop_statement_impl`. Its comment explains the submodule split, which needs no forwarding layer.
- `lower_collection_loop_statement` (`hir_statement.rs:684-701`) forwards to `lower_collection_loop_statement_impl`.
- `lower_while_statement` (`control_flow.rs:260-269`) forwards to `lower_while_statement_impl`.
- `lower_break_statement` and `lower_continue_statement` (`control_flow.rs:198-204`, `:231-237`) forward to `emit_break_to_current_loop` and `emit_continue_to_current_loop`, which have no other callers, including in `hir_expression/templates/**`.
- `emit_fallible_operation` and `emit_fallible_call_operation` (`fallible/continuation.rs:41-60`) both forward to `emit_fallible_operation_at_site`. They differ only in passing `None` or `site`.

`lower_unary_op` (`hir_expression/operators.rs:54-67`) has one caller, which passes the constant `&Operator::Not` (`runtime/operation_lowering.rs:157`). Its `Operator::Negate => HirUnaryOp::Neg` arm is unreachable. If it ran, it would produce a shape that HIR validation rejects ("Plain HirUnaryOp::Neg must be lowered through HirStatementKind::NumericOp", `validation/expressions.rs:602-604`).

#### Counter-explanation tested

- *The `_impl` split keeps dispatch readable.* The dispatcher in `lower_statement_node` could call the `_impl` (or renamed) functions directly with the same arguments. The extra hop adds a navigation step and a second name for one operation. `AGENTS.md` flags "forwarding helpers ... whose main effect is another navigation step".
- *`emit_fallible_operation` documents "no operand site".* Six callers pass no site (`hir_expression.rs:1137`, `1406` and four in `numeric.rs`). An `Option` argument at the call site is explicit and equally short.
- *Negation might later use `UnaryOp`.* Stage 5 says "Scalar arithmetic and negation use explicit checked numeric operations", so that route is excluded by design.

#### Violated contract or cost

`AGENTS.md` "Avoid wrapper types, forwarding helpers and context objects whose main effect is another navigation step". Style guide "Prefer direct data and control flow when another layer adds no invariant or ownership boundary."

#### Root owner

`hir_builder.rs`, `hir_statement.rs`, `hir_statement/control_flow.rs`, `hir_expression/fallible/continuation.rs`, `hir_expression/operators.rs`.

#### Suggested correction

Non-authorising. Call the owning functions directly from their dispatchers and give the survivors the statement-level names. Merge the two fallible emitters into one function taking `Option<CallOperandSiteId>`. Replace `lower_unary_op` with `HirUnaryOp::Not` at its only call site.

#### Fix scope and preserved invariants

Name and visibility changes only. Preserve the `folded false` skip in `lower_while_statement_impl` and the body-emitter entry points that templates use (`lower_*_with_body_emitter`).

#### Required validation

`cargo check`, clippy, HIR unit tests.

#### Linked findings

Incidental lead: `HirUnaryOp::Neg` itself looks unproduced (see the final message). It is outside this area.

### AUD-0057-F06: Nominal struct and choice ID resolution by type is implemented three times each, and the generic registrars carry unused parameters

- State: `superseded`
- Phase 10 resolution at `d1febb4dd6`: `struct_id_for_type` and `choice_id_for_type` own nominal lookup. Removed the remaining const and match forwarders and unused completed-pattern paths. VerifyPatterns traced the cutover; HIR, generic and capture controls passed.
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the generic-instance-or-nominal-path resolution is repeated at `hir_expression.rs:614-641`, `772-787`, `declarations.rs:325-373`, `places.rs:463-516` and `match_captures.rs:332-362`, and `resolve_or_register_generic_struct` and `_choice` ignore `_type_id` (and `_span`) at all six call sites.

#### Evidence

Each site below implements "if the type identity is `GenericInstance(key)`, call `resolve_or_register_generic_*`, else look up the nominal path".

Choice resolution:

- `lower_choice_expression`, inline (`hir_expression.rs:614-641`)
- `resolve_const_choice_id` (`hir_statement/declarations.rs:361-373`)
- `choice_id_for_scrutinee_type` (`hir_statement/match_captures.rs:332-362`), which adds a `variants_for` check

Struct resolution:

- `lower_struct_expression`, inline (`hir_expression.rs:771-787`), which goes from nominal path to `resolve_struct_id_from_nominal_path`
- `resolve_const_struct_id` (`declarations.rs:325-359`), which goes from `TypeDefinition::Struct(def).path` to `resolve_struct_id_from_nominal_path`
- `resolve_struct_id_for_type_or_error` (`hir_expression/places.rs:463-516`), which reads `structs_by_name` directly for plain structs

`resolve_or_register_generic_struct` takes `_type_id` and `resolve_or_register_generic_choice` takes `_type_id` and `_span` (`hir_expression/types.rs:53-57`, `:139-144`). None of these is used, yet all six call sites compute and pass them.

#### Counter-explanation tested

- *The inputs differ.* Some callers hold a nominal path and some only a `TypeId`. In every case the path is derivable from the `TypeId` through `type_environment.nominal_path`, as `resolve_const_struct_id` and `lower_choice_expression` already do. The resulting ID is the same.
- *The match-capture `variants_for` check is extra validation.* It can stay as a caller-side precondition.
- *The error texts differ deliberately.* They are invariant failures and carry no user-facing contract.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule". The struct copies already differ in their lookup route (`TypeDefinition::Struct.path` vs `nominal_path` vs a direct `structs_by_name` read). A change to how generic instances or imported nominal types map to HIR IDs has to be made in six places. Unused parameters force every caller to compute values that are thrown away.

#### Root owner

`hir_expression/types.rs`, which already owns generic struct and choice registration.

#### Suggested correction

Non-authorising. Add one `struct_id_for_type(TypeId)` and one `choice_id_for_type(TypeId)` in `types.rs` and route the six sites through them. Drop the unused parameters.

#### Fix scope and preserved invariants

Preserve choice pre-registration as a pure lookup for non-generic choices (`resolve_choice_id` must not lazily create). Preserve generic-instance keying by `GenericInstantiationKey`, the `StructId` and `ChoiceId` allocation order, and the "const record reached runtime struct lowering" invariant in `lower_struct_expression`.

#### Required validation

HIR tests for generic structs and choices, const records, match captures and field access. Generic cases under `tests/cases/`.

#### Linked findings

AUD-0058-F01 (field-ID resolution after struct resolution).

### AUD-0057-F07: Named-local registration is hand-copied four times and the copies register different side-table facts

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `allocate_named_local` (`declarations.rs:698-737`) and `register_loop_binding_local` call `map_local_source`, `bind_local_origin(User)` and `map_ast_to_hir`, while both match-capture copies (`match_captures.rs:61-110`) register the block local and name only.

#### Evidence

Four sites perform "allocate a `LocalId`, build a `HirLocal`, register it in the current block and bind its name":

- `allocate_named_local` (`hir_statement/declarations.rs:698-737`) also calls `map_local_source`, `bind_local_origin(User)` and `map_ast_to_hir(span, Local)`, and inserts into `locals_by_name`.
- `register_loop_binding_local` (`hir_statement/loop_lowering.rs:2169-2223`) makes the same side-table calls but maps the AST span to the loop span and leaves scope insertion to `with_temporary_local_bindings`.
- `register_match_arm_capture_locals` has two copies, for choice captures (`match_captures.rs:61-82`) and option captures (`:91-110`). Neither calls `map_local_source`, `bind_local_origin` or `map_ast_to_hir`.
- `allocate_compiler_local` (`hir_expression.rs:1573-1620`) is the compiler-temporary variant. It interns a generated `__hir_tmp_N` path and is legitimately different.

#### Counter-explanation tested

- *Captures deliberately skip origin binding.* Calls treat a missing origin as `User` (`calls.rs:634-636`, `is_none_or(... == User)`), so the origin gap may be harmless. Nothing documents the missing `map_local_source` and AST-to-HIR mapping, though, and local source mapping feeds diagnostics. Either way, the same registration steps are maintained by copy and already differ.
- *Scope handling differs.* True. Loop bindings and captures use temporary scope binding. That difference sits after registration and does not justify copying the registration itself.

#### Violated contract or cost

`AGENTS.md`: "Share only identical behaviour with a clear owner ... Don't re-implement what's a few files over." An authored local's side-table registration is the input for diagnostics and borrow naming. Four copies with three different side-table sets mean a new per-local fact must be added in four places, and one copy has already missed three.

#### Root owner

`hir_statement/declarations.rs` (`allocate_named_local`).

#### Suggested correction

Non-authorising. Split `allocate_named_local` into a registration step for authored locals (block, source, name, origin and AST mapping) and the scope insertion. Use the registration step from loop bindings and match captures. First decide, and document, whether captures should carry the full authored-local side-table facts. That decision may change diagnostics output, so it needs its own check.

#### Fix scope and preserved invariants

Local-allocation order, `locals_by_name` scoping for captures and loop bindings, binding spans. Any side-table change for captures is observable in diagnostics and needs explicit acceptance.

#### Required validation

Match-capture and loop-binding HIR tests, borrow diagnostics that name capture or loop locals, and snapshot tests of the side table.

#### Linked findings

None.

## Checked and clean

- **`expression_rewrite.rs`** (HIR) and `ast/expressions/expression_rewrite.rs` are separate owners for separate IRs (dense HIR rows and AST expression storage). The HIR rewriter has one production caller (`match_captures.rs`) and reuses unchanged rows as designed.
- **Three fallible-result maps** (`imported_fallible_results_by_origin`, `module_private_...`, `generated_...`, `hir_builder.rs:322-327`) are re-keyed indexes of `imported_functions_by_name` by stable call target. `result_call_slots` looks them up by `CallTarget`, which the local-path-keyed contract map cannot serve. They are retained derived indexes, not competing authorities.
- **`lower_collection_builtin_results` and `lower_map_builtin_results`** (`hir_expression.rs:191-230`) unpack the builtin facts into the call-lowering inputs. They are thin, but each names a distinct builtin contract (external call vs `MapOp`). Retained.
- **Fallible delivery selection** ("active catch, otherwise propagate or trap") appears in `finish_handled_fallible_results`, `lower_cast_results_with_implicit_delivery`, `lower_numeric_results_to_success_value(s)` and `lower_conversion_results`. Each applies a different rule (any handler, a builtin-`Error`-only handler, or a store-vs-cast runtime failure). These are distinct contracts, not duplication. Only the verbatim error-typed copy is filed (F01).
- **Match lowering** has two strategies (inline guards, CFG guards). Their arm-tail merge handling is about ten repeated lines, which is clearer kept local than routed through a helper. Retained.
- **`lower_if_with_body_emitter`**, **`lower_while_with_body_emitter`** and the range and collection `*_with_body_emitter` entries are the single CFG owners shared with runtime templates. The statement and template paths already converge.
- **Loop step helpers** (`emit_loop_zero_step_guard`, `emit_loop_step_positive_test`, `emit_loop_local_load` with `ValueKind::Place`) are already shared between range and collection loops. `emit_loop_local_load` differs from `make_local_load_expression` in value kind on purpose.
- **The skipped-source evidence walk** (`constraint_evidence.rs`) and the live HIR evidence scan (`metadata.rs`) cover disjoint code (omitted AST vs retained HIR). The module docs state this split and it holds.
- **`set_block_terminator` and the `emit_terminator*` family** have one owner and an explicit authored-span split.
- **Statement dispatch** (`lower_statement_node`) and top-level dispatch have no stale arms. `StructDefinition` is an intentional no-op in both.
- **`snapshot_loop_operand` and the `return!` copy** (`Copy` rows) are distinct from the `Load`-RValue materialisers in F03.

## Limitations

- `hir_expression/templates/**` is excluded by assignment, because the syntax migration rewrites slot application. Callers inside it were searched only to confirm that proposed deletions do not break template entry points.
- HIR validation, constraint facts and verification, the private failure lane and reachability are excluded (owned by other auditors). They were read only where a lowering claim depended on them.
- `loop_lowering.rs` lines 1060-1225 and 1475-2110 were skimmed by search, not read line by line. This is the only reason coverage is `partial`. Range step emission and the collection stepped pipeline may hold duplication that this run did not evaluate.
- No builds, tests or clippy runs. Claims of unreachable or write-only code rest on reading the dispatch and on whole-repository search.

## Verification

- Date: 2026-12-03, independent verifier, at the current tree (production code unchanged from `4d054da6`).
- Re-checked: every cited location for F01-F07 in `hir_expression.rs`, `hir_expression/{types,places,operators,calls,option_propagation}.rs`, `fallible/{continuation,catch}.rs`, `runtime/{temp_assignment,operation_lowering}.rs`, `hir_statement.rs`, `hir_statement/{control_flow,declarations,value_blocks,match_captures,loop_lowering}.rs` and `hir_builder.rs`, plus `ast/statements/value_production/types.rs` and `validation/expressions.rs`. Callers were re-grepped across `src`, `crates`, `xtask` and `tests`. No finding touches `hir_expression/templates/**`, `channels.rs` or borrow-region analysis.
- Result: 6 confirmed, 1 corrected (F05 caller count), 0 rejected.
- Limitation: static verification only. Unreachability and write-only claims rest on dispatch reading and search, not on clippy or coverage.
