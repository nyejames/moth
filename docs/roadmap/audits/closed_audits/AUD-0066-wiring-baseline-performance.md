# AUD-0066: Wiring baseline performance

- State: `complete`
- Kind: `Performance`
- Area: `feature.wiring_retirement_baseline` - repeatable pre-removal frontend cost samples and unchanged ordinary-call, constructor and target comparators.
- Coverage: `partial`
- Reviewed: 2026-12
- Baseline: `8733287c0cdcce49cdb9fbe12489db56bcac1426`; 102/102 Wiring target expectations on the live pre-removal compiler.

## What was inspected

All 36 probe captures across six fixture inputs, toolchain pin, Cargo features and application profile, `data_layout_memory_probe.rs`, `benchmarking/frontend.rs`, ordinary call parsing and the separate HTML target validation handoff. Matched the recorded five-sample medians, ranges and peak deltas after excluding all warm-ups.

## Authorities and current work

[Performance checklist](../../audit-kinds/performance.md), [validation guide](../../../developer-docs/style-guide/validation.mtf), [removal plan](../../plans/remove-wiring.md) and [baseline](../../evidence/wiring-removal-baseline.md).

## Findings

### AUD-0066-F01: Describe the probe boundary and bytes precisely

- State: `closed`
- Evidence: “does not emit Wasm” did not explain why the frontend probe accepts a Wasm-negative fixture. The target validator also gates a validation-only run before emission. The peak is an allocator high-water delta, not RSS, cumulative allocation or owner-attributed retention.
- Owner and correction: the baseline states that samples include bootstrap and instrumented frontend work but exclude target validation/emission. Preserve the actual setup and compare each unchanged fixture only with itself.
- Verification: an independent reviewer recomputed the ordinary-call samples: median 26.277 ms, range 25.078–27.075 ms and 640862 bytes peak live-byte delta. Traced the probe return before target validation.

## Checked and clean

The ordinary argument path still tests contract kinds, but its ordinary inputs do not enter the Wire-origin lookup. The Wasm Route walk is outside these samples. Neither observation establishes a speedup.

## Limitations

No revised compiler, target-validation measurement, emitted size, runtime or merge-performance claim.
