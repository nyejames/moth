# AUD-0089: Syntax activation Phase 0 tests

- State: `complete`
- Kind: `Tests`
- Area: `feature.syntax_activation_baseline` - no-loss ledger, exact runtime/publication/target controls and fixture witness gaps.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `c62a51bbd71ae63bf8848949d01a93bb9cc2b57c`; official Darwin arm64, Rust 1.99.0, Node 24.21.0. The confirmed Wire/Route handoff is accepted. Phase 0 focused tests and matched baselines ran before inspection. No grammar or capability was enabled.

## Reviewed boundary

Manifest, ordered runner list, suite audit, exact targets/profile blocks and former-case dispositions agree. Imported callable sharing reaches runtime, folded collection sharing is observed in required const execution, and Wasm scalar success is distinct from target refusal. The overlays change only profile flags or use byte-identical stronger witnesses.

## Findings

- `AUD-0089-F01`: Preserve the Stage 4 resolved stored-helper refusal and the separate planned unused-storage check. A parser refusal or later read alone would not prove the completed-value contract.
- `AUD-0089-F02`: Use the exhaustive nested match unit witness, not the sequential `choice_nested_match_flow`; pin inner outcomes, later outer arm, fallback and malformed recovery separately.
- `AUD-0089-F03`: Carry forward exact `before=1 after=2` for stronger H3 in both profiles, paired with H1's live later observer and rejection. A plain `2` cannot detect over-rejection of forwarded last use.
- `AUD-0089-F04`: The inventory now includes embedded MON writer inputs/round-trip and the raw token-shaped HTML artifact control. Translation must not rewrite quoted data or JS/WAT export spelling.

The [migration ledger](../../evidence/syntax-activation-baseline.md#no-loss-migration-ledger) records the corrected dispositions. These are Phase 0 controls, not execution of migrated grammar or a full feature matrix.

Independent verification rechecked all corrected stage owners and pinned witnesses and reran the stored collection projection refusal (2/2).
