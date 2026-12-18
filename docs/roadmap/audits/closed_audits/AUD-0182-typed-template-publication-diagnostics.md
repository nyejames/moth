# AUD-0182: Typed template publication diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.typed_template_publication` - Phase 8 changes from typed wrapper and insert publication through the generic `ConstTemplatePattern`, stored local and portable forms, consumer rebuild, donor diagnostic sites and replay conditions, config `delete_mixed` cleanup, tests and status documents. Excludes MON codec migration, the deferred publication of imported text inserts and unrelated runtime template lowering.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `280831a28..e3d0d73151`. Reviewed as an uncommitted candidate, then five correction rounds independently verified, ending with VerifyP8R5 judging the candidate ready. `just validate` passed on the audited tree (10,381 Rust tests and 4,363 project outcomes), as did formatting, Clippy, all 560 template outcomes, `just test-honesty-audit`, the documentation check and build and `git diff --check`. Serial debug checks, not release qualification.

## What was inspected

Every file in the Phase 8 candidate diff, grouped by owner: `folded_template.rs`, `folded_value.rs`, `project_globals.rs`, `compiler_frontend/mod.rs`, `ast/expressions/parse_expression_dispatch.rs`, `ast/const_values/{store,binding}.rs`, `const_execution/budget.rs`, `ast/templates/tir/{mod,public_const_rebuild,slot_layout,construction_output,node,store}.rs` with `tir/fold/reducer.rs`, import projection `values.rs`, `ast/module_ast/{environment/public_surface.rs,finalization/finalizer.rs,finalization/mod.rs,scope_context.rs,scope_context/builders.rs}`, `ast/templates/{create_template_node.rs,template_body_parser.rs,template_head_parser/head_expressions.rs,template_head_parser/head_parser.rs}`, `ast/field_access/parse_chain.rs`, `ast/file_value_resolution.rs`, `ast/generic_functions/materialisation/{nominal_blueprints.rs,preparation_freeze.rs}`, `compiler_messages/{diagnostics/families/templates.rs,diagnostics/reason_keys.rs,diagnostics/reasons.rs,render/templates.rs}`, `public_interface/{direct_projection.rs,model.rs}`, `single_source_compilation/config.rs`, build `project_config.rs`, `project_config/validation.rs` and `resource_unions.rs`, plus the deleted `finalization/public_const_templates.rs`. Tests inspected: the changed Rust tests under `const_values`, `templates/tir`, finalization, generic materialisation, headers, HIR, public interface and build system, including `entry_api_stability_tests.rs`, `template_receiver_span_tests.rs`, `public_const_rebuild_tests.rs` and `slot_layout_tests.rs`. Also `tests/cases/manifest.toml` and the new, renamed and removed `typed_slot_*`, `typed_open_wrapper_*` and `config_typed_helper_*` cases. Documents inspected: `docs/docs/progress/@entry.moth`, `docs/roadmap/roadmap.md`, `docs/compiler-design-overview.md`, `index.md` and `docs/bug-reports.md`.

## Authorities read

Audit guide, the Diagnostics kind checklist and audit README. Syntax plan Phase 8 (8.1 to 8.4 and Exit). Unified bracket construction B22 and B25 gates A to D. The typed slot publication contract `language.templates.typed_slot_publication`, template and constant references, compiler overview diagnostic provenance and public semantic interfaces, compiler data layout diagnostic provenance, style guide, cheatsheet and testing and validation routes.

## Existing findings and active plans checked

Phase 8 of the syntax plan, the bug queue, open findings and the coverage log. The bug-queue entries for captured open wrappers keeping no declaration sites and private captured wrapper interface changes are recorded Phase 8 limitations. The imported-insert entry remains the owner of the deferred imported text-insert routing. The generic body-local record-label entry was updated to record that publication no longer masks the over-capture. No open audit finding covers typed template publication.

## Findings

### AUD-0182-F01: Label an imported decorator named-slot conflict at the donor slot

- State: `closed`
- Kind: `Diagnostics`
- Disposition: Accepted. Fixed and independently verified in correction round 1. The named-slot harvest uses the wrapper's completed receiver site and the conflict applies `SiteLabel` to the primary and label positions, matching the local twin where the donor slot is primary and the local occurrence is the label.

#### Evidence

`ast/templates/tir/slot_layout.rs` harvests named slots through `collect_harvested_wrapper` and `merge_completed_named_receivers` (`1558-1640`) and resolves sites through `record_harvested_named_key` (`1169-1205`) and `LayoutWalk::named_site` (`1139-1165`). `SiteLabel` (`slot_layout.rs:207-260`) applies donor ownership to primary and secondary labels. Unit test `harvested_named_slots_keep_the_wrapper_receiver_site` (`tir/tests/slot_layout_tests.rs:982`) and case `tests/cases/typed_slot_imported_conflict` assert the donor decorator slot as primary at `input/lib/@mod.moth:2` and the local occurrence as the secondary label at `input/@entry.moth:2`. Before the correction the imported decorator conflict labelled the consumer.

#### Counter-explanation tested

A consumer-side label could be argued sufficient because the application is where the two receiving types meet. That fails the local twin, which labels the donor slot primary and the local occurrence secondary, and Phase 8 requires imported diagnostics to match local provenance.

#### Violated contract or cost

A diagnostic must keep the conflict context and donor provenance the compiler owns. B22 requires one canonical slot contract through imports and aliases, and the compiler overview diagnostic provenance paragraph states that imported wrappers label donor sites as local wrappers do.

#### Root owner

`ast/templates/tir/slot_layout.rs` named-slot harvest and `SiteLabel`.

#### Suggested correction

Non-authorising. Resolve the harvested named slot through the wrapper's completed receiver site and apply `SiteLabel` to the primary and label positions.

#### Fix scope and preserved invariants

Local and imported twins keep the same conflict identity, multiplicity and site roles.

#### Required validation

`harvested_named_slots_keep_the_wrapper_receiver_site` and `typed_slot_imported_conflict`.

#### Linked findings

None.

### AUD-0182-F02: Keep donor slot labels through a republished text alias

- State: `closed`
- Kind: `Diagnostics`
- Disposition: Accepted. Fixed and independently verified in correction round 1. Sites are derived during `assemble_const_template_pattern` from the same schema view as the receivers, and the separate schema walk is gone.

#### Evidence

`ast/const_values/binding.rs::assemble_const_template_pattern` (`764-850`) now derives the pattern and its sites from one schema. Receiver records come from `schema.ordered_receivers`, and `TemplateSites` is built from the same receiver sites (`binding.rs:800-817`). `folded_value.rs::public_template_sites` (`748-790`) publishes those sites under package ownership, and import projection restores them (`ast/module_ast/environment/builder/import_projection/values.rs:205-235`). Case `tests/cases/typed_slot_imported_argument_mismatch` exercises a three-module alias chain. `tests/cases/typed_slot_imported_rejections` applies a facade alias whose slot line is 3 and whose declaration line is 2.

#### Counter-explanation tested

A republished text alias might be argued to have no open contract left to label. The alias still names an exported typed wrapper, and its rejection must point at the donor slot and declaration rather than the consumer.

#### Violated contract or cost

Public interface diagnostic provenance keeps declaration and slot sites for each exported template. A republished alias must not lose the donor owner.

#### Root owner

`ast/const_values/binding.rs` template assembly and `folded_template.rs` site records.

#### Suggested correction

Non-authorising. Derive sites during pattern assembly from the same schema that supplies receivers, with no second walk.

#### Fix scope and preserved invariants

One source of truth for pattern and sites. Receiver order, site order and owner domains are unchanged.

#### Required validation

`typed_slot_imported_argument_mismatch` and `typed_slot_imported_rejections`.

#### Linked findings

See AUD-0182-F03, AUD-0182-F04 and AUD-0182-F05 for the nested and composed donor site paths.

### AUD-0182-F03: Carry the donor site through inherited guard children

- State: `closed`
- Kind: `Diagnostics`
- Disposition: Accepted. Fixed and independently verified in correction round 2. The harvest walk carries the active wrapper contract and its declaration site in `LayoutWalk.site_frames`, so named slots inside an inherited guard child keep the wrapper receiver site.

#### Evidence

`slot_layout.rs` keeps active wrapper contracts in `SiteFrame` entries (`1062-1070`) and pushes and pops them around wrapper harvest (`1536-1549`). `record_harvested_named_key` resolves a named occurrence through `named_site` (`1139-1165`). Unit test `harvested_named_slots_inside_an_inherited_guard_child_keep_the_wrapper_receiver_site` (`tir/tests/slot_layout_tests.rs:1178`) asserts the donor receiver site survives a guard child.

#### Counter-explanation tested

A guard child rebuilt from the inherited contract might be argued to have only the consumer reference span. That would label the rebuilt copy instead of the donor slot and break local and imported parity for a nested contract child.

#### Violated contract or cost

Diagnostics preserve donor provenance through nested guard bodies and inherited wrapper contracts.

#### Root owner

`ast/templates/tir/slot_layout.rs` harvest walk and `SiteFrame`.

#### Suggested correction

Non-authorising. Keep the active wrapper contract and declaration site available while harvesting inherited guard children and resolve named sites through them.

#### Fix scope and preserved invariants

Guard ancestry, value-consumer flags and conflict detection are unchanged.

#### Required validation

`harvested_named_slots_inside_an_inherited_guard_child_keep_the_wrapper_receiver_site`.

#### Linked findings

See AUD-0182-F01 and AUD-0182-F05.

### AUD-0182-F04: Keep each receiver's own donor owner when wrappers compose across packages

- State: `closed`
- Kind: `Diagnostics`
- Disposition: Accepted. Fixed and independently verified in correction round 2. `TemplateReceiverSite<O>` is carried per receiver through assembly, export, import, rebuild and budget accounting, with one handle per package per constant.

#### Evidence

`folded_template.rs` defines `TemplateSites<O>` and `TemplateReceiverSite<O>` (`128-155`). `binding.rs` records a site per receiver and notes that a local declaration composed with an imported decorator still labels the imported slot (`800-817`). `folded_value.rs::public_template_sites` (`748-790`) maps each receiver to its package identity. `import_projection/values.rs` (`205-235`) interns one `ImportedSiteOwners` handle per package for the constant. Rebuild registers each receiver owner in `TemplateSiteOwners` and restores its site (`public_const_rebuild.rs:798-835`). Unit test `rebuilt_receiver_sites_keep_their_own_donor_owner` (`tir/tests/public_const_rebuild_tests.rs:454`) and case `tests/cases/typed_slot_composed_donor_label` assert the imported slot at `input/facade/provider/@mod.moth:3`. Before the correction the composed case had no source position.

#### Counter-explanation tested

One owner per template might be argued sufficient because the declaration and its slots usually share a package. A local declaration can compose an imported decorator, so each receiver needs its own donor package. A single owner loses that receiver's provenance.

#### Violated contract or cost

Package attribution and donor labels must survive composition. B22 requires one canonical slot contract with package provenance and complete conflict context.

#### Root owner

`folded_template.rs` site records, `binding.rs` assembly, `folded_value.rs` publication and `import_projection/values.rs` import.

#### Suggested correction

Non-authorising. Carry a site and owner per receiver and resolve owner handles per package for the imported constant.

#### Fix scope and preserved invariants

Receiver order matches the pattern. Owner handles are deduplicated per package per constant. Diagnostic spans and label roles are unchanged.

#### Required validation

`rebuilt_receiver_sites_keep_their_own_donor_owner` and `typed_slot_composed_donor_label`.

#### Linked findings

See AUD-0182-F02 and AUD-0182-F05.

### AUD-0182-F05: Preserve donor sites through nested imported decorators

- State: `closed`
- Kind: `Diagnostics`
- Disposition: Accepted. Fixed and independently verified in correction round 3. `LayoutWalk::named_site` falls back from a site-less nested wrapper to the nearest enclosing published receiver or declaration site, with no second publication format.

#### Evidence

`slot_layout.rs:1062-1070` keeps each active wrapper's completed contract and declaration site. `LayoutWalk::named_site` (`1139-1165`) prefers the nearest receiver site with source information, then that wrapper's declaration site, then the occurrence fallback. Rebuild installs `TemplateIr::declaration_site` (`public_const_rebuild.rs:788-792` and `tir/node.rs:80`). Cases `tests/cases/typed_slot_nested_decorator_primary` and `tests/cases/typed_slot_nested_decorator_label` cover both report orders, and unit tests `nested_rebuilt_wrapper_inherits_the_enclosing_receiver_site` and `published_nested_decorator_keeps_donor_site_through_export_import_and_rebuild` (`slot_layout_tests.rs:1358` and `public_const_rebuild_tests.rs:1656`) assert propagation.

#### Counter-explanation tested

Publishing a second site table for nested wrappers might look more complete. That would create two publication formats for one contract. The active site frames supply the nearest donor site through the existing pattern sites. Labelling the rebuilt consumer reference is rejected because the nested decorator is still imported and its donor slot is the author's site.

#### Violated contract or cost

A diagnostic must label the donor slot and declaration through nested imported decorators. B22 forbids an independently authoritative second schema or site owner.

#### Root owner

`ast/templates/tir/slot_layout.rs` layout walk and rebuild declaration site installation.

#### Suggested correction

Non-authorising. Propagate the enclosing published receiver or declaration site through the active site frames during harvest.

#### Fix scope and preserved invariants

One publication format. Site order, conflict order and receiver order are unchanged.

#### Required validation

`typed_slot_nested_decorator_primary`, `typed_slot_nested_decorator_label`, `nested_rebuilt_wrapper_inherits_the_enclosing_receiver_site` and `published_nested_decorator_keeps_donor_site_through_export_import_and_rebuild`.

#### Linked findings

See AUD-0182-F01, AUD-0182-F03 and AUD-0182-F04.

## Checked and clean

Site records travel beside the pattern, outside the semantic contract, and the interface fingerprint helper clears them (`entry_api_stability_tests.rs:45`). Local and public sites keep receiver order and package ownership, with a site count mismatch treated as an infrastructure failure on import (`import_projection/values.rs:215-235` and `735-742`). `SiteLabel::apply` and `SiteLabel::apply_primary` preserve donor ownership for primary and related labels (`slot_layout.rs:228-260`). Package wrappers resolve their package-relative source path (`typed_slot_package_donor_label`). The removed nonportable refusal diagnostic is gone, and the imported text-insert refusal now names the collection-type remedy.

## Limitations

Read-only review of the candidate. QA lanes PubCorrectness, PubDiagTests and PubPerfStyle and the correction rounds were independently verified by VerifyP8Code/VerifyP8Tests, VerifyP8R2, VerifyP8R3, VerifyP8R4 and VerifyP8R5, with R5 judging the candidate ready. Generic sidecar and captured content wrappers still carry no declaration sites, as recorded in `docs/bug-reports.md`. MON migration, the deferred publication of imported text inserts and unrelated runtime template lowering are excluded. No release qualification.
