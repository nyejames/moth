# AUD-0058: HIR lowering performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.hir.lowering` - AST-to-HIR lowering in `src/compiler_frontend/hir/`: `hir_builder.rs`, `hir_builder/**`, `hir_expression.rs`, `hir_expression/**` except `hir_expression/templates/**`, `hir_statement.rs`, `hir_statement/**` and `expression_rewrite.rs`. Excludes HIR validation/constraints and borrow- or region-specific analysis.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. No benchmarks, profiles or timers were run. Every finding is an unmeasured structural efficiency finding with no claimed speedup.`

## What was inspected

Read in full (the same surface as AUD-0057):

- `src/compiler_frontend/hir/hir_builder.rs` and `hir_builder/metadata.rs`
- `src/compiler_frontend/hir/hir_expression.rs`
- `src/compiler_frontend/hir/hir_expression/{calls,constraint_evidence,expression_walk,numeric,operators,option_propagation,places,types}.rs`
- `src/compiler_frontend/hir/hir_expression/fallible/{mod,catch,continuation,external,propagation}.rs`
- `src/compiler_frontend/hir/hir_expression/runtime/{mod,operation_lowering,short_circuit_cfg,temp_assignment}.rs`
- `src/compiler_frontend/hir/hir_statement.rs`
- `src/compiler_frontend/hir/hir_statement/{control_flow,declarations,entry_start,match_captures,never_call,returns,value_blocks}.rs`
- `src/compiler_frontend/hir/expression_rewrite.rs`
- `src/compiler_frontend/hir/hir_statement/loop_lowering.rs` lines 1-1060, 1225-1475 and 2110-2244

Skimmed by search only: `loop_lowering.rs` lines 1060-1225 and 1475-2110. The `discard_unreachable_empty_block` call sites in those ranges (`:1963`, `:2121`) were read.

Context read but not audited: `hir/module.rs` `compact_block_ids`, `hir/hir_side_table.rs` (`function_name_path`, `struct_name_path`, `bind_function_name`), `symbols/path_interner/fork.rs`, `builtins/casts/evidence.rs` `type_id_for_builtin_target`, `builtins/error_type.rs`, `datatypes/environment.rs` `type_id_for_canonical_identity`, `hir/validation/channels.rs` (the builtin `Error` lookup) and `hir/tests/hir_builder_test_support.rs` (the field-map and builtin-`Error` registration used by synthetic fixtures).

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/performance.md`
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, and `Stage 5: HIR and validation` in full

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md` has no `frontend.hir.lowering` row and no earlier Performance coverage of this area. `completed_audits_log.md` and `closed_audits/` have no HIR-lowering report.
- `docs/bug-reports.md` and `docs/roadmap/open-audit-findings.md` have no entry for any candidate below.
- Active plans: no plan in `docs/roadmap/plans/` schedules changes to field resolution, evidence projection, loop block pruning, current-block scans or builtin `Error` resolution in lowering. The `moth-new-syntax` migration does not touch these paths.
- AUD-0057 (Redundancy, same area and baseline) is the sibling run. Overlap is linked, not re-filed.

## Findings

All findings are structural efficiency findings. Impact is **unmeasured**. Each correction removes work and, in most cases, code. None introduces a cache whose acceptance would need measurement under `audit-kinds/performance.md`, except where noted in F04.

### AUD-0058-F01: Field projection resolution scans every registered field in the module

- State: `candidate`
- Kind: `Performance`
- Verification: confirmed (2026-12, independent verifier) - `resolve_field_id_for_type_or_error` (`places.rs:427-460`) scans the whole `fields_by_struct_and_name` map with two path-fork lookups per entry. It serves three projection callers (`:70`, `:139`, `:161`), while the keyed `resolve_field_id_or_error` (`:392-402`) already shows the direct lookup form.

#### Evidence

`resolve_field_id_for_type_or_error` (`hir_expression/places.rs:427-460`) resolves the struct and its side-table path. It then finds the field with `self.fields_by_struct_and_name.iter().find_map(...)` (`:442-450`). For each map entry it compares the owner and calls `path_fork.try_parent(path)` and `path_fork.try_component(path)`.

The map is keyed `(StructId, PathId)`, and a field path is the struct path's child with the field-name component. So the scan recovers, entry by entry, a key it could build directly. The function runs for every field projection: place lowering (`places.rs:70`) and the two value-projection callers (`places.rs:139`, `:161`). The cost is O(projections × module fields). Every projection also pays two path-fork lookups per field of every struct in the module.

#### Counter-explanation tested

- *The field path cannot be built without interning.* The child path for `(struct_path, field_name)` can be looked up without interning through the path fork, or the map can be keyed by `(StructId, StringId)`. Both produce the same `FieldId`.
- *The map is tiny.* The map holds every field of every struct in the module, including generic instantiations. It is not bounded by the projected struct's arity.
- *Iteration order affects the result.* At most one entry can match `(struct_id, parent, component)`, so the result does not depend on `FxHashMap` order. A keyed lookup is equivalent and deterministic.

#### Violated contract or cost

Repeated linear scan of a module-wide map for a keyed fact. Unmeasured.

#### Root owner

`HirBuilder::fields_by_struct_and_name` (`hir_builder.rs`) and its writer in struct registration, with the lookup in `hir_expression/places.rs`.

#### Suggested correction

Non-authorising. Key the field map by `(StructId, StringId)`, or key the lookup by the child path, so resolution is one hash lookup. Remove the `find_map` scan. Update the test helper that inserts into the map (`hir/tests/hir_builder_test_support.rs:280`).

#### Fix scope and preserved invariants

Lowering-local. Preserve the missing-field `InfrastructureFailure` message and the `FieldId` assignment.

#### Required validation

`cargo test` filtered to HIR builder and struct/field cases, plus the integration cases that cover struct field access and generic struct fields.

#### Linked findings

AUD-0057-F06 (struct ID resolution by type, which this function calls first).

### AUD-0058-F02: Selected-evidence projection reverse-scans the function-name map for every function

- State: `candidate`
- Kind: `Performance`
- Verification: confirmed (2026-12, independent verifier) - `metadata.rs:385-387` reverse-scans `functions_by_name` per function. Its only writer (`declarations.rs:505-506`) also calls `bind_function_name`, so `side_table.function_name_path` (already used at `metadata.rs:83`) gives the same answer.

#### Evidence

`project_selected_hir_evidence` (`hir_builder/metadata.rs:356`) loops over `self.module.functions`. For each non-entry function it finds the authored identity with `self.functions_by_name.iter().find_map(|(path, id)| (*id == function.id).then_some(...))` (`:385-387`). That is O(F²) in module function count.

`functions_by_name.insert(name, id)` and `side_table.bind_function_name(id, name)` are always written together (`hir_statement/declarations.rs:505-506`, the only production writer). `side_table.function_name_path(function.id)` (`hir_side_table.rs:1054`) is therefore the same fact as a direct lookup. The same file already uses it in `assign_function_origins` (`metadata.rs:83`).

#### Counter-explanation tested

- *`functions_by_name` holds entries the side table lacks.* Its only production writer binds both. Imported functions live in `imported_functions_by_name`, not in this map.
- *Duplicate ids could make `find_map` order-dependent.* Each `FunctionId` is allocated once, so at most one entry matches. The direct lookup is equivalent.

#### Violated contract or cost

Quadratic reverse search for a fact with a direct owner (one owner per fact). Unmeasured.

#### Root owner

`hir_builder/metadata.rs` `project_selected_hir_evidence`, reading the HIR side table.

#### Suggested correction

Non-authorising. Replace the reverse scan with `self.side_table.function_name_path(function.id).map(AstFunctionIdentity::Authored)`.

#### Fix scope and preserved invariants

One expression. Preserve the entry-function special case and the `identity.is_none_or(...)` pruning semantics.

#### Required validation

Constraint evidence and pruned-region HIR tests (`cargo test` filtered to constraint evidence), plus the integration cases covering static-`if` pruning.

#### Linked findings

None.

### AUD-0058-F03: Loop block pruning rescans all module blocks and reindexes every later block

- State: `candidate`
- Kind: `Performance`
- Verification: confirmed (2026-12, independent verifier) - `discard_unreachable_empty_block` (`control_flow.rs:1132-1162`) scans every block in the module-wide `module.blocks`, does `Vec::remove` and reindexes every later block. It runs from the five cited loop-lowering sites.

#### Evidence

`discard_unreachable_empty_block` (`hir_statement/control_flow.rs:1132-1162`) does three things per discard:

1. `block_has_incoming_terminator_edge` (`:1164-1170`) scans the terminators of every block in `self.module.blocks`, which holds all functions lowered so far, not only the current function.
2. `self.module.blocks.remove(index)` (`:1155`) shifts every later block.
3. A loop re-inserts every later block into `block_index_by_id` (`:1158-1161`).

It is called on every loop: `loop_lowering.rs:334` (folded-true exit), `:521` (a loop over candidate, stall and commit blocks), `:1041` (range step), `:1963` (collection step) and `:2121` (a loop over collection blocks). The cost is O(loops × module blocks), and it grows as later functions are lowered.

The builder already avoids this kind of rescan elsewhere. The `LoopTargets.saw_break` doc comment (`hir_builder.rs:137-142`) says it records breaks "to avoid rescanning every module block at the loop boundary". `module.rs` `compact_block_ids` already renumbers blocks after lowering, so removing an index from the middle of the vector is not needed for id density.

#### Counter-explanation tested

- *Only the current function's blocks can target the block.* That is true, which is why the scan over other functions' blocks is avoidable. Terminators never cross function boundaries.
- *Removal must happen in place to keep validation strict.* Validation rejects ownerless blocks. The requirement is that the block is absent from the final module, not that it is removed by shifting at once. Whether an edge exists could also come from facts the loop lowerer already has (as `saw_break` does for the folded-true exit). Choosing between those options is a design decision for the fix.

#### Violated contract or cost

Repeated whole-module traversal and O(n) vector shift plus reindex per loop. Unmeasured.

#### Root owner

`HirBuilder::discard_unreachable_empty_block` in `hir_statement/control_flow.rs`, with its callers in `loop_lowering.rs`.

#### Suggested correction

Non-authorising. Restrict the incoming-edge check to the current function's blocks, or derive it from break/continue/step facts recorded during lowering. Defer physical removal to one sweep, for example alongside `compact_block_ids`, instead of `Vec::remove` plus reindexing for each block.

#### Fix scope and preserved invariants

Loop lowering and module finalisation. Keep the rejection of ownerless blocks, `discard_block_call_operand_sites`, deterministic block order and the final `compact_block_ids` contract.

#### Required validation

Loop HIR tests and HIR validation tests (`cargo test` filtered to loop lowering and HIR validation), plus integration cases for range, collection, folded-true and `break`/`continue` loops. A benchmark comparison is optional, because this removes work.

#### Linked findings

Incidental lead in the final report: block removal does not update `local_index_by_id` positions for locals in later blocks. That is latent and unverified.

### AUD-0058-F04: The current-block-need scan re-walks subtrees an ancestor scan already cleared

- State: `candidate`
- Kind: `Performance`
- Verification: confirmed (2026-12, independent verifier) - the full-subtree scan (`hir_expression.rs:864-878`) runs again at each descent through the four cited callers. The only mutable input, `active_catch_handler`, is installed only through `lower_value_block_catch` (`hir_expression.rs:988` to `catch.rs:53`), and `ValueBlock` nodes already answer `true`, so a cleared parent implies cleared descendants.

#### Evidence

`expression_needs_current_block_lowering` (`hir_expression.rs:864-878`) walks an entire expression subtree with a heap-allocated stack. It is invoked again as lowering descends:

- `lower_child_expression_for_parent` (`:851`), for each child of a parent expression
- `lower_operand_sequence` (`hir_expression/calls.rs:486`), for each call operand
- the iterative operator walk (`hir_expression/expression_walk.rs:198`), for each operator child
- match guards: once in `control_flow.rs:349` to choose the strategy, then again per guard at `:535`

For an expression of size n and depth d this is O(n·d). The answer depends only on the subtree and on `active_catch_handler` (`:880-912`). The handler changes only when lowering a `ValueBlock` catch, and `ValueBlock` nodes already answer `true`. So once a parent subtree scan returns `false`, every descendant scan in the same lowering must also return `false`.

The authors already removed one instance of this: `expression_walk.rs` caches `logical_not_needs_current_block` (`:69`, `:197-220`) so the `not` child is not rescanned.

#### Counter-explanation tested

- *State changes between parent and child scans.* Only `active_catch_handler` is read, and it is installed only inside `ValueBlock` catch lowering, which the scan already treats as needing the current block.
- *Scans are cheap because they stop early.* They stop early only on `true`. The redundant case is the `false` answer, which visits the whole subtree each time.

#### Violated contract or cost

Repeated subtree traversal and a stack allocation per scan for a derived fact. Unmeasured.

#### Root owner

`HirBuilder::expression_needs_current_block_lowering` in `hir_expression.rs` and its four callers.

#### Suggested correction

Non-authorising. Pass the parent's "already known false" result down so the scan is skipped below it, generalising the existing `logical_not_needs_current_block` handling. Then remove that special case. Avoid a builder-wide memo table unless measurement justifies it, because that would add structure (`audit-kinds/performance.md` acceptance thresholds).

#### Fix scope and preserved invariants

Expression and operand lowering. Preserve prelude ordering, the fallible-continuation boundaries and catch-handler behaviour.

#### Required validation

HIR expression lowering tests, fallible/catch tests and the integration cases covering nested calls, short-circuit operators, match guards and value blocks.

#### Linked findings

None.

### AUD-0058-F05: The builtin `Error` TypeId is re-resolved through path interning on every checked operation

- State: `candidate`
- Kind: `Performance`
- Verification: confirmed (2026-12, independent verifier) - `builtin_error_type_id` (`hir_expression.rs:1461-1472`) and `maybe_builtin_error_type_id` (`numeric.rs:522-529`) rebuild the builtin `Error` path through `type_id_for_builtin_target` on every call (seven sites), while `metadata.rs:172-176` resolves the same fact through the canonical identity. The report's own caveat about synthetic environments still applies to the fix shape.

#### Evidence

`builtin_error_type_id` (`hir_expression.rs:1461-1472`) and `maybe_builtin_error_type_id` (`hir_expression/numeric.rs:522-529`) each call `type_id_for_builtin_target(BuiltinCastTarget::Error, ...)`. That builds the builtin `Error` path through the string table and path fork and then does type-environment lookups. The answer is module-invariant.

It runs on numeric failure routing, often more than once per checked numeric, cast or float operation:

- `active_handler_accepts_builtin_failure` (`numeric.rs:340-345`)
- `numeric_failure_is_recoverable` (`numeric.rs:501-514`)
- the recoverable emitters (`numeric.rs:160`, `:204`, `:278`, `:328`)
- `hir_expression.rs:1136`

The same builder already resolves the same fact by canonical identity once per pass: `metadata.rs:172-176` uses `type_environment.type_id_for_canonical_identity(&CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error))`. HIR validation uses the canonical route too (`validation/channels.rs:54`).

#### Counter-explanation tested

- *Synthetic test environments register `Error` only by path, so the canonical route could differ.* This is plausible and not verified. `maybe_builtin_error_type_id`'s doc comment says custom-error and synthetic environments may lack builtin `Error`, and `hir/tests/hir_builder_test_support.rs:135-163` registers it for fixtures. A fix must confirm that both routes agree, or resolve once through the existing path route. This counter-explanation affects the shape of the fix, not whether the repeated work exists.
- *The value can change during lowering.* The type environment is not extended with a new builtin `Error` during module lowering.

#### Violated contract or cost

Repeated interning-backed resolution of a module-invariant fact, through a route parallel to the canonical one the builder already uses. Unmeasured.

#### Root owner

`HirBuilder` numeric and fallible lowering (`hir_expression.rs`, `hir_expression/numeric.rs`).

#### Suggested correction

Non-authorising. Resolve builtin `Error` once when the builder is set up, as an `Option<TypeId>`, preferably through the canonical identity route. Have both helpers read it, keeping the "absent is not an error" behaviour of `maybe_builtin_error_type_id`.

#### Fix scope and preserved invariants

Lowering-local. Preserve trap-versus-recover selection for custom-error and synthetic environments, and the missing-`Error` `InfrastructureFailure` on recoverable emission.

#### Required validation

Numeric, cast and fallible HIR tests, native channel validation tests, and integration cases for checked arithmetic with builtin and custom error contracts.

#### Linked findings

None.

## Checked and clean

- **Imported-function setup in `build_hir_module`** (`hir_builder.rs:764-822` and `install_ordered_call_inputs`) passes over `imported_functions_by_name` several times. Each pass builds a different output (signatures, fallible-result indexes, call inputs), and each is linear. Not demonstrably unnecessary.
- **`lower_const_store_expression`** lowers a constant again at each reference. The rows carry the region and span of each reference, so sharing them would change the facts. Existing counters already instrument it.
- **`ValueBlockTarget` and `LoopTargets` clones** are small `Copy`/POD values.
- **`SkippedSourceWalkScratch`** (`constraint_evidence.rs`) already reuses its buffers across walks.
- **`CallOperandSites`** uses an inline small-vector, and block discard updates it in place.
- **`expression_rewrite.rs`** shares unchanged rows instead of copying, and it is called only from match captures.
- **`catch_protected_calls`** lookups use binary search over an ordered ledger.
- **The operator walk** (`expression_walk.rs`) is iterative with an explicit frame stack, so deep operator chains do not recurse.
- **The dense expression store** (`make_expression`, `replace_expression_metadata`) appends immutable rows and does not clone subtrees.

## Limitations

- No benchmarks, profiles or timer runs. Every finding is unmeasured, and none claims a speedup. A later fix that adds structure (in particular any memoisation for F04) needs measured evidence under the performance kind's acceptance thresholds.
- `loop_lowering.rs` lines 1060-1225 and 1475-2110 were skimmed by search, not read line by line. This is the reason coverage is `partial`. Range step emission and the collection runtime pipeline may hold avoidable work that was not evaluated.
- `hir_expression/templates/**` is excluded by assignment, because the syntax migration rewrites it. HIR validation, constraint verification, the private failure lane and borrow/region analysis are excluded and were read only as context.
- No builds or tests. Claims about callers and writers rest on reading the code and on whole-repository search.

## Verification

- Date: 2026-12-03, independent verifier, at the current tree (production code unchanged from `4d054da6`).
- Re-checked: every cited location for F01-F05 in `hir_expression.rs`, `hir_expression/{places,types,numeric,calls,expression_walk}.rs`, `fallible/catch.rs`, `hir_builder.rs`, `hir_builder/metadata.rs`, `hir_statement/{control_flow,declarations,loop_lowering}.rs` and `builtins/casts/evidence.rs`. Map writers and `with_active_catch_handler` installers were enumerated by search.
- Result: 5 confirmed, 0 corrected, 0 rejected. Every finding remains an unmeasured structural efficiency finding.
- Limitation: static verification only. No benchmarks, profiles, builds or tests were run.
