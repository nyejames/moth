# Shared frontend preparation investigation

> **For agentic workers:** Investigate one bounded question at a time. Follow the repository rules, read the owning authorities and report evidence before expanding a prototype. Each retained implementation slice must remove its superseded path and finish with the Slice review below.

**Goal:** Make preparation and AST construction share useful syntax and declaration facts, reduce repeated work and establish earlier invariants that shorten dependency-constrained semantic construction.

**Architecture:** Parse provider-independent structure once, bind occurrences when their visibility is known and carry those facts into the existing semantic owners. Separate declaration identity and shape from exact types, defaults, bodies and required values. Reuse the existing type resolver, numeric construction, TIR, const evaluator and declaration scheduler. The investigation chooses the smallest retained representation and completion protocol that serve these consumers.

**Tech stack:** Rust, source-owned Moth tokens, declaration syntax, bound module headers, typed AST, existing integration cases and frontend measurement tools.

**Status:** Active investigation. The source survey, semantic catalogue and executable baseline are available. Const-function Phase 5 continuation is paused.

**Current slice:** Task 3's approved per-body fragment is parked at the [shared operand grammar gate](../evidence/frontend-preparation-findings.md#task-3-fragment-implementation-gate). The measured Task 2.1 binding slice remains in the compiler. Task 2.2 keeps the ordered pre-trait prefix after the [diagnostic precedence probe](../evidence/frontend-preparation-findings.md#task-22-receiver-free-capacity-demand), and Task 1 remains parked at the unpublished capacity-alias gate.

**Open choices:** Representation and completion-protocol choices require experimental evidence. D1 and D2 are settled in the canonical references.

## Authorities and evidence

Read the [compiler authority](../../compiler-design-overview.md), [build authority](../../build-system-design.md) and [data-layout authority](../../compiler-data-layout-design.md) in full for this cross-stage work. Follow the [language routing reference](../../developer-docs/language/overview.mtf) to every affected canonical semantic page. The [style guide](../../developer-docs/style-guide/style-guide.mtf), [testing guide](../../developer-docs/style-guide/testing.mtf) and [validation guide](../../developer-docs/style-guide/validation.mtf) own implementation and gate policy.

Two evidence documents accompany this plan:

- [Preparation findings](../evidence/frontend-preparation-findings.md) maps current producers, retained facts, consumers, repeated work and deletion targets. It includes the exact recorded Phase 5 capacity witness.
- [Semantic rules](../evidence/frontend-preparation-semantic-rules.md) catalogues 24 rules, the invariants they permit, proof prerequisites and limits. It includes eight visibility examples and the default-cycle decision.

The source survey inspected the paused Phase 5 tree at 5ead3f849908de5c4627347576f0d5a7ec3ae490. That is evidence from work already performed, not an instruction to ignore a newer agreed implementation base. Recheck changed owners when execution begins. Keep the accepted syntax design and the measured implementation baseline separately identified.

## Agreed direction and scope

The owner has made this shared architecture investigation the next priority. Earlier parsing and declaration preparation should do as much useful work as their inputs permit. Every move needs a retained output and an identified later operation that disappears. Moving an operation earlier while its old consumer repeats it does not fulfil the design.

This applies to ordinary functions, defaults, constants, templates, generic materialisation and imported bodies where their grammar is shared. A const-only scanner or cache is not the intended architecture. Moth's explicit signatures, restricted type language, nominal identity and bounded inference should remove unnecessary search and reconstruction.

Earlier work is especially valuable when it can run before dependency ordering or provider readiness. Measure actual scheduling as well as stage placement. Fixed-source preparation already has parallel workers. Dynamic discovery and module publication have serial paths for separate reasons. Changing their names or adding work to them does not create parallelism.

The owner permits changing earlier stage-placement guarantees, internal readiness boundaries and historic diagnostic precedence when the design benefits. Record each accepted replacement in the permanent authority with the owning implementation slice. Preserve source semantics except where D1, D2 or another explicitly identified language decision changes them.

The investigation may implement bounded branch prototypes and retain successful coherent slices. It does not automatically resume the remaining const feature work or merge the separate syntax branch. A retry wrapper can be a diagnostic experiment, but becomes a production choice only if evidence rules out a simpler shared owner and its cost is accepted.

## Accepted decisions and remaining investigation choices

| Decision | Accepted direction and present status | Required follow-through |
| --- | --- | --- |
| **D1. Local visibility activation** | **Accepted.** Ordinary locals become visible after their initialiser. An earlier child binding may reuse a later parent's spelling. Already visible parent names remain reserved. | Verify the eight catalogue examples against the canonical binding/shadowing rules. Keep lexical visibility separate from numeric completion and file-wide reservation. Rejection diagnostics must explain the actual visibility failure. |
| **D2. Default dependencies and cycle legality** | **Accepted.** Judge the default/body example by the particular facts needed. A supplied slot does not demand its default. Recursive const executable bodies and genuine prerequisite cycles remain rejected. | Implement the supplied-slot success and omitted-slot rejection in the catalogue. The surveyed whole-declaration graph still rejects both. Preserve validation of every authored default and explain the actual cycle with authored evidence. |
| **D3. Diagnostic scheduling** | **Policy accepted.** Keep deterministic source-based ordering, precise spans, typed failure lanes and one primary error per failing ordinary body. Earlier syntax errors may precede semantic errors that historically ran first. | Compare malformed syntax, unavailable providers, invalid defaults and mixed body errors. Specify exact precedence at producer boundaries when their ownership changes. Broader statement recovery is a separate scope. |
| **D4. Retained syntax granularity** | Prefer source-owned compact rows or separately releasable body/default fragments. Retain grammar once without retaining a second typed semantic graph. **Representation open.** | A complete consumer replacement, bytes/capacities, peak overlap, remap cost and last-reader lifetime across ordinary, generic and provider paths. |
| **D5. Early occurrence identity** | Reuse existing declaration paths and ParsedTypeRef ownership first. Separate schedule position from identity if a dense early ID materially simplifies consumers. **Representation open.** | Compare a compact occurrence binding table with consuming the existing parsed owner. Demonstrate removed lookups and account for added storage/remapping. |
| **D6. Remaining semantic prerequisites** | Expose known nominal/member contracts early and require only the selected facts. Extend the existing finite completion machinery where actual late dependencies remain. **Protocol open.** | The acyclic capacity witness, its selected-cycle control and concrete generic/numeric cases establish which edges are early and which need semantic completion. |

D1 and D2 are accepted source semantics. D3 establishes diagnostic principles whose exact scheduling follows the chosen producer boundaries. D4-D6 retain implementation choices with performance and diagnostic consequences. The owner accepted the recommended directions and requires clear helpful diagnostics. A prototype's accidental behaviour cannot replace those rules.

### Existing stage clauses under investigation

The owner's earlier-preparation direction authorises investigating these specific contract replacements. A successful retained implementation updates the named authority in the same slice, so later agents do not restore the superseded boundary.

| Surveyed compiler clause | Candidate replacement and preserved responsibility |
| --- | --- |
| Stage 2 retains header shells and body ranges, while Stage 4 parses executable bodies | Shared provider-independent syntax preparation may retain complete body/expression grammar. Contextual typing, required evaluation and validated semantic operations remain with their existing compiler owners. |
| Typed semantic expression ownership says the compiler does not add an untyped whole-program AST and constructs typed IR while parsing | D4 may replace this clause with a bounded source/body syntax owner that removes later grammar work. Retention granularity and lifetime require evidence. It does not add a second typed graph or move semantic authority to HIR. |
| Stage 3 excluded executable-body inspection and required linear AST consumption | The accepted D2 clarification now permits exact const prerequisite completion without collapsing contracts, bodies and defaults. The investigation chooses how to establish more prerequisites early. Stage 3 gains no body scanner and ordinary runtime call edges do not become declaration dependencies. |

### Proposed ownership contract

These are fact boundaries, not a requirement for six new passes or six copies of a source file.

| Fact | Earliest useful producer and retained output | Later work that can disappear |
| --- | --- | --- |
| Grammar and lexical structure | Per-source preparation retains declaration, expression, statement, directive and scope structure with source occurrences | Repeated boundary grammar, attachment parsing, local-binding scans and adopted AST token parsing |
| Name and type-reference selection | Binding uses complete file visibility plus lexical scope/activation rules and records the selected identity | Repeated spelling lookup, alias reselection and whole-body name filtering |
| Nominal and callable structure | Declaration preparation retains member/slot names, access forms, result arity, known nominal origins and authored defaults | Rebuilding shells solely to recover structure or enumerating unrelated receiver methods |
| Exact types and effective defaults | Existing semantic owners complete aliases, capacities, generic substitutions and defaults from explicit prerequisites | Repeated successful resolution and provisional defaults reparsed during shell rebuilding |
| Typed body and required values | Existing AST, numeric, TIR and const owners consume the prepared facts and retain genuine pending roots | Token replay after a semantic wait and duplicate evaluators or typing paths |
| Published module | The current compiler service completes validated facts before atomic external publication | Consumer-side reconstruction from donor indexes or partial interfaces |

For a known nominal receiver, bind its selected method before demanding unrelated method signatures. A declared nominal result or field can carry that identity through an expression even while a fixed capacity elsewhere remains pending. This does not authorise a second expression type checker in preparation. Numeric operators, unresolved generic evidence and callback body targets keep their real semantic prerequisites.

Exact signature types, authored default presence, effective default availability and completed default values are separate facts. A supplied call needs its slot contract. An omitted slot also needs the relevant default. Every authored default still receives declaration-owned validation and required folding before final publication. Under accepted D2, the supplied-slot example is legal when its actual prerequisites are acyclic, while the omitted-slot default cycle remains invalid.

Unavailable capacity values must have an explicit pending state. A growable collection or builtin NONE cannot be consumed as a completed stand-in for a fixed type. Nominal identity can exist before members complete, but generic-instance caches must not publish provisional members as final substituted fields.

### Graph and lifetime boundaries

Keep structural provider/file discovery, lexical binding, declaration prerequisites, authored semantic validation and selected executable dependencies distinct. An ordinary runtime body reference is not automatically a declaration-ordering edge. Both branches of ordinary static if remain semantically checked. Removing an inactive executable edge cannot retract an authored provider or file dependency.

The current declaration scheduler already uses an explicit heap stack and retained typed roots. Start there. Identify an actual remaining re-entry path before proposing another stack, worklist or query system. A completion wait must name the missing fact, retain the owned work already performed and resume only affected consumers. An absent fact is neither a successful type nor an infallibility proof.

Preparation reuses canonical source tokens, numeric spelling and path syntax. Workers retain their live span owners through diagnostic completion and merge string/path deltas in canonical order. Binding and syntax records must be remapped before use. Scheduling order must not allocate semantic identity. Ordinary completion may release syntax after its last reader, while generic/provider materialisation can require a longer owner lifetime.

### Accepted design compatibility

The catalogue pins the separately accepted moth-new-syntax design at 6b7446c463341d51a358524fb3ebc34adf6600d9. Before fixing a durable grammar or prepared record, check it against the coordinated syntax changes, Custom Types, constrained closures and Wiring retirement.

Constrained callback parameters and fields can have known signatures without known body targets. Declaration-owned anonymous children can retain hidden nominal identity across boundaries. Effective inline defaults can derive from child completion. Ordinary Custom Type identity survives compile-time values. These invalidate permanent assumptions that all calls target named bodies, all anonymous types are local-only or every default is an authored expression.

This is a compatibility review, not a second syntax implementation. Use one grammar for the selected implementation baseline. Reconcile branch ancestry explicitly before an implementation cutover, and avoid adding unused callback variants or preserving Wiring as a new permanent preparation concept.

## Investigation tasks

### Task 0: Establish the executable baseline and decision record

**Owners:** The two evidence documents, existing test manifest and the current compiler service. No implementation change is required for this task.

- [x] Inspect the paused Phase 5 preparation/AST paths and separate source observations from proposed replacements.
- [x] Catalogue semantic proof boundaries and identify the accepted syntax compatibility constraints.
- [x] Record the owner's acceptance of D1, D2 and the diagnostic principles in the relevant canonical clauses and this plan.
- [x] On a toolchain-equipped host, record the base commit, Rust version, build configuration and worker settings. Run the recorded capacity witness and its cycle control from the findings document. Capture the exact primary code/span and successful control output.
- [x] Run the existing scope, default, type-alias and const-receiver cases selected below. Record selected test counts. A zero-test filtered run supplies no evidence.
- [x] Inspect mixed-error inputs that can expose earlier syntax precedence. Compare the diagnostic cause and authored labels separately from the first-error ordering.

**Exit:** A reproducible baseline ledger. Historical MOTH-RULE-0047 and expected rendered 2 remain labelled handoff evidence until rerun. D1/D2 source expectations are settled. Record differences between accepted semantics and the baseline implementation without treating them as passing results.

### Task 1: Consolidate declaration defaults before extracting all body grammar

**Primary owners:** [type resolution](../../../src/compiler_frontend/ast/module_ast/environment/type_resolution.rs), [function/member conversion](../../../src/compiler_frontend/ast/statements/functions.rs), [const signature/default completion](../../../src/compiler_frontend/ast/module_ast/environment/function_signatures.rs) and [call validation](../../../src/compiler_frontend/ast/expressions/call_validation.rs).

- [x] Trace prepare_nominal_member_shells, walk_stage_three_declarations and strict member completion to their parse_signature_default_expression calls. Count actual parser entries at those operations.
- [ ] Reuse the Phase 5 separation between signature type contracts, pending defaults and completed defaults. Prototype one declaration-owned completion route for struct-field and parameter defaults using existing canonical ranges first. Preserve the baseline prohibition on choice payload defaults.
- [ ] Preserve the real early constructor consumer of ParameterDefault::Authored. Replace its readiness demand before deleting authored-default splicing. Preserve declaring scope, exact receiving type, source provenance and caller operand order.
- [ ] Ensure each default is semantically parsed once per required context and resumes from its retained typed root. Distinct concrete generic or consumer contexts still perform their required semantic work.
- [ ] Run the relevant default cases and compare typed-parse, completion and shell-conversion counts. Use the D2 pair as the accepted success/failure target. If exact prerequisite changes belong in Task 2, record the remaining implementation gap rather than claiming that default consolidation alone implements D2.
- [ ] Remove superseded repeated parser calls and readiness state in the same retained slice. Document how future derived defaults fit the one owner without implementing them now.

**Exit:** A smaller default lifecycle with unchanged required validation, a named deletion and measured operation counts. Use the existing expression row and scheduler for any pending slot. Reject a candidate that merely adds another const-only default cache.

### Task 2: Bind type uses and selected nominal prerequisites earlier

**Primary owners:** [ParsedTypeRef](../../../src/compiler_frontend/datatypes/parsed.rs), [header preparation](../../../src/compiler_frontend/headers/parse_file_headers.rs), [binding](../../../src/compiler_frontend/headers/binding_environment/builder.rs), [module symbols](../../../src/compiler_frontend/headers/module_symbols.rs), [type resolution](../../../src/compiler_frontend/ast/module_ast/environment/type_resolution.rs) and [const scheduling](../../../src/compiler_frontend/ast/module_ast/environment/const_declaration_schedule.rs).

- [ ] Inventory named type, alias and capacity occurrences and their existing declaration paths. Identify the visibility and member-shape facts available before ordering.
- [ ] Compare binding the existing parsed owner with a compact occurrence table. Avoid a mirrored recursive bound-type language. Keep canonical type interning in its current owner.
- [ ] Follow known nominal constructors, declared returns and fields to the selected receiver method. Record its actual signature prerequisites without preparing every method on the nominal.
- [ ] Reproduce and fix the acyclic capacity chain and accepted supplied-default case through this shared information path. Selected-signature and omitted-default cycles must still fail with their actual authored dependency witnesses.
- [ ] Exercise local aliases, carried imported values, private provider constants and unresolved numeric/generic controls. Verify eager generic-instance substitution never caches unfinished members as final types.
- [ ] Count removed textual lookups, receiver-catalog scans and signature attempts. Compare the added occurrence/remap storage. Retain a new dense identity only if it improves the complete path.

**Exit:** The capacity witness succeeds for the right dependency reason, the real cycle remains rejected and shared consumers reuse bound type facts. An all-method dependency edge or lookup callback that recursively enters another parser is not a completed solution.

#### First Task 2 slices

Use `ParsedTypeRef` as the first binding owner. In `bind_module_headers`, once `FileVisibility` is complete, annotate the existing named, qualified and bare-capacity leaves for alias targets and struct member types with their proven module-local `PathId`. Keep the authored spelling and span. Count only selections the normal lookup would make, including declaration-site generic shadowing. Unknown names, namespace value misuse, trait contexts, external types and projected imports keep their existing semantic lookup and diagnostic paths where the binding pass cannot prove the same selection. A binding hit establishes identity. Exact `TypeId`, generic substitution, nominal member readiness and the value of a capacity still come from Stage 4. [Source trace and executed controls](../evidence/frontend-preparation-findings.md#task-2-alias-and-nominal-type-ownership)

| Fact | Writer and lifetime | Read contract |
| --- | --- | --- |
| Bound type or capacity use | Header binding enriches the existing occurrence after preparation merges source IDs and interned names. Its path and authored location travel with the parsed owner through the issuing module's last type read. | The ordinary graph can keep projecting canonical local edges. An exact request reads the occurrence in the original type traversal order and distinguishes a capacity from the same target's use in a default. A later cross-module consumer uses stable origin bindings or rebinds the source occurrence. |
| Nominal identity and exact members | The AST builder registers identity first. Its existing member resolver owns the completed member definitions and constructor view. | A plain nominal element such as `Inner` in `{capacity Inner}` needs identity. Constructor operands and member selection need the relevant exact contract. A generic application uses the existing interner and substituted-member owner. Readiness must prevent cached provisional members or use the existing canonical refresh where its contract permits. |
| Alias and folded capacity | `resolve_one_type_alias` publishes a completed target in the existing alias map. The normal constant session completes the declaration and writes folded content to `ConstValueStore`. The existing capacity checker requires explicit source constant provenance, exact `I32` type and a positive value. | Exact resolution returns a completed `TypeId`, an unavailable bound prerequisite with its authored site, or the existing diagnostic. The declaration stack services that particular fact before resuming. Ordinary declaration and authored-default validation keep their own completion state. |

An inline successful local selection has a four-byte `Option<PathId>` payload. The three covered uses in the unpublished witness are `Wrapper.w`'s `Alias`, the `Inner` element and `capacity`. Current larger enum variants may absorb those fields. Measure `size_of` for both parsed enums and affected enclosing records before retaining the change, and include the peak where Stage 3 clones headers. With a compact side table, an illustrative owner-local index and target cost eight bytes per tagged hit if the tag fits the index. A span-keyed row can cost sixteen bytes with its role and alignment. That adds table allocation, owner ranges or a stable lookup anchor, and a remap/lifetime obligation if carried across another preparation boundary. A span alone is not a proven unique occurrence ID. Use the compact table only if inline layout or sharing costs more on measured inputs and the table removes a lookup used by both binding and AST. These are payload estimates. Count actual peak overlap and removals with the data-layout checks before accepting either form.

1. **Bind and consume.** On the current compiler, bind the supported roots once after visibility is available and consume proven hits in alias waiting and semantic type/capacity resolution. Remove the repeated visibility selection in `aliases_waiting_for_constants` for covered roots and the second spelling lookup for the same bound leaf. Retain the ordinary ordering and trait readiness barrier in this checkpoint. `Header.capacity_references` still has graph and callable readers. Identify its last readers before proposing removal. Run `fixed_collection_alias_success`, `trait_requirement_capacity_alias_success` and `generic_dependency_alias_concrete_alias_success`, plus focused bare/qualified local, generic shadowing and type/value misuse checks. Assert occurrence ownership before target dedup and measure layout, lookup attempts and remaps. Binding alone does not change the historical CLI results for the unpublished alias or the receiver witness.
2. **Request only the exact fact.** Once the priority gate below is resolved, add bounded alias target and member work on the existing scheduler, with readiness read from canonical maps. Start with the no-receiver unpublished alias. Its current linear path must gain exact demand separately from the existing `enabled()` gate for callable preparation. A type request follows the semantic type walk's check order, including element validation before capacity folding. Required work completes or fails before its parent resumes. Keep the pre-trait alias completeness guarantee, same-file visibility and forward-reference checks, and ordinary provider/directive and declaration order. The eventual deletion target is the ordinary prefix used solely to make aliases ready, after the actual pre-trait consumers have the required aliases and all validation still runs. An alias needing a normal constant initializer reuses that initializer's existing completion and its actual prerequisites. Early capacity completion must not make a normally forbidden forward value read visible.
3. **Prove the boundary.** Run the unpublished alias variants, the published alias and the shared-target trio through the exact consumer. Require the exact `{2 Inner}` operand error at the original operand site when the actual type prerequisites succeed, including with the unrelated constant or unused default still in the input. Preserve the selected capacity cycle, provider/directive cycles, fixed receiving rules and source order. If the initial default consumer still uses the old provisional shell, report the exact type proof separately and require the full operand diagnostic only when the consumer has been switched. Keep the archived Task 1 patch as evidence for required continuation and one parse per authored default. Neither acceptance nor continued single-parse behavior follows from binding alone.
4. **Connect selected signatures separately.** Compare `size_a -> capacity_a` and `size_b -> capacity_b` against the recorded acyclic, passing and true-cycle controls. The later receiver slice must retain the selected pending contract and parser progress before operand typing. The eventual acyclic acceptance renders `2`, and the `size_a` selection preserves the real cycle and authored evidence. Remove repeated signature prerequisite selection only when this consumer uses the shared facts. The callable Stage 3 body/default split remains separate.

##### Decision for Task 2.2

Receiver-free modules currently discard resolved ordinary prerequisite rows after sorting. Their retained hints and header order cannot reconstruct every canonical target, including content sources. The current heap-stack gate also controls eager callable preparation. An exact type request needs its own admission on the same stack and must leave callable work on its existing gate. The alias target in `{capacity Inner}` needs the folded `capacity` and the already registered `Inner` identity. It has no reason to walk `Inner`'s ordinary declaration or default edges.

The [receiver-free proof](../evidence/frontend-preparation-findings.md#task-22-receiver-free-capacity-demand) reached `{2 Inner}`. Direct demand skipped the earlier ordinary root before a failing capacity initialiser and deferred that root past a failing trait when the capacity initialiser succeeded. Both changed the first error. An exact type proof and an early operand diagnostic remain separate while the operand consumer uses provisional shells.

- **Recommended:** Keep the ordered prefix and park receiver-free exact demand. Checking earlier fallible roots before the demand preserves the observed priority and retains their prefix work. Saving a failed demand alone cannot handle the case where demand succeeds and the trait fails first.
- **If removing the prefix becomes a priority:** Decide how independent declaration and trait failures are ordered before retrying. Demand-first reporting requires approval of the observed first-error changes. Preserving current priority while removing the prefix requires an ordered validation design that handles successful demand as well as failed demand. Whole-module adjacency cannot settle either choice.

### Task 3: Replace discarded body grammar with shared retained syntax

**Primary owners:** [header body capture](../../../src/compiler_frontend/headers/header_dispatch.rs), [token scanning](../../../src/compiler_frontend/utilities/token_scan.rs), [const dependency collection](../../../src/compiler_frontend/headers/constant_dependencies.rs), [declaration syntax](../../../src/compiler_frontend/declaration_syntax/declaration_shell.rs), [expression parsing](../../../src/compiler_frontend/ast/expressions/parse_expression.rs) and the statement/template owners they call.

**First candidate:** One authored nongeneric runtime function body, including the same route for a concrete receiver method. Produce the fragment after the signature colon and consume it in ordinary function emission. Reuse the existing semantic owners and remove the overlapping capture and semantic grammar work on the same lane. The [ownership and deletion brief](../evidence/frontend-preparation-findings.md#task-3-ordinary-runtime-function-bodies) records the grammar, lifetime recommendation and baseline controls. Before implementation, confirm the fragment and error handoff: keep existing preparation-time structural closer reports and defer body-local syntax errors to their current consumption point, including within an argument. Stop the slice if those boundaries require a competing grammar or a diagnostic priority change.

**Implementation gate:** Provider contracts can change which grammar the current AST consumes, at which operand it stops and which first error it reports for an unchanged body. Reusing the existing typed parser before binding would require its later prerequisites. A range-only fragment keeps the work targeted for deletion. Reopening this slice requires a separate decision on extracting shared authored operand syntax and its deferred diagnostic checkpoints before returning to whole-body storage. [Executable provider controls](../evidence/frontend-preparation-findings.md#task-3-fragment-implementation-gate)

**Recommended decision:** Keep the typed parser and postpone retained bodies. The first candidate with a measurable deletion is the complete curly item or map-key operand, which currently scans for a delimiter, rewinds and parses the same tokens. Revisit that handoff only as a separately approved slice with one shared operand grammar and the existing diagnostic order. [Decision packet](../evidence/frontend-preparation-findings.md#task-3-operand-handoff-decision)

- [ ] Write a producer/consumer inventory for the first complete body/default path. Include operators, grouping, postfix chains, labels, access markers, nested blocks, captures, directives, templates and malformed closers admitted by that path.
- [ ] Choose compact source-owned syntax or separately releasable fragments using that inventory. Preserve source occurrence, scope and activation position. Preserve spelling for unresolved literals without assigning numeric types early.
- [ ] Move the existing grammar decisions into one producer. Make the semantic constructor consume the resulting form. For each migrated construct, remove the overlapping capture/scanner branch and semantic token parsing together.
- [ ] Derive const references from retained occurrences and real binding structure. Remove collect_body_local_binding_names, throwaway target parsing and feature-specific capture guesses when their consumers use the shared owner.
- [ ] Carry statement directive attachment and expression endpoints instead of rerouting them as tokens or scanning then resetting. Keep structural path discovery valid even when surrounding syntax is diagnosed.
- [ ] Exercise numeric known-shape completion, argument routing, static branch scopes, templates, exact spans and malformed inputs. Preserve the existing numeric and TIR owners. Verify the D1 diagnostics below using retained lexical evidence.

**Exit:** A complete migrated path has one grammar owner and no retained representation whose only job is dependency scanning. The prototype report must identify every unmigrated consumer and the remaining consolidation work. A partial prototype does not establish that the full refactor is complete.

### Task 4: Test reuse, parallel scheduling and storage lifetime

**Primary owners:** [generic validation](../../../src/compiler_frontend/ast/generic_functions/body_rules.rs), [generic emission](../../../src/compiler_frontend/ast/module_ast/emission/emitter.rs), [const materialisation](../../../src/compiler_frontend/ast/generic_functions/materialisation/const_materialisation.rs), [module preparation](../../../src/build_system/create_project_modules/module_preparation.rs) and [source slots](../../../src/build_system/create_project_modules/prepared_source.rs).

- [ ] Feed the shared syntax through ordinary, generic-validation, concrete-instance and imported-const consumers. Preserve per-context substitution, evidence, numeric domains, origin remapping and existing materialisation deduplication.
- [ ] Record the last reader of tokens, syntax, typed roots and diagnostic identity context. Release ordinary syntax when legal and retain only the parts required for later materialisation.
- [ ] Use the existing per-file/chunked worker delta and remap path. Separate fixed-source parallel work from dynamic discovery. Investigate a new discovery batch only if measured serial preparation is the remaining limit.
- [ ] Compare one-worker and four-worker wall time, total work and memory with identical inputs. Include tiny projects, many files, default-heavy declarations, generic materialisation and diagnosed sources.
- [ ] Confirm deterministic IDs, source acceptance and diagnostic ordering across worker counts. Keep module publication and generated-work deduplication with their existing owner unless a separate measured change justifies moving them.

**Exit:** Evidence identifies the useful retention lifetime and actual parallel benefit. Neutral timing may support a pure simplification, but a larger source representation needs the material benefit required by the data-layout authority.

### Task 5: Report the chosen design and complete each retained slice

- [ ] Report baseline/candidate commits, exact commands, selected cases, pass/fail/blocked outcomes and any accepted semantic changes.
- [ ] Update the fact map and deletion ledger to distinguish removed paths, retained necessary work and rejected experiments. Include source/typed parse counts separately.
- [ ] Report wall-time medians, peak allocation proxy, new retained bytes/remap cost and code added/deleted. Explain any regression and remaining uncertainty.
- [ ] Choose the final producer/consumer contract and representation from the results. Transfer accepted durable rules into the compiler, build, data-layout or language authority that owns them.
- [ ] Identify the next implementation slice or conclude that a candidate should be discarded. Resume const Phase 5 only through the updated roadmap decision after the shared boundary is settled.
- [ ] Perform the Slice review and the validation gate appropriate to the resulting branch checkpoint. Retire this plan only when its investigation and accepted work are complete under the roadmap's rules.

## Verification and measurement protocol

### Required diagnostic evidence

Helpful rejection diagnostics are an acceptance condition for the refactor. The canonical binding, shadowing and function/default references own the user-visible rules. The implementation should retain their evidence with the binding or required fact that establishes it.

| Rejection | Primary and related evidence | Explanation and useful repair |
| --- | --- | --- |
| Read before a local declaration | The failed name use and the relevant later declaration, when lexical facts identify it unambiguously | Explain activation after the initialiser. Suggest declaring the value before this use. |
| Read in its own initialiser | The failed read and the binding being initialised | Explain that the new binding is unavailable in its initialiser. Suggest computing the initial value from an available input. Preserve collision precedence if an outer/file name already conflicts. |
| Already visible name or file-wide collision | The new declaration and the conflicting authored declaration or import alias | Explain either existing visibility or file-wide reservation. Use wording such as conflicting declaration, which also fits a later file declaration. Suggest a distinct name, or explicit write syntax only for a proven attempted update of a mutable binding. |
| Read outside a child or capture scope | The failed read and the narrower declaration/scope when retained facts identify the relationship | Explain the scope boundary. Suggest keeping the use inside it or explicitly producing the needed value for an enclosing binding. |
| Recursive const executable bodies | The call closing the cycle and an ordered witness of the necessary call/declaration sites | Identify body recursion and suggest removing the recursive dependency or using an admitted loop. Uncalled recursive bodies remain invalid. |
| Default, capacity or value prerequisite cycle | The unfinished fact, the use closing the cycle and its required dependency chain | Identify an omitted argument when that creates the default edge, or the capacity/type reference that creates its edge. Suggest supplying an independent argument or breaking the indicated type/value dependency. |

An arbitrary unknown name keeps the normal unknown-value diagnostic and existing namespace guidance. A matching spelling in another scope or materialisation is not enough to claim use before declaration or scope escape. Improve diagnostic evidence from the retained syntax and binding result without adding a diagnostic-only body parser or a second dependency database.

Reuse the current name, collision and circular-dependency families. Extend their typed facts and schema-owned reasons only where the distinction needs them. The source survey's diagnostic follow-up identifies where name diagnostics lack scope evidence and required-call collection drops call occurrence and demand reason.

Report one deterministic representative witness for a failed dependency group. Preserve separate errors for independent failures, but do not emit the same cycle from every waiting consumer or turn its consequences into unknown-name or not-constant cascades. Choose the real witness using stable identities and authored source order. Increasing interpreter limits is not a remedy for a rejected cycle.

For affected rejection cases, assert the stable code multiset, typed reason where present, exact primary token and relevant ordered secondary sites. Existing producer/family tests can assert label count and exclude duplicate labels. Keep small rendered-text assertions where the explanation is the change under test. Broad prose snapshots and a generic must-fail assertion do not protect these contracts.

The baseline mutual-function and qualified-default cycle fixtures expect repeated MOTH-RULE-0033 reports. Update their expectations deliberately when consolidating the cause. Retain independent-error coverage. Do not preserve duplicates merely because an old fixture required them, or remove unrelated errors to obtain a single diagnostic.

### Behavioural controls

Use existing primary owners before adding cases. These exact IDs exist in the current manifest:

| Concern | Existing cases |
| --- | --- |
| Scope and file reservation | scope_semantics, static_if_branch_scope_preserved, const_function_parameter_top_level_collision_rejected |
| Visibility diagnostic ownership | body_local_file_visible_names_rejected, diagnostic_closed_entry_blocks_keep_scope_errors, catch_handler_binding_scoped_to_handler, unknown_value_unique_namespace_guidance_rejected |
| Constant source order | constant_same_file_forward_reference_rejected, constant_self_reference_rejected, const_function_forward_reference_success |
| Default lifecycle | struct_default_pending_constructor_success, struct_default_forward_constant_reference_success, const_function_default_call_success, cast_struct_field_default_builtin_cast_success |
| Selected receiver and provider context | const_receiver_same_name_order, const_receiver_signature_cycle, const_receiver_carried_import_success, const_receiver_provider_private_constant, const_receiver_template_sites |
| Numeric/generic continuation | generic_numeric_signature_late_receivers_runtime, numeric_known_shape_shared_pair_runtime |
| Const-cycle causes and diagnostic multiplicity | const_function_self_cycle_rejected, const_function_mutual_cycle_rejected, const_function_qualified_cycle_rejected, qe_qualified_default_cycle_rejected, const_receiver_initializer_cycle |

Run exact cases or intersected tags through the existing runner:

~~~sh
cargo run --quiet -p moth-cli --bin moth -- tests --case struct_default_pending_constructor_success --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- tests --tag const --tag receivers --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- tests --list --tag const --tag receivers
cargo test -p moth --lib alias_chain_through_a_capacity_constant_resolves_to_the_folded_capacity
cargo test -p moth --lib --features benchmark_counters numeric_shape_pinning_visits_shared_nodes_once_per_traversal
~~~

The case selector is exact and singleton. Repeated tags are AND-composed. Add only missing behavioural boundaries, with observable values or diagnostic codes and authored sites. D1's accepted reuse belongs in the existing scope scenario where possible. Strengthen the existing file-collision and closed-child cases rather than adding duplicate fixtures. The accepted D2 pair needs supplied-slot success with an observable value and omitted-slot rejection with the actual default witness. The capacity chain needs its own selected-signature control. All of these expected semantics are settled, while executable verification remains pending.

### Count actual operations

Reuse ast_type_resolution_calls, ast_visible_type_lookup_attempts, ast_visible_type_alias_lookup_attempts, ast_receiver_catalog_headers_scanned, ast_bounded_expression_token_windows and ast_const_function_bodies_prepared from the existing instrumentation owner.

For gaps, add temporary counts at actual default parser entries, nominal shell conversion, signature-contract attempts, body scanner visits and pending-work growth. Count while the operation already executes. Default-fill counters measure uses, not parses. The current token_rescan_count has no production increment and cannot prove that const-body scans disappeared.

Keep counter-enabled attribution runs separate from normal timing configurations. MOTH_COUNTERS=summary needs a benchmark_counters build. A lower counter alone proves neither lower wall time nor reduced retention.

### Reuse existing performance tools

~~~sh
RAYON_NUM_THREADS=1 just bench-frontend-check
RAYON_NUM_THREADS=4 just bench-frontend-check
RAYON_NUM_THREADS=1 just bench-data-layout-check
RAYON_NUM_THREADS=4 just bench-data-layout-check
just bench-check
just bench-scaling
cargo build -p moth --release --bin data_layout_memory_probe --features data_layout_memory_probe
RAYON_NUM_THREADS=1 target/release/data_layout_memory_probe benchmarks/environment-stress.moth
RAYON_NUM_THREADS=4 target/release/data_layout_memory_probe benchmarks/environment-stress.moth
RAYON_NUM_THREADS=1 target/release/data_layout_memory_probe benchmarks/parallelism/many-medium-files/src
RAYON_NUM_THREADS=4 target/release/data_layout_memory_probe benchmarks/parallelism/many-medium-files/src
RAYON_NUM_THREADS=1 target/release/data_layout_memory_probe benchmarks/data-layout/diagnosed/src
RAYON_NUM_THREADS=4 target/release/data_layout_memory_probe benchmarks/data-layout/diagnosed/src
~~~

The frontend suite has full/quick selection, not an arbitrary case filter. Use direct existing probes for a first screen, then five independent benchmark invocations and medians for the final comparison. Keep the same compiler profile, toolchain, features, corpus, cache treatment and worker count. Preserve each suite's existing warmup and iteration policy. Interleave baseline/candidate process order for focused probes.

The frontend suite excludes the data-layout group, so its timing cannot substitute for the separate diagnosed-source lane. The memory commands deliberately run each input at both worker counts. Extend that same matrix with a default-heavy and a generic input when the changed owner retains their syntax. A comparison between different inputs at different worker counts establishes no parallel speedup.

The default-parameters-32 workload covers ordinary parameter defaults, not repeated struct-field shell defaults. The nominal scaling series covers fixed-capacity members without defaults. If needed, generate one temporary three-size struct-default family from the pending-constructor fixture. Vary declaration count alone. Keep raw logs, generated probe inputs and profiles under tmp. Record accepted measurement summaries in benchmarks/frontend-optimization-results.md when implementation evidence exists.

The existing memory probe measures aggregate allocator peak, allocation calls, live report retention, drop time and source/token/remap facts. Its surviving owner is not a complete live frontend graph. The transient_construction_peak_bytes metric is a maximum observed buffer, not simultaneous tokens/syntax/numeric/AST overlap. Use allocator peak for aggregate overlap and direct capacity/lifetime observations for new-owner attribution. Add no allocator framework or duplicate owner registry.

The data-layout authority blocks greater than 5% median wall-time regression in a representative docs, focused frontend or targeted workload unless the owner accepts a documented tradeoff. New source representations must show material retained-memory or throughput benefit under the authority's acceptance rules. Measure real worker utilisation when attributing benefit to parallelism. Small deletion-only cleanups can stand on simplification with adequate behavioural evidence and no material regression.

## Agent coordination and reporting

The implementation agent starts from this investigation branch descended from the paused const work. It first reruns Task 0 on a host with the toolchain, then works through the bounded tasks. Source reading and independent review can run in parallel. Changes to shared parser, type and scheduler owners should have one implementer at a time.

For each experiment, the agent reports:

1. The concrete question, current owner and baseline evidence.
2. The smallest candidate and the semantic decisions it relies on.
3. The retained fact, its consumers, its lifetime and the old work removed.
4. Behavioural results, operation counts and relevant timing/memory evidence.
5. A decision to retain, revise or discard it, with remaining work named.

Use a fresh reviewer for ownership, semantic and data-layout risks before retaining a cross-stage slice. Avoid stacking unrelated speculative architectures. Rejected experiments belong in concise evidence, not dormant production branches or feature switches. A blocker report must name the unavailable prerequisite, the work already completed and what can still proceed.

## Slice review

Every retained implementation slice ends with this review:

- [ ] One producer owns each grammar or semantic fact. Every new retained field has a live consumer and a justified lifetime.
- [ ] Superseded scans, parsers, caches, wrappers, stale comments and tests are deleted or have a precisely scoped supported purpose.
- [ ] Early identities do not masquerade as completed types. Scope/activation, file reservation, numeric receiving and default/cycle decisions remain explicit.
- [ ] Provider/file graphs, semantic prerequisites and selected executable edges retain their distinct rules.
- [ ] Source spans, failure lanes, deterministic ordering, atomic publication and cross-module identities remain valid or have an explicitly accepted replacement contract. Each affected rejection meets the diagnostic evidence requirements without a cascade of dependent errors.
- [ ] Current const typed-root resumption, heap scheduling, materialisation deduplication and template/numeric owners are reused.
- [ ] The relevant behavioural checks and measurement evidence match the actual changed tree. Unrun checks are labelled pending or blocked.
- [ ] Canonical docs, roadmap status, index, progress and audit-staleness rules have been reviewed under AGENTS.md. A pure refactor does not claim new language coverage or a new formal audit.

## Historical PR #58 review record

The source survey, semantic catalogue, accepted-design comparison and plan review are documentation work. The follow-up records accepted D1/D2 semantics and diagnostic requirements in the canonical binding, shadowing, function/default and compiler references. No Rust implementation, test fixture, benchmark input or generated documentation was changed. The existing index routes readers to the roadmap, so no index update is needed. Language implementation status and formal audit coverage remain unchanged.

The documentation gate is:

~~~sh
cargo run --quiet -p moth-cli --bin moth -- build docs --release
~~~

The command was attempted and exited 127 with `cargo: command not found`. No compiler or documentation output was produced. The environment also has no rustc, moth or just executable. This is an unavailable validation gate, not a passing build or an observed source failure.

Document checks passed for 138 local link targets in the investigation documents, referenced Markdown anchors, ASCII in those documents and the four changed language pages and trailing whitespace. The changed files contain documentation only. Independent source reviews checked architectural ownership, executable protocols and diagnostic evidence. Their authority-clause mapping, measurement-matrix corrections and existing-fixture reuse are included.

Executable examples, correctness tests, performance claims and merge-readiness gates remain unverified in this environment. D1 and D2 no longer block the investigation. The PR remains a draft while the documentation gate is unavailable and the representation experiments remain unexecuted.
