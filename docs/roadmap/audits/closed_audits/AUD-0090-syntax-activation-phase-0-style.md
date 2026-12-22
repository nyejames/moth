# AUD-0090: Syntax activation Phase 0 style

- State: `complete`
- Kind: `Style`
- Area: `feature.syntax_activation_baseline` - scope, reuse and mechanical handoffs in the Phase 0 evidence and four sampled paths.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `c62a51bbd71ae63bf8848949d01a93bb9cc2b57c`; official Darwin arm64, Rust 1.99.0, Node 24.21.0. The confirmed Wire/Route handoff is accepted. Phase 0 focused tests and matched baselines ran before inspection. No grammar or capability was enabled.

## Findings

- `AUD-0090-F01`: The declaration-only capacity shorthand directly calls the curly literal builder. Mark that adapter and context for removal with 4E. Keep the ordinary typed receiver boundary, shared operand parser and ready/deferred work.
- `AUD-0090-F02`: Consumer-local TIR rebuild is shared; ordinary folded constant publication and the owned runtime handoff are different outcomes. The [owner trace](../../evidence/syntax-activation-baseline.md#four-source-to-consumer-traces) now separates them. The imported CSS wrapper and stored decorator re-export output controls were replayed on both targets.

No general state or parsing facade is justified by these traces. Scope is the four sampled consumers and migration decisions, not a repository-wide style sweep.

Independent verification confirmed the direct shorthand caller and the distinct HIR path and reran the CSS slot control (2/2).
