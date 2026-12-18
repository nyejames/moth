# AUD-0178: Folded maps tests

- State: `complete`
- Kind: `Tests`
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

### AUD-0178-F01: Observe map order after replacement, removal and reinsertion

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified by `map_helpers_keep_replacement_position_and_append_reinsertion`, which runs the emitted helpers in Node.

#### Evidence

The runtime case checked values and the initial emitted order only.

#### Counter-explanation tested

Source iteration is unsupported, so a source oracle cannot observe order.

#### Violated contract or cost

Plan 7.5 asks for iteration order through mutation.

#### Root owner

JS runtime helper tests.

#### Suggested correction

Execute the helpers and print key order.

#### Fix scope and preserved invariants

No source iteration added.

#### Required validation

Focused JS test.

#### Linked findings

None.

### AUD-0178-F02: Exercise retained-key mutation before and after last use

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified. `rekey` inserts an absent copied key, edits the source, inserts the source itself and edits it after the map's last use. `hashmap_const_folded_key_mutation_rejected` covers the edit before a later lookup.

#### Evidence

The original `rekey` replaced an existing key and mutated only after the final lookup.

#### Counter-explanation tested

Conservative checking is not evidence of protection.

#### Violated contract or cost

Plan 7.5 key mutation through aliases, copy and last use.

#### Root owner

Folded map runtime and borrow cases.

#### Suggested correction

Use a fresh key and pair it with a negative.

#### Fix scope and preserved invariants

Known conservative call summaries avoided by keeping the negative in one function.

#### Required validation

Both cases.

#### Linked findings

None.

### AUD-0178-F03: Assert map identity after HIR lowering

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified. The transport test resolves the second result slot to the shared map definition and keeps the equal map distinct.

#### Evidence

Row equality could not detect a lowering cache keyed by contents.

#### Counter-explanation tested

Import already asserts distinct allocations, not HIR materialisation.

#### Violated contract or cost

Plan 7.4 sharing and distinct equal children.

#### Root owner

Folded transport tests.

#### Suggested correction

Compare resolved HIR producers.

#### Fix scope and preserved invariants

Row sharing assertions kept.

#### Required validation

Focused test.

#### Linked findings

None.

### AUD-0178-F04: Protect duplicate and construction locations

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified. Every assertion has a column and duplicates assert the earlier key. Ordinary imported, required imported and required staged-call collisions were added.

#### Evidence

Line-only assertions could not distinguish keys on one line.

#### Counter-explanation tested

Codes and reasons were already exact.

#### Violated contract or cost

Plan 7.3 authored duplicate site.

#### Root owner

Duplicate and construction cases.

#### Suggested correction

Add columns and the missing collisions.

#### Fix scope and preserved invariants

Multiplicity unchanged.

#### Required validation

Both cases.

#### Linked findings

None.

### AUD-0178-F05: Cover map graph accounting and failure atomicity

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified. Publication tests cover exact retained slots and bytes, failure at one slot fewer publishing nothing and occurrence expansion through keys and values.

#### Evidence

No test exercised the map accounting arms.

#### Counter-explanation tested

Generic accounting tests use other payloads.

#### Violated contract or cost

Plan 7.2 charges and exit atomicity.

#### Root owner

`const_execution/tests/publication.rs`.

#### Suggested correction

Add map graphs to the existing tests.

#### Fix scope and preserved invariants

No generic test duplicated.

#### Required validation

Focused tests.

#### Linked findings

None.

### AUD-0178-F06: Two-route allocation identity

- State: `closed`
- Kind: `Tests`
- Disposition: Rejected. Plan 7.4 isolates the general origin defect with its existing bug-queue witness. A map-specific oracle would duplicate that tracker. The scenario claims availability and values only.

#### Evidence

Both routes in the runtime case are compared by value.

#### Counter-explanation tested

Accepted as the reason for rejection.

#### Violated contract or cost

None beyond the existing tracked defect.

#### Root owner

Existing bug-queue entry.

#### Suggested correction

None.

#### Fix scope and preserved invariants

None.

#### Required validation

None.

#### Linked findings

None.

## Checked and clean

The migrated primary contract, Wasm refusal and dormant controls, the collections unit replacement and the stale anonymous record test are sound. A staged resource key and a body-local map operation have their own boundary cases.

## Limitations

Read-only review of the candidate. Correction rounds were verified by separate reviewers (VerifyMapR1, VerifyMapR2). HTML-Wasm coverage is limited to the capability refusal and dormant controls. No release qualification.
