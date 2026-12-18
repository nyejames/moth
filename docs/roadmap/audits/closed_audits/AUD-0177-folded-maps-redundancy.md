# AUD-0177: Folded maps redundancy

- State: `complete`
- Kind: `Redundancy`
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

### AUD-0177-F01: Reuse the generic map entry for public folded values

- State: `closed`
- Kind: `Redundancy`
- Disposition: Accepted. Fixed and independently verified. `PublicFoldedValue::Map` holds `Vec<MapEntry<PublicFoldedValue>>`, `MapEntry` derives equality and hashing. The conversion-only record is gone.

#### Evidence

`folded_value.rs` declared `PublicFoldedMapEntry` with the same two fields as `MapEntry<E>` and converted field for field.

#### Counter-explanation tested

Public transport must not carry donor-local IDs. `MapEntry<PublicFoldedValue>` carries none.

#### Violated contract or cost

Two declarations and a conversion for one pair shape.

#### Root owner

`folded_value.rs` projection boundary.

#### Suggested correction

Use the generic pair.

#### Fix scope and preserved invariants

Equality, hashing, order and ownership unchanged. HIR keeps its own entry.

#### Required validation

Folded transport and import tests.

#### Linked findings

None.

## Checked and clean

Pair assembly in ingestion, folding and import has distinct ownership. `folded_payload` consolidates Bool and map-key lookups. Concrete text conversion is shared. No obsolete map refusal survives.

## Limitations

Read-only review of the candidate. Correction rounds were verified by separate reviewers (VerifyMapR1, VerifyMapR2). HTML-Wasm coverage is limited to the capability refusal and dormant controls. No release qualification.
