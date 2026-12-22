# AUD-0176: Folded maps performance

- State: `complete`
- Kind: `Performance`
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

### AUD-0176-F01: Fold the const-body check into the existing content walk

- State: `closed`
- Kind: `Performance`
- Disposition: Accepted as unmeasured structural cleanup. Fixed and independently verified. The standalone walk was deleted and `binding.rs::collect_expression_templates` classifies each node in authored order.

#### Evidence

`new_declaration` ran a separate initializer walk before `resolve_const_expression_content`, which immediately walked the same tree to collect templates.

#### Counter-explanation tested

Eligibility must see authored operations before ingestion. That justifies the check, not a second traversal.

#### Violated contract or cost

Avoidable traversal and worklist per body-local constant. No speed claim.

#### Root owner

Constant content binding.

#### Suggested correction

Classify inside the existing walk.

#### Fix scope and preserved invariants

Preserve the first authored refusal and template projection by exact TIR identity.

#### Required validation

Construction case, focused binding and const execution tests.

#### Linked findings

None.

## Checked and clean

Map payload ingestion reserves entry storage up front. `keys_and_values` avoids a scratch vector. Known-key extraction consults the path index only for references. No lookup table or second interpreter was added. Matched release `timers` builds of `fe87d5d5a` and the candidate, nine interleaved `check` runs each, moved by -1.9% to +0.4% at the median on `fold-stress`, `const-execution/{multiple,scalar}`, `constant-chain-512`, `default-parameters-32`, `collection-stress` and `environment-stress`. A folded map of 256, 1,024 and 4,096 entries checks in 3.9, 6.4 and 27.3 ms. HIR construction dominates the growth and a folded string collection grows the same way on both revisions, so it is logged in the bug queue as a pre-existing lead.

## Limitations

Read-only review of the candidate. Correction rounds were verified by separate reviewers (VerifyMapR1, VerifyMapR2). HTML-Wasm coverage is limited to the capability refusal and dormant controls. No release qualification. Timings are local and single-host.
