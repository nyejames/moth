# AUD-0033: Wasm HIR-to-LIR redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `backends.wasm.hir_to_lir` - HIR to Wasm LIR lowering under `src/backends/wasm/hir_to_lir/**`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Reachability claims rest on reading the HTML builder validation order and the Wasm feature validator, not on executed probes.`

## What was inspected

Audited in full:

- `src/backends/wasm/hir_to_lir/mod.rs`
- `src/backends/wasm/hir_to_lir/module.rs`
- `src/backends/wasm/hir_to_lir/context.rs`
- `src/backends/wasm/hir_to_lir/function.rs`
- `src/backends/wasm/hir_to_lir/imports.rs`
- `src/backends/wasm/hir_to_lir/exports.rs`
- `src/backends/wasm/hir_to_lir/static_data.rs`
- `src/backends/wasm/hir_to_lir/ownership.rs`
- `src/backends/wasm/hir_to_lir/expr.rs`
- `src/backends/wasm/hir_to_lir/stmt.rs` (except the numeric-proof query, see Limitations)
- `src/backends/wasm/hir_to_lir/terminator.rs`

Context read but not audited:

- `src/backends/wasm/backend.rs` (entry and request validation), `src/backends/wasm/support.rs`, `src/backends/wasm/lir/instructions.rs` (`WasmIntegerOperationKind::carrier`, `WasmFastStoreConversion`, private `float_carrier`, `Copy`/`Move`), `src/backends/wasm/emit/instructions.rs:74` (Copy/Move emission), `src/backends/wasm/runtime/imports.rs` (`WasmHostFunction`).
- `src/backends/backend_feature_validation.rs` around the unsupported-shape search (lines 1330-1400), `src/backends/external_package_validation.rs:39-77`, `src/compiler_frontend/external_packages/definitions.rs:63-86`, `src/projects/html_project/html_project_builder.rs:570-650`, `src/projects/html_project/wasm/request.rs:47`.
- `src/compiler_frontend/hir/validation/blocks.rs:740-806` (Jump validation), `src/compiler_frontend/hir/module.rs:488-492` (`HirModule::block`), `src/compiler_frontend/hir/hir_datatypes.rs:53-114`.
- Caller evidence in `src/backends/wasm/tests/lowering/lowering_tests.rs` (jump-cycle test near line 333, unsupported host-function test near line 3460) and `numeric_proof_tests.rs`.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`.
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Target-contract validation`, `Backend-facing compiler handoff` (with `Numeric scalar storage and carriers`).
- `docs/docs/progress/@entry.moth` Wasm rows (numeric, assertions, Never, ownership projection at line 414-416, runtime memory).

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no prior row for this area. `analysis.numeric_proofs` (AUD-0022..0025) covered the proof query in `hir_to_lir/stmt.rs`.
- `docs/roadmap/open-audit-findings.md`, `docs/roadmap/completed_audits_log.md`: AUD-0020-F01 gated payload-free variant values on HTML-Wasm (relevant to F01). AUD-0003 covered assertion messages end to end.
- `docs/bug-reports.md`: no Wasm lowering entries.
- `docs/roadmap/plans/html_project_backend_wasm_final_implementation_plan.md` (status `queued`). Its Phase 6 replaces flat `WasmLirBlock`/`Jump`/`Branch` LIR with structured LIR, Phase 7 consolidates `StringFromI64` formatting and removes helper-export booleans, and Phase 10 removes `WasmFunctionEmissionPolicy::AllFunctions` and dispatcher paths. Findings below avoid those planned removals. Where a finding's code would move during Phase 6, the duplication is independent of the flat block shape and would survive the move.

## Findings

### AUD-0033-F01: Payload-free variant lowering is dead after the Wasm shape gate

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `validate_wasm_unsupported_shapes` records every reachable `VariantConstruct` (`backend_feature_validation.rs:1366-1377`) and the only exempt assertion carriers never reach `lower_expression`, so the I64 tag arm at `expr.rs:144-158` has no validated caller.

#### Evidence

- `src/backends/wasm/hir_to_lir/expr.rs:131-160` lowers a field-less `HirExpressionKind::VariantConstruct` to an `I64` temp holding the variant index. Only the payload-bearing case is marked unreachable (`expr.rs:136-143`).
- `src/backends/backend_feature_validation.rs:1366-1377` records every reachable `VariantConstruct`, `PayloadFreeVariantValues` for empty fields and `VariantPayloadValues` otherwise. Its own comment states the I64 tag cannot lower because `lower_type_to_abi` gives choice and option types a `Handle` carrier (`src/backends/wasm/hir_to_lir/context.rs:220`, `src/compiler_frontend/hir/hir_datatypes.rs:64-69`).
- The only exempt carriers are the default and folded assertion messages (`backend_feature_validation.rs:1322-1345`). `terminator.rs:105-134` destructures that `VariantConstruct` and lowers only its payload field. `terminator.rs:99-104` lowers the default message without touching the carrier. Neither path calls `lower_expression` on the carrier.
- AUD-0020-F01's resolution in `completed_audits_log.md` records that this gate was added to stop such constructions crashing Wasm lowering.

#### Counter-explanation tested

The arm could serve direct unvalidated lowering tests or an AllFunctions lowering of an unreachable function. No lowering test asserts an `I64` variant tag (no `VariantConstruct` result is inspected in `src/backends/wasm/tests/lowering/`), and an unreachable function's I64 tag written into a `Handle` local would still produce an inconsistent carrier, so the arm supports no observable contract. The other rejected shapes in the same match (`expr.rs:299-306`) already use `compiler_bug!`.

#### Violated contract or cost

Obsolete path left after its owner moved: the validator owns this rejection, yet lowering keeps a superficially live construction whose output contradicts the declared carrier. A maintainer reading `lower_expression` sees variant values as supported on Wasm. AGENTS.md: remove code made obsolete by a change.

#### Root owner

`src/backends/wasm/hir_to_lir/expr.rs` (`lower_expression`).

#### Suggested correction

Delete the I64 tag construction and fold `VariantConstruct` into the existing grouped unreachable arm with a comment naming `PayloadFreeVariantValues` and `VariantPayloadValues`. Phase 7 choice lowering will add the real representation from validated layouts.

#### Fix scope and preserved invariants

Preserve the folded/default assertion lowering in `terminator.rs` and the validator's diagnostics. No user-visible behaviour changes.

#### Required validation

Wasm lowering unit tests, the HTML-Wasm assertion fixtures and the AUD-0020 variant rejection fixtures.

#### Linked findings

None.

### AUD-0033-F02: Jump-argument transfer re-validates HIR jump-edge invariants

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `validate_terminator` (`hir/validation/blocks.rs:748-806`) enforces target existence, destination-in-target-block, no duplicates and equal types, and `validate_hir_module` runs unconditionally at the end of HIR construction.

#### Evidence

`src/backends/wasm/hir_to_lir/terminator.rs:160-252` (`lower_jump_argument_transfer`):

- scans `hir_module.blocks` for the target block (`166-176`) only to check that each destination is declared there (`186-195`);
- rejects duplicate destinations (`196-201`);
- reads both carriers back from `local_type_by_id` and rejects unequal ABI types (`223-249`).

`src/compiler_frontend/hir/validation/blocks.rs:748-806` already enforces, for every Jump: target exists and shares the function CFG, `require_local_in_block(destination, target)`, no duplicate destinations, and equal source and destination `TypeId`s. `lower_type_to_abi` (`context.rs:193-222`) is a pure function of `TypeId`, so equal types imply equal carriers.

#### Counter-explanation tested

1. Unvalidated hand-built test modules: the only jump-argument lowering test (`lowering_tests.rs:333-450`, parallel cycle) builds valid HIR and asserts the copy sequence, not these errors. No test matches the three messages.
2. Selected lowering could omit the target block: the target local still resolves through `local_map` (kept) and a missing block is caught by `resolve_block_id` (kept).
3. Defensive cheapness: the checks are not free in structure. They require a linear block scan per jump and three `InfrastructureFailure` lanes for states the validated handoff makes impossible, which AGENTS.md routes to `compiler_bug!` if kept at all.

#### Violated contract or cost

AGENTS.md: backends consume validated artefacts and do not reconsider owned facts. Two owners of the jump-edge contract can drift (for example if HIR validation later allows a destination declared in a dominating block).

#### Root owner

HIR validation owns the rule. The duplicate lives in `src/backends/wasm/hir_to_lir/terminator.rs`.

#### Suggested correction

Delete the target-block scan, the declared-destination and duplicate-destination checks and the ABI-equality comparison. Keep source/destination `local_map` resolution, the carrier needed for snapshot temps (read from the destination local) and the parallel-copy algorithm.

#### Fix scope and preserved invariants

Preserve the cycle-safe snapshot ordering and the exact Copy sequence asserted by the parallel jump test. Production HIR is validated before HTML-Wasm lowering.

#### Required validation

`wasm_parallel_jump_cycle_uses_explicit_destinations` and the HTML-Wasm control-flow integration cases.

#### Linked findings

AUD-0033-F08 (the target-block scan is one of three block lookups).

### AUD-0033-F03: External host-call lowering is an always-failing stub path

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed with correction - two unit tests (not one) observe the failure (`lowering_tests.rs:2913` and `:3427`); `ExternalWasmLowering::HostFunction` is never constructed, `WasmHostFunction` has only `AssertionFailed`, and the HTML builder is the sole Wasm lowering path after `validate_hir_external_package_support`.

#### Evidence

- `src/backends/wasm/hir_to_lir/imports.rs:72-87` `resolve_host_function_id` returns `Result<WasmHostFunction, _>` but every path returns `Err("Wasm backend does not yet support host function ...")`.
- Its callers are therefore fail-only: the pre-scan in `register_required_host_imports` (`imports.rs:28-37`) and `resolve_host_call_import` (`imports.rs:54-70`), reached from `lower_call_callee`'s `CallTarget::External` arm (`stmt.rs:233-237`).
- `WasmHostFunction` has a single variant, `AssertionFailed` (`src/backends/wasm/runtime/imports.rs:4-6`), so there is no external mapping to return.
- `validate_hir_external_package_support` (`src/backends/external_package_validation.rs:39-77`) rejects any reachable external call without `lowerings.wasm`. `ExternalWasmLowering` (`src/compiler_frontend/external_packages/definitions.rs:82-86`, marked placeholder) is never constructed outside its definition. The HTML builder runs this validation for the module and every linked module before lowering (`html_project_builder.rs:576-601`, `627-645`), and production uses `Selected` lowering of reachable blocks only (`src/projects/html_project/wasm/request.rs:47`).
- The only observers are two unvalidated unit tests that assert the failure: `rejects_unsupported_host_call_with_diagnostic` (`lowering_tests.rs:2913-2969`) and `io_console_functions_are_unsupported_in_wasm` (`lowering_tests.rs:3427-3500`).

#### Counter-explanation tested

The stub could be a deliberate seam for upcoming Wasm host imports. The queued plan routes foreign calls through Phase 8 cross-target glue and import plans, not through name-keyed `ExternalWasmLowering` lookup here, and AGENTS.md rejects speculative extension points. The pre-scan's comment also claims deterministic import planning for external calls that can never be planned.

#### Violated contract or cost

A function shaped as a mapping that cannot succeed, two callers carrying `?` plumbing for it, and a target-capability rejection that is owned by external-package validation restated as a backend `InfrastructureFailure`. A reader must trace three files to learn that external calls never lower.

#### Root owner

`src/backends/wasm/hir_to_lir/imports.rs` and the `External` arm of `lower_call_callee` in `stmt.rs`.

#### Suggested correction

Delete `resolve_host_function_id`, `resolve_host_call_import` and the External branch of the pre-scan. Make the `CallTarget::External` arm in `lower_call_callee` a grouped unreachable arm naming `validate_hir_external_package_support`. Move the unit test's intent to the validation owner (or delete it if an integration case already pins the `MOTH-RULE` rejection).

#### Fix scope and preserved invariants

Keep `ensure_host_import` and the `AssertionFailed` import. Preserve the user-facing external-function rejection diagnostic.

#### Required validation

External-package validation tests and HTML-Wasm cases that call a foreign function (target rejection), plus Wasm lowering unit tests.

#### Linked findings

None.

#### Resolution 2026-12-03

Removed the unused Wasm lowering slot and its registration fields. The normal Wasm project validator still produces MOTH-RULE-0058 for reachable external calls. Direct LIR lowering still rejects unsupported imports through its typed internal lane, and the compiler-owned assertion import remains available.

### AUD-0033-F04: Result-local resolution and carrier checks are repeated across statement lowering

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the six inline destination-resolve-and-carrier-check copies and the operand carrier checks are present at the cited lines with the same failure lane.

#### Evidence

`integer_operation_destination` (`src/backends/wasm/hir_to_lir/stmt.rs:281-299`) resolves a HIR result local through `local_map` and verifies its carrier. Despite its name nothing in it is integer-specific. The same two steps are re-inlined with per-site messages in:

- `lower_validate_float` `stmt.rs:525-534`
- `lower_format_float` `stmt.rs:600-609`
- `lower_checked_float_operation` `stmt.rs:704-721`
- `resolve_range_candidate_destinations` `stmt.rs:927-946` (twice)
- `lower_fast_store_conversion` `stmt.rs:985-995`

The lowered-operand variant ("the lowered value's local has carrier X") is likewise re-inlined at `expr.rs:494-498`, `stmt.rs:539-543`, `613-617`, `807-817`, `891-901`. All read the public `local_type_by_id` field directly.

#### Counter-explanation tested

Distinct messages could be the point. Every message names only the operation and the expected carrier, both of which a shared helper can take as arguments. The failure lane and behaviour are identical at every site.

#### Violated contract or cost

Seven copies of one internal-consistency rule. Changing the rule (for example moving it to `compiler_bug!` or reading carriers from `lir_function.locals`, see F06) means coordinated edits across files. The integer-only name hides that float paths should share it.

#### Root owner

`src/backends/wasm/hir_to_lir/stmt.rs`, with the carrier lookup belonging on `WasmFunctionLoweringContext` (`context.rs`).

#### Suggested correction

Consolidate locally: rename the helper to a generic result-destination resolver taking an operation label, add a context method returning a local's carrier, and use both at every site above.

#### Fix scope and preserved invariants

Preserve check order relative to operand lowering (destinations are resolved before operands in the float and fast-store paths) and keep failures in the same lane.

#### Required validation

Wasm lowering and numeric-proof unit tests, HTML-Wasm numeric fixtures.

#### Linked findings

AUD-0033-F05, AUD-0033-F06.

### AUD-0033-F05: Binary-float precision-to-carrier mapping is restated per call site

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the three Binary16 `compiler_bug!` carrier matches, the two total matches, the two tuple patterns in `expr.rs` and the private `float_carrier` in `lir/instructions.rs:75-84` all restate the `lower_type_to_abi` table.

#### Evidence

`lower_type_to_abi` owns the scalar-to-carrier fact (`context.rs:202-213`: F16/F32 to F32, F64 to F64). Lowering restates it by precision in:

- `stmt.rs:516-523` (validate float), `stmt.rs:709-716` (checked float), `stmt.rs:880-887` (float range candidate), each with an unreachable `Binary16` `compiler_bug!` arm;
- `stmt.rs:595-598` (format float) and `expr.rs:473-475` (NumericToString), which map Binary16 to F32;
- `expr.rs:378-385` and `expr.rs:414-422` as precision/carrier tuple patterns.

`lir/instructions.rs:75-84` has a private `float_carrier` with the same table. In the same file, `lower_integer_range_candidate` derives carriers directly from `lower_type_to_abi` (`stmt.rs:801-802`) after computing the domain `TypeId`, which every float site above also has (`expected_type`, `source_type`).

#### Counter-explanation tested

Native-only sites may want the unreachable Binary16 arm as an assertion. `support::native_binary_float_precision` already excluded Binary16 before each of those matches, and a total mapping (Binary16 and Binary32 to F32) is correct for every site, as the format path shows.

#### Violated contract or cost

Five lowering copies of a carrier table owned elsewhere, with three unreachable bug arms. A carrier change (the queued plan's Phase 7 scalar ABI work) must find every copy.

#### Root owner

`lower_type_to_abi` in `src/backends/wasm/hir_to_lir/context.rs`.

#### Suggested correction

Derive each float carrier from `lower_type_to_abi(domain type)` as the integer range candidate does, or share one total precision-to-carrier function with the LIR owner. Delete the local matches and their Binary16 bug arms.

#### Fix scope and preserved invariants

Preserve F16's F32 carrier and binary16 precision on formatting, and F16 rejection by the native-precision gate.

#### Required validation

HTML-Wasm float formatting, validation, range and cast fixtures; Wasm lowering unit tests.

#### Linked findings

AUD-0033-F04.

### AUD-0033-F06: Function lowering context keeps parallel copies of block and local facts

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `alloc_block` inserts the same push index into `block_map` and `block_index_by_id`, `alloc_local` mirrors `lir_function.locals` in `local_type_by_id`/`next_local_id`, and no other code in the area pushes to those vectors.

#### Evidence

`src/backends/wasm/hir_to_lir/context.rs:92-101` and `157-178`:

- `block_map: BlockId -> WasmLirBlockId` and `block_index_by_id: BlockId -> usize` are inserted together in `alloc_block` with `WasmLirBlockId(len)` and `len`. They hold the same number under the same key.
- `local_type_by_id` and `next_local_id` mirror `lir_function.locals`: `alloc_local` (`133-151`) sets the id to the push index and records the same `ty` in both. No other code pushes to `lir_function.locals` or `blocks` in this area.

#### Counter-explanation tested

The maps may anticipate non-dense ids. No current path assigns ids other than the push index, and HIR block ids are already mapped through `block_map`. Speculative indirection is not a current requirement.

#### Violated contract or cost

AGENTS.md: derive cheap secondary values rather than maintaining parallel state. Three extra maps and a counter must be kept in step by one allocator. Every carrier check (F04) reaches into the mirror instead of the LIR record it describes.

#### Root owner

`WasmFunctionLoweringContext` in `context.rs`.

#### Suggested correction

Keep `block_map` and index `lir_function.blocks` by `WasmLirBlockId.0`. Derive local ids and carriers from `lir_function.locals`. Expose one carrier accessor.

#### Fix scope and preserved invariants

Preserve deterministic id assignment and the LIR shape. Phase 6 structured LIR may replace the block half; the local half survives it.

#### Required validation

Wasm lowering and emit unit tests.

#### Linked findings

AUD-0033-F04.

### AUD-0033-F07: The expression move hint has no consumer

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `prefer_move` is set true only for `Load`, read only by `lower_assignment`, and emission handles `Copy` and `Move` identically (`emit/instructions.rs:74`); no other LIR consumer matches `Move`.

#### Evidence

- `ExprLoweringOutput::prefer_move` (`expr.rs:27-35`) is set `true` only for `HirExpressionKind::Load` (`expr.rs:206-212`) and spelled `prefer_move: false` at every other return (more than twenty literals in `expr.rs`).
- Its sole reader, `lower_assignment` (`stmt.rs:1054-1064`), chooses `WasmLirStmt::Move` over `Copy`.
- Emission treats both identically (`src/backends/wasm/emit/instructions.rs:74`). No lowering test asserts `Move`. The only `Move` construction in tests is a hand-built emit test.

#### Counter-explanation tested

The field documents ownership intent for future ownership-aware lowering. The compiler design makes `ValidatedMemoryPlan` the sole authority for ownership transitions, so a later lowerer would not derive moves from the HIR `Load`/`Copy` expression kind. The progress matrix (line 414-416) acknowledges `DropIfOwned` as migration debt but names no Move/Copy contract.

#### Violated contract or cost

Unconsumed scaffolding that turns every expression result into a two-field struct and duplicates HIR's own `Load`/`Copy` distinction in LIR.

#### Root owner

`src/backends/wasm/hir_to_lir/expr.rs`. The LIR `Move` variant belongs to the `backends.wasm.lir_emission` area.

#### Suggested correction

Delete `prefer_move`, return the value local directly and lower assignment as a plain copy. Coordinate removal of LIR `Move` with its owner.

#### Fix scope and preserved invariants

Byte-identical Wasm output. Leave `insert_advisory_drops` alone (tracked migration debt).

#### Required validation

Wasm lowering and emit unit tests, HTML-Wasm lane.

#### Linked findings

None.

#### Resolution 2026-12-03

Expression lowering returns its local ID. Local transfers use the same LIR operation and emit the same instructions. The folded fixed-to-growable collection cast still returns the existing handle after explicit HIR shape and target validation. Independent review and 72 Wasm Rust tests passed. Five HTML-Wasm CLI cases passed and three release output directories matched the pre-change baseline byte for byte.

### AUD-0033-F08: HIR block and local-type lookups are reimplemented and repeated

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - block lookup by linear scan exists three times (`function.rs:243-260`, `exports.rs:85-94`, `terminator.rs:166-176`) and `collect_local_type_map` runs twice per function (`function.rs:66-70` and `:127`).

#### Evidence

- Linear block-by-id scans: `function.rs:243-260` (`block_by_id_or_error`, which documents why it does not use `HirModule::block`), `exports.rs:85-94` and `terminator.rs:166-176`. The two later copies neither use the helper nor carry its rationale.
- `collect_local_type_map` (`function.rs:205-220`) runs twice per function over identical inputs: inside `lower_function_signature` (`function.rs:127`) and again at `function.rs:66-70`. Each run repeats the block scan per block.
- Parameter types are resolved two ways: from all reachable blocks in `function.rs` and by scanning the entry block's locals in `exports.rs:120-130`.

#### Counter-explanation tested

Export synthesis runs after function lowering and has no per-function context. It still holds the same `WasmLirLoweringContext` that `block_by_id_or_error` takes.

#### Violated contract or cost

Three implementations of one lookup with divergent error text and rationale, and demonstrably repeated work. No speedup is claimed.

#### Root owner

`src/backends/wasm/hir_to_lir/function.rs`.

#### Suggested correction

Consolidate locally: one module-level block resolver used by export synthesis (the terminator copy disappears with F02); compute the local type map once and pass it to signature lowering.

#### Fix scope and preserved invariants

Keep exact-id resolution for non-compacted test modules as documented.

#### Required validation

Wasm lowering unit tests, including export-wrapper F16 tests.

#### Linked findings

AUD-0033-F02.

### AUD-0033-F09: The empty String collection capability predicate is restated in lowering

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - the predicate is duplicated as described, but `support.rs` is scoped to numeric capability predicates, so the fix either widens that module's stated scope or uses another shared owner.

#### Evidence

`expr.rs:229-246` and `is_empty_string_collection` (`expr.rs:1014-1038`) decide whether a collection literal lowers or hits `compiler_bug!`. `backend_feature_validation.rs:1385-1394` computes the same predicate inline to decide `NonEmptyCollections`. `src/backends/wasm/support.rs:1-11` exists to give HTML-Wasm numeric capability predicates one owner shared by validation and lowering, and states the drift risk. Its header scopes it to numeric predicates, so hosting this collection predicate widens that scope.

#### Counter-explanation tested

The two-line predicate may be clearer locally. If validation is widened without lowering, user input panics in `compiler_bug!`, which is the exact failure `support.rs` was created to prevent.

#### Violated contract or cost

Second owner of a validation/lowering capability rule.

#### Root owner

`src/backends/wasm/support.rs`.

#### Suggested correction

Move the predicate into `support.rs` and call it from both sides.

#### Fix scope and preserved invariants

Preserve `NonEmptyCollections` diagnostics and `VecNew` lowering for empty `{String}` literals.

#### Required validation

HTML-Wasm collection rejection fixtures and runtime-fragment cases.

#### Linked findings

None.

## Checked and clean

- `mod.rs` and `module.rs` orchestration: one context, one function-id pre-pass, deterministic sorted function order. The repeated emission-policy match (`module.rs:50-55` and `79-94`) and the AllFunctions clone path are left to plan Phase 10, which deletes `AllFunctions`.
- `static_data.rs`: one interning owner keyed by bytes, used by literal, structural-string and concat lowering.
- `lower_call_callee` (`stmt.rs:198-239`): already the single target-to-callee owner for calls and NeverCall. Argument lowering loops in Call, NeverCall and Return are short and clearer inline.
- Checked and fast integer lowering share `lower_integer_operands`, `integer_operation_destination` and `allocate_power_scratch`. Their remaining differences (check mode, alias temp, product scratch) are deliberate semantic splits.
- Float operation, validation, formatting and range lowering are separate HIR statements with distinct LIR contracts. Only the carrier plumbing is duplicated (F04, F05).
- Integer-to-string formatter selection (`expr.rs:506-516` and `951-960`) is duplicated, but the plan's Phase 7 explicitly owns consolidating `StringFromI64`/`StringFromU64` into semantic numeric formatting, so it is not filed.
- `insert_advisory_drops` (`ownership.rs`): direct `DropIfOwned` projection is acknowledged migration debt in the progress matrix.
- Export wrappers' F16 canonicalisation is the only F16 boundary rounding on export and is not duplicated elsewhere in the area.
- `lower_type_to_abi` is the single HIR-type-to-carrier owner. Every type-driven site calls it.

## Limitations

- The numeric-proof query in `lower_checked_integer_operation` (`stmt.rs:338-351`) was excluded as covered by AUD-0022.
- `HirExpressionKind::RouteConstruct` handling (`expr.rs:161-164`) is Wire/Route-only and excluded by the sweep's syntax-migration rule.
- Flat-block shape (`alloc_block` placeholder terminators, `Jump`/`Branch`) and `collect_reachable_blocks` local discovery are planned Phase 6/10 removals and were not judged as redundancy.
- No builds, tests or probes ran. Dead-path claims (F01, F03) rest on validator and builder ordering read at this revision.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited location in `hir_to_lir/{expr,stmt,terminator,imports,context,function,exports}.rs`, `lir/instructions.rs`, `emit/instructions.rs`, `support.rs`, `backend_feature_validation.rs`, `external_package_validation.rs`, `external_packages/definitions.rs`, `hir/validation/blocks.rs` and `hir_builder.rs`; grepped `src` for `prefer_move`, `WasmLirStmt::Move`, `ExternalWasmLowering`, `validate_hir_external_package_support` and the Wasm lowering entry points; checked the queued Wasm plan, bug reports and open findings.
- Result: 7 confirmed (F01, F02, F04, F05, F06, F07, F08), 2 confirmed with correction (F03: observing tests; F09: `support.rs` scope), 0 rejected.
- Limitation: static verification only. No builds, tests or Wasm emission were run.
