# AUD-0183: Typed template publication performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.typed_template_publication` - Phase 8 changes from typed wrapper and insert publication through the generic `ConstTemplatePattern`, stored local and portable forms, consumer rebuild, donor diagnostic sites and replay conditions, config `delete_mixed` cleanup, tests and status documents. Excludes MON codec migration, the deferred publication of imported text inserts and unrelated runtime template lowering.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `280831a28..e3d0d73151`. Reviewed as an uncommitted candidate, then five correction rounds independently verified, ending with VerifyP8R5 judging the candidate ready. `just validate` passed on the audited tree (10,381 Rust tests and 4,363 project outcomes), as did formatting, Clippy, all 560 template outcomes, `just test-honesty-audit`, the documentation check and build and `git diff --check`. Serial debug checks, not release qualification.

## What was inspected

Every file in the Phase 8 candidate diff, grouped by owner: `folded_template.rs`, `folded_value.rs`, `project_globals.rs`, `compiler_frontend/mod.rs`, `ast/expressions/parse_expression_dispatch.rs`, `ast/const_values/{store,binding}.rs`, `const_execution/budget.rs`, `ast/templates/tir/{mod,public_const_rebuild,slot_layout,construction_output,node,store}.rs` with `tir/fold/reducer.rs`, import projection `values.rs`, `ast/module_ast/{environment/public_surface.rs,finalization/finalizer.rs,finalization/mod.rs,scope_context.rs,scope_context/builders.rs}`, `ast/templates/{create_template_node.rs,template_body_parser.rs,template_head_parser/head_expressions.rs,template_head_parser/head_parser.rs}`, `ast/field_access/parse_chain.rs`, `ast/file_value_resolution.rs`, `ast/generic_functions/materialisation/{nominal_blueprints.rs,preparation_freeze.rs}`, `compiler_messages/{diagnostics/families/templates.rs,diagnostics/reason_keys.rs,diagnostics/reasons.rs,render/templates.rs}`, `public_interface/{direct_projection.rs,model.rs}`, `single_source_compilation/config.rs`, build `project_config.rs`, `project_config/validation.rs` and `resource_unions.rs`, plus the deleted `finalization/public_const_templates.rs`. Tests inspected: the changed Rust tests under `const_values`, `templates/tir`, finalization, generic materialisation, headers, HIR, public interface and build system, including `entry_api_stability_tests.rs`, `template_receiver_span_tests.rs`, `public_const_rebuild_tests.rs` and `slot_layout_tests.rs`. Also `tests/cases/manifest.toml` and the new, renamed and removed `typed_slot_*`, `typed_open_wrapper_*` and `config_typed_helper_*` cases. Documents inspected: `docs/docs/progress/@entry.moth`, `docs/roadmap/roadmap.md`, `docs/compiler-design-overview.md`, `index.md` and `docs/bug-reports.md`.

## Authorities read

Audit guide, the Performance kind checklist and audit README. Syntax plan Phase 8 (8.1 to 8.4 and Exit). Unified bracket construction B25 gates A to D and section 6 evaluation order. Template and constant references, compiler overview public semantic interfaces and evaluation order, style guide, cheatsheet, validation and benchmark routes.

## Existing findings and active plans checked

Phase 8 of the syntax plan, the bug queue, open findings and the coverage log. The bug-queue entries for captured open wrappers keeping no declaration sites and private captured wrapper interface changes are recorded Phase 8 limitations. The imported-insert entry remains the owner of the deferred imported text-insert routing. The generic body-local record-label entry was updated to record that publication no longer masks the over-capture. No open audit finding covers typed template publication.

## Findings

### AUD-0183-F01: Charge published template sites in the const execution budget

- State: `closed`
- Kind: `Performance`
- Disposition: Accepted as unmeasured structural accounting cleanup. Fixed and independently verified in correction round 1. The budget charge for a cloned template occurrence includes the boxed site record and its receiver slice.

#### Evidence

`ast/const_values/const_execution/budget.rs` adds `template_sites_allocation` (`959-962`) and adds it to both `StoredConstTemplate::Portable` and `StoredConstTemplate::Local` in `occurrence_payload_allocation` (`975-985`). The site record owns the declaration span, the owner and the boxed receiver slice, including each receiver's owner handle. The focused test `template_occurrence_allocation_charges_boxed_sites_and_receiver_slice` (`const_execution/tests/publication.rs:614`) asserts the exact byte difference between templates with and without sites.

#### Counter-explanation tested

Diagnostic-only data might be argued to belong outside the execution budget. Cloned occurrences retain the boxed sites and owner handles, so excluding them understates retained memory and lets a payload pass its charge.

#### Violated contract or cost

The const execution budget must charge retained payload storage. Uncharged sites understate template occurrence memory. No speed claim is made.

#### Root owner

`ast/const_values/const_execution/budget.rs`.

#### Suggested correction

Non-authorising. Charge the site record and its receiver slice beside the existing pattern and folded string charge.

#### Fix scope and preserved invariants

Allocation accounting only. Existing payload charges and capacity limits are unchanged.

#### Required validation

`template_occurrence_allocation_charges_boxed_sites_and_receiver_slice`.

#### Linked findings

None.

### AUD-0183-F02: Publish and charge an open initializer's ordered run once

- State: `closed`
- Kind: `Performance`
- Disposition: Accepted as unmeasured structural efficiency cleanup. Fixed and independently verified in correction round 1. Assembly records each published run identifier in authored order and `rebuild_local_pattern` reuses it, so each run is published and charged once.

#### Evidence

`ast/const_values/binding.rs` collects `published_runs` during `assemble_const_template_pattern` (`421-442` and `1060-1061`). `ast/templates/tir/public_const_rebuild.rs` carries the list through `LocalPattern` (`336-378`) and consumes it from an iterator while rebuilding pieces (`403-500`). The unit test `local_open_initializer_publishes_its_ordered_run_once` (`tir/tests/public_const_rebuild_tests.rs:1589`) failed as two publications against one before the correction and now asserts one published member and one matching constant.

#### Counter-explanation tested

Publishing twice might be argued harmless if equal values deduplicate in the store. The two runs are distinct constants, each charged separately, and the test observed two published values against one expected.

#### Violated contract or cost

Each authored ordered run should be published once and charged once. Duplicate publication doubles work and retained budget for every ordered run in an open initializer. No speed claim is made.

#### Root owner

`ast/const_values/binding.rs` template assembly and `ast/templates/tir/public_const_rebuild.rs` local rebuild.

#### Suggested correction

Non-authorising. Record the published run identifiers in authored order during assembly and reuse them when rebuilding the local pattern.

#### Fix scope and preserved invariants

Authored order, sharing within a graph and one publication per run are preserved.

#### Required validation

`local_open_initializer_publishes_its_ordered_run_once` and the lowering case.

#### Linked findings

None.

### AUD-0183-F03: Keep the const value row from growing with template patterns

- State: `closed`
- Kind: `Performance`
- Disposition: Found by the matched profile controls. Fixed and verified by the controls and focused tests. `StoredConstTemplate::Portable` and `ConstTemplateValue::{Local,Portable}` box their patterns, and the budget charges the boxed allocation exactly.

#### Evidence

`const-execution/multiple` checked 14% faster than base because it exhausted `const_memory_limit_mb` earlier (`multiple.moth:2:5` against base `2:12`). The budget charges `size_of::<ConstValue>()` per row (`budget.rs:900`). Unboxed patterns had grown `ConstValue` from 184 to 224 bytes. Boxing them brings it to 120 bytes, now pinned by a const assertion in `ast/const_values/store.rs` beside the existing call-frame assertion.

#### Counter-explanation tested

A faster run could have been a genuine speed-up. The diagnostic moved to an earlier expression with the same exhausted limit, so the work stopped sooner, not faster.

#### Violated contract or cost

Every stored constant paid 40 more bytes of row and budget. Programs near the const memory limit failed earlier.

#### Root owner

`ast/const_values/store.rs` template carriers.

#### Suggested correction

Non-authorising. Box large template payloads in rows and pin the row size.

#### Fix scope and preserved invariants

Exact budget accounting of the boxed pattern. Template behaviour is unchanged.

#### Required validation

Const value, const execution and publication tests, the templates tag and the matched controls.

#### Linked findings

AUD-0183-F01 charges the sites beside the pattern.

## Checked and clean

`ConstTemplatePattern::cloned_allocation_bytes` charges receivers, replay condition chains, piece bodies, folded provenance and conditional child wrappers (`folded_template.rs:240-260`). Site copies charge the boxed site record and receiver slice (`budget.rs:959-985`). Rebuild consumes published runs in authored order rather than republishing them (`public_const_rebuild.rs:403-500`). The generic pattern aliases one shape for local and public leaves, so publication does not clone a second template representation.

Matched release `timers` builds of `280831a28` and the candidate, nine interleaved `check` runs each, moved by -2.6% to +0.2% at the median on `template-stress`, `fold-stress`, `collection-stress`, `code-highlighter-stress`, `environment-stress`, `constant-chain-512`, `default-parameters-32` and `import-fanout`. Both `const-execution` workloads now complete within the 16 MiB limit instead of exhausting it, so their timings are not comparable. Base cannot publish typed wrappers. On the candidate, checking 64, 256 and 1,024 imported typed wrappers takes 13.7, 24.0 and 79.3 ms.

## Limitations

Read-only review of the candidate. QA lanes PubCorrectness, PubDiagTests and PubPerfStyle and the correction rounds were independently verified by VerifyP8Code/VerifyP8Tests, VerifyP8R2, VerifyP8R3, VerifyP8R4 and VerifyP8R5, with R5 judging the candidate ready. F01 and F02 are structural corrections without a measured speed claim. F03 was measured by the matched controls. Timings are local and single-host. Generic sidecar and captured content wrappers still carry no declaration sites, as recorded in `docs/bug-reports.md`. MON migration, the deferred publication of imported text inserts and unrelated runtime template lowering are excluded. No release qualification.
