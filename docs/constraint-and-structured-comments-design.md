# Constraint contracts and structured comments

Status: accepted post-cutover design. Sections 1-6 define the approved replacement surface, to be implemented after the coordinated syntax migration and required frontend/const work. Until each follow-up lands, the existing language references govern the in-flight grammar and the progress matrix records actual support. Section 7 points to pending research, not accepted proof syntax or a prerequisite.

This design separates three roles: directives configure a construct, constraints require proof of a property and comments document source. Preserve existing semantics unless this document explicitly changes them. There is no compatibility dialect.

## 1. Source vocabulary

| Form | Role |
| --- | --- |
| `$name` | Compiler-owned source modifier or template-head directive |
| `must CONTRACT` | Statically checked obligation |
| `-- text` | Line comment in code or a template head |
| `--[...]` | Structured documentation at the start of a code line |
| `UPPER_CASE` | Named contracts, including traits and builtin constraints. Existing numeric-family names retain their own meaning. |

Keep `$export`, `$config`, `$fast_math`, `$runtime` and `$region name` in their existing source-modifier positions with their existing operands and attachment rules. Future `$test`, `$layout`, `$feature` and other directive proposals keep their own delivery and design boundaries. Keep template-head directives and comma-separated head syntax. Do not introduce `$:`, a grouped directive list, another sigil, a new control-flow head or a new arithmetic mode.

The constraint spellings replace the source directives:

| Old name | Replacement | Meaning |
| --- | --- | --- |
| `$safe_math` | `must NOT_USE_FAST_MATH` | Prove absence of relevant fast arithmetic, including transitive calls. |
| `$infallible` | `must NOT_FAIL` | Prove that no recoverable error escapes and no reachable Moth semantic trap can execute. |
| `$no_suspend` | `must NOT_SUSPEND` | Prove that an invocation cannot suspend, including reachable callees and invocation-owned joins. |

The first two guarantees already have a verifier. Non-suspension has a separate delivery gate. The name and grammar do not establish an implemented proof. No other builtin constraint is approved here.

## 2. Callable and statement constraints

```moth
$export
$fast_math
add {
    must NOT_FAIL,
    a U8, b U8 -> U8
:
    return a + b
}

sum_small {
    must NOT_USE_FAST_MATH,
    must NOT_FAIL,
    a I8, b U8 -> I16
:
    return a + b
}
```

A constraint is an individual comma-separated head item, prefixed by `must`. Canonical style places these items before parameters, one per line. Require a contiguous constraint prefix before parameters and the result arrow at that head's own depth. A head may contain constraints without parameters or results. The implementation colon still follows the head. Head-only requirements have no colon. Use one `must` per constraint, never a grouped list, bare uppercase head item, `must not` negation or `must::` selector. A duplicate name within one head is an error with both locations. Order is semantically irrelevant.

A named free function, method or generic function declares its requirements in its head, not in a preceding attachment. Constraints govern invocation of its runtime body. Preserve the current rejection of numeric constraints on const function heads and inside const function bodies. Parameter defaults remain declaration-owned compile-time expressions, not runtime invocation effects. Existing argument evaluation at a call site remains the caller's work.

```moth
$fast_math
must NOT_FAIL
~total += amount

must NOT_USE_FAST_MATH
must NOT_FAIL
{
    update_position()
    update_velocity()
}
```

A statement constraint is a prefix line naming one constraint, attaching to the next complete eligible runtime statement. Several consecutive prefix lines and source modifiers attach independently to that same target. Permit the existing same-line stacking of dollar modifiers, but use one `must CONTRACT` per physical prefix line with no commas or following target on that line. Comment-only lines may intervene. A blank physical line outside a structured comment, a scope boundary or EOF breaks attachment. No prefix constraint on a following callable declaration, individual arm, expression, import or type declaration. Preserve existing numeric-constraint eligibility including the complete statement's header and bodies, caller-authored operands, initialisers, compound write-backs and nested lexical scopes. The constraint does not become an enclosing file mode.

Initial statement delivery covers the two existing numeric guarantees. `NOT_SUSPEND` is callable-only in the accepted Channels design. Statement-level non-suspension would need its own boundary decision and is not enabled here.

`$fast_math` remains a preceding behaviour modifier on its existing runtime callable/statement targets. It cannot appear in a head or in a head-only contract. Stacked `$fast_math` and `must NOT_USE_FAST_MATH` are not a syntactic conflict. Actual relevant fast use determines failure. `$region` retains its independent body-entry boundary: a loop's header runs before region entry while a numeric constraint covers the complete statement.

See [current constraint semantics](docs/directives/constraints.mtf) and the [numeric backend contract](developer-docs/numeric-backend-contract/numeric-backend-contract.mtf). Preserve exact numeric types and operator rules, fast integer wrapping, fast floating/trapping behaviour, ordinary explicit casts, collection/memory/foreign validation, range guards, error recovery and the trap boundary. `NOT_FAIL` permits a locally recovered error only when recovery also meets the guarantee. It does not imply termination, purity, non-suspension or absence of fast operations. A declared error slot remains in the signature and ABI and keeps ordinary call-site handling obligations even if its implementation is proved unable to return an error. `NOT_USE_FAST_MATH` does not promise that checked arithmetic succeeds.

Preserve the existing mandatory proof domain, authored selected-fast witnesses, static selection and validation policy, transitive proof, deterministic convergence and diagnostics. A guarantee is not a request to change arithmetic, insert a dynamic guard, disable a check or broaden optional optimisations. Removing a constraint from an otherwise valid closed program cannot change its execution semantics. It can remove evidence required by another contract and thereby make a consumer invalid.

## 3. Traits and conformance

```moth
SAFE_OPERATIONS = {
    must NOT_USE_FAST_MATH,
    must NOT_FAIL,

    add {This, a I8, b U8 -> I16},
    subtract {This, a I8, b U8 -> I16},
}

Calculator must SAFE_OPERATIONS
```

A trait may declare constraints as a prefix in its comma-separated requirement list. Each applies to every directly declared callable requirement. Individual head-only requirements may add constraints:

```moth
DATA_SOURCE = {
    must NOT_USE_FAST_MATH,

    read {This -> String, Error!},
    clear {must NOT_FAIL, ~This},
}
```

The effective guarantee set is the union of the trait-wide and requirement-local sets. Reject duplicates within either list. Overlap across the two distinct levels is an idempotent union, not a change in meaning. A trait-wide guarantee applies to method invocation, not unrelated methods of the type or the nested callback signatures of its parameters. A trait with constraints needs at least one actual method requirement. Ordinary empty marker traits stay valid. Do not introduce inheritance, aliases, standalone constraint-set declarations or type-wide execution guarantees.

Conformance remains explicit and same-file, with the exact existing receiver, input, result and error shape rules. The implementing method need not repeat a required guarantee if the existing mandatory verifier proves it. The conformance does not configure the method's arithmetic mode. A method that cannot prove the obligation rejects conformance with the required guarantee's site and a useful implementation witness. Stronger proven guarantees can satisfy a weaker requirement.

Retain the existing materialisation-based policy for executable generic instances. A dormant generic template is not a completed effect summary. Record its declared obligations and the resolved trait requirements, and validate the relevant concrete method/instance before its conformance evidence is used as a settled executable guarantee or a successful consumer is published. For concrete non-generic methods, check all declared conformances, not merely those reached by entry output. Do not narrow a generic limit, inspect candidate implementations to choose a type or treat an unused template as a proof of every instance.

`Label must DISPLAY_TEXT` and `TEXT must not FALLIBLE_TEXT` retain their existing grammar and exact meaning. Neither admits builtin constraints in place of traits. A builtin constraint is not a type, trait, generic limit, runtime value or standalone callable. See [traits](docs/traits/trait-declarations.mtf), [requirements](docs/traits/trait-requirements.mtf), [conformance](docs/traits/conformance.mtf) and [generic limits](docs/generics/generic-limits.mtf).

## 4. Callback contracts and closures

```moth
process {
    must NOT_FAIL,
    transform {must NOT_FAIL, value I32 -> I32},
    input I32 -> I32
:
    return transform(input)
}
```

A head-only callback signature in a parameter, a declared field or a trait requirement may specify the guarantees of every invocation through that slot. Finite nested signatures use the same head grammar. A receiving contract requires proof at formation, forwarding and replacement. Forming or storing a callback is not an invocation of its body.

A contextual closure literal may declare its own constraints before its contextual binders:

```moth
result = process({must NOT_FAIL, candidate:
    return candidate
}, input)
```

The literal still receives its input types, access, result/error and retention contract from its immediate receiver. Validate the literal's declared guarantees and the receiving slot's requirements together. A zero-input literal with a constraint has a nonempty head, for example `{must NOT_FAIL: ...}`. A literal starts in ordinary checked arithmetic. A formation-site `$fast_math` never enters the closure. Use a preceding `$fast_math` on eligible statements or a plain scope inside the body for deliberate fast execution. Do not create a prefix modifier on a closure expression or a head-level mode.

When forwarding a callback whose body is not available, use only its established contract and available settled evidence. A callback guaranteeing more can satisfy a receiving slot requiring less. A callback with unknown effects cannot satisfy a stronger slot unless the actual proof is available. The invocation checker can rely on the required and validated guarantees of the receiving slot, without reopening a body. It cannot assume undeclared absence of failure, traps or fast use. Closures already require non-suspending execution independently of annotation; that restriction remains.

Preserve exact ordinary signature compatibility and retention rules. For nested callback inputs, compatibility must also respect the opposite direction of the input obligation: a supplied callable cannot require a stronger callback argument than its receiver promises to supply. Check this recursively at each nested receiving signature. For a method satisfying a trait, its accepted callback argument contracts must admit every callback allowed by the corresponding trait requirement. Its own execution guarantees must meet the requirement. Do not infer variance of ordinary types, access, error slots, Never, defaults or retention from this rule. Names and defaults keep the established receiving-call semantics.

The grammar and retained constraints can be delivered before closure execution. Only the closure implementation may establish actual callback effects, storage and invocation support. Keep the existing capability gate on valid but unavailable closure execution. A well-formed `NOT_SUSPEND` obligation must receive a precise deferred-capability diagnostic until the shared suspension proof exists. Closures deliver or consume that proof and Channels extends it to the actual operations and joins. Head-only foreign annotations cannot assert builtin constraint evidence. Trusted per-callable registration remains the only way to establish absent foreign hazards. See [closures](docs/closures/closures.mtf), [Channels](docs/async/channels.mtf) and [external binding contracts](docs/packages/external-binding-contracts.mtf).

## 5. Exact semantic reservation and evidence ownership

Protect the exact Moth source names `NOT_FAIL`, `NOT_USE_FAST_MATH` and `NOT_SUSPEND` in semantic name resolution, analogous to `ANY`. Do not place them in the shared lexical keyword/reserved-word inventory. A user cannot redefine, shadow, import or alias a declaration to one of these exact names. Do not create a case-insensitive or leading-underscore reservation. `not_fail`, `NotFail` and `_NOT_FAIL` remain available in Moth subject to ordinary category and lexical rules. All exact and variant spellings remain available as MON names. Do not reserve future candidate names.

Use one compiler-owned exact-name classifier/identity for the three constraints. For this migration, in a head or prefix obligation position, `must` selects this builtin vocabulary. At a type/trait conformance site, use the existing trait resolver and reject a builtin constraint as the wrong contract kind. Resolve context structurally before naming. Unknown names in constraint position receive a constraint-specific error, never an implicit trait lookup or value lookup. User-defined and imported constraint identities remain a separate future design.

Keep authored required contracts, resolved callable effects and discharged evidence distinct. A declaration or assumed initial state is not proof. A compact finite set and source spans suffice for current requirements. Consume existing fast-use, escaping-error, trap and eventual suspension facts through the existing summary convergence. Do not store another summary or add general effect parameters, a registry of executable proof hooks, a new solver or a new fingerprint domain. Declaration-only requirements belong to signature/trait metadata, with method/statement verification consuming the existing semantic owners. Retain canonical constraint identities and declared nested requirements across interfaces, re-exports, generic materialisation and compatible invocation. Do not send donor-local IDs or spans as semantic identity.

Public contracts that differ in required guarantees must not compare equal. Use existing canonical interface comparison and fingerprint owners, including resolved effect summaries when they change. For a given executable, optional proofs and profile-specific optimisation cannot change accepted constraints or erase required evidence. A trusted foreign implementation supplies closed per-callable facts, not blanket trust. A missing or provisional fact never proves an absence.

## 6. Structured documentation and template head comments

```moth
--[$md:
    Adds two bytes using wrapping arithmetic.

    [-- TODO: Add an overflow example.]
]
$export
$fast_math
add {
    must NOT_FAIL,
    a U8, b U8 -> U8
:
    return a + b
}
```

Replace `$doc value` with a documentation template in code comment syntax. Exactly `--[` with no whitespace between dashes and bracket starts the structured form at the start of a logical code line after optional indentation, outside a template head. Ordinary `--`, `-- [` and a trailing comment after executable code retain single-line comment behaviour. In raw template text, .mtf text, quoted data and embedded languages, the sequence retains its host meaning. A structured comment ends at its matching template closer, which may span lines. The inner template uses ordinary nested delimiter, text and formatter semantics. A missing or malformed closer receives the ordinary source diagnostic with the opening site. Only whitespace or an ordinary trailing comment follows the closer on that logical line.

A documentation template receives `String` and uses ordinary compile-time construction and folding. It may use constants, expressions, completed wrappers, nested templates and explicit `$md`. It must fully resolve to eligible documentation text and cannot require runtime evaluation, expose an unresolved slot/helper, publish a builder slot or create an executable fragment. Preserve the old documentation operand's text/resource restrictions. No implicit Markdown mode is introduced in .moth. Use the existing declaring environment and visibility/ordering rules, not the target's parameter or body scope. File documentation uses the owning file's top-level environment and existing compile-time dependency rules. Structural dependencies needed for evaluated documentation follow the normal graph, visibility and invalidation rules. Documentation and its dependencies do not create runtime calls, assets or entry fragments merely by being documented.

Documentation attaches to the next eligible declaration (including existing eligible local declarations) across its prefix modifiers and intervening ordinary comment-only lines. A blank physical line after the comment breaks attachment. The target must start on a later line. Allow one document per target. Missing, duplicate or unsuitable targets are diagnosed, never searched past. A structured comment can also document its file: an initial documentation template before the first source item, separated by a blank line or EOF, is file documentation. Permit leading ordinary comments and whitespace, and only one such file document. An initial template immediately followed by its eligible declaration (possibly via modifiers) documents that declaration instead. Blank lines inside a balanced documentation body are content, not attachment boundaries. File metadata is keyed by its owning logical source. It does not manufacture a declaration or change file roles.

```moth
--[$md:
    Utilities for processing counters.
]

-- TODO: Improve the counter API.

--[: Resets the current counter.]
reset {:
    reset_counter()
}
```

### Comments in template heads

Use ordinary line comments for notes and tasks. Remove source `$todo` and template `$note`. There is no template `$todo`. The word `TODO` is ordinary text that an editor can highlight. It has no attachment, type, evaluation or metadata.

```moth
message = [:Ready[-- Old wording used [old_name].]!]
label = [$md, -- Keep this condition last.
    if visible:Ready]
```

In a template head, `--` starts a line comment even before an adjacent `[`. It ends at the physical newline or just before the head's closing `]`, whichever comes first. Balance square brackets within the comment on that line. An inner `]` closes a commented `[`. The first unmatched `]` belongs to the enclosing head. Leave it for the normal delimiter owner. Reset comment depth at the newline. Comment text is opaque, including colons, commas, quotes and unknown names. Outside comments, quoted data keeps its normal lexical rules.

The first example produces `Ready!`. A nested head containing only comments and layout disappears before contribution routing. It supplies no slot, output, type evidence or dependency. Preserve surrounding text. Do not turn an ordinary empty collection `[]` into a comment or allow a comment to satisfy a missing operand. A comment by itself cannot serve as a value or entry fragment. In a nonempty head, resume ordinary parsing after the comment. Use one comment per line for longer notes.

Keep `--` literal in template body text, including the implicit body of a `.mtf` file. With `--[`, the dashes stay text and the bracket follows existing body rules. Never recognise documentation there. Literal code listings and embedded languages keep their own rules.

### Migration and ownership

An editor commenting out bracket-led source must insert `-- ` with a space. Check earlier `--[` lines by intent. Rewrite tasks as ordinary comments and migrate multiline notes without exposing old content as executable code or body text. Remove the previous validation of source TODO operands. Reject retired directives without a compatibility grammar.

Reuse the lexer and ordinary template construction for documentation. Keep source-owned ranges and exact spans. Header and statement owners attach each document once. Reuse the existing folded documentation metadata and fingerprint owners, adding file ownership where needed. Skip line comments lexically. Neither form creates a HIR node or runtime fragment. Update the Moth highlighter and editor comment command. Preserve other language profiles and MON comment semantics.

## 7. Future whole-proof constraints (pending design)

The [verified constraints with Moth predicates](verified-constraints-proposal.md)
draft explores user-authored ALL_CAPS mathematical specifications, imported
and applied through the same `must` syntax. The initial research direction
is a distinct function-shaped declaration with a Bool predicate body, not
a path-specific directive or another globally reserved name per property.
Parameterised specifications remain a later possibility.

Reopen this design in late beta after built-in testing. This draft replaces
the earlier proof-path starting point in PR #62 without accepting a new
grammar or reserving additional names. Keep the builtin vocabulary small
and review its stability before beta. Package specifications would supply
properties to prove, never authority to approve their own evidence.

The immediate migration keeps its closed builtin set and existing mandatory
proof owners. It needs no solver, extension registry, general proof IR,
proof-only package resolution or placeholder syntax. Separate required
contracts from validated evidence and underlying execution facts as in
section 5. The separate checked-proof-budget research changes proof effort,
not source semantics, and is not a constraint of its own.

## 8. Delivery and authority handoff

The coordinated syntax migration already owns braced heads, statement scopes, source directives and corpus conversion. Let it finish unchanged. Keep the mandatory post-syntax shared frontend preparation and remaining const-function work in their existing order. Then deliver constraint contracts and the independent structured-comment migration before closure execution, fast Core Math, foreign trust and Channels. The roadmap owns their serial position. Both follow-ups must establish their baseline against the integrated post-cutover tree, not the currently running feature worktree.

The implementation plans own code changes, migration evidence and deletion. On each cutover transfer the relevant durable rules into the canonical unsuffixed references and their architecture owners. Change supported examples and progress only with actual delivery. Consolidate the settled rules into the permanent authorities as the two migrations land. This document owns the accepted follow-up until then. The separate proof draft owns the pending research. Do not maintain a second permanent grammar or promote the research syntax into accepted source examples.
