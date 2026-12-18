# AUD-0181: Folded maps documentation

- State: `complete`
- Kind: `Documentation`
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

### AUD-0181-F01: Specify the const-function map boundary in its canonical reference

- State: `closed`
- Kind: `Documentation`
- Disposition: Accepted. Fixed and independently verified. The Const functions section states that a const function can receive, store and return an existing constant map but cannot construct one or use a map operation. Construction includes a local constant or record field.

#### Evidence

Only the progress matrix stated the pass-through and construction distinction.

#### Counter-explanation tested

The matrix owns status, not semantics.

#### Violated contract or cost

Canonical references own exact source semantics.

#### Root owner

`function-declarations.mtf`.

#### Suggested correction

Add one bullet.

#### Fix scope and preserved invariants

No behaviour change.

#### Required validation

Documentation gate.

#### Linked findings

None.

## Checked and clean

The Hash maps progress row, removed bug entries, hash-maps reference, constants references, Basic pages and cheatsheet are consistent with the implementation.

## Limitations

Read-only review of the candidate. Correction rounds were verified by separate reviewers (VerifyMapR1, VerifyMapR2). HTML-Wasm coverage is limited to the capability refusal and dormant controls. No release qualification.
