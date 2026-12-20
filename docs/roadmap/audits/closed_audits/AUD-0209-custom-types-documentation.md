# AUD-0209: Custom Types — Documentation

- State: `closed`
- Kind: `Documentation`
- Area: `frontend.custom_types` - Retained traits and nominal declarations, common and payload members, construction and defaults, constant and public transport, pattern resolution and execution, guards, capture access, receiver replacement, equality, graph copy and affected consumers. Excludes the Phase 11 MON codec and later corpus reconciliation.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `3ac3178138` against `33a4b41bd5`. `just validate` passed (10,321 Rust, 4,445 project outcomes and docs), as did `just clippy-features`, `just boracle` and `just test-honesty-audit` (338 advisory, no hard or integrity findings). The final JS fixture-only correction passed all six choice tests.

## What was inspected

Root AGENTS, code-review guidance, audit guide/checklist/schema, style and routed testing/validation guidance, cheatsheet, language overview, compiler invariants/type identity/public interfaces/Stage 4 Custom Types, both active plans, roadmap, audit log, open findings, bug queue and closed AUD-0202. Reviewed Progress, index, Custom Types entry and focused declaration/construction/anonymous/variant/pattern/equality/mutable-receiver references, selected Basic pages, constants, aliases and traits. Additional implementation context: `headers/{top_level_classifier,trait_headers}.rs`, `declaration_syntax/custom_type.rs`, `datatypes/environment.rs`, `ast/module_ast/environment/{type_resolution,builder/import_projection/nominal}.rs`, `public_interface/{type_projection,interface_closure}.rs`, `ast/const_values/const_execution/matching.rs`, `ast/templates/template_folding.rs`, `hir/hir_statement/control_flow.rs`, `hir/hir_expression/templates/pattern_capture.rs` and the named fixtures and expectations. Frontend paths are relative to `src/compiler_frontend/` unless otherwise qualified.

## Authorities read

Root rules, audit guide, Documentation checklist, report schema, style and routed language and compiler authorities. 

## Existing findings and active plans checked

Compared the audit log, open findings and bug queue with the syntax Phase 10 and Custom Types plans. MON codecs remain a Phase 11 handoff; Phase 13 owns wider corpus reconciliation.

## Findings

### AUD-0209-F01: Limit distinct anonymous identities to unreceived sites

- State: `closed`
- Kind: `Documentation`
- Evidence and cost: Progress:297–301 says all constant sites have separate identities. `parse_expression_dispatch.rs:1694–1724` resolves an established receiver first.
- Counter-explanation tested: `custom_type_generic_members` supplies that identity inside a constant.
- Root owner, correction and preserved scope: Qualify the status without changing materialisation.
- Required validation: Check generic members, distinct-site incompatibility and rendered Progress.

### AUD-0209-F02: Separate source constructors from future integration

- State: `closed`
- Kind: `Documentation`
- Evidence and cost: Progress:825 and testing.mtf:138 call contextual variants undelivered.
- Counter-explanation tested: `custom_type_payload_field_defaults` and positive MON parity tests already use them.
- Root owner, correction and preserved scope: Update both source descriptions while keeping Unicode and native integration deferrals.
- Required validation: Check received variants and missing-receiver rejection; inspect rendered pages.

### AUD-0209-F03: Include common capture renames

- State: `closed`
- Kind: `Documentation`
- Evidence and cost: Progress:910 limits `as` to payloads.
- Counter-explanation tested: `custom_type_state_machine` binds common retries, and `custom_type_backend_layout` updates a common alias.
- Root owner, correction and preserved scope: Include common fields without widening other positions.
- Required validation: Run both projects and inspect Progress.

## Triage

Accepted after comparing the cited producer with its consumer. Limit implementation to the named owners and their direct contracts. Verify independently before closure.

## Checked and clean

The updated index routes to consolidated declaration, constructor, member/default, generic retention, capture and template owners. The trait classifier and parser agree with `NAME = { ... }`, comma-separated requirements, marker bodies and retained `must` relations. The inspected runtime HIR, const matching and template folding paths consume common/payload selectors consistently. Public type projection, closure traversal and imported nominal reconstruction preserve field, variant, default and origin boundaries. Selected fixtures substantiate whole-value graph independence, receiver replacement, predicate-host output and the HTML-Wasm refusal. Nested patterns, recursion, callbacks, reusable generic syntax and broader target delivery remain distinct deferrals.

## Limitations

Selected examples and owning pages; no generated pages, broader migration or MON internals.

## Resolution and verification

Progress and style guidance distinguish received literals, source contextual variants and common capture renames from MON and Unicode deferrals.

VerifyCases and FinalCTUse checked receiver precedence and renamed fields, including the same-named imported qualifier counterexample. Generated Progress and style guide pages state the corrected contracts. Supplemental inspection completed the changed handoffs, not unrelated corpus or future codec work. Accepted findings were fixed and independently verified at `d1febb4dd6`. See the [completed audits log](../../completed_audits_log.md) for execution evidence.
