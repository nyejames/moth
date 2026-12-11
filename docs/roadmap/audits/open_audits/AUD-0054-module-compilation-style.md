# AUD-0054: Module compilation service style

- State: `complete`
- Kind: `Style`
- Area: `frontend.module_compilation` - module compilation service, stages, context, options, artefact, outcome, prepared, external imports and generated-request materialisation (excluding generated convergence)
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Several in-scope files (transaction.rs, requests.rs, artefacts.rs, known.rs, service.rs, constraint_convergence.rs) were last touched by BC-06 commits between 2026-11-28 and 2026-12-01, so line numbers may drift while that work lands.`

## What was inspected

Read in full, following the normal path (`compile_module` -> `run_semantic_stages` -> generated materialisation -> interface finalisation -> artefact assembly) and the failure paths (diagnosed interface draft, Never proof cycle, recursive generic request and the infrastructure failures in seed merging):

- `src/compiler_frontend/module_compilation/mod.rs`
- `src/compiler_frontend/module_compilation/service.rs` (every function, including `run_semantic_stages` end to end)
- `src/compiler_frontend/module_compilation/context.rs`
- `src/compiler_frontend/module_compilation/options.rs`
- `src/compiler_frontend/module_compilation/outcome.rs`
- `src/compiler_frontend/module_compilation/prepared.rs`
- `src/compiler_frontend/module_compilation/stages.rs` (only `lower_hir` and `seed_call_summaries` audited, see Limitations)
- `src/compiler_frontend/module_compilation/external_imports.rs`
- `src/compiler_frontend/module_compilation/artefact.rs`
- `src/compiler_frontend/module_compilation/generated/mod.rs`
- `src/compiler_frontend/module_compilation/generated/known.rs`
- `src/compiler_frontend/module_compilation/generated/artefacts.rs`
- `src/compiler_frontend/module_compilation/generated/transaction.rs`
- `src/compiler_frontend/module_compilation/generated/requests.rs`
- `src/compiler_frontend/module_compilation/generated/provider_materialisations.rs` (generic half audited)
- `src/compiler_frontend/module_compilation/generated/materialisation.rs`
- `src/compiler_frontend/module_compilation/generated/never_proofs.rs`
- `src/compiler_frontend/module_compilation/generated/constraint_convergence.rs` (including its inline test module)

Context read but not audited: `public_interface/direct_projection.rs` (draft build result), `hir/functions.rs` (origin seeds), `analysis/borrow_checker/types.rs` (`total_state_snapshots`), `builder_surface/external_import_providers/resolution_table.rs`, `symbols/path_interner/fork.rs` (`render_portable`), and the transaction accessor call sites in excluded `generated/convergence*.rs` and `hir/constraint_verification.rs` (grep only, as caller evidence).

## Authorities read

- `AGENTS.md` and `docs/developer-docs/style-guide/style-guide.mtf` in full; `docs/developer-docs/style-guide/testing.mtf` > `Test location and module layout`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/style.md`
- `docs/compiler-design-overview.md`: opening authority text, `Task-reading guide`, `Architectural invariants`, `Compiler input and result boundary` and `Generated concrete functions`
- `docs/build-system-design.md`: opening authority text, `Architectural invariants` and `Generated-function boundary`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area (`module_compilation/**` is listed under `Never audited`). AUD-0025 (Style, `analysis.numeric_proofs`) covered only the numeric-proof invocation sites.
- `docs/roadmap/completed_audits_log.md`, `docs/roadmap/audits/closed_audits/` and `docs/bug-reports.md`: nothing covers this area.
- Sibling run AUD-0053 (Redundancy, same area) records the duplication findings. This report links rather than repeats them.
- Active plans: the BC-06 redesign owns `generated/convergence.rs` (excluded). No active plan restructures `service.rs` or the generated transaction.

## Findings

### AUD-0054-F01: `run_semantic_stages` is a 770-line function with stale step landmarks

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `run_semantic_stages` spans `service.rs:386-1153`, the landmarks are `// 1.` (447), `// 2.` (464), `// 3.` (548), `// 4b.` (757) and `// 6.` (879) with no 4, 5 or 7, and the banner is at `1089-1091`.

#### Evidence

`run_semantic_stages` runs from `service.rs:386` to `service.rs:1153`. Its only callers are `compile_module` (`167`) and `compile_module_for_boracle` (`288`). In one body it performs:

- portable path rendering for external-import lookup (`412-442`)
- facade seed projection and role validation (`488-512`)
- public origin indexes (`525-546`)
- AST build and result destructuring (`555-595`)
- per-surface projection-input selection (`616-639`)
- draft building with its own diagnostic capture (`641-684`)
- cross-surface origin merging (`685-704`)
- private origin seeding (`709-720`)
- request installation and registration (`726-756`)
- template validation (`766-773`)
- the materialisation union and detach (`779-807`)
- function seed merging (`809-835`)
- const fragment resolution and entry metadata (`837-876`)
- HIR lowering, Boracle early return, seeding, materialisation, Never-cycle capture and convergence (`878-1013`)
- interface finalisation and role split (`1023-1078`)
- resource-table unwrapping (`1079-1087`)
- borrow logging (`1093-1104`), import candidates (`1106-1114`) and artefact assembly (`1119-1152`)

The step landmarks no longer match this sequence. They read `// 1.` (`447`), `// 2.` (`464`), `// 3.` (`548`), `// 4b.` (`757`) and `// 6.` (`879`), with no step 4, 5 or 7. The body also carries a decorative banner (`1089-1091`), which the style checklist rejects.

#### Counter-explanation tested

The style guide allows longer functions that are "one coherent operation" and warns against scattering state. The sequence is one transaction, and ownership moves make some splits awkward: `sorted` moves into AST construction, `module_ast` into HIR, and `module_resources` must be released before lowering. Those constraints argue against splitting the move-heavy spine, not against extracting the self-contained blocks between moves. Projection-input selection, origin merging, the materialisation union, entry-metadata resolution and interface finalisation each take borrowed or already owned values and return one value. The function's own doc comment (`378-385`) promises a readable pipeline. The style guide asks that "the main function for a module or pass should also read as a sequence of named steps".

#### Violated contract or cost

Style guide > `Function size`, `Readable Rust style` and `Comments as reading landmarks`. A maintainer adding a semantic stage (the design says new local stages belong in this service) must read about 770 lines to find the insertion point. The numbered landmarks misdirect them, since step 5 doesn't exist and "4b" has no "4a". Seven internal-failure sites are spread through the body, so the error paths are hard to audit together.

#### Root owner

`src/compiler_frontend/module_compilation/service.rs`.

#### Suggested correction

Keep the move-carrying spine in `run_semantic_stages` and extract named steps for the self-contained blocks: facade projection (seeds, inputs and drafts), function-origin seeding, materialisation-union detach, entry-metadata resolution, and interface finalisation with role split. Replace the numbered comments with landmarks that match the remaining sequence, and remove the banner. Splitting the file isn't required.

#### Fix scope and preserved invariants

`service.rs` only. Preserve stage order, the borrow and release ordering of `module_resources`, warning order, diagnostic capture contents and every internal-failure condition.

#### Required validation

`cargo check` with default features and with `--features boracle` and `timers`; module compilation and generated-function tests.

#### Linked findings

AUD-0053-F01, AUD-0053-F03, AUD-0053-F07.

### AUD-0054-F02: Long crate paths are spelled inline although the module already imports them

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `Arc`, `FxHashMap` and `PathId` are imported (`service.rs:74`, `81`, `86`) yet spelled in full at `540`, `565` and `1223-1228`. The other cited inline paths (`784`, `793`, `973`, `1027`, `1129`, `materialisation.rs:465`, `constraint_convergence.rs:358`) are present and none is feature-gated.

#### Evidence

- `service.rs:540` and `565` use `std::sync::Arc::new` and `std::sync::Arc::clone` although `Arc` is imported at `service.rs:86` and used bare elsewhere (`675`, `971`).
- `service.rs:1223-1228` spells the parameter type `std::sync::Arc<rustc_hash::FxHashMap<crate::compiler_frontend::symbols::path_interner::PathId, crate::compiler_frontend::semantic_identity::OriginTraitId>>` although `Arc`, `FxHashMap` and `PathId` are imported (`74`, `81`, `86`). Only `OriginTraitId` is missing from the existing `semantic_identity` import.
- `service.rs:784` and `793` annotate closure parameters with `crate::compiler_frontend::public_interface::PublicDeclarationRecord` and `PublicEvidenceRecord`, inside a module that already imports from `public_interface` (`63-68`).
- `service.rs:973` calls `crate::compiler_frontend::ast::generic_functions::with_registered_type_projection` inline, and `service.rs:1027` uses `rustc_hash::FxHashSet` while `FxHashMap` is imported from the same crate.
- `service.rs:1129-1131` and `generated/materialisation.rs:465-467` build the placeholder table through `crate::compiler_frontend::symbols::path_interner::PathInternerBuilder::new()`. Rustfmt then splits the empty call across lines.
- `generated/constraint_convergence.rs:358` spells `crate::compiler_frontend::external_packages::ExternalFunctionId` in a signature although that module's `external_packages` import is on line 26.

#### Counter-explanation tested

Inline paths can be deliberate when an import would be unused in some feature builds. That applies to `crate::timing::TimingMetric` inside `timed_stage_attributed!`, which this finding excludes. None of the listed paths is feature-gated. Each type is used unconditionally, and most are already imported. A short qualified path can aid local reasoning, as the style guide allows, but these are full crate paths, the same shape as the guide's explicit `BAD` example.

#### Violated contract or cost

Style guide > `Imports`: "Import long paths at module scope, including types used only in signatures", with the fully qualified `crate::compiler_frontend::...` form shown as `BAD`. The inline paths push rustfmt into multi-line splits around trivial calls (`1129-1131`) and type annotations (`784-786`), which makes the already long stage function harder to scan.

#### Root owner

`service.rs`, `generated/materialisation.rs` and `generated/constraint_convergence.rs`.

#### Suggested correction

Add the missing names to the existing module-scope imports (`OriginTraitId`, `PublicDeclarationRecord`, `PublicEvidenceRecord`, `with_registered_type_projection`, `FxHashSet`, `PathInternerBuilder`, `ExternalFunctionId`) and use the bare names. Use the existing `Arc` import.

#### Fix scope and preserved invariants

Import and path spelling only. No behaviour change.

#### Required validation

`cargo check` across default features, `timers` and `boracle`, plus `cargo clippy`.

#### Linked findings

AUD-0053-F07 (the `build_ast_with_registered_types` signature carrying the longest path).

### AUD-0054-F03: Read-only constraint phases borrow the generated transaction mutably

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `build_sidecar_nodes`, `build_reverse_edges` and `run_worklist` take `&mut GeneratedFunctionTransaction` and call `sidecar_mut` (`186`, `251`, `288`) only to read HIR and reports. Only `write_back_sidecar_summaries` (`402`) mutates, and the read-only `sidecar` accessor documented at `transaction.rs:264-269` is already used by `constraint_verification.rs:307`, `323`.

#### Evidence

In `generated/constraint_convergence.rs`, `build_sidecar_nodes` (`172-233`), `build_reverse_edges` (`240-266`) and `run_worklist` (`268-308`) each take `transaction: &mut GeneratedFunctionTransaction` (`173`, `242`, `270`) and call `transaction.sidecar_mut(identity)` (`186`, `251`, `288`). They only read the returned sidecar's HIR and borrow report. Only `write_back_sidecar_summaries` (`393-435`, `sidecar_mut` at `402`) mutates.

`GeneratedFunctionTransaction::sidecar` exists for exactly this access. Its doc says: "verification reads every completed sidecar's final HIR and source owner after phase B; mutable access belongs only to the publication stages around it" (`generated/transaction.rs:266-269`). Other readers use it (`hir/constraint_verification.rs:307`, `323`).

#### Counter-explanation tested

`build_sidecar_nodes` might need mutable access for later writes. It writes only into local `nodes`, `bits` and `index`. The caller `converge_constraint_summaries` (`102-129`) holds `&mut` for the write-back phase, and it can reborrow immutably for the earlier phases without restructuring. No phase holds a sidecar reference across a transaction mutation.

#### Violated contract or cost

Style checklist > `Records and APIs`: "Prefer borrowing for read-only access when the ownership contract allows it". It also contradicts the accessor's own documented contract. A reader can't tell from the signatures which phases mutate summaries, which is the property the module doc stresses ("This pass is the only writer of the bits").

#### Root owner

`src/compiler_frontend/module_compilation/generated/constraint_convergence.rs`.

#### Suggested correction

Change the three read-only phases to take `&GeneratedFunctionTransaction<'_>` and call `sidecar`. Keep `&mut` and `sidecar_mut` only in `write_back_sidecar_summaries`.

#### Fix scope and preserved invariants

Signatures and accessor calls in one file. Preserve worklist order and write-back behaviour.

#### Required validation

`cargo check`; constraint convergence tests and `generated/tests/constraint_summary_tests.rs`.

#### Linked findings

AUD-0053-F06, AUD-0054-F04.

### AUD-0054-F04: Constraint convergence keeps a 285-line test module inside the production file

- State: `closed`
- Resolution: Moved the existing constraint-convergence tests to `generated/tests/constraint_convergence_tests.rs` and kept the original child module name.
- Remediation verification: Independent review confirmed identical production code and the same two test bodies after formatting. The combined 91-test constraint filter passed.
- Kind: `Style`
- Verification: confirmed with correction - the inline module at `constraint_convergence.rs:489-774` holds four fixture helpers and two tests, not two fixtures. Its tests call only `converge_constraint_summaries`, and it is the only inline `mod tests {` in `module_compilation`.

#### Evidence

`generated/constraint_convergence.rs:489-774` is an inline `#[cfg(test)] mod tests { ... }` holding four fixture helpers (`provider_origin`, `literal_expression`, `summary_with_bits`, `dead_handler_module`) and two tests. It's the only inline test module in `module_compilation`. Every other file in the area wires tests through `#[cfg(test)] #[path = "tests/<name>.rs"] mod tests;`, for example `generated/transaction.rs:473-475`, `generated/never_proofs.rs:140-142` and `generated/provider_materialisations.rs:359-361`. The area already has `generated/tests/constraint_summary_tests.rs` for end-to-end coverage of the same pass.

#### Counter-explanation tested

Unit tests may stay beside private items they exercise. The two tests call only `pub(crate) converge_constraint_summaries` plus public HIR and summary constructors, and a `#[path]` child module keeps `super::*` access anyway. The testing guide doesn't allow an inline exception.

#### Violated contract or cost

`docs/developer-docs/style-guide/testing.mtf` > `Test location and module layout` ("Tests live outside production implementation files. Put module-specific Rust tests under the module's `tests/` directory"), AGENTS.md > Testing, and the style checklist ("Test code belongs in its owning `tests/` directory"). More than a third of the file (285 of 774 lines) is fixture HIR that a reader of the production pass has to scroll past.

#### Root owner

`src/compiler_frontend/module_compilation/generated/constraint_convergence.rs`.

#### Suggested correction

Move the module body to `generated/tests/constraint_convergence_tests.rs` and wire it with the area's standard `#[cfg(test)] #[path = ...] mod tests;` form. The two unit tests may also be folded into `constraint_summary_tests.rs` if a Tests triage prefers one owner, but that is outside this Style finding.

#### Fix scope and preserved invariants

A file move. Test names and assertions stay unchanged.

#### Required validation

The filtered constraint-convergence tests.

#### Linked findings

AUD-0054-F03.

### AUD-0054-F05: Source path rendering hides a panic inside a fallible-looking iterator chain

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `service.rs:415-442` collects into `Result<Vec<_>, PreparedFailure>` while the only `Err` producer is a diverging `compiler_bug!`. The block reads only `candidate_source_ids`, the source database and the string table, not header syntax, and its sole consumer is at `1109`.

#### Evidence

`service.rs:415-442` builds `source_logical_paths` with a nested `map` / `get` / `map` / `ok_or_else` chain collected into `Result<Vec<_>, PreparedFailure>` and propagated with `?`. The `ok_or_else` closure calls `compiler_bug!`, which diverges, so the chain never produces `Err`. The `PreparedFailure` type, the `collect` into `Result` and the `?` are inferred plumbing with no reachable error path. The surrounding `if context.project_path_resolver.is_some()` gate and the comment ("before header syntax is consumed") also don't name the dependency they guard: nothing in the block reads header syntax. The result is used only at `1108-1114`, about 670 lines later.

#### Counter-explanation tested

The `ok_or_else` form could be chosen to keep the closure's type uniform. An explicit loop with `unwrap_or_else(|| compiler_bug!(...))` keeps the same invariant panic without inventing an error type, and the style guide explicitly prefers explicit loops when closures would infer `Result<_, ...>`. Missing sources are proven impossible because candidate IDs come from the same boundary database, so `compiler_bug!` is the correct lane. The finding concerns presentation only.

#### Violated contract or cost

Style guide > `Returning errors` ("Prefer explicit loops when iterator closures would infer `Result<_, DiagnosticDraft>`") and `Avoid clever Rust` ("nested iterator chains with side effects"). A reviewer reads a fallible collection and looks for the error path, which doesn't exist. The misleading comment and the long distance to the consumer make it unclear why the block runs first.

#### Root owner

`src/compiler_frontend/module_compilation/service.rs`.

#### Suggested correction

Rewrite as an explicit loop that pushes each rendered path and panics through `compiler_bug!` on a missing source, with no `Result`. Move it beside its consumer (`1106-1114`), or into a named helper, if ordering doesn't require it to run before AST construction. If ordering does matter, state why in the comment.

#### Fix scope and preserved invariants

`service.rs`. Preserve candidate order, the resolver-absent empty vector and the `compiler_bug!` condition.

#### Required validation

`cargo check`; module compilation tests with external providers.

#### Linked findings

AUD-0054-F01.

### AUD-0054-F06: The preparation anchor path is cloned only to be reborrowed

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `preparation_anchor_path<'a>(&self, source_files: &'a SourceDatabase) -> Result<&'a Path, _>` borrows only the database (`prepared.rs:144-161`), so the `.to_path_buf()` / `.as_path()` pair at `service.rs:121-124` and `249-252` is unnecessary. This overlaps AUD-0053-F01 by explicit cross-link.

#### Evidence

Both services do the same anchor-path round trip: `service.rs:121-124` and `249-252`.

```rust
let module_anchor_path = prepared
    .preparation_anchor_path(context.source_files)?
    .to_path_buf();
let module_anchor_path = module_anchor_path.as_path();
```

`PreparedModuleInput::preparation_anchor_path<'a>(&self, source_files: &'a SourceDatabase) -> Result<&'a Path, _>` returns a path borrowed from the source database, not from `prepared` (`prepared.rs:144-161`). The very next line, `entry_point_path` (`service.rs:125`, `253`), has the same signature shape and is used without a clone, while `prepared` is consumed afterwards.

#### Counter-explanation tested

A clone would be needed if the returned path borrowed `prepared`, which is destructured on the following lines. It doesn't. The lifetime is tied to `context.source_files`, which outlives both services' bodies, as the uncloned `entry_point_path` demonstrates.

#### Violated contract or cost

Style guide > `Copies and cloning` ("Prefer moving or borrowing before cloning"). The shadowed `PathBuf` / `&Path` pair suggests a lifetime constraint that doesn't exist. It also blocks extracting the shared setup into a helper that returns borrowed inputs (AUD-0053-F01).

#### Root owner

`src/compiler_frontend/module_compilation/service.rs`.

#### Suggested correction

Bind `let module_anchor_path = prepared.preparation_anchor_path(context.source_files)?;` directly in both services.

#### Fix scope and preserved invariants

Two lines in each service. No behaviour change.

#### Required validation

`cargo check` with default features and `--features boracle`.

#### Linked findings

AUD-0053-F01.

## Checked and clean

- **`mod.rs` (module and generated).** Both explain ownership, exclusions and why visibility is narrowed. The re-export set keeps `stages` from becoming a second raw-stage entry point.
- **`compile_module` outcome classification.** The diagnosed, infrastructure and compiler-bug lanes stay visibly separate (`service.rs:191-230`). The Boracle mismatch arms use `compiler_bug!` for a proven internal impossibility.
- **`SemanticStageInputs` and `CompleteSemanticStage`.** These are named bundles with a shared purpose and lifetime, documented with why they exist. They aren't catch-all contexts.
- **`ModuleCompilationContext`.** Immutable borrowed fields are documented with their owner and lifetime, with no hidden mutable state.
- **`options.rs` (non-const part).** Constants carry intent and ownership, and `AstRecoveryPolicy` names its two construction routes.
- **`prepared.rs`.** Accessors return typed absence (`Option<&Path>`) rather than fabricating an entry, and `facade_surface_roots` groups its role match by meaning.
- **`outcome.rs` and `artefact.rs` data shapes.** Lanes match the design's four-lane artefact contract. Entry metadata is a typed presence, and the boxed success payload is justified.
- **`external_imports.rs`.** Explicit loops, a named compatibility check and deterministic package-ID ordering.
- **`never_proofs.rs`.** A small enum key with documented domain semantics and a clear accumulate-then-check API.
- **`transaction.rs` state machine.** `GeneratedRequestEntry` and `GeneratedRequestState` are enums for real states, not booleans. Duplication inside it is recorded in AUD-0053-F04.
- **`known.rs` and `provider_materialisations.rs` (generic half).** Small, explicit lookups. Preflight-then-record keeps publication transactional and readable.
- **`materialisation.rs` failure handling.** Recursive-request diagnosis, missing-declaring-context infrastructure failure and the table return before `?` on `lowered` keep the requester tables intact on every exit. The `clippy::too_many_arguments` allows carry stated reasons. The duplication inside it is recorded in AUD-0053-F05.
- **Naming.** No `ctx`, `ty` or other opaque abbreviations outside tiny scopes in the audited code.

## Limitations

- **Excluded by assignment:** `generated/convergence.rs` and `generated/convergence/**`, plus const-publication-specific code (`PublishedConstFunction` and the const maps and methods in `provider_materialisations.rs`, and `ConstExecutionLimits` with its constants in `options.rs`).
- **Excluded as BC-06-moving:** the borrow-stage wrappers in `stages.rs` (`stabilize_call_metadata`, `check_borrows`, `refresh_call_mutation_effects`), including their renaming import aliases (`check_borrows_attributed as check_hir_borrows` and similar). Those aliases look like a candidate under style guide > `Imports` ("Avoid aliasing unless it clearly improves readability"), but they serve code consumed only by excluded convergence. Also excluded: the ordered-allocation tail of `validate_completed_generated_record` (`artefacts.rs:221-258`).
- **Already covered:** the numeric-proof invocation sites were covered by AUD-0025.
- **Tests:** test files were read only as caller evidence, except for the placement of the inline module in F04.
- **No execution:** no builds, `rustfmt` or `clippy` runs.

## Verification

- Date: 2026-12-03, independent verifier, at the current tree (production code unchanged from `4d054da6`).
- Re-checked: every cited location for F01-F06 in `service.rs`, `prepared.rs`, `generated/{constraint_convergence,transaction,materialisation}.rs` and `hir/constraint_verification.rs`, the `#[path]` test wiring of sibling files, and the import blocks. Exclusions (generated `convergence*`, BC-06 borrow wrappers, const publication) do not cover any finding.
- Result: 5 confirmed, 1 corrected (F04 fixture count), 0 rejected.
- Limitation: static verification only. No builds, `rustfmt`, `clippy` or tests were run.
