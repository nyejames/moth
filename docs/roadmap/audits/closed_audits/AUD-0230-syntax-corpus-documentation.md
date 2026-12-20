# AUD-0230: Syntax corpus — Documentation

- State: `closed`
- Kind: `Documentation`
- Area: `contract.syntax_corpus` - Phase 13 source and codec retirement, executable examples, benchmark root, empty receiver and capacity cases, template and text output, progress and corpus ledger.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `0424424527` against `a590972a75`. `just validate` passed 10,366 Rust and 4,452 project outcomes plus docs. `just test-honesty-audit`: 337 advisory, no hard or integrity findings. `just bench-validate` passed 152 cases. Docs built 95 files with 5,612 internal links resolved.

## What was inspected

AUD-0230, Documentation, `contract.syntax_corpus`, `a590972a75..0424424527`. Reviewed the integrated patch, both progress pages and rendered changes, corpus ledger, activation manifest and expectations, CLI inventory, changed executable witnesses and adjacent compiler consumers. Applied AGENTS, Documentation checklist, style and validation guidance, S10, B25/B33, Phase 13 and the canonical text, closure, entry and branching references. Checked existing audit and bug records.

## Authorities read

Root rules, audit guide, Documentation checklist, recording schema and style guide. S10, B25/B33, the syntax corpus ledger and applicable compiler and codec contracts. The review compared the active manifest and activation expectations.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0230-F01: Record semantic retirements that change the protected assertion

- State: `closed`
- Kind: `Documentation`

**Priority:** P2. **Location:** `docs/roadmap/evidence/syntax-corpus.md:22–27`.

**Evidence:** The source-family ledger omits two consequential changes. Activation `match_generic_struct_zero_arms_rejected` expected `MOTH-RULE-0050`; its replacement `generic_struct_empty_if_non_bool_rejected` expects `MOTH-TYPE-0001`. The old zero-arm match became a binary conditional because `classify_braced_if` in `src/compiler_frontend/ast/statements/if_headers.rs` selects a subject match only when the first token is `case`. Separately, `const_runtime_graph_guard_effect_rejected` formerly expected `MOTH-RULE-0088` / `invalid_match_guard.side_effecting_prelude`; `const_runtime_graph_guard_effect_success` now asserts two graph observations and `result=3/2/4`. Neither transition is recorded.

**Counterargument tested:** The ledger permits family-level summaries and delegates exact assertions to `expect.toml`. But the named guard-prelude examples do not exercise a folded graph, and neither the empty subjectless selection nor nested match examples explain the zero-arm match's change of semantic owner. Current expectations alone cannot identify what was deliberately retired. The activation ledger and linked evidence do not supply these dispositions.

**Root and remedy:** Phase 13's evidence ledger, not compiler behaviour. Working rule 3 requires retirements to identify their surviving assertion. Add the two transitions to the existing rows, explain why a subject without `case` now takes the Bool path, cite `choice_match_non_exhaustive_failure` for surviving exhaustiveness rejection and identify the folded-graph guard's exact effect-order witness. Preserve all executable assertions and the declaration-local generics deferral.

**Validation:** Compare the named activation and current HTML development expectations and sources, confirm the mappings against `moth tests --list`, and apply the documentation checkpoint gate.

## Checked and clean

Both progress corrections agree with type interning and callback deferral. The rendered closure link and `[Char]` spelling are correct. The benchmark fragment uses the documented text-body form. The new empty-body, capacity, source/MON, template-presence and Unicode witnesses match their documented distinctions and target expectations. Ledger links resolve. Declaration-local `type` and deferred execution remain explicitly distinguished. No independent builds or tests run. Coverage limited to changed documentation handoffs and relevant evidence, not independent replay of the complete historical corpus. **Findings: one.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `6d8a7123bf`. The ledger distinguishes an empty Bool conditional from non-exhaustive selection and preserves the folded-graph guard effect order.

`cargo fmt --all --check`, the two codec tests by name, `cargo test -p moth --lib mon_syntax_parity` (33), the three affected HTML development cases and `just ci-gate-docs` passed.
