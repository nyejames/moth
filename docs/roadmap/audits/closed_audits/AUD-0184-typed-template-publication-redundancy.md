# AUD-0184: Typed template publication redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.typed_template_publication` - Phase 8 changes from typed wrapper and insert publication through the generic `ConstTemplatePattern`, stored local and portable forms, consumer rebuild, donor diagnostic sites and replay conditions, config `delete_mixed` cleanup, tests and status documents. Excludes MON codec migration, the deferred publication of imported text inserts and unrelated runtime template lowering.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `280831a28..e3d0d73151`. Reviewed as an uncommitted candidate, then five correction rounds independently verified, ending with VerifyP8R5 judging the candidate ready. `just validate` passed on the audited tree (10,381 Rust tests and 4,363 project outcomes), as did formatting, Clippy, all 560 template outcomes, `just test-honesty-audit`, the documentation check and build and `git diff --check`. Serial debug checks, not release qualification.

## What was inspected

Every file in the Phase 8 candidate diff, grouped by owner: `folded_template.rs`, `folded_value.rs`, `project_globals.rs`, `compiler_frontend/mod.rs`, `ast/expressions/parse_expression_dispatch.rs`, `ast/const_values/{store,binding}.rs`, `const_execution/budget.rs`, `ast/templates/tir/{mod,public_const_rebuild,slot_layout,construction_output,node,store}.rs` with `tir/fold/reducer.rs`, import projection `values.rs`, `ast/module_ast/{environment/public_surface.rs,finalization/finalizer.rs,finalization/mod.rs,scope_context.rs,scope_context/builders.rs}`, `ast/templates/{create_template_node.rs,template_body_parser.rs,template_head_parser/head_expressions.rs,template_head_parser/head_parser.rs}`, `ast/field_access/parse_chain.rs`, `ast/file_value_resolution.rs`, `ast/generic_functions/materialisation/{nominal_blueprints.rs,preparation_freeze.rs}`, `compiler_messages/{diagnostics/families/templates.rs,diagnostics/reason_keys.rs,diagnostics/reasons.rs,render/templates.rs}`, `public_interface/{direct_projection.rs,model.rs}`, `single_source_compilation/config.rs`, build `project_config.rs`, `project_config/validation.rs` and `resource_unions.rs`, plus the deleted `finalization/public_const_templates.rs`. Tests inspected: the changed Rust tests under `const_values`, `templates/tir`, finalization, generic materialisation, headers, HIR, public interface and build system, including `entry_api_stability_tests.rs`, `template_receiver_span_tests.rs`, `public_const_rebuild_tests.rs` and `slot_layout_tests.rs`. Also `tests/cases/manifest.toml` and the new, renamed and removed `typed_slot_*`, `typed_open_wrapper_*` and `config_typed_helper_*` cases. Documents inspected: `docs/docs/progress/@entry.moth`, `docs/roadmap/roadmap.md`, `docs/compiler-design-overview.md`, `index.md` and `docs/bug-reports.md`.

## Authorities read

Audit guide, the Redundancy kind checklist and audit README. Syntax plan Phase 8 (8.1 to 8.4 and Exit). Unified bracket construction B22 and B25 gates A to D. Template and constant references, build config design, compiler overview public semantic interfaces, style guide, cheatsheet and testing and validation routes.

## Existing findings and active plans checked

Phase 8 of the syntax plan, the bug queue, open findings and the coverage log. The bug-queue entries for captured open wrappers keeping no declaration sites and private captured wrapper interface changes are recorded Phase 8 limitations. The imported-insert entry remains the owner of the deferred imported text-insert routing. The generic body-local record-label entry was updated to record that publication no longer masks the over-capture. No open audit finding covers typed template publication.

## Findings

### AUD-0184-F01: Remove the mixed-config leftovers after the mixed lane deletion

- State: `closed`
- Kind: `Redundancy`
- Disposition: Accepted. Fixed and independently verified in correction round 1. The duplicate flag, second fixed-field check and diagnostic callback were removed.

#### Evidence

`src/build_system/project_config/validation.rs` now has one `ConfigApplyError::Diagnostics(Vec<DiagnosticDraft>)` variant (`62-65`), one fixed-field precheck before settings (`74-116`) and one schema-before-application path (`190-215`). `RejectedOutputRoots` is gone. `validate_declaration_record` (`892`) takes a mutable field vector rather than accepting a field callback and a rejection callback. `src/compiler_frontend/single_source_compilation/config.rs` drops `has_nonportable_settings` and `project_sections`. `FoldedConfigField` (`128-135`) carries a non-optional `value` and `type_identity`, with no `uses_config_input` flag. `src/build_system/project_config.rs` (`630-644`) no longer threads rejected output roots.

#### Counter-explanation tested

A mixed lane might be argued to preserve in-place diagnostics for settings that cannot supply a value. The user ruling `delete_mixed` removes that lane, and config projects completed text only. Any remaining flag, second precheck or callback would keep an abandoned policy path alive.

#### Violated contract or cost

One owner and one path for config validation. Duplicate flags and callbacks make it unclear which check decides a fixed-field rejection and which path applies a field.

#### Root owner

`src/compiler_frontend/single_source_compilation/config.rs` and `src/build_system/project_config/validation.rs`.

#### Suggested correction

Non-authorising. Delete the duplicate flag, the second fixed-field check and the diagnostic callback now that the mixed lane is gone.

#### Fix scope and preserved invariants

Ordinary config value diagnostics and the fixed-field precheck remain. Config still projects completed text and reports ordinary value diagnostics for typed template settings.

#### Required validation

`typed_template_config_settings_report_ordinary_value_diagnostics`, `config_projects_text_completed_through_a_typed_helper` and the renamed config typed-helper cases.

#### Linked findings

See AUD-0184-F02.

### AUD-0184-F02: Delete the default-template sidecar and nonportable refusal path

- State: `closed`
- Kind: `Redundancy`
- Disposition: Accepted. Fixed and independently verified. Every template is publishable, so the default-template sidecar and the refusal path it carried were deleted.

#### Evidence

`src/compiler_frontend/ast/module_ast/finalization/public_const_templates.rs` is deleted and its module declaration is removed from `finalization/mod.rs`. `finalization/finalizer.rs` no longer defines `DefaultConstTemplates` or threads `default_const_templates_by_path` through `prepare_emitted_constants` and the materialisation builder (`188`, `594`, `644-660` and `686-700`). `ast/generic_functions/materialisation/preparation_freeze.rs` no longer has `validate_capture_portability`, `nonportable_capture`, `stable_folded_value_at_default_path` or the sidecar map. `ast/module_ast/environment/public_surface.rs` no longer refuses exported local templates. `ast/const_values/store.rs` drops the `nonportable` verdict from `StoredTemplateVerdict` (`476-500`), and both `StoredConstTemplate` variants carry the one pattern (`380-402`). `compiler_messages/diagnostics/families/templates.rs` removes `NonPortableTypedWrapper`, `reason_keys.rs` and `reasons.rs` remove the reason and key, and `render/templates.rs` removes its message.

#### Counter-explanation tested

The sidecar could be argued to cache public template projection for generated materialisation. The constant store already holds the template pattern, and finalization read that bound content instead of projecting it again. The sidecar duplicated that owner and existed to skip nonportable templates, a restriction Phase 8 removed.

#### Violated contract or cost

One owner for public template projection. The sidecar and refusal gates created a second projection path and a dead diagnostic identity.

#### Root owner

Finalization, generic materialisation capture, public surface export and template diagnostics.

#### Suggested correction

Non-authorising. Delete the sidecar, its plumbing, the nonportable verdict, the refusal gates and the diagnostic reason and message.

#### Fix scope and preserved invariants

The imported text-insert refusal remains a distinct reason. Generated captures keep site absence as recorded in the bug queue. Published counts and fingerprint behaviour are unchanged.

#### Required validation

Focused finalization, capture, export and config tests, the typed slot cases and the compilation gate for removed diagnostic references.

#### Linked findings

See AUD-0184-F01.

## Checked and clean

Config validation has one fixed-field precheck and one schema-before-application path. `ConfigApplyError` carries no rejected output roots (`validation.rs:62-65`), and `FoldedConfigField` carries completed values only (`config.rs:128-135`). The generic pattern aliases one shape for local and public leaves (`folded_value.rs:326-329` and `folded_template.rs:12-56`), with no second public template mirror. `StoredTemplateVerdict` has no nonportable flag (`store.rs:476-500`). No caller of the deleted default-template sidecar remains.

## Limitations

Read-only review of the candidate. QA lanes PubCorrectness, PubDiagTests and PubPerfStyle and the correction rounds were independently verified by VerifyP8Code/VerifyP8Tests, VerifyP8R2, VerifyP8R3, VerifyP8R4 and VerifyP8R5, with R5 judging the candidate ready. Generic sidecar and captured content wrappers still carry no declaration sites, as recorded in `docs/bug-reports.md`. MON migration, the deferred publication of imported text inserts and unrelated runtime template lowering are excluded. No release qualification.
