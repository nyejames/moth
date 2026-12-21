# Frontend preparation semantic rules

## Evidence boundary

This report supports the frontend preparation investigation from the paused
Phase 5 tree at 5ead3f849908de5c4627347576f0d5a7ec3ae490. It separates accepted
language rules, source-traced implementation behaviour and representation choices.
The Rust toolchain and compiler were unavailable, so no example, unit test or
integration fixture was executed for this report.

The separately accepted moth-new-syntax design at
6b7446c463341d51a358524fb3ebc34adf6600d9 changes several relevant boundaries.
Its constrained closures, Custom Types and derived defaults are included
below as compatibility requirements. They are not implementation claims about
the paused Phase 5 tree.

The owner accepted D1, D2 and the recommended diagnostic principles after the
source survey. The canonical binding, shadowing, function/default and compiler
references now record those rules. This follow-up changes design documentation,
not the paused implementation or its recorded behaviour. Historical stage
placement and internal readiness follow the accepted
[declaration completion contract](../../compiler-design-overview.md#declaration-readiness-and-validation-order).
Meaningful dependency and local validation order remain required. Historical
precedence between independent phases may change deliberately and deterministically.
The recorded diagnostic winners below describe their inspected trees.

Rows 12 and 13 describe the earlier generic surface. For the later reusable
generics migration use [generic inference][generics] for concrete nested
receivers and generic construction, and [conformance][conformance] for structural
matching. The later design uses `Item = {}` for an unrestricted generic.
The explicit claims in row 13 record the earlier implementation only.

The [roadmap](../roadmap.md) bounds pre-syntax preparation to retained-work
verification and handoff. Required readiness, selected-signature, default and
remaining D1/D2 work resumes immediately after the coordinated syntax cutover.
Both syntax-fragment experiments wait until then. The refactor guidance below
applies to that resumption, not a new pre-syntax implementation slice.

## D1: when a local name becomes visible

**Accepted.** An ordinary local binding becomes visible after its initialiser,
through the remaining statements in its scope and their child scopes. Its own
initialiser cannot read it. A later parent binding is allowed after an earlier
child scope has closed. Already visible parent bindings prevent child
redeclarations.

This preserves the source-traced behaviour below and permits early binding
with a lexical scope plus an occurrence position. Reserving later body-local
names throughout their scope would reject the accepted earlier-child example.
Parsing names earlier does not authorise that change.

### What the canonical references establish

[Shadowing, Rules][shadowing] forbids redeclaring a visible value, type, alias,
dependency binding, builtin or reserved name. It explicitly permits separate
scopes to reuse names when neither declaration is visible from the other.
[Bindings, Scope][bindings] now defines activation after the initialiser and
visibility through the remaining scope and its children.
[Blocks and statements, Contract][blocks] gives source-order execution and
child scopes.

At the surveyed baseline these pages left activation timing and the
earlier-child/later-parent case implicit. The accepted clarification now makes
both explicit. Source-order execution alone would not establish this rule.
Carry the clarification into the separately developing syntax branch when the
branches are reconciled, preserving its chosen syntax.

File visibility has a separate rule. [Dependency clauses, Dependency clauses
are compile-time declarations][dependencies] makes imports visible throughout
their file. [Constant folding, Ordering][folding] rejects same-file constant
forward references. A name being reserved against redeclaration does not prove
that its value can be read at that occurrence.

### What the current implementation does

| Owner | Source-traced behaviour | Consequence for an earlier binding pass |
| --- | --- | --- |
| [ScopeArena::lookup][scope-frame] | Searches the current frame and its ancestor chain. It never searches descendant or sibling frames. | Retain scope identity. A body-wide set of spellings loses permitted reuse. |
| [ScopeContext::get_reference][lookup] | Searches local frame slots, including eligible pending numeric slots, then the bound file-visible declaration table. A production file visibility table prevents fallback to hidden original import names. | Resolve an occurrence against its proper visibility universe. A local slot can exist before its exact numeric type does. |
| [parse_symbol_statement][body-symbol] | Detects a declaration attempt colliding with an existing reference and emits the duplicate-declaration diagnostic. For a new ordinary name, it calls new_declaration before adding the ready declaration to the frame. | Initialiser lookup runs without the new ready binding. Lookup priority does not authorise legal shadowing. |
| [new_declaration and resolve_declaration_syntax][declarations] | Check reserved/file-visible names, parse the initialiser and then return a ready declaration or register a pending numeric declaration. register_pending_declaration receives an already parsed retained expression recipe. | Pending numeric completion does not grant forward name visibility. Semantic type completion can remain pending after name activation. |
| [ScopeContext::check_body_binding_visibility][lookup] | Checks file-visible values, aliases, traits, external symbols and namespaces even when their declarations have not yet been emitted. It also checks compiler-owned names. It has no future-local or descendant-name lookup. | Complete file declaration reservation and sequential local availability need distinct facts. |
| [ScopeContext::new_child_control_flow][scope-context] and [branch parsing][branching] | Allocate a child frame linked to the current parent. The two if branches get separate children. Ordinary body parsing processes the child before continuing with later parent statements. | The earlier child has no later parent local to collide with. The parent cannot see the completed child's local. |
| [ScopeContext::set_local_declarations][local-declarations] | Checks parameter names against existing declarations and bound file visibility before installing the parameter frame. | Parameters also collide with later file declarations. Parameter installation is a separate entry boundary, not an ordinary initialiser. |

The mutable parent links are not a substitute for retained occurrence bindings.
Once a parent later gains a declaration, a fresh lookup through an old child
context could see it. A preparation pass that collects all declarations before
binding uses must preserve the activation position, or bind each occurrence
during the lexical walk. Replaying spelling lookup against a fully populated
frame would change the current rule.

### Eight minimal examples

Each block is a separate source fragment in the paused tree's syntax. They
have ordinary declaration and block syntax, including the examples intended
to fail semantic checks. Verdicts below are inferred from the cited source,
not compiler runs. Required outcomes now follow accepted D1.

#### 1. Read before a local declaration

~~~moth
read_later || -> I32:
    result I32 = value
    value I32 = 1
    return result
;
~~~

**Required result: rejected. Current trace: rejected.** The first read has no
local slot. A future declaration does not turn that read into a forward
reference. The diagnostic should identify the read and the relevant later
declaration when retained lexical facts establish that relationship.

#### 2. A binding reading its own initialiser

~~~moth
self_reference || -> I32:
    value I32 = value
    return value
;
~~~

**Required result: rejected. Current trace: rejected.** The initialiser is
parsed before the new name is installed. If an outer value already had that
name, the declaration would instead fail the existing no-shadowing rule.

#### 3. Child binding before a later parent binding

~~~moth
reuse_after_child |ready Bool| -> I32:
    if ready:
        value I32 = 1
        io.line([: [value]])
    ;
    value I32 = 2
    return value
;
~~~

**Required result: allowed. Current trace: allowed.** The first
declaration cannot see the later parent binding. After the child closes, its
name is unavailable to the parent. Reserving every ancestor name throughout
its complete scope would reject this program and change acceptance.

#### 4. Already visible parent binding

~~~moth
visible_parent |ready Bool| -> I32:
    value I32 = 1
    if ready:
        value I32 = 2
    ;
    return value
;
~~~

**Canonical rule and current trace: rejected.** The parent binding already
exists when the child declaration is checked. The second declaration should
identify the conflicting name and the earlier authored binding.

#### 5. Sibling scopes reuse a name

~~~moth
siblings |ready Bool| -> I32:
    if ready:
        value I32 = 1
        return value
    else
        value I32 = 2
        return value
    ;
;
~~~

**Canonical rule and current trace: allowed.** Neither sibling binding is
visible in the other. A static Bool condition would still require both
branches to be checked and preserve the selected child's scope.

#### 6. A local collides with a later file declaration

~~~moth
file_collision || -> I32:
    shared_value I32 = 1
    return shared_value
;

shared_value #I32 = 2
~~~

**Current trace: rejected.** The complete file-visible declaration table
reserves shared_value even when its completed declaration is unavailable to
ordinary value lookup. Canonical non-shadowing supplies the collision rule.
The complete file reservation policy remains separate from local activation.
This is different from example 3's later body-local declaration.

#### 7. A same-file constant reads a later value

~~~moth
earlier #I32 = later
later #I32 = 2
~~~

**Canonical rule and current trace: rejected.** Binding later's identity
early cannot legalise the forward value dependency. Stage 3 cannot repair the
program by moving later ahead of earlier.

#### 8. A branch-local binding escapes

~~~moth
branch_escape |ready Bool| -> I32:
    if ready:
        value I32 = 1
        io.line([: [value]])
    ;
    return value
;
~~~

**Canonical rule and current trace: rejected.** The return's parent frame
cannot see value. Selecting a known-true branch must preserve the same scope
boundary.

### Existing coverage and next verification

The following retained tests support the trace. Their existence and assertion
contents were inspected. Their current pass status was not established.

| Existing owner | Evidence present |
| --- | --- |
| [scope_context_tests.rs][scope-tests] | parent_frame_lookup_finds_ancestor_declaration, child_frame_declaration_is_not_visible_to_parent, no_shadowing_across_ancestor_frames and child_scope_local_stays_out_of_the_shared_visibility_gate check lookup boundaries. The pending numeric test confirms that visible does not mean fully typed. |
| [declaration_tests.rs][declaration-tests] | body_local_redeclaration_shapes_use_duplicate_declaration and body_redeclaration_of_a_visible_source_declaration_labels_it check collision families and authored labels. |
| [static_if_branch_scope_preserved][case-static-scope] | Sibling and nested branch-local reuse survive static selection with an exact rendered-output assertion. |
| [scope_semantics][case-scopes] | Existing sibling scopes and parent access have a successful HTML artefact assertion. |
| [const_function_parameter_top_level_collision_rejected][case-file-collision] | A parameter collides with a later same-file constant. The expectation is MOTH-RULE-0002. |
| [constant_same_file_forward_reference_rejected][case-forward] and [constant_self_reference_rejected][case-self] | Same-file constant forward/self reference expectations use MOTH-RULE-0053. |

The follow-up diagnostic review found additional existing owners.
[body_local_file_visible_names_rejected][case-file-visible] covers later
file-visible type and value collisions.
[diagnostic_closed_entry_blocks_keep_scope_errors][case-closed-child] covers a
closed child's binding read from its parent.
[catch_handler_binding_scoped_to_handler][case-handler-scope]
already covers earlier handler children followed by a later parent binding of
the same name. Extend these owners when the affected boundary matches.

No dedicated source fixture for ordinary-local forward reads or local
self-initialisation was found in the inspected owners. Add focused rejection
cases where an existing scenario cannot isolate the diagnostic:

- local_read_before_declaration_rejected
- local_self_initializer_rejected

These are proposed fixture names, not files added by this report. The
ordinary earlier-child/later-parent case can join scope_semantics or
static_if_branch_scope_preserved with an observable result if the existing
handler scenario does not cover its construction path. A separate fixture
needs a distinct semantic boundary. Reuse the retained file-collision and
closed-child diagnostic owners instead of duplicating them.

Use the [focused integration selection policy][testing] on a host with the
toolchain:

~~~sh
cargo run --quiet -p moth-cli --bin moth -- tests --case scope_semantics --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- tests --case static_if_branch_scope_preserved --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- tests --case const_function_parameter_top_level_collision_rejected --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- tests --case constant_same_file_forward_reference_rejected --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- tests --case constant_self_reference_rejected --backend html --terse
~~~

Run each new case by its exact case name after adding it. Record the first
diagnostic and authored spans separately from acceptance. Moving a diagnostic
earlier may be a deliberate outcome of preparation. The documentation-only
branch gate is governed by [Validation gates][validation].

## D2: default demand and declaration cycles

**Accepted.** A default may call a
function that calls the original function with the defaulted argument supplied,
provided the actual prerequisite facts are acyclic. The language still rejects
recursive executable bodies and cycles that require an unfinished default
again. This refines the surveyed implementation's declaration-level boundary.

The required-success case uses the paused tree's ordinary syntax:

~~~moth
select_value #|value I32 = make_default()| -> I32:
    return value
;

make_default #|| -> I32:
    return select_value(1)
;
~~~

The paired case changes the call to omit the argument:

~~~moth
select_value #|value I32 = make_default()| -> I32:
    return value
;

make_default #|| -> I32:
    return select_value()
;
~~~

These are separate accepted semantic witnesses. The first must succeed and the
second must diagnose a default-completion cycle. Neither program was executed.
The surveyed implementation rejects both through declaration-level dependency
cycles, so acceptance is settled while implementation and verification remain
outstanding.

### Accepted rule and surveyed implementation

[Function declarations, Const functions][functions] preserves the rejection of
recursive executable call graphs. [Parameters and defaults][defaults] now
separates default demand from supplied arguments and requires declaration-owned
validation and completion. Those references own the accepted distinction in
this pair.

[add_constant_initializer_dependencies][constant-dependencies] collects const
body references and appends each parameter default's references to the same
enclosing declaration. Both kinds produce SourceConstFunction ordering edges.
The examples therefore produce select_value -> make_default ->
select_value regardless of whether the call supplies value.
[visit_node][local-ordering] rejects re-entry into the active declaration
stack. The Phase 5 [ConstDeclarationSchedule::next][const-schedule] also treats
an edge to an active declaration as a cycle.

### Accepted completion boundary

In the supplied case, completing select_value's default needs make_default's
body, select_value's callable contract and select_value's body. That final
call supplies value, so it does not need select_value's default. These facts
can complete without recursive body execution.

In the omitted case, completing the default needs make_default's body, whose
call needs that same unfinished default. That is a default-completion cycle
and remains rejected.

Every authored default still needs validation and completion even if all
ordinary callers supply its slot. The accepted rule changes which
prerequisite facts create a cycle. It does not waive unused defaults or let
interpreter budgets replace the rejection of recursive executable bodies.
Use the pair as a required success/failure target for the completed refactor.
Record the baseline failure separately from the accepted result.

## Twenty-four semantic rules and their proof boundaries

The proof points below describe prerequisites, not a proposal for five new
passes or five copies of the program.

- **Syntax** has canonical source syntax and lexical structure.
- **Binding** has the relevant visibility universe and declaration identities.
- **Declaration completion** has the exact type/value prerequisites for that
  declaration fact.
- **Body completion** has contextual typing, numeric constraints and authored
  static checks.
- **Execution** has run a required const call.

An earlier invariant becomes available when its prerequisites are met. The
paused compiler does not currently establish every listed fact in Stage 2.

| Rule and authority | Earliest reusable fact and work it can remove | Boundary and status |
| --- | --- | --- |
| **1. Type construction has a closed language.** [Excluded language families][excluded], Reflection and type introspection, Higher-kinded types and User const generics. | Syntax retains type constructors. Binding selects declared types and parameters. No arbitrary type-valued evaluator or user type-function execution is required. | Ordinary inference, substitution and capacity evaluation still exist. The newer design retains these exclusions. No type-level programming does not mean no inference. |
| **2. Named callable parameter and result contracts are declared.** [Function declarations][functions], Declaration shape, and [Parameters][defaults], Parameter forms. | Syntax fixes slot names, order, access forms, result arity and return-contract kind. Binding fixes named type references. Bodies need not infer public signatures. | Exact types can wait for aliases or capacities. A closure inherits a declared receiving signature rather than writing its own argument types. No error slot does not prove private infallibility. |
| **3. Never is a whole callable contract.** [Function declarations][functions], Never return contract. | Syntax distinguishes Returns from Never. Later consumers need no invented Never TypeId or interpretation of zero results as divergence. | Body completion proves terminality. Supported Never declarations and ordinary runtime recursion remain separate from const-cycle policy. |
| **4. A direct named call can identify its declaration before body checking.** [Function declarations][functions], Function values, qualified by [accepted closures][new-closures]. | Binding can retain a direct callee identity. A callback slot can instead retain its declared signature and access contract. | The paused tree excludes closures. Accepted queued closures invalidate a permanent claim that every call has a statically known body target. Broader function values remain excluded. |
| **5. Visible names cannot be shadowed.** [Shadowing][shadowing], Rules. | Binding establishes one legal target per occurrence after scope and collision checks. Downstream consumers can use that identity instead of spelling lookup. | Disjoint scopes can reuse names. Accepted D1 activates ordinary locals after their initialiser. Unique lookup does not justify one map for every name in a body. |
| **6. Dependency bindings are file-local and file-wide.** [Dependency clauses][dependencies], Dependency clauses are compile-time declarations. | Binding establishes imports independently of clause position. Bodies need no import rescan or provider reselection. | Namespaces are not values. Aliases hide the original imported spelling. This visibility rule does not grant local forward reads or constant forward evaluation. |
| **7. Nominal declarations create identity and transparent aliases preserve it.** [Struct declarations][structs], Contract, and [Type aliases][aliases], Exact type alias contract. | Binding can identify a named nominal before completing its members. Completed aliases reuse the target identity without structural comparison. | Alias cycles remain invalid. Capacity-dependent targets cannot be finalised early. An alias is not a constructor. New Custom Types preserve nominal identity and add declared hidden identities. |
| **8. A fixed capacity is part of type identity and uses a positive I32 literal or bare visible #I32 name.** [Fixed collections][fixed], Type identity and Capacity syntax. | Syntax records the restricted operand. Binding identifies its one constant dependency without an expression grammar inside the type. | The named constant can require const execution. Final fixed-type interning waits for its value. The newer design preserves this boundary while changing collection punctuation and construction. |
| **9. Declared ordinary field types are explicit and defaults belong to declarations.** [Struct declarations][structs], Contract, and [Parameters][defaults], Defaults. | Syntax retains authored types and default presence. A shared completion owner avoids default-based signature inference and repeated call-site parsing. | An initialiser can require completed constructor members or const bodies. New inline anonymous declarations and callback fields have their own explicit structure. Effective derived-default availability is later than authored default presence. |
| **10. Constants complete at their own declaration boundary.** [Constant bindings][constants], Declaration forms, and [Constant folding][folding], Ordering. | Binding can retain identity and source order. Declaration completion fixes the type and value so later runtime receivers cannot retype the constant. | Same-file constant forward references stay invalid. Cross-file dependencies use graph order. The retained [const forward-call fixture][case-const-forward-call] permits a later callable declaration, which is distinct from a later constant value. |
| **11. Only eligible numeric origins remain contextually unresolved within a body.** [Numeric literals][numeric], Body-local constraints and Receiving, peer and default priority. | Body construction can retain known shape, capacity and nonnumeric types while numeric leaves wait. Later work need not rediscover that structure. | Eligible later receivers may resolve the origin. Range, trait search, target choice and unrelated later uses cannot select a type. Early numeric defaulting would change acceptance. |
| **12. Generic inference uses immediate arguments or an immediate expected result.** [Generic inference][generics], Inference sources and What inference does not use. | Binding retains the generic declaration and signature relationships. Immediate evidence can solve substitution without inspecting the callee body. | A bounded existing numeric origin can flow through a signature to later receivers. An absent arbitrary type cannot. The newer design admits immediate evidence through declared anonymous fields, not shape invention. |
| **13. Traits require explicit static conformance.** [Conformance][conformance], Exact conformance contract, and [Generic trait bounds][bounds], Exact generic trait bound contract. | Binding can select the unique declared requirement. Concrete completion selects reusable evidence. No runtime trait-object or structural-conformance search is required. | Exact access, types and return channels still need checking. Knowing a requirement does not identify its concrete method before the receiver type is known. |
| **14. Source receiver methods belong to eligible same-file nominal declarations.** [Receiver methods][receivers], Supported receiver ownership and Visibility. | A known nominal identifies a closed method surface, including methods carried by imported values. No cross-file extension search is required. | Generic substitution and evidence may remain pending. Unknown numeric types cannot be searched for a matching method. Field/method name collisions are forbidden. Phase 5 implements shared const methods with a transitive capacity limitation. |
| **15. Supplied arguments evaluate once in authored order.** [Calls][calls], Argument routing and Evaluation order, and [Returns][returns], Multiple success values. | Syntax preserves operand order and labels. A known slot contract gives routing once for later const execution and lowering. | Slot order is not evaluation order. Routing proves neither access legality nor constant evaluability. Multiple result values are read before existing targets are written. |
| **16. Static Bool selection follows authored branch validation.** [Constant folding][folding], Static Bool control flow, and [compiler selection][selection]. | Binding/checking retains both branches' source obligations. Body completion derives the selected executable projection. | Inactive executable effects can disappear, while structural provider/file dependencies remain. Branch scope survives selection. Dynamic const access checks still follow executed paths only. |
| **17. Const eligibility, body validation and evaluation are distinct.** [Function declarations][functions], Const functions and References inside const functions. | Header shape identifies an eligible non-generic immutable callable with success slots. Body completion checks the whole authored body once. Execution can reuse it. | Uncalled const bodies are checked but not run. Required calls need constant arguments and bounded dynamic access validation. They emit no runtime HIR. Shared nominal const receivers are present in Phase 5. |
| **18. Const completion follows actual prerequisites.** [Function declarations][functions], Const functions, and [Parameters and defaults][defaults]. | Distinct callable contracts, bodies and defaults permit the supplied-slot case in accepted [D2](#d2-default-demand-and-declaration-cycles). Reject genuine prerequisite cycles with an authored witness. | Recursive const executable call graphs remain rejected. The surveyed declaration-level graph still rejects the accepted D2 success case. Interpreter limits do not authorise recursive bodies. Runtime recursive call groups use their own analysis. |
| **19. Anonymous identities need an owning declaration or literal occurrence.** [Baseline anonymous records][anonymous], Hidden nominal identity, qualified by [accepted anonymous Custom Types][new-anonymous]. | Syntax provides stable declaration/literal occurrence keys. Binding and the immediate receiver determine the nominal identity to construct. | The old local-only and always-new-literal restrictions are baseline-only. New declared hidden children cross ordinary boundaries with their owner and a fresh literal can receive an established hidden identity. An existing matching shape does not convert. |
| **20. Compile-time evaluation does not justify guessing runtime identity from fields.** [Baseline const records][const-records], Contract, qualified by [accepted constant Custom Type values][new-constants]. | Retain the actual identity, value category and provenance through completion and materialisation. Consumers need no shape-based reconstruction. | The paused tree has data-only const-record restrictions. Accepted unification keeps ordinary nominal identity through # and permits eligible whole-value runtime materialisation. A permanent separate record family would contradict that design. |
| **21. Templates share one grammar and one TIR semantic owner.** [Const templates][const-templates], Const template if and Const template loops, and [compiler Templates and TIR][tir]. | Syntax can retain controls, scopes and binders once. Semantic preparation owns slots, wrappers and rendering contracts. | Const eligibility also checks inactive authored template bodies. Lexical structure alone proves neither renderability nor constness. New sequence syntax requires compatibility review before extracting the grammar. |
| **22. Directives are compiler-defined and attach to explicit source constructs.** [Directives][directives], Attachment and stacking and Operands and diagnostics, and [Excluded language families][excluded], Macros and broad metaprogramming. | Syntax can retain the directive run, kind, target and operand boundaries. Later stages need no reattachment or user macro expansion. | Value operands still need normal compile-time semantics. Export routes are namespace syntax, not provider/file references. Compiler-owned future directives do not imply arbitrary macros. |
| **23. Semantic origin, export binding and local index are separate identities.** [Compiler stable identities][identities] and [Stage 2][stage-two], Four reference classes. | Binding resolves an occurrence once to the selected origin. Consumers can reuse it independently of local schedule order and alias spelling. | Provider, file, symbol and local declaration edges remain distinct. Donor-local TypeIds cannot become portable binding IDs. Qualified provider occurrences create no local name binding. |
| **24. Some failure and execution summaries depend on bodies.** [Compiler Stage 4][stage-four], implicit failure and catch rules. | Declared slots remain useful early while body completion derives actual contributors and converged summaries. | A missing provisional summary is not evidence of infallibility. Catch pruning, callback effects and executable reachability cannot all be fixed from structural signature types. |

The compiler overview's wording about not adding result-only generic inference
must be read alongside the specific generic reference. An immediate expected
result is accepted evidence. Unrestricted distant result-driven inference is
outside that rule. Retained syntax needs to preserve the receiving boundary.

## Compatibility with the separately accepted design

The following facts were read from the same repository's 6b7446c objects.
Links pin that accepted design because these pages do not exist at the paused
implementation base.

| Accepted change | Concrete preparation constraint |
| --- | --- |
| [Constrained closures][new-closures], Declaring and invoking a callback and Capturing for the duration of a call | Callback parameters and declared fields supply exact receiving signatures. Closure literals require that immediate context. Capture binding and callback invocation need retained lexical ownership. A signature-known call can still have an unknown body target. |
| [Custom Type declarations][new-types], Field forms | Ordinary fields still need explicit types. Inline field declarations own complete nested types and callback fields own explicit signatures. The syntax `bounds = (...)` declares an inline type, while `count = 1` is invalid as an ordinary field declaration. |
| [Construction and fields][new-fields], Derived inline defaults and Defaults and generics | Default availability can derive from children to parents during declaration completion. A required descendant prevents a derived parent default. Defaults do not supply generic inference, and generic-dependent defaults are outside V1. |
| [Anonymous Custom Types][new-anonymous], Declaration-owned anonymous types and Crossing ordinary boundaries | Distinguish declaration-owned identities from literal-owned identities. Preserve hidden origins across modules. The final identity of a fresh literal can depend on its receiving type. |
| [Constant Custom Type values][new-constants], Whole-value runtime materialisation | # preserves ordinary type identity. Eligible frozen values create fresh runtime graphs per independent occurrence, preserving sharing inside each graph. The old const-group/runtime-nominal split cannot be a permanent handoff invariant. |

The accepted design also removes Wiring and coordinates block, callable,
collection and template syntax changes. This report does not activate that
implementation. Before finalising an early expression grammar or a durable
prepared representation, reconcile those accepted forms with the selected
implementation baseline. The absence of type-level programming and the
literal-or-bare-constant capacity restriction remain usable simplifications.

## Consequences for the post-syntax resumption

1. Generalise Phase 5's default lifecycle through the existing canonical token
   ranges and retained typed roots first. One owner should parse/check a
   default in its proper semantic context and retain explicit prerequisites
   until completion. Full early expression grammar extraction is a later
   shared-owner change.
2. Record authored default syntax separately from completed default values.
   Leave room for the already accepted derived inline defaults. A call
   supplying a slot needs that slot's type/access contract, not its unused
   default value. Omission adds the default dependency. Every authored default
   still needs declaration-owned validation before final publication.
3. Bind type references and direct occurrences to identities as soon as the
   required visibility is known. Keep unresolved capacity values, numeric
   leaves, concrete generic evidence and callback body targets explicit.
   Known nominal receiver identity can expose the one selected method without
   completing every unrelated method on the nominal.
4. Bind lexical occurrences using scope and the accepted D1 activation rule.
   Keep whole-file name reservation separate from whether a value
   may be read there. Retained names alone cannot replace either rule.
5. Model prerequisite edges for the fact actually consumed. Default
   completion, selected member contracts, const body eligibility and executed
   values are not interchangeable edges. A universal call graph inferred from
   structural types would be incomplete.

## Storage and deterministic construction checks

The [data-layout authority][layout] remains the owner of representation
details. Compact retained fragments and binding IDs fit it when they observe
these boundaries:

- Reuse canonical source-owned tokens, numeric spelling and path syntax.
  Retain checked ranges or occurrence IDs with their owner. Avoid copied token
  vectors, rebased private token windows and a parallel spelling registry.
- Keep source, module, body and materialisation identity domains explicit.
  Stable origins cross modules. Raw donor TypeIds, expression IDs and numeric
  construction IDs do not. Provider syntax requires its frozen identity
  context until consumer remapping completes.
- Inventory lanes assign final SourceIds before tokenisation. Private
  discovery normalises once at its documented barrier. Final source identity
  does not freeze span builders while later producers still need them.
- Parallel workers use local deltas. Merge strings and paths in canonical
  order and remap retained records once before consumers observe them.
  Scheduling order must not allocate semantic identities.
- Reuse the body-owned numeric construction model. New syntax occurrence IDs
  do not require another numeric-origin solver or a universal arena.
- Measure tokens, retained syntax, pending fragments and typed roots together,
  including overlap, remapping and destruction. The report establishes no
  speedup or memory reduction without those measurements.

[shadowing]: ../../docs/bindings/shadowing.mtf
[bindings]: ../../docs/bindings/bindings.mtf
[blocks]: ../../docs/language-overview/blocks-and-statements.mtf
[dependencies]: ../../docs/packages/dependency-clauses.mtf
[folding]: ../../docs/constants/constant-folding.mtf
[scope-frame]: ../../../src/compiler_frontend/ast/module_ast/scope_context/scope_frame.rs
[lookup]: ../../../src/compiler_frontend/ast/module_ast/scope_context/lookup.rs
[body-symbol]: ../../../src/compiler_frontend/ast/statements/body_symbol.rs
[declarations]: ../../../src/compiler_frontend/ast/statements/declarations.rs
[scope-context]: ../../../src/compiler_frontend/ast/module_ast/scope_context.rs
[branching]: ../../../src/compiler_frontend/ast/statements/branching.rs
[local-declarations]: ../../../src/compiler_frontend/ast/module_ast/scope_context/local_declarations.rs
[scope-tests]: ../../../src/compiler_frontend/ast/tests/scope_context_tests.rs
[declaration-tests]: ../../../src/compiler_frontend/ast/statements/tests/declaration_tests.rs
[constant-dependencies]: ../../../src/compiler_frontend/headers/constant_dependencies.rs
[local-ordering]: ../../../src/compiler_frontend/module_dependencies.rs
[const-schedule]: ../../../src/compiler_frontend/ast/module_ast/environment/const_declaration_schedule.rs
[case-static-scope]: ../../../tests/cases/static_if_branch_scope_preserved
[case-scopes]: ../../../tests/cases/scope_semantics
[case-file-collision]: ../../../tests/cases/const_function_parameter_top_level_collision_rejected
[case-forward]: ../../../tests/cases/constant_same_file_forward_reference_rejected
[case-self]: ../../../tests/cases/constant_self_reference_rejected
[case-const-forward-call]: ../../../tests/cases/const_function_forward_reference_success
[case-file-visible]: ../../../tests/cases/body_local_file_visible_names_rejected
[case-closed-child]: ../../../tests/cases/diagnostic_closed_entry_blocks_keep_scope_errors
[case-handler-scope]: ../../../tests/cases/catch_handler_binding_scoped_to_handler
[testing]: ../../developer-docs/style-guide/testing.mtf
[validation]: ../../developer-docs/style-guide/validation.mtf
[excluded]: ../../docs/design-scope/excluded-language-families.mtf
[functions]: ../../docs/functions/function-declarations.mtf
[defaults]: ../../docs/functions/parameters-and-defaults.mtf
[structs]: https://github.com/nyejames/moth/blob/5ead3f849908de5c4627347576f0d5a7ec3ae490/docs/docs/structs/struct-declarations.mtf
[aliases]: ../../docs/aliases/type-aliases.mtf
[fixed]: ../../docs/collections/fixed-collections.mtf
[constants]: ../../docs/constants/constant-bindings.mtf
[numeric]: ../../docs/numbers/numeric-literals.mtf
[generics]: ../../docs/generics/generic-inference.mtf
[conformance]: ../../docs/traits/conformance.mtf
[bounds]: ../../docs/traits/generic-trait-bounds.mtf
[receivers]: https://github.com/nyejames/moth/blob/5ead3f849908de5c4627347576f0d5a7ec3ae490/docs/docs/structs/receiver-methods.mtf
[calls]: ../../docs/functions/calls-and-access.mtf
[returns]: ../../docs/functions/returns-and-multiple-values.mtf
[selection]: ../../compiler-design-overview.md#static-bool-control-flow-specialisation
[anonymous]: https://github.com/nyejames/moth/blob/5ead3f849908de5c4627347576f0d5a7ec3ae490/docs/docs/structs/anonymous-records.mtf
[const-records]: https://github.com/nyejames/moth/blob/5ead3f849908de5c4627347576f0d5a7ec3ae490/docs/docs/constants/const-records.mtf
[const-templates]: ../../docs/constants/const-templates.mtf
[tir]: ../../compiler-design-overview.md#templates-and-tir
[directives]: ../../docs/directives/directives.mtf
[identities]: ../../compiler-design-overview.md#stable-semantic-identities
[stage-two]: ../../compiler-design-overview.md#stage-2-header-syntax-and-interface-binding
[stage-four]: ../../compiler-design-overview.md#stage-4-ast-semantics
[layout]: ../../compiler-data-layout-design.md
[new-closures]: https://github.com/nyejames/moth/blob/6b7446c463341d51a358524fb3ebc34adf6600d9/docs/docs/closures/closures.mtf
[new-types]: https://github.com/nyejames/moth/blob/6b7446c463341d51a358524fb3ebc34adf6600d9/docs/docs/custom-types/custom-type-declarations.mtf
[new-fields]: https://github.com/nyejames/moth/blob/6b7446c463341d51a358524fb3ebc34adf6600d9/docs/docs/custom-types/construction-and-fields.mtf
[new-anonymous]: https://github.com/nyejames/moth/blob/6b7446c463341d51a358524fb3ebc34adf6600d9/docs/docs/custom-types/anonymous-custom-types.mtf
[new-constants]: https://github.com/nyejames/moth/blob/6b7446c463341d51a358524fb3ebc34adf6600d9/docs/docs/constants/constant-custom-values.mtf
