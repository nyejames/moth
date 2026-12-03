# AUD-0064: Lappet crate style

- State: `complete`
- Kind: `style`
- Area: `crates.lappet` - Lappet runtime, embedding and package crate production code under `crates/lappet/src/**`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. The worktree HEAD (bd57466e) differs from 4d054da6 only in audit documentation; git diff 4d054da6..HEAD over crates/ and src/ is empty. No rustfmt or Clippy run, so formatting and lint state are unverified.`

## What was inspected

Production code, read in full, with one normal path and the error paths of each principal API followed:

- `crates/lappet/Cargo.toml`, `crates/lappet/src/lib.rs`
- `crates/lappet/src/runtime/mod.rs`: module map, visibility policy and the crate-wide `dead_code` expectation
- `engine.rs`: `RuntimeEngine::new`, `compile_module`, `engine_config`
- `module.rs`, `limits.rs`: `check_module`, `store_limits`, `exceeds`
- `kind.rs`, `context.rs`: `HostContext`, `CallContext`, `downcast_slot`
- `error.rs`: every variant, `Display` and `source`
- `fault.rs`: `run_host_import`, `classify_guest_failure`, `panic_message`
- `imports.rs`: `HostImports::define`, `prepare`, `classify_import_failure`, `install_staged_text_take`, `copy_staged_text`, `boundary_from_staging`
- `staging.rs`: the whole `StagingTable` API
- `resource.rs`: tokens, `Erased`, embedder and carrier operations, `with_access`, `PreparedAccess`, `Drop`, token issue
- `instance.rs`: `instantiate`, `call`, `invoke`, `with_context`, `call_with_token`, `call_scoped`, `drive_scope`, `drive_open_scope`, `read_span`, quarantine and the resource and staging accessors

Caller evidence only, not audited: every `HostImports::define` call site under `crates/lappet/src/runtime/tests/` (25 sites in 9 files, notably `staged_text_tests.rs`, `access_tests.rs`, `context_tests.rs` and `scope_tests.rs`), and `staging_tests.rs` for `StagingError` use.

## Authorities read

- `AGENTS.md`, `crates/lappet/AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/style.md`
- `crates/lappet/docs/design.md`: `Instances, resources and scheduling`, `Capabilities and failures`
- `crates/lappet/docs/host-resources.md` (full), including `What a host function receives`
- `crates/lappet/docs/host-abi.md`: `Staging table` and `Resource table`
- `crates/lappet/docs/wasmtime-integration.md`: host-import and memory notes
- `crates/lappet/roadmap.md`: `Current state`, `Sequence`, `Open decisions`, milestone 3 including its `Decision` paragraph

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`, `docs/roadmap/completed_audits_log.md`, `docs/roadmap/open-audit-findings.md`: no earlier Lappet audit and no closed report for this area.
- `docs/bug-reports.md`: no Lappet entry.
- No `lappet-` plan exists. Milestones 6 and 7 are gated. The roadmap's milestone 3 `Decision` and `host-resources.md` already accept that host functions see resources and context "through one view of the running call". AUD-0064-F01 is consistent with that accepted shape and does not choose the adapter API.
- AUD-0063 (Redundancy, same area) was run alongside this audit. AUD-0064-F02 is linked to AUD-0063-F01.

## Findings

### AUD-0064-F01: Raw host functions take seven positional parameters, five of them pieces of one store view

- State: `candidate`
- Kind: `style`
- Verification: confirmed with correction - the seven-parameter callback, the five-way `StoreData` split and the accepted one-call-view direction check out, but all 25 `define` call sites are test fixtures under `src/runtime/tests/` (`define` has no production caller yet), and 12 closure lines name `_limits` (the rest use bare `_`), not 17; the evidence and cost now say so.

#### Evidence

`crates/lappet/src/runtime/imports.rs:54-62` gives the host-function callback this signature:

```rust
impl Fn(
    &mut HostState,
    &mut StagingTable,
    &InstanceLimits,
    &ResourceTable<Kind::Object>,
    &mut CallContext<'_, Kind>,
    &[Val],
    &mut [Val],
) -> Result<(), ErrorSource>
```

`imports.rs:77-89` splits `StoreData` into five borrows to call it. The five values share one purpose and lifetime: one host import's view of its instance. `&InstanceLimits` is there only so a callback can call `StagingTable::stage(bytes, limits)`, as in `staged_text_tests.rs:38-40` and `boundary_measurements.rs:125`. `Instance::stage_text` (`instance.rs:441-444`) already binds the same pair for embedder code.

All 25 `define` call sites spell every position. They are all test fixtures under `crates/lappet/src/runtime/tests/`, because `define` has no production caller until the adapter milestone. Twelve closure lines name `_limits` among their placeholders and others use bare `_` positions, for example `staged_text_tests.rs:52` and `boundary_measurements.rs:156`. A reader has to count positions to see which store piece a closure uses. Adding or removing any store piece edits every call site.

The accepted design already names the intended shape. `crates/lappet/docs/host-resources.md` (`What a host function receives`) says host functions reach resources and context "through one view of the running call". `instance.rs:10-12` and the milestone 3 `Decision` in `crates/lappet/roadmap.md` repeat that adapters "will see those through one call view".

#### Counter-explanation tested

- *The milestone 7 adapters will replace this signature anyway.* The adapters build on `define` (`imports.rs:3-5`, `mod.rs:39-41`). A positional seven-argument callback is the shape each adapter arm would otherwise inherit. Grouping the store borrows now follows the accepted direction and does not pick the public `HostCall` API, which stays the adapters' decision.
- *Separate parameters make each borrow's mutability explicit.* A small struct with typed fields keeps that explicit (`&mut` staging, `&` resources) and lets one method bind staging to its limits.
- *The style guide warns against context structs that only hide dependencies.* These five values have one purpose and one lifetime, the current host import, which is the case the style guide recommends a context struct for. The Wasm arguments and results can stay separate parameters.

#### Violated contract or cost

`style-guide.mtf`, `Code style and organisation`: "Prefer context structs for state with a shared purpose and lifetime when they simplify genuinely repetitive parameter lists". Also `Avoid clever Rust` and `Readable Rust style`. The concrete cost is 25 test call sites with seven-position closures and coordinated edits whenever the store view changes. `InstanceLimits` is passed only to be handed straight back to `StagingTable`.

#### Root owner

`crates/lappet/src/runtime/imports.rs` (`HostImports::define`), with `StoreData` in `instance.rs`.

#### Suggested correction

Non-authorising. Introduce one crate-private call-view type built from `&mut StoreData` for one host import. It should carry host state, staging, resources and context, with a staging method that applies the instance limits. Pass it with the Wasm arguments and results, giving three parameters. Leave the public adapter view and its naming to the adapter milestone. Triage may choose to fold this into the first adapter slice rather than a standalone change.

#### Fix scope and preserved invariants

Lappet runtime only, crate-private. Preserve the following:

- A host import cannot re-enter the guest or insert or close resources.
- The live-ticket check runs before the host function.
- Panic capture stays in `run_host_import`.
- Context is reachable only through `CallContext`.
- The staging limits are read from `InstanceLimits`, not copied.

#### Required validation

`cargo test -p lappet --features runtime` (all `define` call sites move) and `cargo clippy -p lappet --features runtime --tests`.

#### Linked findings

None.

### AUD-0064-F02: One `StagingError` enum spans stage and take, forcing unreachable mappings

- State: `candidate`
- Kind: `style`
- Verification: confirmed (2026-12, independent verifier) - `stage` returns only the three limit variants, `len` and `take` only `UnknownTicket` and `WrongLength`, and `boundary_from_staging` maps the three stage-only variants to `UnknownTicket` behind the "A take never reports a stage-time limit" comment.

#### Evidence

`StagingError` (`crates/lappet/src/runtime/staging.rs:14-25`) mixes two disjoint failure sets:

- `stage` (`staging.rs:49-73`) returns only `EntryTooLarge`, `LiveBytesExceeded` and `TicketsExhausted`.
- `len` and `take` (`staging.rs:76-102`) return only `UnknownTicket` and `WrongLength`.

Each consumer must handle variants its operation never produces:

- `boundary_from_staging` (`imports.rs:215-225`) maps the three stage-only variants to `BoundaryFault::UnknownTicket`. Its comment says "A take never reports a stage-time limit" (`imports.rs:219`). The exhaustive match therefore contains a fabricated classification. If `take` ever gained a stage-type failure, it would be silently reported as an unknown ticket instead of failing to compile.
- `Instance::stage_text` (`instance.rs:441-444`) and the `define` callbacks that stage (`staged_text_tests.rs:38-40`) receive a type that advertises `UnknownTicket` and `WrongLength`, which `stage` cannot return.

#### Counter-explanation tested

- *One enum keeps the table's error surface small.* The two operations have different callers and different lanes: staging is a host fault per `host-abi.md`, and a bad take is a boundary fault. One enum hides that split instead of documenting it.
- *The fabricated arm is harmless because it is unreachable.* That is correct today. The cost is for readers, who must trust a comment instead of the type, and for safety, because a future change loses the exhaustiveness check.

#### Violated contract or cost

`style-guide.mtf`, `Avoid clever Rust`, prefers named types that are "harder to misuse". `audit-kinds/style.md` §2 asks for "meaningful enums for meaningful alternatives". The cost is an unreachable, misleading mapping at the boundary-fault classification point, and an error type at `stage_text` that does not describe the operation.

#### Root owner

`crates/lappet/src/runtime/staging.rs` (`StagingError`), consumed by `imports.rs` and `instance.rs`.

#### Suggested correction

Non-authorising. Split the enum so that `stage` returns a stage error with the three limit variants. `take` should return its own two-variant error, or `BoundaryFault` directly if triage prefers, since its two failures map one-to-one. Delete the fabricated arms in `boundary_from_staging`. If AUD-0063-F01 is fixed first, `len` disappears and only `take` needs the narrow type.

#### Fix scope and preserved invariants

Lappet runtime only. Preserve the following:

- An empty slice stages as ticket zero.
- Tickets are never reused.
- A failed stage stages nothing.
- A bad take reports the same `BoundaryFault` variants as today and quarantines.
- The staging table itself never quarantines.

#### Required validation

`cargo test -p lappet --features runtime` filtered to `staging` and `staged_text`. Update `staging_tests.rs` assertions to the split types.

#### Linked findings

AUD-0063-F01 (`copy_staged_text` is the main consumer).

## Checked and clean

- **Module map** (`lib.rs`, `runtime/mod.rs`): the module docs give the data flow in order, name the crate-private steps and justify the crate-wide `dead_code` expectation with a reason. The public surface (`RuntimeEngine`, `CompiledModule`, `InstanceLimits`, the error types) contains no Wasmtime type.
- **Engine policy** (`engine.rs:113-148`): one function sets every relied-on option, with grouped landmark comments. `NativeOptimisation` is an enum, not a flag.
- **Limits** (`limits.rs`): `check_module` reads as named steps. `exceeds` names the host-width rule. The `Default` doc matches the confirmed policy values in `design.md`.
- **Errors** (`error.rs`): variants are grouped by phase with landmark comments, each lane is a distinct enum and no message text is matched. `ExportArgument` exposes its fault through `source` while `BoundaryFault` shows it through `Display`. This difference is minor and not filed.
- **Fault boundary** (`fault.rs`): `run_host_import` uses a grouped match with commented arms. The second unwind guard and the unwind-safety reasoning are commented at the point of use. `classify_guest_failure` matches on typed `(trap, entry)` facts.
- **Take import decoding** (`imports.rs:140-168`): the three `expect` calls on `Val` carriers sit four lines below the signature that guarantees them, so the invariant is local. `func_new` follows the recorded policy in `wasmtime-integration.md`. Not filed.
- **Resource table** (`resource.rs`): embedder and carrier operations are separated by landmark comments. Every `expect` follows a recorded `TypeId` check. `PreparedAccess` documents that a mode or type mismatch is an adapter bug. Hand-written `Copy` and `PartialEq` impls on `ResourceToken` explain why a derive does not fit.
- **Instance flow** (`instance.rs`): `drive_scope` and `drive_open_scope` read as the protocol's steps, with the skip-close rule commented at the point of use. `read_span` checks the range before allocating, with a reason. `Deadline` is an enum rather than an `Option<u64>`. The file mixes the call-scope fixture driver and the shared ABI constants with instance ownership at 537 lines. Splitting it would need wider field visibility, and the shared memory-export convention is explained at `instance.rs:505-506`. Not filed.
- **Test-only state in production** (`instance.rs:121-137`, `212-215`, `486-489`): the `#[cfg(test)]` `deadline_installs` counter checks the one-deadline-per-scoped-call rule, which is hard to observe otherwise. Noted, not filed.

## Limitations

- Static inspection only. No rustfmt or Clippy run, so mechanical lint state is unverified.
- `crates/lappet/src/runtime/tests/**` was read only as caller evidence. Its style was not audited.
- The crate has no package-manager code yet, so coverage is the runtime module only.
- No part of this area is affected by the global exclusions (const execution, borrow checker, syntax migration).

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited `path:line` for F01 and F02 in `crates/lappet/src/runtime/`, counted every `define` call site and placeholder spelling across the crate, checked the `StagingError` producers and consumers, and checked `crates/lappet/docs/host-resources.md`, `host-abi.md`, `crates/lappet/roadmap.md` (milestone 3 decision and milestone 7 handoff) and `docs/bug-reports.md` for contracts, planned work or duplicates.
- Result: 1 confirmed (F02), 1 confirmed with correction (F01 call-site and placeholder counts, test-only callers), 0 rejected.
- Limitation: static verification only. No build, rustfmt, Clippy or test was run.
