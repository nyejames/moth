# AUD-0205: Custom Types — Redundancy

- State: `closed`
- Kind: `Redundancy`
- Area: `frontend.custom_types` - Retained traits and nominal declarations, common and payload members, construction and defaults, constant and public transport, pattern resolution and execution, guards, capture access, receiver replacement, equality, graph copy and affected consumers. Excludes the Phase 11 MON codec and later corpus reconciliation.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `3ac3178138` against `33a4b41bd5`. `just validate` passed (10,321 Rust, 4,445 project outcomes and docs), as did `just clippy-features`, `just boracle` and `just test-honesty-audit` (338 advisory, no hard or integrity findings). The final JS fixture-only correction passed all six choice tests.

## What was inspected

Retained shells through consumer-local and generated reconstruction, expression and access handoffs listed below. Inspected `custom_type_{pattern_hosts,payload_field_defaults,generic_members,imported_generic_copy}` and selected JS/HIR fixtures. Frontend paths are relative to `src/compiler_frontend/` unless otherwise qualified.

## Authorities read

Root rules, audit guide, Redundancy checklist, report schema, style and routed language and compiler authorities. Also checked AUD-0055, AUD-0057, AUD-0058, AUD-0074 and AUD-0198. F01 and F03 share corrections with AUD-0204.

## Existing findings and active plans checked

Compared the audit log, open findings and bug queue with the syntax Phase 10 and Custom Types plans. MON codecs remain a Phase 11 handoff; Phase 13 owns wider corpus reconciliation.

## Findings

### AUD-0205-F01: Resolve common index and type together

- State: `closed`
- Kind: `Redundancy`
- Evidence and cost: `field_member.rs:493–509,654–665` repeats the same name search on non-folded access.
- Counter-explanation tested: Early exclusion of payloads is needed but both lookups read the same immutable view.
- Root owner, correction and preserved scope: Retain the type alongside the index from canonical or shell lookup; preserve projected facts.
- Required validation: Check pending, generic, folded and rejected payload reads.

### AUD-0205-F02: Use borrowed constructor slots

- State: `closed`
- Kind: `Redundancy`
- Evidence and cost: `custom_type_constructor.rs:128–142,246–254,330,441–449` merges allocated views then builds expectations.
- Counter-explanation tested: Deferred calls can need independent metadata; immediate ones need no merged snapshot.
- Root owner, correction and preserved scope: Borrow common and selected payload slices; keep owned facts only across required parser or retention boundaries. See AUD-0204-F02.
- Required validation: Check substituted defaults, named order and retained numeric inference.

### AUD-0205-F03: Reuse imported member identities

- State: `closed`
- Kind: `Redundancy`
- Evidence and cost: `import_projection/nominal.rs:589–649` repeats interning even for no-default fields in RelayParts.
- Counter-explanation tested: Shape completion must precede defaults, but it already supplied paths and types.
- Root owner, correction and preserved scope: Attach defaults to ordered consumer-local handles, retaining the completion barrier and malformed checks.
- Required validation: Run generic, hidden, malformed and re-exported graph cases.

### AUD-0205-F04: Restore generated member views once

- State: `closed`
- Kind: `Redundancy`
- Evidence and cost: `artefact_emit.rs:759–919,1543–1659` revisits bindings and blueprints with three installation bodies.
- Counter-explanation tested: Hidden and late signature-only types need restoration, not competing algorithms.
- Root owner, correction and preserved scope: Separate visible bindings from shared restoration by identity.
- Required validation: Exercise nested generated defaults, hidden names, aliases and private signatures.

### AUD-0205-F05: Retire detached choice getters

- State: `closed`
- Kind: `Redundancy`
- Evidence and cost: JS `js_expr.rs:327–334` and HIR validation still support a choice getter only synthetic fixtures construct.
- Counter-explanation tested: `option_propagation.rs:79–85` still needs option extraction; choice captures use places.
- Root owner, correction and preserved scope: Narrow extraction to options across consumers without losing deep-walk and alias coverage.
- Required validation: Run HIR validation, option propagation, retained text, JS naming modes and Boracle.

## Triage

Accepted after comparing the cited producer with its consumer. Limit implementation to the named owners and their direct contracts. Verify independently before closure.

## Checked and clean

- `headers/{header_dispatch,top_level_classifier,trait_headers}.rs` and `declaration_syntax/{mod,custom_type}.rs`: unified retained shell, shared signature leaves, structural trait assignment versus `must` relations. Old struct/choice shell entry points removed.
- `datatypes/{definitions,environment}.rs`, `ast/module_ast/environment/type_resolution.rs`: canonical nominal identity versus early registration and strict completion are distinct lifecycle states; unpublished member fallbacks are not universally obsolete.
- `ast/expressions/{parse_expression_identifiers,parse_expression_dispatch,generic_nominal_retention}.rs`, `ast/statements/numeric_body_completion.rs`: named eligibility and contextual receivers converge on the same constructor, and both retained completion variants dispatch.
- `ast/statements/match_patterns/{choice,types}.rs`, `match_headers.rs`, `ast/const_values/const_execution/matching.rs`, `ast/templates/{template_folding,tir/expression_constness,tir/preparation}.rs`, `hir/hir_expression/types.rs`, `hir/hir_statement/{control_flow,match_captures}.rs`: selector ownership shared; pending numeric capture typing, const storage generation checks, TIR provenance and runtime alias emission have distinct duties.
- `public_interface/{mod,interface_closure}.rs`, imported nominal projection and generated blueprint closure: public reachability, consumer-local interning and late default publication are justified separate phases.
- `src/backends/js/{js_expr,js_statement,value_use,runtime/choices,runtime/cloning}.rs`, `backend_feature_validation.rs`: common and payload places have explicit JS dispatch; option carriers and target refusal remain independently necessary. Sampled borrow consumers in `transfer/access/layer.rs` and `return_alias/demand.rs`.

## Limitations

No complete solver or all-target audit. AUD-0057-F06 separately tracks residual HIR resolver forwarding.

## Resolution and verification

One field lookup and ordered constructor view, staged imported identity reuse, one blueprint restoration owner and option-only detached extraction. Choice payloads use projected places.

VerifyConstruct, VerifyAccess, VerifyImports, VerifyGenerated and VerifyGetter checked the cutovers. FinalCTData also verified shared const defaults, capacity and hidden resource closure; repeated registrations retain one default. Supplemental inspection completed the changed handoffs, not unrelated corpus or future codec work. Accepted findings were fixed and independently verified at `d1febb4dd6`. See the [completed audits log](../../completed_audits_log.md) for execution evidence.
