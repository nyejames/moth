# AUD-0175: Folded maps diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.folded_maps` - Phase 7 changes from map literal classification and constant folding through the constant store, const execution graph traversal, const-body eligibility and content resolution, key validation, public folded transport, import materialisation and HIR lowering, with their tests and status documents. Excludes MON codec migration, typed template publication and unrelated runtime map lowering.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `fe87d5d5a..965e9f69da`. Reviewed as an uncommitted candidate, then two correction rounds independently verified. `just validate` passed on the audited tree (10,365 Rust tests and 4,358 project outcomes), as did formatting, Clippy, all 90 hash map outcomes, `just test-honesty-audit`, the documentation check and build and `git diff --check`. Serial debug checks, not release qualification.

## What was inspected

The cumulative Phase 7 packet: `ast/const_values/{store,binding}.rs`, `const_execution/{values,budget,eligibility,labels}.rs`, `ast/const_eval/mod.rs`, `ast/expressions/{expression,expression_store,expression_store_view,function_calls}.rs`, `ast/statements/{collections,declarations}.rs`, `folded_value.rs`, import projection `values.rs`, `hir/hir_statement/declarations.rs`, build resource unions and config validation, diagnostic labels and renderers, MON parity observation, the changed Rust tests and the new and migrated integration cases.

## Authorities read

Audit guide, the kind checklist and audit README. Syntax plan Phase 7. Hash maps, constant bindings, folding and custom values, function declarations (Const functions). Compiler overview opening text, invariants and public semantic interfaces. Style guide, cheatsheet, testing and validation routes.

## Existing findings and active plans checked

Phase 7 of the syntax plan, the bug queue, open findings and the coverage log. The bug-queue entries for folded map publication, body-local ingestion and named duplicate keys were the starting evidence and are removed by this change. The general two-route allocation identity entry stays the owner of that defect.

## Findings

### AUD-0175-F01: Describe the refused operation instead of naming it as a function

- State: `closed`
- Kind: `Diagnostics`
- Disposition: Accepted. Fixed and independently verified. The execution-unsupported renderer reads "Const function execution does not support 'map construction'." and its help suggests moving the work into an ordinary function or passing a completed value in. Operation labels are noun phrases.

#### Evidence

`render/templates.rs` rendered every `ConstFunctionExecutionUnsupported` operation label as a function name: "Const function 'map construction' cannot be executed with the operations supported so far." The help recommended a literal return, which the map-returning fixture cannot use.

#### Counter-explanation tested

The family and renderer predate the phase. The new body-local path still supplies operation labels, so the false wording now reaches more users.

#### Violated contract or cost

A diagnostic must name the actual constraint and suggest a working remedy.

#### Root owner

`compile_time_evaluation_error_message` and `labels.rs`.

#### Suggested correction

Render the operation as what execution does not support. Phrase every label as a noun.

#### Fix scope and preserved invariants

Keep the reason, code, span and every caller.

#### Required validation

Construction fixture asserts `does not support 'map operation'`. Probes for zero success results and a missing final return.

#### Linked findings

None.

### AUD-0175-F02: Point at the earlier key in a duplicate map key report

- State: `closed`
- Kind: `Diagnostics`
- Disposition: Accepted. Fixed and independently verified. `EarlierMapKey` ("the same key appears here first") joins `INVALID_MAP_LITERAL` and `record_known_map_key` attaches the stored span.

#### Evidence

`record_known_map_key` discarded the previous span returned by `KnownMapKeys::insert`. A named or imported key does not show its value, so the reader could not tell which entry it repeats.

#### Counter-explanation tested

A repeated quote is obvious from the primary span alone. Named and imported collisions are new in this phase and are not.

#### Violated contract or cost

Diagnostics keep source context the compiler already owns.

#### Root owner

`ast/statements/collections.rs` and the diagnostic label table.

#### Suggested correction

Attach the earlier span as a secondary label.

#### Fix scope and preserved invariants

Duplicate timing, primary site and multiplicity unchanged.

#### Required validation

`hashmap_named_key_duplicate_rejected` asserts primary and earlier columns for seven collisions.

#### Linked findings

None.

## Checked and clean

The const-body refusal reports the authored operation span through the existing typed family. No infrastructure fallback is introduced. Staged resource keys report the authored key. Wasm refusal of a reachable folded map uses the ordinary capability diagnostic.

## Limitations

Read-only review of the candidate. Correction rounds were verified by separate reviewers (VerifyMapR1, VerifyMapR2). HTML-Wasm coverage is limited to the capability refusal and dormant controls. No release qualification.
