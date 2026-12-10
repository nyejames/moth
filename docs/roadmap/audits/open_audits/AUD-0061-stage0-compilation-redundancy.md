# AUD-0061: Stage 0 compilation redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `build.stage0.compilation` - Stage 0 module compilation scheduling and boundary publication in `src/build_system/create_project_modules/`: `compilation.rs`, `compilation/{canonical,deferred_check_only,single_file}.rs`, `compiled_boundary.rs`, `module_artifact_store.rs`, `generated_store.rs` and `config_boundary.rs`. Excludes discovery files (AUD-0043/0044), module inventory, graph, preparation and namespace files, and tests (caller evidence only).
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. The worktree HEAD is `bd57466e`, which adds documentation-only commits on top of `4d054da6`; `git diff 4d054da6 HEAD -- src` is empty. Dead-path claims rest on whole-repository `grep` of `src/`, `benches/`, `xtask/`, `crates/` and `tests/`, not on compilation with every feature combination.

## What was inspected

Read in full for this kind:

- `src/build_system/create_project_modules/compilation.rs` (3549 lines)
- `src/build_system/create_project_modules/compilation/canonical.rs`
- `src/build_system/create_project_modules/compilation/deferred_check_only.rs`
- `src/build_system/create_project_modules/compilation/single_file.rs`
- `src/build_system/create_project_modules/compiled_boundary.rs` (the `data_layout_memory_probe` metric field list at `:1306-1560` skimmed, not audited field by field)
- `src/build_system/create_project_modules/module_artifact_store.rs`
- `src/build_system/create_project_modules/generated_store.rs`
- `src/build_system/create_project_modules/config_boundary.rs`

Context read, not audited:

- `src/build_system/build.rs:85-145` (`append_prepared_failure`, `finalize_backend_failure`)
- `src/projects/html_project/moth_template/{compile.rs:298-316,bundle.rs:85-98}`, `src/compiler_frontend/single_source_compilation/moth_template.rs:140-150`
- `src/compiler_frontend/source/database.rs:1225-1290` (`discard_pending_span_builders_for_capacity_rejected_sources`, `adopt_pending_span_builders`, `finish`)
- `src/build_system/create_project_modules/source_loading.rs:255-345` (`SelectedSourceTextMap::selected_source_ids`, `retain_into`, `capacity_rejected_source_ids`)
- `src/compiler_frontend/build_config.rs:1455-1490,1620-1700` (`BuildConfigResolutionIndex::from_validated`, `resolve_build_config_values`)
- `src/compiler_frontend/compiler_messages/diagnostics/boundary_accumulator.rs` public method list
- `src/benchmarking/frontend.rs:420-445` (retention metric consumers)
- Caller evidence in `src/build_system/tests/compilation_tests.rs` and other test modules found by `grep`.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Compiler input and result boundary` through `Compiled module artefact`
- `docs/build-system-design.md`: opening authority text, `Task-reading guide`, `Architectural invariants`, `Project bootstrap > Bootstrap $config declarations`, `Deterministic scheduling and graph outcomes` (all subsections), `Generated-function boundary`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md` row `build.stage0` (Performance 2026-08 AUD-0002 `partial` `stale`); `docs/roadmap/completed_audits_log.md` AUD-0002 resolutions.
- Open reports AUD-0041, AUD-0042 (build/project config), AUD-0043, AUD-0044 (Stage 0 discovery), AUD-0045 (compiler messages core), AUD-0053, AUD-0054 (frontend module compilation). AUD-0041-F02 (config bootstrap failure finalisation) and AUD-0045-F03 (root-domain failure capture repeated) are linked rather than duplicated. AUD-0043-F03 is the discovery-side analogue of F06's two-lane invariant.
- `docs/bug-reports.md`: no entry covers this area's files.
- `docs/roadmap/plans/`: no plan names these files. The const-functions plan touches materialisation publication, which this run excludes.

## Findings

### AUD-0061-F01: The selected-source retention tail is hand-written at eight sites with three divergent pending-builder policies

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - all eight retention tails and their pending-builder handling match the cited lines, only `finish_prepared_source_owner` and `finalize_failed_package_preparation` apply the capacity-rejected discard, and `:3242-3271` repeats `finalize_project_setup_failure` before `finalize_remaining_source_package_inventories`.

#### Evidence

Every source-owner failure or success tail in `compilation.rs` performs the same sequence: `selected_source_ids`, `fork_path_interner`, `SelectedSourceTextMap::retain_into`, pending span-builder handling, failure admission (`admit_into_owner` or `into_failure_with_root_string_table`), then `finalize_schedule_source_spans` with `Err(e) => failure.with_infrastructure_cause(e)`. It is spelled out at:

| Site | Pending-builder handling |
|---|---|
| `finalize_project_setup_failure`, `compilation.rs:735-739` | `adopt_pending_span_builders()` unconditionally |
| `finish_prepared_source_owner`, `:2266-2275` | discard capacity-rejected builders on error, then adopt |
| `finalize_failed_package_preparation`, `:2347-2357` | discard capacity-rejected builders on error, then adopt |
| package walk in `discover_source_package_inventories`, `:2509-2514` | adopt unconditionally |
| `prepare_source_package_check_only_jobs`, `:2628-2635` | adopt only when retention succeeded |
| project discovery failure, `:3243-3249` | adopt unconditionally |
| project discovery success, `:3274-3279` | adopt unconditionally |
| project check-only retention, `:3347-3354` | adopt unconditionally |

The project discovery failure branch at `compilation.rs:3242-3271` is a line-for-line copy of `finalize_project_setup_failure` (`:729-752`) followed by `BoundaryPremergeFailure::project`, which that helper already returns. The same function calls the helper for the three other project setup failures (`:3088`, `:3155`, `:3188`).

The `finalize_schedule_source_spans(...)` then `Ok => failure, Err => failure.with_infrastructure_cause(..)` idiom appears ten times (`:744-748`, `:2206-2210`, `:2361-2366`, `:2518-2525`, `:2530-2538`, `:2645-2652`, `:3259-3265`, `:3282-3289`, `:3363-3372`, and the `append_boundary_finish_failure` variant at `:3305-3326`).

`SourceDatabaseBuilder::discard_pending_span_builders_for_capacity_rejected_sources` (`src/compiler_frontend/source/database.rs:1227-1240`) says a capacity-rejected snapshot's pending builder "must not reach the loaded-source adoption invariant", and `adopt_pending_span_builders` (`:1247-1260`) raises `compiler_bug!` for a pending builder whose slot is not `Loaded`. Only two of the eight sites apply that rule.

#### Counter-explanation tested

- *The sites differ by owner (project or package) and by which schedule they finalize.* The varying inputs are the builder, the text map, the optional schedule and the optional owning failure, all of which a helper can take. The two package helpers that already exist (`finish_prepared_source_owner`, `finalize_failed_package_preparation`) take the same inputs as the inline project copies.
- *The policy differences may be deliberate.* No comment at the unconditional-adopt sites explains why a capacity-rejected snapshot cannot occur there, and the `database.rs` contract says the discard applies whenever retention rejects a snapshot by size. The check-only package site (`:2633`) skips adoption entirely on failure and relies on `finish` reporting "pending span builders escaped source finalization" instead. Three behaviours for one transition read as drift from incremental fixes, not as three contracts.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule" and "Fix root causes. Remove transitional duplication". The pending-builder rule has already been fixed in two copies and not the other six. Any change to retention, admission or span finalization must be repeated at eight sites. Whether the missing discard can be reached by user input is logged as an incidental lead rather than claimed here.

#### Root owner

`src/build_system/create_project_modules/compilation.rs`. `SelectedSourceTextMap` in `source_loading.rs` owns retention and could own the paired builder transition.

#### Suggested correction

Non-authorising. Give the retain-adopt-admit-finalize transition one helper (for example `retain_selected_sources(builder, texts, schedule, owner_failure, string_table) -> Option<PreparedFailure>`) that applies the capacity-rejected discard once. Route all eight sites through it. Delete the inline copy at `:3242-3271` in favour of `finalize_project_setup_failure`.

#### Fix scope and preserved invariants

`compilation.rs` and possibly `source_loading.rs`. Preserve failure precedence (owner failure before retention failure, infrastructure dominating), package-prefix reporting order, the "every live span owner finalized" rule from `Diagnostic budgets and scheduling cutoff`, and the existing `finish`-time detection of escaped builders.

#### Required validation

`src/build_system/tests/compilation_tests.rs`, the create-project-modules failure tests, Stage 0 diagnostic cases under `tests/cases/`, a targeted test for an oversized selected snapshot in project discovery and in project check-only retention, and `just validate`.

#### Linked findings

F07 (the source-owner finish tail repeated after these steps).

#### Resolution 2026-12-03

All eight former retention sites use one retain-and-adopt operation. It
discards returned span producers only for snapshots explicitly rejected during
that retention call and applies ordinary adoption to the remaining producers.
An outstanding checkout still reaches the compiler invariant. The duplicate
project setup failure now uses its existing owner, with package cleanup in
the same order. Each caller still controls failure admission and schedule
finalization. F07 retains the separate source-owner finishing work.

Project discovery and the project/package check-only regressions cover an
oversized selected snapshot with a valid sibling. The check-only baselines
raised a project compiler bug and a package infrastructure error. The
corrected paths report the typed size diagnostic at the affected file.
An owner test covers the outstanding checkout for the exact rejected source.
All 700 Stage 0 tests and 73 source tests passed after independent review.

### AUD-0061-F02: The probe-only frozen-render retention tuple is threaded through report freezing and discarded by its only caller

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - the tuple, the four cfg blocks and the only caller dropping `.0` check out, but the retention value is built only under `data_layout_memory_probe` (it is `()` otherwise), so the title now says so instead of claiming work on every diagnosed result.

#### Evidence

- `ProjectFrontendCompilation::into_diagnostic_reports` (`compiled_boundary.rs:1802-1814`) is the only caller of `into_diagnostic_reports_with_retention` (`:1816-2043`) and keeps `.0` (`:1813`), discarding the `FrozenRenderRetentionMetrics` half.
- To produce that discarded value, the function takes a ledger snapshot (`:1843`), threads `diagnostic_records` and `diagnostic_label_slots` through four `#[cfg(feature = "data_layout_memory_probe")]` blocks (`:1872-1876`, `:1899-1903`, `:1942-1946`, `:1960-1964`), seeded at `:1859-1861`, and builds `retention` (`:1980-1986`). `PreparedAppendMetrics::label_count` (`:62-63`, filled at `:74-75`, `:83-84`, `:103-104`, `:116-117`) exists only to feed those counters.
- The benchmark computes its own retention from a fresh snapshot (`src/benchmarking/frontend.rs:426-440`). `FrozenRenderRetentionMetrics::from_ledger_with_reports` then overwrites `diagnostic_records` and `diagnostic_label_slots` from the frozen report (`compiled_boundary.rs:1490-1495`). A whole-repository `grep` for `with_retention` finds no other caller.

#### Counter-explanation tested

- *The probe threading may feed something under a feature flag.* With the probe off, `retention` is `()` (`:1987-1988`). With it on, the value becomes the tuple's second element, which the only caller drops. The `record_memory_ledger` calls at `:1835-1841` have a global-ledger side effect that the benchmark's later snapshot may observe, so they are not part of this finding.
- *A test may inspect the tuple.* No test calls `into_diagnostic_reports_with_retention`. `compilation_tests.rs:1496` uses `FrozenRenderRetentionMetrics::from_reports` directly.

#### Violated contract or cost

`AGENTS.md` "Deletion over addition" and "Does the code you're about to write need to exist at all?". Four duplicated cfg blocks, a tuple return, a forwarding method and a struct field are maintained for a value no consumer reads, and the same two fields are computed again by their real owner.

#### Root owner

`src/build_system/create_project_modules/compiled_boundary.rs`, `ProjectFrontendCompilation`.

#### Suggested correction

Non-authorising. Fold `into_diagnostic_reports_with_retention` into `into_diagnostic_reports` returning only the report result. Delete the ledger snapshot, the probe counters, `PreparedAppendMetrics::label_count` and the cfg-gated `FrozenRenderRetentionMetrics = ()` alias if nothing else uses it. Keep `record_memory_ledger` where the benchmark depends on it.

#### Fix scope and preserved invariants

`compiled_boundary.rs` only. Preserve report ordering, freeze mode selection (`can_freeze`, `saw_infrastructure`), donor-row registration and the probe benchmark's numbers.

#### Required validation

Targeted `cargo check` with and without `data_layout_memory_probe`, `compilation_tests.rs` retention tests, the frontend benchmark retention path under the probe feature, and `just validate`.

#### Linked findings

None.

### AUD-0061-F03: The fixed-project-fact lane and most `EffectiveProjectFieldKind` payloads are built but never read in production

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - all three `resolve_boundary_build_config` callers and `build_config_resolution_index` pass `&[]` for the fixed lane, `input_contract_facts` and `build_project_globals_interface` only test for `InputContract`, and the `FixedPrimitive`/`InputDependent` payloads are read only by `compilation_tests.rs`.

#### Evidence

- `resolve_boundary_build_config` (`config_boundary.rs:892-909`) takes `fixed_project_facts`. All three production callers pass `&[]`: `compilation.rs:2736-2744`, `compilation.rs:3418-3426`, `compilation/single_file.rs:647-655`. `BoundaryCompilationContext::build_config_resolution_index` also passes `&[]` for the fixed lane (`compilation/canonical.rs:179-185`).
- `effective_project_fields` (`config_boundary.rs:240-357`) classifies every field into `EffectiveProjectFieldKind` (`:205-227`). Its two production readers only ask whether a field is `InputContract`: `input_contract_facts` (`:448-494`) returns `None` for every other variant, and `build_project_globals_interface` (`:497-524`) filters on `matches!(.., InputContract { .. })`. The payloads of `FixedPrimitive { value_type, value, required }` and `InputDependent { input_names }` are read only by tests (`src/build_system/tests/compilation_tests.rs:679-752`).
- Computing the unread `FixedPrimitive` payload for metadata takes `fixed_build_value_from_metadata`, `primitive_build_value_from_metadata`, `canonical_option_primitive` and `primitive_value_for_fixed_scalar` (`config_boundary.rs:530-626`, about 95 lines).
- The design says "Project fields and ordinary helper constants neither supply nor block same-named inputs" (`docs/build-system-design.md` > `Project bootstrap > Bootstrap $config declarations`). That matches the always-empty lane. The frontend resolver's doc still says "Fixed project fields are authoritative" (`src/compiler_frontend/build_config.rs:1624-1627`), and `known_build_config_names` here says fixed fields "provide values only for a matching source contract" (`config_boundary.rs:136-139`).

#### Counter-explanation tested

- *The payloads may be kept for the `@project` interface.* `ProjectGlobalsFieldInput::new` receives `name`, `type_identity`, `value`, `span`, `fingerprint` and provenance from the shared `EffectiveProjectField` fields, never the kind payload.
- *A fixed-fact producer may be planned.* No accepted plan names one, and the canonical design forbids project fields supplying inputs. The `fixed_project_facts` resolver parameter is therefore a leftover lane, not deferred work.

#### Violated contract or cost

`AGENTS.md` "Keep one current implementation path" and "Remove ... dead code". The build boundary maintains a parameter that is always empty and an enum whose payloads duplicate the shared field and are never consumed. Two comments describe the abandoned lane as current.

#### Root owner

`src/build_system/create_project_modules/config_boundary.rs` for the effective-field kind and boundary call. `src/compiler_frontend/build_config.rs` owns the resolver parameter and needs a separate decision, since its tests (`build_config_tests.rs:1256`) still exercise the lane.

#### Suggested correction

Non-authorising. Reduce `EffectiveProjectFieldKind` to what production distinguishes (an input contract versus a published field) or replace it with an `Option` of the input-contract payload. Delete the metadata-to-primitive helpers and the `fixed_project_facts` argument at the build boundary. Route the resolver-side parameter and its "authoritative" doc to the `build_config` owner.

#### Fix scope and preserved invariants

`config_boundary.rs`, its three callers and `canonical.rs:179-185`. Preserve `@project` field order, fingerprints and provenance, input-contract facts, unknown-input classification and the "neither supply nor block" rule.

#### Required validation

`compilation_tests.rs` effective-field tests (rewritten to the reduced shape), `config_boundary_tests.rs`, `tests/cases/config_*` and `@project` cases, and `just validate`.

#### Linked findings

None.

### AUD-0061-F04: Two `BoundaryAccumulator` operations are re-implemented by their callers

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - the three named `append_prepared_failure` functions are identical apart from binding names (not byte-for-byte), and the `compiled_boundary.rs:1950-1975` trailing-facade arm was removed from the copy list because it goes through `append_prepared_frontend_diagnostics`, which adds freeze tracking, identity-handle attachment and a missing-source infrastructure error.

#### Evidence

Appending a `PreparedFailure` with an optional source database:

- `compilation.rs:546-559` `append_prepared_failure` is the same function, apart from binding names, as `src/build_system/build.rs:92-105` and `src/projects/html_project/moth_template/compile.rs:302-315`.
- The same match is inlined at `src/projects/html_project/moth_template/bundle.rs:88-95` and `src/compiler_frontend/single_source_compilation/moth_template.rs:142-149`. (The trailing-facade arm at `compiled_boundary.rs:1950-1975` is not a copy: it routes through `append_prepared_frontend_diagnostics`.)

Registering a finished source database and stable identity as a report domain with no diagnostic (capture an empty `DiagnosticBag` with an empty string table, then `append_prepared(batch, Some((source, identity)))`):

- `compilation.rs:565-574` `register_report_donor`
- `compiled_boundary.rs:2005-2014` (project domain) and `:2015-2027` (each package domain)

#### Counter-explanation tested

- *Each caller is a different owner, so a local helper is reasonable.* The behaviour is identical in every copy and belongs to the accumulator, which already owns `append_prepared`, `append_infrastructure` and `set_project_source_database` (`boundary_accumulator.rs:387-575`). Local copies are needed only because the accumulator lacks the method.
- *Donor registration might need build-specific context.* All three copies pass only a database and an optional identity, and build the empty batch the same way.

#### Violated contract or cost

Style guide > `Returning errors`: "Centralise repeated diagnostic construction in the owning typed constructor or narrow helper". The lane mapping lives in five places across three subsystems, and donor registration in three. A change to how a failure or donor enters a report must be repeated at each copy.

#### Root owner

`src/compiler_frontend/compiler_messages/diagnostics/boundary_accumulator.rs`, `BoundaryAccumulator`.

#### Suggested correction

Non-authorising. Add `append_prepared_failure(failure, source)` and `register_report_domain(source, identity)` to `BoundaryAccumulator` and replace the copies listed above.

#### Fix scope and preserved invariants

`boundary_accumulator.rs` plus the listed callers. Preserve append order, the infrastructure-dominates rule, frozen-handle identity resolution and donor rows following every diagnostic range.

#### Required validation

Targeted `cargo check`, `compiler_messages` boundary-accumulator tests, `compilation_tests.rs` route-collision donor tests, HTML builder template failure tests and `just validate`.

#### Linked findings

AUD-0045-F03 (the same missing-owner pattern for root-domain capture), AUD-0041-F02 and AUD-0041-F05 (callers of `build.rs::append_prepared_failure`). Fix once from the accumulator.

### AUD-0061-F05: The boundary completion proof reruns up to three times and one invariant is enforced in two lanes

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - package boundaries are proven at `canonical.rs:1473`, again in `CompletedSourcePackageRegistry::preflight` via `validate()` and again per package in `ProjectFrontendCompilation::new`; artefacts enter only through `preflight_success` then `commit_success`, and both cited `validate_invariants` branches follow an `artifact()` call that already resolved or `compiler_bug!`ed on the row.

#### Evidence

- `CompiledGraphBoundary::finish` (`compiled_boundary.rs:262-276`) is documented as "the single authoritative completion transition". Callers that receive a finished boundary "keep only defensive validation". `require_all_successful` (`:481-489`) says the full proof "should not re-run" once finalization has happened.
- A source-package boundary is still proven three times. It is finished at `compilation/canonical.rs:1473`. `CompletedSourcePackageRegistry::preflight` calls `package.validate()` (`compiled_boundary.rs:798`), which reruns `validate_invariants` (`:593`). `ProjectFrontendCompilation::new` calls `package.validate()` again for every package (`:1631-1633`). The project boundary is proven at `finish` and again at `:1628`.
- `publication_surface_mismatch` is enforced in two lanes. `ModuleArtifactStore::preflight_success` raises `compiler_bug!` on a mismatch (`module_artifact_store.rs:175-185`). `validate_invariants` returns `InfrastructureFailure` for the same check on every retained artefact (`compiled_boundary.rs:434-446`), although artefacts enter the store only through `preflight_success` (or the test-only `publish_success`).
- Two `validate_invariants` branches cannot run. The "references missing artifact row" error (`:404-411`) follows `self.modules.artifact(module_id)?`, which `compiler_bug!`s on a missing row (`module_artifact_store.rs:432-441`) before the `ok_or_else` is reached. The "outside the retained artefact lane" error (`compiled_boundary.rs:412-421`) checks the same index that `artifact()` has just resolved.

#### Counter-explanation tested

- *`ProjectFrontendCompilation::new` is the only proof for boundaries not built through `finish`.* The single-file cutoff path constructs a `CompiledGraphBoundary` literal (`compilation/single_file.rs:582-589`) and tests build boundaries by hand. Calling `finish()` on that literal (or making `new` accept only finished boundaries) keeps the proof without repeating it for every finished package.
- *Re-validation protects against later mutation.* Package boundaries are moved into the registry and not mutated. The only later write, `set_source_database`, does not touch the proven lanes.
- *The surface check in `validate_invariants` guards test-built stores.* Tests insert through `publish_success`, which calls `preflight_success`, so the second check has no producer that skips the first.

#### Violated contract or cost

`AGENTS.md`: "Only proven-impossible compiler states use `compiler_bug!`" and "Keep one owner for each fact and rule". One invariant is declared both impossible and recoverable. The module's own docs describe one completion gate while the code runs three. Each repetition walks every slot and artefact row.

#### Root owner

`src/build_system/create_project_modules/compiled_boundary.rs` (`CompiledGraphBoundary::finish` and its consumers), with `module_artifact_store.rs` owning the publication check.

#### Suggested correction

Non-authorising. Keep `finish` as the one proof and have the single-file cutoff literal call it. Let the registry and `ProjectFrontendCompilation::new` check only what is new at their boundary (package identity and root ownership, cross-lane materialisation uniqueness). Delete the unreachable artefact-row branches and settle one lane for a surface mismatch. No speedup is claimed.

#### Fix scope and preserved invariants

`compiled_boundary.rs`, `module_artifact_store.rs` and `single_file.rs:582-599`. Preserve the slot/lane bijection proof, the cutoff proof, package root validation, materialisation uniqueness checks and the success-only `ProjectCompilation` gate.

#### Required validation

`module_artifact_store_tests.rs`, `module_lane_tests.rs`, scheduling-budget tests (cutoff boundaries) and `just validate`.

#### Linked findings

AUD-0043-F03 (the same two-lane pattern in discovery finalization).

### AUD-0061-F06: Route-collision failure plumbing repeats one conversion three times and one leftover-request tail three times

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `pending_route_collision_failure` and `boundary_from_route_failure` have the same body, and the three leftover-request loops differ only in their message suffix (two identical); this is Stage 0 facade route publication, not the Wiring Route feature, so it is in scope.

#### Evidence

- `pending_route_collision_failure` (`compilation.rs:1493-1504`) and `boundary_from_route_failure` (`:1987-1999`) have the same body: destructure `failure` and `package_donors`, build `BoundaryPremergeFailure::project(vec![failure])`, then attach `with_package_donor_requests` when donors exist. `PendingRouteCollision` is itself built by destructuring a `RoutePublicationFailure` (`:1712-1721`) and copying the same two fields. The project namespace failure at `:3183-3199` repeats the conversion inline around `finalize_project_setup_failure`.
- The three donor walks `finalize_remaining_source_package_inventories` (`:923-981`), `finalize_route_collision_preparations` (`:2007-2118`) and `finalize_package_collision_preparations` (`:2120-2182`) each begin with `take_package_donor_requests`, match owners with `take_matching_requests`, attach every matching role (`for (role, request) in matching { attach_package_donor(..) }` at `:938`, `:2041`, `:2056`, `:2147`, `:2157`) and end with the same leftover loop that appends an `InfrastructureFailure::internal` per unresolved request. Two of those loops have identical text (`:2096-2107` and `:2167-2178`). The third differs only in its last words (`:966-978`).

#### Counter-explanation tested

- *The three walks have different policies.* They do differ in what they do with non-donor owners (finalize all, finalize preparations with stored causes, or drop) and how a failed donor is handled. Those differences are real and should stay. The finding is limited to the identical conversion and the identical leftover tail, which carry no policy difference.
- *`PendingRouteCollision` adds the preparation turn.* It does, but only that one field. The failure conversion is the same.

#### Violated contract or cost

`AGENTS.md` "Look before you write. Don't re-implement what's a few files over" and "Keep one owner for each fact and rule". The rare-path collision code is already hard to follow. Duplicate conversions and tails add navigation and make a change to the "fail closed on an unresolved donor" message a three-site edit.

#### Root owner

`src/build_system/create_project_modules/compilation.rs`, `BoundaryPremergeFailure`.

#### Suggested correction

Non-authorising. Add one `impl From<RoutePublicationFailure> for BoundaryPremergeFailure` and let `PendingRouteCollision` hold the `RoutePublicationFailure` plus its turn. Add one `fail_unresolved_donor_requests(failure, requests, context)` used by all three walks. Leave the per-walk owner policies as they are.

#### Fix scope and preserved invariants

`compilation.rs` only. Preserve which turn reports a collision, primary-before-related donor order, fail-closed handling of unresolved donors and every distinct per-walk cleanup policy.

#### Required validation

Route-collision tests in `compilation_tests.rs` and `module_namespace` tests, package-prefix collision cases under `tests/cases/`, and `just validate`.

#### Linked findings

None.

### AUD-0061-F07: The source-owner finish-and-pair tail is written out four times

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the four three-arm finish matches and the two-arm resolver variant are at the cited sites, and `with_infrastructure_cause` and `append_boundary_finish_failure` both drop a diagnosed batch and append the finish cause for a single-failure owner.

#### Evidence

Each site runs `assemble_finalized_tables().and_then(finish)` (or a per-source `finish_source` walk), then a three-arm match: keep the result when the finish succeeds, return the finish failure alone when the result was `Ok`, and chain the finish failure onto an `Err`:

- `compilation.rs:2890-2905` (deferred package check-only tail; chains with `PreparedFailure::with_infrastructure_cause`)
- `compilation.rs:3525-3547` (directory tail; chains with `append_boundary_finish_failure`)
- `compilation/single_file.rs:775-790` (per-source `finish_source` walk) and `:797-808` (whole-owner finish), with the same match twice in a row
- A two-arm variant at `compilation.rs:3047-3058` (project resolver failure)

The directory and single-file copies carry the same four-line comment ("A finished source keeps current attachment behavior ...", `compilation.rs:3528-3532`, `single_file.rs:791-794`).

#### Counter-explanation tested

- *The failure types differ (`PreparedFailure` versus `BoundaryPremergeFailure`).* `append_boundary_finish_failure` and `with_infrastructure_cause` apply the same precedence (drop diagnosed batches, append the finish cause after existing infrastructure). One helper over `BoundaryPremergeFailure` covers all four, and the package tail already wraps its result in `BoundaryPremergeFailure` on the next line.
- *Inline code keeps the source-owner lifetime visible.* A named helper such as `finish_source_owner_beside(result, builder)` keeps it visible and documents the precedence once.

#### Violated contract or cost

`AGENTS.md` "Keep one owner for each fact and rule". The finish-failure precedence is a reporting rule repeated at four sites with a duplicated rationale comment.

#### Root owner

`src/build_system/create_project_modules/compilation.rs`.

#### Suggested correction

Non-authorising. Extract one helper that finishes a `SourceDatabaseBuilder` beside a `Result<T, BoundaryPremergeFailure>` and returns the paired database or the combined failure. Use it at the four sites.

#### Fix scope and preserved invariants

`compilation.rs` and `single_file.rs`. Preserve infrastructure precedence, the finish-only error on a successful result, and source-database publication into `project_source_files`.

#### Required validation

Source finalization failure tests in `compilation_tests.rs` and `create_project_modules_tests.rs`, and `just validate`.

#### Linked findings

F01, AUD-0041-F02 (the same finish-and-freeze duplication in bootstrap).

### AUD-0061-F08: Three no-op constructs survive in boundary tails

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the single-file tail match is an identity, `add_fixed` returns `Ok(())` on both branches, and `project_source_database` is constructed `None` with its only production write at `:1719` after the two fallbacks are read.

#### Evidence

- `compilation/single_file.rs:809-819` re-matches `result: Result<SingleFileFrontendResult, BoundaryPremergeFailure>` arm by arm into the same type and returns it. The match is the identity, including the `boracle` arm.
- `config_boundary.rs:260-271` defines an `add_fixed` closure whose only two branches return `Ok(())`. Its five calls (`:273`, `:286`, `:298`, `:311`, `:334`) each propagate an impossible error with `?`.
- `ProjectFrontendCompilation::project_source_database` is always `None` until `into_compilation_result` writes it (`compiled_boundary.rs:1669`, `:1718-1719`). The production fallbacks that read it before that write, `project_source.or_else(|| self.project_source_database.clone())` (`:1718`) and `project_source.or(project_source_database)` (`:1846`), can only observe `None`. Only a test assigns the field earlier (`compilation_tests.rs:1963`).

#### Counter-explanation tested

- *The re-match may convert between cfg-dependent enum shapes.* Both sides use the same `SingleFileFrontendResult` with the same cfg-gated variant.
- *`add_fixed` may have been fallible once.* It has no fallible operation now, and every field constructor's own `?` already sits inside the argument.
- *The field fallback serves a "no-input frontend seam" (doc at `:1584-1588`).* No production path sets the field before these reads. The seam is served by the write at `:1719`, which can stay.

#### Violated contract or cost

`AGENTS.md` "Remove ... dead code" and "Does the code you're about to write need to exist at all?". Each construct implies a conversion, a failure mode or a fallback that does not exist, so a reader has to prove it is a no-op.

#### Root owner

`compilation/single_file.rs`, `config_boundary.rs` and `compiled_boundary.rs` respectively. These are local deletions with no shared owner.

#### Suggested correction

Non-authorising. Return `result` directly. Replace `add_fixed` with `if seen_names.insert(..) { fields.push(..) }`. Drop the two fallbacks and adjust the one test that seeds the field.

#### Fix scope and preserved invariants

The three files plus `compilation_tests.rs:1963`. Preserve project-source attachment on success and diagnosed paths and `@project` field order.

#### Required validation

Targeted `cargo check` with and without `boracle`, `compilation_tests.rs`, and the `@project` and config cases.

#### Linked findings

None.

## Checked and clean

- `publish_module_and_generated` and `publish_compiled_module` (`compilation.rs:99-326`): two layers, but the outer one owns string/path merge, remap and warning staging and the inner one owns the preflight-then-commit atomicity across four stores. Distinct responsibilities, not a forwarder.
- The preflight, reserve and commit split in `ModuleArtifactStore`, `BoundaryGeneratedFunctionStore`, `ResourceInputRegistry` and `CompletedSourcePackageRegistry`: the separate `reserve_*` step exists so that all stores allocate before the first commit in `publish_module_and_generated`. That is a real atomicity requirement, not ceremony. The `#[cfg(test)] publish` wrappers are test-only conveniences.
- `build_provider_binding_index`, `build_source_package_dependency_index`, `build_module_package_dependency_index` and `classify_blocked_package_provider`: one index each, built once per boundary, with distinct keys.
- `canonical::build_source_provider_dependencies` canonical and check-only lanes: deliberately separate so an isolated job never falls back to canonical shell indexes. The documented isolation rule justifies the repetition.
- `classify_check_only_providers` versus `classify_blocked_package_provider`: the check-only form must distinguish `Unvisited` after a cutoff, which the canonical readiness form treats as an invariant failure. Different contracts.
- `check_only_success_batch` versus the warning capture in `publish_compiled_module`: one rebases into the root table for publication and the other captures in the module domain for a transient batch. Not equivalent.
- `order_packages_by_dependency` and `package_on_dependency_cycle`: one deterministic Kahn schedule. No second package ordering exists in the area.
- `config_boundary` fact collectors (`source_contract_facts_from_module_waves`, `_from_check_only_jobs`, `_for_current_module`) share `source_contract_facts_from_contracts`. The remaining differences are the job type and whether the string delta is merged.
- `generated_store.rs`: a single owner of generated-record publication with no parallel path.
- `ProjectDiagnosticBudget`, `SchedulingCutoff` and `refuse_scheduling_admission`: one budget owner and one admission-refusal helper used by every admission point listed in the design.

## Limitations

- Static inspection only. No feature combination (`timers`, `boracle`, `data_layout_memory_probe`) was compiled, so dead-path claims rest on source reading and whole-repository `grep`.
- Materialisation and const-publication handling (`publish_materialisation_templates`, `seed_completed_package_materialisations`, `seed_boundary_materialisations`, the generic/const row validation in `ModuleArtifactStore::preflight_success` and `CompletedSourcePackageRegistry::preflight`, and the cross-lane uniqueness checks in `ProjectFrontendCompilation::new`) was excluded under the sweep's const-publication exclusion. Its visible generic/const row duplication was not assessed.
- Boracle-only lanes (`compile_single_file_boracle_frontend`, the `#[cfg(feature = "boracle")]` block in `compile_single_file_frontend_with_target`, `with_completed_package_donors`, `report_donors`) were read as caller evidence only, under the borrow and Boracle exclusion.
- The `data_layout_memory_probe` field list of `FrozenRenderRetentionMetrics` (`compiled_boundary.rs:1306-1560`) was skimmed, not audited field by field.
- Coverage is `partial` because of these exclusions. Everything else in the listed files was read for this kind.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited `path:line` for F01-F08 against the current tree (production source unchanged from `4d054da6`), grepped `src`, `crates`, `xtask`, `benches` and `tests` for callers of each claimed dead or single-use path, and checked `docs/bug-reports.md`, open and closed audit reports, the roadmap and active plans for duplicates or reserved work.
- Result: 6 confirmed (F01, F03, F05, F06, F07, F08), 2 confirmed with correction (F02 title scoped to the probe feature; F04 copy list and wording), 0 rejected.
- Limitation: static verification only. No build, feature-combination check or test was run.
