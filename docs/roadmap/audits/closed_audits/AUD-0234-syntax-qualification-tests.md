# AUD-0234: Syntax qualification — Tests

- State: `closed`
- Kind: `Tests`
- Area: `contract.syntax_qualification` - Phase 14 deferred numeric receivers and catch validation, template diagnostics and Markdown, generic capture, projected allocation and borrow facts, editor grammar, consumer rebuilds and closure evidence.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `93cfe2c5f8` against `ca5acd5799`. `just validate` passed 10,393 Rust and 4,460 project outcomes plus docs. 775 focused tests, 66 outcomes per profile and 12 watcher generations per profile passed. `just clippy-features`, `just boracle` (513), `just test-honesty-audit` (339 advisory, zero hard or integrity findings), `just ci-gate-docs` and editor `npm run validate` with deterministic regeneration passed.

## What was inspected

AUD-0234 — Tests, `contract.syntax_qualification`, `ca5acd5799..93cfe2c5f8`. Reviewed changed Rust test owners and adjacent numeric, catch, template, generic, public-interface, allocation and borrow consumers; editor corpus and scanner; manifest, changed fixtures, inventory and runner assertion dispatch.

## Authorities read

Root rules, audit guide, Tests checklist, recording schema and style guide. Applied the qualification contracts for syntax and Custom Types, the integrated corpus ledger and relevant numeric, catch, template, generic, identity and borrow references. Generated parser C and separately sequenced work excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0234-F01: Protect deferred map key and value failures under an enclosing catch

- State: `closed`
- Kind: `Tests`

**Priority:** P2 · Candidate · Confidence 0.95

**Evidence:** `src/compiler_frontend/ast/expressions/parse_expression.rs:1096–1101` adds a distinct retained-map walk collecting the key before the value. `statements/collections.rs:2426–2444` retains maps when either side carries numeric shape. The new `frontend_pipeline_tests.rs:3717–3741` exercises a sequence, not a map. Existing `collections_tests.rs:637–677` handles catches *inside* entries, while `frontend_pipeline_tests.rs:5255–5289` handles map method calls. Neither protects the new traversal. The integration corpus has no enclosing catch on a retained map literal.

**Witness:** With `n = 3` and `load {n I32 -> I32, Failure!: return! Failure(n)}`, protect `[load(n) = n]` and `[n = load(n)]` separately with `catch |err| { return err.detail }`. Omitting either side from the walk can type the handler as builtin `Error` instead of `Failure` without breaking the sequence tests. Distinct custom-error calls in the key and value expose reversed producer labels.

**Counterargument:** Map methods and per-entry handlers exercise different expression owners. The postponed map-key boundary-prewalk experiment concerns preparation, not this supported typed-error contract. `hash-maps.mtf` requires key-before-value evaluation; `catch-and-recovery.mtf` requires the complete protected expression and compatible producer identity.

**Remedy:** Extend the existing deferred-catch pipeline owner with the two map positions and an incompatible key/value pair asserting `MOTH-RULE-0051`, `incompatible_catch_error_types` and ordered authored producer sites. Preserve the existing sequence controls, map evaluation order and target restrictions. Validate the focused pipeline tests and confirm each omitted or reversed traversal fails its corresponding assertion.

## Checked and clean

Exact donor and consumer sites survive direct, projected and re-exported rejection cases on both backends; the legal imported default extends exact runtime output. Markdown tests distinguish omitted, empty and repeated slots, unmatched delimiters and link boundaries. Generic tests discriminate private helpers from consumer collisions and constructor labels. Routed allocation tests distinguish shared and equal-but-independent constants. Borrow controls pair accepted reads with mutation rejection and copied captures. Numeric tests inspect folded scalar identities and values; catch tests protect postfix precedence and producer ordering. Editor controls cover horizontal spacing versus newline and comment boundaries. Complete changed-handoff review; one finding. Read-only: no checks rerun. The existing inventory includes the new cases but records the baseline revision, so execution evidence relies on the supplied qualification results. Live rebuild evidence is not persistent-cache evidence.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `eba1b30d72`. The enclosing catch tests read a custom field from both retained map positions and assert key-before-value labels for incompatible producers.

Independent correction review plus 334 affected Rust tests, 66 project outcomes and 12 watcher generations per profile, `just clippy`, `just source-audit` (zero findings) and `just ci-gate-docs` passed.
