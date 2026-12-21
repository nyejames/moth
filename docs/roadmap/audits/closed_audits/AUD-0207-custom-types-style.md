# AUD-0207: Custom Types — Style

- State: `closed`
- Kind: `Style`
- Area: `frontend.custom_types` - Retained traits and nominal declarations, common and payload members, construction and defaults, constant and public transport, pattern resolution and execution, guards, capture access, receiver replacement, equality, graph copy and affected consumers. Excludes the Phase 11 MON codec and later corpus reconciliation.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `3ac3178138` against `33a4b41bd5`. `just validate` passed (10,321 Rust, 4,445 project outcomes and docs), as did `just clippy-features`, `just boracle` and `just test-honesty-audit` (338 advisory, no hard or integrity findings). The final JS fixture-only correction passed all six choice tests.

## What was inspected

Frontend paths relative to `src/compiler_frontend/`: `headers/trait_headers.rs`, `declaration_syntax/{mod,custom_type,signature_members}.rs`, `datatypes/{mod,definitions,environment}.rs`, `ast/module_ast/environment/{type_resolution,builder/import_projection/{nominal,values}}.rs`, `ast/expressions/{constructor_views,custom_type_constructor}.rs`, `ast/field_access/{field_member,retained_postfix}.rs`, `ast/statements/{if_headers,match_headers,match_patterns/{mod,types,choice}}.rs`, `ast/const_values/const_execution/{matching,execute}.rs`, `hir/hir_expression/{types,templates/pattern_capture}.rs`, `hir/hir_statement/{declarations,control_flow,match_captures}.rs`, `analysis/borrow_checker/problem/builder.rs`, `public_interface/{mod,model,direct_projection,interface_closure,interface_validation}.rs`. Selected migration fixtures: `custom_type_pattern_hosts`, `custom_type_guard_access`, `custom_type_capture_access_rejected/temporary`, `choice_payload_match_qualified_capture_success`, `choice_imported_alias_payload_capture_success`. Frontend paths are relative to `src/compiler_frontend/` unless otherwise qualified.

## Authorities read

Root rules, audit guide, Style checklist, report schema, style and routed language and compiler authorities. 

## Existing findings and active plans checked

Compared the audit log, open findings and bug queue with the syntax Phase 10 and Custom Types plans. MON codecs remain a Phase 11 handoff; Phase 13 owns wider corpus reconciliation.

## Findings

### AUD-0207-F01: Separate mutable subject classification

- State: `closed`
- Kind: `Style`
- Evidence and cost: `match_headers.rs:263–280` mixes suspension with two copies of the built operand test.
- Counter-explanation tested: Pending bindings and retained chains need distinct handling, not repeated built tests.
- Root owner, correction and preserved scope: Name subject mutability once while retaining the existing field access classifier and fresh-only check.
- Required validation: Exercise temporary, retained, option and mutable capture projects.

### AUD-0207-F02: Name capture registration modes

- State: `closed`
- Kind: `Style`
- Evidence and cost: `match_captures.rs:18–30` and statement/template callers use positional booleans for access authority.
- Counter-explanation tested: False does not mean mutable: the body honors the authored request.
- Root owner, correction and preserved scope: Name guard and body modes and decide access once for option and nominal captures.
- Required validation: Exercise readonly and overlap rejection, successful mutation and template hosts.

## Triage

Accepted after comparing the cited producer with its consumer. Limit implementation to the named owners and their direct contracts. Verify independently before closure.

## Checked and clean

Retained declarationsand trait shells separate authored diagnostics from missing token metadata. Canonical `CustomTypeDefinition` owns common fields and variants. Field projection checks common membership before inspecting folded payloads. Pattern selectors are explicitly consumed by HIR place lowering and const storage, with distinct guard witnesses and production borrow selection handling. Public custom closure includes all payloads/defaults; import reconstruction orders shell registration, member completion and default materialisation.

## Limitations

Selected owner handoffs, not unrelated helper families or backend internals. AUD-0057-F06 already tracks nominal HIR forwarding helpers.

## Resolution and verification

Mutable-place classification has one owner. Capture registration names the guard and body authority explicitly.

VerifyGuard confirmed retained and built subjects, distinct guard and body scopes and the absence of the earlier boolean mode. FinalCTUse checked the HIR visibility correction. Supplemental inspection completed the changed handoffs, not unrelated corpus or future codec work. Accepted findings were fixed and independently verified at `d1febb4dd6`. See the [completed audits log](../../completed_audits_log.md) for execution evidence.
