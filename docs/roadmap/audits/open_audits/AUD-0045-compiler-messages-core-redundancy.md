# AUD-0045: Diagnostic core redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.compiler_messages.core` - diagnostic construction, storage and failure-lane infrastructure: top-level `src/compiler_frontend/compiler_messages/*.rs`, `compiler_messages/diagnostic_types/**` and the infrastructure files of `compiler_messages/diagnostics/` (`boundary_accumulator`, `compaction`, `diagnostic_string_builder`, `draft`, `extras`, `facts`, `foreign`, `freeze`, `labels`, `mod`, `prepared`, `record`, `registry`, `report`, `resource`, `schema`, `store`, `view`). Excludes `diagnostics/families/**`, `reasons.rs`, `reason_keys.rs`, `render/**` and tests (caller evidence only).
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Every production file in the area was read in full. trait_keyword_diagnostics.rs (reserved trait keyword parse helpers) and the payload-class lists in diagnostic_token.rs were read but excluded from findings by the sweep's syntax-migration exclusion, so coverage is recorded as partial. Caller claims rest on whole-repo text search plus reading the named callers; implicit From/Into conversions cannot be traced by text search.`

## What was inspected

Read in full (audited):

- `src/compiler_frontend/compiler_messages/mod.rs`, `compiler_bug.rs`, `compiler_dev_logging.rs`, `compiler_errors.rs`, `compiler_stage.rs`, `diagnostic_bag.rs`, `diagnostic_descriptor.rs`, `diagnostic_identity.rs`, `diagnostic_severity.rs`, `diagnostic_token.rs`, `discovery_stops.rs`, `display_messages.rs`, `prepared_batch.rs`, `trait_keyword_diagnostics.rs` (read; excluded from findings)
- `src/compiler_frontend/compiler_messages/diagnostic_types/mod.rs`, `id.rs`, `type_display_snapshot.rs`, `type_display_snapshot_builder.rs`
- `src/compiler_frontend/compiler_messages/diagnostics/mod.rs`, `boundary_accumulator.rs`, `compaction.rs`, `diagnostic_string_builder.rs`, `draft.rs`, `extras.rs`, `facts.rs`, `foreign.rs`, `freeze.rs`, `labels.rs`, `prepared.rs`, `record.rs`, `registry.rs`, `report.rs`, `resource.rs`, `schema.rs`, `store.rs`, `view.rs`

Read as caller or context evidence (not audited):

- `src/build_system/build.rs:235-255`, `src/build_system/project_config.rs:79-95`, `src/projects/settings.rs:305-322`, `src/build_system/output/manifest.rs:935-955`, `src/build_system/create_project_modules/source_discovery_error.rs:134-160`, `src/projects/html_project/diagnostics.rs:157-172`, `src/compiler_frontend/single_source_compilation/moth_template.rs:756-780` (root-domain capture callers, prompted by a coordinator lead from the build-config auditor)
- `src/compiler_frontend/compiler_messages/diagnostics/reasons.rs:270-284` (`DiagnosticPlace`), `diagnostics/families/types_borrows_targets.rs:210-365` (place fact producers), `render/borrow.rs:55-215` (place fact consumers)
- `src/compiler_frontend/compiler_messages/tests/compiler_bug_tests.rs`, `diagnostics/tests/codec_tests.rs`, `diagnostics/tests/family_inventory_tests.rs`, `diagnostics/tests/report_tests.rs` (by search)
- `src/lib.rs:75-95`, `src/timing/enabled/{runtime,collector}.rs` (compiler-bug stage callers)
- Whole-repo searches for every public method of `DiagnosticBag`, `PreparedFailure`, `PreparedDiagnosticBatch`, `PreparedDiagnostic`, `DiagnosticDraft`, `BoundaryAccumulator`, `SuccessfulWarningSink`, `CompilerBugSource`, `StoredPlace`, `FAMILY_GROUPS`, `family_for_code`, every `CompilerStage` variant and the memory-ledger metric types.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`, `docs/developer-docs/style-guide/testing.mtf` (placement rule)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `docs/compiler-data-layout-design.md`: opening authority text, `Authority and ownership`, `Change-control policy`, `Hard representation invariants`, `Compilation identity context`, `Diagnostic token projection`, `Compact diagnostic architecture` (all subsections), `Single diagnostic schema authority`, `Diagnostic type-display snapshots`, `Frozen render context and cloning policy`, `Failure architecture` (all subsections), `Validation and anti-drift tests > Diagnostic tests` and `Failure-lane tests`, `Extension rules`, `Current implementation map` (compiler_messages part)
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Diagnostics and deterministic identity`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. `src/compiler_frontend/compiler_messages/**` is listed under `Never audited`. `frontend.statement_boundary_diagnostics` (AUD-0017) touched the diagnostic construction path only for statement-boundary families.
- `docs/roadmap/open-audit-findings.md`, `docs/roadmap/completed_audits_log.md`, closed AUD-0006, AUD-0017 and AUD-0020: no earlier finding on the diagnostic core storage, capture or schema machinery.
- `docs/bug-reports.md`: no entry on diagnostic storage, capture or schema.
- The build-config auditor (AUD-0041) reported the repeated root-domain capture pattern from the caller side. F03 below evaluates the owning constructor in this area. The render auditor owns `render/**`; F05's correction touches `render/borrow.rs`.
- `docs/roadmap/plans/moth-new-syntax-implementation-plan.md` (named by the sweep brief) rewrites reserved trait keyword parsing and token payload classes, hence the exclusions above.

## Findings

### AUD-0045-F01: `diagnostic_family!` duplicates its whole row and view expansion per constructor arm

- State: `closed`
- Resolution: Accepted after structural matching. One expansion now defines each row and view, with separate constructor dispatch. Independent review found an unintended entry point in the initial change. The correction restored both original grammars, including rejection of direct dispatch. All 29 grammar probes matched. Expansion outside the macro definitions, 151 registered rows and views, 65 generated constructors, diagnostic outputs and 262 runner captures matched. The 206 diagnostics tests, compiler check and Clippy passed.
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - schema.rs:208-296 and 297-370 carry identical matchers and identical band assertion, FamilyRow, view struct and FamilyView expansions; only the generated arm adds the constructor at 282-295.

#### Evidence

- `src/compiler_frontend/compiler_messages/diagnostics/schema.rs:207-296` is the `ctor: generated` arm and `schema.rs:297-370` the `ctor: manual` arm of `diagnostic_family!`.
- Both arms repeat the same matcher (`internal`, `stable`, `category`, `severity`, `title`, `facts`, `labels`, `extra`, optional `reason_key`, view attributes, `view`, `render`, optional `reserved`) and the same expansion: the band assertion (225-229 and 314-318), the `FamilyRow` constant with all nine fields (231-253 and 320-342), the view struct (255-258 and 344-347) and the `FamilyView` impl with `reason_key` and `from_record` (260-280 and 349-369).
- The only difference is the generated constructor function at 282-295, present in the first arm alone.
- Every family group invokes this macro, so every `FamilyRow` in the compiler is produced by one of two hand-maintained copies.

#### Counter-explanation tested

`macro_rules!` cannot make a trailing item optional on a keyword token, so two arms may look necessary. They are not: the common expansion can live in one internal rule (for example `(@row_and_view ...)`) that both public arms call, with the generated arm adding only the constructor. The data-layout authority requires the schema to be declared through `macro_rules!` plus const tables and forbids a procedural generator, which this keeps. Nothing in the two copies differs today, so there is no deliberate divergence to preserve.

#### Violated contract or cost

`docs/compiler-data-layout-design.md` > `Single diagnostic schema authority` makes this macro the single schema authority. Any change to the row shape (a new `FamilyRow` field, a new view trait method, a changed band rule) has to be made twice in about 70 lines of fully qualified macro text, and a missed edit in one arm silently gives manual-constructor families a different schema expansion. The style guide's macro rule allows macros only where they remove repeated structure, while this one repeats its own.

#### Root owner

`src/compiler_frontend/compiler_messages/diagnostics/schema.rs`, `diagnostic_family!`.

#### Suggested correction

Non-authorising. Move the shared expansion into one internal macro rule and make the `generated` and `manual` arms forward to it. The `generated` arm then also emits the constructor. No call site changes.

#### Fix scope and preserved invariants

`schema.rs` only. Preserve every generated item name, visibility and attribute placement, the compile-time band assertion, the `reserved` and `render: none` handling and the zero-fact `_cursor` behaviour.

#### Required validation

Targeted `cargo check` plus the diagnostics schema, family inventory and codec tests (`compiler_messages::diagnostics::tests`). An expansion diff (for example `cargo expand` on one generated and one manual family group) before and after should be identical.

#### Linked findings

None.

### AUD-0045-F02: Label message roles are kept in hand-numbered parallel tables

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - labels.rs:89-130 hand-numbers 38 constants on a u8 newtype, carries_data matches raw 4|8|11|15, and both name() and LabelWord::message need catch-all compiler_bug! arms; name() is used only by the two compaction.rs panics.

#### Evidence

`LabelMessageCode` in `src/compiler_frontend/compiler_messages/diagnostics/labels.rs` is a `u8` newtype with hand-assigned constants rather than an enum, so the role identity is restated in four places inside the file:

- `labels.rs:89-130`: 38 `pub(super) const` values numbered by hand (0-37).
- `labels.rs:134-136`: `carries_data` matches the raw numbers `4 | 8 | 11 | 15`, repeating the values of `CONFIG_INPUT_ORIGIN`, `GENERIC_INSTANTIATION_SUBSTITUTIONS`, `TYPED_FAILURE_PRODUCER` and `BUILTIN_WRITE_BACK_ORIGIN` instead of naming them.
- `labels.rs:152-200`: `name` maps each constant back to a string literal of its own identifier, purely so `compaction.rs:99-112` can name a role in a panic, and needs a `_ => compiler_bug!` arm (195-198) because the match over a newtype cannot be exhaustive.
- `labels.rs:444-545`: `LabelWord::message` repeats the constant list again and also needs a `_ => compiler_bug!` arm (541-544).

#### Counter-explanation tested

`LabelDraftMessage` (32-84) and `DurableLabelMessage` (583-634) are not part of this finding: they carry different payloads (raw `TypeId` and owned `Vec` before compaction, `TypeDisplayId` and borrowed arena slices after), so keeping both is legitimate. A packed `u8` code is also required by the 24/8-bit `LabelWord` layout in the authority. That layout does not need a newtype: a `#[repr(u8)]` field-less enum stores the same byte. Decoding the byte in `LabelWord::message_code` would need one checked conversion. That conversion is the single place a corrupt word can be detected, which replaces the two catch-all panic arms rather than adding one.

#### Violated contract or cost

`AGENTS.md` "Keep one owner for each fact and rule". Adding a label role today means choosing a free number, adding it to `name`, to `message`, and to `carries_data` by number if it carries data. A number that collides or a data-bearing code missing from `carries_data` compiles cleanly and fails only at runtime (a wrong `label_data` row or a `compiler_bug!`). An enum makes the compiler check all of that.

#### Root owner

`src/compiler_frontend/compiler_messages/diagnostics/labels.rs`, `LabelMessageCode`.

#### Suggested correction

Non-authorising. Replace the newtype with a `#[repr(u8)]` enum, derive `Debug` (or use a `const fn` name over the enum) for the role diagnostic, write `carries_data` and `is_universal` as matches over named variants, and decode `LabelWord` through one checked `from_u8`. Delete `name` and both catch-all arms.

#### Fix scope and preserved invariants

`labels.rs`, `compaction.rs` (role panic text) and family `labels: [...]` lists, which already name the constants and become enum paths. Preserve the `LabelWord` bit layout, code 0 as `NONE`, the universal-role set, the `#[cfg(test)]` `VALUE_MOVED_HERE` role and the compaction panic for undeclared roles.

#### Required validation

Targeted `cargo check`, the label and compaction tests under `compiler_messages::diagnostics::tests`, and the layout assertion for `SecondaryDiagnosticLabel` (12 bytes).

#### Linked findings

AUD-0045-F04 touches the same label types but has an independent fix.

### AUD-0045-F03: Root-domain failure capture is rebuilt at six call sites, four with an unreachable error branch

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - the six sites and the unreachable Err arm for the four `|| None` callers check out; the evidence now lists the third spelling in source_discovery_error.rs (`PreparedFailure::Infrastructure(error.into())`) and the capture_html_diagnostic reference count wording.

#### Evidence

- `PreparedFailure::capture_diagnosed` at `src/compiler_frontend/compiler_messages/diagnostic_bag.rs:111-126` owns "capture a bag into a batch and map a capture failure into the infrastructure lane" for local-domain batches only.
- No equivalent exists for `PreparedDiagnosticBatch::capture_from_root_string_table` (`prepared_batch.rs:171-192`), so callers repeat `capture_from_root_string_table(...)` followed by `Ok => PreparedFailure::Diagnosed, Err => PreparedFailure::from` in three spellings (`match`, `.map(...).unwrap_or_else(...)`, or `Err(error) => PreparedFailure::Infrastructure(error.into())` in `source_discovery_error.rs`):
  - `src/build_system/build.rs:243-251`
  - `src/build_system/project_config.rs:83-93`
  - `src/projects/settings.rs:313-320`
  - `src/build_system/output/manifest.rs:947-954`
  - `src/build_system/create_project_modules/source_discovery_error.rs:142-150`
  - `src/projects/html_project/diagnostics.rs:164-171` (`capture_html_diagnostic`, itself a local wrapper with 12 references besides its definition)
- The first four pass `None` for the environment and `|| None` for the path table. `capture_from_root_string_table` can fail only in `validate_path_table_pairing` (`prepared_batch.rs:59-79`), which `attach_required_path_rows` (110-125) calls only when the path-table closure returns `Some`. With `|| None` the `Err` arm at those four sites can never run.
- `src/compiler_frontend/single_source_compilation/moth_template.rs:765` also calls the root capture but builds a warning batch, not a failure, so it is not part of this pattern.

#### Counter-explanation tested

The six callers belong to different owners (build, config, projects, HTML builder), so local helpers could be seen as owner-specific. They are not: every one performs the same lane mapping with the same precedence, and the mapping belongs to `PreparedFailure`, which already owns the local-domain form. The root capture also deliberately differs from local capture (no string-table remap), which is why a separate root constructor rather than reuse of `capture_diagnosed` is needed.

#### Violated contract or cost

Style guide > `Returning errors`: "Centralise repeated diagnostic construction in the owning typed constructor". The lane-mapping policy lives in six places, `capture_html_diagnostic` duplicates a missing core constructor, and four sites carry dead error handling that suggests a failure mode their arguments rule out.

#### Root owner

`src/compiler_frontend/compiler_messages/diagnostic_bag.rs`, `PreparedFailure`.

#### Suggested correction

Non-authorising. Add one `PreparedFailure` constructor for root-domain capture beside `capture_diagnosed` (same argument shape as `capture_from_root_string_table`), use it at the six sites and delete `capture_html_diagnostic` in favour of it. Optionally give the no-path-table case an infallible root capture so the unreachable branch disappears by type rather than by convention.

#### Fix scope and preserved invariants

`diagnostic_bag.rs` plus the six callers. Preserve `retain_errors_only_if_failed`, root-domain identity (no string remap), path-row retention when a table is supplied and the infrastructure-dominates rule.

#### Required validation

Targeted `cargo check`, `compiler_messages::tests::prepared_batch_tests`, `boundary_failure_tests`, and the build, project-config and HTML builder tests that exercise those failure paths.

#### Linked findings

AUD-0041 (build-config redundancy) records the caller-side view; this finding is the owning constructor. Fix once from here.

### AUD-0045-F04: Primary-label handling duplicates every secondary-label walk

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - every cited walk (capture_types, three rebase passes, assert_captured, assert_label_roles, plan, write, remap_ids) repeats its secondary-label body for primary_label, and only families/constraints.rs and families/templates.rs use a primary label.
- Resolution: draft capture, rebasing, remapping, role checks and capacity planning share secondary-first label traversal. Compaction shares the payload write and retains separate primary and secondary storage in primary-first order. The focused mixed-label test verifies transactional failure and stored payload order. All 201 focused diagnostic tests passed.

#### Evidence

`DiagnosticExtraDraft` stores the primary-span message as a separate `primary_label: Option<DraftLabel>` (`extras.rs:103`) beside `labels: Vec<DraftLabel>`. Every operation that must visit all label drafts therefore writes the secondary loop and then repeats its body for the primary label:

- `draft.rs:599-621` (`capture_types`): identical data-word capture loops for `labels` and `primary_label`, then two identical commit blocks at 633-645.
- `draft.rs:664-683` (rebase preflight assertions), `draft.rs:691-705` (rebase check loop) and `draft.rs:724-740` (rebase commit loop): each written twice.
- `compaction.rs:72-82` (`assert_captured`) and `compaction.rs:98-113` (`assert_label_roles`): each written twice with near-identical messages.
- `compaction.rs:140-151` (`plan`): the label-data row count is computed separately for the primary label and summed.
- `compaction.rs:303-320` and `322-340` (`write`): the label-data row push, including the substitution-base offset, is copied verbatim for the primary label and each secondary label.
- `extras.rs:127-132` (`remap_ids`): the same loop body for both.

#### Counter-explanation tested

The primary label really is stored differently: it has no span of its own, is never reordered by `with_label_at`, and compacts into the extra record's `primary_label` word rather than the labels arena. Those differences matter only for insertion and for the final store push. Type capture, rebasing, role checks, capacity planning, remapping and the label-data row step are identical, because both are the same `DraftLabel` type encoded by the same `encode_label`.

#### Violated contract or cost

Redundancy checklist > repeated multi-step policy. Seven operations exist in two copies each. A change to label type capture, rebasing or data rows (for example a third data word or a new type-bearing label role) must be made in both copies, and a missed copy affects only diagnostics that use a primary label, which today are two families (`families/constraints.rs`, `families/templates.rs`) and therefore lightly exercised.

#### Root owner

`src/compiler_frontend/compiler_messages/diagnostics/extras.rs` (`DiagnosticExtraDraft`), consumed by `draft.rs` and `compaction.rs`.

#### Suggested correction

Non-authorising. Give `DiagnosticExtraDraft` an iterator pair (for example `label_drafts()` and `label_drafts_mut()`) that yields the primary label, if any, then the secondary labels, and rewrite the six walks over it. In `write`, extract one `push_label_data_row(label, substitution_base) -> u32` step shared by both stores.

#### Fix scope and preserved invariants

`extras.rs`, `draft.rs`, `compaction.rs`. Preserve all-or-nothing capture and rebasing, the plan-then-write split, the 24-bit label-data limit, the `needs_extra` / `has_extra` agreement and distinct panic text if tests assert it.

#### Required validation

Targeted `cargo check` and `compiler_messages::diagnostics::tests` (compaction, capture, remap, rebase and primary-label tests).

#### Linked findings

AUD-0045-F02 (same file group, independent fix).

### AUD-0045-F05: `StoredPlace` mirrors `DiagnosticPlace` and every reader converts it back

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - StoredPlace is a one-to-one copy of DiagnosticPlace and every render/borrow.rs reader converts back; the claim that codec tests are the only other users was wrong, as about ten test files call .diagnostic_place(), so evidence and fix scope now list them.

#### Evidence

- `src/compiler_frontend/compiler_messages/diagnostics/facts.rs:581-597` defines `StoredPlace { Unknown, Local(StringId), Path(PathId) }` and `StoredPlace::diagnostic_place`, a one-to-one conversion to `DiagnosticPlace { Local(StringId), Path(PathId), Unknown }` (`reasons.rs:278-283`).
- `PlaceFact` (600-642) and `OptPlaceFact` (647-679) take `DiagnosticPlace` as `Draft` and return `StoredPlace` as `Durable`.
- Every production reader immediately converts back: `render/borrow.rs:60, 63, 105, 108, 148, 152, 213`. The other uses are tests: codec assertions in `diagnostics/tests/codec_tests.rs:185-194, 1244`, and `.diagnostic_place()` conversions in `diagnostics/tests/remap_tests.rs`, `render/tests/family_render_tests.rs`, four borrow-checker test files and `generated/convergence/allocation/tests/snapshot_delivery.rs`.

#### Counter-explanation tested

`StoredPlace` is `Copy` and `DiagnosticPlace` is not, and family views return `Durable` by value. That does not need a second type: both variants hold `Copy` IDs, so `DiagnosticPlace` can derive `Copy` and serve as `Durable` directly, as `TokenFact` already does with `DiagnosticToken` for both sides. The data-layout authority names `DiagnosticPlace` as the typed value `PlaceFact` encodes and does not mention a separate stored form.

#### Violated contract or cost

`AGENTS.md` "Avoid wrapper types ... whose main effect is another navigation step" and "Keep one owner for each fact". Two enums with the same variants in different order must stay in step, and seven renderer sites carry a conversion call that does nothing.

#### Root owner

`src/compiler_frontend/compiler_messages/diagnostics/facts.rs`, `PlaceFact` and `OptPlaceFact`.

#### Suggested correction

Non-authorising. Derive `Copy` on `DiagnosticPlace`, set `Durable = DiagnosticPlace` (and `Option<DiagnosticPlace>`), delete `StoredPlace` and drop the `.diagnostic_place()` calls. The data-layout snippet for `DiagnosticPlace` would gain `Copy` as a documentation follow-up.

#### Fix scope and preserved invariants

`facts.rs`, `reasons.rs` (one derive), `render/borrow.rs` (render auditor's area), codec tests and the test files above that call `.diagnostic_place()`. Preserve the place word layout, the distinct absent marker of `OptPlaceFact` and decoding rejection of invalid tags.

#### Required validation

Targeted `cargo check`, codec tests and the borrow render tests.

#### Linked findings

None.

### AUD-0045-F06: Two private forwarders add a navigation step without a boundary

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - append_prepared (387-393) only forwards to append_prepared_inner, whose other caller (352) is on another BoundaryAccumulator and could call append_prepared; format_bug_parts has format_compiler_bug_report as its sole caller.
- Resolution: warning accumulation and other callers now use one `append_prepared` implementation. The compiler-bug report formatter reads the report directly and preserves source rendering and caller tracking. All 364 focused compiler-message tests passed.

#### Evidence

- `src/compiler_frontend/compiler_messages/diagnostics/boundary_accumulator.rs:387-393`: `append_prepared` only calls `append_prepared_inner` (395-472) with the same arguments. The inner name exists because `finish_successful_warnings` (352) calls the private function on another accumulator, which it could do through `append_prepared` equally.
- `src/compiler_frontend/compiler_messages/compiler_bug.rs:99-107`: `format_compiler_bug_report` only destructures the report into `format_bug_parts` (109-138), whose sole caller it is.

#### Counter-explanation tested

A private inner function sometimes protects a public API from internal-only parameters. Neither case adds or hides a parameter: the signatures match one-to-one (or one struct to its own fields). `format_bug_parts` is not reused for a report-less path either.

#### Violated contract or cost

`AGENTS.md` "Avoid ... forwarding helpers ... whose main effect is another navigation step". Small cost: readers follow an extra hop for both the accumulator's main append path and the compiler-bug renderer.

#### Root owner

`boundary_accumulator.rs` and `compiler_bug.rs`.

#### Suggested correction

Non-authorising. Inline each inner body into its public function and delete the forwarder.

#### Fix scope and preserved invariants

Two files. No behaviour change.

#### Required validation

Targeted `cargo check` and `compiler_messages::tests::compiler_bug_tests`.

#### Linked findings

None.

### AUD-0045-F07: Report memory metrics restate every store metric field by field

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - report.rs:117-144 restates the 14 DiagnosticStoreMemoryMetrics fields and report.rs:360-373 sums them with fourteen hand-written += lines, both under the same test/data_layout_memory_probe gate.

#### Evidence

- `src/compiler_frontend/compiler_messages/diagnostics/store.rs:41-101` defines `DiagnosticStoreMemoryMetrics` (14 fields) and computes it.
- `src/compiler_frontend/compiler_messages/diagnostics/report.rs:117-144` defines `DiagnosticReportMemoryMetrics`, which repeats the same 14 store fields alongside report, run, foreign-context and type-display totals, and `report.rs:353-373` copies each store field across with fourteen hand-written `+=` lines.
- Both are gated on `test` or `data_layout_memory_probe`. The flattening continues outside the area into `build_system/create_project_modules/compiled_boundary.rs:1331-1500` and `benchmarking/frontend.rs:140-274`.

#### Counter-explanation tested

A flat struct is convenient for benchmark output that prints named columns. The output can still be flat while the in-area aggregation embeds `DiagnosticStoreMemoryMetrics` once and sums it with one `AddAssign`. The consumer-side flattening is outside this area and is not claimed here.

#### Violated contract or cost

Adding a store arena requires matching edits to the store metric struct, its constructor, the report metric struct and the summation, and a missed field silently under-reports memory in the layout probe the authority relies on (`Performance evidence and acceptance`).

#### Root owner

`report.rs`, `DiagnosticReportMemoryMetrics`.

#### Suggested correction

Non-authorising. Embed `DiagnosticStoreMemoryMetrics` as one field of the report metrics and add an `AddAssign` (or `accumulate`) on it. Leave external flattening to its own owners.

#### Fix scope and preserved invariants

`store.rs`, `report.rs`, `diagnostics/tests/report_tests.rs` field paths, and the two external readers if they read the moved fields. Preserve reported values.

#### Required validation

`cargo check --features data_layout_memory_probe` and the report memory tests.

#### Linked findings

None.

## Checked and clean

- **Compaction plan and write** (`compaction.rs`): the check-then-write split is the authority's all-or-nothing contract, and `plan`'s `needs_extra` and `write`'s `has_extra` are deliberately paired with a comment. Not redundant.
- **Fact codecs** (`facts.rs`): each optional codec owns its own sentinel (`u32::MAX`, `ABSENT_TYPE_WORD`, `ABSENT_PLACE_WORD`, zero for units) as the authority requires, so the similar `Opt*` bodies encode different domains. The eight explicit no-op `remap_ids` bodies could use a trait default, but forcing each codec to state its identity behaviour guards against silently unremapped identity words. Kept.
- **Draft and durable label messages**: `LabelDraftMessage` and `DurableLabelMessage` carry different payload types (pre- and post-capture). Not merged by F02.
- **`ChildRange`** (`type_display_snapshot.rs:97-100`) and **`DiagnosticListRange`** (`extras.rs:17-36`) share a shape but serve different stores with different visibility and validation (public fields versus checked constructors). Merging would couple the type-display module to diagnostic-store internals. Kept.
- **Capture constructors** (`prepared_batch.rs`): `capture_from_bag` and `capture_with_required_paths` look alike but differ in behaviour. The first retains any supplied path table without a required-path scan or pairing validation, the second retains a table only when paths are required and validates it. Not equivalent, so not filed. The missing validation is passed on as an incidental lead.
- **`PreparedFailure` lane merging** (`diagnostic_bag.rs:128-160`): `with_infrastructure_cause`, `with_later` and `with_infrastructure_errors` have distinct callers and implement the infrastructure-dominates rule once.
- **`InfrastructureErrors` and `InfrastructureFailure`** (`compiler_errors.rs`): one constructor per kind, typed details, ordered causes, size assertion. The `From` conversions to and from `Box<InfrastructureErrors>` each have callers.
- **Compiler-bug source form** (`compiler_bug.rs:41-86`, `compiler_bug!` `source =` arm): no production site uses it, but `docs/compiler-data-layout-design.md` > `Lane 3: compiler bugs` mandates `CompilerBugSource::from_span`, and a focused test covers it. Authority-backed, not dead code.
- **Registry** (`registry.rs`): `FAMILY_GROUPS_FOR_CHECK` and `FAMILY_GROUPS` name one slice twice, but the const exists for compile-time uniqueness checking and the static is the runtime table. Too small to file.
- **Freeze, report and view** (`freeze.rs`, `report.rs`, `view.rs`, `store.rs`): domain registration, run building, `into_errors` filtering and record views each have one owner. `into_errors` rebuilds runs because it filters records, not as a second run builder.
- **Type-display snapshot and builder**: one formatter (`datatypes/display.rs`) serves live and snapshot paths, as the authority requires. `append`, remap and builder logic are single-owner.
- **`DiagnosticStringBuilder`**, `DiagnosticDescriptor`, `DiagnosticSeverity`, `diagnostic_identity.rs`, `discovery_stops.rs`, `record.rs`, `resource.rs`, `display_messages.rs`, `compiler_dev_logging.rs`: single-purpose, all public items have callers.
- **`CompilerStage`**: every variant is constructed in production (`Timing` only under `timers`, `Unknown` only under `test_compiler_bug`).

## Limitations

- `trait_keyword_diagnostics.rs` (reserved `must`/`This` parse helpers) and the token payload-class lists in `diagnostic_token.rs` were read but excluded from findings: the syntax migration rewrites trait keyword parsing and token payload classes.
- `diagnostics/families/**`, `reasons.rs`, `reason_keys.rs`, `render/**` and tests were out of scope and read only as caller evidence.
- No builds, tests or macro expansion were run. "No caller" claims rely on text search. Implicit `From`/`Into` conversions, in particular `impl From<DiagnosticDraft> for PreparedFailure` (`diagnostic_bag.rs:179-188`), could not be traced to callers, so that impl is neither filed as dead nor cleared.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited path and line range for F01-F07 in the current tree (production code unchanged from `4d054da6`), re-ran whole-repo text searches for `capture_from_root_string_table`, `capture_html_diagnostic`, `StoredPlace`, `.diagnostic_place()`, `append_prepared_inner`, `format_bug_parts` and `LabelMessageCode::name`, and checked `docs/bug-reports.md`, the open-findings index and the sweep exclusions for overlap.
- Result: 5 confirmed (F01, F02, F04, F06, F07), 2 confirmed with correction (F03, F05), 0 rejected.
- Limitation: static verification only. No builds, tests or macro expansion were run.
