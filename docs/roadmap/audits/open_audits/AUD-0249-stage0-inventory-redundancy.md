# AUD-0249: Stage 0 inventory and wave handoff

- State: `complete`
- Kind: `Redundancy`
- Area: `build.stage0` - Owner candidate inventory through check-only preparation and canonical wave admission.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Published main `45c0d2712e40f18f6edbc905ac035a522d14a314`. Static inspection only. No builds, tests or benchmarks in this audit. Gate status not established by the reviewer.

## What was inspected

Paths use `B/` for `src/build_system/`, `S/` for `B/create_project_modules/`, `F/` for `src/compiler_frontend/` and `T/` for `B/tests/`. Primary owners: `S/module_inventory.rs`, `module_identity.rs`, `project_module_graph.rs`, `module_preparation.rs`, `compilation.rs` and `compilation/{canonical,single_file}.rs`.

`B/project_config/validation.rs:56-175,215-324,379-431`, `package_libraries.rs:23-247`, `package_selection.rs:61-296,405-512`, `S/mod.rs:126-253`, `project_roots.rs:54-127`, `source_package_discovery.rs:121-186`, `source_tree_index.rs:966-1095,1105-1817,2958-3129`, `module_namespace/mod.rs:128-210,1350-1439,1549-1661`, `module_inventory.rs:731-895,1085-1240,1522-1727`, `project_module_graph.rs:576-643,795-862`, `compilation.rs:2482-2683,3425-3524`, `compilation/canonical.rs:894-1113`, `F/single_source_compilation/config.rs:134-219` and `T/compile_project_frontend_tests/source_identity_loading_tests.rs:15-84,383-449`. Reviewed targeted assertions and case inventory as counter-evidence, not as executed tests. Exact package keys remain distinct from visible aliases. Graph edge deduplication, provider-before-consumer waves and blocking instead of repeated provider diagnostics are justified. Keep isolated check-only state and the distinction between blocked and unvisited jobs.

## Authorities read

Pinned `AGENTS.md`, `index.md`, `docs/roadmap/audit-guide.md`, `audit-kinds/{README,correctness,redundancy,style}.md`, `audits/README.md`, developer style and testing guides, validation scope and failure handling, language cheatsheet, compiler/build opening invariants and routed input, identity, failure, preparation, scheduling and reuse sections. Also `docs/compiler-data-layout-design.md:239-264,1595-1613,1886-1909`, project structure config, build-input and layout references, package visibility, compiler progress `@entry.moth:117-130` and the packages/builders matrix.

## Existing findings and active plans checked

`docs/roadmap/audit-log.md:74,104-106` marks Stage 0 performance AUD-0002 stale, flat config application correctness at `ea35456133` partial/stale, AUD-0041/0042 partial/stale, discovery AUD-0043/0044 stale and compilation AUD-0061/0062 partial/stale. The last pair excludes graph and inventory. Checked report scopes, finding lists and relevant evidence/closeouts against `open-audit-findings.md`, `completed_audits_log.md`, the bug queue and `plans/ci-and-open-audit-remediation-plan.md:53,66`. No matching root cause found for the candidate inventory or wave ordering issues. In particular, AUD-0041-F02 concerns config compiler versus bootstrap finalisation, not already charged package results. AUD-0061-F01/F07 concern snapshot adoption and repeated finish tails, not loss of the earlier registry. AUD-0062's orchestrator readability findings don't address dependency selection. Existing single-file namespace, dependency case/alias and extended-span ordering leads are not counted again.

## Findings

### AUD-0249-F01: Check-only discovery stores the same candidate inventory once per orphan

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

`S/module_inventory.rs:116-125,1465-1486,1727-1740` clones the whole owner candidate vector for every orphan. For `n` candidates and `k` orphans this stores `n × k` index elements in deferred descriptors before any is consumed. `:553-610,1002-1006,1041-1056` then reconstructs the same candidate IDs and order map for each unit and counts jobs by owner to know when to finish spans. Even the canonical path clones the ID vector at `:1508` without a later use of that local. This is a structural count, not a measured speedup.

#### Counter-explanation tested

Every orphan needs its own syntax, provider effects, input decisions and errors. None mutates the candidate order. Different membership per orphan would refute sharing; all specs receive the same clone.

#### Violated contract or cost

An owner with n candidates and k orphans retains n × k indices and rebuilds the same order map k times.

#### Root owner

The owner inventory in `S/module_inventory.rs`, not the single-unit compilation service.

#### Suggested correction

Group the contiguous descriptors by owner. Store candidate order once and finish spans after the last successful preparation. Move the canonical ID vector rather than cloning it.

#### Fix scope and preserved invariants

Retain all candidates for the service (`F/module_compilation/service.rs:417–439`), slot validation (`S/module_preparation.rs:1460–1472`), failure finalisation (`S/compilation.rs:716–735`) and per-orphan isolation.

#### Required validation

Compare multiple check-only files with identical candidate sets, successful and failed preparation, diagnostic ownership and input decisions. Count retained candidate indices per owner.

#### Linked findings

AUD-0061 excluded inventory.

### AUD-0249-F02: Wave construction copies ordered jobs and admission sorts them again

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

`S/module_identity.rs:217-232,265-267` assigns dense ordered IDs. `S/project_module_graph.rs:286-324,698-726` builds wave zero in ID order, sorts subsequent waves and clones every ready vector before reading it. `S/module_inventory.rs:1347-1398` follows those IDs in order, using the map only for lookup. `S/compilation/canonical.rs:1308-1357` appends the unblocked subsequence in order, then sorts it again. The only other production wave shape is a singleton (`S/compilation/single_file.rs:715-740`). No current producer supplies unordered waves.

#### Counter-explanation tested

Providers can release consumers out of order. This justifies sorting the next wave, not sorting its order-preserving subsequence. A new unordered producer would need normalisation at its boundary.

#### Violated contract or cost

One ready-vector clone per wave and a redundant sort after filtering.

#### Root owner

`S/project_module_graph.rs` owns wave order. `S/compilation/canonical.rs` consumes it.

#### Suggested correction

Move the visited ready vector into the wave list. Remove the post-filter sort.

#### Fix scope and preserved invariants

Retain next-wave sorting and blocked classification before cutoff. Preserve the order of all admitted jobs.

#### Required validation

Cross release order and block a middle consumer in `T/create_project_modules_module_graph_tests.rs:379–461`. Assert surviving order and the sole reported job at threshold one in `T/compile_project_frontend_tests/scheduling_budget_tests.rs:461–574`.

#### Linked findings

The dependency predicate for unread template files is a separate correctness lead.

## Checked and clean

Discovery reuse is request-local. The inspected paths do not establish any cross-request semantic cache hit. A cold rebuild is not evidence of incorrect invalidation. Scheduling and source ownership remain distinct from transient input defaults.

## Limitations

No publication ACL, dev server or current generic migration. No full review of linking, output writing, provider internals, every filesystem alias/platform, source grammar, generated transactions, target lowering or parallel execution. No claims about live incremental hosts, measured performance or current branch behaviour.
