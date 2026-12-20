# AUD-0225: Syntax corpus — Performance

- State: `closed`
- Kind: `Performance`
- Area: `contract.syntax_corpus` - Phase 13 source and codec retirement, executable examples, benchmark root, empty receiver and capacity cases, template and text output, progress and corpus ledger.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `0424424527` against `a590972a75`. `just validate` passed 10,366 Rust and 4,452 project outcomes plus docs. `just test-honesty-audit`: 337 advisory, no hard or integrity findings. `just bench-validate` passed 152 cases. Docs built 95 files with 5,612 internal links resolved.

## What was inspected

AUD-0225 · Performance · `contract.syntax_corpus` · `a590972a75..0424424527`. Reviewed all 18 changed files, benchmark manifest and execution/fingerprint consumers, frontend diagnostic helpers, MON parity and decoding, and HTML/HTML-Wasm output harnesses. Applied AGENTS, review skill, audit guide and Performance checklist, testing and validation standards, S10, B25–26/B33, Phase 13 and `syntax-corpus.md`. Checked prior audit coverage and open findings.

## Authorities read

Root rules, audit guide, Performance checklist, recording schema and style guide. S10, B25/B33, the syntax corpus ledger and applicable compiler and codec contracts. The review compared the active manifest and activation expectations.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

No findings.

## Checked and clean

Complete for changed handoffs. The root benchmark preserves one runtime render and the single-file CLI check. Root and documentation edits participate in workload fingerprinting. Expanded parity and receiver cases use existing test pipelines; both runtime scenarios extend existing backend executions rather than adding harness launches. No production compiler passes, caches, instrumentation or retained representations changed. No consequential structural performance finding. Prior 152-case preflight establishes benchmark validity, not timing equivalence. No builds or measurements run; cumulative performance qualification remains Phase 14. **Clean.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.
