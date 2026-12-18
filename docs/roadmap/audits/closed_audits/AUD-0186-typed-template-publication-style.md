# AUD-0186: Typed template publication style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.typed_template_publication` - Phase 8 changes from typed wrapper and insert publication through the generic `ConstTemplatePattern`, stored local and portable forms, consumer rebuild, donor diagnostic sites and replay conditions, config `delete_mixed` cleanup, tests and status documents. Excludes MON codec migration, the deferred publication of imported text inserts and unrelated runtime template lowering.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `280831a28..e3d0d73151`. Reviewed as an uncommitted candidate, then five correction rounds independently verified, ending with VerifyP8R5 judging the candidate ready. `just validate` passed on the audited tree (10,381 Rust tests and 4,363 project outcomes), as did formatting, Clippy, all 560 template outcomes, `just test-honesty-audit`, the documentation check and build and `git diff --check`. Serial debug checks, not release qualification.

## What was inspected

Every file in the Phase 8 candidate diff, grouped by owner: `folded_template.rs`, `folded_value.rs`, `project_globals.rs`, `compiler_frontend/mod.rs`, `ast/expressions/parse_expression_dispatch.rs`, `ast/const_values/{store,binding}.rs`, `const_execution/budget.rs`, `ast/templates/tir/{mod,public_const_rebuild,slot_layout,construction_output,node,store}.rs` with `tir/fold/reducer.rs`, import projection `values.rs`, `ast/module_ast/{environment/public_surface.rs,finalization/finalizer.rs,finalization/mod.rs,scope_context.rs,scope_context/builders.rs}`, `ast/templates/{create_template_node.rs,template_body_parser.rs,template_head_parser/head_expressions.rs,template_head_parser/head_parser.rs}`, `ast/field_access/parse_chain.rs`, `ast/file_value_resolution.rs`, `ast/generic_functions/materialisation/{nominal_blueprints.rs,preparation_freeze.rs}`, `compiler_messages/{diagnostics/families/templates.rs,diagnostics/reason_keys.rs,diagnostics/reasons.rs,render/templates.rs}`, `public_interface/{direct_projection.rs,model.rs}`, `single_source_compilation/config.rs`, build `project_config.rs`, `project_config/validation.rs` and `resource_unions.rs`, plus the deleted `finalization/public_const_templates.rs`. Tests inspected: the changed Rust tests under `const_values`, `templates/tir`, finalization, generic materialisation, headers, HIR, public interface and build system, including `entry_api_stability_tests.rs`, `template_receiver_span_tests.rs`, `public_const_rebuild_tests.rs` and `slot_layout_tests.rs`. Also `tests/cases/manifest.toml` and the new, renamed and removed `typed_slot_*`, `typed_open_wrapper_*` and `config_typed_helper_*` cases. Documents inspected: `docs/docs/progress/@entry.moth`, `docs/roadmap/roadmap.md`, `docs/compiler-design-overview.md`, `index.md` and `docs/bug-reports.md`.

## Authorities read

Audit guide, the Style kind checklist and audit README. Syntax plan Phase 8 (8.1 to 8.4 and Exit). Unified bracket construction B22 and B25 gates A to D. Template and constant references, compiler overview public semantic interfaces, style guide, cheatsheet and testing and validation routes.

## Existing findings and active plans checked

Phase 8 of the syntax plan, the bug queue, open findings and the coverage log. The bug-queue entries for captured open wrappers keeping no declaration sites and private captured wrapper interface changes are recorded Phase 8 limitations. The imported-insert entry remains the owner of the deferred imported text-insert routing. The generic body-local record-label entry was updated to record that publication no longer masks the over-capture. No open audit finding covers typed template publication.

## Findings

### AUD-0186-F01: Box the public const-template payload and fold harvest sites into the layout walk

- State: `closed`
- Kind: `Style`
- Disposition: Accepted. Fixed and independently verified in correction round 3. `PublicFoldedValue::ConstTemplate.template` is boxed and the harvest walk carries sites in `LayoutWalk.site_frames` instead of extra parameters.

#### Evidence

`folded_value.rs:203-204` stores `template: Box<PublicConstTemplate>` inside `PublicFoldedValue::ConstTemplate`. The public template now carries its output, receivers and pieces, so leaving it inline enlarged every `PublicFoldedValue` variant. `slot_layout.rs:1062-1070` gives `LayoutWalk` the `site_frames` field, and `record_harvested_named_key` (`1169-1205`) takes the key, structural output, node span and consumer flag rather than a long parameter list that repeated walk state. Test lints in touched files were fixed. Pre-existing test lints in `src/compiler_frontend/ast/templates/tir/tests/hir_handoff_tests.rs` and `src/compiler_frontend/headers/tests/parse_file_headers_declaration_tests.rs` are outside `just clippy`.

#### Counter-explanation tested

Boxing adds one indirection and a wide parameter list can be argued to be explicit. The const-template variant is the largest `PublicFoldedValue` payload and made every value in the enum pay its size. The removed harvest parameters repeated state already owned by `LayoutWalk`, including the active wrapper contracts and their sites.

#### Violated contract or cost

The style guide asks for explicit ownership and a compact common representation. The Clippy large-enum check flags the payload, and an eight-argument function hides the walk context it mutates.

#### Root owner

`folded_value.rs` public folded value and `ast/templates/tir/slot_layout.rs` layout walk.

#### Suggested correction

Non-authorising. Box the public template payload and keep the harvest site state in `LayoutWalk`.

#### Fix scope and preserved invariants

No behavioural change. Pattern contents, receiver order and diagnostic sites are preserved. Unrelated pre-existing test lints stay outside this change.

#### Required validation

Clippy on the touched crates and focused layout, rebuild, publication and config tests.

#### Linked findings

None.

## Checked and clean

`ConstTemplatePattern` uses named records for receivers, slots, defaults and pieces (`folded_template.rs:105-225`). `TemplateSites` stays beside the pattern outside its contract, so site lookup does not widen the semantic value (`folded_template.rs:123-155`). `public_const_rebuild.rs` separates schema installation in `complete_schema` (`806-835`), piece reconstruction in `pieces_root` and `piece` (`844-1010`) and child edges in `child_edge` (`564-600`). `LayoutWalk` groups visited wrappers, guard consumers and active site frames into one stage-local state (`slot_layout.rs:1062-1070`). Test lints in touched files are clean.

## Limitations

Read-only review of the candidate. QA lanes PubCorrectness, PubDiagTests and PubPerfStyle and the correction rounds were independently verified by VerifyP8Code/VerifyP8Tests, VerifyP8R2, VerifyP8R3, VerifyP8R4 and VerifyP8R5, with R5 judging the candidate ready. Generic sidecar and captured content wrappers still carry no declaration sites, as recorded in `docs/bug-reports.md`. MON migration, the deferred publication of imported text inserts and unrelated runtime template lowering are excluded. No release qualification.
