# AUD-0088: Syntax activation Phase 0 redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `feature.syntax_activation_baseline` - boundary ownership and prospective deletion without a second path.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `c62a51bbd71ae63bf8848949d01a93bb9cc2b57c`; official Darwin arm64, Rust 1.99.0, Node 24.21.0. The confirmed Wire/Route handoff is accepted. Phase 0 focused tests and matched baselines ran before inspection. No grammar or capability was enabled.

## Checked and clean

No retired Wire/Route implementation or fixture registration in the sampled live paths. Typed and inferred curly literals use one operand engine, with separately assembled results; 2 can consolidate assembly under exercised callers. Head/body partitions can borrow in the current router (3); deleting the implicit layer graph now would break routing, so remove it with 4E. The Stage 2 bounded range, AST next-arm candidate, physical-line classifier, guard-aware scan and EOF opener labels do not all do equivalent work. Stage 4 callable preparation, folded transport and runtime borrow consume separate owned facts.

The [owner traces](../../evidence/syntax-activation-baseline.md#four-source-to-consumer-traces) distinguish removal with the replacement from bounded work under an Alpha caller. No new alternative parser, live-path changes or global duplication scan claimed.
