# AUD-0080: Wiring Phase 2 performance

- State: `complete`
- Kind: `Performance`
- Area: `feature.wiring_retirement_cutover` - Common-call and choice argument work plus the three comparable frontend probes.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `b34c4107072f6d1eb2cd1fec83d2df57bef05122` on `feature/wiring-official-handoff`. The no-pruning handoff gate passed. The [Phase 2 checkpoint](../../evidence/wiring-removal-baseline.md#phase-2-official-worktree-verification) records the post-correction gate separately.

## What was inspected

Common ready and retained call arguments, ordinary choice completion, signature projection and the shared reachable-target walk. Used the [Performance checklist](../../audit-kinds/performance.md), the [Phase 0 method](../../evidence/wiring-removal-baseline.md#comparable-frontend-timing) and [AUD-0073](./AUD-0073-wiring-removal-performance.md).

## Checked and clean

Only a genuine numeric deferral promotes a ready argument vector. The parser retains the slot and fragments for completion, choice finishing retains one payload view and interface projection no longer transports future inputs. Wasm target validation has no constructor-route pass. The closeout's typed receiver entry delegates to the same parser with the same inputs; it does not add a pass or alter retention.

Replayed `cargo build --locked --quiet -p moth --bin data_layout_memory_probe --features detailed_timers,data_layout_memory_probe` on the baseline above. For each unchanged input ran `RAYON_NUM_THREADS=4 target/debug/data_layout_memory_probe tests/cases/<id>/input`, one warm-up then five measured fresh processes. All three inputs reported frontend success. Rust 1.99.0, Darwin arm64.

| Input | Median ms (min–max) | Median peak live-byte delta |
|---|---:|---:|
| `ordinary_calls_release_runtime_success` | 23.982 (23.694–25.206) | 639,564 B |
| `choice_payload_constructor_named_success` | 23.668 (23.324–24.248) | 653,643 B |
| `html_wasm_reachable_generic_runtime_value_unsupported` | 22.839 (21.884–23.187) | 651,180 B |

No sampled regression. All ranges overlap the final Phase 1 samples. Neither that overlap nor the allocator-peak difference attributes a speed or memory change to a specific owner.

## Limitations

These small instrumented dev runs include bootstrap and the frontend, not target validation, emission, native runtime, scaling or RSS. The Wasm-named input does not exercise the removed scan. Raw samples remain local.
