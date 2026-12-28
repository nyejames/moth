# AUD-0055: Public interface projection redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.public_interface` - `src/compiler_frontend/public_interface/**` model, interface view, export/direct/type/receiver/trait/evidence projection, dependency bindings, interface closure, interface validation and local finalization
- Coverage: `complete` (production files of the area; const-value publication specifics excluded, see Limitations)
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Caller and dead-path claims rest on repository-wide text search plus call-graph reading, not on compiler or coverage evidence.`

## What was inspected

Read in full:

- `src/compiler_frontend/public_interface/mod.rs`
- `src/compiler_frontend/public_interface/model.rs`
- `src/compiler_frontend/public_interface/interface_view.rs`
- `src/compiler_frontend/public_interface/dependency_bindings.rs`
- `src/compiler_frontend/public_interface/interface_closure.rs`
- `src/compiler_frontend/public_interface/interface_validation.rs` (lines 1-940 and 1436-1558 in detail; the typed call-path layout adapter at 940-1436 read for shape only)
- `src/compiler_frontend/public_interface/local_finalization.rs`
- `src/compiler_frontend/public_interface/export_projection.rs`
- `src/compiler_frontend/public_interface/direct_projection.rs`
- `src/compiler_frontend/public_interface/receiver_projection.rs`
- `src/compiler_frontend/public_interface/trait_projection.rs` (lines 1-330; requirement projection helpers skimmed)
- `src/compiler_frontend/public_interface/evidence_projection.rs` (lines 1-330 and 440-560)
- `src/compiler_frontend/public_interface/type_projection.rs` (lines 1-500, 690-1040, signatures of the remaining helpers)

Caller evidence read but not audited: `src/compiler_frontend/module_compilation/service.rs` (lines 470-560, 640-660, 990-1075), `src/compiler_frontend/project_globals.rs` (lines 100-200), `src/compiler_frontend/canonical_type_identity.rs` derives, repository-wide searches for every symbol named in a finding (including `src/compiler_frontend/**/tests/`, `src/build_system/`, `src/builder/`).

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Stable semantic identities`, `Public semantic interfaces` (with `Public-surface and package-export validation` and `Synthetic compile-time interfaces`), `Fingerprints and reuse facts`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no prior row for `frontend.public_interface`.
- `docs/roadmap/open-audit-findings.md`, `docs/roadmap/completed_audits_log.md`, `docs/roadmap/audits/closed_audits/`: no earlier public-interface report.
- `docs/bug-reports.md`: no entry covering the findings below.
- `docs/roadmap/plans/`: no active plan owns public-interface projection or closure. The const-function plan touches folded-value publication, which is excluded here.

## Findings

Structural matching removed the evidence-only identity walk (F02), evidence row lookups (F06) and the evidence target check (F09). The declaration walks, provider lookups and repeated declaration index still need review. F07 still has both the alias fallback and per-binding resolver.

### AUD-0055-F01: Concrete-summary eligibility and callable-origin shape rules are encoded three times

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the free-origin kind check, runtime-body skip and `ConcreteLocal` selection for functions and receiver methods are written in `local_finalization.rs:78-243`, `interface_validation.rs:796-903` and `interface_closure.rs:911-945`, all on the `service.rs:1033-1044` path. `summaries_by_origin` is only inserted after a successful `expected_origins.insert` of the same origin (`local_finalization.rs:253`), so the branch at `311-321` cannot fire.

#### Evidence

The rule "which public callables own exactly one concrete call summary" (free function with `PublicFunctionCategory::ConcreteLocal` and a runtime body, receiver method with `PublicReceiverMethodCategory::ConcreteLocal`) and the accompanying origin-shape checks are implemented independently in three places on the same production path (`module_compilation/service.rs:1033-1044` runs finalization then `close_from_local` back to back):

1. `local_finalization.rs:78-157` and `195-243`: free-origin kind check (`:87`), runtime-body skip (`:98`), `ConcreteLocal` selection (`:101-119`), receiver attachment check (`:204-221`), `ConcreteLocal` receiver selection (`:222-240`).
2. `interface_validation.rs:796-903` (`collect_expected_callable_summaries`, `collect_expected_receiver_summaries`): the same free-origin kind check (`:809`), runtime-body skip (`:816`), `ConcreteLocal` selection (`:819`), receiver attachment check (`:868`), receiver `ConcreteLocal` selection (`:875`). `validate_closure_input` (`:53-71`) runs this over the direct declarations immediately after finalization produced them.
3. `interface_closure.rs:911-945` (`collect_concrete_callable_origins`, `collect_concrete_receiver_origins`): the same `ConcreteLocal` plus `has_runtime_body` selection for closure summary copying.

Within copy 1, the duplicate-summary check at `local_finalization.rs:311-321` cannot fire: every insert is preceded by a successful `expected_origins.insert` of the same origin at `:253`.

#### Counter-explanation tested

Finalization joins HIR `FunctionId`s and borrow summaries, validation checks a trusted provider surface and closure selects reachable facts, so each site has a distinct job. That holds for the joins and side effects, but the eligibility predicate and the origin-shape checks are the same rule over the same `PublicDeclarationRecord` vocabulary. Validation must stay independent of finalization for provider interfaces built elsewhere, which argues for one shared predicate, not three copies. Nothing in the copies differs in meaning today.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule." A change to summary eligibility (for example a new callable category, or const callables gaining summaries) must be made in three files. If closure selection drifts from validation, closure either copies a summary that validation rejects as unexpected or omits one validation reports missing, as an `InfrastructureFailure` far from the cause.

#### Root owner

`src/compiler_frontend/public_interface/model.rs` (the declaration vocabulary that all three consumers read).

#### Suggested correction

Non-authorising. Give the model one iterator, for example on `PublicDeclarationRecord`, that yields each concrete-summary callable origin with its parameter and return contract after checking origin shape once. Let finalization, `collect_expected_*` and closure selection consume it. Delete the unreachable duplicate-summary branch in finalization.

#### Fix scope and preserved invariants

Public-interface module only. Preserve the exact failure set (now raised from one place), generic templates never receiving base summaries, and const callables staying summary-free.

#### Required validation

`cargo test` filtered to `public_interface` (local finalization, interface validation and closure tests) plus the module-compilation integration cases that publish receiver methods and generic templates.

#### Linked findings

AUD-0055-F02 (same pattern for type-identity walks).

### AUD-0055-F02: Two independent walks enumerate every canonical identity of a declaration record

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `visit_declaration_type_identities` (`interface_validation.rs:1473-1551`) and `enqueue_declaration_dependencies` with its helpers (`interface_closure.rs:447-593`) walk the same per-category type identities. Closure adds only trait and generic-bound enqueueing, and the `SourceNominal`/`GenericInstance` selection repeats at `565-583` and `952-970`.

#### Evidence

- `interface_validation.rs:1473-1551` (`visit_declaration_type_identities`, `visit_callable_type_identities`) walks function parameters (including contract identities and folded defaults), return slots, struct fields and defaults, choice payload fields, receiver-method signatures, alias targets, constant types and folded values, and trait concrete identities. It backs the private-identity check (`:160-186`) and the external-type check (`:87-147`).
- `interface_closure.rs:447-593` (`enqueue_declaration_dependencies` and the per-category `enqueue_*` helpers) re-implements the same per-category walk to enqueue referenced declarations, adding only trait-identity enqueueing for generic bounds and incompatibilities.
- Inside closure, the `SourceNominal`/`GenericInstance` to `OriginDeclarationId::Type` selection is written twice: `enqueue_canonical_type` (`:565-583`) and `collect_type_origins` (`:952-970`).
- `interface_closure.rs:469-490` and `:517-537` repeat the same parameter and return-contract walk for free functions and receiver methods.

#### Counter-explanation tested

Closure also walks trait identities, and its callback must not recurse (`:560-564`). Neither difference requires a second type walk: closure can call the shared walk with a non-recursive callback and add its trait walk alongside. The visitor already owns recursion, as both sites rely on `CanonicalTypeIdentity::visit` and `PublicFoldedValue::visit_type_identities`.

#### Violated contract or cost

`docs/compiler-design-overview.md` > `Public-surface and package-export validation` requires validation to cover every interface fact transitively, and closure must retain every reachable fact. Adding an identity-bearing field to the model needs coordinated edits in both walks. If only validation is updated, closure silently omits the referenced provider declaration. Publication validation checks that bindings join declarations but does not check that every referenced `SourceNominal` has a record, so the gap reaches consumers. `PublicParameterTypeSlot::semantic_type_identities` (`model.rs:89-98`) already shows the intended pattern: one traversal decision per slot. The per-record level lacks the same owner.

#### Root owner

`src/compiler_frontend/public_interface/model.rs`.

#### Suggested correction

Non-authorising. Move one record-level type-identity visitor next to `semantic_type_identities` and `concrete_type_identities` in the model. Use it from validation and closure, and keep closure's trait-identity enqueueing as a separate small walk. Share one helper for the declaration origin referenced by a canonical identity.

#### Fix scope and preserved invariants

Public-interface module. Preserve the non-recursive closure callback and the deterministic sorted output.

#### Required validation

Public-interface closure and validation tests, plus re-export integration cases that pull provider nominals through folded defaults and Route parameter contracts.

#### Linked findings

AUD-0055-F01. Consumers outside this area (`ast/module_ast/environment/builder/import_projection/nominal.rs:98-123,387`, `ast/generic_functions/materialisation/semantic_closure.rs`) carry further per-category walks, which are an incidental lead, not part of this finding.

### AUD-0055-F03: The root-to-binding join runs three times per draft build

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - the three root joins (`type_projection.rs:387-473`, `receiver_projection.rs:123-160`, `direct_projection.rs:478-741`) exist as described, and copy 2 never checks leftovers. The structural-module filter is written against different operands (`module_origin` in copy 2, `binding.exporting_module()` in copies 1 and 3), so the counter-explanation now says that the copies agree only because draft bindings are all exported by this module.

#### Evidence

One `PublicInterfaceDraftBuilder::build` call (`direct_projection.rs:170-398`) joins the same export bindings to the same `root_table.roots` by defining name three times:

1. `type_projection.rs:387-473` (`register_generic_parameter_origins`): builds a defining-name to function-origin map from the bindings with the same-structural-module filter (`:399-410`), then resolves each root's name through `path_fork`/`string_table` (`:418-441`).
2. `receiver_projection.rs:123-160` (`build_callable_seed_table`): builds a `RootIndex` (`:123`), re-applies the same-structural-module filter (`:126-133`), trait skip and seen-origin dedup (`:134-139`), and takes each root (`:140`). Its leftover roots are never checked.
3. `direct_projection.rs:478-503` and `:506-660` (`project_declaration_records`): builds a second `RootIndex` over the same roots, re-applies the same filters (`:488-502`) and takes each root again, this time checking leftovers (`:702-741`).

The seed's `generic_template` flag (`receiver_projection.rs:151`, from `generic_parameter_list_id.is_some()`) and the function category (`type_projection.rs:919-925`, from non-empty projected generic surfaces) classify the same fact separately.

#### Counter-explanation tested

The callable seed table is consumed by HIR origin seeding and generic metadata (`validated_generic_template_metadata.rs:49-66`), so it needs function roots before declaration projection. That justifies computing seeds first, not a second independent join: the declaration projection could consume the root each seed already matched, or one join could produce `(binding, root)` pairs for all three steps. The dedup rule is identical across copies and has no distinct failure contract. The structural-module filter is written against `binding.exporting_module()` in copies 1 and 3 but against the seed's `module_origin` in copy 2. These agree only because every draft export binding is exported by this module, which a single join would make explicit.

#### Violated contract or cost

`AGENTS.md`: "Share only identical behaviour with a clear owner." A change to the join rule, such as alias handling or the structural-module filter, must be made consistently in three places. Copy 2 silently tolerates leftover roots that copy 3 rejects. Root names are re-resolved through the interner three times (no speedup claimed).

#### Root owner

`src/compiler_frontend/public_interface/direct_projection.rs` (the builder orchestrating the steps), with `RootIndex` in `type_projection.rs`.

#### Suggested correction

Non-authorising. Perform the binding-to-root join once at the start of `build` and pass the joined pairs to generic-origin registration, callable-seed construction and declaration projection. Derive the generic-template classification once.

#### Fix scope and preserved invariants

Public-interface projection only. Preserve the leftover-root, duplicate-root and category-mismatch failures and deterministic export-binding order.

#### Required validation

`public_interface` direct-projection, declaration-record and trait-projection tests, plus generic free-function and alias re-export cases.

#### Linked findings

AUD-0055-F04.

### AUD-0055-F04: Callable signature projection is duplicated between free functions and receiver methods

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the parameter-slot closure and return-contract call are textually identical at `type_projection.rs:888-917` and `receiver_projection.rs:357-392`. `receiver_methods_for_origin` (`direct_projection.rs:785-794`) and `receiver_method_semantics_from_seed` (`receiver_projection.rs:471-494`) look up the same signature twice and clone three vectors, and the two category enums (`model.rs:320-327`, `354-360`) have the same shape.

#### Evidence

- `type_projection.rs:888-917` and `receiver_projection.rs:357-392` contain the same closure mapping each `FunctionSignature` parameter to `PublicParameterTypeSlot` (name from `path_fork`, canonical type, `project_folded_default`, `project_parameter_access`, `project_parameter_contract`), followed by the same `project_callable_return_contract` call.
- Receiver methods then route through an intermediate: `project_receiver_method_signatures` stores a `ProjectedReceiverMethodSignature` per `method_index` (`receiver_projection.rs:318-436`). `receiver_methods_for_origin` looks it up once for provenance (`direct_projection.rs:785-794`) and `receiver_method_semantics_from_seed` looks it up again (`receiver_projection.rs:471-481`) and clones `parameters`, `return_contract` and `generic_parameters` (`:484-494`) into `PublicReceiverMethodSemantics`. Each signature is consumed exactly once, since each method attaches to one record.
- `PublicFunctionCategory` and `PublicReceiverMethodCategory` (`model.rs:320-327`, `:353-360`) are structurally identical enums, so every consumer matches both separately (`local_finalization.rs:101-119` and `:222-240`, `interface_closure.rs:487` and `:534`, `interface_validation.rs:819` and `:875`).

#### Counter-explanation tested

Receiver methods need method-local generic bounds and provenance aggregated onto the owning nominal, and free functions carry `evaluation`. These differences sit outside the parameter and return mapping, which is identical. The intermediate map lets signatures be projected before records exist. Projecting directly into `PublicReceiverMethodSemantics` plus provenance, then moving rather than cloning, keeps that ordering.

#### Violated contract or cost

`AGENTS.md`: "Look before you write. Don't re-implement what's a few files over." A new parameter fact needs two identical edits, and a miss makes receiver methods and free functions publish different parameter contracts. The intermediate adds a double lookup and three whole-vector clones per method (structural cleanup, no speedup claimed).

#### Root owner

`src/compiler_frontend/public_interface/type_projection.rs`.

#### Suggested correction

Non-authorising. Extract one `project_callable_signature` returning parameters and return contract, used by both callers. Have receiver projection produce `PublicReceiverMethodSemantics` and provenance directly, moved into the record. Optionally unify the two category enums in a separate model change.

#### Fix scope and preserved invariants

Projection modules (plus model if the enums merge). Preserve parameter order, access, defaults, Route contracts and Never contracts.

#### Required validation

Public-interface direct-projection, declaration-record and folded-value tests that cover receiver defaults and generic receiver methods.

#### Linked findings

AUD-0055-F03.

### AUD-0055-F05: Header-to-origin projection is repeated across export projection helpers

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `reexport_declaration_origin` (`export_projection.rs:1088-1131`) and `free_export_declaration_origin` (`1140-1193`) share identical per-kind arms, the Struct/Choice category mapping recurs at `450-454` and `544-548`, and the nominal and trait origin index builders (`518-581`, `591-640`) are parallel header passes called back to back only at `service.rs:525-546`.

#### Evidence

- `export_projection.rs:1088-1131` (`reexport_declaration_origin`) and `:1140-1193` (`free_export_declaration_origin`) map `HeaderKind` to `OriginDeclarationId` for six declaration kinds with identical arms. They differ only in the receiver-method exclusion and in returning `None` or `Err` for non-declaration kinds.
- The `Struct`/`Choice` to `OriginTypeCategory` mapping appears again at `:450-454` and `:544-548`.
- `build_public_source_nominal_origin_index` (`:518-581`) and `build_public_source_trait_origin_index` (`:591-640`) are parallel passes over the same sorted headers with the same `any_retained_public_export_targets_source_path` filter (`:681-699`), name resolution, origin-table lookup and duplicate-path rejection. `module_compilation/service.rs:525-546` calls them back to back on identical inputs.

#### Counter-explanation tested

The nominal index yields `OriginTypeId` with a category and the trait index yields `OriginTraitId`, and the two origin functions differ in failure policy. Those differences are parameters of one mapping, not separate rules. A single pass can still return two typed maps without a generic abstraction.

#### Violated contract or cost

A new declaration kind or origin rule needs four coordinated edits in one file. The two index passes each scan every retained export entry per header. That costs maintenance, and no speedup is claimed.

#### Root owner

`src/compiler_frontend/public_interface/export_projection.rs`.

#### Suggested correction

Non-authorising. Keep one `declaration_origin_for_header` returning `Option` for declaration kinds, and let each caller apply its own receiver exclusion and missing-kind policy. Build the nominal and trait origin indexes in one header pass that returns both maps.

#### Fix scope and preserved invariants

Export projection plus its single service call site. Preserve the exclusion of source-package nominals outside the project graph and the conflict errors.

#### Required validation

Export-projection and trait-projection tests, plus project cases that re-export aliases and imported nominals.

#### Linked findings

None.

### AUD-0055-F06: Closure repeats provider-row resolution seven times and keeps a dead provider dedup

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - there are seven resolution sites, not six: four direct-or-provider resolutions (`declaration_at`, `summary_at`, `evidence_at`, the `authority` closure at `329-336`) and three provider-only lookups in `materialize`. The title now says seven. `register` (`dependency_bindings.rs:189-226`) is the only `interfaces` writer and pushes only for a new origin, so `dedup_by` at `interface_closure.rs:75` never removes anything.

#### Evidence

- `interface_closure.rs:212-286` (`declaration_at`, `summary_at`, `evidence_at`) and `:329-336` each repeat the "source 0 is direct, otherwise `providers[source - 1]`" resolution. `ClosureSelection::materialize` repeats the provider-row lookup three more times (`:705-736`, `:748-782`, `:796-837`), each with its own three error messages.
- `close_from_local` deduplicates providers by `ProviderInterfaceId` after sorting by module origin (`:69-75`). `SourceProviderDependencySet::providers` (`dependency_bindings.rs:239-246`) enumerates `interfaces`, which `register` (`:189-226`) extends only for a new module origin. IDs are therefore already unique, and no two entries share an origin, so `dedup_by` never removes anything.

#### Counter-explanation tested

The repeated lookups return different record types. A small helper returning the source interface for a `RecordRef` removes the duplicated half without generics. For the dedup, `close_from_local` may be called with a provider set built another way, but `SourceProviderDependencySet` is the only parameter type and its constructor is the only producer.

#### Violated contract or cost

Six copies of one indexing invariant and its error text. The dead dedup and its comment (see AUD-0056-F04) suggest a duplicate-origin scenario that the provider set already rejects.

#### Root owner

`src/compiler_frontend/public_interface/interface_closure.rs`.

#### Suggested correction

Non-authorising. Add one `source_interface(RecordRef)` accessor and one generic or per-kind row fetch used by both index and materialization. Delete the `dedup_by` line and keep the origin sort.

#### Fix scope and preserved invariants

Closure only. Preserve deterministic ordering and agreement checks.

#### Required validation

`interface_closure` tests and private tests.

#### Linked findings

AUD-0056-F04.

### AUD-0055-F07: Trait projection keeps an unreachable public-name fallback and rebuilds the nominal resolver per binding

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - roots are keyed by defining-name component (`trait_projection.rs:131-152`). A fallback hit under the public alias selects a root whose origin names a different defining name, so the origin check at `225-235` always fails. `public_source_nominal_type_origins` and `external_registry` are stored only to rebuild the resolver at `254-262`, which the builder already built at `direct_projection.rs:213-216`.

#### Evidence

- `trait_projection.rs:194-208` looks up the trait root by defining name, then falls back to the public alias name. Roots are keyed by defining name (`:131-152`). A fallback hit returns a root whose defining name equals the alias, so its origin from `public_source_trait_origins` names that other declaration and fails the origin check at `:225-235`. The fallback can only turn "no matching trait root" into "origin disagrees" and can never succeed. `RootIndex::take_for_binding` (`type_projection.rs:342-362`) documents that the origin, not the alias, joins roots.
- `project_binding` constructs a fresh `TransientNominalOriginResolver` and projection context for every trait binding (`trait_projection.rs:254-262`). The builder already constructed the same resolver from the same inputs (`direct_projection.rs:213-216`). `DirectTraitProjectionInput` carries `public_source_nominal_type_origins` and `external_registry` (`:100-109`) only for this rebuild.
- `consumed: FxHashMap<&str, ()>` (`:83`) is a set spelled as a map, parallel to `RootIndex`'s remove-on-take scheme for the same "join once, report leftovers" rule.

#### Counter-explanation tested

The trait projection needs a projection context with a rejecting generic resolver, so it cannot reuse the builder's `type_projection_context` directly. It can still borrow the builder's nominal resolver and build only the context. The name fallback might protect an alias case, but tracing the keys shows it cannot produce success.

#### Violated contract or cost

`AGENTS.md`: "Keep alternate implementations or fallbacks only where they serve a supported requirement." The fallback misdirects the error a maintainer sees. Two input fields exist only to rebuild an object the caller already has.

#### Root owner

`src/compiler_frontend/public_interface/trait_projection.rs`.

#### Suggested correction

Non-authorising. Delete the public-name fallback. Pass the builder's nominal resolver into the trait projection instead of its inputs. Consider reusing `RootIndex`-style take-once bookkeeping.

#### Fix scope and preserved invariants

Trait projection and its builder call. Preserve the leftover-trait error and the origin check.

#### Required validation

`trait_projection_tests` and aliased trait re-export cases.

#### Linked findings

AUD-0055-F03.

### AUD-0055-F08: `PublicEvidenceOwnership` is a single-variant field never read in production

- State: `superseded`
- Structural matching (`18383ad664`) removed provider evidence records, projection and import reconstruction. Requesters select members from published requirements and receiver surfaces. Independent verification found no remaining ownership flag or equivalent record.
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `PublicEvidenceOwnership` has a single variant. Its only production write is `evidence_projection.rs:557`, and repository-wide search finds no production reader, only the enum, the field, the `mod.rs` re-export and test fixtures. No design document mentions the classification.

#### Evidence

`model.rs:470-479` defines `PublicEvidenceOwnership` with one variant, `SourceCanonical`. `PublicEvidenceRecord::ownership` (`:505`) is written once (`evidence_projection.rs:557`). No production code reads it: a repository-wide search for `.ownership` against evidence records and for `SourceCanonical` finds only the constructor and tests (`evidence_projection_tests.rs:546,1034,1432`, `namespace_bindings_tests.rs`, `interface_closure_tests.rs:172`, `interface_validation_tests.rs:195`). Its derived equality always holds, so it adds nothing to interface equality or the public-interface fingerprint.

#### Counter-explanation tested

The doc comment presents the enum as the classification that excludes builtin evidence from drafts. The exclusion is enforced by `project_reusable_evidence` iterating only source canonical evidence, not by this field. No accepted plan or design section introduces a second ownership class.

#### Violated contract or cost

`AGENTS.md`: "Avoid speculative extension points, unused configuration and scaffolding for future work." Every test fixture must populate a field with no information.

#### Root owner

`src/compiler_frontend/public_interface/model.rs`.

#### Suggested correction

Non-authorising. Delete the enum and field, and move the builtin-exclusion explanation to `project_reusable_evidence`. Update test fixtures in the same change.

#### Fix scope and preserved invariants

Model, evidence projection and test fixtures. Preserve evidence identity and requirement mappings.

#### Required validation

Evidence-projection, closure, validation and namespace-binding tests.

#### Linked findings

None.

### AUD-0055-F09: Interface validation duplicates its declaration index and external-type check locally

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the duplicate-checked `declarations_by_origin` construction with `validate_declaration_category` is identical at `interface_validation.rs:56-68` and `192-202`, and the unresolved-`ExternalOpaque` closure is repeated at `103-123` and `125-146` with only the message prefix differing.

#### Evidence

- `interface_validation.rs:56-68` (`validate_closure_input`) and `:192-202` (`validate_declarations_and_bindings`) build the same `declarations_by_origin` map with the same duplicate check and `validate_declaration_category` call.
- `validate_binding_targets` repeats the same unresolved-`ExternalOpaque` closure for declarations (`:103-123`) and evidence targets (`:125-146`), differing only in the error prefix.

#### Counter-explanation tested

The two passes run at different phases, but the index construction is phase-independent, and the closed pass only adds binding checks after it. The evidence walk visits a target identity rather than a declaration, which is a different input to the same predicate.

#### Violated contract or cost

Small, but it is the same rule duplicated inside one validator, so the copies can drift (for example adding a new declaration invariant to one pass only).

#### Root owner

`src/compiler_frontend/public_interface/interface_validation.rs`.

#### Suggested correction

Non-authorising. Extract `index_declarations(&self)` used by both passes, and one `first_unresolved_external(identity_visit)` predicate used by both loops.

#### Fix scope and preserved invariants

Validation file only. Preserve error ordering and wording identity.

#### Required validation

`interface_validation_tests`.

#### Linked findings

AUD-0055-F02.

## Checked and clean

- `ProviderBindingView` (`interface_view.rs`) versus `PublicSemanticInterface::declaration` (`model.rs:630-638`): both look up a declaration by origin. Retained. The view also indexes export, binding-export and provenance names keyed by `(route, leaf)`, which have no binary-search owner. It serves repeated shell lookups per provider. The parallel declaration lookup is a weak candidate only, and the ordering contract behind it is recorded as AUD-0056-F02.
- `SourceProviderDependencySet` (`dependency_bindings.rs`): provider registration, shell and prelude maps have one owner each. Consumer-side `validate_binding_targets` re-validates provider interfaces deliberately because registries differ per build, as its doc states.
- `DirectExportSeed`, `DirectExportSeedParts` and the two `with_*` setters (`export_projection.rs:69-170`): these are small but keep seed fields private to export projection while the builder consumes them. Not filed as redundancy.
- `PublicInterfaceDraftBuilder` with its named input: a single-method wrapper type, but the input struct carries real grouping. Its value as a type, compared with a free function, is a Style question.
- `ClosureIndex`, `ClosureWork` and `ClosureSelection` split: the split serves the borrow structure (borrow records while enqueuing, then move direct rows). It is not redundant.
- Agreement checks in closure (`find_declaration`, `validate_summary_agreement`, `validate_evidence_agreement`) are required because closed interfaces legitimately republish provider records.
- `PublicTraitSemantics::concrete_type_identities` and `PublicParameterTypeSlot::semantic_type_identities` are single owners shared by closure, validation and import projection.
- Ordered-call-descriptor pointer agreement in `dependency_bindings.rs:201-215` and `interface_closure.rs:329-351` checks different moments (registration and closure), with the same comparison shape kept local.

## Limitations

- Const-value publication specifics are excluded per the sweep brief: `fold_constant_value` and `FoldedValueJoinContext` in `direct_projection.rs`, `project_folded_default` and `project_defaults_provenance` in `type_projection.rs`, and folded-value conversion. Findings that pass through folded defaults (F02 and F04) concern only the shared walks and mappings, not const handling.
- `interface_validation.rs:940-1436` (typed call-path layout adapter for summary validation) and the trait-requirement and evidence-mapping internals of `trait_projection.rs` and `evidence_projection.rs` were read for structure, not line by line.
- No build or test runs. Dead-path claims (F06 dedup, F07 fallback, F08 field) rest on type-level reasoning and repository-wide search.

## Verification

- Date: 2026-12-03, independent verifier, at the current tree (production code unchanged from `4d054da6`).
- Re-checked: every cited location for F01-F09 in `local_finalization.rs`, `interface_validation.rs`, `interface_closure.rs`, `dependency_bindings.rs`, `direct_projection.rs`, `receiver_projection.rs`, `type_projection.rs`, `trait_projection.rs`, `export_projection.rs`, `evidence_projection.rs` and `model.rs`, plus the service call sites. Production readers and writers of `PublicEvidenceOwnership`, `interfaces` and the origin-index builders were re-grepped across `src`. No finding falls inside the const-publication or syntax-migration exclusions: export projection consumes `HeaderKind` but does not parse.
- Result: 7 confirmed, 2 corrected (F03 filter operands, F06 site count), 0 rejected.
- Limitation: static verification only. Dead-path claims (F01 duplicate-summary branch, F06 dedup, F07 fallback, F08 field) rest on type-level reasoning and search, not on coverage or test runs.
