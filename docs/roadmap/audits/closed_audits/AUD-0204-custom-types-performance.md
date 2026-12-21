# AUD-0204: Custom Types — Performance

- State: `closed`
- Kind: `Performance`
- Area: `frontend.custom_types` - Retained traits and nominal declarations, common and payload members, construction and defaults, constant and public transport, pattern resolution and execution, guards, capture access, receiver replacement, equality, graph copy and affected consumers. Excludes the Phase 11 MON codec and later corpus reconciliation.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `3ac3178138` against `33a4b41bd5`. `just validate` passed (10,321 Rust, 4,445 project outcomes and docs), as did `just clippy-features`, `just boracle` and `just test-honesty-audit` (338 advisory, no hard or integrity findings). The final JS fixture-only correction passed all six choice tests.

## What was inspected

Paths relative to `src/compiler_frontend/`, selected functions and changed hunks: `headers/{header_dispatch,trait_headers}.rs`, `declaration_syntax/custom_type.rs`, `datatypes/environment.rs`, `ast/module_ast/environment/{type_resolution,builder/import_projection/{nominal,canonical,values}}.rs`, `ast/expressions/{custom_type_constructor,constructor_views,call_arguments,call_validation,generic_nominal_inference,generic_nominal_retention}.rs`, displaced struct/choice constructor hunks, `ast/generic_functions/numeric_origins.rs`, `ast/field_access/field_member.rs`, `ast/statements/{multi_bind,match_patterns/choice}.rs`, `ast/const_eval/mod.rs`, `ast/const_values/{store,const_execution/matching}.rs`, `public_interface/direct_projection.rs`, `folded_value.rs`, `hir/{hir_expression,hir_expression/{types,places},hir_statement/{declarations,control_flow,match_captures},hir_side_table}.rs`, `analysis/borrow_checker/{mod,problem/builder,problem/tests/mod,transfer/access,transfer/access/conflicts}.rs`; `src/backends/{backend_feature_validation,js/{js_expr,js_function,runtime/{choices,cloning}}}.rs`. Context: imported constant projection and package materialisation tests; `custom_type_{generic_members,guard_access,receiver_updates,imported_generic_copy}` and `const_function_imported_nominal_graph_success` source fixtures; selected capture-ledger mappings and supplied log excerpts. Frontend paths are relative to `src/compiler_frontend/` unless otherwise qualified.

## Authorities read

Root rules, audit guide, Performance checklist, report schema, style and routed language and compiler authorities. Benchmark routes, memory and borrower references. AUD-0058-F01 addresses a separate lookup.

## Existing findings and active plans checked

Compared the audit log, open findings and bug queue with the syntax Phase 10 and Custom Types plans. MON codecs remain a Phase 11 handoff; Phase 13 owns wider corpus reconciliation.

## Findings

### AUD-0204-F01: Resolve common index and type together

- State: `closed`
- Kind: `Performance`
- Evidence and cost: `field_member.rs:493–509,654–665` repeats the same name search on non-folded access.
- Counter-explanation tested: Early exclusion of payloads is needed but both lookups read the same immutable view.
- Root owner, correction and preserved scope: Retain the type alongside the index from canonical or shell lookup; preserve projected facts.
- Required validation: Check pending, generic, folded and rejected payload reads.

### AUD-0204-F02: Append selected field views directly

- State: `closed`
- Kind: `Performance`
- Evidence and cost: `custom_type_constructor.rs:246–254` allocates a temporary payload vector before extension.
- Counter-explanation tested: Retained slots and parameter expectations are distinct consumers but neither consumes that vector.
- Root owner, correction and preserved scope: Append directly to common views retaining substitutions and defaults.
- Required validation: Check mixed immediate and deferred operands, order, defaults and counters.

### AUD-0204-F03: Reuse imported member identities

- State: `closed`
- Kind: `Performance`
- Evidence and cost: `import_projection/nominal.rs:589–649` repeats interning even for no-default fields in RelayParts.
- Counter-explanation tested: Shape completion must precede defaults, but it already supplied paths and types.
- Root owner, correction and preserved scope: Attach defaults to ordered consumer-local handles, retaining the completion barrier and malformed checks.
- Required validation: Run generic, hidden, malformed and re-exported graph cases.

### AUD-0204-F04: Borrow guard selection rows

- State: `closed`
- Kind: `Performance`
- Evidence and cost: `problem/builder.rs:520–528` clones boxed captures on block and invoke paths.
- Counter-explanation tested: Only the builder mutates; indexed HIR stays borrowed. Cost is Boracle-only.
- Root owner, correction and preserved scope: Borrow selections from the external module reference without merging intervals.
- Required validation: Check short circuit, invoke, loop and just boracle.

## Triage

Accepted after comparing the cited producer with its consumer. Limit implementation to the named owners and their direct contracts. Verify independently before closure.

## Checked and clean

- Retained trait requirements and Custom Type shells use existing signature parsing, bounded nesting and child-first visitation. Common names are indexed only for variant-bearing declarations. Published generic member queries borrow slices; full eligibility and selected construction have different traversal requirements.
- Default preparation skips already settled initializers; nested missing-path discovery is diagnostic-only. Generic deferred calls retain slots and resolve numeric evidence without reparsing. HIR uses compact ordered lowering when possible and restores declaration layout after authored-order effects.
- Default staging uses application-local graph remapping and height checks; graph export, import and HIR handle allocation definitions/references rather than expanding repeated children. Independent default applications and mutable runtime materializations justify separate identity scopes.
- Resolved pattern selectors feed const projection and HIR aliasing. Computed subjects are staged once; guard and successful mutable bindings have different lifetimes. Production guard conflict checks consult current alias state rather than relying on stale cached overlap. JS projected accesses use indexed metadata, equality tracks object pairs and copy memoizes actual graph nodes. Wasm rejects unsupported aggregate operations through its existing capability walk.

## Limitations

Structural costs only, not measured regressions. Matched five-observation medians for shared fields, nested defaults, repeated graph, imports and guarded access did not isolate individual owners.

## Resolution and verification

Reuse the common lookup, borrow constructor slots and guard selections, and attach defaults to published identities. The cost findings were structural, not timing claims.

VerifyConstruct, VerifyAccess, VerifyImports and VerifyGuard checked the four work surfaces. Same-host CLI check medians (one warmup, five samples, ms) for shared fields, nested defaults, repeated graph, imports and guarded access were 39.079, 29.927, 32.858, 33.364 and 29.954 against 41.256, 31.342, 34.338, 35.197 and 31.526 at activation. No individual speedup inferred. Supplemental inspection completed the changed handoffs, not unrelated corpus or future codec work. Accepted findings were fixed and independently verified at `d1febb4dd6`. See the [completed audits log](../../completed_audits_log.md) for execution evidence.
