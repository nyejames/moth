# AUD-0046: Diagnostic core style

- State: `complete`
- Kind: `Style`
- Area: `frontend.compiler_messages.core` - diagnostic construction, storage and failure-lane infrastructure: top-level `src/compiler_frontend/compiler_messages/*.rs`, `compiler_messages/diagnostic_types/**` and the infrastructure files of `compiler_messages/diagnostics/` (`boundary_accumulator`, `compaction`, `diagnostic_string_builder`, `draft`, `extras`, `facts`, `foreign`, `freeze`, `labels`, `mod`, `prepared`, `record`, `registry`, `report`, `resource`, `schema`, `store`, `view`). Excludes `diagnostics/families/**`, `reasons.rs`, `reason_keys.rs`, `render/**` and tests (caller evidence only).
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Every production file in the area was read in full, including the long paths (BoundaryAccumulator::finish, append_prepared_inner, DiagnosticDraft capture and rebase, DiagnosticStore plan and write, DiagnosticReportSet::into_errors, TypeDisplaySnapshot::append and the builder). trait_keyword_diagnostics.rs and the payload-class handling in diagnostic_token.rs were excluded from findings by the sweep's syntax-migration exclusion, so coverage is recorded as partial. No clippy or rustfmt run.`

## What was inspected

Read in full (audited), with the normal path (draft construction, capture, prepared batch, accumulator append, freeze, compaction, report view) and the error paths (capacity fault, path-table pairing failure, infrastructure dominance, compiler-bug payload) traced end to end:

- `src/compiler_frontend/compiler_messages/mod.rs`, `compiler_bug.rs`, `compiler_dev_logging.rs`, `compiler_errors.rs`, `compiler_stage.rs`, `diagnostic_bag.rs`, `diagnostic_descriptor.rs`, `diagnostic_identity.rs`, `diagnostic_severity.rs`, `diagnostic_token.rs`, `discovery_stops.rs`, `display_messages.rs`, `prepared_batch.rs`, `trait_keyword_diagnostics.rs` (read; excluded from findings)
- `src/compiler_frontend/compiler_messages/diagnostic_types/mod.rs`, `id.rs`, `type_display_snapshot.rs`, `type_display_snapshot_builder.rs`
- `src/compiler_frontend/compiler_messages/diagnostics/mod.rs`, `boundary_accumulator.rs`, `compaction.rs`, `diagnostic_string_builder.rs`, `draft.rs`, `extras.rs`, `facts.rs`, `foreign.rs`, `freeze.rs`, `labels.rs`, `prepared.rs`, `record.rs`, `registry.rs`, `report.rs`, `resource.rs`, `schema.rs`, `store.rs`, `view.rs`

Read as caller or context evidence (not audited):

- `src/compiler_frontend/compiler_messages/diagnostics/tests/boundary_conversion_tests.rs:1195-1230`, `tests/compiler_bug_tests.rs`, `tests/discovery_stops_tests.rs` (by search)
- `src/lib.rs:75-95`, `src/timing/enabled/runtime.rs:531`, `src/timing/enabled/collector.rs:546` (feature-gated `CompilerStage` constructors)
- Whole-repo searches for callers of `unpaired_path_table_component_index`, `validate_preparation_draft_spans`, `stop_line`, every `CompilerStage` variant and the `BoundaryAccumulatorState` constructors.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`, `docs/developer-docs/style-guide/testing.mtf` > `Test location and module layout`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/style.md`
- `docs/compiler-data-layout-design.md`: opening authority text, `Hard representation invariants`, `Compilation identity context`, `Compact diagnostic architecture`, `Single diagnostic schema authority`, `Diagnostic type-display snapshots`, `Failure architecture`, `Extension rules`, `Current implementation map` (compiler_messages part)
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Diagnostics and deterministic identity`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area; `compiler_messages/**` is listed under `Never audited`.
- `docs/roadmap/open-audit-findings.md`, `docs/roadmap/completed_audits_log.md`, closed AUD-0017 and AUD-0020: no earlier style finding on this area.
- `docs/bug-reports.md`: no related entry.
- AUD-0045 (Redundancy, same area, same sweep) covers duplicated logic. Style findings below avoid restating it. Where a file has both, the redundancy finding owns the duplication and this report owns presentation only.

## Findings

### AUD-0046-F01: Long fully qualified paths in signatures whose types are already imported

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - draft.rs:271-299 spells crate::...::source::SourceId and the InfrastructureFailure path four times each although both are imported at draft.rs:20 and :29, and prepared.rs:41-46 and schema.rs:41-42 fully qualify PathId, against style-guide.mtf line 64.

#### Evidence

- `src/compiler_frontend/compiler_messages/diagnostics/draft.rs:271-308`: `DiagnosticDraft::rebind_source_ids` and its nested `rebind_span` spell `crate::compiler_frontend::source::SourceId` four times and `crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure` four times across 38 lines of signature. Both types are already imported at module scope: `InfrastructureFailure` at `draft.rs:20` and `SourceId` at `draft.rs:29`. The body is three lines of logic.
- `src/compiler_frontend/compiler_messages/diagnostics/prepared.rs:41-46`: `append_type_paths` takes `&mut Vec<crate::compiler_frontend::symbols::path_interner::PathId>`.
- `src/compiler_frontend/compiler_messages/diagnostics/schema.rs:41-42`: `FactDescriptor::append_path_ids` is typed `fn(&[u32], &mut Vec<crate::compiler_frontend::symbols::path_interner::PathId>)`.
- Caller context: `PreparedDiagnostic::rebind_source_ids` (`prepared.rs:53-58`) shows the same signature in four lines using the imported names, which is the readable form.

#### Counter-explanation tested

Full paths sometimes disambiguate two types with the same name. There is only one `SourceId`, `InfrastructureFailure` and `PathId` in scope in each file, and two of the three are already imported, so the long form adds no information. These are not macro bodies, where `$crate::` paths are required.

#### Violated contract or cost

Style guide > `Imports`: "Import long paths at module scope, including types used only in signatures." The `rebind_source_ids` signature is ten times longer than its logic, which hides that it is a plain span-rewrite over the primary and label spans.

#### Root owner

`draft.rs`, `prepared.rs`, `schema.rs`.

#### Suggested correction

Non-authorising. Use the existing imports in `draft.rs` and import `PathId` in `prepared.rs` and `schema.rs`. Optionally name the closure type once (`impl FnMut(SourceId) -> Result<SourceId, InfrastructureFailure>`) and write `rebind_span` as a two-line private function or local loop.

#### Fix scope and preserved invariants

Signatures only. No behaviour change.

#### Required validation

`cargo check` and `cargo fmt --check`.

#### Linked findings

None.

### AUD-0046-F02: Path-table pairing check lives in the infrastructure-failure module, away from its only caller

- State: `closed`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - unpaired_path_table_component_index (compiler_errors.rs:112-147) is the only PathTable/StringTable code in a module documented as infrastructure-failure aggregation, and its sole caller is the single-use validate_path_table_pairing in prepared_batch.rs:59-79.

#### Evidence

- `src/compiler_frontend/compiler_messages/compiler_errors.rs:112-147` defines `unpaired_path_table_component_index`, a `PathTable` / `StringTable` consistency check written as a dense chain (`iter().copied().flat_map(successors).find(...).map(...)`, then a second `find_map` with `then_some`).
- Its sole caller is `validate_path_table_pairing` at `src/compiler_frontend/compiler_messages/prepared_batch.rs:59-79`, reached through `super::compiler_errors::` with a path-qualified call. That wrapper is itself single-use and only turns the `Option<usize>` into an `InfrastructureFailure`.
- `compiler_errors.rs`'s module documentation (lines 1-18) describes infrastructure failures, cause aggregation and the result boundary. It does not mention path tables, and nothing else in the file touches `PathTable` or `StringTable`.

#### Counter-explanation tested

The helper could be placed there so other boundaries can share it. No other caller exists in the repository, and the check's meaning ("may this batch retain this path table with this string table?") belongs to prepared-batch capture. Its result is an infrastructure failure, but producing a failure does not make the check part of the failure type's module.

#### Violated contract or cost

Style guide > `Code style and organisation`: "Each module should have one clear responsibility. Do not mix concerns." A reader of prepared-batch capture must jump to an unrelated module to learn what "pairable" means, and the dense chain hides the two distinct rules (required paths and their ancestors, then every non-root node).

#### Root owner

`prepared_batch.rs` (capture owns the rule). `compiler_errors.rs` loses the helper and its two imports.

#### Suggested correction

Non-authorising. Move the check into `prepared_batch.rs` beside `validate_path_table_pairing`, or merge the two into one function that returns `Result<(), InfrastructureFailure>`. Write the two rules as named loops (for example `first_unresolved_required_path` and `first_unresolved_table_node`).

#### Fix scope and preserved invariants

Two files. Preserve the check order (required paths first), the `PathId::ROOT` exclusion, the reported index and the failure message and stage.

#### Required validation

Targeted `cargo check` and the pairing tests in `diagnostics/tests/boundary_conversion_tests.rs`.

#### Linked findings

None.

#### Resolution 2026-12-03

Prepared-batch capture now owns the path-table pairing check. The required-path and ancestor pass still precedes the ascending table scan. It preserves the first failure index, DiagnosticReporting stage and exact message. All 26 boundary-conversion tests passed.

### AUD-0046-F03: `draft.rs` carries an in-file test module

- State: `closed`
- Resolution: Consolidated the preparation-span tests in the existing boundary-conversion owner. Same-source and spanless acceptance, foreign primary rejection and foreign secondary rejection each retain coverage.
- Remediation verification: All 26 boundary-conversion tests passed. The named boundary tests are identical to the baseline, with two duplicate inline wrappers removed. Independent review confirmed the production file prefix is byte-identical.
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - draft.rs:831-882 is the only in-file test module in the area, two of its cases duplicate boundary_conversion_tests.rs:1199-1227, and testing.mtf requires tests outside production files.

#### Evidence

- `src/compiler_frontend/compiler_messages/diagnostics/draft.rs:831-882` holds `#[cfg(test)] mod tests` with two tests for `validate_preparation_draft_spans`.
- The owning module already has a test directory (`diagnostics/mod.rs:31-32` declares `mod tests`), and `diagnostics/tests/boundary_conversion_tests.rs:1199-1227` already tests the same function for same-source acceptance, foreign-source rejection and spanless drafts.
- Only one in-file case is not covered there: a draft whose primary is in the preparation source but whose label is foreign (`draft.rs:872-880`).
- No other production file in the area has an in-file test module. The other modules use `#[path = "tests/..."]` or the `tests/` directory.

#### Counter-explanation tested

Small private-function tests are sometimes kept beside their code. `validate_preparation_draft_spans` is `pub(crate)` and is already imported by the external test file, so placement needs no visibility exception.

#### Violated contract or cost

`docs/developer-docs/style-guide/testing.mtf` > `Test location and module layout`: "Tests live outside production implementation files." The style checklist names test code outside its `tests/` directory. Two test owners for one function also split future edits.

#### Root owner

`draft.rs`, with `diagnostics/tests/boundary_conversion_tests.rs` as the existing test owner.

#### Suggested correction

Non-authorising. Move the foreign-label case into `boundary_conversion_tests.rs` beside the existing preparation tests and delete the in-file module. The duplicated cases go.

#### Fix scope and preserved invariants

Test placement only. Preserve coverage of foreign primary, foreign label and spanless cases.

#### Required validation

`cargo test compiler_messages::diagnostics::tests::boundary_conversion_tests`.

#### Linked findings

None.

### AUD-0046-F04: `stop_line` enumerates every flag combination by hand

- State: `rejected`
- Kind: `Style`
- Verification: rejected (2026-12, independent verifier) - the eight-arm match over three flags is exhaustive, compiler-checked and keeps every user-visible string greppable; the only current cost is that renaming a reason touches four adjacent literals in one function, the 16-arm growth argument rests on a hypothetical fourth reason, and the cited boolean-heavy rule targets API shape, not a private presentation table, so this is preference below the Style evidence bar.

#### Evidence

- `src/compiler_frontend/compiler_messages/discovery_stops.rs:42-62`: `DiagnosticDiscoveryStops::stop_line` matches the tuple of three `contains` booleans against all eight combinations and writes out each joined phrase ("module error limit, AST recovery work guard and project scheduling cutoff", "module error limit and AST recovery work guard", ...).
- Production callers: `src/builder/error.rs`, `src/projects/dev_server/build_loop.rs`, `error_page.rs` and `server.rs` (by search), so the wording is user-visible and shared across the builder SDK error text and the dev server.

#### Counter-explanation tested

An explicit table makes every output string greppable and avoids list-joining logic. The cost grows exponentially, though: a fourth stop reason would need 16 arms and the existing seven phrases rewritten, and the style guide warns against "boolean-heavy" structures where state could be expressed as data. A list join that produces the same English ("a", "a and b", "a, b and c") is a few lines and keeps every reason name in one place.

#### Violated contract or cost

Style guide > `Avoid clever Rust` (boolean-heavy APIs) and > `Match readability`. Each reason's display name appears four times in the table, so renaming one reason means editing four strings consistently.

#### Root owner

`discovery_stops.rs`.

#### Suggested correction

Non-authorising. Keep one `(flag, name)` list in declaration order, collect the set names, and join them with ", " and a final " and " (no Oxford comma, matching current output). Return `None` when the list is empty.

#### Fix scope and preserved invariants

One function. Preserve exact output strings and order for every combination (the existing discovery-stops tests should pin them).

#### Required validation

`cargo test compiler_messages::tests::discovery_stops_tests` and the CLI or dev-server tests that assert the stop line.

#### Linked findings

None.

### AUD-0046-F05: The empty accumulator state is written out four times

- State: `rejected`
- Kind: `Style`
- Verification: rejected (2026-12, independent verifier) - only three of the four sites are empty literals (429-435 seeds diagnostics, sources and paths), a missing field in a struct literal is a compile error so the claimed drift risk cannot occur silently, and repeating a five-field literal three times is a preference rather than a concrete reading cost; the unexplained `StringTable::new()` versus `empty_unallocated()` difference is passed on as a separate lead.

#### Evidence

`BoundaryAccumulatorState` is built field by field with empty vectors and `infrastructure_errors: None` at four sites in `src/compiler_frontend/compiler_messages/diagnostics/boundary_accumulator.rs`, differing only in the string table:

- `239-245` (`with_root_string_table`: the supplied root)
- `429-435` (`append_prepared_inner`, first local batch: the batch's table, plus the batch's diagnostics, source row and path rows)
- `476-482` (`append_infrastructure`: `StringTable::empty_unallocated()`)
- `586-592` (`finish`: `StringTable::new()`)

#### Counter-explanation tested

The four sites use three different string-table constructors on purpose (root, unallocated, allocated), so a single `Default` would be wrong. A constructor that takes the string table keeps that choice visible at each site while removing the repeated four-field literal. The first-batch site also seeds content, but it can start from the same constructor and then fill fields.

#### Violated contract or cost

Style guide > `Readable Rust style`: prefer named steps over repeated literal structure. A new state field must be added at four sites, and the `finish` and `append_infrastructure` defaults differ (`new` versus `empty_unallocated`) without a comment saying whether that difference matters.

#### Root owner

`boundary_accumulator.rs`, `BoundaryAccumulatorState`.

#### Suggested correction

Non-authorising. Add `BoundaryAccumulatorState::empty(string_table)` and use it at all four sites. While there, state why `finish` allocates a fresh table where `append_infrastructure` uses an unallocated one, or use one constructor if the difference is accidental.

#### Fix scope and preserved invariants

One file. Preserve the no-allocation guarantee of `BoundaryAccumulator::new` and of infrastructure-only runs.

#### Required validation

Targeted `cargo check` and `compiler_messages::tests::boundary_failure_tests`.

#### Linked findings

None.

### AUD-0046-F06: `CompilerStage` lint suppression gives the wrong reason and is broader than needed

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - the whole-enum allow at compiler_stage.rs:7-10 claims some variants never raise compiler_bug!, but every variant has production constructors and only Timing (timers) and Unknown (test_compiler_bug, lib.rs:88-92) are feature-gated, and no code maps a foreign panic payload to Unknown as its doc comment says.

#### Evidence

- `src/compiler_frontend/compiler_messages/compiler_stage.rs:7-10` suppresses `dead_code` on the whole enum with the reason "stage variants also name pipeline and host boundaries that do not currently raise compiler_bug!".
- Every variant is constructed in production code (whole-repo search). The suppression is needed only because two variants are constructed behind features: `Timing` in `src/timing/enabled/runtime.rs:531` and `collector.rs:546` (`timers`), and `Unknown` in `src/lib.rs:88-92` (`test_compiler_bug`).
- The `Unknown` doc comment (`compiler_stage.rs:27`) says it marks "a foreign panic payload whose raising stage is not recorded", but its only constructor is the deliberate test trigger.
- `schema.rs:146-149` already shows the narrower pattern: `cfg_attr(not(test), allow(dead_code, reason = ...))`.

#### Counter-explanation tested

A broad allow is simpler to maintain than a feature list. The style guide requires suppressions to be "justified and documented ... with supported reasoning", and this reason is factually wrong, so a reader cannot tell when the allow could be removed. A whole-enum allow would also hide a genuinely unused variant added later.

#### Violated contract or cost

Style guide > `Warnings and lints`. The style checklist asks auditors to verify the invariant claimed by an `allow`.

#### Root owner

`compiler_stage.rs`.

#### Suggested correction

Non-authorising. Replace the allow with `cfg_attr(not(all(feature = "timers", feature = "test_compiler_bug")), allow(dead_code, reason = "..."))` naming the two feature-gated variants, or put a variant-level allow on `Timing` and `Unknown` only. Correct the `Unknown` doc comment.

#### Fix scope and preserved invariants

One file. No behaviour change. Check the default, `timers` and `test_compiler_bug` builds stay warning-free.

#### Required validation

`cargo clippy` with default features and with each of `timers` and `test_compiler_bug`.

#### Linked findings

None.

### AUD-0046-F07: `remap_draft` builds and swaps a throwaway capacity draft

- State: `rejected`
- Kind: `Style`
- Verification: rejected (2026-12, independent verifier) - the three-line swap is correct and leaves a valid capacity draft in place, the proposed mem::replace version differs only by skipping one cheap capacity_span() call on the placeholder, and no reader is misled about behaviour, so the finding is a stylistic preference below the evidence bar.

#### Evidence

- `src/compiler_frontend/compiler_messages/diagnostics/draft.rs:806-814`: on a remap failure it builds `capacity_fault(self.capacity_span(), ...)`, swaps it into `self`, then replaces `self` again with `replacement.faulted_by(resource)`, where `replacement` now holds the original draft.
- `faulted_by` (152-174) recomputes the capacity span and builds its own capacity draft, so the first draft and its `capacity_span()` call exist only to give `std::mem::swap` something to swap in.

#### Counter-explanation tested

The swap is needed to move `self` out from behind `&mut`. A placeholder is required, but its contents are discarded, and `std::mem::replace` with a minimal placeholder states that intent directly. Computing the span twice is harmless but suggests to the reader that the placeholder's span matters.

#### Violated contract or cost

Style guide > `Readable Rust style`: the reader must trace three values through a swap to see that the result is just `original.faulted_by(resource)`.

#### Root owner

`draft.rs`, `DiagnosticDraft::remap_draft`.

#### Suggested correction

Non-authorising. Write `let original = std::mem::replace(self, Self::capacity_fault(None, CapacityResource::Store(resource))); *self = original.faulted_by(resource);` with a one-line comment that the placeholder is overwritten.

#### Fix scope and preserved invariants

One function. Preserve owner-handle retention, the dropped foreign-primary span and the `FactValue` resource.

#### Required validation

Targeted `cargo check` and the remap capacity tests in `diagnostics/tests/remap_tests.rs`.

#### Linked findings

None.

## Checked and clean

- **Module maps**: `compiler_messages/mod.rs`, `diagnostics/mod.rs` and `diagnostic_types/mod.rs` are orchestration and re-export maps with WHAT/WHY headers. Every audited file opens with module documentation stating its responsibility.
- **Lane separation**: `DiagnosticDraft`, `InfrastructureFailure` and `compiler_bug!` stay visibly separate. `PreparedFailure` keeps diagnosed and infrastructure variants distinct with one dominance rule, and capacity overflows become `COMPILER_CAPACITY_EXCEEDED` drafts rather than panics. `compiler_bug!` sites in `draft.rs`, `compaction.rs`, `labels.rs`, `freeze.rs`, `boundary_accumulator.rs` and `type_display_snapshot.rs` each name the earlier guard (preflight, `assert_captured`, plan, registration) that makes them unreachable.
- **`expect` and `assert` use**: invariant-backed `expect` messages in `extras.rs`, `store.rs`, `facts.rs`, `freeze.rs` and the snapshot modules state the invariant (checked limits, codec ownership, builder-issued IDs). Not filed.
- **Long functions**: `BoundaryAccumulator::finish` (`boundary_accumulator.rs:575-816`, about 240 lines) exceeds the ~200-line guide but is one sequential freeze with comment landmarks per phase (owner resolution, required domains, kept rows, unique databases, path merges, domain registration, per-diagnostic push). Splitting would pass most of its local tables between helpers. Kept, with a note that phase helpers are the natural split if it grows. `DiagnosticReportSet::into_errors`, `TypeDisplaySnapshot::append`, `DiagnosticStore::plan` and `write` are under the limit and read as named steps.
- **Large matches**: `encode_label`, `LabelWord::message`, `TypeDisplaySnapshot::shape` and the builder's `encode` are exhaustive one-arm-per-variant tables where grouping would add nothing. The `unit_code!` and `diagnostic_family!` macros remove real repetition (the latter's internal duplication is AUD-0045-F01).
- **Naming**: descriptive full names throughout. No `ctx`, `ty` or `expr` outside tiny scopes.
- **Clones**: `FrozenIdentityHandle` clones in `attach_frozen_identity_handle_if_missing` are cheap handle copies. `clone_preserving_inherited_prefix` in `finish_successful_warnings` is a deliberate separate warning domain.
- **`compiler_dev_logging.rs`**: repetitive feature-gated macro pairs, but each pair is a distinct cfg contract. A generator macro would hide which feature controls which log. Kept.
- **`clippy::large_enum_variant` allow** in `freeze.rs:133-136` carries an accurate reason (one move, no extra allocation).

## Limitations

- `trait_keyword_diagnostics.rs` and the token payload-class handling in `diagnostic_token.rs` were read but excluded: the syntax migration rewrites trait keyword parsing and token payload classes.
- `diagnostics/families/**`, `reasons.rs`, `reason_keys.rs`, `render/**` and tests were out of scope.
- No clippy, rustfmt or build was run, so lint findings rest on reading and text search.
- Duplicated-logic observations in the same files (label tables, primary-label walks, capture mapping, macro arms) are owned by AUD-0045 and deliberately not repeated here.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited path and line range for F01-F07, checked the quoted style-guide and testing-guide rules, re-ran whole-repo searches for `unpaired_path_table_component_index`, `validate_path_table_pairing`, `stop_line`, in-file `mod tests` modules under `compiler_messages/`, every `CompilerStage` variant's production constructors and the `BoundaryAccumulatorState` literals.
- Result: 4 confirmed (F01, F02, F03, F06), 0 corrected, 3 rejected (F04, F05, F07) as preference below the Style evidence bar.
- Limitation: static verification only. No builds, clippy, rustfmt or tests were run.
