# AUD-0185: Typed template publication tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.typed_template_publication` - Phase 8 changes from typed wrapper and insert publication through the generic `ConstTemplatePattern`, stored local and portable forms, consumer rebuild, donor diagnostic sites and replay conditions, config `delete_mixed` cleanup, tests and status documents. Excludes MON codec migration, the deferred publication of imported text inserts and unrelated runtime template lowering.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `280831a28..e3d0d73151`. Reviewed as an uncommitted candidate, then five correction rounds independently verified, ending with VerifyP8R5 judging the candidate ready. `just validate` passed on the audited tree (10,381 Rust tests and 4,363 project outcomes), as did formatting, Clippy, all 560 template outcomes, `just test-honesty-audit`, the documentation check and build and `git diff --check`. Serial debug checks, not release qualification.

## What was inspected

Every file in the Phase 8 candidate diff, grouped by owner: `folded_template.rs`, `folded_value.rs`, `project_globals.rs`, `compiler_frontend/mod.rs`, `ast/expressions/parse_expression_dispatch.rs`, `ast/const_values/{store,binding}.rs`, `const_execution/budget.rs`, `ast/templates/tir/{mod,public_const_rebuild,slot_layout,construction_output,node,store}.rs` with `tir/fold/reducer.rs`, import projection `values.rs`, `ast/module_ast/{environment/public_surface.rs,finalization/finalizer.rs,finalization/mod.rs,scope_context.rs,scope_context/builders.rs}`, `ast/templates/{create_template_node.rs,template_body_parser.rs,template_head_parser/head_expressions.rs,template_head_parser/head_parser.rs}`, `ast/field_access/parse_chain.rs`, `ast/file_value_resolution.rs`, `ast/generic_functions/materialisation/{nominal_blueprints.rs,preparation_freeze.rs}`, `compiler_messages/{diagnostics/families/templates.rs,diagnostics/reason_keys.rs,diagnostics/reasons.rs,render/templates.rs}`, `public_interface/{direct_projection.rs,model.rs}`, `single_source_compilation/config.rs`, build `project_config.rs`, `project_config/validation.rs` and `resource_unions.rs`, plus the deleted `finalization/public_const_templates.rs`. Tests inspected: the changed Rust tests under `const_values`, `templates/tir`, finalization, generic materialisation, headers, HIR, public interface and build system, including `entry_api_stability_tests.rs`, `template_receiver_span_tests.rs`, `public_const_rebuild_tests.rs` and `slot_layout_tests.rs`. Also `tests/cases/manifest.toml` and the new, renamed and removed `typed_slot_*`, `typed_open_wrapper_*` and `config_typed_helper_*` cases. Documents inspected: `docs/docs/progress/@entry.moth`, `docs/roadmap/roadmap.md`, `docs/compiler-design-overview.md`, `index.md` and `docs/bug-reports.md`.

## Authorities read

Audit guide, the Tests kind checklist and audit README. Syntax plan Phase 8 (8.1 to 8.4 and Exit). Unified bracket construction B25 gates A to D. Typed slot publication contract `language.templates.typed_slot_publication`, template and constant references, testing standards, style guide, cheatsheet and validation routes.

## Existing findings and active plans checked

Phase 8 of the syntax plan, the bug queue, open findings and the coverage log. The bug-queue entries for captured open wrappers keeping no declaration sites and private captured wrapper interface changes are recorded Phase 8 limitations. The imported-insert entry remains the owner of the deferred imported text-insert routing. The generic body-local record-label entry was updated to record that publication no longer masks the over-capture. No open audit finding covers typed template publication.

## Findings

### AUD-0185-F01: Name config fixtures for their short-circuit contract and remove duplicates

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified in correction round 1. Two cases were renamed for their short-circuit contract and two duplicate cases were deleted.

#### Evidence

`tests/cases/manifest.toml` registers `config_typed_helper_fixed_input_precedes_siblings` (`3432`) and `config_typed_helper_shape_errors_skip_sibling_application` (`3439`), replacing `config_typed_helper_preserves_diagnostic_order` and `config_typed_helper_checks_siblings`. The duplicate cases `config_typed_helper_rejected_dev_checks_release` and `config_typed_helper_rejected_release_checks_dev` are deleted.

#### Counter-explanation tested

Renaming might look cosmetic when expectations are exact. The old names promised diagnostic order or sibling checks that the cases do not assert. The duplicates also did not detect a distinct regression beyond the surviving `*_no_collision` cases.

#### Violated contract or cost

Test names must name the contract they protect, and duplicate cases add maintenance without distinct protection.

#### Root owner

Config integration cases and `tests/cases/manifest.toml`.

#### Suggested correction

Non-authorising. Rename each case to its short-circuit contract and delete the duplicates.

#### Fix scope and preserved invariants

Assertions for the renamed cases are unchanged. Distinct regression coverage is preserved.

#### Required validation

The renamed config cases and the remaining config typed-helper cases.

#### Linked findings

None.

### AUD-0185-F02: Make the primary parity case discriminate imported and local behaviour

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified in correction round 1. The primary case gained a sentinel loop, a grouped child, a nonempty fallback with an explicit empty, a guard-only effect, a guarded typed slot and a typed facade alias.

#### Evidence

`tests/cases/typed_slot_publication` is the primary `language.templates.typed_slot_publication` case (`tests/cases/manifest.toml:8236`). Its input `input/@entry.moth` (160 lines) and exact output in `expect.toml` now exercise the listed forms across local and imported twins. `tests/cases/typed_slot_imported_named_mismatch` and `tests/cases/typed_slot_imported_output_mismatch` use slot and declaration lines that are distinct.

#### Counter-explanation tested

The case already compiled and rendered public forms, so it might look sufficient. Parity output could match even when a required interaction was omitted or when local and imported paths shared a defect. The added forms make a wrong path change exact output or evaluation count.

#### Violated contract or cost

Phase 8.3 requires parity over positional and named fills, explicit empty paths, repeated keys, missing and conflicting slots, loop-as-one-argument, direct and grouped children, inactive invalid operands and guard-only payloads.

#### Root owner

Primary integration case `tests/cases/typed_slot_publication`.

#### Suggested correction

Non-authorising. Add the discriminating forms to the primary case and keep mismatch source lines distinct in the rejection cases.

#### Fix scope and preserved invariants

True negatives remain. The case keeps one primary role for the contract.

#### Required validation

`typed_slot_publication`, `typed_slot_imported_argument_mismatch` and `typed_slot_imported_output_mismatch`.

#### Linked findings

See AUD-0185-F05.

### AUD-0185-F03: Keep the new Phase 8 case directories tracked

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified in correction rounds 2 and 3. New case directories were added with intent-to-add, including the composed donor fixture.

#### Evidence

The new `tests/cases/typed_slot_*` and `tests/cases/typed_open_wrapper_import_escape_rejected` directories are listed as added files in the candidate. Correction round 2 found the new case directories untracked. Correction round 3 found `tests/cases/typed_slot_composed_donor_label` untracked.

#### Counter-explanation tested

The working tree still contained the fixtures, so a local run could pass. An untracked fixture would not ship with the branch and would be absent from the accepted baseline.

#### Violated contract or cost

New tests and their inputs must be tracked in the revision that records coverage. The manifest alone does not ship the fixture inputs.

#### Root owner

The Phase 8 integration case tree.

#### Suggested correction

Non-authorising. Add every new case directory to the tracked change.

#### Fix scope and preserved invariants

No expectation changes.

#### Required validation

The candidate diff lists every new case file and the manifest resolves each case.

#### Linked findings

None.

### AUD-0185-F04: Assert guard ancestry in both restoration directions

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified in correction round 2. The absent-guard replay check is asserted false both before and after receiver restoration.

#### Evidence

`restore_receiver_keeps_guard_ancestry_and_drops_guard_conflicts` (`ast/templates/tir/tests/slot_layout_tests.rs:889`) asserts `!schema.replays_slot(tone, |_| false)` before `restore_receiver` and asserts the published guard replay and the absent-guard false result again after restoration. `rebuilt_schema_restores_a_selected_away_value_consumer` (`public_const_rebuild_tests.rs:361`) keeps the value consumer, output, site and owner assertions.

#### Counter-explanation tested

Checking only that the restored guard replays could pass while the receiver wrongly replays when the guard is absent. Restoration must preserve both the guard chain and its negative case.

#### Violated contract or cost

A restored receiver must keep its published guard ancestry, including the condition under which it does not replay.

#### Root owner

`ast/templates/tir/tests/slot_layout_tests.rs` and `public_const_rebuild_tests.rs`.

#### Suggested correction

Non-authorising. Assert the absent-guard replay is false before and after restoration.

#### Fix scope and preserved invariants

Conflict-drop and value-consumer assertions are kept.

#### Required validation

`restore_receiver_keeps_guard_ancestry_and_drops_guard_conflicts`.

#### Linked findings

See AUD-0185-F10.

### AUD-0185-F05: Give rejection fixtures distinct declaration and slot lines

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified in correction round 2. `typed_slot_imported_rejections` applies a facade alias with slot line 3 distinct from declaration line 2, and `typed_slot_imported_output_mismatch` has declaration line 2 distinct from slot line 4.

#### Evidence

`tests/cases/typed_slot_imported_rejections/input/images/provider/@mod.moth` declares the wrapper at line 2 and its slot at line 3. Its `expect.toml` asserts primary line 6 and the related donor label at `input/images/provider/@mod.moth:3`. `tests/cases/typed_slot_imported_output_mismatch/input/typed/@mod.moth` declares the wrapper at line 2 and its slot at line 4. Its `expect.toml` asserts primary line 4 and the related declaration label at `input/typed/@mod.moth:2`.

#### Counter-explanation tested

The rejection already asserted a stable code and reason. With the declaration and slot on one line, a wrong label role could still pass. Distinct lines prove which donor site each assertion observes.

#### Violated contract or cost

Diagnostic assertions must distinguish the declaration label from the slot label.

#### Root owner

`tests/cases/typed_slot_imported_rejections` and `tests/cases/typed_slot_imported_output_mismatch`.

#### Suggested correction

Non-authorising. Place the slot and declaration on distinct lines and assert both sites.

#### Fix scope and preserved invariants

Reasons, codes and multiplicity are unchanged.

#### Required validation

`typed_slot_imported_rejections` and `typed_slot_imported_output_mismatch`.

#### Linked findings

See AUD-0185-F02.

### AUD-0185-F06: Inline function heads in the Phase 8 corpus

- State: `closed`
- Kind: `Tests`
- Disposition: Rejected. Declined in correction round 2. The corpus uses inline function heads throughout and the formatter accepts them.

#### Evidence

The new fixtures use inline heads such as `probe_imported {-> String:` in `tests/cases/typed_slot_selected_away_show/input/@entry.moth:5` and `copy_filled {n I32 -> String:` in `tests/cases/typed_slot_publication_lowering/input/@entry.moth:26`. Existing corpus cases follow the same layout.

#### Counter-explanation tested

A multiline head might look more consistent with one local style. Changing corpus layout here would be a formatter migration concern rather than a test weakness.

#### Violated contract or cost

None.

#### Root owner

Test corpus layout and the later formatter migration.

#### Suggested correction

None in Phase 8.

#### Fix scope and preserved invariants

None.

#### Required validation

None.

#### Linked findings

None.

### AUD-0185-F07: Run multi-module cases in directory mode

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified in correction round 2. Every multi-module Phase 8 case sets `entry = "."` and the correction record reports directory-mode passes.

#### Evidence

The expect files for the multi-module Phase 8 cases begin with `entry = "."`, including `tests/cases/typed_slot_publication/expect.toml:1`, `typed_slot_publication_lowering/expect.toml:1`, `typed_slot_imported_rejections/expect.toml:1`, `typed_slot_composed_donor_label/expect.toml:1` and `typed_open_wrapper_import_escape_rejected/expect.toml:1`. HarvestContracts found the original synthetic single-file mode.

#### Counter-explanation tested

Synthetic single-file mode can exercise some import forms. It does not drive directory-mode module discovery, package origins and public interface export and import through the real project path.

#### Violated contract or cost

Multi-module publication cases must run through directory mode so they protect the actual cross-module boundary.

#### Root owner

Phase 8 integration expect files and `tests/cases/manifest.toml`.

#### Suggested correction

Non-authorising. Set `entry = "."` on every multi-module Phase 8 case.

#### Fix scope and preserved invariants

Expected output and diagnostics are unchanged. All affected cases pass in directory mode.

#### Required validation

Directory-mode runs of the multi-module Phase 8 cases.

#### Linked findings

See AUD-0185-F03.

### AUD-0185-F08: Cover lowering with copy-before-mutation and failure after earlier effects

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified in correction round 3. `typed_slot_publication_lowering` now applies imported and local typed wrappers directly for copy-before-mutation in filled and default forms and for a failed construction after an earlier effect.

#### Evidence

`tests/cases/typed_slot_publication_lowering/input/@entry.moth` adds `copy_filled`, `copy_default`, `attempt_imported`, `attempt_local` and `construction_outcome` (`20-95`). Its `expect.toml` asserts exact output for both local and imported forms. The skeleton previously lacked proof for these gate B and gate D paths.

#### Counter-explanation tested

The primary case already checked mutations on completed values. B25 gate B requires a copy or retained value read before a later contribution mutates its source, and gate D requires a failed construction after an earlier effect to keep the effect once and leave the target unchanged. Those are distinct lowering paths.

#### Violated contract or cost

Phase 8.4 and B25 gates B and D require copy-before-mutation and failure after earlier effects to be observed through lowering.

#### Root owner

`tests/cases/typed_slot_publication_lowering`.

#### Suggested correction

Non-authorising. Add imported and local filled and default copies and a failed construction after an earlier effect with exact outcomes.

#### Fix scope and preserved invariants

The case keeps local and imported twins and exact output assertions.

#### Required validation

`typed_slot_publication_lowering`.

#### Linked findings

See AUD-0185-F09.

### AUD-0185-F09: Add a copy read before a later contribution mutates its source

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified in correction round 4. `copy_read` applies imported and local `rows` with `[copy source][[grow(~source)]]` and renders `<0><3><2>/<3><4>` for both.

#### Evidence

`tests/cases/typed_slot_publication_lowering/input/@entry.moth` adds `grow` and `copy_read` (`45-51`). The imported and local sources are copied, then a later contribution mutates the source through `grow(~source)`. `expect.toml` asserts the line `I<0><3><2>/<3><4>|L<0><3><2>/<3><4>`. `copy` is not a head argument form, so the read is a body child.

#### Counter-explanation tested

Filled and default copies already exercise mutation after construction. They do not cover a `copy` body child read before a later contribution mutates its source, which is the gate B wording.

#### Violated contract or cost

B25 gate B and Phase 8.4 require a copy read before a later contribution mutates its source.

#### Root owner

`tests/cases/typed_slot_publication_lowering`.

#### Suggested correction

Non-authorising. Add the `copy_read` body-child case for imported and local rows with exact output.

#### Fix scope and preserved invariants

Local and imported twins produce the same output.

#### Required validation

`typed_slot_publication_lowering`.

#### Linked findings

See AUD-0185-F08.

### AUD-0185-F10: Count evaluations in the guarded selected-away probe

- State: `closed`
- Kind: `Tests`
- Disposition: Accepted. Fixed and independently verified in correction round 5. `ancestry_supplied_probe` counts imported and local evaluations as `1/1/1/1|1/1`.

#### Evidence

`tests/cases/typed_slot_publication/input/@entry.moth` defines `ancestry_supplied_probe` with `tick` counters for imported and local guarded forms and returns their lengths and counts (`132-139`). `tests/cases/typed_slot_publication/expect.toml` asserts the final output line `1/1/1/1|1/1`. Boundary cases `typed_slot_selected_away_show` and `typed_slot_selected_away_loose` assert the rejection diagnostics for the selected-away forms.

#### Counter-explanation tested

Output lengths alone could match while an effect ran more than once or not at all. Counting evaluations on both twins proves one evaluation and nothing rendered from the selected-away occurrence.

#### Violated contract or cost

Phase 8.4 and B25 gate B require effects to run once in authored order. A selected-away value consumer must not render or add evaluations.

#### Root owner

`tests/cases/typed_slot_publication` and the selected-away boundary cases.

#### Suggested correction

Non-authorising. Count imported and local evaluations in the guarded selected-away probe and assert the combined count.

#### Fix scope and preserved invariants

The selected-away boundary diagnostics are unchanged.

#### Required validation

`typed_slot_publication`, `typed_slot_selected_away_show` and `typed_slot_selected_away_loose`.

#### Linked findings

See AUD-0185-F04.

## Checked and clean

All multi-module Phase 8 cases declare `entry = "."`. The primary case asserts exact rendered output for local and imported twins. Rejection cases assert stable code, reason, primary line and related label line. Package and composed donor cases assert distinct package-relative paths. The Rust tests cover pattern round-trip, schema restoration, replay conditions, inert occurrences, local rebuild, budget accounting and the provider interface after slot type or default edits.

## Limitations

Read-only review of the candidate. QA lanes PubCorrectness, PubDiagTests and PubPerfStyle and the correction rounds were independently verified by VerifyP8Code/VerifyP8Tests, VerifyP8R2, VerifyP8R3, VerifyP8R4 and VerifyP8R5, with R5 judging the candidate ready. Generic sidecar and captured content wrappers still carry no declaration sites, as recorded in `docs/bug-reports.md`. MON migration, the deferred publication of imported text inserts and unrelated runtime template lowering are excluded. No release qualification.
