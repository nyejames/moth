# AUD-0237: Syntax qualification — Documentation

- State: `closed`
- Kind: `Documentation`
- Area: `contract.syntax_qualification` - Phase 14 deferred numeric receivers and catch validation, template diagnostics and Markdown, generic capture, projected allocation and borrow facts, editor grammar, consumer rebuilds and closure evidence.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `93cfe2c5f8` against `ca5acd5799`. `just validate` passed 10,393 Rust and 4,460 project outcomes plus docs. 775 focused tests, 66 outcomes per profile and 12 watcher generations per profile passed. `just clippy-features`, `just boracle` (513), `just test-honesty-audit` (339 advisory, zero hard or integrity findings), `just ci-gate-docs` and editor `npm run validate` with deterministic regeneration passed.

## What was inspected

AUD-0237, Documentation, `contract.syntax_qualification`, `ca5acd5799..93cfe2c5f8`. Reviewed the progress matrix, syntax corpus ledger, both implementation plans, audit-log change and removed bug entries against the changed frontend, borrow, public-interface, build-test and editor handoffs. Authorities included AGENTS, the audit and Documentation guides, style/testing/validation guidance, compiler and build invariants, memory overview and canonical numeric, catch, template-slot and Markdown references.

## Authorities read

Root rules, audit guide, Documentation checklist, recording schema and style guide. Applied the qualification contracts for syntax and Custom Types, the integrated corpus ledger and relevant numeric, catch, template, generic, identity and borrow references. Generated parser C and separately sequenced work excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0237-F01: Distinguish default donor labels from wrong-receiver diagnostics

- State: `closed`
- Kind: `Documentation`

**P2 · Candidate · Confidence 0.98.** `docs/roadmap/evidence/syntax-corpus.md:60` says the four new refusals check the consumer reference and donor keyword separately. Only the three default cases assert both sites. `tests/cases/template_imported_insert_wrong_receiver_rejected/expect.toml:8–13,20–25` instead checks `MOTH-RULE-0052` at the consumer alone. `ast/templates/tir/slot_composition/helpers.rs:68–84` constructs that unknown-slot diagnostic from the application span, whereas `ast/field_access/parse_chain.rs:355–392` adds donor provenance only for `HelperOutsideWrapperSlot`.

**Counterargument:** The sentence could describe the group collectively. That reading still obscures which failure owns the related label and overstates the permanent evidence for the Phase 14 donor-label closure.

**Remedy and witness:** Name the three default refusals as dual-site checks and the fourth as an application-site routing check. Preserve both diagnostic contracts and all existing assertions. Verify against both target blocks and `a_reused_imported_insert_labels_only_the_rejecting_application`, then use the documentation gate for the correction.

## Checked and clean

Deferred numeric catch coverage agrees with the retained producer walk and recovery tests. The three imported-default cases assert separate consumer and donor locations on both targets. Public equality excludes diagnostic sites. Generic helper selection, routed constant identity, projected-cell overlap, editor optional markers and rebuild controls have corresponding implementation or regression evidence. Inventory arithmetic reconciles. The ledger distinguishes live rebuilds from persistent-cache evidence and preserves the preparation deferrals. Read-only inspection; supplied validation and measurements were not rerun. **Findings: one.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `eba1b30d72`. The ledger distinguishes three dual-site default diagnostics from the application-only wrong-receiver refusal.

Independent correction review plus 334 affected Rust tests, 66 project outcomes and 12 watcher generations per profile, `just clippy`, `just source-audit` (zero findings) and `just ci-gate-docs` passed.
