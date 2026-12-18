# AUD-0081: Wiring Phase 2 redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `feature.wiring_retirement_cutover` - Retired production and fixture paths; surviving call, HIR and target owners.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `b34c4107072f6d1eb2cd1fec83d2df57bef05122` on `feature/wiring-official-handoff`. The no-pruning handoff gate passed. The [Phase 2 checkpoint](../../evidence/wiring-removal-baseline.md#phase-2-official-worktree-verification) records the post-correction gate separately.

## What was inspected

Stage 2 type/name binding, AST argument slots and constructor completion, canonical and generated signature projection, HIR choice traversal, borrow and Wasm target checks. Searched the package/fixture inventory, diagnostic catalogue and live names alongside the [Redundancy checklist](../../audit-kinds/redundancy.md) and [Phase 1 report](./AUD-0074-wiring-removal-redundancy.md).

## Findings

### AUD-0081-F01: Remove the retired identity from the moved borrow case

- State: `closed`
- Evidence: the canonical case ID moved, but its `input/@config.moth` still gave bootstrap the old Wiring project name. This was active project metadata, not a registration or historical label.
- Resolution: use the new case ID as the project name. Keep the config so the runner still uses the directory-build lane. Independent verification checked that only the identity changed. The focused HTML run retained exactly one `MOTH-BORROW-0003` at `input/@entry.moth:7`.

## Checked and clean

No active `RouteConstruct`, `parse_route_capture_arguments`, `wire_argument_origin_is_eligible` or `validate_wasm_constructor_routes` remains. The shared argument-slot router, canonical signature publication and ordinary `VariantConstruct` still have their normal consumers. URL routes, export routes and borrow provenance name different contracts and remain.

## Limitations

Traced changed owners and direct consumers, not every compiler helper or target lane.
