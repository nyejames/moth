# Compiler handoff for native Wasm embedding

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Queued | None | Structured Wasm lowering, result and aggregate support, validated physical plans | Inventory the native ABI prerequisites against emitted artefacts |

Deliver a real package through `BuildContext::compile_wasm`. The
[native host ABI](../../developer-docs/memory-management/native-host-abi/native-host-abi.mtf)
owns physical signatures, helper names and the manifest. The
[Lappet design](../../../crates/lappet/docs/design.md) owns native execution.
Work through public compiler services. Keep the runtime out of the compiler.

## 1. Establish the compiler boundary

- [ ] Refresh every item under "Compiler prerequisites" in the native ABI.
  Trace `src/builder/{compiled_project,host_requirements,host_conversion}.rs`,
  `moth-host` and the delivered shared lowerer. Reuse verified producers
  and assign every gap before coding. Reconcile host context and opaque
  resource parameter descriptors with the runtime owner before enabling them.
- [ ] Select concrete public facade functions explicitly. Keep selected
  callable roots separate from static entry metadata and dormant starts.
  Reject unsupported signatures and duplicate names before emission.
  Include generated calls, required imports and lifecycle roots in link,
  lifetime, target and physical planning in that order. Require proof
  for synchronous callbacks. Custom registration cannot certify itself.

## 2. Emit a usable package

- [ ] Lower canonical host imports, ordered export results, fallible frames,
  builtin errors, resource parameters, staged text, call scopes and the
  reserved assertion helper. Consume validated boundary storage and cleanup
  plans. Preserve the restricted profile in both directions. No arbitrary
  record, collection, callback or resource result crosses the boundary.
- [ ] Emit selected wrappers without a Wasm start section and return
  the matching immutable host manifest alongside the bytes. Include only
  reachable requirements. Keep the output writer's manifest separate.
  Reject an unsupported capability before publishing partial output.
- [ ] Extend the public builder fixture with a real Moth package. Verify
  emitted imports, exports, frame and helper signatures, unused imports,
  profile parity and rejection of unsupported shapes. Keep a genuine
  unsupported-target control when replacing the current refusal.

## 3. Hand off to application integration

- [ ] Supply the actual compiler output for manifest preflight and document
  the selected public API and remaining adapter gaps.
- [ ] Record the following acceptance workloads with the runtime owner.
  Lappet milestone 7 owns their execution after its independent package,
  readiness and adapter gates. No trait composition, generic const functions
  or production engine dependency is required for the first run.

**Game.** Invoke one synchronous placement export with scoped host state.
Keep Rust context host-only. A narrow import returns an optional distance
with invalid inputs on a distinct error path. Stage the effect and grant
consumption with the host. Commit once on success. Check rejection after
staging and discard on fault. Remove a neighbour and restore into a fresh
instance. Rebind without replaying creation. Compare the saved rate,
next settlement and effect count with uninterrupted play. Change the
gameplay rule without changing the host exports.

**Server.** Call a selected handler for successive isolated requests.
Exercise declared failure, rejected input, binding fault and trap.
Demonstrate context release, quarantine after faults and clean teardown.
Never retain a guest closure or re-enter a live call.

Measure calls, bytes and native work for idle and batch workloads before
proposing bulk transfer. Keep sets native where possible. Compiler-free
distribution, persistent caches and wider ABI families need separate
decisions.

## Final Slice review

- [ ] Trace both workloads through package selection, emission and manifest
  preflight. Compare the emitted signatures with the native ABI. Record
  unsupported shapes and leave execution and teardown with Lappet.
- [ ] Run the applicable compiler, SDK, Wasm and documentation gates under
  the [validation policy](../../developer-docs/style-guide/validation.mtf).
  Update the compiler handoff, builder references and progress. Retire
  this plan and its roadmap entry together when the handoff passes.
