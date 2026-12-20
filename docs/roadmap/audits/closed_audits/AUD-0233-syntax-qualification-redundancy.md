# AUD-0233: Syntax qualification — Redundancy

- State: `closed`
- Kind: `Redundancy`
- Area: `contract.syntax_qualification` - Phase 14 deferred numeric receivers and catch validation, template diagnostics and Markdown, generic capture, projected allocation and borrow facts, editor grammar, consumer rebuilds and closure evidence.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `93cfe2c5f8` against `ca5acd5799`. `just validate` passed 10,393 Rust and 4,460 project outcomes plus docs. 775 focused tests, 66 outcomes per profile and 12 watcher generations per profile passed. `just clippy-features`, `just boracle` (513), `just test-honesty-audit` (339 advisory, zero hard or integrity findings), `just ci-gate-docs` and editor `npm run validate` with deterministic regeneration passed.

## What was inspected

AUD-0233, Redundancy, `contract.syntax_qualification`, integrated diff `ca5acd5799..93cfe2c5f8`. Inspected the changed AST expression, numeric, collection, catch, field-access, template/TIR, Markdown, generic materialisation, import projection, public-interface, diagnostics, header and borrow-checker paths; adjacent declaration, const-store, visibility, qualified-target, callable restoration and overlap consumers; handwritten Tree-sitter grammar/scanner, regression tests, manifest and closure ledger.

## Authorities read

Root rules, audit guide, Redundancy checklist, recording schema and style guide. Applied the qualification contracts for syntax and Custom Types, the integrated corpus ledger and relevant numeric, catch, template, generic, identity and borrow references. Generated parser C and separately sequenced work excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0233-F01: Select private const callees once during generic capture

- State: `closed`
- Kind: `Redundancy`

- **Priority:** P2, candidate.
- **Evidence:** `src/compiler_frontend/ast/generic_functions/materialisation/preparation_freeze.rs:1101–1153` reverses every selected free const path through visible names, namespace members and qualified references. `semantic_closure.rs:290–361` first builds separate owned call-spelling sets, while `selected_visible_paths` already traverses visibility and `stable_qualified_references_for_body` already resolves the same qualified occurrences. `freeze_const_function_row:879–883` also constructs the new free, namespace and qualified call sets only to discard them.
- **Witness:** `qualified_const_call_captures_only_its_resolved_helper` exercises `@helpers read_value(6)`, `util.read_value(6)` and a same-named local helper. Selecting a namespace retains its member paths; each selected const candidate then independently searches the visibility records for its originating call. The qualified branch repeats the source/import/external target mapping already performed during capture.
- **Counterargument:** Executable selection must be narrower than visibility, and generic receiver methods cannot always resolve before instantiation. Both distinctions are necessary. Neither requires retaining three spelling inventories through detachment and reverse-searching the same bindings per candidate. An independent consumer requiring those inventories would disprove the finding; the inspected consumers use them only for this selection.
- **Root and remedy:** Generic declaration selection should produce the called local free-function paths alongside the selected visibility and qualified-reference facts. Consume those paths directly when selecting const rows; retain member candidates separately. Eliminate the reverse searches and unused call inventories in ordinary const-body capture. Preserve donor string domains, qualified occurrence identity, imported-provider ownership, deterministic row ordering and constructor-label exclusion.
- **Validation:** Run the semantic-closure capture controls, private free and namespace helper package tests, receiver-method and rebased sidecar tests. Include multiple same-named helpers and uncalled namespace members. No timing improvement claimed.

### AUD-0233-F02: Cache projected constant identity rather than duplicate declarations

- State: `closed`
- Kind: `Redundancy`

- **Priority:** P2, candidate.
- **Evidence:** `src/compiler_frontend/ast/module_ast/environment/builder/import_projection/values.rs:157–178,194–211` adds an origin-indexed copy of every projected `Declaration`. On hits it clones the declaration again, replaces its path, extracts the folded ID through an invariant-only match and independently binds and appends the result. On misses `project_imported_constant:216–289` already binds the value and constructs the same declaration shape before the caller appends it. `append_projected_constant:336–356` already returns the authoritative declaration ID.
- **Witness:** `routed_constant_views_keep_one_allocation_without_merging_distinct_constants` exercises direct, namespace and re-export routes to `word`, alongside equal but independent `other`. The cache needs to preserve the shared folded identity, not a second complete declaration record. Even an origin with one route gets a duplicate declaration in the new map.
- **Counterargument:** Distinct paths require separate declaration rows and common origins require shared allocations. Those requirements justify an origin index, not a parallel declaration store or two registration paths. The projection constructor fixes every declaration field except path, type and folded value; no route-specific syntax, binding span or config contract is cached.
- **Root and remedy:** Keep origin-to-projected identity in the import projection owner, using the existing declaration ID or compact type/value IDs. Separate first-time folded import from common path binding and declaration registration. Remove the full declaration cache, hit-only deconstruction and duplicate registration sequence. Preserve provenance, requester budget attribution, distinct equal origins, alias-specific paths and resolved-constant membership.
- **Validation:** Run routed allocation identity in both profiles, imported constant projection, shared graph copy/identity, donor label and re-export tests. Verify one folded allocation per origin and one declaration per local path.

## Checked and clean

Retained numeric failures carry information unavailable after forward registration; completed and pending postfix validation have distinct obligations. Catch diagnostics share the existing producer-label constructor. Typed and inferred template replay converge on one finishing path. Markdown classification reuses the inline parser; classification anchors and final output anchors have different identity domains. Donor sites remain diagnostic-only. Partial projected-cell evidence cannot be reconstructed from enumerated alternatives alone, and overlap still checks traversal and graph conflicts. Editor binding and signature grammar share recursive productions while preserving newline distinctions. The four imported-insert refusals exercise distinct routes or diagnostics. Rebuild evidence distinguishes live output freshness from persistent cache qualification. Coverage complete for changed handoffs only; generated C, untouched systems and separately sequenced work excluded. Read-only, supplied validation not rerun. **Result: findings.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `eba1b30d72`. Const freezing consumes selected paths, without constructing discarded call sets for ordinary bodies. Imported constants cache only type and folded identity per origin; all local paths use one binding and registration sequence.

Independent correction review plus 334 affected Rust tests, 66 project outcomes and 12 watcher generations per profile, `just clippy`, `just source-audit` (zero findings) and `just ci-gate-docs` passed.
