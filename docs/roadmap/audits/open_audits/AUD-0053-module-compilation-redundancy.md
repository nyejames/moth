# AUD-0053: Module compilation service redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.module_compilation` - module compilation service, stages, context, options, artefact, outcome, prepared, external imports and generated-request materialisation (excluding generated convergence)
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Several in-scope files (transaction.rs, requests.rs, artefacts.rs, known.rs, service.rs, constraint_convergence.rs) were last touched by BC-06 commits between 2026-11-28 and 2026-12-01, so line numbers may drift while that work lands.`

## What was inspected

Read in full (production code under audit):

- `src/compiler_frontend/module_compilation/mod.rs`
- `src/compiler_frontend/module_compilation/service.rs`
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
- `src/compiler_frontend/module_compilation/generated/provider_materialisations.rs` (generic half audited, see Limitations)
- `src/compiler_frontend/module_compilation/generated/materialisation.rs`
- `src/compiler_frontend/module_compilation/generated/never_proofs.rs`
- `src/compiler_frontend/module_compilation/generated/constraint_convergence.rs`

Context read but not audited (caller, producer or owner evidence):

- `src/compiler_frontend/public_interface/direct_projection.rs` (`PublicInterfaceDraftBuildResult` and the `function_origin_seeds` derivation)
- `src/compiler_frontend/public_interface/receiver_projection.rs` (`CallableSeed`)
- `src/compiler_frontend/hir/functions.rs` (`FunctionOriginSeed`, `HirFunctionOriginLookup::from_public_and_private_seeds`)
- `src/compiler_frontend/ast/generic_functions/materialisation/stable_types.rs` (`impl NominalOriginResolver for TypeEnvironment`)
- `src/compiler_frontend/analysis/borrow_checker/types.rs` (`BorrowAnalysis::total_state_snapshots`)
- `src/builder_surface/external_import_providers/resolution_table.rs` (`resolved_imports_for_source_files`)
- `src/compiler_frontend/symbols/path_interner/fork.rs` (`render_portable`)
- Caller sites of `install_generated_request_contracts` in `src/compiler_frontend/ast/generic_functions/tests/frozen_body_tests.rs`
- Caller sites of the transaction accessors in `generated/convergence.rs`, `generated/convergence/allocation.rs` and `hir/constraint_verification.rs` (grep only, as caller evidence)
- Path-table installers in `src/build_system/create_project_modules/{module_artifact_store,generated_store}.rs` (grep only)
- Header of `generated/tests/constraint_summary_tests.rs` and `generated/tests/*` wiring (caller evidence only)

## Authorities read

- `AGENTS.md` and `docs/developer-docs/style-guide/style-guide.mtf` in full; `docs/developer-docs/style-guide/testing.mtf` > `Test location and module layout`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `docs/compiler-design-overview.md`: opening authority text, `Task-reading guide`, `Architectural invariants`, `Compiler input and result boundary` (all subsections) and `Generated concrete functions`
- `docs/build-system-design.md`: opening authority text, `Architectural invariants` and `Generated-function boundary`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. `module_compilation/**` is listed under `Never audited`. The `analysis.numeric_proofs` row (AUD-0022 to AUD-0025) already covers the numeric-proof invocations in `service.rs` and `generated/materialisation.rs`, so those were not re-audited.
- `docs/roadmap/completed_audits_log.md`: only a historical mention that a `contract.module_compilation_handoff` scope was never registered. No earlier resolution covers this area.
- `docs/roadmap/audits/closed_audits/`: no report covers this area.
- `docs/bug-reports.md`: no entry names `module_compilation`, the generated transaction or request canonicalisation.
- Active plans: `production-borrow-checker-bc06-redesign.md` owns `generated/convergence.rs` (excluded). `const-functions-evaluation-foundation-and-semantics-plan.md` already removed `FrontendBuildProfile` propagation through `module_compilation/{context,service}.rs`. `generics-core-bindings-and-file-backed-js-wat-plan.md` names `module_compilation/generated/` as generated ownership without scheduling a restructure. None of the findings below duplicates an active plan step.

## Findings

### AUD-0053-F01: The two compiler services duplicate the whole prepared-input setup

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `service.rs:112-187` and `239-308` repeat the same anchor/entry resolution, payload destructure, `validate()`, origin lookup, `CompilerFrontend::new` and `SemanticStageInputs` literal; `preparation_anchor_path` returns `&'a Path` tied to `source_files` (`prepared.rs:144-161`), so the clone is not required.

#### Evidence

`compile_module` (`service.rs:119-165`) and `compile_module_for_boracle` (`service.rs:249-287`) execute the same 45-line prologue step for step:

- resolve `preparation_anchor_path(...)`, clone it with `.to_path_buf()` and reborrow it (`121-124`, `249-252`)
- resolve `entry_point_path`, `synthesizes_entry_start`, `preparation_anchor` and `facade_surface_roots` (`125-128`, `253-256`)
- destructure the same eight `PreparedModuleInput` fields (`130-140`, `257-267`)
- call `resolved_file_references.validate()?` (`141`, `268`)
- look up `module_origin` through `source_module_origins.origin_for(...)` with an identical `compiler_bug!` (`147-156`, `269-278`)
- construct `CompilerFrontend::new` with identical arguments (`157-165`, `279-287`)
- build an identical `SemanticStageInputs` literal (`172-185`, `293-306`)

The only differences are the `compiler_bug!` message prefix and the `SemanticStageRequest` passed to `run_semantic_stages`. The divergent part of the two services is already isolated in `run_semantic_stages` and the final match.

#### Counter-explanation tested

The Boracle service is feature-gated and returns `PreparedFailure` while `compile_module` returns `Box<InfrastructureErrors>`. Both lanes already convert from `InfrastructureFailure` through `?`, which is the only error the prologue produces, so one helper returning `InfrastructureFailure` serves both. The `.to_path_buf()` clone is the one obstacle to returning borrowed setup from a helper. `PreparedModuleInput::preparation_anchor_path` borrows from `source_files`, not from the payload (`prepared.rs:144-161`), and the sibling `entry_point_path` is already used without a clone, so that obstacle is removable (see AUD-0054-F06). The Boracle service is a deliberate separate service per its doc comment (`service.rs:233-237`), and this finding keeps it separate. Only the shared setup is duplicated.

#### Violated contract or cost

AGENTS.md: "Keep one current implementation path" and "Share only identical behaviour with a clear owner". Every change to how a prepared module becomes a frontend run (a new prepared field, a new validation, a different origin lookup) must be made twice, and the Boracle copy compiles only under `--features boracle`, so a missed edit is invisible to default builds.

#### Root owner

`src/compiler_frontend/module_compilation/service.rs`.

#### Suggested correction

Consolidate locally. Extract one private step that consumes `PreparedModuleInput` and the context and returns the `CompilerFrontend` plus `SemanticStageInputs`, then have both services call it before `run_semantic_stages`. Drop the anchor-path clone so the step can return borrowed setup.

#### Fix scope and preserved invariants

`service.rs` only. Preserve the typed result lanes of each service, the Boracle service's early validated-HIR return, the `compiler_bug!` for a missing anchor origin and the order in which prepared identities are resolved before the payload is consumed.

#### Required validation

`cargo check` with default features and with `--features boracle`; filtered module compilation and Boracle service tests.

#### Linked findings

AUD-0054-F06 (the unnecessary anchor-path clone that blocks a borrowed helper). AUD-0054-F01 (`run_semantic_stages` length).

### AUD-0053-F02: Request canonicalisation re-derives its projection inputs instead of reusing their owners

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `GeneratedRequestNominalOrigins` (`requests.rs:36-72`) repeats the `TypeEnvironment` resolver in `stable_types.rs:591-610`, the resolver/context trio is built at `requests.rs:181-194` and again at `296-308`, and every caller (two production, three test) passes `X.context().generic_function_templates()` as `templates`.

#### Evidence

- `GeneratedRequestNominalOrigins` (`generated/requests.rs:36-72`) resolves a `NominalTypeId` through `type_id_for_nominal_id`, then `canonical_identity_for_type_id`, then requires `CanonicalTypeIdentity::SourceNominal`. `impl NominalOriginResolver for TypeEnvironment` (`ast/generic_functions/materialisation/stable_types.rs:591-610`) performs exactly the same three-step lookup over the same `TypeEnvironment`. The request resolver wraps nothing except that environment.
- `install_generated_request_contracts` builds the nominal resolver, the generic-parameter resolver and a `CanonicalTypeProjectionContext` inside its per-request loop (`requests.rs:181-194`). For the same request it then calls `canonicalize_generated_request_evidence`, which builds the same three values again from the same inputs (`requests.rs:296-308`).
- `install_generated_request_contracts` takes `materialisation_context: &ModuleMaterialisationCapture` and a separate `templates: &FxHashMap<PathId, GenericFunctionTemplate>` (`requests.rs:151-152`). Every caller passes `X.context()` and `X.context().generic_function_templates()` for the same `X`: `service.rs:730-733`, `generated/materialisation.rs:285-286` and the three test calls in `ast/generic_functions/tests/frozen_body_tests.rs` (4407-4410, 4450, 4549-4552). The evidence helper already reads `materialisation_context.generic_function_templates()` directly (`requests.rs:301`), so the two paths derive one value two ways.

#### Counter-explanation tested

The two nominal resolvers use different failure lanes: the request copy panics through `compiler_bug!` while the `TypeEnvironment` impl returns `InfrastructureFailure` tagged `GenericMaterialisation`. AGENTS.md reserves `compiler_bug!` for proven-impossible states and routes internal failures not proven impossible to `InfrastructureFailure`. A requester type argument without a source-nominal identity isn't locally proven impossible here, so reusing the existing impl keeps the stricter lane rather than losing one. The separate `templates` parameter could exist so a caller can pass a different template map. No caller does, and the evidence helper already ignores the parameter. Rebuilding the projection context is cheap. The finding rests on duplicated construction and parallel derivation rather than claimed speed.

#### Violated contract or cost

AGENTS.md: "Reuse existing utilities. Look before you write" and "Derive cheap secondary values rather than maintaining parallel state". Two resolvers for one canonical lookup can drift in which identities they accept. The duplicated context construction means a change to request projection (another resolver, a different registry) has two sites in one file.

#### Root owner

`src/compiler_frontend/module_compilation/generated/requests.rs`, reusing the `TypeEnvironment` resolver owned by `ast/generic_functions/materialisation/stable_types.rs`.

#### Suggested correction

Move to the owner and consolidate locally. Delete `GeneratedRequestNominalOrigins` and pass `&materialisation_context.type_environment` as the nominal resolver. Build the projection context once per call, before the loop, and pass it to the evidence helper. Remove the `templates` parameter and read the map from the capture. Also check whether the separate `external_registry` argument is always the capture's own registry. If so, remove it too.

#### Fix scope and preserved invariants

`requests.rs` and its five callers. Preserve request identity bytes, evidence ordering, collision detection against installed contracts and the generic-parameter fallback scan over templates.

#### Required validation

Generic request and frozen-body tests (`frozen_body_tests`), generated materialisation tests and selected generic `tests/cases/` scenarios.

#### Linked findings

None.

### AUD-0053-F03: The function-origin merge repeats a cross-surface conflict check that cannot fail

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `function_origin_seeds` is a filtered copy of the same immutable `callable_seeds` (`direct_projection.rs:241`, `358-365`), and `public_origins_by_path` (`service.rs:685-704`) already rejects any cross-surface conflict, so the branch at `service.rs:815-824` is unreachable.

#### Evidence

`run_semantic_stages` first folds every surface's `callable_seeds` into `public_origins_by_path` and returns an internal failure when one path maps to two origins (`service.rs:685-704`). Later it folds every surface's `function_origin_seeds` into `function_seed_origins` with a second conflict check and its own internal-failure message (`service.rs:809-831`).

`function_origin_seeds` is a filtered projection of the same surface's `callable_seeds`, copying `path` and `origin` unchanged (`public_interface/direct_projection.rs:358-365`). Any path-to-origin conflict between surfaces in the second set must already be a conflict in the first, so the second error branch (`service.rs:815-824`) is unreachable once the first check has passed. The second loop's only live job is dropping duplicate paths across surfaces.

#### Counter-explanation tested

The second check could guard against a future builder that derives `function_origin_seeds` independently. Today the builder owns that derivation in one place, and AGENTS.md rejects defensive branches for unproduced states. `HirFunctionOriginLookup::from_seeds` may also reject duplicate paths, which would explain why deduplication is needed. That keeps deduplication but not the conflict comparison or the second `FxHashMap<PathId, OriginFunctionId>`.

#### Violated contract or cost

AGENTS.md: "Keep one owner for each fact and rule". Two differently worded internal failures check one invariant. A reader of the 770-line stage sequence has to prove the second one redundant.

#### Root owner

`src/compiler_frontend/module_compilation/service.rs` (`run_semantic_stages`).

#### Suggested correction

Delete the second conflict check. Deduplicate `function_origin_seeds` by path with a set, relying on the earlier `public_origins_by_path` check as the single conflict owner. Alternatively, let the draft builder return its runtime-function filter so the service derives function seeds from `public_origins_by_path` directly.

#### Fix scope and preserved invariants

`service.rs`. Preserve the first conflict failure, surface-order determinism of the merged seeds and the public/private duplicate checks in `HirFunctionOriginLookup`.

#### Required validation

Module compilation tests covering modules with both `@mod` and `@package` facades that share declarations.

#### Linked findings

AUD-0054-F01.

### AUD-0053-F04: The generated transaction repeats one completed-record lookup and one completion check several times

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the identity-then-index lookup with paired `compiler_bug!` is repeated in `sidecar`, `sidecar_mut`, `sidecar_and_warnings_mut` and `summary_mut`; `summary` equals `summary_record(..).map(|r| &r.summary)` because `known.summary` is `known.record(..).map(..)`; the completion scan is identical in `retain_reachable_sidecars` and `finish`.

#### Evidence

In `generated/transaction.rs`:

- `sidecar` (`270-289`), `sidecar_mut` (`291-310`), `sidecar_and_warnings_mut` (`311-341`) and `summary_mut` (`343-362`) each repeat the same two-step lookup: `completed_by_identity.get(identity)` with a `compiler_bug!`, then `completed_records.get(_mut)(index)` with a second `compiler_bug!`. The messages differ only in wording. The private `completed_record` (`246-253`) already performs the non-panicking form of the same lookup.
- `summary` (`216-225`) repeats that lookup inline and falls back to `known.summary`. `known.summary` is just `known.record(identity).map(|record| &record.summary)` (`generated/known.rs:41-46`). So `summary(identity)` equals `summary_record(identity).map(|record| &record.summary)`, and `summary_record` already exists (`238-244`).
- `retain_reachable_sidecars` (`382-392`) and `finish` (`420-430`) open with the identical "every request reached `Complete`" scan and `compiler_bug!`.

#### Counter-explanation tested

Mutable and immutable accessors can't share one body in Rust without a small helper for each mutability. That is two helpers, not five copies. The distinct messages carry little extra diagnostic value: every message already names the identity and the transaction, and all are `compiler_bug!` states. The completion scan could differ between the two callers, but it doesn't, and both callers require the same invariant before they read completed records.

#### Violated contract or cost

AGENTS.md: "Share only identical behaviour with a clear owner" and "Deletion over addition". Five copies of one invariant lookup in a 475-line state machine make it harder to see which accessors differ in meaning. Any change to how completed records are indexed (for example after `retain_reachable_sidecars` renumbers them) must be repeated at each copy.

#### Root owner

`src/compiler_frontend/module_compilation/generated/transaction.rs`.

#### Suggested correction

Consolidate locally. Add one `completed_index(identity) -> GeneratedFunctionId` (or one immutable and one mutable completed-record accessor) that owns the `compiler_bug!` pair, and build `sidecar`, `sidecar_mut`, `sidecar_and_warnings_mut` and `summary_mut` on it. Define `summary` through `summary_record`. Extract the shared "all requests complete" assertion once.

#### Fix scope and preserved invariants

`transaction.rs` only. Preserve every panic site's trigger condition, local-before-known precedence in `summary`, and the request/completed renumbering in `retain_reachable_sidecars`.

#### Required validation

`generated/tests/transaction_tests.rs` and the generated convergence tests that exercise the accessors.

#### Linked findings

None.

### AUD-0053-F05: Generated request driving duplicates its fact projection, its driver loop and its materialisation input

Registration now shares `register_generated_requests`. Keep the driver and materialisation input under review: nested calls carry method-proof ancestry that root calls do not.

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the `GeneratedRequestFacts` closure is identical at `service.rs:738-748` and `materialisation.rs:299-309`, the nested loop (`354-372`) repeats the root driver body (`83-101`), and the two `ModuleMaterialisationInput` literals (`217-232`, `236-251`) and two `rebased_for_requester_with` calls differ only in receiver or table source.

#### Evidence

- **Request fact projection.** `service.rs:738-748` and `generated/materialisation.rs:299-309` both map each `CanonicalGeneratedRequest` to `GeneratedRequestFacts` with the same body: clone the identity, resolve `function_name` through the string table or fall back to `"<generated>"`, and copy `call_span`.
- **Driver loop.** `materialise_generated_request_roots` (`materialisation.rs:83-101`) loops over request IDs, reads `transaction.identity(..)` and `transaction.request_facts(..)`, builds a `MaterialisingRequest` and calls `materialise_generated_request`. The nested loop inside `materialise_generated_request` (`materialisation.rs:354-372`) repeats that body exactly. It differs only in which requester preparation and frontend it passes, and those are parameters of the root driver.
- **Materialisation input.** In the `Published` branch, the rebased and direct paths build two identical `ModuleMaterialisationInput` literals (`materialisation.rs:217-232` and `236-251`) and differ only in the receiver of `materialise_ast_at`. Inside the rebase path, two `rebased_for_requester_with(path_table, source_strings, ...)` calls (`196-201` and `205-210`) differ only in where the table pair comes from.

#### Counter-explanation tested

The nested loop might need to stay inline because it runs inside the closure that owns `generated_compiler`. The root driver takes `&mut CompilerFrontend` and the requester preparation as parameters, so the closure can call it with `&mut generated_compiler` and `&generated_context`. The `timers` context comes from `request.timing_context` in the nested case, which is also just an argument. The two `ModuleMaterialisationInput` literals sit on different receiver types (an owned rebased context and the borrowed published context). Selecting the receiver first, or building the input once before the branch, removes the copy without changing which context materialises.

#### Violated contract or cost

AGENTS.md: "Share only identical behaviour with a clear owner" and "Keep one current implementation path". A change to request display facts, to the per-request materialisation input (a new option field) or to the driving order must be made in two or three places, and the nested and root paths can drift silently.

#### Root owner

`src/compiler_frontend/module_compilation/generated/materialisation.rs`, with the fact projection belonging beside `CanonicalGeneratedRequest` in `generated/requests.rs` or `GeneratedFunctionTransaction::register_requests`.

#### Suggested correction

Consolidate locally. Give `CanonicalGeneratedRequest` (or the transaction) one conversion to `GeneratedRequestFacts` used by both registration sites. Have the nested loop call `materialise_generated_request_roots`. In the `Published` branch, resolve the optional rebase table pair once, then choose the materialising context and build one `ModuleMaterialisationInput`.

#### Fix scope and preserved invariants

`materialisation.rs`, `service.rs` and `requests.rs` or `transaction.rs`. Preserve depth-first nested ordering, Never-proof push order (after registration, before recursion), recursion detection, the `"<generated>"` fallback spelling and the rebase precedence (retained pair, then boundary pair, then spelling rebase).

#### Required validation

Generated materialisation, nested-request and Never-proof tests (`never_proofs_tests`, `transaction_tests`, generic `tests/cases/` scenarios including cross-package generics).

#### Linked findings

None.

### AUD-0053-F06: Constraint convergence builds base and sidecar nodes and private targets through parallel copies

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the per-function node loop is duplicated in `build_base_nodes` and `build_sidecar_nodes`, the module-private precedence is written in `target_node` (`77-86`) and `sync_leaf_maps` (`454-463`), and `complete()` is the only `completed_records` writer and panics on a duplicate identity, so the `dedup` is a no-op. The sort must stay because completion order is not identity order.

#### Evidence

In `generated/constraint_convergence.rs`:

- `build_base_nodes` (`131-170`) and `build_sidecar_nodes` (`172-233`) contain the same per-function loop: collect `function.id`, sort by index, look up the `public_call_summaries` entry or return `missing_summary`, push a `ConstraintNode`, push `ConstraintSummaryBits::from_summary`, and record the node in a `FunctionId -> usize` map. The copies differ only in the site value, the owner label and which index map receives the result.
- The module-private target rule (sidecar-owned identity first, then the base identity) is written twice: in `NodeIndex::target_node` (`77-86`) and in `sync_leaf_maps` (`454-463`).
- `build_sidecar_nodes` sorts and deduplicates the identities it collects from `completed_link_facts()` (`178-183`). `GeneratedFunctionTransaction::complete` already panics on a duplicate identity (`transaction.rs:194-200`), and `retain_reachable_sidecars` only removes rows, so the `dedup` has nothing to remove.

#### Counter-explanation tested

Base and sidecar nodes live in different index maps, and sidecars also register private and generated roots, so one helper can't do all of `build_sidecar_nodes`. It can still own the shared per-function loop and return its local map. The private-target rule in `sync_leaf_maps` could have intentionally different precedence from `target_node`. Reading both shows the same precedence, and the module doc comment states that leaf maps must see the same node values as the worklist. The file was last touched by BC-06 closeout commits, but this pass owns constraint bits, not borrow facts, and the duplication predates those edits.

#### Violated contract or cost

AGENTS.md: "Keep one owner for each fact and rule". If the private-target precedence changes in one place and not the other, the worklist would widen one node while write-back updates a different leaf. That is exactly the drift the module doc warns against.

#### Root owner

`src/compiler_frontend/module_compilation/generated/constraint_convergence.rs`.

#### Suggested correction

Consolidate locally. Extract one per-function node builder used by both node phases, move the module-private lookup into one `NodeIndex` method used by `target_node` and `sync_leaf_maps`, and drop the redundant `dedup`. Keep the sort only if `completed_link_facts` order isn't already the documented generated-identity order.

#### Fix scope and preserved invariants

`constraint_convergence.rs`. Preserve deterministic FIFO order (base ascending `FunctionId`, then sidecars in generated-identity order), provider-leaf immutability and the missing-summary failures.

#### Required validation

The inline constraint-convergence tests (or their relocated form) and `generated/tests/constraint_summary_tests.rs`.

#### Linked findings

AUD-0054-F03 and AUD-0054-F04 (same file).

### AUD-0053-F07: Thin forwarders and re-derived values remain around the service's stage calls

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `sort_headers` (`service.rs:1199-1205`) is a pure forwarder, `build_ast_with_registered_types` (`1213-1253`) only rebuilds `AstBuildRequest` and drains warnings (with an `Err(failure) => Err(failure)` arm, and sole caller passes `Some(..)` at `564`), `record_borrow_counters` repeats `BorrowAnalysis::total_state_snapshots` (`types.rs:94-99`, already called at `service.rs:1096`), and `ModuleCompilerMetadata` has both `from_hir_lowering` (one caller) and a literal in `materialisation.rs:477-481`.

#### Evidence

- `sort_headers` (`service.rs:1199-1205`) only calls `compiler.sort_headers(module_headers, resolved_file_references)` with the same arguments.
- `build_ast_with_registered_types` (`service.rs:1207-1253`) spreads `AstBuildRequest`'s fields into nine parameters, then rebuilds `AstBuildRequest` from them. Its only added work is draining `ast.warnings` into the caller's vector. Its `Err(failure) => Err(failure)` arm (`1251`) is a pass-through. Its `module_origin: Option<StableModuleOriginIdentity>` parameter receives `Some(...)` from the sole caller (`564`). The comment above the function (`1207-1208`) justifies the separate parameters by the cfg-gated timing context, but `AstBuildRequest` (`1232-1243`) already bundles every other parameter, and `headers_to_ast` takes the timing context separately. The function name doesn't describe either operation it performs.
- `record_borrow_counters` reimplements `BorrowAnalysis::total_state_snapshots` inline under the same `cfg(any(test, feature = "show_borrow_checker"))` gate (`service.rs:1318-1329` against `analysis/borrow_checker/types.rs:94-99`). The same function is called at `service.rs:1096`.
- `ModuleCompilerMetadata::from_hir_lowering` (`artefact.rs:203-213`) has one caller (`service.rs:1139`) and only copies `doc_fragments`. The sidecar producer builds the same struct with a literal instead (`generated/materialisation.rs:477-481`), so the type has two construction paths.

#### Counter-explanation tested

`sort_headers` might exist to give the stage a named step under `timed_stage_attributed!`. The macro accepts the method call directly, as the other stage invocations show (`service.rs:883-891`). `build_ast_with_registered_types` might isolate the timers-only parameter. The call site already passes `timing_context` under `cfg` to other functions without a wrapper (`service.rs:937-946`). The cfg-gated snapshot count must compile to `0` without the feature, which the existing method's identical gate already supports with one `cfg` block around the call.

#### Violated contract or cost

AGENTS.md: "Avoid wrapper types, forwarding helpers and context objects whose main effect is another navigation step" and "Reuse existing utilities". Each forwarder adds a jump while a reader traces the stage sequence. The reimplemented snapshot count would silently disagree with the borrow log if the analysis gained a new state map.

#### Root owner

`src/compiler_frontend/module_compilation/service.rs` and `artefact.rs`.

#### Suggested correction

Delete `sort_headers` and call the frontend method. Inline `build_ast_with_registered_types` as an `AstBuildRequest` built at the call site, followed by the warning drain, with a non-optional origin if `AstBuildRequest` allows it for this caller. Call `total_state_snapshots()` from the counter. Either delete `from_hir_lowering` in favour of the literal both producers can use, or use it in both.

#### Fix scope and preserved invariants

`service.rs`, `artefact.rs` and `generated/materialisation.rs`. Preserve warning order (AST warnings appended after binding and preparation warnings), counter values and timing attribution.

#### Required validation

`cargo check` with default features, `timers`, `detailed_timers` and `show_borrow_checker`; filtered module compilation tests.

#### Linked findings

AUD-0054-F01, AUD-0054-F02.

## Checked and clean

- **Service boundary versus build orchestration.** `compile_module` is the single production entry point for local semantic stages. The `stages` re-export restriction in `mod.rs` keeps it from becoming a second raw-stage path, matching `Canonical module compilation service`.
- **`SemanticStageRequest` and `SemanticStageOutput`.** They exist to share the validated-HIR prefix with Boracle without adding a Boracle outcome to `ModuleCompilationOutcome`. They're justified, and only the setup prologue is duplicated (F01).
- **`ModuleCompilationOutcome` and `ModuleSemanticResult` (`outcome.rs`) versus `CompiledModuleArtifact` (`artefact.rs`).** These are distinct ownership steps (unpublished compiler result versus build-published artefact), as the design requires. They aren't parallel structs.
- **`ModuleCompilationContext`.** Every field has a production reader. `global_string_table` and `global_path_table` are read only by published-materialisation rebasing, which is their documented purpose.
- **`FrontendOptions`, `AstRecoveryPolicy::from_frontend_options` and `configured_defaults`.** These are distinct production paths (project config versus no-config direct template and config services). The test-only `Default` is gated and documented.
- **`PreparedModuleInput` accessors.** `preparation_anchor`, `facade_surface_roots`, `entry_root_source` and `entry_point_path` each derive one retained identity. `preparation_anchor_path` and `entry_point_path` share a two-line lookup, which is too small to justify a helper.
- **`external_imports.rs`.** `collect_external_import_candidates` (base: source-owned availability plus final demand) and `collect_external_import_candidates_for_packages` (sidecar: reachable demand only) have distinct inputs. The base path delegates to the sidecar projection rather than duplicating it. `check_runtime_metadata_compatibility` is the single reconciliation owner.
- **`GeneratedFunctionId` versus `GeneratedRequestId`.** These are distinct ID domains (boundary or transaction completed index versus transaction request index) and aren't redundant newtypes.
- **`KnownGeneratedFunctions`.** This is a minimal borrowed view with no duplicated state.
- **`GeneratedFunctionDelta`** remap methods delegate to `Module` remapping once per record with a shared type-environment cache.
- **`GeneratedNeverProofs`.** Domain-qualified keys are a real identity distinction (path spellings are only unique per materialisation domain). The linear request scan per domain is documented and bounded.
- **`provider_materialisations.rs` generic half.** The boundary-local and completed-index maps serve the documented quadratic-copy avoidance. `preflight_publish` and the record step are separated for transactional publication.
- **`artefacts.rs::validate_completed_generated_record`** identity and summary checks. This is the single compiler-owned proof called by the build boundary, not duplicated in the build system.

## Limitations

- **Excluded by assignment:** `generated/convergence.rs` and `generated/convergence/**` (BC-06 borrow-summary and allocation-epoch delivery), plus const-publication-specific code. In `provider_materialisations.rs` that means `PublishedConstFunction`, the const maps, `insert_const_function`, `const_function*` and `preflight_publish_const`. In `options.rs` it means `ConstExecutionLimits` and the const limit constants.
- **Excluded as BC-06-moving within in-scope files:** the borrow-stage wrappers in `stages.rs` (`stabilize_call_metadata`, `check_borrows`, `refresh_call_mutation_effects`) and their aliased imports, all consumed only by excluded convergence code, plus the ordered-allocation tail of `validate_completed_generated_record` (`artefacts.rs:221-258`).
- **Already covered:** the numeric-proof invocations in `service.rs` and `generated/materialisation.rs` were covered by `analysis.numeric_proofs` (AUD-0022) and not re-audited.
- **Tests:** tests under `module_compilation/tests/` and `generated/tests/` were read only as caller evidence. Test redundancy wasn't audited.
- **No execution:** no builds, tests or feature-matrix lanes were run, so every "no caller" or "equivalent behaviour" claim rests on whole-repository grep and reading.

## Verification

- Date: 2026-12-03, independent verifier, at the current tree (production code unchanged from `4d054da6`).
- Re-checked: every cited `path:line` for F01-F07 in `service.rs`, `prepared.rs`, `generated/{requests,transaction,known,materialisation,constraint_convergence}.rs`, `artefact.rs`, `stable_types.rs`, `direct_projection.rs` and `borrow_checker/types.rs`. Callers were re-grepped across `src` (including `frozen_body_tests.rs`), `completed_records` writers were enumerated, and the exclusions (generated `convergence*`, BC-06 borrow wrappers, const publication) were confirmed not to cover any finding.
- Result: 7 confirmed, 0 corrected, 0 rejected.
- Limitation: static verification only. No builds, tests or feature lanes were run, so equivalence and reachability claims rest on reading and repository-wide search.
