# AUD-0217: Naming and regions — Diagnostics

- State: `closed`
- Kind: `Diagnostics`
- Area: `contract.naming_regions_entry` - Phase 12 classified naming and aliases, lexical inventory and Math, JS annotations, source-directive attachment, region refusals, runtime entry fragments and migrated callers.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `16b23cbd97` against `267b4f6d75`. `just validate` passed (10,359 Rust tests, 4,452 project checks, docs). 375 focused Rust checks and `target/debug/moth tests --case generic_fn_imported_generic_body_call_success --terse` passed. MON and lexical doc suites and 33 syntax parity tests passed.

## What was inspected

AUD-0217, Diagnostics, `contract.naming_regions_entry`, 267b4f6d75..16b23cbd97. Reviewed changed naming policy, declaration and capture parsers, dependency binding, shared lexical inventory, Core Math, JS annotation extraction and provider conversion, source-directive registry and attachment, header and statement dispatch, diagnostic schemas, reason keys, renderers and focused fixtures.

## Authorities read

Root rules, audit guide, Diagnostics checklist, recording schema and style guide. Phase 12, canonical naming, directive, constraint, declared-region and entry-fragment contracts, compiler/build ownership, JS annotation and MON lexical rules. Region activation and Phase 13 learning-page reconciliation excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0217-F01: Preserve the importing Moth site on JS naming failures

- State: `closed`
- Kind: `Diagnostics`

**Evidence:** `src/projects/html_project/external_js/js_import_provider.rs:494–511` constructs `MOTH-RULE-0021` and `MOTH-RULE-0039` and immediately continues, dropping `import_span`. Both naming schemas have empty label lists. The neighbouring external-module path retains `ExternalImportSite`. Build-system design, External JavaScript, explicitly requires the importing request as a related site.

**Priority:** P2. The user sees the offending provider name but loses the cross-file context explaining why that JS file was loaded.

**Witness:** Existing `html_js_provider_rejects_invalid_authored_names_before_import_binding` fixture: `@drawing.js as api` importing `/** @moth.sig badName {-> I32} */` with a valid exported JS function. The primary correctly identifies `badName`, rendering “Identifier 'badName' must use snake_case”, but no import label is possible. The reserved `_when` cases take the same early exit. The fixture checks only primary provenance. The general provider capture cannot restore the missing label because neither schema permits it.

**Remedy:** Permit and attach the existing `ExternalImportSite` label to these two naming families when the provider supplies a request span. Preserve stable codes, exact JS primaries, independent host spelling and ordinary local naming diagnostics. Extend the existing direct-selection and namespace fixture to assert the Moth related site's role, path and exact span for both reasons.

### AUD-0217-F02: Render correct placement guidance for `$region` and `$runtime`

- State: `closed`
- Kind: `Diagnostics`

**Evidence:** `src/compiler_frontend/style_directives/builtins.rs:128–137` registers both names as source modifiers. `ast/templates/template_head_parser/head_parser.rs:2243–2251` rejects source modifiers with `WrongContext`. `compiler_messages/render/mod.rs:605–644` has no corresponding cases for either new name in `WrongContext` or `DanglingModifier`. The former fallback says “Template directive 'runtime' can only appear in a template head, not in source code.” The latter directs users towards an eligible declaration or dependency clause. Neither is an eligible target for these modifiers.

**Priority:** P2. Both repairs contradict the accepted grammar and direct authors towards another rejection.

**Witness:** `parse_single_file_ast_diagnostic` on `value = [$runtime: body]` or `value = [$region: body]` reaches `MOTH-SYNTAX-0021`, `invalid_template_directive.wrong_context`, at the directive. `$runtime\n\n[3]` and the existing blank-line `$region scratch` fixture reach `invalid_template_directive.dangling_modifier` at the annotation. Neither reason receives separate corrective guidance. The newly specialised `WrongTarget` and operand messages do not cover these distinct reason branches.

**Remedy:** Specialise both rendering branches for the registered names. Explain that `$runtime` belongs before one direct unnamed entry fragment and `$region name` before an eligible standalone runtime scope or control, with no intervening blank line. Preserve the distinction between syntactic eligibility and deferred region execution. Extend existing head-placement and blank-line fixtures to assert reason, exact primary and truthful rendered guidance for both names.

## Checked and clean

Category-specific naming failures now use error severity and the correct convention vocabulary. Explicit aliases retain their authored spans. JS name diagnostics retain narrow provider-file primaries. Duplicate source modifiers retain both occurrences. Region operand, unsuitable-target and capability refusals remain distinct, including inactive const branches. Runtime fragment repairs no longer recommend the retired marker. **Result: findings.** Static review only, using supplied validation evidence; no commands compiled or executed fixtures. Excludes region activation, Phase 13 corpus reconciliation and unrelated diagnostic families.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `c40c09102e`. JS naming failures retain the Moth import site. Placement guidance distinguishes region statements and runtime entry fragments from declaration modifiers.

`cargo test -p moth --lib` with affected filters passed 1,375 tests. `just validate` passed 10,361 Rust and 4,452 project outcomes plus docs. `just test-honesty-audit` reported no open hard or integrity findings. `moth build docs --release` produced 95 files; the rendered progress row names `$runtime`.
