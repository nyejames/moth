# Moth agent rules

Resolve paths from the current worktree root. Use references from that worktree unless the user explicitly asks otherwise.

## Reading routes

Read this file and any applicable nested AGENTS.md. Classify the task, follow the relevant routes and re-route when scope expands. A narrowly scoped scout locating files or gathering evidence needs only the material relevant to that investigation.

- **Orchestrators:** read the full style guide and language cheatsheet below, the compiler and build authorities' opening text and architectural invariants, and the broader authorities and adjacent handoffs relevant to the work source. Read relevant authorities in full for architecture plans, cross-stage changes, broad refactors and thorough reviews. Check current support and active sequencing.
- **Implementation and code-quality review:** read `docs/developer-docs/style-guide/style-guide.mtf` in full. Read the language cheatsheet for general compiler implementation unless the task is demonstrably unrelated to the language surface (for example, isolated Rust tooling or Lappet runtime mechanics).
- **Frontend, Moth syntax, semantics, source authoring or documentation:** read `docs/docs/cheatsheet/moth-language-cheatsheet.mtf` in full. This applies to all such work, including frontend parsing and narrowly delegated changes. For writing Moth source or examples, also read the relevant formatting rules in `docs/moth-formatter.md`. Read the relevant style guide sections for documentation work.

A heading route such as `Frontend stages > Stage 4: AST semantics > Templates and TIR` includes the selected section and its children, up to the next heading of the same or higher level. Use the document's task-reading guide when present. Report missing or stale routes and read the broader owning authority rather than inventing a contract.

### Domain routes

- **Compiler stages, semantic data and handoffs:** read the opening authority text and `Architectural invariants` in `docs/compiler-design-overview.md`, then the routed sections and affected producer/consumer handoffs.
- **Source identity, spans, retained tokens, diagnostic storage and failure lanes:** read `docs/compiler-data-layout-design.md` with the applicable compiler or build authority.
- **Build and project orchestration:** read the opening text and architectural invariants in both `docs/compiler-design-overview.md` and `docs/build-system-design.md`, then the routed build sections and compiler handoffs. Includes Stage 0, config, imports, modules, packages, builders, tooling, linking, outputs, incremental builds and dev server.
- **Memory and value flow:** use the task-reading guide in `docs/developer-docs/memory-management/overview.mtf` and its selected leaves. Includes access, copying, borrowing, lifetimes, ownership, last use, retained edges, cleanup, declared regions, allocation, REC, runtime handles, ABI and lifecycle roots.
- **Boracle and modular last-use work:** additionally read `docs/developer-docs/memory-management/boracle/boracle-reference-solver.mtf`, `docs/developer-docs/memory-management/boracle/boracle-operational-oracle.mtf` and `docs/developer-docs/memory-management/borrow-validation/borrow-validation.mtf`.
- **Exact language contracts:** use `docs/developer-docs/language/overview.mtf` to select canonical unsuffixed references. Read the feature's reference before changing tokenization, parsing, typing, semantics, diagnostics, lowering, semantic tests or authoritative language documentation. The cheatsheet, examples, Basic pages, tests and current code cannot establish exact semantics. Also route memory work when access or lifetime behaviour matters.
- **Lappet:** follow `crates/lappet/AGENTS.md` and any affected compiler, build or language routes here.
- **Tests:** read the relevant sections of `docs/developer-docs/style-guide/testing.mtf` before choosing, adding, changing or reviewing coverage. Read in full for test infrastructure, suite policy, broad fixture cleanup or audits.
- **Validation:** read the applicable routes in `docs/developer-docs/style-guide/validation.mtf` before selecting or reporting checks.
- **Structured codebase audits and accepted fixes:** follow `docs/roadmap/audit-guide.md`, its selected audit-kind guide and audit-log route. Formal audits are explicitly invoked and do not change implementation. Implement accepted findings separately.

Use `docs/docs/progress/@entry.moth` for implemented status, rejection behaviour and target coverage, including when source must work with the current Alpha compiler. Use `docs/roadmap/roadmap.md` for sequencing, active plans, deferred design and plan maintenance. Use `docs/roadmap/audit-log.md` for audit coverage and freshness, `docs/bug-reports.md` for incidental findings and correctness bugs, and `index.md` as a code locator.

## Authority and architecture

The explicit user request outranks the most specific relevant design or standards document, then this file, then existing implementation behaviour. Canonical unsuffixed language references own source semantics, compiler and build design documents own their respective architecture, and the data-layout and memory authorities own their routed contracts. An explicitly approved plan may change design within its stated scope. Carry those decisions into the owning references before retiring the plan. Other plans implement the authorities. Report conflicts with existing code rather than treating it as authoritative.

Keep these boundaries in view:

- One owner per semantic fact. Preparation retains syntax once. Later stages consume owned facts, without competing scanners, reparsing or rediscovery. Build and backend code must not reconstruct compiler semantics.
- Cross-module facts use stable identities and summaries, never donor-local indexes. TIR is AST-local. HIR is the first backend-facing semantic IR. Runtime borrow and lifetime analysis read validated HIR and produce side tables.
- Source semantics and mandatory source access/lifetime validation are profile- and target-independent. Required const functions instead use bounded interpreter-owned storage and dynamic generational access validation. No runtime function uses that exception.
- Missing optional transfer proof falls back conservatively. Mandatory topology must be proven legal, independently of GC. Target partition and validation precede physical memory planning. Lowerers realise the compiler's validated memory plan, including REC as a physical strategy. Full-control release backends have no tracing-collector fallback or source-visible no-GC mode.
- Keep source diagnostics (`Diagnosed`), operational failures (typed `InfrastructureFailure` in `InfrastructureErrors`) and proven compiler bugs (`compiler_bug!`) distinct. User input must not panic. A missing physical strategy after valid topology is infrastructure failure.
- Preserve source and diagnostic ownership through their last reader. A long-lived host discards failed worker state. Use `portable_path_display::portable_path_text` for host-path display and `DiagnosticStringBuilder::intern_path` for diagnostic path facts. Display strings are never path identities.

## Implementation

Moth is pre-release. Hard-cut over to the accepted design and update affected callers in the owning change. Remove superseded APIs, compatibility wrappers, forwarding shims, parallel representations, legacy entry points and obsolete fallback paths. The sole migration-bridge exception is the explicitly approved, named, crate-internal bridge with an exact deletion slice defined by the style guide's `API breakage` policy. Keep genuine alternative paths only for supported requirements.

Prefer deletion and reuse over addition. Fix root causes and implement the smallest complete solution. Before adding a helper, pass, type, registry, validator, module or test abstraction, inspect the existing owner, adjacent callers, analogous implementations and tests. Ask what can now be removed or consolidated, including existing code or abstractions whose purpose the change calls into question. Remove obsolete paths, dead code, stale helpers, comments and fixtures in scope.

Share behaviour only where its meaning and ownership match. Restructure data flow to remove duplication before extracting another helper. Derive cheap secondary facts instead of storing parallel state. Avoid speculative scaffolding, broad utility buckets and wrappers or context objects that merely add indirection. Keep related state together when its purpose and lifetime match. Prefer explicit parameters otherwise. Preserve correctness, meaningful diagnostics, readable modular code and comments explaining non-obvious intent.

Resolve routine implementation choices from the authorities and evidence. Escalate unsettled semantic or architectural decisions and costly-to-reverse trade-offs with evidence and a recommendation. Continue independent authorised work.

Use `./tmp` for untracked temporary snippets and artefacts. Clean up artefacts in `./tmp` after they are no longer needed.

## Testing

Follow the testing authority. Add or strengthen tests when changed behaviour or a real invariant lacks adequate coverage. Prefer extending or consolidating existing tests over new redundant cases.

User-visible language and project behaviour belongs in `tests/cases/`, local invariants in the owning subsystem's test directory and end-to-end or multi-module Rust harness tests in `src/compiler_tests/`. Prefer one primary owner per behaviour, meaningful runtime or artefact assertions, and shared inputs with backend-specific expectations for parity. Benchmark fixtures are not correctness coverage.

## Documentation and status

Modify documentation only when explicitly requested, approved or required by a user-provided plan, subject to these maintenance rules:

- Update the progress matrix for changes to implementation status, rejection behaviour, backend or test coverage, not pure refactors or prose corrections.
- Update `index.md` when modules, files or folders move, are renamed or fundamentally change behaviour.
- Delete a completed plan and its roadmap entry in the same completion commit, following `Adding and maintaining plans` in the roadmap.
- Follow the audit guide's recording lanes: correctness findings in the bug queue, other kinds in formal reports and indices. Only audit runs record new coverage. Mark existing audit-log rows stale when implementation or verification materially changes their recorded scope.
- Record concrete incidental bugs, documentation gaps, test weaknesses, redundancy and efficiency concerns in `docs/bug-reports.md` rather than expanding the task. Label unverified suspicions and remove entries in the resolving commit.

Canonical language, compiler and build references describe accepted design. Keep implementation status in progress matrices and open design questions in the roadmap or linked research. Report other documentation made inaccurate as a follow-up. Rebuild generated `docs/_release/**` through the compiler, never edit it directly.

## Validation and benchmarking

The validation authority owns gate scope and cadence, including older plan and agent-workflow instructions. Use focused checks during feature-branch iteration, `just validate` at important integration boundaries and `just validate-full` for final merge readiness and releases. Every commit landing on `main`, including documentation-only commits, requires passing full-gate evidence for its resulting tree. Intermediate feature commits do not each require the full gate. Run affected feature lanes as needed and follow the validation authority for tagged-release matrix policy.

Documentation-only branch checkpoints use the documentation gate. Reuse valid evidence for the same tree and build configuration. Run checks that resolve uncertainty or validate the change, not repeated checks with no new evidence. Report exact commands, scope, results and unrun checks. Prefer `--terse` for Moth check diagnostics.

Use `just bench-check` when performance evidence is needed, not by default. Follow `benchmarks/README.md` for instrumentation, timing and counters. Keep raw benchmark/profiling data local. Profiling attributes work and is not proof of correctness or improvement.

## Slice review

Before accepting each non-trivial slice or completed plan, review the actual changed state and relevant adjacent owners:

- Confirm design, stage ownership, correctness and failure lanes.
- Check for removable or duplicated code, unnecessary abstractions, stale paths and readability problems introduced or exposed by the change.
- Confirm meaningful regression coverage, required status and audit-log maintenance, and the appropriate validation evidence.

This is a self-review, not another agent invocation or a formal codebase audit. It needs no report or new coverage entry. Equivalent review during an orchestrated phase may satisfy it.

After context loss or compaction, restore the applicable rules, task scope and routed authorities that are no longer reliably available. Do not reload unchanged material already present in context.
