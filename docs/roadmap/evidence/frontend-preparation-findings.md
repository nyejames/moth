# Frontend preparation findings

The [preparation closeout](#task-7-closure) records the delivered work.
[Task 6](#task-6-closure) rejected both proposed parser experiments. The
earlier baselines and sequencing below describe their original checkpoints.
Use the [roadmap](../roadmap.md) for current work.

## Status and baseline

This is the completed source survey for the frontend preparation investigation. Its primary implementation baseline is Phase 5 commit `5ead3f849908de5c4627347576f0d5a7ec3ae490`. The functions linked below were inspected in that tree. Earlier foundation findings were rechecked where Phase 5 changed their owners. The report does not combine line counts or implementation states from different branch heads.

No compiler execution, reproduction run or performance measurement was performed for this survey. A confirmed repeated call path is source evidence, not a measured frequency or speedup. Replacement designs, retained-memory costs and diagnostic outcomes remain investigation work. Phase 5 continuation was paused at this checkpoint.

The [executable baseline](#executable-baseline) records the subsequent Cloud runs separately from this survey.

The [semantic rules catalogue](frontend-preparation-semantic-rules.md) owns the language restrictions, proof opportunities and compatibility review for separately developing syntax work. In particular, restrictions on callable values observed in this baseline are not permanent assumptions for the new architecture. This report does not merge that syntax branch or claim its implementation is present here.

The [compiler authority](../../compiler-design-overview.md), [build authority](../../build-system-design.md) and [data-layout authority](../../compiler-data-layout-design.md) remain the permanent owners. The accepted D1/D2 clarification is recorded in the canonical language and compiler references. The decisions below supersede the earlier open sequencing and diagnostic-precedence questions. Required evaluation, typed bodies and publication keep their existing owners until an implementation explicitly replaces a handoff.

## Accepted direction and sequencing

On 9 December 2026, Nye accepted fact-specific semantic readiness through the
existing scheduler and owners. Preserve meaningful dependency and local
validation order while allowing historical phase precedence to change. Keep
required validation checkpoints, remove redundant readiness work and require only
the selected const receiver signature's prerequisites. The permanent contract is
[Declaration readiness and validation order](../../compiler-design-overview.md#declaration-readiness-and-validation-order).

Pre-syntax preparation ends with verification and closeout of the retained Task
2.1 type-use binding work. The coordinated syntax, bracket, Custom Type and MON
cutover follows its required foundation integration gates. Required preparation
resumes immediately afterward under the [roadmap](../roadmap.md), before the
remaining const feature work. Exact members, aliases, defaults, selected
signatures and the remaining D1/D2 obligations stay explicit work.

Both whole-body fragments and the smaller collection-item/map-key handoff wait
until after syntax. The later Task 3 recommendations below describe their
historical investigation, not permission to implement either before the cutover.
Necessary grammar consolidation remains with the syntax coordinator. The resumed
investigation can reject either representation if the new grammar removes its
benefit or it cannot delete the overlapping work.

This follow-up inspected preparation commit
`d37573aa7da7c3a9a7d763086235cc8bee15796b` and syntax documentation at
`e65a1db8b26d504b8bad4c271e403a0f4d24e928`. It ran no compiler, reproduction or
performance measurement. Its source conclusions are:

- The [scheduler][const-schedule] retains completed typed roots. The selected
  receiver's missing signature arises inside synchronous body construction,
  before argument typing. Existing numeric continuations already need a resolved
  signature. Reordering the initial signature queue does not solve this nested
  readiness boundary.
- [Constant dependency preparation][constant-dependencies] merges const-body
  and default references before [Stage 3][module-dependencies] retains paths.
  Required-fact reasons and authored occurrences must survive that reduction to
  distinguish legal supplied-default re-entry from an actual omission cycle.
- The ordered pre-trait walk does more than establish exact alias targets. The
  resumed work can replace that readiness replay while keeping alias completeness
  before traits and all required declaration validation before publication.
  Earlier mixed-error observations remain valid measurements of their old trees.
  Their exact phase winner is no longer a blanket acceptance requirement.
- The accepted Custom Type design can retain the existing authored-default
  scaffold while ordering still needs it. Its own strict completion, derived
  defaults and canonical member publication remain cutover obligations. They do
  not require completing the parked preparation rewrite first.
- Supported imported const callables returning named aggregates and supported
  exported collection graphs establish different foundation paths. Whole
  exported nominal constant transport remains a Custom Type delivery obligation.
  A consumer-evaluated callable does not prove that donor-side transport path.

## Findings at a glance

The strongest opportunity is to retain useful syntax and declaration facts once, then make semantic consumers add only the information their prerequisites supply. Existing top-level shells and bound qualified targets already follow that pattern. Body-boundary grammar, nominal defaults and local-name scans expose concrete gaps.

| Finding | Confirmed observation | Investigation consequence |
| --- | --- | --- |
| F1. Nominal defaults are reparsed | Initial member shells, ordered nominal rebuilding and strict completion call the shared default parser again | Give each default one syntax owner and one semantic completion owner |
| F2. Body grammar is recognised and discarded | Function capture recognises substantial control grammar but returns only a token range | Shared body syntax should replace capture grammar and later token parsing together |
| F3. Const reference preparation loses local syntax | A reference scan is followed by local-binding scans, including throwaway calls to the shared target parser | Derive dependency facts from retained syntax and lexical binding occurrences |
| F4. Smaller syntax handoffs repeat work | Entry statement directives are routed back as tokens, and bounded expression parsing scans then resets | Preserve attachment and expression boundaries when the common syntax owner takes them over |
| F5. Type identity and completion are different facts | Parsed type structure and nominal identity exist before all capacities, defaults and member types complete | Bind retained references early without presenting pending values as completed types |
| F6. Materialisation repeats grammar in distinct semantic contexts | Generic validation, concrete instances and imported const bodies enter the body parser separately | Reuse syntax while preserving substitution, consumer-local identities and provenance |
| F7. Identity is partly coupled to order | Dense `DeclarationId` is assigned after sorting, while declaration `PathId` already exists | Earlier binding can use existing paths. A new dense identity split needs its own justification |
| F8. Early placement alone does not add parallelism | Fixed-source preparation has parallel workers, discovery and semantic publication have serial paths | Evaluate each scheduling boundary separately |
| F9. Small copies can be deleted independently | Initializer scanning copies token facts it barely reads, and sorting clones complete headers | Keep these low-priority cleanups small |
| F10. Some diagnostic evidence is lost | Unknown values lack a lexical reason, and required-call collection drops occurrence and demand reason | Carry the evidence with shared binding/completion facts and reuse the existing diagnostic families |

## Preparation-to-AST fact map

This table separates syntax, bound identity, nominal shape, exact types or values and typed bodies. It records the earliest useful boundary, not an instruction to add another global stage for every row.

| Fact and current producer | Retained form and next consumer | Earliest useful boundary and required invariant |
| --- | --- | --- |
| Lexical tokens, numeric spelling and path syntax, `tokenize_source_with_identity` in [pipeline][pipeline] | Source-owned tokens and side stores. Preparation and AST use qualified ranges and handles | Per-source tokenization. One canonical source owner, exact spans and checked worker remapping |
| Top-level names, roles and declaration shells, `prepare_file_frontend_local`, header dispatch and `prepare_header_syntax` | `Header`, `DeclarationSyntax`, `FunctionSignatureSyntax`, parsed members and `ModuleSymbols` in [header types][header-types] | Before providers and local ordering. Module aggregation completes order-independent name and role facts |
| Type grammar and capacity spellings, shared [declaration syntax][declaration-syntax] and [type syntax][type-syntax] | `ParsedTypeRef` and retained capacity references. Ordering and AST type resolution consume them | Parse structure before providers. Bind a named type or capacity after visibility is known. Exact type interning waits for any required capacity value |
| Nominal and callable shape, [header dispatch][header-dispatch] | Member names, variant forms, parameter order, access forms, default presence and return-channel syntax | Syntax is early. Nominal ownership can precede member completion. Exact member and parameter types require their actual dependencies |
| Constant initializers and member defaults, declaration shells and `collect_member_default_range` in [signature syntax][signature-syntax] | Canonical token ranges. Initializers also retain shallow reference hints. AST parses expressions | Expression syntax can be early. Receiving types, required values and declaration-scope validation remain semantic prerequisites |
| Source directives and export routes, [header types][header-types] and [file parser][file-parser] | One `export_mode` route fact, attached directive operands and entry-body ranges | Syntax and attachment are provider independent. Operand evaluation uses ordinary semantic services. Entry statement attachment currently has the exception in F4 |
| Structural provider and file references, `attach_structural_file_facts` and [qualified reference collection][qualified-references] | Dense path classification, retained clauses and per-occurrence selections. Stage 0 discovers sources and resolves physical targets | Before provider interfaces exist. Preserve authored occurrences, ordinary static-branch references and directive-owned path exclusions |
| Bound imports and qualified targets, `bind_module_headers` and `bind_qualified_reference_occurrences` in [binding builder][binding-builder] | Stable origins, visibility and targets keyed by `(SourceId, PathSyntaxId)`. Ordering and AST consume the selected target | After the relevant immutable providers and local visibility exist. A qualified occurrence creates no local name and is resolved once |
| Local ordering prerequisites, [ordering hints][ordering-hints], [constant dependencies][constant-dependencies] and [module dependencies][module-dependencies] | Sorted headers and, for the Phase 5 const-method path, retained concrete prerequisite rows | Raw occurrences are early. Exact local edges follow binding. Runtime body references do not all become declaration-ordering edges |
| Body syntax and lexical binding structure | Today chiefly body token ranges and the entry token sequence. AST statement and expression owners parse them | Provider-independent syntax is a candidate. The handoff must retain scope, occurrence position and unresolved semantic roles, not only a whole-body set of names |
| Exact nominal members, aliases and defaults, [environment builder][environment-builder] and [type resolution][type-resolution] | Canonical types, constructor members and folded defaults. Calls and constructions consume them | Complete the particular aliases, capacities and defaults required by a consumer. Parsed shape alone does not prove these facts |
| Typed constants, const defaults and bodies, [constant resolution][constant-resolution], [function signatures][function-signatures] and body construction | Phase 5 retains typed roots, exact required callees and prepared executables | After contextual typing. Resume existing roots when prerequisites complete. Do not restart their token parsers |
| Generic and imported bodies, [generic validation][generic-validation], [emitter][emitter] and [const materialisation][const-materialisation] | Retained donor syntax with context, then consumer or instance-local typed facts | Grammar may be shared across contexts. Substitution, evidence, canonical type interning and provenance still belong to each semantic materialisation |

The restricted source build-input contract is an existing early special case. `collect_source_build_config_contracts` in [header preparation][header-preparation] consumes a retained declaration shell and validates a single primitive default token or its dedicated rejection. It does not justify adding a general constant evaluator to graph discovery.

## Detailed findings

### F1. Nominal defaults still have repeated parser entry

`prepare_nominal_member_shells` calls `prepare_nominal_member_shell` with `SignatureDefaultMode::KeepAuthored`. `walk_stage_three_declarations` rebuilds a struct or choice shell when its ordered prerequisites have completed. The strict struct-member pass calls `unresolved_member_syntax_to_declarations` again with `FoldNow`. Modules with constant-dependent aliases can also visit a nominal during the earlier bounded alias walk. These paths are visible in [type resolution][type-resolution] and are sequenced by [environment construction][environment-builder].

`signature_member_to_declaration` in [functions][functions] calls `parse_signature_default_expression` for an authored default unless the mode is `DeferParameterDefaults`. `KeepAuthored` preserves an unfolded expression after parsing. It does not preserve a previous parse or skip grammar work. `parse_signature_default_expression` opens the canonical default range and invokes `create_expression_with_trailing_newline_policy`.

This establishes repeated parser entry for defaults whose nominal passes reach these calls. It does not establish one universal parse count for every default. Declaration kind, alias-prefix reachability, generic context and early failure affect the path. Replacing member shells also replaces their expression roots. The resulting store overlap and reclamation cost need measurement rather than an assumption about how long old nodes remain live.

The provisional work has a real consumer. `ParameterDefault::Authored` in [call validation][call-validation] carries a struct-field expression for omitted constructor arguments before strict completion. `resolve_call_arguments_with_type_policy` can consume it. Removing the early default parse requires a replacement for that constructor dependency, not just deleting a pass.

The candidate is one retained default expression route, one declared receiving boundary and one completion owner. Consumers should obtain default presence and readiness from that owner. Field types and capacity-dependent destinations may still need to complete before final normalisation or folding.

### F2. Body capture is a partial grammar parser with a range-only result

`capture_function_body_range_from_cursor` in [header dispatch][header-dispatch] recognises nested construct scopes, pending if/catch/loop blocks, inline-else continuation, match bodies, named regions and closer placement. It returns a `TokenRange`. The control structure it recognised is not retained for AST.

`collect_declaration_initializer_range` in [token scanning][token-scan] separately handles value-if, catch and loop boundaries, expression continuation, record pipes and nested constructs. It returns a range and shallow symbol references. These functions do more than count balanced delimiters, although they are not complete expression or body parsers.

Ordinary bodies then receive one full semantic body parse. The duplication is overlapping grammar recognition before that parse, not a claim that every ordinary body currently has two complete AST parses. A shared syntax producer should replace the corresponding capture grammar and later token parsing together. Caching a boundary while retaining both owners would leave the central duplication.

These routines also own specific closer, EOF and layout diagnostics. Earlier complete syntax preparation may change which error wins against provider binding or declaration-order errors. The accepted policy requires deterministic ordering, useful original spans and clear explanations of the rejected rule. Exact precedence at changed producer boundaries and the interaction between failed syntax preparation and structural discovery remain investigation work.

### F3. Const dependency scans discard usable local syntax

`add_constant_initializer_dependencies` in [constant dependencies][constant-dependencies] uses retained references for ordinary constant headers. For a const function it reads the body range, calls `collect_scanned_symbol_references`, then calls `collect_body_local_binding_names` to remove parameter and local spellings. It also scans parameter default ranges. The temporary reference vector is consumed for dependency classification rather than retained as syntax.

`collect_body_local_binding_names` in [token scanning][token-scan] combines several mechanisms. `collect_binding_target_names` calls the real shared `parse_binding_target_syntax` using temporary span builders, retains the consumed length and declaration predicate and discards the target syntax. `collect_bar_bindings` and `collect_match_payload_names` recognise selected capture forms through token patterns.

The later owners still parse those constructs. `parse_declaration_syntax` is called from [local declarations][local-declarations]. [Body symbol dispatch][body-symbol] also performs a speculative target parse. [Loop headers][loop-headers] and [choice patterns][choice-patterns] parse their own binding or capture syntax before semantic checking.

This is repeated use of a shared target grammar plus additional feature-specific scans. It is not a second independent implementation of every declaration rule. The deletion target is the throwaway processing and specialised guesses once the common syntax owner retains their result.

Reference extraction and lexical structure can precede providers. Classification against file visibility and exact semantic targets cannot always do so. Retained occurrences need scope identity and declaration/use position. The semantic catalogue explains why no-shadowing alone does not make a whole-body spelling set a general lexical resolver.

### F4. Smaller handoffs lose attachment or boundary information

`PendingSourceDirectiveRun` in [file parsing][file-parser] contains parsed annotations. If its target is an executable entry-root statement, `record_pending_run_for_statement` records the authored source range into the start body. The parsed attachment is not the statement parser's input. AST reparses that statement attachment. A common statement-syntax owner can retain it and remove this exception without changing header directive ownership.

`create_expression_until_with_policy` in [expression parsing][expression-parsing] scans for a top-level stop token, records the endpoint, resets the cursor and invokes the expression parser inside the narrowed window. This is a bounded boundary scan with a legitimate parent-delimiter contract, not a complete competing expression parser. Retained expression structure can supply that endpoint once the grammar owner moves.

`collect_member_default_range` in [signature syntax][signature-syntax] is another narrow nesting scan. It already avoids copying tokens. It should disappear only when its caller obtains the same boundary from the adopted expression syntax owner. Adding an extra boundary cache while every old scan remains would not complete the consolidation.

### F5. Phase 5 already separates important contracts and completion

`prepare_const_signature_shapes` in [function signatures][function-signatures] publishes a const callable's exact type contract when named types and capacities are available. It uses `DeferParameterDefaults`, records unresolved type prerequisites and retains pending receiver identity. `publish_const_signature_shapes_after` reconsiders the rows waiting on a newly completed prerequisite.

`prepare_const_parameter_defaults` parses an authored default only when its `pending_defaults` entry has no typed root. A later visit reuses the retained root. `publish_const_parameter_defaults` removes that root, completes required const calls and folds it in the declaring scope. The report therefore does not classify Phase 5 const parameter defaults as the nominal-default reparsing in F1.

`ResolvedConstantHeader::Pending` in [constant resolution][constant-resolution] likewise retains a typed declaration and its dependencies. `resolve_constant_header` completes the existing initializer when given a pending declaration. It does not reopen the initializer range on that path.

`ConstDeclarationSchedule` in [the scheduler][const-schedule] already has a heap `Vec<Visit>`, explicit `Resolve`, `FinishDefaults` and `PublishConstant` steps and active/complete state. `resume_after` and `require` extend this stack. A proposal to add a heap declaration scheduler would duplicate existing machinery. This survey has not established a current recursive parser-entry path caused by this scheduler. Any remaining stack-depth concern needs a specific call chain or reproduction.

The generalisation opportunity is to carry the same distinction into shared declaration preparation. Parsed names and nominal shape, bound identities, exact signature types, default presence and completed default values are different facts. Existing `ParsedTypeRef` should be bound rather than reparsed. A pending capacity should remain explicit instead of being mistaken for the provisional growable collection shape or the fallback `NONE` type used by current member scaffolding. The existing type resolver and completion machinery remain the owners of exact types.

### F6. Generic and provider body reuse needs a syntax boundary

`validate_generic_function_body` in [generic body rules][generic-validation] enters `function_body_to_ast` for generic validation. `emit_generic_function_instance` in [module emission][emitter] creates a cursor from the retained body, substitutes the signature, constructs the concrete context and enters the body parser again. These semantic contexts are distinct. Removing repeated grammar does not remove instance substitution, numeric construction, trait evidence or final validation.

`materialise_const_executable` in [const materialisation][const-materialisation] also parses retained provider syntax into consumer-local expression, type and value stores. The surrounding materialisation path selects reachable rows and reuses already materialised functions. Preserve that deduplication. Repeated references are not evidence that every import repeats every provider body.

The candidate is immutable syntax that each context can consume through the common semantic builder. Donor-local `TypeId`, `ExprId` and executable indexes cannot become portable identities by retaining the donor AST. Nor does this finding require a new portable typed const-executable format. Frozen source identities, Stage 0 resolution facts and declaration provenance remain part of the materialisation handoff. Provider replay currently suppresses duplicate authored warnings and treats an invalid published body as an infrastructure failure, which a replacement must account for.

Template syntax belongs in the same inventory. TIR is already the template semantic owner. Earlier grammar should feed it rather than create another template evaluator. The catalogue records the remaining semantic distinctions.

### F7. Early binding does not require inventing identity from scratch

`Header.declaration_path` exists before sorting. `build_module_symbols` in [symbol collection][symbol-collection] builds order-independent path and name tables during preparation and moves clause, selection and occurrence tables into their module owner.

`DeclarationId`, by contrast, is documented and assigned as a dense identity in final Stage 3 order. `build_sorted_declarations` in [module symbols][module-symbols] enumerates sorted headers, assigns the next semantic declaration ID and records the separate header index. Some header kinds have no ordered semantic declaration row.

Earlier occurrence binding needs a stable declaration reference. A canonical module-local `PathId` can already provide it after aggregation. Moving dense `DeclarationId` assignment earlier is a possible representation improvement, not a prerequisite for every binding improvement. If adopted, keep schedule order separate and justify the additional handoff or remap work. Neither identity substitutes for cross-module semantic origins.

Phase 5 also retains concrete Stage 3 prerequisites for its const-method scheduler in `resolve_module_dependencies`. That is useful existing information to carry forward, not a missing generic dependency registry.

### F8. The actual parallel boundaries are explicit

`FrontendFilePrepareContext` in [pipeline][pipeline] contains source files, style directives and preparation options, without provider interfaces. `prepare_file_frontend_local` returns a preparation delta with its live span owner. `PreparedModuleInput` in [module input][module-input] carries prepared syntax, Stage 0 file-reference outcomes and identity tables into `run_semantic_stages` in [the module service][module-service], which binds before ordering and AST.

`prepare_module_file_chunks` in [module preparation][module-preparation] has `ParallelPerFile` and `ParallelChunked` strategies for fixed source sets. Workers use local string/path forks. `merge_file_preparation_chunks` sorts chunks, merges string then path domains, remaps retained outputs and freezes prepared path syntax before aggregation. New syntax should use that established ownership route.

Dynamic discovery has a serial path. `ModuleSyntaxDiscovery::prepare_source` directly calls frontend preparation and `retain_prepared_output` stores the result. [Prepared source slots][prepared-source] and the `MothPrepared` arm in `prepare_module_file_chunk` move discovered preparation into compilation. They prevent a second preparation of the same source in that lane.

`compile_module_waves_in_premerge_lane` in [canonical compilation][canonical-compilation] orders ready modules by `ModuleId` and compiles and publishes them serially. Its stated implementation reason is that duplicate generated requests materialise once through the publication owner. This is distinct from the provider DAG and from per-source parsing. Earlier syntax work can run ahead of provider readiness without partial provider interfaces or a change to that publication owner.

More work in a function called preparation does not itself add parallel execution. Dynamic discovery would need explicit admission batches and deterministic deltas. Changes to semantic publication would need separate reasoning about generated work. Neither is required to prove that a shared syntax handoff deletes later processing.

Final source identity, the last span producer, expression-store lifetime and immutable publication are separate boundaries. Workers return live span owners even for diagnosed or discarded output. Earlier parsing must preserve that failure handoff. Measuring retained syntax also means measuring its overlap with tokens, pending typed fragments, completed expressions, remaps and destruction.

### F9. Two bounded cleanups remain independent

`collect_declaration_initializer_range` in [token scanning][token-scan] appends a `ScannedToken` for every token to a temporary vector. Within that function, consumers inspect the last tag or whether the accumulated entries are all newlines. Both successful return paths collect references from the canonical source range instead of that vector. The vector can be replaced by the scalar state those checks use. The surrounding grammar and reference traversal remain until their own replacement.

`visit_node` in [module dependencies][module-dependencies] borrows the owning graph and pushes `header.clone()` into the sorted result. Sorting can record paths or indices and then move the original headers after traversal. This removes complete shell copies without changing when `DeclarationId` is assigned.

These are source-confirmed copy opportunities. Their performance importance is unknown. They should not become new frameworks or displace the shared ownership investigation.

### F10. Accepted semantics need retained diagnostic provenance

This follow-up inspected unchanged implementation at 40e9c8101bc2f6697b1ad8ca807af973a803a645 after the owner accepted D1/D2 and required helpful rejection diagnostics. The following observations are source evidence, not executed diagnostic results.

The unknown-value constructor in [name diagnostics][name-diagnostics] stores a name and optional namespace guidance, without a typed local-activation reason or related declaration site. [Scope lookup][scope-lookup] is its ordinary producer. It remains the correct fallback for an unknown spelling. A richer before-declaration or out-of-scope explanation requires retained evidence of a relevant lexical declaration, not a spelling match from an unrelated scope.

Collision construction already retains the authored conflicting declaration or import alias. The [label renderer][label-renderer] currently calls it previous declaration here, which is inaccurate for a local colliding with a later file declaration. Neutral conflicting-declaration wording can serve both source orders through the existing family.

Required const calls have a more substantial evidence gap. [Required-call collection][required-calls] returns deduplicated declaration paths. That handoff drops the call occurrence and the reason the fact is needed. Body and parameter-default references also join one enclosing declaration in [constant dependencies][constant-dependencies], and [the scheduler][const-schedule] tracks active declarations. These boundaries cannot distinguish an accepted independent part of an active declaration from a genuine unfinished-default cycle by wording alone.

The [circular-dependency family][cycle-diagnostics] stores a declaration path and generic participant labels. Its [renderer][cycle-renderer] gives a generic circular-dependency message. Accepted D2 needs the required fact and authored edge provenance alongside the existing completion work, so a diagnostic can identify the omitted argument, capacity reference or body call that closes the actual cycle. Reuse current expression/source identities and diagnostic storage. This does not require another global dependency database.

Existing tests already cover later file-visible collisions in [body_local_file_visible_names_rejected][case-file-visible], a closed child's failed read in [diagnostic_closed_entry_blocks_keep_scope_errors][case-closed-child] and earlier handler children followed by a later parent binding in [catch_handler_binding_scoped_to_handler][case-handler-scope]. The ordinary [namespace-guidance case][case-unknown-namespace] must retain its current explanation when no lexical relation is established.

The [mutual-function cycle expectation][case-mutual-cycle] and [qualified-default cycle expectation][case-default-cycle] each require two MOTH-RULE-0033 reports. The [qualified-function cycle expectation][case-qualified-cycle] permits extras. A change to one representative cause per failed dependency group therefore needs deliberate expectation updates while preserving independent errors. Existing [label-family tests][label-tests] can assert exact label multiplicity. The integration schema checks secondary occurrences but has no separate secondary-label-count assertion.

## Existing mechanisms to preserve

The baseline already retains canonical tokens, shared top-level declaration/type grammar, source-kind adapter results and qualified targets. `PreparedSourceSlots` provides one canonical output slot per source and validates complete aggregation. MTF and Markdown feed ordinary synthetic constants rather than separate semantic pipelines.

`collect_qualified_references` avoids revisiting overlapping ranges. `push_const_required_expression_ranges` is the shared eligibility policy used by reference and content-ordering consumers. Dense path classification and immediate export-operand exclusion remain narrow structural operations. Their work is not automatically redundant because AST later checks an expression. Ordinary static branches and malformed surrounding syntax can still contain graph-relevant paths. [Qualified references][qualified-references] [Ordering hints][ordering-hints]

`bind_qualified_reference_occurrences` resolves selections through the ordinary selection owner, caches repeated selections within a file and publishes final targets keyed by source/path occurrence. `provider_semantics_registered` ensures each provider's closed semantic tables are installed once. Replacing those with repeated AST lookups would reverse an existing improvement. [Binding builder][binding-builder]

Numeric continuations, retained argument routing and Phase 5 typed-root resumption already carry semantic work forward. They are useful consumers and patterns for the proposed boundary. Their module-local types and expression IDs mean they are not provider-independent syntax records.

## Deletion ledger

These are candidate deletion obligations. An experiment succeeds only when its replacement serves the real consumers and removes the superseded path. Priority describes the investigation, not measured cost.

| Priority and owner | Replacement fact | Work to remove | Work that remains |
| --- | --- | --- | --- |
| High, nominal defaults | One declaration-owned default syntax and completion result | Repeated default parser entry and member rebuilding solely to refresh defaults | Declared receiving type, constructor readiness, warnings and final value validation |
| High, body syntax | Authored statement, expression, scope and binding structure | Migrated body-capture grammar and later token parsing | Contextual typing, evidence, numeric completion and body validation |
| High, const references | Bound lexical occurrences from common syntax | Const-only local-name scans, throwaway target parsing and capture guesses | Provider/local target classification and legitimate dependency edges |
| Medium, type uses | Bound named type and capacity references with explicit pending requirements | Repeated textual binding and reconstruction solely to refresh readiness | Canonical interning, alias/capacity completion and generic substitution |
| Medium, expression boundaries | Authoritative syntax endpoints | Migrated scan-reset-parse boundary walks | Parent delimiter ownership and useful malformed-input diagnostics |
| Medium, statement directives | Retained directive run and target attachment | Entry directive token rerouting followed by repeated attachment parsing | Directive-specific semantic checks and operand evaluation |
| Medium, materialisation | Reusable syntax with correct declaring context | Repeated grammar processing in adopted generic/provider paths | Per-instance and consumer semantic construction, deduplication and provenance |
| Low, initializer scratch | Previous tag and seen-non-newline state | The temporary `ScannedToken` vector | Current boundary grammar until its larger replacement |
| Low, topological sorting | An order of existing paths or indices | Full `Header` clones during DFS | Edge ordering, cycle diagnostics and final movement into the consumer |

There is no deletion obligation for repeated Phase 5 const-default parsing because that is not the current path. Preserve retained roots, pending default presence, exact typed callees and the explicit scheduler while evaluating their wider use.

## What the investigation still has to establish

| Question | Source survey result | Missing evidence |
| --- | --- | --- |
| Which repeated operations exist? | Named parser calls, discarded capture syntax, nominal rebuilds and copies are traced above | Instrumented frequency across representative and malformed sources |
| What is the smallest useful syntax representation? | Existing source owners and consumers identify the handoff requirements | A bounded replacement that deletes a complete path without a second grammar owner |
| Which exact dependencies can be known earlier? | Names and nominal shapes precede many exact type/value requirements. Phase 5 already records some prerequisites | Computed receivers, generic/closure compatibility and any remaining semantic-demand cases |
| Does default consolidation preserve construction? | Provisional authored defaults have a confirmed constructor consumer | Behavioural checks for omitted defaults, capacities, aliases, const calls and declaring scope |
| Does earlier work improve compilation? | Potential serial work and retained copies are identified | One-worker and parallel wall time, actual worker utilisation and peak live memory |
| Can diagnostic ordering change usefully? | Body capture and graph discovery have identifiable current owners. Deterministic helpful diagnostics are an accepted requirement | Exact producer precedence and malformed-source comparison |
| Does a stack-depth problem remain? | The declaration scheduler is already heap-based and typed roots resume without token replay | A specific remaining call chain or executable witness before designing another mechanism |

The pre-syntax investigation plan owned its experiments, acceptance cases and Slice review. This report supplies the source evidence and deletion targets. [Task 6](#task-6-closure) records the decisions on the remaining experiments. The semantic rules catalogue supplies the language proofs and compatibility limits.

### Recorded Phase 5 capacity witness

The Phase 5 handoff recorded `MOTH-RULE-0047` at `size_b` for the following acyclic program. The required result is a successful build whose page renders `2`. This is the exact primary handoff program, not a reproduction executed during this survey.

Save it as `tmp/phase5-capacity-chain.moth` from the repository root:

```moth
Point = |value I32|

capacity_a #I32 = calculate()
capacity_b #I32 = 2

calculate #|| -> I32:
    items {2 I32} = {1, 2}
    return Point(1).size_b(items)
;

size_a #|this Point, items {capacity_a I32}| -> I32:
    return items.length()
;

size_b #|this Point, items {capacity_b I32}| -> I32:
    return items.length()
;

~[:[capacity_a]]
```

The selected dependency is `capacity_a -> calculate -> size_b signature -> capacity_b`. Preparing the unrelated `size_a` signature introduces a dependency on `capacity_a` that this call does not require.

With the repository toolchain available, run these commands from the repository root after creating the file. The first checks the diagnostic. After the implementation accepts the program, the second emits the HTML page whose rendered output should be inspected:

```sh
cargo run --quiet -p moth-cli --bin moth -- check tmp/phase5-capacity-chain.moth --terse
cargo run --quiet -p moth-cli --bin moth -- build tmp/phase5-capacity-chain.moth --release
```

These forms follow the current [CLI argument parser][cli] and [compiler invocation guidance](../../developer-docs/style-guide/validation.mtf). They do not depend on extracting source from another plan.

A proposed true-cycle control is to save a copy as `tmp/phase5-capacity-cycle.moth` and change only the call inside `calculate` to `Point(1).size_a(items)`. Keep both method declarations unchanged. Its dependency returns through the selected signature to `capacity_a`, so it should be rejected as a cycle. The handoff records `MOTH-RULE-0033` for a selected-signature cycle. This exact variant was not executed during this review and is a proposed acceptance case, not a fresh observation.

## Executable baseline

The clean checkout of the investigation plan at `13ea25d608a2be8f678a109bd2089d2a4f7e108a` was the tested tree. It differs from the Phase 5 implementation baseline `5ead3f849908de5c4627347576f0d5a7ec3ae490` by ten documentation files. The compiler source, test fixtures and toolchain and package configuration are identical. Runs used the locked default-feature Cargo dev profile on x86_64 Linux with Rust 1.99.0 (`b940084d7eb6a299eb4bfeb8e34901bc051e7ac4`, LLVM 23.1.1), Cargo 1.99.0, Clippy 0.1.99 and rustfmt 1.10.0-stable. Cargo used the checkout's four-job default, with Rayon at its host default. The first command used the installed Node 24.22.3. The remaining runner checks used the repository's Node 24.21.0 pin.

```sh
cargo run --locked --quiet -p moth-cli --bin moth -- tests --case struct_default_pending_constructor_success --backend html --terse
target/debug/moth tests --case <case-id> --backend html --terse
target/debug/moth tests --list --tag const --tag receivers
target/debug/moth tests --tag const --tag receivers --backend html --terse
target/debug/moth check <probe> --terse
target/debug/moth check <probe>
cargo test --locked -p moth --lib alias_chain_through_a_capacity_constant_resolves_to_the_folded_capacity
cargo test --locked -p moth --lib --features benchmark_counters numeric_shape_pinning_visits_shared_nodes_once_per_traversal
```

The first command selected one case and passed its exact HTML rendered-output assertion, `struct_default_pending_constructor x=1 y=2`. The pinned Node rerun also passed. Each of the 31 singleton commands below selected one case and passed its checked-in assertions. The intersected `const` and `receivers` tags listed and passed 26 cases, which overlap the singleton list.

| Boundary | Singleton cases passed |
| --- | --- |
| Scope and reservation | `scope_semantics`, `static_if_branch_scope_preserved`, `const_function_parameter_top_level_collision_rejected`, `body_local_file_visible_names_rejected`, `diagnostic_closed_entry_blocks_keep_scope_errors`, `catch_handler_binding_scoped_to_handler`, `unknown_value_unique_namespace_guidance_rejected` |
| Constant order and declaration defaults | `constant_same_file_forward_reference_rejected`, `constant_self_reference_rejected`, `const_function_forward_reference_success`, `struct_default_pending_constructor_success`, `struct_default_forward_constant_reference_success`, `const_function_default_call_success`, `cast_struct_field_default_builtin_cast_success` |
| Aliases and receiving context | `fixed_collection_alias_success`, `trait_requirement_capacity_alias_success`, `type_alias_capacity_constant_overflow_rejected`, `generic_numeric_signature_late_receivers_runtime`, `numeric_known_shape_shared_pair_runtime` |
| Selected receivers and provider context | `const_receiver_same_name_order`, `const_receiver_signature_cycle`, `const_receiver_carried_import_success`, `const_receiver_provider_private_constant`, `const_receiver_template_sites` |
| Rejection causes and recovery | `const_function_self_cycle_rejected`, `const_function_mutual_cycle_rejected`, `const_function_qualified_cycle_rejected`, `qe_qualified_default_cycle_rejected`, `const_receiver_initializer_cycle`, `diagnostic_quality_test`, `diagnostic_recovery_independent_bodies` |

The filtered alias-chain and numeric shape-pinning Rust commands each selected one test and passed. An initial numeric run without `benchmark_counters` selected zero because the test is feature-gated.

### Capacity and scope probes

`check --terse` recorded codes and primary starts. Plain `check` confirmed the highlighted token text and ordered related sites. Values for the passing probes came from the same Moth runner using `rendered_output_exact` in isolated temporary fixtures.

For the rendering checks, place the passing capacity control and D1 examples 3 and 5 in separate `tests/cases/<id>/input/@entry.moth` files under a temporary suite root. For D1, append `observed = reuse_after_child(false)` or `observed = siblings(true)`, respectively, and `~[:[observed]]`. Copy the `@config.moth` project setup from the provider-selection fixture linked below. Give each case an HTML success block with `warnings = "forbid"` and `rendered_output_exact` set to the value in the table, and tag all three `frontend-prep-baseline` in the scratch manifest. From that suite root, `<checkout>/target/debug/moth tests --tag frontend-prep-baseline --backend html --terse` passed 3/3.

| Probe | Observed baseline |
| --- | --- |
| Exact capacity witness above | Exit 1, `MOTH-RULE-0047` at `8:21` on `size_b`, with related method at `15:1`. This reproduces the handoff diagnostic. The accepted acyclic result is rendered `2`. |
| Passing capacity control, only `size_a`'s capacity changed to `capacity_b` | Exit 0, rendered `2`. `capacity_a` still calls `calculate`, which still selects `size_b`. |
| Selected capacity cycle, only the call changed to `size_a` | Exit 1, one `MOTH-RULE-0033` at `3:1` on `capacity_a`. Related declarations appear at `6:1` and `11:1` in that order. |
| D1.1. Read before a declaration | Exit 1, `MOTH-RULE-0034` at `2:18` on `value`. No later-declaration label. |
| D1.2. Read in the initialiser | Exit 1, `MOTH-RULE-0034` at `2:17` on `value`. No initialiser-specific explanation. |
| D1.3. Earlier child and later parent reuse | Exit 0. Rendering `reuse_after_child(false)` produced `2`. |
| D1.4. Already visible parent | Exit 1, `MOTH-RULE-0002` at `4:9` on the inner `value`, with related declaration at `2:5`. |
| D1.5. Sibling reuse | Exit 0. Rendering `siblings(true)` produced `1`. |
| D1.6. Later file declaration | Exit 1, `MOTH-RULE-0002` at `2:5` on `shared_value`, with the later declaration at `6:1` still labelled `previous declaration here`. |
| D1.7. Constant forward read | Exit 1, `MOTH-RULE-0053` at `1:16` on `later`. |
| D1.8. Escaping child name | Exit 1, `MOTH-RULE-0034` at `6:12` on `value`. No child-scope label. |

### Default demand and mixed diagnostic order

Both exact D2 definition pairs in the [semantic catalogue](frontend-preparation-semantic-rules.md#d2-default-demand-and-declaration-cycles) exited 1. Each emitted two `MOTH-RULE-0033` reports in order, at `5:1` on `make_default` with the related declaration at `1:1`, then at `1:1` on `select_value` with the related declaration at `5:1`. Appending `observed #I32 = select_value()` and a fragment rendering `observed` to each pair added a third report repeating `5:1`. The baseline gives neither pair an omitted-call witness. The accepted supplied case must render `1`. The accepted omitted case must report the actual default-completion cycle, with the omitted call and authored default in the witness.

The ordinary-body probe used this source. The invalid-field probe deleted `return second_missing_name` and appended the `Bad` declaration after a blank line. The provider probes copied the [provider-selection fixture](../../../tests/cases/provider_import_selected_symbol_missing_rejected/input) and replaced `io.line("unreachable")` with the entire two-body source below. The missing-path variant used the same directory contents without `module.js`.

```moth
unknown_name || -> I32:
    return missing_name
    return second_missing_name
;

malformed || -> I32:
    return (1 + )
;
```

| Mixed input | Observed order and independent control |
| --- | --- |
| Two ordinary bodies. First has `return missing_name` then another unknown name. Second has `return (1 + )`. | `MOTH-RULE-0034` at `2:12` on `missing_name`, then `MOTH-SYNTAX-0024` at `7:15` on `+`. No second primary from the first body. The isolated malformed body gave `MOTH-SYNTAX-0024` at `2:15`. |
| Ordinary unknown-name and malformed bodies followed by `Bad = \|value I32 = "wrong"\|` | Only `MOTH-TYPE-0001`, at `9:20` on `"wrong"`, with the field at `9:8`. The isolated declaration gave the same diagnostic at `1:20`. |
| Missing selected JS provider member, then both failing ordinary bodies | Only `MOTH-IMPORT-0005`, at `1:12` on `missing` in `@module.js missing`, matching the isolated provider control. |
| Missing physical `module.js`, then both failing ordinary bodies | Only `MOTH-IMPORT-0005`, at `1:1` on `@module.js`, matching the isolated missing-path control. |

## Declaration-default parser baseline

Task 1 measured the unchanged compiler path from checkpoint `53d3f4716a30c79b8392f7075969b3386fdb1358` with temporary observations. A counter and a trace ran immediately before the expression parser, after opening the canonical default range. The trace recorded the enclosing pass, source ID, half-open token range and receiving `TypeId`. Occurrences were grouped by source and range within each run. The receiving type was recorded separately so a provisional type could be distinguished from the completed one. Shell visits count calls to `prepare_nominal_member_shell`. Member conversions also include the strict pass, which bypasses that helper. Default fills use the existing call census.

```sh
cargo build --locked -p moth-cli --bin moth --features benchmark_counters
RAYON_NUM_THREADS=1 MOTH_COUNTERS=summary target/debug/moth check <probe> --terse
```

The build enabled `benchmark_counters` alone. The observations used the existing frontend counter activation and benchmark emitter. The generic `counter_observation!` macro requires timers as well and would have erased these observations in a counter-only build. The tracked pending-constructor input emitted six parser-entry counters and matching trace rows. The same source emitted zero counter and trace rows with counters off, or with `summary` on the ordinary binary. The zero-default control performed shell work and emitted zero parser entries. Candidate timing and memory comparisons are pending.

| Checked source | Authored occurrences reached | Parser entries by pass | Shell visits | Member conversions | Argument fills |
| --- | ---: | --- | ---: | ---: | --- |
| `Box` with two defaulted fields, runtime constructor, no module constant | 2 | 2 initial, 2 strict | 1 | 4 | 2 struct |
| `struct_default_pending_constructor_success`, including `val #= Box()` before `Box` | 2 | 2 initial, 2 ordered, 2 strict | 2 | 6 | 2 struct |
| Early `Box()` plus a constant-dependent fixed-capacity alias | 2 | 2 initial, 2 alias prefix, 2 ordered, 2 strict | 3 | 8 | 2 struct |
| `Buffer` field `items {capacity I32} = {}` | 1 | 1 initial, 1 ordered, 1 strict | 2 | 3 | 1 struct |
| One required `Box` field, supplied by the only constructor | 0 | 0 | 1 | 2 | 0 |
| Ordinary function `pick` with `value I32 = 7` | 1 | 1 ordinary signature pass | 0 | 0 | 1 function |
| Const-method `pick` with `value I32 = default_value()` | 1 | 1 retained const parameter | 2 | 3 | 1 receiver |
| `const_receiver_nominal_success`, including `Point.weighted` | 2 | 2 retained const parameter | 8 | 9 | 8 receiver |
| Runtime method with a default referring to a constant after two const bodies | 1 | 2 early runtime receiver attempts, 1 ordinary signature pass | 2 | 3 | 1 receiver |
| Invalid `Bad = \|value I32 = "wrong"\|` with a supplied constructor argument | 1 | 1 initial, which diagnosed `MOTH-TYPE-0001` | 1 | 1 | 0 |

For `struct_default_pending_constructor_success`, source 2 ranges `[15,16)` and `[21,22)` each entered all three passes. In the alias-prefix probe, `value #= Box()` and `Box = |x I32 = 1, y I32 = 2|` preceded `capacity #I32 = 2` and `Items as {capacity I32}`. Its two ranges `[14,15)` and `[19,20)` each entered all four passes. In the `Buffer` probe, the one range `[16,18)` entered with `TypeId(20)` initially and `TypeId(52)` in both later passes, consistent with the provisional collection shape becoming a fixed-capacity type. These IDs are meaningful within each run. The const-method probe calls `Point(1).pick()` from a constant. Its `pick` returns `value + this.x` and `default_value` returns `7`. A free const function with an authored default and no local const receiver instead used the eager signature path on this baseline.

The default-heavy controls used `observed #= Box000()` followed by 16, 64 or 256 declarations of the form `Box000 = |x I32 = 1, y I32 = 2|`, incrementing the name, and a fragment rendering `observed.x` and `observed.y`. Parser entries were 96, 384 and 1,536, respectively, split equally across initial, ordered and strict passes. Member conversions matched those totals. Shell visits were 32, 128 and 512. Only two constructor arguments were filled in each run.

The ordinary CLI also passed 11 singleton controls with Node 24.21.0. The case IDs were `choice_payload_field_default_rejected`, `optional_default_invalid_struct`, `optional_present_defaults_boundaries`, `struct_constructor_named_args_default_skip`, `fixed_collection_struct_field_default_success`, `generic_struct_facade_constructor_named_default_success`, `const_receiver_nominal_success`, `const_function_parameter_default_forward_dependency_success`, `cast_function_parameter_default_builtin_cast_success`, `cast_struct_field_default_builtin_cast_success` and `template_unclosed_field_default_rejected`.

### Uninstrumented timing reference

The clean tree at `3c4cdd0ae7cd5114b7dc486271d417d2c473316d` supplied an ordinary release CLI. Cargo and Rust were both 1.99.0 (`rustc` commit `b940084d7eb6a299eb4bfeb8e34901bc051e7ac4`), with the lockfile and repository release profile (optimisation level 3, fat LTO, one codegen unit). No Rust flag overrides were present. The Cargo fingerprints recorded empty feature lists for both `moth-cli` and `moth`. The standard suites require timers and select manifest cases. The existing `moth check` command can run these generated files directly with the standard suite's cadence of one warmup and ten measured checks per case.

Run from the repository root with the pinned toolchain. The generator produces the same bytes as the earlier counter-only scaling inputs. Each file has one early constructor and two defaults per struct. Only the declaration count varies.

```sh
set -eu
cargo build --locked --release -p moth-cli --bin moth
root=tmp/frontend-prep-reference
mkdir -p "$root/inputs" "$root/runs"
cp target/release/moth "$root/moth-release-3c4cdd0ae"
python3 - <<'PY'
from pathlib import Path

inputs = Path('tmp/frontend-prep-reference/inputs')
for count in (16, 64, 256):
    body = ''.join(f'Box{i:03d} = |x I32 = 1, y I32 = 2|\n' for i in range(count))
    (inputs / f'scale-{count:03d}.moth').write_bytes(
        ('observed #= Box000()\n' + body + '~[:[observed.x],[observed.y]]\n').encode('ascii')
    )
PY
for batch in 1 2 3 4 5; do
    taskset --cpu-list 2 env -u MOTH_BENCH_STATUS LC_ALL=C NO_COLOR=1 \
        RAYON_NUM_THREADS=1 MOTH_TIMERS=off MOTH_COUNTERS=off \
        bash -e -s -- "$batch" <<'SH'
root=tmp/frontend-prep-reference
moth="$root/moth-release-3c4cdd0ae"
TIMEFORMAT='%R'
for size in 016 064 256; do
    input="$root/inputs/scale-$size.moth"
    prefix="$root/runs/$1-$size"
    "$moth" check "$input" --terse > "$prefix-warmup.log" 2> "$prefix-warmup.err"
    for sample in {1..10}; do
        { time "$moth" check "$input" --terse > "$prefix-$sample.log" 2> "$prefix-$sample.err"; } \
            2> "$prefix-$sample.seconds"
    done
done
SH
done
```

The run used Bash 5.2.37 on the same x86_64 Linux Cloud instance (AMD EPYC 9V74, Linux 6.18.64, four-CPU cgroup quota). All processes in each batch were pinned to CPU 2 with one Rayon worker. File caches were left in place across checks. The release build finished before sampling, and the cgroup throttle counters stayed constant during the run. The logs and binary hashes are under `tmp/frontend-prep-reference`.

Every warmup and measured check exited successfully with zero errors and warnings. The headline values are medians of the five batch medians in milliseconds. Moth's `Done in` line measures the check from service entry through diagnostic counting. Bash `time` also includes process startup and exit, with one-millisecond resolution.

| Structs | Measured checks | Moth check median | Check batch-median range | Process wall median | Wall batch-median range |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 16 | 50 | 2.32 ms | 2.27-2.50 ms | 3.0 ms | 3.0-4.0 ms |
| 64 | 50 | 3.06 ms | 2.94-3.11 ms | 4.0 ms | 4.0-4.0 ms |
| 256 | 50 | 6.28 ms | 5.97-6.43 ms | 7.5 ms | 7.0-8.0 ms |

The Moth batch medians span roughly 6-10% of the reference median at each size. Process wall time is coarser at these durations. Use the results to size the later comparison. To assess a 5% movement, interleave fresh baseline and candidate checks on the same host with identical inputs and settings, and quantify paired variation before drawing a conclusion.

### Completion boundary to resolve

The initial pass supplies a real early consumer. Local ordering currently adds no edge from a constructor-like reference to its nominal declaration. The early `Box()` case fills both omitted slots from `ParameterDefault::Authored` before the ordered nominal visit. A later visit can change a default's receiving type or which declaration values it can resolve. Reusing the early typed root requires more evidence than equal receiving type IDs. The compiler validates authored defaults even when the caller supplies the slot. The invalid `Bad(2)` control failed during the initial pass.

Replacing the literal default with `Box = |n I32 = width|` and appending `width #= 3` made `value #= Box()` fail at `1:7` on `#`, with `MOTH-RULE-0053` and an unresolved constant message. Putting `width #I32 = 3` before the constructor still produced `MOTH-RULE-0053`, now at `3:16` on the default's `width`, with a nonconstant-field message. The runtime-constructor control with the forward field default passed.

The existing callable `PendingConst` binder can skip a slot. The struct finisher consumes validated arguments by zipping them with the field sequence, so direct reuse would shift a later supplied operand into the wrong slot. The existing declaration scheduler also activates only in modules with local const receivers. The literal early-`Box()` control has none. An extension must preserve slot identity and authored operand order, use the existing completion scheduler for omitted fields even without a receiver, and complete every authored default for final publication.

The [Custom Types implementation plan](https://github.com/nyejames/moth/blob/bab6641b8557e9e1dac95a204690c9aa58d8477d/docs/roadmap/plans/custom-types-implementation-plan.md) preserves an early scaffold wherever ordering still needs it. A replacement must carry authored presence separately from effective completion, so future declaration-owned inline defaults can complete children before parents and report the exact missing descendant path. Folded content can be shared as data, with fresh graph materialisation for each application and sharing preserved inside that application.

### Bounded scheduler discovery

The approved direction is to extend the existing heap scheduler. Normal checks used compiler checkpoint `0ac15684d60e860613230fe61b77f3980e55c23c`. The [early-constructor fixture](../../../tests/cases/struct_default_pending_constructor_success/input/@entry.moth) now asserts that `Box(z = 30, y = 20)` supplies `1,20,30` and a fully supplied neighbour yields `70,80,90`, with both calls before the nominal declaration and no local const receiver. Changing the asserted `omitted.y` to `21` in a scratch copy caused an uncaught assertion failure. The existing `const_function_stale_constructor_operand_rejected` control verifies written order separately. It reports an invalidated reference when the first written operand is routed to the second declared field and held across a subsequent write. Adding an omitted leading field in a scratch variant still produced `MOTH-BORROW-0010` at `5:14`, with acquisition at `5:27` and the invalidating write at `5:54`.

An early constructor can reach a nominal whose exact member type is still waiting on a value. Both `observed #= Buffer()` and `observed #= Buffer(items = {1, 2})` passed when followed by `capacity #I32 = 4` and `Buffer = |items {capacity I32} = {}|`. An HTML fragment rendered `observed.items.length()` as `0` and `2`, respectively. The saved counter-only executable from the declaration-default measurement recorded three parser entries for the one authored default range in each program. The initial shell used provisional `TypeId(20)`, and the ordered and strict passes used `TypeId(52)` after capacity resolution. The omitted call filled one slot. The supplied call filled zero. A separate fresh-default control made two `Box()` values from `Box = |items {I32} = {1}|`, pushed `2` into the first and rendered the two lengths as `2,1`.

The [struct constructor](../../../src/compiler_frontend/ast/expressions/struct_instance.rs) uses member expectations while parsing supplied operands, before the finisher can register an omitted slot. A scheduler step after argument validation cannot establish the exact receiving contract for those early calls. The completion path needs an exact member contract before argument typing, or a separately approved argument continuation. It also needs a typed omission that survives nested constructors and early const bodies until the existing expression walker can complete it. The current typed dependency walker carries const callees, and the alias prefix can stop while demand work is active. A whole-nominal dependency would additionally wait on unused defaults.

Both D2 witnesses with a call from `observed` still emitted the same three `MOTH-RULE-0033` diagnostics. Stage 3 combines callable defaults and executable body references before sorting, so access to the AST scheduler comes too late to distinguish the pair. Those graphs need separate body and default facts with authored demand evidence. Authored-default validation remains observable when all slots are supplied. `supplied #= Box(x = 5)` followed by `Box = |x I32 = "wrong"|` emitted `MOTH-TYPE-0001` at `2:16`. In a separate mixed probe, the invalid field default was diagnosed before `broken #I32 = unknown_constant`. The isolated constant produced `MOTH-RULE-0034` at `1:15`. Moving default validation to the end of the ordered walk can change that precedence.

The owner approved bringing forward the exact member types and the typed constructor handoff from Task 2. The next discovery checkpoint tested whether those types could be published independently of struct default parsing.

### Exact struct member readiness

The worktree and remote feature ref began at `d5b1cd59ccb8babed06c32f6d12b428260bddda0`. Ordinary tests ran via the pinned Rust 1.99.0 toolchain with Node 24.21.0. All five HTML singletons passed with one case selected each: `struct_default_pending_constructor_success`, `const_function_stale_constructor_operand_rejected`, `qe_qualified_constructors`, `qe_qualified_default_cycle_rejected` and `const_function_mutual_cycle_rejected`.

The following supplied-operand probe isolates the receiving type. Both constants needed for typing are ready before the call. There is no authored default and no local const receiver.

```moth
capacity #I32 = 2
input #{2 U16} = {65535}
observed #= Buffer(items = input)
Buffer = |items {capacity U16}|
value {2 U16} = observed.items
~[:[value.get(0) catch then 0]]
```

Running `target/debug/moth check <file> --terse` produced `MOTH-TYPE-0001` at `3:28`, expecting growable `{U16}` and finding fixed `{2 U16}`. Moving only the `observed` declaration immediately below `Buffer` passed and rendered `65535`. With `input #{2 I32} = {7}`, the call second, `capacity #I32 = 2` third and `Buffer = |items {capacity I32} = {}|` fourth, the early call failed with the same code at `2:28`, expecting `{I32}` and finding `{2 I32}`. The later capacity is legal at the field annotation.

A separate probe used `observed #= Buffer(items = {1, 2, 3})` followed by `capacity #I32 = 2` and `Buffer = |items {capacity I32}|`. It rendered `observed.items.length()` as `3`. Moving the call immediately below `Buffer` yielded `MOTH-TYPE-0001` at `3:28`, expecting `{2 I32}` and finding `{I32}`. The successful HTML probes used the standard empty HTML project config and exact rendered matches. The same scratch suite also rechecked the early supplied and omitted fixed-capacity calls (`2` and `0`), named-slot values and fresh collection materialisation. Six cases were selected and all matched.

Moving the `Buffer(items = {1, 2})` call after the nominal in the capacity-four control also reported `MOTH-TYPE-0001` at `3:28`, expecting `{4 I32}` and finding `{I32}`. The matching ordered `Buffer()` check passed. The early success of the raw literal therefore does not show that the current exact constructor admits it. A pretyped fixed operand is the positive control for exact identity. Making a bare literal directly construct a fixed field value is a separate contextual-typing change and would need consistent tests on both sides of the declaration. The fixed collection authority forbids implicit conversion between typed growable and fixed values. [Fixed collections](../../docs/collections/fixed-collections.mtf)

Default parsing can consume these receiving types before the declaration scheduler starts. This probe isolates the constructor in a bare authored field default.

```moth
capacity #I32 = 2
Envelope = |ordinary Buffer = Buffer(items = {7})|
Buffer = |items {capacity I32}|
record #= Envelope()
~[:[record.ordinary.items.length()]]
```

The saved Task 1 counter-only executable ran with `MOTH_COUNTERS=summary` and no timers. It entered the canonical range of `Envelope.ordinary` twice, both at source 2, tokens `13..21`, with receiving `TypeId(19)` for the default itself. The first entry, `initial_nominal_shell`, got past the nested constructor. The second, `ordered_nominal_rebuild`, produced `MOTH-TYPE-0001` at `2:46`, expecting `{2 I32}` and finding `{I32}`. There was no strict entry and zero default fills on this failing input. By comparison, the successful early omitted and supplied fixed-capacity controls each entered their one authored default three times, in the initial, ordered and strict passes, and recorded one and zero fills respectively. These are baseline parser entries and fill counts. No optimized candidate was measured.

The existing dependency scan binds bare constructor-shaped occurrences in constants and const callables. It does not scan bare constructors in ordinary and struct defaults. The existing required-expression range walk reaches those defaults and already collects expression-qualified selections such as `@types Buffer(...)`. A candidate can reuse that owner for constructor occurrences if each one retains its enclosing authored default slot and binding. This provenance matters because a supplied slot should not demand a constructor nested in its unused default. By contrast, imported constructors already have exact projected member types. Keep choice payload demand separate until a selected variant can identify which contracts are needed.

Following the ordinary nominal graph node would also demand qualified and content-source dependencies of its authored defaults. In a scratch copy of `qe_qualified_default_cycle_rejected`, the default was changed to `title String = @settings title.title` and the call to `title #Resource = Resource(title = "given")`. The supplied form still reported two `MOTH-RULE-0033` diagnostics, at `settings.moth:3:1` and `card.moth:5:30`. The dependency under test would let the default read the supplied string after the call. The existing Stage 3 graph rejects this input before AST construction. A prototype that reaches this case must separate the existing qualified and content-source struct-default edges by authored field. The pending callable Stage 3 split remains separate, and its supplied and omitted D2 witnesses still each report three cycle diagnostics.

The isolated field-type approach would leave the initial default parser consuming incomplete contracts, or leave it producing roots typed before the exact contract existed. Combining member readiness with declaration-owned struct default completion gives one proposed deletion boundary. A bounded extension of the existing scheduler would request just the canonical member types and their bound alias and capacity prerequisites, then complete only the omitted default slots needed by the call. The prototype would validate every remaining authored default before publication and replace the repeated initial, ordered and strict struct default parses with one completion path. This route can change error precedence. The mixed constant/default probe still reports the invalid field default at `2:20` before the unknown constant, and the independent body-error pair still reports `MOTH-RULE-0034` at `2:12` before `MOTH-SYNTAX-0024` at `7:15`. Test those boundaries if the combined prototype is approved. The selected-signature capacity cycle still reports `MOTH-RULE-0033` at `3:1`.

### Combined struct completion experiment

The owner selected the existing exact field rules for early and late constructors. A pretyped fixed value is the positive control, and a raw brace argument that produces a growable value must fail both before and after the nominal. Future bracket literals have their own accepted rule for receiving a fixed type when a fresh literal can prove its capacity. This experiment kept current brace typing.

Starting from `995a0d3d0370a89b8328ba782feb327cb18b8873`, the temporary prototype added already-bound bare struct constructor targets to the existing declaration order. It ran strict struct member and default completion once at that visit and reused the completed rows at final validation. This tested the declaration-grain reuse limit. The experiment removed the initial struct default parse, the ordered authored-default rebuild and the strict reparse for already completed structs. Choice and callable completion paths used their existing implementation.

The counter-only candidate was built with `cargo build --locked -p moth-cli --bin moth --features benchmark_counters`. Both observation builds ran `MOTH_COUNTERS=summary <binary> check <file> --terse`. Counts below are canonical default parser entries for the same authored range, separate from shell visits and default fills. The baseline observation build uses the instrumentation from the earlier Task 1 ledger. These checks did not compare timing.

| Control | Baseline default parses | Candidate default parses | Outcome |
| --- | ---: | ---: | --- |
| Two early named constructors of one `Box` | 3 | 1 | Rendered `omitted=1,20,30 supplied=70,80,90`. One default fill on each build. |
| Early `Buffer()` with `items {capacity I32} = {}` | 3 | 1 | Rendered `0`. One default fill on each build. |
| Early `Trio` in a const body with a literal middle-field default | 3 | 1 | Rendered `2`. One default fill on each build. |
| Early supplied pretyped `{2 I32}` with capacity published after the call | 1 | 1 | Baseline stopped at the argument. Candidate rendered `7` with zero default fills. |
| Both positions of the pretyped `{2 U16}` value | 0 each | 0 each | Candidate rendered `65535` in both positions. |
| Early supplied `{1, 2}` for `{4 I32}` | 3 | 1 | Candidate reported `MOTH-TYPE-0001` at `1:28`, expecting `{4 I32}` and finding `{I32}`, matching the existing ordered rejection at `3:28`. |

For example, the omitted fixed-capacity default is at source 2, tokens `23..25`. The baseline entered its range during the initial, ordered and strict passes. The prototype entered that range once during strict completion at the ordered visit. The named `Box` default at source 2, tokens `39..40`, and the literal `Trio` default at source 2, tokens `46..47`, had the same three-to-one result. The expected-type diagnostic for the over-capacity brace probe also agreed in both positions: `MOTH-TYPE-0001` at the opening brace, expecting `{2 I32}` and finding `{I32}`.

The prototype was discarded after two acceptance regressions and a diagnostic precedence change:

- The [supplied const-body fixture](../../../tests/cases/struct_default_supplied_const_body_success/input/@entry.moth) computes `observed #I32 = choose()` with every `Trio` slot supplied inside `choose`. An ordinary call then omits `y` and reads its default, which is `observed`. The unchanged compiler renders `supplied=7 default=7`. The prototype attempts to fold `Trio.y` before `observed` and fails with `MOTH-RULE-0053` at `8:24`. Removing `y = 7` from the const-body call closes a real default/value cycle. That variant emits the same candidate diagnostic at `8:24`, so the candidate collapses the legal supplied and cyclic omitted cases. The baseline omitted variant also reports `MOTH-RULE-0053` there, with the message `Const function 'content reference' cannot be executed with the operations supported so far.`
- In a scratch probe, `observed #I32 = choose()` calls a const body that constructs `Envelope()` and returns `envelope.n`. The field `Envelope = |n I32 = Leaf().n|` uses the default from `Leaf = |n I32 = 5|` authored immediately before it. Baseline renders `5` with three parser entries for each of the two defaults. The prototype enters only the outer default and emits `MOTH-RULE-0048` at `9:28` on the `Leaf` member selection, before completing the inner default.
- With `broken #I32 = unknown_constant` followed by `Bad = |value I32 = "wrong"|`, the baseline reports the bad default first, `MOTH-TYPE-0001` at `2:20`. The prototype reports `MOTH-RULE-0034` at `1:15` before entering the default parser. The isolated unused invalid default still gives `MOTH-TYPE-0001` at `2:16`, and the independent body pair retains its baseline two-error order. Preserve early validation of independent defaults whose prerequisites are ready by scheduling their validation roots early on the existing stack. Measure the alias prefix separately because it initially has only core trait metadata.

All nine selected tracked HTML cases passed on the counter-feature candidate, including authored operand order, generic/imported constructors and real existing cycles. The scratch HTML suite selected nine success targets and matched seven on each build. The baseline misses the two pretyped early fixed operands. The candidate regresses the supplied const body and the nested omitted default. Omitted fixed capacity, named slots and fresh collection materialisation still pass. The selected capacity cycle retained `MOTH-RULE-0033` at `3:1`. The acyclic receiver capacity witness retained `MOTH-RULE-0047` at `8:21`. Both callable Stage 3 D2 variants retained three cycle diagnostics. No compiler patch from the experiment was retained.

The qualified supplied-default probe still failed before AST with two `MOTH-RULE-0033` diagnostics and zero default parser entries. A second temporary experiment suppressed the qualified ordering hint on struct headers. The probe then entered the default once and failed in AST with `MOTH-RULE-0048` at `card.moth:5:36`. The tracked omitted cycle input likewise entered the default once and failed with `MOTH-RULE-0053` at `card.moth:5:30`, losing both cycle diagnostics. Suppressing the edge is therefore insufficient. The minimal boundary is to keep the authored field ID with the existing qualified and content-source occurrence facts and move only those field-default prerequisites to the corresponding completion task. Preserve provider binding and directive or other non-field ordering hints.

The measured result rules out completing a struct as one scheduler job. A narrower implementation needs two distinct kinds of work on the existing stack: publish the exact contract before typing operands, and complete an authored default slot when the call omits it or declaration validation requests it. The existing numeric constructor continuation already expects exact field types. It cannot supply that first step. The declaration dependency walk and const-body eligibility walk also need the resolved slot identity for omitted defaults. A supplied operand must survive that handoff with its written ordinal. The constructor finisher currently zips complete argument rows with fields, so the function `PendingConst` path that drops omitted slots cannot be reused directly. These boundaries belong to struct completion and leave the separate callable Stage 3 split pending.

### Typed omission gate

At `0925d900f0793ac64408318c0e778318e2d9c382`, two temporary probes tested what existing expression owners do with an omission after the ordinary call binder has validated the slots. Both reused the current parser and scheduler. Probe builds used `cargo build --locked -p moth-cli --bin moth`, then the same inputs ran through `check <file> --terse` and selected HTML tests. The probes were reverted. No parser counts were collected for these probes.

In the first probe, the constructor finisher omitted only the rows the binder filled from defaults. It retained the actual slot numbers and written ordinals of all supplied rows. A typed `Trio(z = 3, x = 1)` with `y I32 = 2` published successfully when the program printed only `x` and `z`. Printing `y` instead failed with `MOTH-INFRA-0001`, because HIR received a const record without its field. Both inputs pass on the baseline. In the nested `Envelope` and `Leaf` probe, the baseline rendered `5`, while the sparse-row probe rejected the const body's projected read with `MOTH-RULE-0053` at `5:21`.

Dropping the default row also erased a real prerequisite. Starting from the supplied const-body fixture, remove `y = 7` from the constructor inside `choose`, return `trio.x` instead of `trio.y`, delete the later runtime constructor and render only `observed`. Now completion of `y` requires `observed`, and `observed` requires the construction that omitted `y`. The baseline fails with `MOTH-RULE-0053` at `8:24`. The sparse-row probe incorrectly rendered `1`. The otherwise identical supplied control still rendered `1` on both builds.

The second probe retained every field row and used an ordinary typed `Reference` to the real field path for each omitted slot in a const body. A valid `Trio` with the literal default `y I32 = 2` then failed const-body eligibility with `MOTH-RULE-0053` at `4:11`, reporting an unsupported content reference at the constructor. The nested control failed with the same reason at `4:16`. The existing reference operation requires a lexical binding or a published explicit constant. A field default is declaration-owned folded content with neither reference contract.

The proposed representation was one build-only typed field-default operand. It would carry the canonical field ID, exact receiving type and omission site in the normal constructor slot. Extend both typed prerequisite walks to follow it through expressions, const bodies and TIR. An outer supplied operand such as `Outer(inner = Inner())` must preserve the nested wait through eager field folding, even in a module with no const callables. Completion on the current declaration stack would replace the operand with a use of the declaration's folded default, preserving fresh materialisation and authored operand order. The completed-expression boundary must reject any reachable pending operand before HIR. This is a representation decision. Current numeric deferrals finish inside the body and cannot carry this wait. A raw-token guess at omissions would duplicate the call grammar.

The qualified graph move has a separate ordering check. In a scratch pair, `Resource.caption` is a `String` defaulted from `@settings published.caption`, and `published #Resource` constructs it with either an explicit caption or an omission. A separate invalid field default in the entry file makes error priority observable. Both baseline forms emit `MOTH-RULE-0033` at `settings.moth:3:1` and then `card.moth:2:32` before AST can diagnose the unrelated default. A slot-aware move must annotate the existing default range with its field before graph target deduplication, so an independent source directive or type edge to the same target keeps its ordering. The same bound edge resolver should retain provider and content-source behaviour. Compare first-error order on the actual slot-aware candidate before retaining that move.

### Typed field-default prototype

Nye approved a build-only typed field-default operand in the ordinary constructor slot. The experiment from `3abc4cf1d2cf1e1f63b69704ae65e27ff7d8afbc` used the existing expression row for the field path, exact type and omission span. It resolved exact struct contracts and individual authored defaults on the existing declaration stack. The call binder retained its complete slot order and created the leaf only for an omitted authored field. Const initializer and executable-body dependency walks followed it, including effective TIR sites. Const execution substituted the declaration-owned folded content with fresh materialisation per use, and the completed-expression freeze test rejected a reachable nested pending leaf.

The prototype passed the supplied const-body fixture, literal omission, nested `Envelope`/`Leaf` omission, an outer supplied operand `Outer(inner = Inner())`, and `text #= [:[Box().x]]` with an early constructor and no const callable. Two collections built from one omitted default in an early const body rendered `21` after mutating only the first. The pretyped fixed controls rendered `65535`, `65535` and `7`, including a capacity published after the first call. Both positions of an incompatible raw brace produced `MOTH-TYPE-0001`, and the authored operand-order control retained `MOTH-BORROW-0010` at `5:14`. Omitted `Trio.y` still triggered the real dependency cycle when the body returned only `x`: `MOTH-RULE-0033` at `8:16`, with related sites at `1:1`, `3:1` and the omission at `4:11`.

The fifth ordinary candidate passed all 111 selected `tests --tag structs --backend html --terse` cases, 149 selected `tests --tag const --tag functions --backend html --terse` cases and 14 scratch HTML success cases. The nested pending-leaf freeze unit test and Clippy passed on the preceding ordinary candidate. The tags are separate selections with some common cases. In the alias-prefix probe, `width #I32 = 7` precedes `Box = |x I32 = width|`, then an eager free const parameter uses `Box().x` as its default. The fourth candidate rejected that valid use with `MOTH-RULE-0053` at `3:20`. The fifth let an original struct root validate already-ready authored slots in the prefix and rendered the baseline result `7`. A constructor's request for a contract does not trigger that root validation. A default admitted this way can still discover nested typed prerequisites while it parses.

The counter-feature build observed the canonical default parser under `MOTH_COUNTERS=summary` with no timers. The Box and Buffer controls, supplied Trio and valid literal omission, nested outer operand, TIR and fresh-use probes each fell from three entries to one per authored range. The two nested Envelope/Leaf ranges fell from six total to two. The alias-prefix Buffer range at source 2, tokens `23..25`, fell from four entries to one. Default-heavy 16, 64 and 256-struct inputs fell from 96 to 32, 384 to 128 and 1,536 to 512. Each after count equals the number of distinct authored ranges. These are parser entries, counted separately from fills and timing. The final counter build reproduced the reduction after qualified constructor and alias-prefix integration. The free callable prefix probe entered its distinct struct and parameter default ranges once each.

Retention is gated on diagnostic priority. The legacy initial shell parses a default even when its exact type is unavailable. With `bad_capacity #I32 = unknown_constant` followed by `Bad = |items {bad_capacity I32} = missing_default|`, the baseline reports `MOTH-RULE-0034` at `2:35` on `missing_default`. The exact-first prototype reports the failed prerequisite at `1:21` on `unknown_constant`. With `Bad = |value I32 = "wrong", items {bad_capacity I32}|`, the baseline instead reports `MOTH-TYPE-0001` at `2:20`. The prototype again reports `MOTH-RULE-0034` at `1:21`, even though the invalid default's own receiving type is already known. Preserve this independent error by giving standalone declaration validation access to the field's exact receiving type without making it wait on its siblings. For a failure of the same field's type prerequisite, require an explicit decision on first-error order before retaining the change. An earlier diagnostic-only parse would restore the duplicate parser path.

The existing qualified occurrence scanner could carry bound constructor-contract use without re-reading argument grammar. The revised ordinary build accepted an early `observed #= @types Box(x = 4)` again. The already-bound qualified and content-source field-default ordering edges were kept in their current graph. The qualified supplied and genuinely omitted mixed probes still give the same two Stage 3 cycle diagnostics in both forms at `settings.moth:3:1` and `card.moth:2:32`. Relocate only per-field edges when a candidate can preserve provider and directive ordering, truthful cycle evidence and independent first-error priority. The callable Stage 3 split remained separate. The compiler patch was archived locally and reverted from the feature checkout.

### Own field prerequisites and nested contract order

Nye approved reporting a failed prerequisite of a field before its default, while preserving errors independent of that prerequisite. The restored baseline was `55ae33df56fbe1c5eac5f5cc8a61017c99283ea0`. The archived patch from the preceding experiment matched SHA-256 `151fef7c22445246fbe6ed357e403c307088703791b95b2a2b0957af0d90c74e` and applied cleanly to compiler sources. Baseline probes ran before reapplication. The ordinary builds used pinned Rust 1.99.0, Node 24.21.0 and `moth check <file-or-project> --terse`.

With `bad_capacity #I32 = unknown_constant` first, changing only the struct's second line gave these observed first diagnostics:

| Struct source | Restored baseline | Prototype |
| --- | --- | --- |
| `Bad = \|items {bad_capacity I32} = missing_default\|` | `MOTH-RULE-0034` at `2:35`, `missing_default` | `MOTH-RULE-0034` at `1:21`, `unknown_constant` |
| `Bad = \|value I32 = "wrong", items {bad_capacity I32}\|` | `MOTH-TYPE-0001` at `2:20`, expected `I32`, found `String` | Same |
| `Bad = \|items {bad_capacity I32}, value I32 = "wrong"\|` | `MOTH-TYPE-0001` at `2:46`, expected `I32`, found `String` | Same |
| Replace `"wrong"` with `bad_capacity` in either order | `MOTH-RULE-0034` at `1:21`, `unknown_constant` | Same |

The experiment resolved the independently admitted field in its existing declaration row and moved that row into the published nominal members when their exact contracts were ready. The ready pass could discover a dependency in the typed expression, for example an omitted slot nested in the default. In that case the field kept its single typed root for the same scheduler to resume after the dependency. This preserved an independent later field error at `3:47` in the same struct and kept `first_missing` at `1:18` first when both ordinary constant failures preceded the dependent default. A visible alias preserved the `MOTH-TYPE-0001` at `3:49`, and the bare `PI` probe retained `MOTH-RULE-0034` at `3:46`, the field label at `3:34` and both namespace suggestions. A qualified or content-backed default on a sibling preserved the independent `MOTH-TYPE-0001` at `2:73` and `2:71`, respectively.

Two new projects showed a different boundary. In the qualified project, `shapes.moth` contains:

```moth
unrelated #I32 = first_missing
Inner = |n I32 = @shapes width|
Outer = |n I32 = Inner(n = "wrong").n|
width #I32 = 3
```

Its `@entry.moth` imports `@shapes Outer` and renders `~[:ok]`. In the content project, `@entry.moth` contains:

```moth
unrelated #I32 = first_missing
Inner = |n I32, text String = @note.md|
Outer = |n I32 = Inner(n = "wrong", text = "given").n|
~[:ok]
```

Both use this `@config.moth`. The content project provides `note.md` with `Title` on the first line, a blank line and `Text` on the third line.

```moth
project #= (
    name = "test_project")
html #= ()
```

Each call supplies every field. The baseline reports `MOTH-TYPE-0001` at `3:28` in the containing source, with `Type mismatch in constructor argument: expected I32, found String`. The candidate reports `MOTH-RULE-0034` at `1:18`, `Unknown value name 'first_missing'`. The `Inner` contract with no authored default preserves the baseline `MOTH-TYPE-0001` at `3:30`.

The exact contract demand still enters the whole nominal declaration. Its hard prerequisite list has deduplicated target paths by this point. Filtering by target can discard a genuine type prerequisite that shares the path of a default prerequisite. Removing the readiness guard still traverses the whole hard prerequisite list. Independent review recommends a nominal contract demand built from existing true type prerequisites, with the Stage 3 graph and ordinary declaration ordering preserved. Omission and declaration validation still need the authored value prerequisites. The distinct demands must preserve provider and directive ordering and real cycle evidence. Qualified and content-source graph edges and the callable Stage 3 split were left in place.

The Rust review also isolated a continuation failure. The independent-ready probe and the receiver signature prerequisites used the same initial stack. The probe could suspend a demanded child and let its parent resume with an unfinished slot. A literal `Leaf.value` passed in both builds. With a named value and capacity alias, the baseline reports `MOTH-RULE-0053` at `3:29` for a non-constant field. The candidate reports `MOTH-INFRA-0001` in Constant evaluation with `struct field default is still pending after prerequisite completion`:

```moth
width #I32 = 1
Leaf = |value I32 = width|
Outer = |value I32 = Leaf().value|
size #I32 = Outer().value
Items as {size I32}
Point = |x I32|
length #|this Point, xs {size I32}| -> I32:
    return this.x
;
~[:[size]]
```

A speculative validation root can suspend after discovering a new prerequisite. A demanded child must complete before its waiting parent resumes. Both this continuation failure and the two independent first-error shifts gate retention.

The ordinary candidate passed the selected HTML runs for `--tag structs` (111/111), `--tag const --tag functions` (149/149) and the 14 focused scratch cases. These included the pretyped early and late fixed controls, early named values `1,20,30` and fully supplied values `70,80,90`, nested constructors, no-receiver TIR, fresh materialisation and an early qualified constructor. The incompatible raw brace operands both gave `MOTH-TYPE-0001`. The supplied-operand-order borrow control gave `MOTH-BORROW-0010` at `5:14` and the invalid unused authored default gave `MOTH-TYPE-0001` at `2:16`. The nested pending-operand freeze unit test passed. The omitted `Trio.y` cycle still failed when the projection only read `x`, with `MOTH-RULE-0033` at `3:1`, related declarations at `8:16` and `1:1`, and omission at `4:11`. The existing qualified supplied and omitted mixed cases preserved the two Stage 3 errors at `settings.moth:3:1` and `card.moth:2:32`. Both callable D2 probes still produced their three Stage 3 cycle reports. The independent body errors kept their order.

The latest counter build reran 14 successful `check` probes using `cargo build --locked -p moth-cli --bin moth --features benchmark_counters` and `MOTH_COUNTERS=summary moth check <probe> --terse`. The trace counted `event=parser_entry` at the canonical parser entry by source identity and token-range bounds. On the ordinary baseline path each authored struct range entered once in initial shell preparation, once in ordered rebuilding and once in strict completion. The alias-prefix probe added one rebuild visit that entered the parser. Every measured struct-default entry in the prototype was in `struct_slot_completion`. The free-callable control also retained one parameter entry in `ordinary_parameter_or_other`. These counts exclude argument fills and shell visits and supply no timing comparison.

| Probe | Distinct authored ranges | Baseline entries | Prototype entries |
| --- | ---: | ---: | ---: |
| Individual early supplied and omitted, named slots, fixed capacity, nested supplied operand, TIR, or fresh-use controls | 1 each | 3 each | 1 each |
| Alias-prefix struct default | 1 | 4 | 1 |
| Nested `Envelope`/`Leaf` omission | 2 | 6 | 2 |
| `Inner` depends on a named constant and `Outer` uses `Inner().n` | 2 | 6 | 2 |
| Free callable alias-prefix control (one field and one parameter) | 2 | 5 | 2 |
| 16, 64 and 256 structs with one early call | 32 / 128 / 512 | 96 / 384 / 1,536 | 32 / 128 / 512 |

The new named-constant omission control exercised ranges `13..14` and `22..27` in the same entry source. Each was parsed once even though the ready pass reached `Outer` before the named constant was published. The Rust review found that the existing declaration row retains the typed root, and that separate guards cover pending declaration rows and reachable pending operands before HIR. The continuation failure above shows why a required dependency cannot use the speculative suspension path even with those guards. Reconstructing the generic type context for every member also remains a cost to examine if the prototype can satisfy the behavioral gates. Fresh materialisation and nested children remain compatible with the Custom Types plan. Missing descendant handling and capacity-proven bracket literals remain future work.

The ordinary candidate is archived locally as `tmp/frontend-prep-field-precedence/field-precedence-candidate.patch`, SHA-256 `d9dcdb94f262718e4cad8b5ebee5f1bf0ebb9348f492964fb8d8745d2b95f18b`. The same directory has the probe inputs, `count-probes.sh` and the instrumented patch. The compiler, crates and test sources were restored to the baseline before the evidence checkpoint. `cargo run --locked --quiet -p moth-cli --bin moth -- tests --case struct_default_pending_constructor_success --backend html --terse` passed 1/1 and `cargo run --locked --quiet -p moth-cli --bin moth -- build docs --release` built 95 files. No performance result is claimed.

### Continuation and exact contract retry

The retry began at clean `07fbfcc21056dd59f184c30add5607dc8b74826b` with Rust 1.99.0 and Node 24.21.0. The previous ordinary archive matched its SHA-256 and applied cleanly to compiler sources. The restored compiler repeated `MOTH-RULE-0053` at `3:29` on the receiver-capacity alias above. The archived build repeated `MOTH-INFRA-0001` during Constant evaluation.

The retry marks the actual speculative validation frame as eligible to suspend. A demanded child stays on the stack until it completes or its failure stops the parent. The receiver-capacity alias and the literal-default control now render `1`. The named-constant nested omission that suspends its standalone validation and completes when demanded renders `7`. The continuation-only compiler still reproduces both qualified and content-backed first-error shifts from the preceding section. Its source patch is archived as `tmp/frontend-prep-contract-retry/continuation-v2.patch`, SHA-256 `c33bebd2682bfa2c316d2315c135f6e6948797b72b92324935ece4dd6a40f0d0`.

The integrated experiment projects bound module-local struct prerequisites as the existing Stage 3 resolver visits each occurrence. Classification precedes target-path deduplication, so a constant can remain both a capacity prerequisite and the value of an authored default. The existing completion map carries the exact contract prerequisites and actual field-owned value targets. The graph keeps its original full edges, provider/directive handling, ordering and diagnostic witnesses. A separate kind of work on the existing AST stack resolves the exact contract. The ordinary declaration uses the same canonical contract and still follows its full graph. A later correction reused already-published alias, struct and constant facts without marking their ordinary declaration work complete.

The rebuilt integrated experiment gave `MOTH-TYPE-0001` at `3:28` on both fully supplied nested controls. The already-published `Alias as Inner` case restored `MOTH-TYPE-0001` at `5:30` for `Wrapper(w = "wrong")`. With `width #I32 = 3`, `Inner = |items {width I32}, spare I32 = @shapes width|` accepted a pretyped fixed `items` value and an explicit `spare`, rendering `0` in the focused case. An incompatible `items` operand gave `MOTH-TYPE-0001` at `3:32` with expected `{3 I32}`, while a failed `width` gave `MOTH-RULE-0034` at `1:14`. The `$doc`-only cycle retained `MOTH-RULE-0033` at `settings.moth:3:1` and `card.moth:1:16`. A valid qualified omission with the same target also used in `$doc` rendered `default text`. The two existing qualified mixed cases retained the Stage 3 cycle diagnostics. Both callable D2 probes continued to report three Stage 3 cycle diagnostics.

An unpublished capacity-dependent alias still displaces the independent type error. Reproduce it with the HTML `@config.moth` and `@entry.moth` from the qualified nested project above, and save this as `shapes.moth`:

```moth
unrelated #I32 = first_missing
Inner = |n I32 = @shapes width|
capacity #I32 = 2
Alias as {capacity Inner}
Wrapper = |w Alias|
Outer = |n I32 = Wrapper(w = "wrong").w.length()|
width #I32 = second_missing
```

From the project directory, `moth check --terse` gave the following first diagnostic in the two builds. The provisional `None` in the baseline's message records what its early parser saw at the operand site.

| Source variant | Restored baseline | Integrated retry |
| --- | --- | --- |
| As shown | `MOTH-TYPE-0001` at `6:30`, expected `None`, found `String` | `MOTH-RULE-0034` at `1:18`, `first_missing` |
| Remove the `unrelated` declaration | `MOTH-TYPE-0001` at `5:30`, expected `None`, found `String` | `MOTH-RULE-0034` at `6:14`, `second_missing` |
| Also replace `second_missing` with `3` | `MOTH-TYPE-0001` at `5:30`, expected `None`, found `String` | `MOTH-TYPE-0001` at `5:30`, expected `{2 Inner}`, found `String` |

The actual type capacity is valid in all three. `width` supplies an authored default on `Inner` and does not determine `{2 Inner}` or the supplied operand. While `Alias` is unpublished, the exact `Wrapper` demand cannot use the already-published-fact path. The ordinary prefix can reach `first_missing` before publishing the alias, and following the full alias-to-`Inner` path can reach the default-only `width` failure. Fixing both cases requires the bound alias and nominal type prerequisites to be available to exact contract work independently of ordinary declaration priority. Park Task 1 completion behind that part of the shared Task 2 refactor. Keep the existing graph and authored-default validation and carry the required-continuation invariant forward.

The ordinary integrated build used `cargo build --locked -p moth-cli --bin moth`. Its HTML runs passed 111/111 struct cases, 149/149 cases selected by `--tag const --tag functions`, the previous 14 focused successes and the six new continuation and contract successes. The local own-capacity error remained at `1:21` as approved. Both sibling orders (`2:20` and `2:46`), real value prerequisites, mixed body error order and namespace guidance were preserved. The exact fixed operands, named slots, written operand order, nested and TIR omissions and fresh materialisation controls were repeated. `cargo test --locked -p moth --lib freeze_rejects_pending_field_default_inside_a_completed_struct` passed 1/1. The existing acyclic-capacity witness still gives `MOTH-RULE-0047` at `8:21`. Its successful neighbour passed and its cycle still gave `MOTH-RULE-0033` at `3:1`.

The counter-only build used `cargo build --locked -p moth-cli --bin moth --features benchmark_counters` and `MOTH_COUNTERS=summary moth check <probe> --terse`. There was one parser entry per authored source and range in all 16 successful probes. The receiver-capacity alias and the shared type/default target each parsed two distinct field defaults once. The 16-, 64- and 256-struct inputs fell from 96 to 32, 384 to 128 and 1,536 to 512 entries. The alias-prefix field remained 4 to 1. Every prototype struct entry was in `struct_slot_completion`. The callable prefix still has a separate parameter entry in `ordinary_parameter_or_other`. These are parser entries, with no shell, fill or timing claim.

The ordinary integrated patch is archived at `tmp/frontend-prep-contract-retry/contract-v2.patch`, SHA-256 `557039c579f3a7b7bd734a1ccbcd21b34c39ae3c622ab8c43fa29e8cca1e7943`. Build logs, probe inputs, count scripts and the separate counter patch are in the same directory. The independent audits and Rust QA confirmed the continuation behavior and the remaining alias gate. The feature checkout keeps only this evidence and restores all compiler and test sources to `07fbfcc2`.

### Task 2 alias and nominal type ownership

This trace used clean `fad4e3d8d283ccff8df5f57904eb829c67110316`. Its compiler and tests are identical to the restored compiler recorded above. The Task 1 patch is experimental evidence. The following observations use the earlier recorded runs.

| Witness | Required facts and observed result |
| --- | --- |
| Unpublished `Alias as {capacity Inner}` | `Wrapper.w` needs the alias target. The target needs the registered `Inner` identity and `capacity = 2`. `width` only supplies `Inner.n`'s default in this example. The retry displaced the operand error at `6:30` with `first_missing` at `1:18`. Removing that declaration displaced the operand error at `5:30` with the default-only `second_missing` at `6:14`. With `width = 3`, the retry reached the exact `{2 Inner}` mismatch at `5:30`. |
| Published `Alias as Inner` | The nominal identity already satisfies the alias. Consuming the published alias restored the independent `MOTH-TYPE-0001` at `5:30`. Re-entering the alias's ordinary declaration pulled in `width` and produced the unrelated failure at `6:14`. |
| Shared `width` target | `width` is both a real capacity for `items {width I32}` and a qualified default for `spare I32`. The supplied `spare` case rendered `0` with a pretyped fixed value. The incompatible operand showed `{3 I32}` at `3:32`. A failed `width` kept its real prerequisite diagnostic at `1:14`. |
| Selected const receiver | `capacity_a` calls `calculate`, whose receiver selects `Point.size_b` and only needs `capacity_b` for that signature. The acyclic witness still gave `MOTH-RULE-0047` at `8:21`. The passing neighbour rendered `2`. Changing only the selected method to `size_a` closed a real cycle with `MOTH-RULE-0033` at `3:1` and related sites `6:1` and `11:1`. |

Header dispatch retains the alias target and member annotations as `ParsedTypeRef`. `bind_module_headers` establishes file visibility after source IDs and string/path identities have been merged for preparation. It canonicalises ordering hints and collects capacity edges, while the parsed leaves still carry spelling. Stage 3 sorts the whole declaration using canonical target paths. Those paths can include both the alias's type reference to `Inner` and `Inner`'s qualified default reference to `width`. After target deduplication, a path alone cannot explain why it was needed. [Header binding][header-preparation] [Type hint canonicalisation][type-hint-binding] [Stage 3 graph][module-dependencies]

Stage 4 already has the right writers. `register_nominal_identities` gives `Inner` its module-local identity before alias resolution. `resolve_one_type_alias` resolves in the declaring file and writes the complete `ResolvedTypeAlias` to the existing alias map. `ConstantResolutionSession` already owns initializer typing and folding, and `fold_collection_capacity_with_failure_kind` checks the exact authored `#I32` value from that owner. The gap is the read path to those facts. `aliases_waiting_for_constants` reselects names on the parsed tree, bare capacity folding looks the spelling up again, and `resolve_constant_dependent_aliases` walks the ordinary declaration prefix up to the last waiting alias to satisfy trait consumers. Without a local const receiver, the existing declaration scheduler currently uses its linear fallback. [Alias owner][alias-targets] [Nominal and prefix work][type-resolution] [Capacity checking][capacity-type-owner] [Declaration scheduler][const-schedule]

The receiver witness shows a separate admission issue. `prepare_const_signature_shapes` queues all missing signature prerequisite paths in declaration order. `capacity_a` can enter `calculate` before the queued `capacity_b` is serviced. Typed receiver lookup already identifies `size_b` by receiver key and member name. On a miss in the ready catalogue it asks `pending_const_receiver_diagnostic` for a diagnostic. Walking `size_b`'s prerequisites cannot find an active ancestor and produces the unresolved-signature error. Selecting `size_a` reaches the active `capacity_a` instead. These distinct signature prerequisites are a control for the alias/member investigation. A later receiver consumer needs a pre-operand wait that preserves its parser progress. The Task 1 evidence carries forward the invariant that demanded work must complete or fail before its parent resumes and only speculative validation may suspend. Its one-entry-per-authored-range result remains a separate completion gate. [Signature preparation][function-signatures] [Receiver lookup][selected-receiver-lookup] [Pending signature diagnostic][scope-lookup]

### Task 2.1 bound header types

Task 2.1 starts from `bc466bc828588464101737d018570802f0d5b125`. The binding pass annotates successful module-local type and capacity selections on the existing parsed leaves. Supported roots are alias targets and nongeneric struct members. Applied subtrees, projected imports and unproven selections keep their existing lookup. The capacity pass uses its original, source-order-checked `SourceConstant` result for both the authored leaf and the graph hint. It verifies the leaf's name and span and reuses one temporary slot buffer across headers. The resolved alias and nominal tables supply successful type reads by path. An unpublished alias still takes the original lookup path. Capacity reads still require explicit source-constant provenance, an exact `I32` and its positive folded value. [Capacity dependency binding][constant-dependencies] [Type binding][type-hint-binding] [Alias owner][alias-targets] [Capacity checking][capacity-type-owner]

The ordinary CLI passed 21 selected HTML alias, fixed-capacity, trait, generic, namespace, provider, receiver and constructor cases, with one case selected per invocation. The 111 struct cases, 149 const/function cases and an additional qualified local alias/member case also passed. Sixteen baseline and candidate checks matched after dropping elapsed time on success. These included the unpublished alias (`MOTH-TYPE-0001` at `6:30`, expected `None`), the acyclic receiver (`MOTH-RULE-0047` at `8:21`), its passing neighbour and the actual receiver cycle (`MOTH-RULE-0033` at `3:1`). Both callable D2 witnesses retained their baseline reports. The new pre-deduplication occurrence test passed, the six parsed remap tests passed and `cargo clippy --locked -p moth -p moth-cli` passed. Task 2.1 does not replace provisional operand typing or change when an alias or receiver signature can complete.

The measurement used Rust 1.99.0 on one Linux x86-64 host with `RAYON_NUM_THREADS=4`. The existing allocator probe was built with `cargo build --locked -p moth --features data_layout_memory_probe --bin data_layout_memory_probe`. Temporary observations read the real `size_of` values, typed-syntax vector capacities and recursive boxes at the last Stage 3 clone while the source headers and sorted headers were both live. The table covers live header rows, the sorted header buffer and owned alias and struct type payloads. Whole-run allocator peak is a separate observation. The input has one `Base` struct and a single capacity constant. Each group declares a capacity-dependent alias, an alias of that alias, and a struct with an alias member, a fixed `Base` member and a plain `Base` member. Scripts and raw runs are under `tmp/frontend-prep-bind-consume`.

`ParsedTypeRef`, `ParsedCollectionCapacity`, `SignatureMemberSyntax`, `HeaderKind` and `Header` measured 48, 24, 136, 104 and 264 bytes on both builds. The inline optional path fits the existing storage on this host.

| Groups | Stage 3 clone overlap in bytes, both builds | Whole-run allocator peak in bytes, both builds | Alias-wait name selections | New header binding selections | AST alias lookup attempts | AST capacity name selections |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 32 | 88,624 | 665,560 | 32 to 0 | 160 | 572 to 32 | 254 to 0 |
| 128 | 350,512 | 1,627,884 | 128 to 0 | 640 | 2,300 to 128 | 1,022 to 0 |
| 512 | 1,398,064 | 5,490,940 | 512 to 0 | 2,560 | 9,212 to 512 | 4,094 to 0 |

Baseline and candidate were built from the same scratch source path. Each peak was identical across three samples per build. The capacity workloads and the nine-file run recorded one extra successful allocation, with the observed slot buffer holding 96 bytes before release. Its size follows the largest eligible header's capacity occurrences. It drops before Stage 3 cloning. The qualified case without a bare capacity recorded no buffer allocation. There is no retained occurrence table or timing claim.

These counts separate the new binder work from the retired lookups. The AST counters describe attempts and overlapping lookup paths. The existing qualified graph lookup still runs, and each authored capacity edge still uses the same classification. A nine-file, four-worker preparation run retained its original remap counts. The instrumented header path and parsed string remaps both ran zero times on that input, so it exercises the chunked preparation identity path. The new bindings are written after prepared-file remapping, and no additional remapper handles the bound paths.

### Task 2.2 receiver-free capacity demand

The probe starts at `773329c18e455e5f5e8536ca2ee5513bfe995d2e`. It admits one bound fixed alias with a builtin fixed scalar or registered nongeneric nominal element and a plain same-file `#I32` capacity with at most one resolved leaf prerequisite. The demand runs in a module view without const functions. Stage 3 copies the edge from the sort's existing resolution. The pre-trait pass requests the alias on the existing stack. The stack completes `base`, then `capacity`, before the existing alias resolver runs. The ordinary walk and trait barrier stay in place. The receiver-free scope leaves the callable scheduler gate and the early constructor operand consumer untouched. [Stage 3 graph][module-dependencies] [Declaration scheduler][const-schedule] [Alias owner][alias-targets]

Both paths passed the same HTML test with one case selected. It assigns a value typed by `Alias as {capacity Inner}` to `{2 Inner}`, uses `Alias` in a trait requirement and renders `capacity proof 2`. The trace compares the original prefix with narrow demand on that input.

| Observation | Prefix | Narrow demand |
| --- | --- | --- |
| Pre-trait walk | `earlier`, `base`, `capacity`, `Inner` scaffold, `Alias` | `base`, `capacity`, `Alias` |
| Whole-module walk | Rebuilds the `Inner` scaffold | Publishes `earlier` and rebuilds the `Inner` scaffold |
| Required constant publications | One each for `base` and `capacity` | One each for `base` and `capacity` |
| Retained capacity edge payload | Zero rows | One `capacity -> base` row, 8 bytes for its two paths, plus a 4-byte alias root |

The measured 12-byte payload is the populated inline handoff record. The two path IDs are part of that record. The trace excludes the optional fields in the owners, header and lane scans and the scheduler's module-width state vector, ID lookup and stack. The probe removes one nominal scaffold visit and moves the independent constant. Both modes run the same initialisers once. These counts cover the handoff and visits.

The trait-control failure uses a valid capacity and an unrelated invalid constant:

~~~moth
earlier #I32 = "independent"
base #I32 = 1
capacity #I32 = base + 1
Inner = |value I32|
Alias as {capacity Inner}
NAMED must:
    names |This| -> Unknown
;
~~~

| Same source | Baseline first error | Probe first error |
| --- | --- | --- |
| Remove the trait above and use `base #I32 = 1 / 0` | `MOTH-TYPE-0001` at `1:16`, expected `I32`, found `String` | `MOTH-RULE-0053` at `2:15`, cannot divide by zero |
| Trait control above | `MOTH-TYPE-0001` at `1:16`, expected `I32`, found `String` | `MOTH-RULE-0035` at `7:21`, unknown type `Unknown` |

The second trace publishes `base`, `capacity` and `Alias` before the trait error. The independent constant has moved past that error even though the demand succeeded. Making `earlier` valid in each fixture exposes the same downstream error in both modes. Swapping the original first two declarations in the failed-base case gives `MOTH-RULE-0053` at `1:15` in both.

Under Rust 1.99.0, Node 24.21.0 and four Rayon workers, the direct `moth check <fixture> --terse` comparisons matched on 15 controls, including the forbidden forward read (`MOTH-RULE-0053`, `1:17`). The receiver-free value/type cycle kept all three `MOTH-RULE-0033` diagnostics at `2:1`, `3:1` and `1:1` and the same related labels in the full renderer. The unknown-element control with a folded zero capacity still reports the element first at `3:20` via the original prefix. The unpublished alias retains `MOTH-TYPE-0001` at `6:30`, expected `None`, before the probe's pre-trait demand runs. The published alias and shared-target trio retain their original results via the existing path.

Five repository HTML cases passed with `moth tests --case <id> --backend html --terse`: `trait_requirement_capacity_alias_success`, `fixed_collection_alias_success`, `fixed_collection_same_file_forward_capacity_rejected`, `type_alias_cycle_rejected` and `const_receiver_signature_cycle`.

The executable source, witnesses, comparison script and traces remain in `tmp/frontend-prep-capacity-demand`. The scratch binary used `cargo build --locked -p moth-cli --bin moth`. `MOTH_TASK22_PREFIX=1` selects the original prefix in that binary and `MOTH_TASK22_TRACE=1` enables the counts. The ordinary baseline binary and the forced-prefix probe agreed on the two mixed failures. The rejected patch has SHA-256 `fd16558a4b244585f24e2924419e3f0098ac09d7421ee0a2330ebd5cfc2382e5`. The branch keeps the Task 2.1 implementation and the ordered prefix. Task 1 and the callable Stage 3 split remain separate.

#### Recovered Phase 5 receiver evidence

Source: the read-only recovery artifact `moth-preserved-reconcile-dirty-2026-12-11/phase5-signature-dependencies/unstaged.patch:65-123` (SHA-256 `d89295d3f6f1afd62eaf5c38d7651591d8a96a38f371d6ac5258cff19c5d03b6`), as classified in the artifact's `analysis/reconcile-report-2026-12-11.md:33-46`. This subsection preserves evidence without making a decision. Source paths and the case inventory were checked at `17eaa6626`. The examples from the abandoned investigation are not fresh compiler runs. See [Task 2](#task-2-closure) for the resolved receiver contract.

- **Member visibility (patch lines 88-92).** Nominal resolution publishes fields and choice variants in the live type environment and updates separate shell tables (`src/compiler_frontend/ast/module_ast/environment/type_resolution.rs:371-388,554-565`). Field access tries the live environment before its shell fallback (`src/compiler_frontend/ast/field_access/field_member.rs:629-646`) and choice construction uses live variants once published (`src/compiler_frontend/ast/expressions/choice_constructor.rs:522-540`). Source struct construction still reads field types only from its scope's shell table (`src/compiler_frontend/ast/module_ast/scope_context/lookup.rs:600-638`). Publishing `Holder` before its normal turn could therefore expose `Holder::Full(size)` in a resumed body whose no-demand twin reports `MOTH-RULE-0029`. In the recorded `Cell` example, the constructor could still see `{I32}` while `cell.items` sees `{2 I32}`. The live/snapshot split remains. Those particular resumed outcomes were not exercised on this revision.
- **Member horizon dead end (patch lines 93-96).** The historical patch counted 27 accessor sites. The current inventory counts 28 dot-method calls to `fields_for`, `field_for` or `variants_for` in Rust files under `src/compiler_frontend`, excluding `tests/` directories and `*_tests.rs` files. That includes two calls inside `datatypes/environment.rs`: a variant lookup at line 1682 and `field_for` delegating to `fields_for` at line 1785. Excluding only the delegation gives 27 calls. Excluding the whole accessor implementation file gives 26. The inventory includes HIR and borrow consumers, not just parser calls. The two old bypass examples now call accessors (`src/compiler_frontend/ast/generic_functions/numeric_origins.rs:1089`, `src/compiler_frontend/ast/generic_functions/materialisation/nominal_blueprints.rs:241`). A member-only gate was insufficient in the historical investigation. An unrelated later body could see early `Holder::Full` publication. A signature retry could expose an unselected runtime method and replace a later `MOTH-RULE-0048` with a const eligibility error. An early prerequisite body could miss `Items` (`MOTH-RULE-0035`) even when normal order makes it visible. The current catalogue still rebuilds on a changed resolved-signature count (`src/compiler_frontend/ast/module_ast/environment/function_signatures.rs:785-810`) and an alias use still adds no value edge. Neither the count nor this source check establishes a working visibility boundary.
- **Stage 3 edge-search blind spots (patch lines 84 and 91).** Stage 3 resolves `header.local_ordering_hints`, not selected receiver calls or edges learned from typed initialisers and executables (`src/compiler_frontend/module_dependencies.rs:272-294`). The `SourceTypeAlias` arm adds no value dependency for a const body's alias use (`src/compiler_frontend/headers/constant_dependencies.rs:557-564`). AST supplies typed dependencies later: executable callees feed `require` and pending initialiser dependencies feed `resume_after` (`src/compiler_frontend/ast/module_ast/environment/type_resolution.rs:1181-1192,1253-1263`). A search limited to Stage 3 edges cannot rule out a cycle through those later dependencies.
- **Cycle witnesses (patch lines 65 and 119).** The direct selected-signature cycle is registered at `tests/cases/manifest.toml:25828` and requires `MOTH-RULE-0033` with a cycle label (`tests/cases/const_receiver_signature_cycle/expect.toml:4-5`). `moth tests --case const_receiver_signature_cycle --backend html --terse` passed 1/1 at `17eaa6626`. The neighbouring self, mutual, called and initialiser cycles exercise const call edges with ready signatures. No registered fixture was found for the pending-signature cycle `calculate -> size_b -> capacity_b -> other -> relay -> calculate`, which the patch distinguishes as a genuine cycle (`MOTH-RULE-0033`) rather than an unresolved receiver signature (`MOTH-RULE-0047`). Nor was one found for the mirrored acyclic pair, where each body in turn calls the other's method. The latter distinguishes selective readiness from a fixed declaration order. Both remain historical witness shapes, not observed results.
- **Unmeasured native-stack risk (patch line 123).** The existing 1 MiB child-process harness checks ordinary parser nesting, including the nine-conditional witness (`src/projects/tests/check_tests.rs:1462-1479,1654-1675,1722-1725`). It does not measure stack consumption per pending receiver link or how such a chain composes with ordinary conditional nesting. No such dev or release measurement was found. The risk remains unmeasured and this record sets no stack bound.

### Task 3 ordinary runtime function bodies

This discovery uses `6285edaa013263cd18acd2314f643ee7312ae7b7` and narrows F2-F4 and the deletion ledger to one complete lane. Select an authored `HeaderKind::Function` whose signature is runtime and whose generic parameter list is empty. The same route handles concrete receiver methods. The signature and its defaults keep their existing owners. A call from this body may still use a generic, const, imported or defaulted callable through its existing semantic contract. Such a call leaves the callee's body and default preparation on their own paths.

The producer seam is the `create_header` branch immediately after the signature colon, where `capture_function_body_range_from_cursor` now advances to the matching outer semicolon. Its replacement writes the body syntax and the same checked canonical range and closer evidence in one pass. The consumer is `emit_function`, after signature, visibility, parameter setup and callable constraints. It should construct typed statements from the fragment using the existing AST semantic owners. Keep the enclosing opening span, closer and original token count usable for existing diagnostics and recovery. Stage 3 orders the header as before. Preserve the separate structural file and provider discovery path on the canonical path table and reference ranges, including paths in bodies that later fail semantic checking or contain statically inactive branches. [Header capture][header-dispatch] [Header owner][header-types] [AST consumer][emitter] [File preparation][file-parser] [Qualified references][qualified-references]

| Syntax the fragment must carry | Existing semantic consumer |
| --- | --- |
| Statement order, physical line boundaries, explicit block openers and closers, inline continuations, value and statement `if`/`else`, loops, matches, guards, arm separators, region-shaped syntax, `return`/`then` and loop control | Existing statement and scope owners keep branch roles, deferred-feature diagnostics, value/result requirements and terminality |
| Binding-target form and annotation, ordinary and multi-target initialisers, assignment/operator and access markers, parameter entry, loop/catch/match capture occurrences and nested lexical positions | Existing AST visibility decides whether bare `name = rhs` declares or writes. A local activates after its initialiser. Child and sibling scopes and file-wide reservation remain distinct |
| Operator grouping and precedence, original literal occurrences, call and constructor shapes, labels and separators, authored operand order, qualified and postfix access, indexing, propagation and catch groups | Existing receiving contexts, numeric continuations, signature/record routing, generic and receiver selection keep type and value decisions |
| Directive runs, operand and target boundaries, templates and interpolations with their controls and captures, empty or malformed operands and incorrect delimiter sites | Directive validation and operand folding, typed TIR and diagnostics retain their current semantic owners |

The same implementation must remove the grammar-aware capture call and the AST token-grammar replay for the selected body. For a body-local declaration, replace the `new_declaration -> parse_declaration_syntax -> collect_declaration_initializer_range` scan and discarded initializer-reference vector, then remove the initializer cursor replay in `resolve_declaration_syntax`. Consume the same retained target form for the redeclaration check now served by `binding_declaration_attempt`. Replace scan-reset-reparse calls to `create_expression_until_with_policy` for adopted expression endpoints. These are route deletions. Const and generic authored functions still call the header capture. Entry emission and body validation/materialisation still call the body parser. Header constants and signature defaults still consume their existing declaration or expression paths. `collect_body_local_binding_names` has a separate const dependency reader. Move each adopted production to one grammar owner shared with its remaining callers, including the catch and template grammar used inside the selected body. Their existing handoff and lifetime can continue. A copied ordinary-only parser fails the deletion test. [Declaration shell][declaration-syntax] [Local declaration][local-declarations] [Body dispatch][body-dispatch] [Body symbol][body-symbol] [Expression boundaries][expression-parsing] [Const dependencies][constant-dependencies]

**Representation recommendation.** Use compact indexed syntax records in a separately releasable fragment keyed by the existing header and source range. Anchor leaves to canonical token indices and source-owned numeric and path records. At read time, borrow the canonical owner so preparation can remap, rebind and freeze it while it is unique. Run the existing preparation remap for retained interned payloads and `FileFrontendPrepareOutput::rebind_source_identity` for source-qualified records in private discovery. The parsed function signature, source tokens and span owners keep their current lifetimes. A packed store for the whole source amortises allocation but keeps all syntax for that source until its last reader. The ordinary body has one semantic reader, so prefer a fragment with a cheap shared handle across the existing header clone and release it after emission or abandonment. Confirm its last reader and compare allocation counts, remap visits and peak overlap with tokens and AST before retaining an implementation. Count one grammar entry per covered body and zero overlapping capture or semantic token-grammar entries on that lane. These are validation targets. [Prepared source][prepared-source] [Header clone][module-dependencies] [AST consumer][emitter]

**Diagnostic handoff.** Keep the preparation-time missing and misplaced scope closer reports and unclosed grouping at EOF currently owned by header capture. Preserve recoverable body-local syntax failures at the statement or operand position where AST would encounter them. A stored first error for the entire body would be too early. On the baseline, a missing value at `2:17` wins over a later semicolon inside a call. Fixing only the missing value exposes `MOTH-SYNTAX-0002` at `3:16`. The second function still reports its independent `MOTH-RULE-0034` at `8:12`. Within one call, `accept(wrong = )` reports the unknown named argument `MOTH-RULE-0054` at `6:19`. Using its valid label exposes the missing operand as `MOTH-SYNTAX-0002` at `6:27`. Retain the authored failure position and enough syntax to reach it through the existing semantic checks. Preserve sorted body admission, the full-token-length AST work guard and one primary per failed ordinary body. Account for earlier preparation work separately from the AST guard. A second grammar for recovery, or an earlier published failure, would require a different design decision. [Ordinary-body recovery](../../compiler-design-overview.md#ordinary-body-diagnostic-recovery) [Argument parser][call-arguments]

The baseline passed 22 individually selected repository HTML cases using `moth tests --case <id> --backend html --terse` under Rust 1.99.0 and Node 24.21.0. These are existing controls for the proposed seam.

| Concern | Executed cases |
| --- | --- |
| Valid ordinary body grammar and semantics | `function_body_balanced_blocks_template_semicolon_success`, `scope_closing_inline_valid`, `receiver_method_basic_call`, `exhaustive_choice_match_returns`, `numeric_known_shape_shared_pair_runtime`, `source_constraints_statement_infallible_accepted`, `source_constraints_backends_accepted` |
| Malformed syntax and deferred forms | `function_body_semicolon_inside_call_rejected`, `diagnostic_missing_function_closer_labels_opening_colon`, `diagnostic_stolen_function_closer_labels_inner_closer`, `diagnostic_unclosed_call_before_function_closer_labels_paren`, `diagnostic_unclosed_collection_before_function_closer_labels_brace`, `diagnostic_choice_match_symbol_arm_in_function`, `declared_region_in_function_body_rejected` |
| Independent body recovery | `diagnostic_recovery_independent_bodies`, `diagnostic_recovery_repaired_source_success`, `diagnostic_recovery_module_limit_one` |
| Declaration ordering | `function_body_reference_does_not_order_headers_success` |
| D1 and diagnostic controls | `body_local_file_visible_names_rejected` covers the later authored reservation site in a function. `catch_handler_binding_scoped_to_handler` covers sibling handlers in a function and later-parent reuse in entry code. `diagnostic_closed_entry_blocks_keep_scope_errors` covers entry-only child expiry. `unknown_value_unique_namespace_guidance_rejected` protects the ordinary no-local-evidence fallback |

The ignored scratch inputs in `tmp/frontend-prep-task3-ordinary-body` add baseline observations specific to the selected lane. An earlier child and later parent reuse one spelling in a function and render `parent=2` in a selected HTML case. Self-initialiser and closed-child reads still emit `MOTH-RULE-0034` at `2:17` and `5:12` respectively. These establish current behaviour. More specific D1 reasons and labels need retained lexical evidence tied to a declaration occurrence, parent scope and activation position. This discovery approves no priority change and introduces no compiler implementation.

### Task 3 fragment implementation gate

Nye approved one releasable fragment per ordinary body. The first handoff check used `2f4ad31bec374b54b5afc10aeeafc611a0aeb6ff` and byte-identical entry files with different provider contracts. The smallest literal witness uses this entry:

~~~moth
@provider Payload

probe ||:
    row Payload = {"key" = }
;
~~~

`provider/@mod.moth` exports `Payload as {String = I32}` in one project and `Payload as {String}` in the other. The map reports `MOTH-SYNTAX-0033` at `4:28` for a missing value after `=`. The collection reports `MOTH-SYNTAX-0033` at `4:26` for a mixed entry at `=`. Changing the value to `1` passes with the map and keeps the collection error. Changing it to `absent` gives `MOTH-RULE-0034` at `4:28` with the map and keeps the same collection error. This pins whether AST reaches the second operand. Using `{"key"}` gives a valid collection and a missing-separator error for the map at `4:25`.

`resolve_declaration_syntax` resolves `Payload` before creating the initializer cursor. The curly dispatcher then chooses the collection or map parser from that exact type. The collection stops before the second operand. The map passes through the separator and consumes its value with a separate receiving context. A source-owned entry needs the first operand, the separator and the second operand or its deferred fault. The existing syntax owners have no such input. `DeclarationSyntax` carries an initializer range and references, so consuming that shell still requires the grammar replay. `ExpressionRpnItem` refers to typed operands and body state through phase-local IDs and is produced during semantic construction. [Local declaration][local-declarations] [Curly dispatch][curly-dispatch] [Curly literal parser][curly-literals] [Expression fragments][expression-parsing]

The call witness has `@provider accept` and a nongeneric runtime body containing `return accept(1 I32)` at line 4. An exported ordinary `accept |value I32| -> I32` yields `MOTH-SYNTAX-0002` at `4:21`. Exporting `accept type T |value T| -> T` yields `MOTH-RULE-0057` at the same site, before ordinary argument parsing. `accept(1)` passes with both providers. The unchanged label-order control still yields `MOTH-RULE-0054` at `6:19` before an empty operand, while the valid label exposes `MOTH-SYNTAX-0002` at `6:27`. Both checks need authored argument syntax and a typed consumer that chooses the checkpoint. `parse_call_arguments_without_expectations` still parses typed operands through the shared parser. It cannot serve as the source-only producer. [Argument parser][call-arguments]

The bounded body handoff stops here. Extracting the shared neutral operand syntax and the typed consumption checkpoints is a prerequisite to deleting both capture and semantic replay. The brace witness needs source entries independent of receiving type, and the call witness needs distinct argument heads, operand faults and contract-specific checks. Moving the typed parser earlier, retaining only ranges or copying a grammar would leave work or change the established boundary. If this work resumes, start by separately reviewing a shared argument-syntax extraction that preserves the existing semantic router. A whole-body fragment still needs the shared expression grammar, including neutral brace entries, before it can replace the existing route.

The baseline passed seven individually selected HTML controls covering nested/template blocks, a concrete receiver, numeric shape, structural and grouped closer failures, body recovery and later file reservation. The scratch D1 success again rendered `parent=2`. The self-initialiser, closed-child and mixed body-error reports matched the prior baseline byte for byte. Commands and inputs are under `tmp/frontend-prep-body-fragment`. The provider pairs use the ordinary `moth check --terse` entry and a separate `provider/@mod.moth` in each project.

Baseline instrumentation used Rust 1.99.0 and `cargo build --locked -p moth --features data_layout_memory_probe,benchmark_counters --bin data_layout_memory_probe`. With `RAYON_NUM_THREADS=4`, `target/debug/data_layout_memory_probe tests/cases/<case>/input/@entry.moth` gave three identical samples per row for the fields below.

| Existing HTML fixture | Peak live-byte delta | Successful allocation and reallocation calls | Typed expression row capacity bytes | Bounded expression token windows |
| --- | ---: | ---: | ---: | ---: |
| `function_body_balanced_blocks_template_semicolon_success` | 479,991 | 13,834 | 2,464 | 6 |
| `receiver_method_basic_call` | 409,450 | 12,036 | 1,456 | 0 |
| `numeric_known_shape_shared_pair_runtime` | 25,588,054 | 802,373 | 4,816 | 0 |

The peak is the high-water mark above the pre-compilation live bytes after ledger setup. Allocation calls are counted through the compiler run before printing the report. Each workload recorded one identity preparation-chunk string remap, zero nonidentity chunk string remaps and no prepared-output string payload remap calls. Path remaps and source rebinding are separate. There were zero source token owners retained in the successful report sample. That sample is after frontend work, so it does not measure live token/fragment overlap. These are baseline process and AST measurements. No fragment was constructed, so there is no measured fragment cost, lifetime change or removed work.

### Task 3 operand handoff decision

This read-only review at `a5302da04a1d90fb54f5b46d527fde18d4680718` reuses the provider and label-order runs above. The recommendation is to keep the existing typed parser and postpone retained bodies. An argument-head extraction can organise grammar ownership, but `parse_call_arguments_inner` already recognises the head, routes it and reads its operand once per accepted argument. Its completed argument already retains authored separator evidence. Storing a head plus a raw range leaves that parse in place. [Argument parser][call-arguments]

| Decision | Consequence |
| --- | --- |
| **Keep the typed parser.** Retain the current argument, brace and recovery paths | Avoid new retained storage and keep the existing diagnostic checkpoints. The curly operand prewalk and later body capture/replay remain candidates for deletion |
| **Separately authorise a complete curly item/key handoff.** Keep production and consumption in AST for the initial proof | Test one actual scan deletion before choosing any Stage 2 storage. A later argument handoff can share that operand grammar once it also removes work on an adopted path |

**Source and contract ownership.** The source can carry authored operand structure, labels, access markers, separators, grouping and delimiter sites. A malformed operand can carry its occurrence and structural fault until that occurrence is consumed. It cannot choose the user-facing first error. The map/collection pair distinguishes a separator from a fault after it. The map reaches the second operand and the collection stops at `=`. The call consumer keeps generic call-shape checks and existing label/slot routing before it asks for a value. The `accept(wrong = )` case therefore keeps its unknown label at `6:19`, and a valid label still reveals the missing operand at `6:27`. Numeric, cast, access and recovery expectations remain with the current semantic consumers. Authored operand order is independent of parameter slot order. [Provider and label controls](#task-3-fragment-implementation-gate) [Argument parser][call-arguments] [Curly literal parser][curly-literals]

**First deletion test.** The `CurlyEntryEnd::ItemOrKey` path in `parse_curly_entry` is shared by collection items and map keys, including the first inferred entry. It is the only caller of `create_complete_expression_until`. The current helper walks to a top-level `=`, comma or `}`, rewinds, limits the cursor and parses the same tokens. A shared authored-operand producer must establish the boundary and complete operand together, with the applicable fault site. AST then lowers that operand without a boundary prewalk or token grammar replay. Keep map-value consumption at its existing later checkpoint. The map-value arm currently has no window prewalk. A range-only cache or a second grammar fails this deletion test. [Curly literal parser][curly-literals] [Expression windows][expression-parsing]

**Acceptance and risk.** The old window validates a missing, empty or invalid endpoint before semantic lowering. It also checks any unconsumed tokens after a successful parse or an owned numeric deferral. A future slice needs parity at both checkpoints, including newline handling and exact diagnostic sites. Verify the provider pair and its valid controls, `absent` on the right of `=`, the label-order pair, grouped/missing separators, nested catch boundaries and numeric deferral. Keep the collection's semantic visit count for the right operand at zero and account separately for any early syntax work. Count attempted scans and token visits specifically for items/keys, plus grammar entries and typed consumptions through the replacement. The existing bounded-window counter reports admitted windows across callers. It does not measure scanner token visits. Compare added retained bytes, allocations, peak overlap with tokens and AST, release at the last reader and remap visits on matched workloads. This review reuses the recorded baseline measurements and diagnostics. [Baseline measurements](#task-3-fragment-implementation-gate)

The proposed first deletion uses types and callable contracts already available when AST consumes an operand. It needs no change to when an unpublished alias, capacity value, default or const body completes. It does not resolve the ordered pre-trait prefix or the parked Task 1 continuation. A successful local handoff would still leave the broader decision about shared expression and body syntax, malformed-input recovery, cross-stage lifetimes and reuse by generic and provider consumers.

## Pre-syntax closeout and syntax activation handoff

This record closes bounded pre-syntax preparation, not syntax activation.
The [semantic rules catalogue](frontend-preparation-semantic-rules.md) retains
the authored witnesses. [Task 7](#task-7-closure) records the later completion of preparation
between the coordinated cutover and the remaining const work.

### Verified tree and configuration

| Item | Recorded value |
| --- | --- |
| Branch and checkpoint | `feature/frontend-preparation-closeout`; preparation `a48f09b27054ba6089900b088f67124a58126928` merged with `--no-ff` as `b4930f0e3f601b0778c2bef72f9ed35e03ad827b` into `d5a24aac27241e667bdb7d5b18ccfc1a728d30e0`; common base `5ead3f849908de5c4627347576f0d5a7ec3ae490` |
| Worktree before the merge | clean, no staged or unstaged changes |
| Retained binding implementation | `8a755a94478347683511ab39725c891d0b774cc8`; the preparation branch's older `773329c18e455e5f5e8536ca2ee5513bfe995d2e` variant of that patch was not replayed |
| Toolchain | rustc 1.99.0 (`b940084d7`, 2026-09-28), cargo 1.99.0, dev profile, macOS arm64 |
| Cargo lanes | No explicit feature flags. The focused `cargo test -p moth --lib` lane uses `moth`'s default features. The workspace test lane also enables `moth/timers` through `xtask` |
| Saved CLI runs | The CLI build receipt is for the dev profile. Saved CLI witnesses and corrected docs check/build receipts show stage timings. The receipts do not establish a single effective feature set for every saved CLI invocation |
| Reverted prototypes | Task 1 default completion, Task 2.2 capacity demand, whole-body fragments and the collection-item/map-key operand handoff have no production owner, no probe switch, no new Cargo feature and no second declaration scheduler on this tree |

### Merge conflict resolutions

| File | Resolution | Reason |
| --- | --- | --- |
| `headers/dependency_canonicalization.rs`, `headers/constant_dependencies.rs`, `ast/type_resolution/lookup.rs`, `ast/module_ast/scope_context/lookup.rs` | this branch's `8a755a94` content | both sides carry the same slot mechanism; the retained side keeps the review-corrected comments that slot positions are consumed before classification and that an applied subtree contributes one empty position per inner bare capacity, while the preparation side's comment described a paired pass |
| `tests/module_dependencies_tests.rs` | this branch's field-by-name and repeated-occurrence coverage plus the preparation side's authored-span patterns | restores span evidence on the bare capacity, the nested `Row` occurrence and the named `Grid` field without dropping the second `cols` occurrence |
| `declaration_syntax/tests/type_syntax_tests.rs` | this branch's exhaustive `GenericInstantiationShape` patterns | the preparation side's `..` was redundant against this tree's variant definitions |

### Retained-slice verification

Each command ran on the merged tree with its own exit status.

| Command | Exit | Selected result |
| --- | --- | --- |
| `cargo fmt --check -p moth -p moth-builder-fixture -p moth-cli -p moth-host -p moth-lexical -p moth-mon` | 0 | no diff |
| `cargo clippy -p moth -p moth-builder-fixture -p moth-cli -p moth-host -p moth-lexical -p moth-mon` | 0 | no warnings |
| `cargo test --workspace --quiet -- --format terse` | 0 | 9918 passed, 0 failed |
| `cargo test -p moth --lib -- module_dependencies_tests` | 0 | 35 passed, 0 failed, 8473 filtered out |
| `cargo test -p moth --lib -- source_snapshot_tests` | 0 | 23 passed, 0 failed |
| `cargo test -p moth --lib -- type_resolution_tests` | 0 | 32 passed, 0 failed |
| `cargo test -p moth --lib -- parse_file_headers_tests` | 0 | 320 passed, 0 failed |
| `cargo test -p moth --lib -- type_syntax_tests` | 0 | 53 passed, 0 failed |
| `cargo test -p moth --lib -- parsed_remap_tests` | 0 | 6 passed, 0 failed |
| `cargo test -p moth --lib -- shell_remap_tests` | 0 | 3 passed, 0 failed |
| `moth tests --list --tag const --tag receivers` | 0 | 26 cases listed |
| `moth tests --tag const --tag receivers --backend html --terse` | 0 | 26/26 correct |
| `moth check docs --terse` | 0 | no errors or warnings; this is a check, not the documentation completion gate |
| `moth build docs --release` | 0 | 95 output files built in the saved run |

Twelve singleton `--case ... --backend html --terse` runs each exited 0 with
`1/1 correct`. All twelve forbid warnings. Their checked-in facts:

| Case | Checked fact |
| --- | --- |
| `fixed_collection_alias_success` | success, `rendered_output_contains = ["fixed_collection_alias_success first=b length=2"]` |
| `fixed_collection_same_file_forward_capacity_rejected` | failure, `MOTH-SYNTAX-0016`, reason `invalid_collection_type.capacity_not_constant` |
| `trait_requirement_capacity_alias_success` | success, `rendered_output_contains = ["named count 1"]` |
| `type_alias_cycle_rejected` | failure, two `MOTH-RULE-0033` |
| `constant_same_file_forward_reference_rejected` | failure, `MOTH-RULE-0053` |
| `const_receiver_signature_cycle` | failure, `MOTH-RULE-0033`, message contains `next declaration in the dependency cycle` |
| `const_receiver_same_name_order` | success, `rendered_output_exact = "11"` |
| `const_receiver_carried_import_success` | success, `rendered_output_exact = "bounds=12,13 choice=8 shared=22"` |
| `const_function_folded_graph_import_success` | success, `rendered_output_exact = "folded=21,21,11,11\nconstructed=21,21,11,11\nprivate=21,11\nindependent=21"` |
| `struct_default_supplied_const_body_success` | success, `rendered_output_exact = "supplied=7 default=7"` |
| `struct_default_pending_constructor_success` | success, `rendered_output_exact = "struct_default_pending_constructor x=1 y=2"` |
| `body_local_file_visible_names_rejected` | failure, four `MOTH-RULE-0002` primaries at `2:5` with first secondary labels at `6:1` in `input/{later_type,later_value,source_alias,source_trait}/@mod.moth`. One `MOTH-RULE-0039` at `input/core_trait/@mod.moth:2:5` has no secondary-label assertion. The separate backend message check looks for `'CASTABLE_TO_I32'` and `reserved core trait` |

`binds_each_supported_type_capacity_occurrence_before_edge_deduplication`
passes with the restored patterns, so authored spans survive on the bare
capacity, the nested `Row` occurrence and the named `Grid` field. Source-order
checking remains proven by
`capacity_reference_same_file_forward_reference_is_rejected` and
`same_file_backward_constant_reference_is_accepted`. The dependency tests
`qualified_alias_target_orders_provider_declaration_before_alias` and
`qualified_alias_transitively_waits_for_fixed_capacity_constant` pin provider
selection and ordering separately from the local alias and trait cases.

### Selected-receiver and cycle witness handoff

Both programs are the recorded Phase 5 witnesses, checked from the repository
root on this tree.

| Program | Merged-tree `check --terse` result |
| --- | --- |
| Acyclic `capacity_a -> calculate -> Point.size_b signature -> capacity_b` | Exit 1, one `MOTH-RULE-0047` at `8:21` on `size_b` and no warnings: the accepted selected-signature implementation gap |
| The same program selecting `size_a` | Exit 1, one `MOTH-RULE-0033` at `3:1` on `capacity_a` and no warnings: the genuine cycle stays rejected |

The earlier full-renderer probe recorded related declarations at `6:1` then
`11:1` for that cycle. The merged-tree terse run records the primary only.

Post-syntax Task 2 must make the acyclic program render `2` while the `size_a`
variant keeps its cycle diagnostic and authored sites. Correcting the gap before
syntax would need a suspension point inside the current synchronous typed body
parser, and the numeric continuation path already requires a resolved signature.

### Syntax activation and cutover checks

These handoff checks do not gate pre-syntax closeout. G5 is a Custom Type
cutover exit check, not an activation prerequisite. The evidence is a
read-only source and case-contract survey except for the runs recorded above.

| Gate | Assigned owner | Evidence on this tree | Gap |
| --- | --- | --- | --- |
| G1. Hard Wiring/Route removal, with surviving ordinary calls, constructors, target checks and diagnostic controls | foundation/removal owner on the activation tree, verified by the syntax coordinator | The bounded Wiring foundation is still implemented, not the whole Wiring surface: `ParameterContract::{Wire, Route}` in `ast/statements/functions.rs`, `ParsedParameterContractSyntax` in `declaration_syntax/type_syntax/parse.rs`, `ExpressionOp::RouteConstruct` and `HirExpressionKind::RouteConstruct`, JS lowering, `PublicParameterContract` host-ABI rejection, the Wasm constructor-route gate and 97 `tests/cases/wiring_*` case directories. The progress matrix records Wiring parameter contracts as supported on JS/HTML with HTML-Wasm for `Wire` only, and places route application or composition, subscriptions, event delivery, channels and async outside that foundation | Removal is not integrated here; the surviving-call, constructor, target-check and diagnostic controls are unverified after removal |
| G2. Profile-independent semantic compilation and bounded required const execution, with unchanged work/memory limits, live access checks and graph-preserving publication | Stage 4 under the [compiler contract](../../compiler-design-overview.md#required-const-execution-and-deterministic-eager-folding) | `compile_project_frontend_with_inputs` takes no build profile; `profile_parity_tests.rs::{accepted_project_hands_identical_semantics_to_debug_and_release_backends, rejected_project_reports_identical_diagnostics_in_debug_and_release, local_and_package_const_graphs_keep_shared_allocations_without_const_runtime_links}`; work/memory bounds in `const_execution/budget.rs`, attempt-local storage and generations in `const_execution/storage.rs`, graph publication in `folded_value.rs` | Verify parity and unchanged bounds on the activation tree. Snapshot parity covers the HTML handoff. Separate Wasm target controls in debug and release expect `7/3` (`const_runtime_scalar_slots_wasm_success` and its `_release` variant), or reject non-empty folded graphs at compile time with `MOTH-RULE-0064`, reason `unsupported_backend_feature.non_empty_collections`, at `input/@entry.moth:7:37` (`const_runtime_graph_wasm_rejected` and its `_release` variant). These are target controls, not Wasm semantic snapshot parity or a runtime rejection |
| G3. Production provenance and access controls through calls, joins, shared children, disjoint children, replacement and last use, with invalid shared access rejected in both profiles | const execution and HIR borrow owners | The const interpreter's live checks are in `const_execution/storage.rs`. For runtime materialisation, `module_compilation/stages.rs::stabilize_call_metadata` calls `stabilize_allocation_facts`; the HIR borrow checker owns runtime joins and last use. Existing controls include `const_function_stale_retained_projection_rejected`, `const_function_stale_reinstalled_projection_rejected`, `const_receiver_disjoint_argument_success`, `const_runtime_folded_join_h1_rejected` and `const_runtime_folded_join_h3_success` | Verify the production controls above and invalid shared-access rejection in both profiles on the activation tree |
| G4. Supported imported and re-exported const callables returning named aggregates, with consumer-local evaluation and sharing-aware runtime materialisation, plus public folded-graph transport through supported exported collection values | const foundation and public-interface owners | `const_receiver_carried_import_success` imports `parcel()` returning a struct with scalar `size` and `status()` returning a choice. The fixture observes sharing from a separate `Parcel.shared()` call inside const execution. `const_function_facade_private_helper_success` tests a scalar-return facade re-export. `const_function_folded_graph_import_success` (`1/1` here) transports exported collection graphs but checks sharing inside const execution and publishes scalar observations to runtime | Direct import and facade re-export of named-return callables still need the combined consumer-local evaluation and sharing-aware runtime materialisation controls on the activation tree. Verify public folded collection transport separately. No collection re-export gate |
| G5. Whole exported nominal constant transport through direct import and re-export | coordinated Custom Type delivery | Field projection of an exported nominal const works (`facade_export_public_inferred_constant_success`). `const_record_imported_nominal_copy_rejected` rejects a projected copy (`copy record.nested`) with `MOTH-RULE-0068`; it does not exercise whole-value use of the exported nominal constant | A cutover output rather than an activation prerequisite. Direct whole-value transport and re-exported whole-value transport remain separate Custom Type exit checks |
| G6. Compact typed expressions, numeric-origin completion and ordinary nominal construction as activation inputs, and the primary-development-branch switch | syntax coordinator | The compact typed-expression representation is a delivered input: the compact expression store exists and the progress matrix records it. Numeric continuation owners exist (`ast/statements/numeric_body_completion.rs`, `ast/templates/tir/numeric_intake.rs`, `ast/generic_functions/numeric_origins.rs`). Ordinary nominal construction is covered by `struct_default_pending_constructor_success` (executed here) and `constant_generic_nominal_constructor_success` (a checked-in contract, not run in this checkpoint) | The new source grammar is a separate deliverable from the delivered representation. The syntax coordinator already owns the primary-development-branch switch and must perform it before executable source conversion |
| G7. D1, D2, the selected-capacity witness, exact-field cases and mixed-error controls carried into the syntax migration ledger | syntax coordinator with the post-syntax preparation owner | The witness results above, plus `struct_default_supplied_const_body_success` and `struct_default_pending_constructor_success` passing `1/1` here | Reconcile these obligations against the migration ledger on the activation tree. This closeout did not verify that ledger. An old spelling rejected by the new parser is not evidence that a semantic gap is fixed |

For G1, see the [official-worktree retirement verification](wiring-removal-baseline.md#phase-2-official-worktree-verification). The row above describes the earlier preparation tree. The syntax coordinator still verifies the surviving controls on the actual activation tree.

The [Phase 0 activation baseline](syntax-activation-baseline.md) records the later actual-tree replays and which checks remain cutover or post-syntax obligations.

### Witnesses for the syntax migration ledger

The [semantic rules catalogue](frontend-preparation-semantic-rules.md) records
the eight D1 examples and the D2 pair. The canonical language and compiler
references own the rules. Historical diagnostic winners describe their
inspected trees, not the migrated order.

- **D1 lexical binding.** Historical owner: `ScopeArena` lookup,
  `ScopeContext::get_reference`, `parse_symbol_statement` and
  `check_body_binding_visibility`. Stage 4 owns lexical occurrence binding
  inside typed body construction. Post-syntax Task 5 completes the missing
  diagnostics for a forward read, a self-initialiser read and a child-scope
  escape, using only proven binding and scope facts. Preserve activation after
  the initialiser, earlier-child/later-parent reuse, visible-parent collision,
  sibling reuse and complete file-visible reservation. Same-file constant
  source order is separate: Stage 2 classifies header references in
  `headers/constant_dependencies.rs`, and Stage 3 orders the declarations.
- **D2 default completion.** Stage 2's header collector merges body and default
  references today. Stage 3 `module_dependencies.rs::visit_node` rejects the
  historical function pair as a declaration cycle before the AST scheduler
  runs. Post-syntax Task 1 keeps the demand reason and call occurrence, then
  uses Stage 4's existing `const_declaration_schedule.rs`, callable
  signature/default/body owners and typed required-call collector to track
  omitted slots separately. The supplied function call through `make_default`
  must render `1`. The omitted call must report the actual default cycle with
  the omission and default sites. Current executable const recursion remains
  forbidden. Tasks 1 and 3 keep `struct_default_supplied_const_body_success`
  valid and its omitted dependency cycle invalid.
- **Selected-signature admission and completion.** Historical owner: selected
  receiver lookup (`ast/field_access/receiver_calls/*` and
  `pending_const_receiver_diagnostic` in `ast/module_ast/scope_context/lookup.rs`)
  plus typed body construction. Stage 4 owns the exact signature/type facts
  and their scheduling. Post-syntax Task 2 resumes the selected call before
  typing operands, without demanding unrelated signatures. The acyclic
  `size_b` witness must render `2` and `size_a` must keep the authored
  `MOTH-RULE-0033` cycle. Preserve same-name, forward-dependency and
  carried-import receiver controls.
- **Exact field contracts.** Stage 4 canonical nominal/alias resolution,
  member/default construction and constructor slot routing own these facts
  (post-syntax Task 3). Early and late constructors with pretyped fixed-capacity
  operands must use the same exact contract. The unpublished capacity alias
  must display its exact target rather than `None`, without demanding an
  unrelated element default.
- **Mixed validation checkpoints.** Stage 4 exact field/default owners and
  pre-trait/ordinary validation traversal (Tasks 3 and 4) must keep a failed own
  type prerequisite before its dependent validation without skipping an
  earlier independently checkable field error. Separately, Task 4 may let a
  bad trait follow a successful capacity and precede the unrelated invalid
  constant. Repairing either failure must expose the other.

### Documentation checkpoint

Independent review verified the test facts, stage owners, link targets and
handoff scope before plan retirement. The docs gate used the current compiler:

| Command | Exit | Result |
| --- | --- | --- |
| `cargo run --locked --quiet -p moth-cli --bin moth -- check docs --terse` | 0 | no errors or warnings |
| `cargo run --locked --quiet -p moth-cli --bin moth -- build docs --release` | 0 | 95 output files built |

Compared with the clean merge's release build, only `/moth/docs/progress/`
changed. Shell inspection confirmed three changed cells, unchanged table shape
and anchors and three new rendered fixture links resolving at the merge revision.

### Limitations

- No instrumented re-measurement ran in this closeout. The archived Linux counts
  stay historical: the merge retains the same capacity-slot mechanism as
  `773329c18` and corrects its comments, so the difference is documentation and
  test coverage rather than the binding mechanism. Whether this branch's later
  integration changes invalidate the recorded lookup attribution was not
  measured. A lower lookup count is not a compile-time speedup claim.
- The activation survey is source and case-contract evidence, not activation
  verification. Executed evidence on the merged tree is limited to the
  verification table, the twelve singleton runs and the two witness checks.
- One optional efficiency lead from the independent QA pass is recorded in
  [bug reports](../../bug-reports.md).

## Post-syntax activation at `73e4af1dc`

The coordinated syntax cutover passed `just validate-full`, Boracle and development/release replay. On the same tree, Rust 1.99.0 (`aarch64-apple-darwin`), Node 24.21.0, debug CLI, default features, `CARGO_BUILD_JOBS`, `MOTH_TEST_THREADS`, `RUST_TEST_THREADS`, `RAYON_NUM_THREADS` and `MATRIX_WORKERS` all set to one:

- Eight Rust occurrence, range and remapping tests passed, including `binds_each_supported_type_capacity_occurrence_before_edge_deduplication`. The HTML const/receiver intersection passed 26/26. Thirteen individual HTML controls passed, including `const_function_folded_graph_import_success`, `const_function_generational_access_success`, `const_function_memory_limit_rejected`, `custom_type_guard_disjoint_alias`, its overlap refusal and `custom_type_derived_default_graph`. No Wire or Route type or token variants were found. Borrow-analysis routes are not source types.
- All eight D1 outcomes agree with the [visibility controls](frontend-preparation-semantic-rules.md#eight-minimal-examples). Child reuse and sibling bindings pass. Forward, own-initialiser and escaped reads give `MOTH-RULE-0034` at 2:18, 2:17 and 6:12; visible parent and file collisions give `MOTH-RULE-0002` at 4:9 and 2:5; a forward file constant gives `MOTH-RULE-0053` at 1:16.
- Both [D2 pairs](frontend-preparation-semantic-rules.md#d2-default-demand-and-declaration-cycles) with `observed #I32 = select_value()` give three `MOTH-RULE-0033` primaries at 5:1, 1:1, 5:1, each labelling the opposite declaration. The supplied call must instead yield `1`. Only the omitted call needs the active default.
- The selected `size_b` signature fails at 8:21 (`MOTH-RULE-0047`). Selecting `size_a` gives `MOTH-RULE-0033` at 3:1 with 6:1 then 11:1. Giving both methods `capacity_b` renders `2`. An unknown capacity initializer in that control fails at 4:19.
- Early `Buffer(items = input)` rejects `[2 U16]` at 3:28 expecting `[U16]`; early `[65535]` fails later at 5:26 when assigned back to `[2 U16]`. Both late controls render `65535`. Both early forms must receive the fixed contract. The missing own prerequisite and independent field controls both stop at 1:21. Repairing the capacity exposes `missing_default` at 2:35 and the bad field at 2:20 respectively.
- The qualified `Wrapper(w = "wrong")` example above now stops at `first_missing` (1:18); removing that declaration exposes `second_missing` (6:14); repairing both exposes the exact `[2 Inner]` mismatch (5:30). The separate nested `Outer().value` capacity probe fails at 3:29 (`MOTH-RULE-0053`). With a successful capacity and bad trait, the unrelated constant currently wins at 1:16. Repairing it exposes `Unknown` at 7:20; repairing only the trait retains 1:16.

### Work to remove on this tree

- `headers/constant_dependencies.rs` merges const-body and parameter-default references before `module_dependencies.rs` reduces targets. Split semantic demand before this reduction, including qualified and content-source hints from shared required ranges in `headers/ordering_hints.rs`. Preserve structural and directive edges. Stage 3 retains the schedule only for const methods or Custom Type defaults. Task 1 must enable waits for free const functions too: keep the D2 regression free of receivers and nominal defaults. `ConstDeclarationSchedule` already tracks individual nominal slots; its callable visit still completes all defaults before the body. `required_calls.rs` reduces calls to paths even though `call_validation.rs` retains supplied positions. Replace the two const-body refusals in `validate_const_call_arguments` through the existing retained local and template frames, not a new body parser.
- `pending_const_receiver_diagnostic` walks the missing signature instead of waiting. `DirectiveFrame::Postfix` already retains the receiver and outer frames; resume before argument parsing. Imported callable projection rebases published signatures, defaults and executable closure through `const_materialisation.rs`. Keep provider identity distinct from consumer-local IDs.
- Bound capacities reach `resolve_one_type_alias` and `fold_collection_capacity`. `complete_custom_members` still exposes provisional shape types to constructor views. Field scheduling already retains authored roots and derives inline records children-first; replace omission-as-reference and repeated member passes, not that derived-value owner. Keep alias completeness before traits while removing `UntilAliasesPublished` replay. Recheck final publication and D1 scope evidence before measuring either parked grammar experiment.

An isolated copy counted `parse_signature_member_syntax`, the expression parser call in `parse_signature_default_expression`, `resolve_signature_contract` entry and construction after the ready check, `complete_custom_members` by pass, and each step returned by `schedule.next()` across a configured HTML project. Steps include project preparation and resumptions, not unique declarations. These are counts, not timings or per-use estimates.

| Input | Grammar members | Typed defaults | Contract attempts / constructions | Shape / prepare / publish entries | Prefix / ordinary steps |
|---|---:|---:|---:|---:|---:|
| `custom_type_derived_default_graph` | 10 | 7 | 0 / 0 | 5 / 4 / 5 | 0 / 59 |
| `struct_default_pending_constructor_success` | 5 | 3 | 0 / 0 | 4 / 2 / 2 | 0 / 50 |
| `const_function_default_call_success` | 5 | 3 | 3 / 2 | 1 / 0 / 1 | 0 / 35 |
| Alias control below | 2 | 2 | 3 / 1 | 1 / 2 / 2 | 6 / 40 |

```moth
width #I32 = 2
Holder = (n I32 = 1)
Words as [width I32]
read #{x I32 = Holder().n -> I32: return x}
value #I32 = read()
$runtime
[:[value]]
```

This control rendered `1`. Each authored default entered semantic parsing once, despite the two nominal publication visits. The old three-parse description is not a baseline for this tree.

## Task 2 selected receiver handover

Task 1 closed at `82009eef1`. Task 2 landed as local checkpoints `8eca4f074` through `e3c405362`, each with a green `just validate` run and all five worker limits set to one. The last run passed 4469 of 4469 cases. Task 2 is not closed. Plan items 1, 2, 5 and 7 are complete. Items 3, 4 and 6 wait on the three findings below.

### Delivered design

- Selecting a receiver method whose contract is pending returns the exact `RequiredFact::Contract(method)` request with the authored call site. This applies to const and runtime methods. The scheduler's `ResolveContract` step completes only that contract's type prerequisites through the existing alias and capacity owners, then resumes the suspended consumer. A nominal element's identity does not demand unrelated members or defaults.
- The eager all-signature prerequisite queue, `pending_const_receiver_diagnostic`, the `ConstSignatureDependencyUnresolved` diagnostic and the parallel pending runtime classification are deleted.
- Parser progress survives each wait in directive frames. `RetainedPostfix` keeps the receiver, typed prefix and one cursor in `progress.suspend_position`. `CopyPlace` keeps the materialised receiver, so `copy` validates its place without resolving the root again. Rejected member walks resume inside the interrupted argument list. Every consumer frame popped at resumption is pushed again when the resumed work waits again.
- A runtime receiver contract publishes its receiver key, parameter types, access and default presence before its default values. Compile-time consumers route arguments first and then reach the ordinary ready-path rejection, so they never need a runtime default value. Runtime defaults complete in the ordinary late signature pass at its existing position. That pass publishes each folded slot to the resolved signature, the early view, the generic template signature and the final catalogue. No pending default reaches HIR, public projection or donor freezing.
- The early receiver scan now resolves contracts with `DeferParameterDefaults`, so an abandoned early probe no longer folds defaults into shared stores.

### Coverage

- Integration cases `const_receiver_signature_capacity_chain_success` (`2`), `const_receiver_signature_capacity_bridge_success` (`4`), `const_receiver_signature_capacity_alias_success` (`2`) and `const_receiver_signature_capacity_cycle_rejected`. The cycle case differs from the chain case only by `size_b` to `size_a` and asserts one `MOTH-RULE-0033` with authored primary and related sites.
- `runtime_receiver_default_selected_contract_success` (`2`) declares `size` after `show` so the early scan meets a pending contract. `generic_receiver_method_success` covers a generic receiver default omitted after a scheduled const function (`13`).
- `const_receiver_named_order_rejected` and `const_receiver_stale_after_argument_rejected` cross real waits.
- Owner tests in `ast/templates/tests/ordered_construction/selection.rs` cover nesting in a return, default, template, constructor and numeric caller, two-wait `copy` places, rejected chains, forward constant defaults (`7` and `MOTH-TYPE-0001`), pending runtime classification for shared, mutable and generic receivers, retained chains, template heads (`MOTH-SYNTAX-0022`) and call-shape order (`MOTH-RULE-0054`). `copy_place_resume_reuses_saved_root_without_materialising_it_again` checks the receiver is materialised once.

### Open findings

Each finding comes from the final closure review. None is a blocker for the accepted design, but each needs a decision.

1. **Resumed constants lose the receiver catalogue.** In `type_resolution.rs` the resumed constant only receives the readiness catalogue when the module has const functions. With `Point = (value I32 = 0)`, `answer #I32 = Point(1).show(wrong = 1)`, `width #I32 = 2` and `show {this Point, n [width I32] -> I32: return 0}` in that order, the field default starts the scheduler and the contract completes. Lookup then reports `MOTH-RULE-0048` instead of `MOTH-RULE-0054` at `wrong`. Question: should every scheduled consumer receive the current catalogue, or should the completed wait hand its contract straight back to the interrupted lookup? The second keeps one owner for the selected fact and is the recommended direction.
2. **A selected method can be used before its own attachment checks.** With `Point = (show I32)`, `warmup #{-> I32: return 0}`, `answer #I32 = Point(1).show()` and `show #{this Point -> I32: return 1}` in that order, the old catalogue reported the collision `MOTH-RULE-0041`. Now the caller reaches field dispatch and reports `FieldNotMethod` at `.show()`, which hides the declaration error. The check sits in `receiver_methods.rs` behind the final catalogue build. Question: which attachment checks belong to the selected contract and must pass before use? The recommendation is to run the declaration's own collision and attachment checks when its contract publishes and keep unselected declarations in the final pass.
3. **Default presence costs a parameter walk.** `signature_members.rs` sets the retained default flag with `.any()` over the parameter list after parsing it, so functions without defaults still pay one walk. Question: can the member parser record the flag when it meets `=`, including inside nested callback signatures?

The queue in `docs/bug-reports.md` still holds two earlier Task 1 findings: extended-span dependency order and field-default operand prerequisites that run before argument routing. Plan Task 3 owns the second.

### Resuming

Fix the three findings in one slice with a regression for each witness, then run the serial gate and a fresh review. When the review is clean, tick plan items 3, 4 and 6, set the status row to Task 3 and update the roadmap entry.

### Task 2 closure

Closed on branch `moth-new-syntax` on top of `487e4ae9658152fab6edc2ab9aa67137fee587f3` (tree `8daf3ee5191734522f5d1c7874b1b1baf26e90c7`) with pinned Rust 1.99.0 (`aarch64-apple-darwin`) and local Node v26.15.0 (`Math.f16round` is `function`; `.node-version` pins 24.21.0). All three open findings were reproduced before changing production code and closed in one reviewed slice:

- **Finding A (scheduled constants share the cached receiver catalogue):** Reproduced `MOTH-RULE-0048` instead of `MOTH-RULE-0054` (`invalid_call_shape.named_argument_not_found`) on `Point = (value I32 = 0)`, `answer #I32 = Point(1).show(wrong = 1)`, `width #I32 = 2`, `show {this Point, n [width I32] -> I32: return 0}` without a warmup const function. Fixed in `type_resolution.rs` by passing `self.const_body_receiver_catalog(...)` whenever `self.has_const_functions || schedule.enabled()`. Controls in `pending_runtime_receiver_preserves_call_shape_error_order` now cover `[2 I32]` and `[width I32]`, with and without a warmup const function, bad label (`MOTH-RULE-0054`), missing required argument (`MOTH-RULE-0054`, `invalid_call_shape.missing_argument`) and valid operand (`MOTH-RULE-0053`, `compile_time_evaluation_error.constant_initializer_not_foldable`). The companion `scheduled_constant_without_warmup_suspends_on_selected_receiver_contract` confirms `declaration_wait_resumptions >= 1` for a waiting const method (note: that const method also sets `has_const_functions = true`, unlike the runtime `show {...}` witness). The pre-existing scheduler-disabled probe (removing both the field default and warmup const function) returned `MOTH-RULE-0048`: `Property or method 'show' not found for 'Point'. Available: [value]`.
- **Finding B (selected attachment validated before `FieldNotMethod`):** Reproduced `MOTH-RULE-0048` instead of `MOTH-RULE-0041` (`invalid_receiver_declaration.field_name_conflict`) on `Point = (show I32)`, `warmup #{-> I32: return 0}`, `answer #I32 = Point(1).show()`, `show #{this Point -> I32: return 1}`, and `MOTH-RULE-0048` instead of `MOTH-RULE-0041` (`invalid_receiver_declaration.nonlocal_source_type`) on the two-file wrong-file witness. Extracted shared `validate_source_receiver_method_attachment` in `ast/receiver_methods.rs` checking ownership, same-file attachment and both `TypeEnvironment` and early retained struct/choice shells (common and inactive payload fields). Carried `declaration_span` on `ReceiverMethodEntry`, `source_file` and `declaration_span` on `PendingReceiverMethod` and `nominal_source_by_path: Option<Rc<...>>` on `ConstSignaturePreparation` (populated right after `register_nominal_identities`). Guarded early validation in `lookup_receiver_method` with `context.lookups.is_none()` and `method.imported_origin.is_none()` so materialised donor methods cannot fail spuriously and post-catalogue body emission skips redundant checks. Validated colliding methods before `FieldNotMethod` in `field_member.rs` and both sites in `retained_postfix.rs`. `record_pending_receiver` retains wrong-file candidates without overwriting a valid same-file pending entry, and `pending_receiver_method` restricts wrong-file pending declarations to their declaring file or visible receiver imports. `finding_b_selected_receiver_attachment_precedes_field_not_method` and `finding_b_wrong_file_receiver_attachment_reports_nonlocal_source_type` cover ready and pending methods, ordinary, runtime retained and const-body retained postfix dispatch, inactive choice payload collisions, genuine field-only calls, unrelated same-name methods, unused invalid methods and wrong-file attachment. `runtime_receiver_catalogue_collision_stays_behind_earlier_signature_error` stays green.
- **Finding C (`has_defaults` accumulated during parse):** Added `has_defaults: bool` to `SignatureMemberParseOutputs` in `declaration_syntax/signature_members.rs` (initialized `false` at all three construction sites including `custom_type.rs`), set it unconditionally when `default_range.is_some()` (including contiguous defaults where `default_runs` is empty and recursive nested callbacks sharing `outputs`), threaded it into `FunctionSignatureSyntax::has_defaults` in both function and trait-requirement parsing, and deleted `signature_member_has_default`. Extended `function_signature_retains_default_inventory_for_zero_default_walks` with no parameters, no defaults, contiguous default, multiline default, nested-callback-only default and a following declaration without defaults.
- **Abandoned early probes:** Confirmed every early receiver contract probe (`resolve_receiver_method_signatures`, `ResolveContract`, `prepare_const_signature_shapes`) uses `SignatureDefaultMode::DeferParameterDefaults`, which skips default parsing and folding in `ast/statements/functions.rs`. `runtime_receiver_defaults_fold_once_at_their_late_position` passes with `entered_calls == 2`.

Verification (all five limits set to 1: `CARGO_BUILD_JOBS`, `MOTH_TEST_THREADS`, `RUST_TEST_THREADS`, `RAYON_NUM_THREADS`, `MATRIX_WORKERS`):

- Focused Rust controls: 19/19 passed (including new A/B/C controls and `pending_receiver_reports_exact_contract_fact`).
- HTML integration controls: `tests --list --tag const --tag receivers --backend html` listed 31 cases; `tests --tag const --tag receivers --backend html --terse` passed 31/31 (0.37s); `tests --case generic_receiver_method_success --backend html --terse` passed 1/1 (0.16s).
- Serial validation gate: `fmt-check`, `clippy`, `feature-lane-check`, `source-audit` and `first-party-deps` passed. In sandboxed `just validate`, `moth --lib` passed 9,085/9,120 with 35 sandbox-only failures (34 loopback socket tests in `projects::dev_server::*` and 1 `.git` worktree-pointer test `the_audit_report_records_the_run_and_the_repository_revision`). Rerunning `projects::dev_server::` and `the_audit_report_records_the_run_and_the_repository_revision` outside the sandbox passed 130/130 (2.55s). Remaining workspace unit tests (`cargo test --workspace --exclude moth`) passed 1,264/1,264 (including 2 doctests). `just ci-gate-integration` passed 4,469/4,469 (265.32s). `git diff --check` and `git diff --cached --check` passed.
- Independent audit: fresh `research` auditor reviewed the cumulative diff from `82009eef1` plus working tree and returned `APPROVE` with no blocking defects. Non-blocking notes recorded for optional follow-up: hoist duplicate `path_fork.component` lookup and remove `"<function>"` dummy intern in `record_pending_receiver`, avoid registering orphaned `GenericParameterList` rows on failed generic probes in `record_pending_receiver`, refresh stale default-defer comments in `resolve_receiver_method_signatures`, align `ResolveContract` match arms (`type_resolution.rs:833-840` vs `865-879`) and `parse_chain.rs:603-609` vs `663-675`.
- Residual limits noted: local Node is v26.15.0 rather than `.node-version` 24.21.0; imported-only scheduled-receiver probe was not executed separately as part of this slice and remains covered under Task 5; extended-span dependency order and field-default operand prerequisites before argument routing remain tracked in `docs/bug-reports.md` / Task 3.

Plan Task 2 items 3, 4 and 6 are ticked. Status advances to Task 3 (capture baseline on this tree before starting Task 3A).

### Task 4 closure

Closed on branch `moth-new-syntax` on top of `b2cc5ed042d480ecd62ac7676130653eba071e2a` (Tasks 3A–3C complete). `ConstantWalkScope::UntilAliasesPublished`, its `aliases_left` counter and the `drain_active` scheduler flag are deleted.

**Pre-trait prefix vs full-walk inventory:**

- *Fact production (reused across both walks):* waiting `TypeAlias` targets (`resolved_type_aliases_by_path`), folded module constants (`resolved_module_constants`), prepared const-function bodies (`prepared_const_function_bodies`), resolved callable contracts (`resolved_function_signatures_by_path`) and completed field defaults (`DeclarationValue::Default(_)`).
- *Mandatory validation (kept at its owner):* `validate_resolved_alias_completeness` in `builder.rs` before `resolve_trait_definitions`; core-trait checks on any member shapes actually demanded by waiting-alias prerequisites; full-trait validation and generic-parameter checks in `resolve_nominal_members_and_constants` for every Custom Type (including those reached during the core-only alias walk); and ordinary validation of every remaining constant, callable default and body in `declaration_lanes.ordered`.
- *Redundant work removed:* the old prefix walk traversed unrelated declarations preceding the last waiting alias in `declaration_lanes.ordered`. `resolve_constant_dependent_aliases` now passes only `waiting_alias_ids` (from `declaration_lanes.aliases` in Stage 3 order) to `ConstDeclarationSchedule::new(lanes, headers, roots, early_signatures)`, enabled for constant-dependent-alias modules by `has_constant_dependent_alias` in `module_dependencies.rs`. In the full walk (`traits_complete = true`), a Custom Type with `!members.has_field_defaults()` now performs `MemberPass::Publish` during `ResolveShape` and skips the duplicate `complete_custom_members` call on `Resolve` (and conversely calls `mark_shape_complete` when `Resolve` runs first).

**Deliberate phase-order changes:**

1. *Successful capacity + bad trait + unrelated invalid constant* (`task_4_capacity_alias_prefix_validates_trait_before_unrelated_constant`): before Task 4, `unrelated #I32 = "wrong"` failed with `MOTH-TYPE-0001` during `UntilAliasesPublished` ahead of trait resolution. After Task 4, `BAD_TRAIT = { show {This -> Unknown} }` fails with `MOTH-RULE-0035` at `Unknown`; repairing `Unknown -> I32` exposes `MOTH-TYPE-0001` at `"wrong"`, and repairing `"wrong" -> 1` keeps `MOTH-RULE-0035`.
2. *Reversed-use signature test with top-level constant-dependent aliases* (`a_default_call_needs_its_exact_signature_before_operand_typing`): before Task 4, `First as [capacity_b I32]` and `Second as [capacity_c I32]` reported `capacity_c` (`//` at byte 135) because `capacity_a -> choose -> calculate(a Second, b First)` preceded the aliases in `declaration_lanes.ordered`. After Task 4, the demand-driven pre-trait alias barrier resolves the top-level waiting alias roots in Stage 3 alias order (`First` before `Second`), reporting `capacity_b` (`//` at byte 110). The test retains reversed-use-order sorting coverage for `unresolved_const_signature_type_dependencies` via inline capacities (`calculate #{a [capacity_c I32], b [capacity_b I32]}`) and explicitly checks Stage 3 alias order for top-level aliases.

**Verification:**

- Before production edits: `task_4_capacity_alias_prefix_validates_trait_before_unrelated_constant` reproduced `MOTH-TYPE-0001` instead of `MOTH-RULE-0035`.
- After production edits: `ordered_construction` passed 243/245 before fixing the `USER_TRAIT` field marker span and the expected top-level alias order in `a_default_call_needs_its_exact_signature_before_operand_typing`; targeted rerun (`a_default_call_needs_its_exact_signature_before_operand_typing` + all 3 `task_4_` tests) passed 4/4 (0.05s), including `touched_by_alias_prerequisite` returning `MOTH-RULE-0075`.
- `cargo fmt --check -p moth` and `CARGO_BUILD_JOBS=1 cargo clippy -p moth -p moth-cli` passed cleanly.
- HTML integration suites (`MOTH_TEST_THREADS=1`, `--terse`): `--tag aliases` 125/125 (6.87s), `--tag traits` 154/154 (8.35s), `--tag structs` 114/114 (7.56s), `--tag const --tag functions` 163/163 (9.34s), `--tag const --tag receivers` 31/31 (1.50s), `--case trait_requirement_capacity_alias_success` 1/1 (0.17s), `--case core_trait_type_with_capacity_alias_rejected` 1/1 (0.03s).

Plan Task 3 item 7 and Task 4 items 1–7 are ticked. Status advances to Task 5.

### Task 5 closure

Closed on branch `moth-new-syntax` on top of `2b92bd56b7ad880ad9900de0b752cf618a7372f7` (Task 4 complete).

- **Finalisation boundary (`builder.rs`):** Added `validate_environment_finalisation` immediately before `build_resolved_public_type_roots` to reject any remaining `pending_defaults`, `pending_receivers`, active `declaration_schedule` entries, `DeclarationValue::PendingConstant` rows or `DeclarationValue::PendingDefault`/`Initializer` fields on structs and choice payloads before public-surface projection or HIR construction.
- **Extended-span dependency order (`docs/bug-reports.md`):** `task_5_extended_span_dependency_order_follows_authored_order` verifies that `Holder = (n I32 = <4 MiB>right + left)` with `left #I32 = 1 // 0` and `right #I32 = "wrong"` reports `MOTH-TYPE-0001` (`right`) for both extended (>4 MiB) and inline spans, because Task 3B deferred constant operands until `parse_signature_default_expression` parses `right + left` directly. Narrowed the bug-queue entry to note that only non-default module constants still depend on Stage 3's `HashSet` order when both operands spill to extended spans. Also removed the two resolved Task 3 entries (`Required const calls in struct field defaults` and `A const body constructs a later struct against a stale field shell`).
- **D1 lexical diagnostics:** Verified all eight D1 semantic outcomes remain intact (`scope_semantics` passes 1/1), `render/subject.rs` emits neutral `"conflicting declaration here"` for later declarations in `DUPLICATE_DECLARATION`, and `scope_context/lookup.rs` keeps proven namespace/type-alias/`start_body_binding_spans` explanations without adding diagnostic-only body or descendant-frame scans.
- **Imported-only scheduled-receiver probe (`selection.rs`):** Added `task_5_imported_only_scheduled_receiver_resolves_and_validates`, exercising a provider exporting `Point` + `show` and a consumer with a scheduled Custom Type default (no local const functions) for both valid folded output (`7`) and bad-label rejection (`MOTH-RULE-0054`, `invalid_call_shape.named_argument_not_found`).

**Verification:**

- Rust unit tests: `ordered_construction public_interface generic_functions` passed 521/521 (2.27s), including `validate_environment_finalisation`, `task_5_extended_span_dependency_order_follows_authored_order` and `task_5_imported_only_scheduled_receiver_resolves_and_validates`.
- `cargo fmt --check -p moth` and `CARGO_BUILD_JOBS=1 cargo clippy -p moth -p moth-cli` passed cleanly.
- HTML integration suites (`MOTH_TEST_THREADS=1`, `--terse`): `--case scope_semantics` 1/1 (0.04s), `--tag generics` 355/355 (37.79s), `--tag imports` 67/67 (12.94s), `--tag const --tag functions` 163/163 (9.03s), `--tag const --tag receivers` 31/31 (1.44s), `--tag structs` 114/114 (7.27s), `--tag const --tag imports` 18/18 (3.81s), `const_function_folded_graph_import_success` 1/1 (0.20s), `numeric_known_shape_shared_pair_runtime` 1/1 (0.19s), `const_receiver_template_sites` 1/1 (0.18s), `const_receiver_uncalled_runtime_operation_rejected` 1/1 (0.02s).
- Docs debug/release parity: `moth check docs --terse` clean (1.52s) and `moth build docs --release` built 95 output files (1.52s).

Plan Task 5 items 1–7 are ticked. Status advances to Task 6.

### Task 6 closure

Reassessed both parked syntax experiments on top of `3fb8b1b52329477147ee443f27c0f6b2f3d94887` (read-only audit plus focused expression-boundary verification). Both candidates are **rejected**; keep the current parser and canonical token-owner architecture.

1. **Collection-item / map-key boundary prewalk (`EntryEnd::ItemOrKey`):**
   - *Current state:* `src/compiler_frontend/ast/statements/collections.rs:1262` still calls `create_complete_expression_until` (`src/compiler_frontend/ast/expressions/parse_expression.rs:1613`), alongside `match_headers.rs:130, 515` and `if_headers.rs:684`. The map-value arm (`EntryEnd::Value`) parses directly with `create_expression_with_trailing_newline_policy` and has no boundary prewalk.
   - *Assessment:* The window scan is a lightweight `NestingDepth` walk that jumps over child brackets via `AstCursor::skip_current_bracket` (`src/compiler_frontend/ast/cursor.rs:287`, backed by `bracket_closer_position`) before restoring the cursor and calling the single typed expression parser. It is not a second grammar or argument-head cache. Replacing it with a neutral operand-and-endpoint producer would require adding a new expression syntax representation shared across collection literals, `match` heads and `if` heads while retaining the typed expression parser.
   - *Decision:* **Reject.** Retain `create_complete_expression_until`.
2. **Whole-body fragments:**
   - *Current state:* Ordinary bodies, generic templates (`GenericFunctionBody::Source` / `Materialised` in `src/compiler_frontend/ast/generic_functions/templates.rs:35`) and imported donor bodies (`frozen_syntax.rs`) already share immutable `Arc<SourceTokens>` with checked `TokenRange` / `TokenSequenceId` and zero token duplication, while semantic typing differs per concrete substitution and consumer-local identity domain (`TypeId`, `ExprId`, visibility).
   - *Decision:* **Reject.** No probe switches, temporary Cargo features or dead fragment records remain in `src/` or `Cargo.toml`.

**Verification:** `expression_dispatch_tests` + `parse_expression_literals_tests` passed 41/41 (0.17s), covering adjacent operands, casts/boundary catches, note rejections and numeric literals.

Plan Task 6 items 1–5 are ticked. Status advances to Task 7.

### Task 7 closure

Completed shared frontend preparation after syntax on branch `moth-new-syntax` (Tasks 1–7, commits `148b64163` through `bcb70653b`, plus this completing closeout commit).

- **Cumulative independent review:** Fresh `research` auditor reviewed `487e4ae96..bcb70653b` (44 files, +1937/-253) and returned **`APPROVE`** with zero blocking defects.
- **Review hygiene fixes applied in this commit:**
  1. Added `impl Drop for ConstDeclarationSchedule<'_>` in `src/compiler_frontend/ast/module_ast/environment/const_declaration_schedule.rs` to clear `early_signatures.borrow_mut().declaration_schedule = None` on exit.
  2. Tightened `validate_environment_finalisation` in `src/compiler_frontend/ast/module_ast/environment/builder.rs` to assert `early.declaration_schedule.is_none()`.
  3. Deduplicated `compile_multi_file_receiver_fixture` in `src/compiler_frontend/ast/templates/tests/ordered_construction/selection.rs` shared by `finding_b_wrong_file_receiver_attachment_reports_nonlocal_source_type` and `task_5_imported_only_scheduled_receiver_resolves_and_validates`.
  4. Cleaned up `task_5_extended_span_dependency_order_follows_authored_order` in `src/compiler_frontend/ast/templates/tests/ordered_construction/declarations.rs` (removed 4 MiB string dump from assertion text and asserted `primary_span.local().inline_range().is_none()`).
- **Non-blocking audit notes retained for awareness:** unverified edge case if a type-level capacity constant appeared inside a default body expression without also being named on the field/callee type; minor `format_terse_compilation_result` repetition in `task_3a_*` tests; redundant omission check in `custom_type_constructor.rs:670-674`; pre-existing `ResolveContract` match-arm asymmetry (`type_resolution.rs:831-847` vs `875-882`).
- **Benchmark check (`just bench-frontend-check` at `bcb70653b`):** Passed 76/76 cases (10 measured iterations, suite average `132.43 ms`). Key medians: `docs_frontend` `1393.31 ms` (stddev `23.72`), `fold_stress_frontend` `30.12 ms` (`0.43`), `default_parameters_32_frontend` `33.27 ms` (`0.39`), `collection_stress_frontend` `222.75 ms` (`5.04`), `environment_stress_frontend` `26.91 ms` (`0.50`), `constant_chain_512_frontend` `43.27 ms` (`0.15`), `nominal_scaling_320_frontend` `70.20 ms` (`8.31`), `generic_scaling_160_frontend` `1335.58 ms` (`28.17`).
- **Targeted hygiene verification:** `cargo fmt -p moth` clean; `ordered_construction public_interface generic_functions` passed 521/521 (2.26s).
- **Pre-existing clippy fix for `clippy-features`:** removed needless `&` at `src/build_system/tests/compile_project_frontend_tests/package_materialisation_tests.rs:5975` (`&format!(...)` → `format!(...)`).
- **Full validation gate (`just validate-full`, split cleanly for sandboxed vs `.git`/loopback-socket commands, all worker limits = 1):**
  - `fmt-workspace-check`, `clippy`, `clippy-features`, `feature-lane-check` (0 findings), `source-audit` (1,772 files, 0 findings), `first-party-deps` (31 files, 88 JS sources, 0 findings), `test-honesty-audit` (1,773 files, 1,028 own tests, 0 hard findings, 0 integrity findings) and `timers-erasure-check` all passed.
  - `ci-gate-integration` passed 4,469/4,469 (278.26s); `ci-gate-docs` clean (1.52s).
  - Unit tests: remaining workspace crates passed 1,264/1,264 (including 2 doctests); `moth --lib` passed 8,985/9,020 sandboxed with the 35 expected loopback-socket / `.git` sandbox failures, and rerunning `projects::dev_server::` + `the_audit_report_records_the_run_and_the_repository_revision` outside the sandbox passed 130/130 (2.35s).
  - `bench-ci` passed (150 standard benchmark cases preflighted) and `bench-scaling` passed all 14/14 scaling series within budget (`nominal_members` `n^0.87`, `constant_chain` `n^0.83`, `generic_instantiation` `n^1.07`).
- **Plan retirement:** `docs/roadmap/plans/frontend-preparation-after-syntax-plan.md` is retired and its roadmap entry removed. Const execution resumed at Phase 5 after this handoff. The [progress matrix](../../docs/progress/@entry.moth) records current support.

## Initial source review record

This review checked source ownership, repeated parser entry, retained Phase 5 roots, declaration scheduling and the preparation/publication boundaries against the stated baseline. It also checked the report's relative implementation links, reference labels, ASCII text and trailing whitespace. No implementation or test fixture was changed.

`command -v cargo rustc moth just` found none of those executables on the review environment's `PATH`. The capacity witness, proposed cycle and compiler or documentation builds were not executed by this source review. The documentation-gate command and its result are recorded in [Retained-slice verification](#retained-slice-verification). Source inspection and document checks do not replace that gate or establish a passing compiler result.

## Implementation references

Links point into the current repository. Function names in the text are the primary anchors so line movement does not turn this into a mixed-snapshot inventory.

[pipeline]: ../../../src/compiler_frontend/pipeline.rs
[header-types]: ../../../src/compiler_frontend/headers/types.rs
[header-dispatch]: ../../../src/compiler_frontend/headers/header_dispatch.rs
[header-preparation]: ../../../src/compiler_frontend/headers/parse_file_headers.rs
[declaration-syntax]: ../../../src/compiler_frontend/declaration_syntax/declaration_shell.rs
[type-syntax]: ../../../src/compiler_frontend/declaration_syntax/type_syntax/parse.rs
[signature-syntax]: ../../../src/compiler_frontend/declaration_syntax/signature_members.rs
[file-parser]: ../../../src/compiler_frontend/headers/file_parser.rs
[token-scan]: ../../../src/compiler_frontend/utilities/token_scan.rs
[constant-dependencies]: ../../../src/compiler_frontend/headers/constant_dependencies.rs
[qualified-references]: ../../../src/compiler_frontend/headers/qualified_references.rs
[ordering-hints]: ../../../src/compiler_frontend/headers/ordering_hints.rs
[binding-builder]: ../../../src/compiler_frontend/headers/binding_environment/builder.rs
[symbol-collection]: ../../../src/compiler_frontend/headers/symbol_collection.rs
[module-symbols]: ../../../src/compiler_frontend/headers/module_symbols.rs
[module-dependencies]: ../../../src/compiler_frontend/module_dependencies.rs
[type-hint-binding]: ../../../src/compiler_frontend/headers/dependency_canonicalization.rs
[alias-targets]: ../../../src/compiler_frontend/ast/module_ast/environment/type_aliases.rs
[capacity-type-owner]: ../../../src/compiler_frontend/ast/type_resolution/collections.rs
[selected-receiver-lookup]: ../../../src/compiler_frontend/ast/field_access/receiver_calls/source_methods.rs
[environment-builder]: ../../../src/compiler_frontend/ast/module_ast/environment/builder.rs
[type-resolution]: ../../../src/compiler_frontend/ast/module_ast/environment/type_resolution.rs
[function-signatures]: ../../../src/compiler_frontend/ast/module_ast/environment/function_signatures.rs
[constant-resolution]: ../../../src/compiler_frontend/ast/module_ast/environment/constant_resolution.rs
[const-schedule]: ../../../src/compiler_frontend/ast/module_ast/environment/const_declaration_schedule.rs
[functions]: ../../../src/compiler_frontend/ast/statements/functions.rs
[call-validation]: ../../../src/compiler_frontend/ast/expressions/call_validation.rs
[local-declarations]: ../../../src/compiler_frontend/ast/statements/declarations.rs
[body-dispatch]: ../../../src/compiler_frontend/ast/statements/body_dispatch.rs
[body-symbol]: ../../../src/compiler_frontend/ast/statements/body_symbol.rs
[loop-headers]: ../../../src/compiler_frontend/ast/statements/loop_headers.rs
[choice-patterns]: ../../../src/compiler_frontend/ast/statements/match_patterns/choice.rs
[expression-parsing]: ../../../src/compiler_frontend/ast/expressions/parse_expression.rs
[call-arguments]: ../../../src/compiler_frontend/ast/expressions/call_arguments.rs
[curly-dispatch]: ../../../src/compiler_frontend/builtins/expression_parsing.rs
[curly-literals]: ../../../src/compiler_frontend/ast/statements/collections.rs
[generic-validation]: ../../../src/compiler_frontend/ast/generic_functions/body_rules.rs
[emitter]: ../../../src/compiler_frontend/ast/module_ast/emission/emitter.rs
[const-materialisation]: ../../../src/compiler_frontend/ast/generic_functions/materialisation/const_materialisation.rs
[module-input]: ../../../src/compiler_frontend/module_compilation/prepared.rs
[module-service]: ../../../src/compiler_frontend/module_compilation/service.rs
[prepared-source]: ../../../src/build_system/create_project_modules/prepared_source.rs
[module-preparation]: ../../../src/build_system/create_project_modules/module_preparation.rs
[canonical-compilation]: ../../../src/build_system/create_project_modules/compilation/canonical.rs
[cli]: ../../../crates/moth-cli/src/cli.rs
[name-diagnostics]: ../../../src/compiler_frontend/compiler_messages/diagnostics/families/names_declarations.rs
[scope-lookup]: ../../../src/compiler_frontend/ast/module_ast/scope_context/lookup.rs
[label-renderer]: ../../../src/compiler_frontend/compiler_messages/render/context.rs
[required-calls]: ../../../src/compiler_frontend/ast/const_values/required_calls.rs
[cycle-diagnostics]: ../../../src/compiler_frontend/compiler_messages/diagnostics/families/project_config.rs
[cycle-renderer]: ../../../src/compiler_frontend/compiler_messages/render/payload.rs
[case-file-visible]: ../../../tests/cases/body_local_file_visible_names_rejected
[case-closed-child]: ../../../tests/cases/diagnostic_closed_entry_blocks_keep_scope_errors
[case-handler-scope]: ../../../tests/cases/catch_handler_binding_scoped_to_handler
[case-unknown-namespace]: ../../../tests/cases/unknown_value_unique_namespace_guidance_rejected
[case-mutual-cycle]: ../../../tests/cases/const_function_mutual_cycle_rejected/expect.toml
[case-default-cycle]: ../../../tests/cases/qe_qualified_default_cycle_rejected/expect.toml
[case-qualified-cycle]: ../../../tests/cases/const_function_qualified_cycle_rejected/expect.toml
[label-tests]: ../../../src/compiler_frontend/compiler_messages/diagnostics/tests/label_text_tests.rs
