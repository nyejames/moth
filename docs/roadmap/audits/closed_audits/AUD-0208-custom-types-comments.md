# AUD-0208: Custom Types — Comments

- State: `closed`
- Kind: `Comments`
- Area: `frontend.custom_types` - Retained traits and nominal declarations, common and payload members, construction and defaults, constant and public transport, pattern resolution and execution, guards, capture access, receiver replacement, equality, graph copy and affected consumers. Excludes the Phase 11 MON codec and later corpus reconciliation.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `3ac3178138` against `33a4b41bd5`. `just validate` passed (10,321 Rust, 4,445 project outcomes and docs), as did `just clippy-features`, `just boracle` and `just test-honesty-audit` (338 advisory, no hard or integrity findings). The final JS fixture-only correction passed all six choice tests.

## What was inspected

Changed and directly displaced comments at the locations listed below, from preparation to constant transport and HIR consumers. Frontend paths are relative to `src/compiler_frontend/` unless otherwise qualified.

## Authorities read

Root rules, audit guide, Comments checklist, report schema, style and routed language and compiler authorities. Checked historical AUD-0201, AUD-0180 and AUD-0056.

## Existing findings and active plans checked

Compared the audit log, open findings and bug queue with the syntax Phase 10 and Custom Types plans. MON codecs remain a Phase 11 handoff; Phase 13 owns wider corpus reconciliation.

## Findings

### AUD-0208-F01: Explain scheduled field-default publication

- State: `closed`
- Kind: `Comments`
- Evidence and cost: `ast/ast_nodes.rs:74-82`, `ast/module_ast/environment/type_resolution.rs:230-236,623-643,687-717`, `ast/module_ast/environment/const_declaration_schedule.rs:56-65,217-242`. `PendingDefault` describes an untyped initializer, but also represents derived inline defaults with no authored initializer. The old strict-pass description obscures demand-driven publication. The derived branch expects every child to have a completed default, and the write-back unwraps the scheduled owner lookup. The non-local proof is that `custom_member_declarations` admits only field-only children with entirely defaultable descendants, `ResolveField` schedules those children before `PublishField`, and the scheduler records source-list-aligned slots. The local “scheduled child default” expectation does not explain this proof. Explain both pending states and the child-before-parent and stable-slot invariants at their enforcing operations.
- Counter-explanation tested: Derived defaults have no initializer.
- Root owner, correction and preserved scope: Correct only the identified explanations; preserve physical representation and supported alternatives.
- Required validation: against `custom_type_nested_defaults`, `custom_type_payload_field_defaults` and the unused-default walk at `type_resolution.rs:748-778`.

### AUD-0208-F02: Describe the unified constructor and inherited generic receiver

- State: `closed`
- Kind: `Comments`
- Evidence and cost: `ast/expressions/constructor_views.rs:20-30`, `ast/expressions/generic_nominal_retention.rs:35-41,64-70,146-153`, `ast/numeric_construction.rs:743-748`. The comments still describe two identifier constructor arms, exclusively argument-derived instances, and a unit variant with no slot type. The separate `Struct` and `Choice` deferred calls were removed. `parse_expression_identifiers.rs:526-584` dispatches one `Custom` shell; `custom_type_constructor.rs:124-143,235-256,354-372` combines common and selected payload slots and retains open hidden instances even with ready arguments. `generic_nominal_retention.rs:89-118` binds the inherited receiver and instance edges before argument completion. An empty payload does not remove common slots. `custom_type_generic_members` exercises `Mixed::Empty()` with a defaulted common field and an inherited child whose own fields cannot determine every parameter. Describe the shared ordered view, the hidden-parent dependency and the actual retained-call alternatives. Preserve current checkpoint inference rather than documenting the later generic syntax cutover as delivered.
- Counter-explanation tested: Unit variants can have common fields.
- Root owner, correction and preserved scope: Correct only the identified explanations; preserve physical representation and supported alternatives.
- Required validation: Compare common-only and inherited instances in `custom_type_generic_members`.

### AUD-0208-F03: Correct the retained pattern selector and coverage contract

- State: `closed`
- Kind: `Comments`
- Evidence and cost: `ast/statements/match_patterns/choice.rs:1-6,94-100`, `ast/statements/match_patterns/types.rs:60,75`, `ast/statements/match_headers.rs:623-624,848-853,905-910`, `ast/numeric_construction.rs:1332-1349`, `ast/statements/match_exhaustiveness.rs:330-335`, `ast/ast_nodes.rs:283`, `ast/const_values/const_execution/instructions.rs:48,378`. These descriptions assume a selected variant and payload-only captures or require `else:` outside choices/options. `PendingChoicePattern.tag` is optional; the finisher explicitly uses `fields_for` for common selectors and `variants_for` only for payloads. An unguarded common-only pattern closes coverage before variant checks (`match_exhaustiveness.rs:248-252,347-350`), and `branching.rs:951-962` passes that proof as `ExhaustiveChoice` even without a variant. The option parser also now accepts `|~name|`, contrary to the “only” comment. The retained enum names are not evidence of a restricted domain. Correct the selected-field, optional-tag, capture-span and no-default descriptions without renaming APIs.
- Counter-explanation tested: The enum name does not require a tag.
- Root owner, correction and preserved scope: Correct only the identified explanations; preserve physical representation and supported alternatives.
- Required validation: `custom_type_retained_capture`, `custom_type_repeated_capture:21-23`, `custom_type_state_machine:35-37` and `custom_type_pattern_hosts:28`.

### AUD-0208-F04: Explain both HIR dispatch shapes and guard validity

- State: `closed`
- Kind: `Comments`
- Evidence and cost: `hir/hir_statement/control_flow.rs:273-279,331-337,352-365,411-420,818-823`; adjacent `analysis/borrow_checker/transfer/access/conflicts.rs:466-469`. The entry now always invokes the same lowering function. An unguarded match emits compact dispatch, whereas **any** guard causes ordered dispatch blocks. The earlier pure inline HIR guard path and `HirMatchArm.guard` are gone. The helper still describes only matches needing CFG mutation and contrasts some guards with embedded `Match` guards. The borrow landmark describes discriminants only, though `protects_tag` can be false while capture projections still require protection (`conflicts.rs:491-513`). JS `simple_match_guard` is a later structured-emission optimisation, not an alternate HIR representation. Explain compact versus chained dispatch, readonly guard locals versus body aliases, and protection of projections independently of the tag.
- Counter-explanation tested: JS emission is downstream of HIR.
- Root owner, correction and preserved scope: Correct only the identified explanations; preserve physical representation and supported alternatives.
- Required validation: `match_captures.rs:89-187`, `hir_side_table.rs:609-622`, borrow `problem/builder.rs:513-557`, and guard/disjoint/overlap cases. This supersedes the historical two-lane description in closed AUD-0201-F04; it does not reopen that finding.

### AUD-0208-F05: Replace option-only descriptions of retained template selectors

- State: `closed`
- Kind: `Comments`
- Evidence and cost: `ast/templates/template_control_flow/types.rs:160-169`, `ast/templates/tir/construction_context.rs:1741-1748`, `ast/templates/tir/numeric_intake.rs:331-335,607-610,1232-1237,1345-1352`, `ast/statements/numeric_body_completion.rs:659-661,3431-3436`. The renamed selector and draft represent both optional present captures and Custom Type patterns. `template_head_parser/control_flow_suffix.rs:132-175` admits `Custom` and `PendingChoice`; `numeric_body_completion.rs:3455-3462` dispatches the latter to the custom finisher. This is not merely a broader enum reserved for future use: `tir/fold/control_flow.rs:436-475` handles custom subjects and HIR `hir_expression/templates/pattern_capture.rs:19-51` lowers the shared selector. Describe pattern retention and completion without implying a mandatory optional subject or a nonempty capture list.
- Counter-explanation tested: These selectors are used, not speculative.
- Root owner, correction and preserved scope: Correct only the identified explanations; preserve physical representation and supported alternatives.
- Required validation: `custom_type_pattern_hosts` and `custom_type_const_template_selection`, including its field-only selector. Preserve the guard exclusion.

### AUD-0208-F06: Correct folded nominal identity and member-layout guidance

- State: `closed`
- Kind: `Comments`
- Evidence and cost: `public_interface/type_projection.rs:1099-1102,1220-1229`, `ast/module_ast/environment/builder/import_projection/values.rs:884-934`; directly displaced adjacent consumer documentation `folded_value.rs:46-54,208-215`. The public field join says it handles common fields, but is now also called with each variant's payload declarations. The portable field documentation promises an `AnonymousConstRecord` canonical identity that no longer exists, and the choice field description omits the common prefix. The physical folded `Record` and `Choice` carriers legitimately remain, but they are not distinct nominal identity families. `canonical_type_identity.rs:59-91`, `public_interface/direct_projection.rs:1048-1093` and import `nominal.rs:166-199` establish stable nominal site/route transport. Import `values.rs:892-934` checks the combined length and indexes common fields before payload. Correct the portable vocabulary and shared default-join contract; add a short layout landmark at the import join.
- Counter-explanation tested: Physical carrier names do not identify families.
- Root owner, correction and preserved scope: Correct only the identified explanations; preserve physical representation and supported alternatives.
- Required validation: imported anonymous round-trip, wrong scalar identity and payload-default mismatch cases in `ast/tests/imported_constant_projection_tests.rs:357,660-711,1247`. The unchanged `folded_value.rs` comments are displaced by the changed identity and import contract, not a request to rename physical carriers.

### AUD-0208-F07: Move the allocation-reference invariant to its decoder

- State: `closed`
- Kind: `Comments`
- Evidence and cost: `ast/module_ast/environment/builder/import_projection/values.rs:1682-1694`, destination `:548-552` or `:986-1004`. The diff moves the old recursive decoder's `None` reservation explanation onto `insert_imported_value`, which only charges and inserts a staged row and cannot access the allocation namespace. The actual reservation occurs at 1003, completion at 778 and reference validation at 1029. A row reservation is not an allocation-definition reservation; scalar insertions also use this helper. Move the explanation to `ImportedAllocations.definitions` or the definition arm, preserving the existing fallback-namespace explanation at 599-600.
- Counter-explanation tested: Row and allocation namespaces differ.
- Root owner, correction and preserved scope: Correct only the identified explanations; preserve physical representation and supported alternatives.
- Required validation: against `folded_graph_import_rejects_unfinished_and_wrong_type_references` at `ast/tests/imported_constant_projection_tests.rs:1688-1738`.

## Triage

Accepted after comparing the cited producer with its consumer. Limit implementation to the named owners and their direct contracts. Verify independently before closure.

## Checked and clean

Retained declaration syntax and variant-path separation (`declaration_syntax/{mod,custom_type,signature_members}.rs`), trait shell/classification (`headers/{trait_headers,top_level_classifier}.rs`), canonical type refresh (`datatypes/{definitions,environment}.rs`), common-field versus payload numeric projection (`ast/generic_functions/numeric_origins.rs`), readonly capture installation and const witness validation (`ast/const_values/const_execution/{matching,storage}.rs`), HIR capture alias production, borrow selection-prefix propagation (`analysis/borrow_checker/transfer/access.rs`) and oracle capability propagation (`boracle/oracle/conflicts.rs`) have useful local explanations. JS `src/backends/js/{symbols,js_expr,js_function,runtime/choices,runtime/cloning}.rs` correctly explains cross-module source-derived keys, graph equality including NaN, independent clone memoization and structured guard fallback. No independent JS blocker. Read relevant migrated AST/header/JS test comments and the nine source witnesses named above; no corpus-wide claim.

## Limitations

Comment-to-code review only, not every unchanged comment in the touched directories.

## Resolution and verification

Corrected scheduled default, inherited constructor, selector, guarded dispatch, retained template, folded layout and allocation-reference explanations.

VerifyImports, VerifyGuard, VerifyPatterns and VerifyConstruct compared explanations against their enforcing branches. FinalCTUse checked the remaining displaced statements. Supplemental inspection completed the changed handoffs, not unrelated corpus or future codec work. Accepted findings were fixed and independently verified at `d1febb4dd6`. See the [completed audits log](../../completed_audits_log.md) for execution evidence.
