# AUD-0059: HIR validation and constraint facts redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.hir.validation_constraints` - HIR structural validation (`hir/validation.rs`, `hir/validation/**` except `channels.rs`), constraint facts (`hir/constraint_facts/**`) and constraint verification (`hir/constraint_verification.rs`)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Claims of equivalence are from reading code and callers, not from executing tests. `hir/validation/channels.rs` was excluded (Channels V1 work is moving) and was read only where an in-scope file calls into it.

## What was inspected

Audited in full:

- `src/compiler_frontend/hir/validation.rs` (validator state and pass order).
- `src/compiler_frontend/hir/validation/{support,definitions,functions,structure,dominance,blocks,expressions,call_operands}.rs`.
- `src/compiler_frontend/hir/constraint_facts/{mod,proof,analysis}.rs`, including the inline `proof.rs` test module as caller evidence.
- `src/compiler_frontend/hir/constraint_verification.rs`, including its inline test module as caller evidence.

Context read but not audited:

- `hir/statements.rs` (`HirStatementKind`, `for_each_statement_result`, `has_implicit_failure`), `hir/numeric.rs` (`NumericFailureMode::range_guard`), `hir/utils.rs` (terminator target helpers), `hir/module.rs` public helpers, `hir/hir_builder.rs` (`CatchProtectedCall`), `hir/failure_facts.rs` (`HirFastUseWitness`), `hir/hir_side_table.rs` (`call_operand_error`), `hir/hir_builder/metadata.rs` (fast-use ledger sort), `hir/validation/channels.rs` helpers `local_call_target`, `builtin_error_type`, `map_builtin_op`.
- Callers: `module_compilation/generated/constraint_convergence.rs` (phase B consumer of `analyze_function`, `function_call_targets`, `ConstraintSummaryBits`), `analysis/borrow_checker/metadata.rs:1622` and `analysis/borrow_checker/return_alias/index.rs:1002` (existing `for_each_statement_result` consumers, caller evidence only).
- Tests as caller evidence: `hir/tests/constraint_facts_tests.rs`, `hir/tests/hir_validation_tests.rs` (message pin at line 2442).

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`.
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`.
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Frontend stages > Stage 5: HIR and validation` (all subsections, including `HIR validation`, `Result channels`, `Never functions and terminating calls`, `Numeric ownership`) and the constraint-guarantee paragraphs of `Public semantic interfaces`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. `contract.constraints.selected_evidence` (Correctness, AUD-0021, `stale`) overlaps the constraint files. AUD-0021 reported no findings. Its spanless-fold parity lead is tracked in `docs/bug-reports.md`. None of the findings below re-files that root cause.
- `docs/roadmap/completed_audits_log.md`, closed AUD-0021 report: read.
- `docs/roadmap/open-audit-findings.md`: AUD-0057 (`frontend.hir.lowering`, Redundancy) explicitly excludes validation and constraints. No overlapping open finding.
- `docs/bug-reports.md`: no entry for any root cause below.
- `docs/roadmap/plans/official-foreign-binding-trust-and-constraints-foundation-plan.md` (queued, not started) names `constraint_verification.rs` as the owner of external leaves. F03 is compatible with it and would simplify that work.

## Findings

### AUD-0059-F01: Statement result destinations are re-enumerated by hand in four places beside `for_each_statement_result`

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `for_each_statement_result` (`statements.rs:310-344`) is exhaustive over result-bearing statements, and the same variant list is hand-written in `dominance.rs:365-404`, `blocks.rs:183-231`, `call_operands.rs:543-565` (ending in `_ => {}`) and `proof.rs:116-130`.

#### Evidence

The HIR statement owner already publishes the enumeration of the local result destinations a statement defines: `for_each_statement_result` at `src/compiler_frontend/hir/statements.rs:310-344` (exhaustive over `HirStatementKind`, used by `analysis/borrow_checker/metadata.rs:1622` and `analysis/borrow_checker/return_alias/index.rs:1002`).

Validation and constraint facts repeat the same variant list by hand:

1. `hir/validation/dominance.rs:365-404` `transfer_statement_definitions`: `Call` results, `MapOp { result: Some }`, `NumericOp | FastStoreConversion | LoopStepFailure | FormatFloat | ValidateFloat` and `RangeCandidate`'s two results, plus `Write::DefineLocal`. The `validate_statement_reads` match at `dominance.rs:132-214` repeats the result list a second time to check `HirLocalDestination::Update` reads.
2. `hir/validation/blocks.rs:183-231` `validate_statement_local_destinations`: the same result list routed through `require_statement_destination`, plus `Write` and `PushRuntimeFragment`.
3. `hir/validation/call_operands.rs:543-564` `validate_stable_local_writes`: the same result list routed through `check(result.local(), None)`, plus `Write`. This match ends in `_ => {}` (`call_operands.rs:565`), so it is not exhaustive.
4. `hir/constraint_facts/proof.rs:116-130` `BlockLiteralFacts::observe_statement`: the non-call result list (`NumericOp` group and `RangeCandidate`) inserted as disqualified facts.

In sites 1 to 3 the per-destination action uses only `destination.local()` or the `HirLocalDestination` value, which is exactly what `for_each_statement_result` passes to its visitor.

#### Counter-explanation tested

- Each site needs a different action (definition set insert, ownership check, stable-write check, fact invalidation). That differs only in the visitor body. The variant list is identical, and `for_each_statement_result` supplies `HirLocalDestination`, so the `Define`/`Update` distinction in `blocks.rs` survives.
- Two sites are fallible (`blocks.rs`, `call_operands.rs`). `for_each_statement_result` takes an infallible `FnMut`. This is a real shape difference, but not a reason for parallel lists: a fallible visitor can record the first error, or the owner can expose a `try_` form beside the existing one, as `hir/utils.rs` already does for terminator targets (`for_each_terminator_target` / `try_for_each_terminator_target`).
- Hand-written matches give exhaustiveness warnings when a variant is added. `for_each_statement_result` is itself exhaustive, so the one owner keeps that guarantee. `call_operands.rs:565` has none today.
- `proof.rs` differs because `Call` and `MapOp` clear every fact. Only its non-clearing arm duplicates the list, so it is the weakest of the four sites. It is listed for completeness, not as a required change.

#### Violated contract or cost

AGENTS.md: "Keep one owner for each fact and rule" and "Before adding a helper ... search the current owner, adjacent modules". Adding a result-bearing statement variant needs coordinated edits to the owner and to all four copies. The `_ => {}` in `validate_stable_local_writes` would accept such a variant silently, so a staged call-operand presentation local could be overwritten without the validator noticing.

#### Root owner

`src/compiler_frontend/hir/statements.rs` (`for_each_statement_result`). The consumers are the validation family and `constraint_facts/proof.rs`.

#### Suggested correction

Route sites 1 to 3 through `for_each_statement_result`, adding a fallible form at the owner if needed, and keep only their extra `Write`/`PushRuntimeFragment` arms local. Decide whether `observe_statement` should use the same enumerator after its clearing arms. Delete the hand-written result arms.

#### Fix scope and preserved invariants

Preserve validation order and the first reported error for each malformed input (`validate_statement_local_destinations` checks results in slot order). Preserve dominance's transfer order: reads before the statement's own definitions. Preserve the literal-fact semantics in `proof.rs`. Keep `blocks.rs` rejecting `Define` of an ABI parameter local.

#### Required validation

`cargo test -p moth --lib hir_validation`, `--lib constraint_facts` and `--lib borrow_checker` filters. Integration cases covering call-operand staging and catch handlers.

#### Linked findings

AUD-0059-F06 (other repeated checks in the same validator).

### AUD-0059-F02: The fast-use ledger witness is selected twice with different rules, and verification maps provenance to reasons a second time

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `with_local_fast_evidence` stores the ledger's `.first()` row (`analysis.rs:249-263`). `trace_witness_from` handles a non-empty ledger through `select_fast_use_witness` (`constraint_verification.rs:595-607`, `1002-1015`) before it ever reads `analysis.fast_witness` (`:236`), and the provenance-to-reason table matches `fast_use_witness_kind` composed with `direct_reason`.

#### Evidence

- `hir/constraint_facts/analysis.rs:249-263` `FunctionConstraintAnalysis::with_local_fast_evidence` takes `facts.constraint.fast_use.first()` and stores it as `analysis.fast_witness`, mapped through `fast_use_witness_kind` (`analysis.rs:266-272`).
- `hir/constraint_verification.rs:595-607` (`trace_witness_from`) never reads that witness when the ledger is non-empty. It calls `select_fast_use_witness` (`constraint_verification.rs:1002-1015`), which chooses "first spanned row, else first row" and maps `HirFastUseProvenance` straight to `InvalidSourceConstraintReason`.
- That mapping duplicates the composition of `fast_use_witness_kind` and `direct_reason` (`constraint_verification.rs:1024-1026`): `AuthoredArithmetic -> FastArithmetic -> FastOperation`, `RangeGuard -> FastRangeGuard -> FastRangeGuard`, `StoreConversion -> FastStoreConversion -> FastWriteBack`.
- Both paths read the same ledger: `ConstraintFunctionFacts::fast_use` (`constraint_verification.rs:74-77`, built from `hir.function_failure_facts[..].constraint` at `1132-1135`) and `with_local_fast_evidence` (`analysis.rs:251`).
- No consumer reads `fast_witness` outside verification. Phase B (`module_compilation/generated/constraint_convergence.rs`) uses only `bits`. So the analysis-side ledger witness is never observed except as the "already set" guard in `note_fast_callee`.
- A third selection rule for the same ledger exists for statement regions: `ledger_fast_use_witness` (`analysis.rs:517-537`, first spanned row inside the region).
- The rules really differ. `HirFastUseWitness` derives `Ord` with `provenance` first and `span: Option<SourceSpan>` second (`hir/failure_facts.rs:178-182`), and the ledger is sorted (`hir/hir_builder/metadata.rs:287`). So `.first()` can be a spanless generated row when a spanned row exists. This is the case `select_fast_use_witness`'s comment says it corrects.

#### Counter-explanation tested

- The analysis witness might serve phase B diagnostics. Grep finds no reader of `fast_witness` outside `constraint_verification.rs`, and phase B reads only `bits`.
- Verification might deliberately prefer a different row than analysis. It does, but that makes the analysis selection a dead, divergent policy rather than a separate contract. The user-facing rule (spanned first) belongs in the producer of the witness.
- The provenance-to-reason table might need to differ from `direct_reason`. Every row is identical today.

#### Violated contract or cost

One fact (which fast-use row is the function's witness, and how it is worded) has two owners with different rules, plus a third region rule. A future provenance needs edits in `fast_use_witness_kind`, `direct_reason` and `select_fast_use_witness`. A change to the analysis rule has no observable effect, which hides drift.

#### Root owner

`hir/constraint_facts/analysis.rs` (witness production). `constraint_verification.rs` should only render.

#### Suggested correction

Let `with_local_fast_evidence` apply the spanned-first rule. Have `trace_witness_from` treat the analysis fast witness like every other direct witness through `direct_outcome`. Delete `select_fast_use_witness` and its reason table. Consider sharing the spanned-first selection with `ledger_fast_use_witness`, whose region filter is a genuine difference.

#### Fix scope and preserved invariants

Preserve current diagnostics exactly: the spanned-first choice, `FastOperation`/`FastRangeGuard`/`FastWriteBack` reasons, and preference of a ledger witness over a callee witness. Phase B bits are unchanged.

#### Required validation

Constraints integration fixtures (`must NOT_USE_FAST_MATH` with fast range loops and fast write-back) on HTML and HTML-Wasm. `cargo test -p moth --lib constraint` filters.

#### Linked findings

AUD-0059-F04 (another duplicated witness-attribution policy in `analysis.rs`).

### AUD-0059-F03: `LeafFacts` stores a deconstructed copy of `ConstraintCalleeFacts` and rebuilds it on every resolution

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `LeafFacts` (`constraint_verification.rs:81-98`) splits `ConstraintCalleeFacts` into `bits`/`unknown`/`external` and rebuilds it in `callee_facts()`. The three constructors map one to one, and `collect_external_leaves` (`1221-1246`) builds a `ConstraintCalleeFacts` only to split it.

#### Evidence

- `hir/constraint_verification.rs:81-98`: `LeafFacts { bits, name, unknown, external }` with `callee_facts()` reconstructing `ConstraintCalleeFacts` from the three non-name fields.
- `ConstraintCalleeFacts` (`hir/constraint_facts/analysis.rs:101-155`) already carries exactly `bits`, `unknown_external` and `external_contract`.
- `collect_external_leaves` (`constraint_verification.rs:1221-1246`) builds a `ConstraintCalleeFacts` with `from_external_contract`, then splits it into `LeafFacts` fields. `resolve_callee_facts` (`813-825`) immediately rebuilds it through `callee_facts()`.
- The three summary-leaf builders (`1149-1193`) fill `unknown: false, external: false`, which is `ConstraintCalleeFacts::from_bits`.
- `ResolvedTarget::bits` / `unknown` (`145-159`) read the parallel fields. The `debug_assert!` at `878-886` compares `leaf.bits`.
- The round trip is exact. For an unknown external, `from_external_contract` already stores `ConstraintSummaryBits::unknown()`, the same bits `unknown_external()` rebuilds. The other combinations map one to one onto `from_bits` and `trusted_external`.

#### Counter-explanation tested

- `LeafFacts` might need to represent a state `ConstraintCalleeFacts` cannot. Its states are exactly unknown-external, trusted external and Moth summary leaf, the same three constructors.
- Keeping the analysis type out of verification could be a layering choice. `constraint_verification.rs` already imports and constructs `ConstraintCalleeFacts`, so no boundary is protected.

#### Violated contract or cost

AGENTS.md: "Avoid ... parallel structs" and "Derive cheap secondary values rather than maintaining parallel state". Two representations of callee evidence must stay in sync, and the queued official-foreign-binding trust plan will extend exactly this leaf evidence.

#### Root owner

`hir/constraint_verification.rs`.

#### Suggested correction

Make `LeafFacts` hold `facts: ConstraintCalleeFacts` and `name`. Read `facts.bits` / `facts.unknown_external` in `ResolvedTarget`, return `leaf.facts` from `resolve_callee_facts`, and delete `callee_facts()` and the split fields.

#### Fix scope and preserved invariants

Preserve leaf names, unknown versus unavailable reason selection, and the phase B / verification bit agreement assertion.

#### Required validation

`cargo test -p moth --lib constraint_verification`. Constraint fixtures with unknown and trusted external callees.

#### Linked findings

None.

### AUD-0059-F04: Region fast-call selection re-enumerates call sites and uses a second terminator-span attribution rule

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `retained_fast_call_witness` (`analysis.rs:623-674`) re-enumerates the call shapes owned by `visit_call_targets` (`856-877`). For non-`Invoke` terminators, `attributed_terminator_span` (`460-478`) uses the block span, while `WalkScope::terminator_attribution` (`752-758`) and `visit_call_targets` use `side_table.terminator_span`. A later source trace ruled out the authored NeverCall verdict mismatch.

#### Evidence

Call-site enumeration:

- `visit_call_targets` (`hir/constraint_facts/analysis.rs:856-877`) owns "every direct call in one block": `Call` statements, `Invoke { operation: Call }` and `NeverCall`.
- `retained_fast_call_witness` (`analysis.rs:623-674`) re-enumerates the same three shapes inline, with its own span attribution.

Terminator attribution exists twice:

- `attributed_terminator_span` (`analysis.rs:460-478`), used by `block_has_region_site` (`480-491`, therefore by `failure_destination_in_region`), `retained_fast_operation_witness` (`585`) and `retained_fast_call_witness` (`662`). It takes the `Invoke` span, or `None` for every other terminator, and falls back to the block span.
- `WalkScope::terminator_attribution` (`analysis.rs:752-758`), used by the live walk. It takes the `Invoke` span, else `hir.side_table.terminator_span(block.id)`, and then falls back to the block span.
- `visit_call_targets` uses a third choice for `NeverCall`: `terminator_span` with no block fallback (`873`).

The region fast witness and region-membership paths read the exact authored `NeverCall` span through `block_span`. The live trap walk and `collect_function_call_sites` read that same span directly. Verification matches a witness to a call site by span (`constraint_verification.rs:732-746`, `801-804`).

#### Counter-explanation tested

- The fast-witness pass is liveness-independent and the live walk is not, so separate walkers are justified (`analysis.rs:493-499`, `719-723`). That justifies two walks, not two span rules for the same terminator. `WalkScope` exists so that "only site attribution and failure containment differ" between scopes (`analysis.rs:722-723`). The region-site and fast-witness paths sit outside that single rule.
- `lower_never_call_statement` records the authored terminator span. `HirSideTable::block_span` reads that exact span before the block's fallback, and `move_terminator_location` moves the exact span with the terminator when a block splits. This rules out the reported span mismatch for authored calls. The duplicate attribution and call enumeration remain open.

#### Violated contract or cost

AGENTS.md: "Keep one owner for each fact and rule." The analysis module documents itself as the single owner keeping whole-function and statement verification from drifting, and two attribution helpers still spell out the policy separately. Adding a call-shaped terminator needs edits in `visit_call_targets`, `retained_fast_call_witness` and both attribution helpers.

#### Root owner

`hir/constraint_facts/analysis.rs`.

#### Suggested correction

Keep one terminator-attribution function and use it from `WalkScope`, `block_has_region_site` and the retained witness passes. Express `retained_fast_call_witness` through `visit_call_targets`, passing the block so the shared attribution can apply. Decide the intended `NeverCall` span once and record it.

#### Fix scope and preserved invariants

Preserve current fixture verdicts and witness spans (AUD-0021 checked these). Any verdict change must be proven to fix a real mismatch and get a regression case. Keep fast selection liveness-independent.

#### Required validation

Constraints integration fixtures with statement-level `must NOT_USE_FAST_MATH`/`must NOT_FAIL` around Never calls and generated range-loop blocks, HTML and HTML-Wasm. `--lib constraint_facts`.

#### Linked findings

AUD-0059-F02.

### AUD-0059-F05: Parallel predicate and witness-kind forms in `constraint_facts`

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `operation_has_remaining_trap_causes` (`proof.rs:143-153`) is `remaining_trap_causes(..).next().is_some()` with the same filter, `failure_mode_is_total` (`proof.rs:181-184`) is a one-line comparison, and `note_fast_callee` (`analysis.rs:294-298`) inlines `fast_call_witness_kind` (`274-280`).

#### Evidence

- `proof::operation_has_remaining_trap_causes` (`hir/constraint_facts/proof.rs:143-153`) is `remaining_trap_causes(..).next().is_some()` (`proof.rs:160-170`), restated with the same filter. The inline test asserts that the two agree (`proof.rs:342-346`, "remaining cause expectation must agree with the table"), which is coverage for the duplication itself. Callers: `analysis.rs:1029` and `analysis.rs:1129`.
- `proof::failure_mode_is_total` (`proof.rs:181-184`) is a one-line forwarder for `failure_mode == NumericFailureMode::Infallible`. Callers: `analysis.rs:1028` and `analysis.rs:1064`. Every other site in the area compares with `NumericFailureMode::Infallible` directly, for example `analysis.rs:1054` and `validation/blocks.rs:529,549`.
- `note_fast_callee` (`analysis.rs:294-298`) inlines the body of `fast_call_witness_kind` (`analysis.rs:274-280`), which its three sibling callers use (`615`, `648`, `667`).

#### Counter-explanation tested

- `operation_has_remaining_trap_causes` might avoid an allocation. Both are lazy iterator filters, and the doc of `remaining_trap_causes` already says it does not allocate. No speedup is claimed either way.
- `failure_mode_is_total` names a proof concept. It sits beside two operand-proof helpers, but it reads only delivery, and other code in the same walk uses the direct comparison. The name adds a navigation step without an invariant.

#### Violated contract or cost

AGENTS.md: "Avoid wrapper types, forwarding helpers ... whose main effect is another navigation step." Small, local cost: two definitions of one predicate kept in step by a test, and one helper bypassed by its nearest caller.

#### Root owner

`hir/constraint_facts/proof.rs` and `analysis.rs`.

#### Suggested correction

Keep `remaining_trap_causes` and express the boolean as `.next().is_some()` at the callers, or keep one function and derive the other inside it. Inline `failure_mode_is_total`. Call `fast_call_witness_kind` from `note_fast_callee`. Drop the agreement assertion once only one predicate exists.

#### Fix scope and preserved invariants

Pure local consolidation. Preserve cause order, discharge rules and witness kinds.

#### Required validation

`cargo test -p moth --lib constraint_facts`.

#### Linked findings

None.

### AUD-0059-F06: The HIR validator re-checks or rebuilds facts that earlier passes already established

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `validate_blocks` returns on `Uninitialized` (`blocks.rs:41-46`) before its sole call to `validate_terminator` (`:61`), which makes the arm at `882-886` unreachable. The `DefineLocal` and `PushRuntimeFragment` locals are required at `190-193` and `222-224` and again at `258` and `308`, and `structure.rs:185-190` rebuilds the statement-block map that `definitions.rs:40-55` already stores (plus `Invoke` ids).

#### Evidence

- `Uninitialized` is rejected twice for every block: `validate_blocks` (`hir/validation/blocks.rs:41-46`) and again in `validate_terminator` (`blocks.rs:882-886`), which `validate_blocks` calls for the same terminator at `blocks.rs:61`.
- Statement-local ownership is checked twice. `validate_statement` first calls `validate_statement_local_destinations` (`blocks.rs:239`), which requires the `DefineLocal` local (`blocks.rs:190-193`) and the `PushRuntimeFragment` vector local (`blocks.rs:222-224`). It then requires the same locals again (`blocks.rs:258` and `blocks.rs:308`).
- `validate_function_cfg_ownership` builds a local `statement_block_by_id` map (`hir/validation/structure.rs:185-190`) and looks each catch record up in it twice (`195` and `267`). The validator already holds `self.statement_block_by_id`, built in step 1 by `collect_definition_ids` (`definitions.rs:40-55`), with duplicate detection, and `call_operands.rs` uses that field for the same kind of lookup. The only difference is that the field also contains `Invoke` operation ids (`definitions.rs:50-54`).

#### Counter-explanation tested

- Defence in depth for a validator might justify duplicates. The duplicated checks run on the same data within one call, with no intervening mutation, so the second check can never fail where the first passed.
- The local map in `structure.rs` excludes `Invoke` ids, so it rejects a catch record naming an `Invoke` node. That is an implicit, undocumented distinction. `CatchProtectedCall` names a statement (`hir_builder.rs:478-489`, `1080-1094`). If the distinction matters, it should be one explicit statement-kind check, not a second map.

#### Violated contract or cost

Each check has one owner. Today a reader must work out which copy is authoritative, and a message change needs edits in two places. The rebuilt map repeats a whole-module walk the validator already did.

#### Root owner

`hir/validation/blocks.rs` and `hir/validation/structure.rs`.

#### Suggested correction

Delete the second `Uninitialized` arm (or the first) and the repeated `require_statement_local` calls. Use `self.statement_block_by_id` in `validate_function_cfg_ownership`, rejecting `Invoke` ids explicitly if that restriction is intended.

#### Fix scope and preserved invariants

Preserve the first reported error for each malformed input. `hir_validation_tests.rs` pins several messages. Preserve the catch-record cross-function check.

#### Required validation

`cargo test -p moth --lib hir_validation`.

#### Linked findings

AUD-0059-F01, AUD-0060-F02.

### AUD-0059-F07: `FormatFloat` and `ValidateFloat` validation is split across two near-identical helpers

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed with correction - the two single-caller helpers (`blocks.rs:666-687`, `695-714`) and the two `Infallible` rejections (`524-555`) duplicate as described. Correction: their source-type error messages render identically today; only the spelling (formatted name versus literal) differs.

#### Evidence

- `validate_float_effect_statement` (`hir/validation/blocks.rs:666-687`) and `validate_validated_float_statement` (`blocks.rs:695-714`) each validate the source expression, require an exact binary-float source type and call `validate_numeric_result_local`. They differ only in the success type: an explicit `String` for `FormatFloat`, the source's own type for `ValidateFloat`.
- Their two arms in `validate_statement` (`blocks.rs:524-555`) also duplicate the `NumericFailureMode::Infallible` rejection.
- Each helper has exactly one caller.

#### Counter-explanation tested

The `ValidateFloat` success type depends on the validated source row, so it cannot be passed in before validation. A single helper taking an enum or `Option<TypeId>` success-type policy, or returning the source type for the caller to compare, covers both. The distinction is real but small, and does not need two copies of the source checks.

#### Violated contract or cost

Near-duplicate validators drift. The two helpers already spell the same source-type error two ways (`blocks.rs:681-683` formats the statement name, `708-710` hard-codes it), although both produce the same rendered message today.

#### Root owner

`hir/validation/blocks.rs`.

#### Suggested correction

Merge into one float-statement helper that also owns the `Infallible` rejection, with the success type selected per statement kind.

#### Fix scope and preserved invariants

Preserve the message pinned at `hir/tests/hir_validation_tests.rs:2442` ("FormatFloat Trap result local has the wrong success type") or update that test in the same change.

#### Required validation

`cargo test -p moth --lib hir_validation`.

#### Linked findings

AUD-0060-F01.

#### Resolution 2026-12-03

FormatFloat and ValidateFloat share the discharged-mode guard and exact binary-float source check. Formatting requires a String result. Validation requires the source precision as its result type. The existing diagnostic sequence and explicit-mode wording are preserved.

## Checked and clean

- `validation.rs` pass order: definition collection precedes every lookup, and CFG ownership precedes block, call-operand and dominance passes. No pass recomputes another pass's result beyond F06.
- `support.rs`: one resolution helper per ID domain. `require_concrete_type_id` is the single concreteness walk. `error_with_hir` is a thin forwarder, but it names the `HirTransformation` lane at about 150 sites and is kept as a lane landmark.
- `definitions.rs` and `functions.rs`: the call-result-contract mirror check is the single owner of the "nonlocal result contract must not mirror a signature owner" rule in the design.
- `structure.rs`: region-cycle, entry-origin and identity-injectivity checks are distinct facts. The comment at `structure.rs:131-135` explains why the reverse-direction check is not redundant with the lowering owner.
- `dominance.rs`: the must-definition solver and `call_operands.rs`'s `ScopeFlow` are both worklist joins, but they solve different lattices (intersection of local sets versus ordered acquisition intervals with min/max progress). Sharing a framework would add a generic solver for two callers. Kept local.
- `expressions.rs`: the explicit-frame walk, place resolution and the `VariantConstruct`/`VariantPayloadGet` carrier checks have one owner each. `RouteConstruct` was excluded (Wire/Route removal). `validate_pattern`'s identical `Literal`/`OptionValue` and `Relational`/`OptionRelational` arms are a Style grouping matter, not duplicated ownership.
- `call_operands.rs`: dispatch matching, stage validation and scope flow consume the side-table schedule without reconstructing it.
- `constraint_facts/analysis.rs`: one live walk (`walk_live_blocks`) serves both boundary shapes through `WalkScope`. `collect_function_call_sites` / `function_call_targets` are the single call-site source for phase B and verification. `TrapCauseMask` derives from `remaining_trap_causes` instead of storing a parallel table.
- `constraint_verification.rs`: `resolve_target` is the only target resolver. Phase B shares the bits it reads through `public_call_summaries`. `Guarantee`/`TraceGuarantee` split a real non-traceable case. `attach_label_owner` is the single label-owner rule.
- No HIR validation or constraint code reparses source, reads AST syntax or reads backend proof tables, consistent with the Stage 5 contract.

## Limitations

- `hir/validation/channels.rs` was excluded by assignment. It holds call/map channel validation that may overlap the result-destination enumeration in F01. A later audit should check it once Channels V1 settles.
- `RouteConstruct` validation (`expressions.rs:487-535`) was excluded because of the pending Wire/Route removal.
- No builds or tests ran, so equivalence claims (F01 to F03, F05) rest on reading code. Each correction lists the tests to run.
- The possible verdict mismatch noted in F04 is unreproduced.

## Verification

- Date: 2026-12-03, independent verifier, at the current tree (production code unchanged from `4d054da6`).
- Re-checked: every cited location for F01-F07 in `hir/statements.rs`, `hir/validation/{blocks,dominance,call_operands,structure,definitions}.rs`, `hir/constraint_facts/{analysis,proof}.rs` and `hir/constraint_verification.rs`. Callers of every predicate, helper and `fast_witness` reader were re-grepped across `src`. No finding depends on `validation/channels.rs` or borrow-region code.
- Result: 6 confirmed, 1 corrected (F07 message wording), 0 rejected.
- Limitation: static verification only. No builds or tests were run, and the F04 verdict-mismatch lead remains unreproduced.
