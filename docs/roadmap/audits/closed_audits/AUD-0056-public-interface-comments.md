# AUD-0056: Public interface projection comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.public_interface` - `src/compiler_frontend/public_interface/**` model, interface view, export/direct/type/receiver/trait/evidence projection, dependency bindings, interface closure, interface validation and local finalization
- Coverage: `partial` (every production file header, type and principal function doc read; some long helper bodies in `type_projection.rs`, `trait_projection.rs`, `evidence_projection.rs` and the typed layout adapter in `interface_validation.rs` were read for structure only; const-value publication excluded)
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Comment claims were checked against code by reading and repository-wide search only.`

## What was inspected

The same file set as AUD-0055:

- Read in full: `mod.rs`, `model.rs`, `interface_view.rs`, `dependency_bindings.rs`, `interface_closure.rs`, `local_finalization.rs`, `export_projection.rs`, `direct_projection.rs`, `receiver_projection.rs`.
- Read in part: `interface_validation.rs` (1-940, 1436-1558), `trait_projection.rs` (1-330), `evidence_projection.rs` (1-330, 440-560) and `type_projection.rs` (1-500, 690-1040, plus doc comments of the remaining items).
- Mechanical scan of every `.rs` file in the area for comment blocks that end without terminal punctuation directly before code. The results were then confirmed by reading.

Caller context read, not audited: `module_compilation/service.rs` (470-560, 990-1075), `project_globals.rs` (100-200), `canonical_type_identity.rs` derives.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (`Comments as reading landmarks`, `Code style and organisation`)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/comments.md`
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Stable semantic identities`, `Public semantic interfaces`, `Fingerprints and reuse facts`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area.
- `docs/roadmap/open-audit-findings.md`, `completed_audits_log.md`, `closed_audits/`: no earlier public-interface comments run.
- `docs/bug-reports.md`: no overlapping entry.
- `docs/roadmap/plans/`: no plan names `recovery plan` for the public interface, and no plan owns this module. See F03.

## Findings

### AUD-0056-F01: Eight comments are truncated or unterminated, including a correctness argument

- State: `closed`
- Kind: `Comments`
- Resolution: Completed or removed truncated comments, including the exact-owner explanation for evidence and method matching.
- Verification: confirmed with correction - all eight cited blocks end directly before code without finishing. Six are cut off mid-clause, including the load-bearing `evidence_projection.rs:466-468` argument, while `export_projection.rs:437-439` and `trait_projection.rs:308` lack only terminal punctuation. The title and evidence now say so.

#### Evidence

Each block ends directly before code without finishing its sentence. Six are cut off mid-clause, while `export_projection.rs:437-439` and `trait_projection.rs:308` are complete clauses that lack only terminal punctuation:

- `evidence_projection.rs:466-468`: "Matching only the public nominal declaration for the exact target origin and its attached method with that defining name proves a same-named method on a different". The safety argument for the method join is cut off before its conclusion.
- `export_projection.rs:437-439`: "...so it must surface as an internal failure" (no ending).
- `export_projection.rs:531-533`: "A missing name is an impossible metadata gap that must not silently".
- `export_projection.rs:873`: "// declaration header without iterating the full header list for each entry." The opening of the sentence is missing.
- `direct_projection.rs:424-427`: "...so each per-binding projection helper receives one". The doc then runs straight into the struct.
- `trait_projection.rs:308`: "Validate that a trait root's `this_type` is the trait-local synthetic generic".
- `type_projection.rs:533-535`: "...resolves the method's `GenericParameterListId` and the receiver nominal's `GenericParameterListId` from".
- `type_projection.rs:1030-1032`: "...Returns the parts the declaration join".

#### Counter-explanation tested

Nearby code is self-describing in several cases, so the loss could be cosmetic. It is not cosmetic for `evidence_projection.rs:466-468`, which states why matching by defining name on the exact target cannot pick a same-named method on another receiver. A reader cannot recover that conclusion without tracing the declaration join. A half sentence also signals untrustworthy documentation for the rest of the file.

#### Violated contract or cost

Style guide > `Comments as reading landmarks`: "Comments should be grammatical and readable." A maintainer relying on the evidence-join argument gets an incomplete proof.

#### Root owner

Each listed file. Most likely a single earlier edit pass removed trailing comment lines.

#### Suggested correction

Non-authorising. Complete each sentence against the current code or delete it where the code is self-describing. For `evidence_projection.rs:466-468`, state the conclusion: a same-named method on a different receiver cannot be selected.

#### Fix scope and preserved invariants

Comment-only edits.

#### Required validation

`cargo fmt --check`. No behaviour change.

#### Linked findings

None.

### AUD-0056-F02: The origin-sorted ordering that interface lookups rely on is undocumented, and two comments contradict it

- State: `closed`
- Kind: `Comments`
- Resolution: Documented the stable identity order of completed interfaces and the separate draft ordering. Both production producers maintain that order.
- Verification: confirmed (2026-12, independent verifier) - `declaration()` binary-searches `declarations` (`model.rs:630-638`) for three build-side callers. The `PublicSemanticInterface` docs state an order only for `ordered_call_descriptors`, closure re-sorts declarations and evidence (`interface_closure.rs:737`, `783`), `CanonicalEvidenceIdentity` derives `Ord` (`canonical_type_identity.rs:411`), and publication validation checks order only for descriptors (`interface_validation.rs:269-277`).

#### Evidence

- `model.rs:630-638`: `PublicSemanticInterface::declaration` binary-searches `declarations` by origin. Build code calls it (`build_system/resource_unions.rs:126`, `build_system/build.rs:1158`, `builder/host_requirements.rs:246`).
- `model.rs:596-615`: the struct doc and field docs state an ordering only for `ordered_call_descriptors` ("sorted by stable provider key"). Neither `declarations` nor `concrete_call_summaries` documents that it must be origin-sorted.
- `model.rs:452-454`: `PublicDeclarationRecord` says the builder produces records "in the deterministic export-binding order". That holds only for the draft. Closure re-sorts by origin (`interface_closure.rs:737`), and the binary search depends on that later order.
- `evidence_projection.rs:176-180` claims the evidence output is "deterministic without a separate sort, and canonical identity types need not derive Ord merely for evidence ordering". `CanonicalEvidenceIdentity` derives `Ord` (`canonical_type_identity.rs:411`), and closure sorts evidence by identity (`interface_closure.rs:783`). The published order is therefore not the projection order.
- `validate_for_publication` (`interface_validation.rs:74-80`) checks ordering only for ordered call descriptors (`:269-277`). `project_globals.rs:120-184` builds a `PublicSemanticInterface` directly and relies on name sorting coinciding with origin sorting.

#### Counter-explanation tested

Closure always sorts, so the invariant holds on the main path. It also holds for `ProjectGlobalsInterface`, but only because sorting by field name happens to equal sorting by `Constant` origin within one module. Nothing at the declaration says so. A new direct constructor would compile and silently return `None` from `declaration()`.

#### Violated contract or cost

Comments kind: "Whether fields are authoritative, derived, cached or aligned... Why a non-obvious layout... is required." A reader trusts the two false claims (draft order on the record, no evidence sort) and does not learn the binary-search precondition.

#### Root owner

`src/compiler_frontend/public_interface/model.rs`. Secondary: `evidence_projection.rs`.

#### Suggested correction

Non-authorising. On `PublicSemanticInterface`, state that `declarations`, `concrete_call_summaries` and `reusable_evidence` are sorted by stable origin or identity and that `declaration()` and `ordered_call_descriptor()` depend on it. Reword `PublicDeclarationRecord` to say that draft order is export-binding order and the completed interface is origin-sorted. Delete or correct the evidence-ordering claim. Whether publication should also enforce the order is a correctness question, logged as an incidental lead.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

None beyond formatting.

#### Linked findings

AUD-0055 Checked and clean (`ProviderBindingView`).

### AUD-0056-F03: Stale migration history and a non-existent plan reference

- State: `closed`
- Kind: `Comments`
- Resolution: Removed references to obsolete types and a retired plan. Described the current aggregate producer boundary.
- Verification: confirmed (2026-12, independent verifier) - no `DefinedPublic*` or `PublicCallableOriginSeed` type exists in `src` outside these comments (`mod.rs:28`, `31`; `direct_projection.rs:16`, `129`, `167`; `receiver_projection.rs:58-59`), no roadmap plan mentions a public-interface recovery plan, and the 'proven logic' phrases are at `mod.rs:32-33`, `receiver_projection.rs:12` and `evidence_projection.rs:11`.

#### Evidence

- `mod.rs:30`: "the compiler design overview and the recovery plan require one aggregate producer boundary". No public-interface recovery plan exists under `docs/roadmap/plans/`.
- `DefinedPublic*` types no longer exist anywhere in `src`, yet six comments narrate their removal: `mod.rs:28`, `mod.rs:31`, `direct_projection.rs:15-16` ("removes the former `DefinedPublic*` aggregate vectors and the rejoin pass"), `direct_projection.rs:129`, `direct_projection.rs:167`, and `receiver_projection.rs:58-59` ("consolidates the former `PublicCallableOriginSeed` and `DefinedPublicReceiverMethodTypeSurface`"; neither name exists in `src`).
- Several WHY paragraphs justify modules by "preserving the proven, total projection logic" or "proven, deterministic construction logic" (`mod.rs:32-33`, `receiver_projection.rs:11-13`, `evidence_projection.rs:9-11`). That is history, not a present constraint.

#### Counter-explanation tested

The history might warn against reintroducing parallel aggregates. That intent is already stated positively ("one aggregate producer boundary with a declaration-centric shape"). Naming deleted types sends readers searching for code that does not exist, and the plan reference points to an authority that cannot be read.

#### Violated contract or cost

Comments kind §4: "changelog prose, abandoned plans or implementation history that Git already records". Style guide: "Remove stale comments."

#### Root owner

`mod.rs`, `direct_projection.rs`, `receiver_projection.rs`, `evidence_projection.rs`.

#### Suggested correction

Non-authorising. Delete the `DefinedPublic*`, former-type and "proven logic" phrases. Replace "the recovery plan" with the exact design section (`docs/compiler-design-overview.md` > `Public semantic interfaces`) or remove it.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

None beyond formatting.

#### Linked findings

AUD-0056-F04.

### AUD-0056-F04: Module and closure documentation describes structures and scenarios that do not exist

- State: `closed`
- Kind: `Comments`
- Resolution: Documented the borrowed provider view lifetime, projection inputs and provider registration ownership.
- Verification: confirmed with correction - the `mod.rs` map omits the four publication-side modules and calls the draft 'not the final `PublicSemanticInterface`'. `interface_view.rs` has only `ProviderBindingView`, used by `dependency_bindings.rs`, and `register` already collapses or rejects equal-origin interfaces. Correction: only the module header (`export_projection.rs:5-7`) says the seed 'carries only'; the struct doc (`:71-76`) omits the two extra fields without saying 'only'.

#### Evidence

- `mod.rs:1-60`: the module header and `## Module structure` map cover only the pre-HIR draft. They omit `dependency_bindings`, `interface_view`, `interface_closure` and `interface_validation` (declared at `:62-73`), which own provider inputs, provider lookup, recursive closure and publication validation. The header ends with "It is not the final `PublicSemanticInterface`", even though this module owns that type and its construction (`interface_closure.rs:34-98`).
- The `export_projection.rs:5-7` module header says the seed "carries only" the module origin, export bindings and nominal-origin lookup, and the `DirectExportSeed` doc (`:71-76`) lists the same three facts. The struct also carries `export_diagnostic_provenance` and `binding_exports` (`:79-85`).
- `interface_view.rs:1-9` describes "transient indexed views" for "one closure or binding operation", and `:37` says the binding view avoids "duplicating the broader closure view". No closure view exists in this file. Closure uses its own `ClosureIndex` (`interface_closure.rs:118-132`), and `ProviderBindingView` is the only view.
- `interface_closure.rs:72-75`: "Two distinct interfaces that claim the same module origin stay separate so the closure agreement check rejects their disagreement deterministically." `SourceProviderDependencySet::register` (`dependency_bindings.rs:189-217`) already collapses or rejects equal-origin interfaces, so this scenario cannot reach closure.

#### Counter-explanation tested

A reader can open the other files. The style guide nonetheless requires `mod.rs` to explain the module's responsibilities and important files so that a reader starts there. The closure comment is not merely incomplete: it asserts a safety property that belongs to a different owner, and could lead a maintainer to drop the real check in `register`.

#### Violated contract or cost

Style guide > `Code style and organisation`: "A reader should understand the module's responsibilities and important files by opening `mod.rs` first." Comments kind §4: comments that claim ownership of work performed elsewhere.

#### Root owner

`mod.rs`, `export_projection.rs`, `interface_view.rs`, `interface_closure.rs`.

#### Suggested correction

Non-authorising. Extend the `mod.rs` map with the four publication-side modules and the draft to local to closed data flow. Make the seed docs list all carried facts or drop "only". Make `interface_view.rs` singular and remove the closure-view reference. Replace the closure dedup comment with a pointer to `SourceProviderDependencySet::register` as the equal-origin owner, or delete it together with the dead dedup (AUD-0055-F06).

#### Fix scope and preserved invariants

Comment-only, unless combined with AUD-0055-F06.

#### Required validation

None beyond formatting.

#### Linked findings

AUD-0055-F06, AUD-0056-F03.

### AUD-0056-F05: Finalization docs name a test-only wrapper as the production producer

- State: `closed`
- Kind: `Comments`
- Resolution: Corrected finalisation and descriptor ownership to name the production paths.
- Verification: confirmed (2026-12, independent verifier) - `finalize_after_borrow_validation` is `#[cfg(test)]` (`local_finalization.rs:45-57`) and carries the full WHAT/WHY contract. `model.rs:523`, `585` and `local_finalization.rs:3` name it as the producer, and the sole production call (`service.rs:1034`) uses `finalize_after_borrow_validation_with_allowed_origins`.

#### Evidence

- `model.rs:521-524` and `:583-586` say `LocalPublicInterface` is "produced exactly once by [`PublicInterfaceDraft::finalize_after_borrow_validation`]". `local_finalization.rs:3` repeats this.
- `local_finalization.rs:45-57`: `finalize_after_borrow_validation` is `#[cfg(test)]` and forwards to `finalize_after_borrow_validation_with_allowed_origins`. The only production call is `module_compilation/service.rs:1034`, which uses the latter.
- The full WHAT/WHY contract ("sole production join point", private functions and entry excluded, cannot finalize twice) sits on the test wrapper (`:34-44`). The production entry (`:59-64`) documents only the sibling-surface tolerance. Its `ordered_descriptor` parameter and the descriptor join it performs (`:179-185`) are undocumented.

#### Counter-explanation tested

Intra-doc links still resolve in test builds, and the two functions share behaviour. In non-test builds, however, the link target does not exist, and a reader following "sole production join point" lands on code that production never calls. The production function also adds the ordered-descriptor join, which the wrapper's doc does not mention.

#### Violated contract or cost

Comments kind §4: descriptions of renamed paths and moved ownership. A maintainer changing production behaviour reads the wrong function's contract.

#### Root owner

`local_finalization.rs`, `model.rs`.

#### Suggested correction

Non-authorising. Move the WHAT/WHY contract to `finalize_after_borrow_validation_with_allowed_origins`, document its ordered-descriptor join, and point the model docs at it. The test wrapper can keep a one-line doc, or move to the test support module.

#### Fix scope and preserved invariants

Comment-only, plus an optional relocation of the test helper.

#### Required validation

`cargo doc` link check if the wrapper moves.

#### Linked findings

AUD-0055-F01.

### AUD-0056-F06: Export and declaration projection docs misdescribe their code

- State: `closed`
- Kind: `Comments`
- Resolution: Corrected source and provider re-export ownership, unmatched projection records and the internal missing-name message. An external package test verified a facade can re-export its own helper.
- Verification: confirmed with correction - `collect_reexport_bindings` documents both export maps but reads only `module_root_public_exports` (`export_projection.rs:891-902`). The missing-name check precedes the Struct/Choice filter (`436-454`), and `project_declaration_records` reports leftovers itself (`direct_projection.rs:702-741`). Correction: three of the five state fields are mutable borrows, not two.

#### Evidence

- `export_projection.rs:831-842`: `collect_reexport_bindings` says it iterates "`module_root_public_exports` and `source_package_public_exports` entries". The body reads only `module_root_public_exports` (`:891-902`). `collect_binding_exports` does read both maps (`:252-285`), so the asymmetry is real and unexplained.
- `export_projection.rs:434-447`: the comment and error claim the missing-name check applies to "a directly-defined public declaration" or "public nominal type header". The check runs on every sorted header before the struct/choice filter at `:450-454`, so the error text misdescribes any non-nominal header that triggers it.
- `direct_projection.rs:465-466`: `project_declaration_records` says a leftover root, trait root or receiver method "is reported after the loop by the caller". The function itself reports all three (`:702-741`).
- `direct_projection.rs:441-443`: `DeclarationRecordProjectionState` claims to replace "five mutable positional parameters". Only three of its five fields are mutable borrows (`receiver_seeds_by_receiver`, `consumed_const_values`, `trait_projection`).

#### Counter-explanation tested

These could be harmless drift. The first one is not: a reader trusting the doc concludes that source-package re-exports of same-module declarations are projected, while the code drops them. Either the doc or the code is wrong, and the doc hides the question (incidental lead below). The others send readers to the wrong place for leftover reporting or misstate which headers can fail.

#### Violated contract or cost

Comments kind §4: comments promising behaviour the code no longer provides.

#### Root owner

`export_projection.rs`, `direct_projection.rs`.

#### Suggested correction

Non-authorising. Make the `collect_reexport_bindings` doc state exactly which map it reads and why source-package entries are excluded, once that is confirmed. Move the missing-name check after the kind filter, or correct its comment and error text. Fix the leftover-reporting sentence and the parameter count.

#### Fix scope and preserved invariants

Comment-only, except the optional check reordering, which must keep the failure for real nominal headers.

#### Required validation

Export-projection tests if the check moves.

#### Linked findings

None.

## Checked and clean

- `model.rs` leaf vocabulary docs (`PublicParameterContract::input_type_identity`, `semantic_type_identities`, `PublicCallableReturnContract`, `PublicTraitReturnContract`, `TraitSurfaceTypeIdentity`, `PublicGenericTemplateDescriptor`, `PublicBindingExport`, `PublicExportDiagnosticProvenance`) give accurate WHY for non-obvious shapes: Never as a distinct contract, a trait-local self marker, and routes participating in equality.
- `dependency_bindings.rs`: `ProviderInterfaceId`, `ResolvedDependencyClause`, `ProviderDependencyKind`, `register` (pointer fast path) and `validate_binding_targets` docs match the code and explain the build/compiler boundary.
- `interface_closure.rs`: `ClosureIndex`, `ClosureWork`, `ClosureSelection`, the non-recursive `enqueue_canonical_type` note, `index_evidence` dedup and `collect_type_origins` private-base note are accurate.
- `interface_validation.rs`: `validate_closure_input` (deferring provider-owned evidence joins), `EvidenceJoinScope`, `validate_no_private_type_identities` (why evidence is not walked) and `validate_binding_targets` (registry-local IDs) state real non-local intent accurately.
- `local_finalization.rs:59-64` sibling-surface tolerance and `:171-173` deterministic sort comments are accurate.
- `receiver_projection.rs` `CallableSeed`, `CallableSeedKind` and `build_callable_seed_table` describe current consumers (HIR origin seeding, generic metadata) correctly, apart from the history noted in F03.
- `trait_projection.rs` `TraitRequirementGenericParameterResolver` explains why any generic parameter there is an invariant violation.
- `type_projection.rs` `TransientNominalOriginResolver`, `RootIndex::take_for_binding` and `project_trait_source_fact_to_canonical_identity` docs are accurate.
- Every file in the area has a module header.

## Limitations

- Const-value publication comments are excluded per the brief (`fold_constant_value`, `FoldedValueJoinContext`, folded-default comments in `model.rs:76-85` and `:153-161`, `project_folded_default`). The constant-consumption comment at `direct_projection.rs:318-319` ("Track consumption by store ID") appears to disagree with `fold_constant_value`'s keying by defining path (`:811-812`). It was left to the const branch.
- Coverage is `partial`: `type_projection.rs` (1040-1416), `trait_projection.rs` (330-535), `evidence_projection.rs` (330-440) and `interface_validation.rs` (940-1436) were read for structure, not comment by comment.
- Static inspection only.

## Verification

- Date: 2026-12-03, independent verifier, at the current tree (production code unchanged from `4d054da6`).
- Re-checked: every cited comment and its code in `mod.rs`, `model.rs`, `interface_view.rs`, `interface_closure.rs`, `interface_validation.rs`, `dependency_bindings.rs`, `local_finalization.rs`, `export_projection.rs`, `direct_projection.rs`, `receiver_projection.rs`, `trait_projection.rs`, `type_projection.rs` and `evidence_projection.rs`, plus `canonical_type_identity.rs`, `project_globals.rs` and the build-side `declaration()` callers. Historical type names and the plan reference were searched across `src` and `docs/roadmap`.
- Result: 3 confirmed, 3 corrected (F01 truncation wording, F04 seed-doc attribution, F06 mutable-field count), 0 rejected.
- Limitation: static verification only.
