# AUD-0063: Lappet crate redundancy

- State: `complete`
- Kind: `redundancy`
- Area: `crates.lappet` - Lappet runtime, embedding and package crate production code under `crates/lappet/src/**`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. The worktree HEAD (bd57466e) differs from 4d054da6 only in audit documentation; git diff 4d054da6..HEAD over crates/ and src/ is empty. The pinned Wasmtime 50.0.1 source is not in the local Cargo registry, so Wasmtime API claims rest on crates/lappet/docs/wasmtime-integration.md, which records them against that release.`

## What was inspected

Production code, read in full:

- `crates/lappet/Cargo.toml`, `crates/lappet/src/lib.rs`
- `crates/lappet/src/runtime/mod.rs`, `engine.rs`, `module.rs`, `limits.rs`, `kind.rs`, `context.rs`, `error.rs`, `fault.rs`, `imports.rs`, `staging.rs`, `resource.rs`, `instance.rs`

Caller evidence only, not audited: `crates/lappet/src/runtime/tests/staging_tests.rs`, `staged_text_tests.rs`, `resource_tests.rs` (kind-bound compile-fail checks), `context_tests.rs` (the `ContextValue` ambiguity check), plus repository-wide searches for every crate-private item named below (`restore`, `len`, `insert_resource`, `ContextValue`, `HostStateBound`, `Kind::Context`, `StagingError`, `define`). `crates/moth-cli/Cargo.toml` and `xtask/src/feature_matrix.rs` were read for the Lappet dependency edge only.

## Authorities read

- `AGENTS.md`, `crates/lappet/AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `crates/lappet/docs/design.md`: `Users and workspace dependencies`, `Instances, resources and scheduling`, `Capabilities and failures`
- `crates/lappet/docs/host-resources.md` (full)
- `crates/lappet/docs/host-abi.md`: `Staging table`, `Resource table` and the fault list
- `crates/lappet/docs/wasmtime-integration.md`: the host-import, `Caller`, `Memory` and resource-control notes
- `crates/lappet/roadmap.md`: `Current state`, `Sequence`, `Waiting on main`, `Open decisions`, `Working rules`, milestones 3 and 4

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`, `docs/roadmap/completed_audits_log.md`, `docs/roadmap/open-audit-findings.md`: no earlier Lappet audit. No closed report covers this area.
- `docs/bug-reports.md`: no Lappet, Wasmtime, staging or resource-table entry.
- `docs/roadmap/plans/`: no `lappet-` plan exists. The Lappet roadmap has no startable milestone. Milestones 6 and 7 (Core conformance, real Moth applications and host adapters) are gated and will build on the crate-private instance surface. Neither finding below is owned by those milestones, and neither fix changes an accepted contract they depend on.

## Findings

### AUD-0063-F01: The staged-text take restores an entry that the resulting fault always clears

- State: `candidate`
- Kind: `redundancy`
- Verification: confirmed with correction - the double length check, hand-written range check and `restore` branch are as cited, every take-import error unwinds to `invoke` (which quarantines and clears the table) or to a failed instantiation (which drops the store), and `len` and `restore` have no other production caller; added that `crates/lappet/roadmap.md` milestone 4 Phase 1 progress text ("keeps a failed take") records the current behaviour and would need its delivered-status line updated by the fix.

#### Evidence

`crates/lappet/src/runtime/imports.rs:170-213` (`copy_staged_text`) carries several layers that exist only so a failed take leaves its staging entry in place:

- `imports.rs:179-186` reads the entry length through `StagingTable::len` (`staging.rs:76`) and compares it with the guest length. `StagingTable::take` (`staging.rs:86-102`) then compares the same length a second time.
- `imports.rs:188-198` computes the destination range against `memory.data_size` by hand before taking, "so a rejected destination leaves the entry" (`imports.rs:200`).
- `imports.rs:208-210` handles a failure of `memory.write` after that check by calling `StagingTable::restore` (`staging.rs:103-108`), which re-inserts the bytes and debug-asserts the ticket was not live.

A failed take can never be observed with its entry intact. Every error returned from the take import is a `BoundaryFault` (`imports.rs:177-210`, `imports.rs:215-225`). It unwinds the guest and comes back to one of two places:

- `Instance::invoke` (`instance.rs:202-205`), which calls `quarantine` (`instance.rs:452-455`). Quarantine runs `staging.clear()`.
- `PreparedModule::instantiate` (`instance.rs:106-109`), where the start function failed. The store and its staging table are dropped and no instance is returned.

The test `staged_text_tests.rs::a_bad_take_quarantines_and_clears_the_table` asserts exactly this: after every bad take the table is empty. `crates/lappet/docs/host-abi.md` (`Staging table`) says "A failed take is a boundary fault" and "Fault handling and teardown clear the table". It sets no rule that a failed take preserves the entry. That rule appears only in the file header at `staging.rs:5`.

`memory.write` at `imports.rs:208` also cannot fail after the explicit check. Nothing between `imports.rs:192` and `imports.rs:208` runs guest code, shared memories are not compiled into the dependency (`engine.rs:127-134`) and a Wasm memory cannot shrink. So the `restore` branch is unreachable as well as unobservable.

`StagingTable::restore` and `StagingTable::len` have no production caller other than `copy_staged_text` (repository-wide search). Their only other use is the unit test `staging_tests.rs::a_taken_entry_can_be_restored_without_a_second_copy_living_beside_it`.

#### Counter-explanation tested

- *Defence in depth if Wasmtime's write behaviour changes.* `crates/lappet/docs/wasmtime-integration.md` records that `Memory::write` is a bounds-checked copy that does not partially modify memory. Even if it failed, the fault still quarantines and clears the table, so the restore would still be invisible.
- *A future recovery profile may keep instances alive after a boundary fault.* `crates/lappet/docs/host-resources.md` (`Strict first`) calls that future design with its own approved contract. Keeping a restore path for it is speculative scaffolding under `AGENTS.md`.
- *The pre-check keeps fault classification stable.* That part holds. Today a wrong length is reported before an out-of-range destination. The simpler shape below can keep that order with one length comparison.

#### Violated contract or cost

`AGENTS.md`: "Does the code you're about to write need to exist at all?" and "Avoid speculative extension points". The redundancy checklist covers defensive cases kept for unreachable behaviour. The cost is about 25 lines of staging and import logic, one table method pair (`len` and `restore`) and one unit test that maintain an invariant nothing can observe. The comment at `imports.rs:200-202` explains a copy-avoidance dance that only exists because of the restore requirement. No speedup is claimed.

#### Root owner

`crates/lappet/src/runtime/imports.rs` (`copy_staged_text`) and `crates/lappet/src/runtime/staging.rs` (`len`, `restore`, the file-header claim).

#### Suggested correction

Non-authorising. Take the entry first with `StagingTable::take(ticket, length)`, which already rejects an unknown ticket or a wrong length. Then write it with one bounds-checked `memory.write`, or copy into the range from `Memory::data_mut` with `get_mut`, and map a failure to `DestinationOutOfBounds`. Delete `StagingTable::len`, `StagingTable::restore`, the hand-written range check, the restore test and the `staging.rs:5` claim, and update the milestone 4 Phase 1 progress note in `crates/lappet/roadmap.md` that says the table "keeps a failed take". If the review wants an out-of-range destination with a wrong length to keep reporting `WrongLength`, keep the length comparison inside `take` and only reorder the destination check.

#### Fix scope and preserved invariants

Lappet runtime only. Preserve the fault variants and their quarantine, a consumed ticket on success, a cleared table after any fault, no partial write to guest memory on failure, and a single copy into guest memory.

#### Required validation

`cargo test -p lappet --features runtime` filtered to staging and staged text, under both optimisation levels (the fixtures already parameterise them). Confirm `a_bad_take_quarantines_and_clears_the_table`, `taking_one_ticket_twice_is_a_boundary_fault` and `staged_text_is_copied_and_the_ticket_is_consumed` still pass.

#### Linked findings

AUD-0064-F02 (the `StagingError` mapping in the same function).

### AUD-0063-F02: The instance-kind thread bound is written out in three parallel mechanisms

- State: `candidate`
- Kind: `redundancy`
- Verification: confirmed (2026-12, independent verifier) - `InstanceKind::Context`, both `downcast_context` bodies, `ContextValue`, the two identical `ResourceTable::insert` impls and the two identical `Instance::insert_resource` blocks are as cited, `Erased::as_any_mut` already downcasts generically for any `Kind::Object`, and `host-resources.md` says the kinds differ only in the thread bound.

#### Evidence

`crates/lappet/docs/host-resources.md` (`Instance kinds and threads`) says both kinds "share one implementation of the table, the access rules and the fault handling. They differ only in the thread bound on stored values." The crate encodes that one per-kind bound three ways:

1. **Resource values.** `InstanceKind::Object` (`kind.rs:29`) is `dyn Erased + Send` or `dyn Erased`. Insertion then repeats the coercion per kind. `ResourceTable` has two inherent `insert` impls with identical bodies (`resource.rs:313-331`) that forward to `insert_boxed` (`resource.rs:240`). `Instance` has two more impl blocks with identical `insert_resource` bodies (`instance.rs:517-537`).
2. **Context values.** A second associated type, `InstanceKind::Context` (`kind.rs:32`), is `dyn Any + Send` or `dyn Any`. It needs a per-kind `downcast_context` method (`kind.rs:36-55`), whose comment says "the two bodies can't be written once" (`kind.rs:34-35`). A separate conversion trait, `ContextValue<Kind>` (`context.rs:21-35`), has one blanket impl per kind.
3. **Host state.** A third trait, `HostStateBound<Kind>` (`kind.rs:61-65`), repeats the same `Send` / `'static` split as a marker.

The two-erasure split is the part that does not need to exist. `Erased` (`resource.rs:119-137`) already supplies `as_any_mut` for any `Object: ?Sized + Erased`. `ResourceTable::get_mut` (`resource.rs:200-206`) and `PreparedAccess::exclusive` (`resource.rs:406-414`) already downcast generically through it. A context slot stored as `Box<Kind::Object>` could downcast the same way. Then `Kind::Context` and both `downcast_context` bodies disappear, and the comment that they "can't be written once" stops being true.

The same move removes the duplicated insert impls. One conversion trait, the current `ContextValue<Kind>` renamed and returning `Box<Kind::Object>`, would serve both context and resources. With it, one generic `Instance::insert_resource<T: ThatTrait<Kind>>` could call `insert_boxed` directly. That replaces two `ResourceTable::insert` impls and two `Instance` impl blocks.

#### Counter-explanation tested

- *Rust cannot coerce `Box<T>` to `Box<Kind::Object>` generically.* That is true, which is why one per-kind conversion trait must remain. The finding keeps exactly one such trait. It removes the second erasure scheme and the duplicate insert impls that each re-derive the coercion.
- *Context and resources are different roles, so different object types document the difference.* The roles differ in ownership and lifecycle (`host-resources.md`, `Two roles`), not in erasure or thread bound. Both slots store an owned type-erased value under the kind's `Send` rule and downcast on use. `HostContext` and `ResourceTable` would remain separate owners.
- *The compile-fail tests pin the current traits.* `resource_tests.rs:200-228` and `context_tests.rs:325-336` check that a non-`Send` value is refused by a sendable instance. A single conversion trait gives the same rejection, and only the tests' trait names change.
- *`HostStateBound` has no conversion and could stay.* That is acceptable. Folding it into the same trait is optional and is not required for the main saving.

#### Violated contract or cost

`host-resources.md`: "They differ only in the thread bound on stored values." `AGENTS.md`: "Keep one owner for each fact and rule." A reader has to cross-check two associated types, two conversion paths, four insert bodies and two downcast bodies to confirm they encode one rule. A future bound change, such as an extra auto-trait requirement for sendable instances, has to be repeated in each mechanism.

#### Root owner

`crates/lappet/src/runtime/kind.rs`, with the consumers in `context.rs`, `resource.rs` and `instance.rs`.

#### Suggested correction

Non-authorising. Drop `InstanceKind::Context` and `downcast_context`. Store context as `Option<Box<Kind::Object>>` and downcast through `Erased::as_any_mut`, keeping the existing `Box`-versus-contents care at `resource.rs:175-180`. Rename `ContextValue` to a kind-value trait returning `Box<Kind::Object>`, and use it for both `HostContext::new` and one generic `Instance::insert_resource`. Make `ResourceTable` expose `insert_boxed` (renamed) and delete its two per-kind `insert` impls.

#### Fix scope and preserved invariants

Lappet runtime only. Preserve the following:

- A sendable instance refuses non-`Send` resources, context and host state at compile time.
- A thread-bound instance is neither `Send` nor `Sync`.
- One process-wide token generator.
- The typed `ContextFault::Missing` and `ContextFault::WrongType` outcomes.
- A downcast must reach the stored value, not the `Box`, because `Box<dyn Erased>` itself implements `Erased`.

#### Required validation

`cargo test -p lappet --features runtime`, including the compile-fail check `a_sendable_instance_rejects_a_resource_that_is_not_send` and the context-kind tests. `cargo clippy -p lappet --features runtime`.

#### Linked findings

None.

## Checked and clean

- **Engine and module wrappers** (`engine.rs`, `module.rs`): `CompiledModule::new` and `wasmtime()` and `RuntimeEngine::wasmtime()` keep Wasmtime types out of the public API (`mod.rs:43-44`). `with_epoch_interruption` and `EpochInterruption` are a crate-private measurement knob behind the one published constructor, and the roadmap's retained policy measurements use it. Kept.
- **Limits** (`limits.rs`): `check_module` and `store_limits` both read `InstanceLimits`, which is the single owner. The up-front check exists because Wasmtime reports limiter denial at instantiation as untyped text (`limits.rs:3-5`). Not duplicated.
- **Error constructors** (`error.rs:184-204`): `engine_configuration`, `invalid_module` and `limit_before_entry` each have one caller but name the boxing of the Wasmtime source. Too small to file.
- **Fault classification** (`fault.rs`): `run_host_import` encodes typed faults and `classify_guest_failure` decodes them. These are two halves of one round trip, not two classifiers. The second unwind guard is documented design (`wasmtime-integration.md`).
- **Context movement** (`instance.rs:275-290`, `context.rs`): `take` and `restore` on `HostContext` serve the single move-in and move-out point. The left-over-context check guards a panic unwinding out of Wasmtime past `with_context`, so it is reachable in principle. `downcast_slot` is shared by `HostContext::get_mut` and `CallContext::require`. Kept.
- **Call entry points** (`instance.rs:148-268`): `call`, `call_with_context`, `call_with_token` and `call_scoped` each add one distinct step (deadline, context, pre-entry token check, scope protocol) over the private `invoke`. Each has test callers and no duplicated body.
- **Scope driver memory access** (`instance.rs:368-428`): `read_span` checks the range before allocating, and `read_memory` re-checks through Wasmtime. The explicit check is justified so a wild guest length cannot size a host buffer. Not filed.
- **Resource table** (`resource.rs`): embedder operations (`get`, `get_mut`, `close`) and carrier operations (`check_argument`, `with_access`) intentionally differ in failure lane (`ResourceError` versus `BoundaryFault`, per `host-resources.md`). They share `live_typed` and the recorded `TypeId` check, and are not duplicates. The explicit ascending `Drop` is a documented contract, not a reliance on `BTreeMap` drop order. Kept.
- **ABI names** (`imports.rs:135-138`, `instance.rs:502-515`): the reserved `moth-abi-v1` names and the frame layout have no second definition in the repository. `design.md` defers moving them to `moth-host` until there is a compiler consumer.
- **Workspace edge**: `crates/moth-cli` depends on `lappet` without using it, as `design.md` (`Users and workspace dependencies`) and roadmap milestone 1 document. Not filed.

## Limitations

- Static inspection only. No build, test, Clippy or dead-code report ran, so unreachability claims rest on call-graph search and the documented Wasmtime behaviour, not on compiler output.
- The pinned Wasmtime 50.0.1 source was not available locally.
- `crates/lappet/src/runtime/tests/**` was read only as caller evidence. Its own redundancy was not audited.
- The crate has no package-manager code yet, so `crates.lappet` coverage is the runtime module only.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited `path:line` for F01 and F02 in `crates/lappet/src/runtime/`, traced every call path that can run the take import (`invoke`, `call_scoped`, start-function instantiation), searched the crate for every caller of `len`, `restore`, `insert`, `insert_resource`, `ContextValue`, `downcast_context` and `HostStateBound`, and checked `crates/lappet/docs/host-abi.md`, `host-resources.md`, `crates/lappet/roadmap.md` and `docs/bug-reports.md` for contracts, planned work or duplicates.
- Result: 1 confirmed (F02), 1 confirmed with correction (F01 roadmap progress note), 0 rejected.
- Limitation: static verification only. No build, Clippy or test was run, and the pinned Wasmtime 50.0.1 source was not checked.
