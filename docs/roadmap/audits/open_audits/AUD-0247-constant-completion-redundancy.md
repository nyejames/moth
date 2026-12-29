# AUD-0247: Module constant completion

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.constant_completion` - Stage 4 module constant handoffs from typed dependency discovery and suspension through required evaluation, folded initialiser binding and final row checks. Excludes interpreter internals, independent TIR reduction, generic-family inference and HIR.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: Clean isolated `work` checkout at `45c0d2712e40f18f6edbc905ac035a522d14a314`, equal to `git ls-remote origin refs/heads/main`. The commit records serial `just validate` and `just validate-full` passes for its tree `f0f23b3e0cf47e21c6ea3252164fa6bec56fb3df`. No known failing check specific to this boundary. Static inspection only. No compiler tests, documentation build, validation gates or measurements run here.

## What was inspected

Paths below are relative to `src/compiler_frontend/ast/`. Coverage follows the interfaces between these owners, including fresh, suspended and resumed headers.

- Scheduling and publication in `module_ast/environment/{mod,builder,declaration_table,type_resolution,constant_resolution,const_declaration_schedule}.rs`, `module_ast/scope_context{,/required_services}.rs`, `statements/declarations.rs`, `directive_wait.rs`, `templates/template_head_parser/directive_args.rs` and `module_ast/finalization/finalizer.rs`.
- Dependency discovery, execution entry, fold outcomes and binding in `const_values/{mod,required_calls,binding,store}.rs`, `const_values/const_execution/{mod,eligibility,rewrite,values}.rs`, `const_eval/mod.rs`, `expressions/eval_expression/evaluator.rs` and `expressions/{expression,expression_scratch,expression_store,expression_store_view}.rs`.

The following callers, readers and examples supplied context outside the boundary.

- Schedule activation in `../module_dependencies.rs`. Other default and wait paths in `module_ast/environment/function_signatures.rs`, `expressions/{custom_type_constructor,parse_expression_identifiers,function_calls}.rs`, `field_access/{parse_chain,receiver_calls/source_methods}.rs`, `templates/{template_head_parser/head_parser,tir/construction_output}.rs` and `statements/collections.rs`.
- Other bindings and readers in `module_ast/environment/builder/import_projection/values.rs`, `const_values/resolver.rs`, `module_ast/finalization/static_if_specialization.rs`, `../single_source_compilation/config.rs` and `../public_interface/direct_projection.rs`. Located other module binding calls in `generic_functions/materialisation/{artefact_emit,const_materialisation}.rs` by symbol only.
- Fixtures and assertions in `templates/tests/ordered_construction/{declarations,selection,values}.rs`, `const_values/{tests/store_tests,const_execution/tests/result_accounting}.rs`, `expressions/tests/expression_scratch_tests.rs`, `tests/{numeric_construction,imported_constant_projection}_tests.rs`, `../tests/synthetic_interface_provenance_tests.rs` and `../public_interface/tests/folded_value_tests.rs`.

## Authorities read

- `AGENTS.md`, `index.md`, `docs/roadmap/{audit-guide,audit-kinds/README,audit-kinds/redundancy,audits/README}.md` and the coverage ledger.
- `docs/developer-docs/style-guide/{style-guide,testing,validation}.mtf`, `docs/compiler-design-overview.md` (invariants, storage, Stage 3 and 4 handoffs, typed expressions, required execution, folding and result channels) and `docs/compiler-data-layout-design.md` (ownership, spans and capacity).
- `docs/developer-docs/language/overview.mtf`, `docs/docs/cheatsheet/moth-language-cheatsheet.mtf`, `docs/docs/constants/{constant-bindings,constant-folding,constant-custom-values,const-templates}.mtf`, `docs/docs/functions/{function-declarations,parameters-and-defaults}.mtf` and `docs/developer-docs/memory-management/{overview,access-and-aliasing/overview,access-and-aliasing/access-and-aliasing}.mtf`. Checked current required execution and deferred features against `docs/docs/progress/@entry.moth`.

## Existing findings and active plans checked

Checked [coverage](../../audit-log.md), [open findings](../../open-audit-findings.md), [resolutions](../../completed_audits_log.md), the [bug queue](../../../bug-reports.md), [roadmap](../../roadmap.md) and relevant sections of `docs/roadmap/plans/{ci-and-open-audit-remediation-plan,reusable-generics-and-core-bindings-plan,html-template-prerequisites}.md`. Found no active replacement or open finding for these four responsibilities.

Compared AUD-0125, AUD-0126 and AUD-0154 on template completion and discarded operands, AUD-0132 and AUD-0133 on ordinary staging, AUD-0177 on folded map entries, AUD-0198 on decision publication, AUD-0205 on constructor slots and imported members, AUD-0233 on projection and capture and AUD-0242 on closures. Left the queue's ordinary dynamic call prefixes, extended span ordering, const freeze comment and wide folded HIR lowering leads with their owners.

## Findings

Ordered by impact. These are candidates for separate triage. Suggested corrections and checks are illustrative.

### AUD-0247-F01: Module constant publication repeats the binding check and scans ordered rows

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

1. `module_ast/environment/constant_resolution.rs:486–507` binds the folded content before returning `Ready`. Only then do `type_resolution.rs:1099–1103` and `builder.rs:1212–1215` publish the resolved declaration ID.
2. `const_values/store.rs:2114–2169` checks the value and looks up the path in `values_by_path`. An existing binding must agree on content and local definition, with `None` denoting a module binding. The caller discards whether this was a new entry, searches `rows` from the start for the same path and checks the value again or appends it.
3. `module_ast/finalization/finalizer.rs:199,713,763–781` hands the same store to `populate_from_declaration_table` (`store.rs:2086–2112`). For every resolved ID it checks the declaration and looks up its bound value, then offers that exact pair to `bind_module_constant` again.

#### Counter-explanation tested

The map supports lookup and the vector supports ordered iteration (`store.rs:3065–3075,3196–3213`, `../single_source_compilation/config.rs:451`). Both have a purpose. An independent module insertion, deletion or reorder would justify a second membership decision. The only writers initialise or clone both together, or bind as above (`store.rs:756–783,1912–1913,2114–2169`). Body locals have `Some(first_local_definition)` and cannot match a module entry. Imports also use the module binder (`builder/import_projection/values.rs:227`). Although the finaliser visits declaration indices in order (`declaration_table.rs:28–58`), a hit leaves the original row in place. It cannot impose a new order.

#### Violated contract or cost

Two structures decide membership and finalisation repeats publication. With just `n` distinct module paths, each bound once and all resolved, the initial misses compare `n(n−1)/2` row paths. One final traversal hits every position once, adding `n(n+1)/2`. That is `n²` vector comparisons by inspection, independent of payload width.

#### Root owner

`ConstValueStore` owns path identity and the ordered module view. The environment owns declaration readiness.

#### Suggested correction

Use the map insertion result to append the ordered row exactly once. Replace final rebinding with a read-only check of the resolved declaration, module binding and value. Remove the linear membership search and the need to move the store out for this check.

#### Fix scope and preserved invariants

Keep first-binding order, aliases, same-pair idempotence, local visibility and infrastructure errors for conflicts, absent declarations, missing bindings and invalid content. No graph rebuild or refold.

#### Required validation

Extend the alias example in `const_values/tests/store_tests.rs:1224–1255` with an equal repeat, a conflicting value and a local collision. Assert two ordered paths sharing one root before and after final checks, including reversed declaration order. Retain the conflict test in `../public_interface/tests/folded_value_tests.rs:1593–1628` and check a missing header binding still fails.

#### Linked findings

[AUD-0233-F02](../closed_audits/AUD-0233-syntax-qualification-redundancy.md#aud-0233-f02-cache-projected-constant-identity-rather-than-duplicate-declarations) concerns the import projection cache. This path runs with local declarations alone.

### AUD-0247-F02: Suspended operands duplicate dependency conversion and ordering

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

- `const_values/required_calls.rs:46–109` collects paths and their first use sites, including omitted parameter dependencies. Ordinary pending headers pass that vector to `resume_after` (`module_ast/environment/constant_resolution.rs:318–345`, `type_resolution.rs:1104–1114`).
- A suspended directive maps each pair to `Declaration(path)` and the unchanged site (`templates/template_head_parser/directive_args.rs:191–210`). It constructs the same wait as `DirectiveWait::for_operand` (`directive_wait.rs:86–119`), used by local constants (`statements/declarations.rs:878–895`). The frame differs. The conversion does not distinguish a parameter or field.
- `type_resolution.rs:1092–1096` saves the continuation and calls `resume_after_wait`. In `const_declaration_schedule.rs:456–501,577–619,653–671` both routes push the resume step, borrow a sorted group or copy and stable-sort it, then push in reverse. Both order by inline start, end and owner index, with the same tied fallback for absent or extended spans. `require_fact(Declaration(path))` goes directly to the same `push_path_requirement` that classifies ordinary paths.

#### Counter-explanation tested

A mixed batch of contract, shape and path requirements would need to keep its tags and combined order. The other production constructor, `for_fact` (`directive_wait.rs:121–130`), carries a single fact. Its callers include `expressions/custom_type_constructor.rs:270` and `field_access/receiver_calls/source_methods.rs:175`. The other resume sites (`type_resolution.rs:853,953,980,1031`) also borrow the requirements. Retaining scope and frames adds no requirements to the batch. The empty test wait in `tests/numeric_construction_tests.rs:193` needs no sorting.

#### Violated contract or cost

Suspension converts every dependency only to unwrap it at dispatch. A change to diagnostic order, tie handling or the sorted fast path must reach two implementations in the same scheduler.

#### Root owner

`DirectiveWait` owns parser continuations. `ConstDeclarationSchedule::require` owns ordered path dispatch.

#### Suggested correction

Keep the original dependency vector for operand waits and use `for_operand` for both callers. Dispatch it through `require`. Keep a separate single fact and site for `require_fact`. Delete the per-element conversion, wait sort and duplicate ordering key.

#### Fix scope and preserved invariants

Keep empty batches, saved token positions, typed frames and scope, single selected contracts and shapes, first-use sites, omitted slot routing, stable ties and the imported or already complete path behaviour.

#### Required validation

Compare the same two out-of-order dependencies in a pending header and a suspended operand, including tied or extended sites. Check first error, cycle labels and call counts. Retain `templates/tests/ordered_construction/declarations.rs:179–215,296–385` and `selection.rs:767–782,1704–1718,1755–1772` for routed defaults, contract-only waits, repeated suspension and cycles.

#### Linked findings

The [extended-span lead](../../../bug-reports.md#dependency-order-for-extended-spans-follows-target-declaration-order) concerns incoming Stage 3 order. This finding preserves the existing Stage 4 comparison.

### AUD-0247-F03: Constant binding commits a temporary expression before copying authored facts

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

`module_ast/environment/constant_resolution.rs:433–503` classifies the completed root, folds if necessary, resolves content and installs only the result of `bound_constant_initializer`. The same helper serves local bindings (`statements/declarations.rs:347–383`).

Outside the structural template return, `const_values/binding.rs:206–231` calls `builder.constant`. This appends a committed leaf (`expressions/expression.rs:106–124,183–191`). It then passes that fresh ID and the earlier root to `preserve_authored_metadata` (`expression.rs:1069–1101`). The ID equality exit cannot fire. The helper snapshots the leaf, applies authored facts and commits a new root even when no facts changed. `expression.rs:954–962` and `expressions/expression_scratch.rs:259–281,383–410,442–455` promote a new row. The final `Constant(content)` has no expression edge to the first leaf.

#### Counter-explanation tested

An occurrence can require distinct metadata and even new content. Direct ingestion validates owner and type, and a provenance change can produce another value ID (`const_values/store.rs:2478–2543,2765–2776`). This justifies constructing the final occurrence. The first leaf would also be necessary if another reader kept its ID or its facts depended on publication. Its sole reader copies facts that `completed_input` already constructs before any append (`expression.rs:134–169`). Even a scalar literal already represented as a constant (`expression.rs:193–204`) follows both appends.

#### Violated contract or cost

Each successful binding on this path consumes two checked expression rows to publish one leaf. The first counts against the compact expression limit (`expressions/expression_store.rs:856–879`). This count concerns AST rows, independent of how many constant payloads exist.

#### Root owner

`bound_constant_initializer` chooses the bound representation. `AstExpressionBuilder` owns checked construction and authored occurrence metadata.

#### Suggested correction

Apply the existing metadata transfer to a completed input before committing the constant once. Consider reusing the original only where content, shape, error channel, mode and occurrence facts already agree. `const_eval/mod.rs:2777–2812` illustrates a single commit, with its own cast and failure rules.

#### Fix scope and preserved invariants

Keep content checks, structural template identity, owner and capacity checks, span, mode, division classification, failure facts, provenance and diagnostic spelling. Preserve the binding's single success and cleared error channel. Leave interpreter accounting and fold eligibility alone.

#### Required validation

Bind a literal and an aggregate carrying authored facts with room for one additional row. Check the row delta, returned content and exact facts, plus the structural template identity case. Retain capacity and metadata controls in `expressions/tests/expression_scratch_tests.rs:307–354` and the union case in `../tests/synthetic_interface_provenance_tests.rs:375–457`.

#### Linked findings

F01 handles module path registration. This append also occurs for local bindings and can be addressed independently.

### AUD-0247-F04: Scheduled initialisers repeat dependency discovery when no wait is needed

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

A single local const callable can enable scheduling for the whole module (`../module_dependencies.rs:591–600,869–889`, `module_ast/environment/builder.rs:558–566`, `const_declaration_schedule.rs:191–193`). The `width` literal beside `seed` in `templates/tests/ordered_construction/declarations.rs:167–176` is a minimal case with no calls in its own initialiser.

`type_resolution.rs:1077` passes this mode to `constant_resolution.rs:261–269,318–359`. For a fresh non-block initialiser the scheduled branch runs `required_const_dependencies`. When the result is empty it immediately runs `has_deferred_required_call` with the same root, scope, expressions and template store. No dependency has been published between them. An earlier admission check also uses the Boolean query (`statements/declarations.rs:930–954`).

Both scheduler queries enter `visit_required_calls` and `visit_required_expressions` (`const_values/required_calls.rs:86–129,144–191,229–268`). Each visit starts with its own work list and visited set. On a negative Boolean result both traverse the same reachable non-constant expressions and effective template payloads. A constant leaf stops at the view lookup.

#### Counter-explanation tested

The questions differ. Discovery collects calls and pending owners. The Boolean query can also stop on a constructor field carrying `PendingDefault` (`expressions/expression_store_view.rs:41–46`). A published field is no longer a pending owner (`module_ast/scope_context/required_services.rs:105–130`), yet a retained marker needs substitution (`const_values/const_execution/rewrite.rs:440–476,506–508`). Inferring rewrite need solely from a non-empty list would lose that distinction. A change of scope or view between the queries, or a marker invisible to the full walk, would justify revisiting. The full walk already sees those same constructors and checks pending module constants as part of owner lookup.

#### Violated contract or cost

The collector discards a decision the same traversal can supply. Its caller must rediscover whether an empty batch means completion or a required rewrite. This repeats visits without implying repeated execution of a const function.

#### Root owner

`const_values/required_calls.rs` discovers typed dependencies. `resolve_constant_header` selects the next operation.

#### Suggested correction

Report the retained default marker alongside the dependencies during the scheduled walk. Use that result for the empty-batch decision and delete the immediate second query. Keep the early admission check and standalone short-circuit queries where callers need no list.

#### Fix scope and preserved invariants

Preserve first-site deduplication, template view identity, diagnostic priority, omitted versus supplied fields, the unscheduled path and prepared block dependencies. Avoid caching across suspension or publication.

#### Required validation

Use one call-free aggregate in a module with a const callable. Check that the scheduling decision takes one discovery pass after admission. Contrast a retained omission with a published default, an unresolved omission and an explicit value. Preserve the values, cycles and independent copies in `templates/tests/ordered_construction/declarations.rs:1275–1343` and selected-path call counts in `selection.rs:1222–1261`.

#### Linked findings

[AUD-0126](../closed_audits/AUD-0126-template-completion-redundancy.md#checked-and-clean) established that discovery and early-exit presence queries have distinct consumers. Keep both entry points. The duplicate traversal here occurs in one consumer that has just completed full discovery. [AUD-0125-F03](../closed_audits/AUD-0125-template-completion-performance.md#aud-0125-f03-skip-the-required-rewrite-for-completed-constant-operands) addressed rewrite setup for completed operands. The [dynamic prefix lead](../../../bug-reports.md#nested-ordinary-calls-can-revisit-an-already-dynamic-prefix) concerns ordinary calls after rewriting. This duplication precedes execution.

## Checked and clean

- Stage 3 header prerequisites and typed calls have different information. Typed discovery adds only omitted pending slots, skipping the receiver. The resolved set guards the later header pass (`module_ast/environment/type_resolution.rs:1039–1041`). Resumed headers take their saved operation (`constant_resolution.rs:266–268`). Prepared blocks supply their own dependencies and execute selected branches (`const_values/const_execution/mod.rs:343–419`).
- Early admissibility can allow unevaluated calls (`expressions/function_calls.rs:805–1009`). Completion can change the root and expose ordinary operators (`expressions/eval_expression/evaluator.rs:141–201`). The binding boundary checks the completed value and must preserve refusal and provenance rules. Those checks have distinct inputs and failure behaviour.
- The folder can retain an incomplete child or refuse a fold. Store ingestion requires concrete children and validated graph identity (`const_eval/mod.rs:684–860,908–1210`, `const_values/store.rs:2753–2984`). Exact template projection before mutable ingestion (`const_values/binding.rs:146–202`) also has a real borrowing boundary. No general merger is warranted.

## Limitations

Complete for the stated Stage 4 handoffs, shared before target selection. No coverage of parser grammar, Stage 3 ordering policy, independent TIR reduction, interpreter internals, generic-family inference, HIR, public transport or targets. Static evidence supports structural counts only. No performance or correctness result is claimed.
