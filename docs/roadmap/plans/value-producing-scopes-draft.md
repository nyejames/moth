# Value-producing scopes

**Design proposal for later review.** The current [plain scope](../../docs/language-overview/blocks-and-statements.mtf)
is a statement. This proposal adds a use for the same braces when a declaration,
assignment or return needs a result. No implementation is scheduled.

## Keep temporary work local

A short calculation can need a loop, mutable storage and early exits. Keep
those details inside the initialiser and give the rest of the function one
immutable binding.

```moth
names = ["Priya", "", "Rob", "Emmy", "Huw"]
guests = {
    selected ~[String] = []
    loop names |name| {
        if name is "" { continue }
        ~selected.push(name)
        if selected.length() is 3 { break }
    }
    then selected
}
```

After the scope closes, `guests` holds `["Priya", "Rob", "Emmy"]` and
`selected` is out of scope. Even with empty input, `then` runs once after
the loop and supplies one collection. Prefer a bracket loop for simple
collection construction and a named function when the operation merits reuse.

## Where braces produce values

Use the [value-producing if](../../docs/branching/value-producing-if.mtf)
receivers. The entire right-hand side or success return consists of the
scope. Put the opening brace on the introducer's logical line. Use ordinary
statement separators and closing braces. There is no head, colon or implicit
last expression.

| Receiver | Example |
| --- | --- |
| New binding, inferred or annotated | `title = { then "Guide" }` or `items ~[I32] = { then [] }` |
| Simple write to a writable place | `~count = { then count + 1 }` or `~point.x = { then 0 }` |
| Multiple new or existing targets | `~left, ~right = { then right, left }` or `~count, label = { then 1, "ready" }` |
| Whole success return | `return { then title, count }` in a function returning `String, I32` |

Require at least one success slot. Exclude compound writes, `return!` operands,
one item of a longer return list and direct nesting as `then { ... }`. A scope
cannot be an argument, operator operand, condition, collection element, template
interpolation or base for chaining. Parentheses cannot expand this set.
Bind an intermediate result before using it in an expression.

### Distinguishing other braces

- In statement position, `{}` is still an empty scope. A standalone scope
  preserves an enclosing `then` target and never creates one.
- A [closure](../../docs/closures/closures.mtf) needs a callback slot and a
  head separator, as in `{: return 1 }` or `{x: return x }`. Preserve that
  syntax at callback arguments and field writes. A value scope creates no
  callable. A head-only signature stays a signature.
- At file level, bare `name = {` can also start a
  [trait](../../docs/traits/trait-declarations.mtf) or, when empty, an
  unrestricted generic. In the retained declaration parser, an empty body or
  a first requirement such as `caption String` or `display {` selects that
  grammar. Preserve its errors for malformed requirements. A statement start
  such as `if`, `loop`, `then` or `local =` instead selects runtime work, legal
  only in an entry root. A typed local such as `count I32 = 0` starts like a
  field requirement, so settle how the two are told apart. Apply naming rules
  afterwards. Thus `Item = {}` remains a generic and file-level `value = {}`
  gets a naming diagnostic with a hint about missing production. A local
  `value = {}` or an explicitly typed `value I32 = {}` lacks a result.
- Use the existing opener, depth and logical-line rules. Ignore comments
  and respect nested callbacks, templates and quoted text. Never search a
  body for `then` or a colon to classify it, or retry a failed parse under
  another grammar. Templates inside an entry initialiser are local values,
  never direct page fragments.

## Which construct receives `then`?

```moth
describe {
    names [String], index I32 -> String, I32
:
    return {
        if index < 0 { then "invalid", 0 }

        label = {
            name = names.get(index) catch { then "guest" }
            if name is "" { then "anonymous" }
            then name
        }
        then label, names.length()
    }
}
```

A negative index skips the lookup and supplies both return slots. If the
lookup fails, the handler supplies only `name`. A blank name finishes the
inner scope. The last `then` finishes the outer scope and the receiving
`return` leaves the function.

- Execute a received scope once when control reaches it. `then` supplies the
  nearest active producer and skips the remainder of that body. Nested
  received scopes, value conditionals, matches and value handlers install
  their own target. Restore the previous target on leaving them.
- Statement branches, match arms and plain statement scopes inherit the
  target. Extend this rule to the winning `when` arm or `else:` fallback of a
  [readiness selection](../../docs/async/channels.mtf). Only the body can use
  the enclosing `then`. The selection stays a statement.
- An ordinary loop blocks an outer `then`. A scope received *inside* the loop
  may use its own `then`. A no-success handler cannot supply an outer result.
  No target crosses a callable or template boundary.
- `return`, `return!`, `?` and `!` keep their enclosing callable contracts.
  `break` and `continue` still target the nearest loop. An exit to an outer
  loop skips the receiver. In an inner loop, `break` resumes after the loop
  and `continue` starts the next iteration. Neither completes the value scope.

### Completeness and recovery

Every reachable path must produce all slots, leave the scope through a legal
control transfer or provably diverge. Require at least one reachable production
across the body. A reachable fallthrough is an error even for an optional
receiver. Reject a received scope whose paths all exit or diverge. Use a
statement scope instead. A standalone Never call can terminate a path but
cannot fill a slot.

```moth
caption String? = {
    if visible { then "Guide" }
    then none
}
```

Removing `then none` leaves a path to the closing brace. Report the missing
result there. Validate authored branches before ordinary static selection.
An unreachable tail supplies no inference evidence but still receives normal
source checks. If selection leaves only an exit, keep that exit and omit
the unreachable receiving write.

Keep [recovery](../../docs/errors/catch-and-recovery.mtf) on eligible
expressions inside the body. Reject `value = { ... } catch { ... }` in v1.
A handler covering a group of statements would need a separate design.
Ordinary implicit failures, typed errors, propagation and traps keep their
existing boundaries.

## Results, access and lifetime

- Use the [ordinary receiving rules](../../docs/functions/returns-and-multiple-values.mtf).
  Each `then` supplies one single-result expression per slot in order.
  To forward two call results, bind `a, b = pair()` and write `then a, b`.
  There is no tuple, automatic expansion of `then pair()` or error slot.
- Each new local becomes visible after its initialiser. Existing targets
  remain subject to ordinary access checks. Child names stay local and
  visible names cannot be shadowed. An unannotated local infers its own
  single result even inside a multiple-result function.
- Apply exact receiver types per slot. `items [I32] = { then [] }` has an
  element type while `items = { then [] }` lacks one. Preserve the immediate
  context required by `none`, casts and runtime anonymous children. Sibling
  paths cannot invent nominal identities. Infer missing slots from compatible
  reachable productions using the enclosing body's numeric mode.
- Evaluate produced expressions once from left to right. Read every result
  before writing any receiving target. The swap above reads both old values.
  If a later operand propagates failure, publish no results and keep earlier
  effects. A write through an existing mutable alias still updates its referent.
- A produced value can share its source allocation or another result's
  allocation. It does not retain the local binding cell. Preserve provenance,
  access and last-use checks. Independent contents require an eligible
  `copy`. Inferred storage can outlive a local name when lifetime proof permits.
- A value scope creates no task join or declared region. Release local endpoint
  obligations and run ordinary cleanup on each exit that leaves their scope.
  A nested runtime statement can own a [declared region](../../docs/memory/declared-regions.mtf).
  Reject any result that would retain a reference into that region after exit.
- Put placement on the receiver, for example
  `page String into request = { then render() }`. Every producing path needs
  a fresh eligible root or independent copy and legal retained edges. Reject
  direct `$region` attachment to a producer and an inner `into` declaration
  that would introduce a name outside the producer. An earlier `then` could
  skip that declaration. Straight-line statement scopes keep their existing
  ancestor placement rule.

## Compile-time boundary

Allow the same receivers in eligible [const functions](../../docs/functions/function-declarations.mtf).
For example, the const call below uses a value scope to keep a working
collection local.

```moth
make_labels #{
    first String -> [String]
:
    return {
        labels ~[String] = [first]
        ~labels.push("Help")
        then labels
    }
}

navigation #= make_labels("Home")
```

Apply existing static eligibility, dynamic access checks, work and memory
limits and folded graph publication. Preserve sharing across results. A
runtime scope stays runtime even when every operand is constant.

Leave direct `#= { ... }` and `#Type = { ... }` initialisers, defaults and
configuration outside v1. A constant declaration requires a fully folded
value. Admitting a statement body there would require its own dependency,
exit, evaluation budget and publication rules. A const call already provides
that boundary.

## What the compiler can reuse

The compiler parses the grammar these examples build on, but not a received
scope. Recheck these owners in
[`src/compiler_frontend/`](../../../src/compiler_frontend) when writing the
plan. Preserve the [compiler's receiving and exit contracts](../../compiler-design-overview.md#value-producing-blocks-and-terminality).

1. **Dispatch at the receiver.** Extend the declaration classifier
   in `headers/` and the shared dispatcher in
   `ast/statements/value_production/receiver/mod.rs`. Today `body_return.rs`
   and `multi_bind.rs` in `ast/statements/` also test for `IF` before dispatch.
   Check `ast/statements/declarations.rs`, direct and projected writes in
   `ast/expressions/mutation.rs` and pending numeric writes in
   `ast/statements/body_symbol.rs`. Keep one admission rule for ready and
   deferred receivers. Leave the general expression parser closed.
2. **Parse one child body.** Share the statement reader in
   `receiver/block_body.rs` with the plain scope. Install an
   `ActiveValueProductionTarget` in the child `ScopeContext`. Keep its
   opener, body scope, source span and enclosing numeric domain. Reuse
   `parse_values.rs`, `completeness.rs` and `ast/statements/control_flow_exits.rs`.
   Generalise the shared fallthrough and producing-path checks to one body.
   Avoid synthesising a condition, second arm or callable.
3. **Finish each slot once.** Extend `receiver/result_type.rs` and the
   existing mixed-slot inference in `value_production/multi_bind.rs`.
   Its `finalize_inferred_value_block` currently treats a lexical scope before
   inference as a compiler bug. Handle the single body there. Carry a pending
   body through `receiver/retained.rs`, including its multi-bind producer facts,
   then resume the same completion path at the body root without reparsing.
4. **Reuse the executable lexical form.** Static selection in
   `ast/module_ast/finalization/static_if_specialization.rs` already builds
   `ValueBlock::LexicalScope` with `folded_result: false`. Keep `true` for
   folded call results. A standalone scope remains `NodeKind::LexicalScope`.
   Check `value_block_owned_exits` against `take_terminal_receiver_body` when
   a nested static branch removes the last production. The lexical case
   currently starts with possible fallthrough. Unreachable work after a
   selected exit must not add failure effects or an empty result edge.
5. **Check both consumers.** In `hir/hir_statement/value_blocks.rs`,
   `lower_value_lexical_scope` already enters a child block and joins in the
   parent. `lower_then_value_statement` stages reads and sends ordered
   `Jump` arguments to that join. In `ast/const_values/const_execution/`,
   `instructions.rs` recognises executable lexical bodies and distinguishes
   `Then` from handler `Recover`. `execute.rs` delivers the slots through
   `execute_then` and `receive_values`. Keep the existing HIR, interpreter
   and backend protocols.

## Acceptance cases for the implementation plan

Turn these examples into acceptance cases against the current grammar. Start
with the existing [integration cases](../../../tests/cases) and
[HIR tests](../../../src/compiler_frontend/hir/tests/value_block_lowering_tests.rs).

- Exercise the guest list with empty and long inputs and `describe` on each
  path. Check exact results, evaluation order, swap and mixed writes. Pass
  two mutable targets to a helper. Have its first operand log once and its
  second propagate failure. Catch the call in the caller and verify both
  targets retain their old values and the log appears once.
- Pair a local inferred result with a different enclosing return type,
  a pending numeric multi-bind and a projected write. Check aliasing,
  independent copies, invalidated reads, shared const results and repeated
  execution under the existing budgets. Compare supported runtime targets.
- Contrast an outer loop exit, an illegal `then` across an inner loop or
  statement handler and a legal nested producer. Check a statically selected
  early return, no reachable empty jump to a result join and no effects from
  dead work. Keep inactive-branch type errors.
- Distinguish traits, closures, statement scopes and entry initialisers,
  including wrong casing, nested colons, a missing closer and a following
  valid declaration. Check region escape and endpoint release when available.
- Assert diagnostic reasons and source sites. Point to the closing brace
  for fallthrough, the producer for all-exit bodies and the offending
  `then` slot with its receiver for arity or type errors. Name any blocking
  loop or handler. For an invalid operand suggest a local binding. Avoid
  misleading missing-`else` or `if` messages.

Useful controls include `value_then_crosses_loop_rejected`,
`value_then_crosses_statement_catch_rejected`,
`scalar_retained_inferred_multi_bind_runtime`,
`const_function_multi_bind_staging_success` and
`static_if_value_producing_branch_selection`.

Before scheduling, confirm the proposed const and placement limits and
the behaviour of selected arms. Promote agreed rules to the language,
memory and compiler references when the design is adopted. Keep current
syntax, support status and implementation work unchanged until then.
