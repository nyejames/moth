# Moth agent rules

Resolve relative paths from the current worktree root. Do not read project references from another worktree unless the user explicitly asks.

## Reading routes

Always read this file. Before loading other project documentation, classify the task by affected domain and load only the routed material. Re-route when scope expands. When ownership is unclear, a change crosses several stages or a review is architectural, read the relevant authority in full.

### Named sections

A route may name an exact Markdown heading path such as:

```text
Frontend stages > Stage 4: AST semantics > Templates and TIR
```

Read the selected heading through the next heading of the same or higher level. Include nested subsections unless the route narrows further. Use heading names rather than line numbers. Use a document's task-reading guide when present. If a heading is missing or no longer owns the task, report the drift and read the broader authority.

### Task routing

- **ALWAYS READ** `docs/developer-docs/style-guide/style-guide.mtf` in full. For work primarily inside `crates/lappet/`, read its nested `AGENTS.md` and follow its scoped routes; load the Moth cheatsheet when language syntax or semantics matter. For other work, also read `docs/docs/cheatsheet/moth-language-cheatsheet.mtf` for a baseline understanding of Moth.
- **Lappet runtime, embedding and package infrastructure:** use `crates/lappet/AGENTS.md` to route Lappet-specific reading. If work changes compiler, build or language contracts, also follow the relevant routes below. The nested file supplements repository-wide rules and cannot override canonical authorities.
- **Compiler stages, semantic data or handoffs:** read the opening authority text and `Architectural invariants` in `docs/compiler-design-overview.md`, then its routed task sections and affected producer or consumer handoffs.
- **Source identity, spans, retained tokens, diagnostic storage and failure lanes:** read `docs/compiler-data-layout-design.md`. It is the canonical authority for the physical representation, ownership and lifetime of source records, spans, paths, tokens and diagnostics, and for the boundary between user diagnostics, operational infrastructure failures and compiler bugs. Read it with the routed compiler or build authority whenever a change touches those representations.
- **Build system and project orchestration:** read the opening authority text and `Architectural invariants` in both `docs/compiler-design-overview.md` and `docs/build-system-design.md`, then routed build sections and relevant compiler handoffs. This includes Stage 0, config, imports, modules, packages, builders, tooling, linking, backend project assembly, outputs, incremental builds and the dev server.
- **Memory and value flow:** read `docs/developer-docs/memory-management/overview.mtf`, use its task-reading guide and read the selected leaves. This includes access, copies, ownership, borrowing, lifetimes, last use, retained-edge liveness, cleanup frontiers, declared regions, allocation, memory-strategy selection, Retained Edge Counting, drops, builder lifecycle roots, runtime handles and ABI work.
- **Boracle reference solver, the bounded operational oracle, normalized borrow problems or modular last-use work:** read `docs/developer-docs/memory-management/boracle/boracle-reference-solver.mtf`, `docs/developer-docs/memory-management/boracle/boracle-operational-oracle.mtf` and `docs/developer-docs/memory-management/borrow-validation/borrow-validation.mtf`, together with the routed memory and compiler authorities. The reference solver owns static borrow reasoning and the operational oracle owns the bounded executable semantics, its differential comparison and reduction.
- **General Moth language understanding or source authoring:** read `docs/docs/cheatsheet/moth-language-cheatsheet.mtf` for a compact overview of the accepted end-state language surface. When source must work with the current Alpha compiler or current implementation or target support matters, also read `docs/docs/progress/@entry.moth`. The cheatsheet is an orientation and source-writing reference, not the authority for exact semantic edge cases.
- **Exact language syntax or user-visible semantic work:** read `docs/developer-docs/language/overview.mtf` and every relevant canonical unsuffixed reference it selects. This route is required when a task changes or depends on the precise contract of a language feature. Also read routed memory material when behaviour touches access, copies, borrows, lifetimes, declared regions or ownership. Read paired `-basic.mtf` files and `@entry.moth` only for teaching, presentation or site structure.
- **Tests:** read relevant sections of `docs/developer-docs/style-guide/testing.mtf` before choosing, adding, changing or reviewing coverage. Read it in full for test infrastructure, suite policy, broad fixture cleanup or audits.
- **Structured codebase audits and accepted audit fixes:** read `docs/roadmap/audit-guide.md`, the selected guide under `docs/roadmap/audit-kinds/` and `docs/roadmap/audit-log.md`. Correctness audits record bugs in `docs/bug-reports.md` and coverage in the audit log without a report. Other kinds use `docs/roadmap/open-audit-findings.md` and the owning report under `docs/roadmap/audits/open_audits/` or `closed_audits/`. Consult `docs/roadmap/completed_audits_log.md` for earlier formal resolutions. This is the explicitly invoked audit framework, not the Slice review. Audit runs do not change implementation. Implement accepted findings in a separate task and preserve the required invariants.
- **Validation:** read `docs/developer-docs/style-guide/validation.mtf` before selecting or reporting checks. Choose by branch, checkpoint and affected behaviour rather than treating every slice as merge readiness.
- **Architecture plans, cross-stage ownership changes, broad refactors and thorough reviews:** read every relevant authority in full, including adjacent handoff authorities, current status and active sequencing.

Before changing tokenization, parsing, type checking, language semantics, diagnostics, lowering, semantic tests or authoritative language documentation for a feature, read that feature's canonical unsuffixed reference. Also read the canonical reference when correctness depends on precise feature semantics or edge cases not fully specified by the cheatsheet. Do not infer the exact language contract from examples, tests, compiler behaviour, the cheatsheet or a Basic page.

Use:
- `docs/docs/progress/@entry.moth` for current implementation status and coverage
- `docs/roadmap/roadmap.md` for sequencing, active plans, genuinely deferred design, and the rules for adding and maintaining plans
- `docs/roadmap/audit-log.md` for what has been audited, when, and what has never been audited
- `docs/bug-reports.md` for incidental issues and bugs found by Correctness audits
- `index.md` only as a file and module locator

The unsuffixed files under `docs/docs/design-scope/` explain the language's principles and boundaries. Write public references, `docs/compiler-design-overview.md` and `docs/build-system-design.md` as descriptions of the design. Keep implementation status, including deferred support, in the progress matrices. Keep proposals and open questions in the roadmap or linked research notes.

## Authority and architecture

Instruction priority:
1. The explicit user request
2. The most specific relevant design or standards document
3. This file
4. Existing implementation behaviour

`docs/compiler-design-overview.md` owns compiler semantics and stage contracts. `docs/build-system-design.md` owns project and build orchestration. Canonical unsuffixed language references own syntax and observable language semantics. The language cheatsheet is a compact orientation and source-writing reference derived from those contracts and does not override them. Roadmap plans cannot override these authorities. Code may lag accepted design, so report conflicts instead of treating implementation as authoritative. The progress matrix says what works today, not what the accepted design means.

Core contracts:
- Each semantic fact has one owner. Later stages consume owned facts rather than rescanning source, reparsing syntax or reconstructing meaning from an earlier IR.
- Tokenization and declaration-shell parsing happen once. Do not add lightweight scanners or parallel parsing paths for owned syntax.
- Keep build-system, frontend, AST, HIR, analysis, project-builder and backend responsibilities separate. Builders and backends consume explicit validated artefacts rather than rediscovering source structure or semantics.
- Donor-local `TypeId`, HIR, allocation-family, region, counter and other local indexes do not cross module boundaries. Use stable semantic identities and summaries.
- TIR is AST-local. HIR is the first backend-facing semantic IR. Borrow and lifetime analyses read validated HIR and write side tables without rewriting it.
- User-authored failures return `Diagnosed` reports. Operational failures and internal failures not proven impossible use typed `InfrastructureFailure` causes in the ordered `InfrastructureErrors` result. Only proven-impossible compiler states use `compiler_bug!`, which panics with a structured report. User input must not panic.
- `SourceDatabase` owns source snapshots and line indexes through their last use. Frozen diagnostic reports retain the required identity and type-display context. Long-lived hosts run each compilation in an owned worker and never reuse its mutable state after failure.
- Use `portable_path_display::portable_path_text` for host-path presentation and `DiagnosticStringBuilder::intern_path` for diagnostic path facts. Keep native, semantic and output path identities as they are, and never key, compare or encode with display text.
- Runtime borrow validation and lifetime-topology validation are mandatory and backend-independent. GC may represent an already legal topology but cannot legalise invalid or unproven topology. Required const functions have no runtime HIR and use bounded interpreter-owned storage and dynamic generational access validation under the canonical access-and-aliasing contract. This exception never applies to runtime functions.
- Missing optional transfer proof falls back conservatively without rejecting legal source. Missing mandatory topology proof is a source diagnostic, not a GC fallback.
- A backend that advertises full memory control must lower release builds without a tracing or reachability collector. A missing physical strategy after successful topology validation is `InfrastructureFailure`. There is no source-visible or project-visible no-GC mode.
- Mandatory lifetime topology and backend-neutral memory requirements are target-independent. Build-owned target partition and target validation happen before target/profile-aware physical memory planning. The compiler-owned memory planner produces one `ValidatedMemoryPlan` per physical variant. Backend lowerers only realise that plan.
- Retained Edge Counting is a compiler-selected physical representation, never source semantics. Its canonical page is `docs/developer-docs/memory-management/retained-edge-counting/`.
- Backends do not reparse source, reconstruct imports, infer source semantics or reconsider borrow and lifetime legality.

## Rules before writing a patch

- Moth is pre-release. Do not preserve old APIs through compatibility wrappers, forwarding shims, parallel structs, legacy entry points or fallback paths.
- Deletion over addition. Boring over clever. Does the code you're about to write need to exist at all? If not, skip it. Be proactive about cleaning up and removing code that no longer needs to exist after you've made changes. 
- Implement the smallest complete solution. Remove code made obsolete by the change. Simplicity must preserve required behaviour, useful errors and meaningful tests.
- Keep one current implementation path. Update affected callers and remove superseded API paths in the same change. Keep alternate implementations or fallbacks only where they serve a supported requirement.
- Fix root causes. Remove transitional duplication, stale helpers, dead code, obsolete comments, superseded fixtures and cleanup debt in the owning change.
- Prefer readable, modular, explicit code with descriptive names and concise comments that justify **why** the code exists in a wider module context more than just what it does. 
- Use context structs for state with a shared purpose and lifetime. Prefer explicit parameters when grouping them would hide dependencies or merely shorten the signature.
- Add structure only when it simplifies current code or enforces a current requirement. Avoid speculative extension points, unused configuration and scaffolding for future work. A single-use helper is useful when it names a meaningful operation or isolates a responsibility, not merely because a block can be extracted.
- Before adding a helper, pass, type, registry, validator, module or test abstraction, search the current owner, adjacent modules and tests. Share only identical behaviour with a clear owner. Reuse existing utilities. Look before you write. Don't re-implement what's a few files over.
- Keep one owner for each fact and rule. Derive cheap secondary values rather than maintaining parallel state, and share behaviour only when its meaning and ownership match.
- Do not move shared logic into a broad utility module unless it is genuinely shared and ownership remains clear.
- Avoid wrapper types, forwarding helpers and context objects whose main effect is another navigation step.
- Use `./tmp` for temporary snippets and artefacts that should be untracked by git.

Required workflow:
1. Route and read the required project material and canonical authorities for the task.
2. Inspect the implementation and identify its owner.
3. Search for overlapping, duplicated, legacy and test paths.
4. Decide whether to extend, consolidate, replace or remove the existing path.
5. Implement the smallest coherent slice without transitional duplication.
6. Add or update tests when behaviour or a real internal invariant changed.
7. Review progress, index and audit-log update rules. Run the checks appropriate to the branch and checkpoint and perform the Slice review.

For multi-phase work, re-check ownership, duplication, stale paths and test gaps after each phase. Every non-trivial implementation plan must end with the Slice review. If the user changes accepted behaviour, treat that request as authoritative for the task and call out implementation conflicts.

## Testing

Follow `docs/developer-docs/style-guide/testing.mtf`.

- User-visible language and project behaviour belongs under `tests/cases/`.
- Focused subsystem-local invariant tests belong under that module's test directory, not in production implementation files.
- End-to-end or multi-module Rust harness tests belong under `src/compiler_tests/`.
- Prefer one primary test owner per behaviour. Remove redundant, obsolete or implementation-shaped coverage.
- Use the narrowest runtime, artefact or contractual golden assertion that owns backend behaviour. Use one input with backend-specific expectations for parity.
- Do not use benchmark fixtures as correctness coverage.

## Documentation and status

Do not modify documentation unless the user explicitly requests it, approves it or a plan provided by the user instructs documentation changes.

Exceptions:
- Update the progress matrix when implementation status, rejection behaviour, backend coverage or test coverage changes. Do not edit it for a pure refactor or prose-only correction.
- Update `index.md` when modules, files or folders move, are renamed or fundamentally change behaviour.
- Delete a plan under `docs/roadmap/plans/` in the same commit that completes it, and remove its roadmap entry. Do not mark it complete and commit that state. See `Adding and maintaining plans` in `docs/roadmap/roadmap.md`.
- Structured audit tasks record coverage in the audit log. Correctness audits use `docs/bug-reports.md` for findings, while other kinds maintain formal reports and indices as required by `docs/roadmap/audit-guide.md`.
- Implementation and verification tasks mark an audit-log row stale when they materially change what it records. Only an audit run may record new coverage.
- Log a concrete incidental bug, documentation gap, test weakness, redundancy or efficiency concern in `docs/bug-reports.md` rather than fixing it outside the current task or leaving it unrecorded. Label unverified suspicions clearly and remove an entry in the commit that resolves it.

Report documentation made inaccurate by implementation as a separate follow-up. Do not edit generated files under `docs/_release/**` directly. Rebuild them through the compiler.

## Validation and benchmarking

Use the lightest checks that cover the current change. `docs/developer-docs/style-guide/validation.mtf` owns gate scope and cadence, including generic validation instructions in older plans. A slice review or feature-branch commit is not automatically a full-validation checkpoint.

- During feature-branch work, prefer targeted Cargo checks, filtered tests, selected integration cases and affected feature lanes. These are sufficient for intermediate commits when they cover the changed behaviour.
- Run `just validate` at important branch boundaries and broader integration checkpoints. Ordinary feature-branch commits do not require `just validate-full`, including intermediate validation/toolchain changes.
- Reserve `just validate-full` for the final stages of a completed plan or feature preparing to merge into `main`, and release readiness. Validate the final integrated tree again after changes invalidate that evidence.
- `just validate-full` retains performance, scaling and timer-erasure checks but excludes the executing feature matrix. Run affected feature lanes during development. `just test-feature-matrix` remains an explicit command and runs as a blocking Linux/macOS gate in tagged-release CI, with Windows non-blocking.
- Every commit landing on `main`, including documentation-only commits, must have passing `just validate-full` evidence for its resulting tree. Intermediate feature-branch commits do not each need retrospective full runs.

Documentation-only branch checkpoints use the documentation gate. Report the exact commands, scope and results without claiming unrun gates. Prefer `--terse` for Moth `check` diagnostics. A passing run for the same final tree and build configuration can serve merge readiness without a duplicate run just because a commit was created.

- Use `just bench-check` for non-recording performance evidence when the change needs it, not by default for every slice.
- Use the `timers` or `detailed_timers` feature flags for quick rough stage timings.
- Keep raw profiling and benchmark data local.
- Treat profiling as attribution evidence, not proof of correctness or improvement.

## Compaction rules

After compaction, reread `AGENTS.md`, reclassify the active task and reload the routed material and required canonical sections. Do not continue from compressed recollection of project contracts.
