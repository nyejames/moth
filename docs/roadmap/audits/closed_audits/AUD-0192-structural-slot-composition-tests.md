# AUD-0192: Structural slot composition tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.structural_slot_composition` - Phase 8B slot keyword grammar, slot loop V1 enforcement and the removal of child decoration across parsing, TIR, runtime plans, handoff, HIR and publication, with migrated packages, docs, editors and corpus.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `951aaebf9`. `just validate` passed with 8,947 library tests, 4,389/4,389 integration cases and a clean docs check. `just test-honesty-audit` passed. Clippy reports only two pre-existing lints in header tests. VS Code tokenization tests fail on the pinned VS Code version in this environment.

## What was inspected

Tests boundary of `git diff 9dcc0cff7 951aaebf9`. The file sets below are relative to that diff. I compared the input edits after substituting the three mechanical keyword replacements, reviewed changed assertions and separated removed decoration contracts from surviving behaviours. I checked each of the 258 current changed case roots against `tests/cases/manifest.toml`, its `expect.toml` and the existing `target/test-reports/integration_suite_inventory.json` for ID, path, tags, contract, role and selected backend blocks. They agree: 134 HTML successes, 124 HTML failures, 48 HTML-Wasm successes and 56 HTML-Wasm failures. None uses acceptance-only, ignored warnings or contains-mode diagnostic matching. The inventory records `9dcc0cff7`, not the candidate commit, so I used the matching rows for selection context, not as independent candidate validation. Also inspected `target/test-reports/test_honesty_inventory.json` and the runner's `src/compiler_tests/integration_test_runner/assertions/diagnostics.rs`.

- Changed Rust tests under `crates/moth-lexical/src/tests/`, `crates/moth-mon/src/tests/` and `src/compiler_frontend/` (tokenizer, headers, utilities, style directives, diagnostic codec, AST templates and HIR). Focus: `ast/templates/tests/create_template_node/{control_flow_tests,parser_tir_malformed_tests,parser_tir_tests,template_head_tests,wrapper_tests}.rs`, `tests/ordered_construction/{declarations,replay,diagnostics,capacity,selection}.rs`, `tir/tests/{expression_traversal,slot_composition,subtree_copy,preparation,public_const_rebuild,hir_handoff,slot_layout,store}_tests.rs` and `template_slots/runtime_plan/tests/sites_tests.rs`. Checked removed test functions against the deleted child, inherited-context and decoration paths. Reviewed the changed assertion and fixture surfaces in `src/compiler_tests/`, `src/build_system/tests/`, `src/projects/html_project/moth_template/tests/` and `tests/builder_sdk.rs`, including `compile_project_frontend_tests/entry_api_stability_tests.rs` for comparison.
- Case families under `tests/cases/`: `slot_loop_*`, `typed_slot_*`, `template_slot_*`, `template_retired_*`, `template_presence_*`, `template_supplied_*`, `template_control_flow_*`, `template_runtime_*`, `template_loop_head_*`, `template_stored_*`, `template_settled_empty_reads`, `template_settlement_publication`, `template_if_option_absent_no_output`, receiverless and ordered constructions, removed `ordered_child_decorator_*` and `$fresh` controls. Checked the specific IDs and neighbours below against their input and actual expectations. Compared direct, local, imported, facade, package, projected and runtime routes. Other spelling-only changes were inspected as migrations, not as fresh audits of their underlying language features.
- Consumer context: `editors/tests/fixtures/formatter-policy.json`, Tree-sitter Moth and MTF `test/corpus/constructions.txt`, `editors/tree-sitter-moth/tests/{captures,markdown,scanner-parity}.test.cjs` and `editors/vscode/tests/{host/installed,tokenization.test}.cjs`. Checked expected syntax roles, formatter regions and scopes, not editor implementation quality.
- Production context, not a separate audit: `ast/templates/template_head_parser/control_flow_suffix.rs`, `ast/templates/tir/preparation.rs`, `compiler_messages/diagnostics/{reasons,reason_keys,families/templates}.rs` and `compiler_messages/render/templates.rs` under `src/compiler_frontend/`. Focused release CLI probes are recorded below.

## Authorities read

Root `AGENTS.md`, audit guide, audit-kind index and Tests checklist, audit report schema, full style and testing guides, validation routes, language overview and cheatsheet. Compiler and build openings and architectural invariants, Stage 4 Templates and TIR and the HIR handoff. `docs/docs/templates/{template-slots,slot-loops,template-control-flow}.mtf`, `docs/docs/template-directives/{slots,slot-loops}.mtf`, progress matrix template rows, unified bracket construction §§10–12, 19–22 and 25. Syntax plan working rules, exit and Phase 8B, `evidence/structural-slot-loops.md` including the 8A controls, 8B results and deferrals.

## Existing findings and active plans checked

Checked the roadmap, audit log, open findings, completed audits log, AUD-0171 and AUD-0185, the bug queue and Phase 8B's recorded corrections. No open Tests finding covers the issues below. The earlier fixes for publication twins, site ownership, selection and lowering do not assert the new operation payload or distinguish the migrated duplicate scenarios. The queued const-call and whitespace issues are not reported as test failures. Signed steps, character sources and runtime collection lowering on HTML-Wasm remain outside success coverage.

## Findings

### AUD-0192-F01: The V1 rejection case cannot distinguish an outer call from its nested field

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Assert the actual operation, primary token and loop label.
- Kind: `Tests`
- Severity: medium

#### Evidence

`slot_loop_operations_rejected` is the HTML boundary case in `language.templates.typed_slot_publication`. It expects exactly eight `MOTH-SYNTAX-0022` reports with `invalid_template_structure.slot_loop_unsupported_operation`, each at line 5 with a loop label at line 4 of its own entry. The primary assertions omit columns. Its three message fragments omit the action. The runner at `assertions/diagnostics.rs:61-87` requires those fragments in **any one** error.

`tir/preparation.rs:1013-1064` selects the outer operation and reports its span. The family codec preserves the operation, but `reason_keys.rs:570` maps all actions to the same key. `target/release/moth check tests/cases/slot_loop_operations_rejected/input` reported field at 5:14, call at 5:6, method at 5:27, arithmetic at 5:16, condition at 5:9, source at 5:11, step at 5:21 and the recovered expression at 5:10. For `probe_2`, a change that reports `product.price` instead of `format_price(product.price)` would still give one report on the same line, with the same reason and header. Even mapping all operations to `Other` would satisfy the fragments.

#### Counter-explanation tested

Exact multiplicity catches cascades and distinct paths prevent one module standing in for another. Neither identifies the operation. `slot_loop_local` proves that the ordinary-loop alternative works. Parser tests distinguish header errors, not these prepared expression facts. A selected test inspecting the typed action and marked subexpression for the nested call would disprove this gap. No such assertion was found.

#### Violated contract or cost

B12 and Phase 8B.2 require the diagnostic at the unsupported operation. The integration probes explicitly distinguish the outer call from a lone field. Testing standards require precise source assertions where that distinction matters.

#### Root owner

`tests/cases/slot_loop_operations_rejected/expect.toml` and the local TIR preparation tests for typed facts not exposed by the integration reason key.

#### Suggested correction

Pin the distinguishing columns in the existing fixture, especially the nested call versus the field. Use the existing local diagnostic view to check the operation categories in a compact table. Do not introduce runner-specific reason keys or duplicate the eight projects.

#### Fix scope and preserved invariants

Tests only. Retain the exact count, per-entry related sites, inactive and guard-hidden uses, ordinary-loop successes and actionable guidance.

#### Required validation

Run `moth tests --case slot_loop_operations_rejected --backend html` and `moth tests --case slot_loop_local --backend html`, plus `cargo test -p moth --lib <focused preparation test>` with a nonzero selection. Confirm an inner-field location or a generic action cannot satisfy the new assertions.

#### Linked findings

None.

### AUD-0192-F02: Both projected-wrapper primaries exercise the same constant construction

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Distinguish required constant wrappers from runtime style parameters.
- Kind: `Tests`
- Severity: low

#### Evidence

`template_stored_projected_wrapper` and `template_stored_projected_wrapper_constant` are separate primaries at `manifest.toml:21051-21062`. Both put a template in `theme.prefix`, alias the field, construct `#String` receivers and apply them to literal styles and bodies in the same `~[:]` fragment shape. The first also uses a record alias. A recursive fixture comparison shows identical configuration and asset content. Both backends assert the same site root, `./assets/icon.svg`, style forwarding, body placement and binary asset. The second changes the colour and text and omits the record alias.

#### Counter-explanation tested

The comments distinguish a runtime-capable receiver from constant inlining. Both specify the same compilation context and neither requires runtime data in the application. A runtime fragment alone does not distinguish them because both use one. An actual runtime input or a required completed application in only one case would refute equivalence.

#### Violated contract or cost

Testing standards require a distinct failure mechanism per scenario. The first case's direct and prefix-alias rows already catch each projection, URL and artefact regression asserted in the second. The two names imply phase coverage that their inputs do not establish.

#### Root owner

The two `tests/cases/template_stored_projected_wrapper*` inputs and their manifest contracts.

#### Suggested correction

Make the constant case require completion of the applications in constant bindings and the other pass genuinely runtime data through the projected wrapper. Alternatively consolidate under the superset if no separate phase distinction is intended.

#### Fix scope and preserved invariants

Preserve all three alias routes, exact output, root and asset paths and the binary assertion on HTML and HTML-Wasm. Do not introduce a runtime slot-loop requirement on Wasm.

#### Required validation

Run `moth tests --case template_stored_projected_wrapper` and `moth tests --case template_stored_projected_wrapper_constant` on both configured backends before consolidation or after differentiation. Reconcile any removed ID and verify the retained owner in `moth tests --audit`.

#### Linked findings

None.

### AUD-0192-F03: The runtime loop-aggregate primary contains no loop

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Assert once-only aggregate output and the zero-trip result.
- Kind: `Tests`
- Severity: low

#### Evidence

`manifest.toml:7928-7932` assigns `template_runtime_wrapper_slot_inside_loop_aggregate` sole primary ownership of `language.templates.runtime_wrapper_slot_inside_loop_aggregate`. Its migrated `input/@entry.moth` wraps a literal `hello` in a plain section with one `[from]`. Its HTML assertions count `class="agg-slot"` and `hello` separately and forbid a doubled opening. No loop, aggregate or zero-trip path exists. A compiler applying the receiver per iteration would not affect this case.

#### Counter-explanation tested

There is real protection elsewhere. `template_loop_head_source_replay` checks exact two-trip and zero-trip results on both targets. `template_runtime_loop_wrapper_regression` checks `<li>onetwo</li>` and excludes `<li></li>`. `template_loop_head_wraps_aggregate_once` checks one static shell and ordered children. Those cases do not make this primary exercise its advertised contract. The baseline case also lacked a loop, but 8B replaced its entire decoration mechanism with ordinary markup. A retained loop in the selected project or a distinct non-loop contract not covered by the surviving wrappers would change this assessment.

#### Violated contract or cost

The manifest is authoritative for focused selection. Selecting this primary gives false evidence for B12's aggregate rule. The remaining plain one-time slot substitution is already checked more strictly by `template_runtime_slot_wrapper_applied_once`, which requires the child between the tags exactly once.

#### Root owner

`tests/cases/manifest.toml` and `tests/cases/template_runtime_wrapper_slot_inside_loop_aggregate/`.

#### Suggested correction

Consolidate the obsolete primary into an actual runtime aggregate owner. Preserve its exact-once intent by requiring the complete wrapper around the combined items once and no wrapper for zero output. Avoid another similar loop fixture.

#### Fix scope and preserved invariants

Only fixture and contract ownership. Preserve static versus runtime selection, repeated head reads, empty activation and existing backend coverage.

#### Required validation

List the surviving contract with `moth tests --list --contract <retained contract>`. Run `moth tests --case template_loop_head_source_replay` and the retained aggregate case, checking exact output and both zero and multiple iterations. Check the manifest inventory after reconciliation.

#### Linked findings

None.

### AUD-0192-F04: Removing decorator operands left duplicate capture and delimiter probes

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Retire redundant fixtures after strengthening the surviving order and delimiter checks.
- Kind: `Tests`
- Severity: low

#### Evidence

In `template_loop_head_source_capture/input/@entry.moth:23-37`, removing `$before` made `decorated` identical to `snapshot`: same mutable text, imported receiver, head argument, range and mutation. The last line now calls both with `1` and expects `before|body|before` twice for identical work. `decorated(0)` still supplies a separate zero-trip control.

`template_children_unclosed_argument_rejected` changed from `page = [$before [:<span>` to `page = [:<span>`. Nothing remains in argument position. Its HTML expectation checks only `MOTH-SYNTAX-0022`. In the same `language.templates.unclosed_delimiter_rejected` family, `template_unclosed_body_rejected` already checks a binding with an unclosed ordinary body, including the precise reason, EOF, opener and repair. `template_unclosed_nested_child_rejected` checks the inner opener and `template_unclosed_const_template_rejected` covers same-line EOF. `target/release/moth check tests/cases/<id>/input/@entry.moth --terse` for those four cases reported the same missing-`]` error at the corresponding EOF.

#### Counter-explanation tested

The alias capture is distinct and must stay. So must the zero-trip direct capture. No context or profile distinguishes the two one-trip calls. Plain `<span>` is body text, not a formatter or remaining directive argument. Evidence of a separate scanner mode, receiver path or authored argument boundary would defeat the corresponding duplication claim.

#### Violated contract or cost

The migration removed the distinguishing operation but retained redundant work and an apparent argument regression test. The pruning rule calls for keeping distinct failure paths, not every former spelling.

#### Root owner

The two named migrated fixtures, plus the manifest entry for the obsolete delimiter boundary.

#### Suggested correction

Keep `snapshot(1)` and `snapshot(0)`, remove the identical helper and one duplicate expected segment, and leave `snapshot_alias(2)` intact. Retire the plain duplicate delimiter input against the stronger surviving owners or retarget it to a distinct supported argument boundary if one is missing.

#### Fix scope and preserved invariants

Preserve the complete ordered log for all other captures, exact error counts and existing EOF and opener assertions. Record the retired case ID and its replacement.

#### Required validation

Run `moth tests --case template_loop_head_source_capture --backend html`, `moth tests --contract language.templates.unclosed_delimiter_rejected` and the suite inventory after any manifest change. Verify selected IDs and the surviving zero-trip segment.

#### Linked findings

None.

## Checked and clean

- The shared lexical cases distinguish exact keyword identity from case-insensitive, underscore-normalised reservation and near misses. MON exercises reserved labels, qualifiers and variants. The two new reserved-name integration boundaries are primary-less advisories, not unowned policy: they check the real Moth diagnostic and location alongside lexical owner tests. Piped keys, out-of-head expressions and statements and six retired directives have specific reasons and token sites. The preceding formatter guard runs on both targets, and local tests distinguish reversed placement and comments.
- The loop parser tests separate missing collection types from piped keys, maps, fixed sources, fallbacks, steps and shared heads. Retained scans distinguish structural keys from dependencies in defaults and capacities. TIR copy tests check source and site overrides, dropped unrelated overrides and shared plan roots. Runtime site tests distinguish default retention from replacement. Ordered construction tests retain exact membership, execution counts, source-order failures and hidden consumers rather than requiring the deleted overlays.
- `slot_loop_publication`, `slot_loop_ordering` and `slot_loop_table` use independent literal expectations, not merely equality of potentially equally wrong twins. They distinguish zero elements, one empty string, grouping, splicing, nested indices, `asbSAB`, `sEES`, hidden consumers, skipped guard payloads, `cell|style|cell|style`, separate donor resource paths and real Core table, header, row and cell styles. The table checks implicit Markdown, exceptional markup and whitespace. `slot_loop_runtime_wasm_rejected` pairs exact HTML output with a single `unsupported_backend_feature.non_empty_collections` at 7:24 on HTML-Wasm.
- `typed_slot_nested_primary` and `typed_slot_nested_label` reverse donor and local primary/related paths. `typed_slot_composed_donor_label` distinguishes the applying file from the facade. `template_runtime_child_plan_foreign_slot_rejected` and `template_runtime_child_plan_outer_slot_success` pair a rejected foreign key with legal outer and inner keys. The build fingerprint control compares exact folded output, a moved declaration and an edited body. The editor changes assert syntax roles and ranges rather than using syntax text as compiler behaviour evidence.

## Limitations

Complete for the changed Tests boundary, not a review of all surrounding language features, tools or runner internals. Baseline gates above were supplied, not rerun. I used the existing release CLI for `tests --list --contract language.templates.typed_slot_publication`, exact `tests --list --case` selection for both projected-wrapper primaries and the aggregate primary, and the focused `check` probes described above. A separate temporary omitted-binding probe was referred for correctness triage, not counted as a Tests finding. No builds, suite executions, new inventory generation, feature matrix, platform runs, editor runs, benchmarks or full release qualification. No compiler, test or fixture changes.

## Resolution and verification

VerifyCasesExit ran 38 declaration and selection tests and checked the surviving project selectors. The implementation checks exercised 24 backend selections. VerifySlotGrammar and VerifySlotArgsR2 checked the operation sites, loop labels and lexical eligibility. ExitSlotIntegration verified active and discarded copies. Final integration: `c2e9ce55b8`. See the [completed audits log](../../completed_audits_log.md) for gate results and exclusions.
