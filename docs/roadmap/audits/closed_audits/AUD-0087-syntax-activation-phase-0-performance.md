# AUD-0087: Syntax activation Phase 0 performance

- State: `complete`
- Kind: `Performance`
- Area: `feature.syntax_activation_baseline` - matched activation performance, allocation and artifact baselines.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `c62a51bbd71ae63bf8848949d01a93bb9cc2b57c`; official Darwin arm64, Rust 1.99.0, Node 24.21.0. The confirmed Wire/Route handoff is accepted. Phase 0 focused tests and matched baselines ran before inspection. No grammar or capability was enabled.

## Reviewed boundary

Eleven frontend cohorts; unchanged input scale, four Rayon threads, one warmup and five serial samples. Probe retention stops at the canonical frontend. Ten independently built release HTML artifacts match the historical bytes. Retained/live/peak/drop counts are allocator proxies, not RSS or per-owner attribution. Non-interleaved timings on one host do not show speedup.

## Finding

- `AUD-0087-F01`: The original malformed cohorts enumerated different parent directories (10,506 vs 11,169 allocator calls). The corrected same-directory capture uses the byte-identical sole source, interleaves the two retained binaries and leaves result files outside the input root. All ten measured samples report 10,128 successful allocation/reallocation calls, one source diagnosis and no artifact. The official median is 11.860 ms. The first captures are retained but not used for this comparison.

See the [measured cohorts](../../evidence/syntax-activation-baseline.md#matched-local-measurements). No optimizer change, runtime measurement or cross-host claim.

Independent verification repeated one isolated pair and reproduced 10,128 allocator calls on each.
