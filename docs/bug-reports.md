# Bug reports

A lightweight queue for unresolved bugs and issues discovered during other work or a Correctness audit. Any agent may record an unrelated, non-blocking concern here and return to its task without starting a formal audit. This includes concrete documentation, test, redundancy and efficiency leads found outside the current scope.

Check for an existing entry before adding one. Name where the problem lives, what was observed or looks suspicious and a useful next investigation. Distinguish confirmed defects from unverified hypotheses. Keep the format flexible and the entry short when evidence is limited. Follow [the audit guide](./roadmap/audit-guide.md) for formal audit coverage and findings. Remove an entry in the commit that resolves it.

## Open

### Concrete parameter and constructor receivers lose empty bracket types

- On `2070a3cc4` and the saved S14 baseline, declare `take {scores [String = I32]:}` and call `take([=])` or `take(scores = [=])`. Both report `MOTH-TYPE-0002` at the empty map. A typed binding passed to the same function succeeds, as does `return [=]` with the same declared return type.
- A concrete `[I32]` parameter with `[]` and a concrete map field passed `[=]` through a constructor fail similarly. Trace `construction_receiver` from `ast/expressions/call_arguments.rs` into ordinary bracket dispatch. Preserve rejection for an untyped empty value or an unconstrained generic parameter.

### Duplicate map key checks differ for a named constant

- On `2070a3cc4` and the saved S14 baseline, `label #String = "Hi"` followed by `scores [String = I32] = ["Hi" = 1, label = 2]` passes `moth check`. On the reviewed tree, using a second quote, a character list, a completed template or a const call instead of `label` reports `MOTH-SYNTAX-0033`. Making `scores` a constant also diagnoses the named duplicate.
- Check the completed-key policy and timing at `ast/statements/collections.rs::try_extract_known_map_key`. Compare imported and local constants before deciding which expression paths need correction. Unknown runtime keys remain distinct from values available to the compiler.

### Timer tests can report `CollectorBusy` under the parallel gate

- `projects::check::tests::config_ast_timers_use_dedicated_identities` panicked with `CollectorBusy` in a parallel gate and passed in isolation. The test already acquires `lock_instrumentation_tests`.
- Unverified suspicion: a concurrent command test can start a collection without that lock. For example, `check_only_provider_discovery_does_not_change_the_canonical_artefact` in `src/projects/tests/check_tests.rs` invokes `run_build_command` without the lock; `src/projects/build_command.rs` starts a command timing scope when collection is enabled. Check which tests opened a session in the failing process before attributing the failure to this call path.

### Imported inserts only fill character-text slots

- In `@entry.moth`, declare `wrap #[I32] = [:[$supplied key:[7]]]`, `fill #String = [$in key:[1]]` and `out #[I32] = [wrap:[fill]]`. The local fill can be checked before its payload is discarded. Move `fill` under `$export` in `provider/@mod.moth` and add `@provider fill` in `@entry.moth`. The ordered application now reports `MOTH-RULE-0052` at the imported fill. Re-exporting the fill has the same limit. Use an ordinary `String` receiver to keep the existing text behaviour.
- The same boundary covers `[$in key:[""]]`, `[$in key:[$supplied live:]]` (including a layout-only guard body), `[$in key:[if false:["bad"]]]` and `[$in key:[loop 0 to 0 |i|:["bad"]]]`. Folded public text alone cannot distinguish an empty String member from no members, recover empty guard bodies or validate inactive operands. Typed payload publication in syntax Phase 8 owns this work. Keep those facts in the published schema without evaluating inactive operands.

### Receiver-dependent template operands need an operand draft

- In a function returning `[I32]`, `value ~= 1` followed by `return [[:[value][$slot]], change(~value):]` reports `MOTH-SYNTAX-0022` for a redundant colon. Here `change` increments its mutable `I32` argument and returns `[9]`. With `value ~I32 = 1` the result is `[2, 9]`. Check inline receiver recognition before numeric completion; the cause is unverified.
- The parser looks ahead over existing tokens to tell a complete insert operand from an ordinary expression. The lookahead carries the classified key through grouping and insert-only body wrappers; the parser still parses the operand once, and routing still owns validation and presence.
- The numeric replay used for template operands does not cover every receiver-dependent literal. Without an expected collection type, `[]` produces `BracketLiteral::Incomplete`, with no pending numeric expression to replay. Nonnumeric entries such as `[""]` materialize an inferred collection eagerly; they do not produce deferred entry fragments. A row receiver can need the literal's shape to decide whether to store one row or splice several.
- A receiver-owned operand draft, or deferred literal recipes covering empty and nonnumeric entries, would remove parse-time lending. `apply_head_receiver` and `type_arguments` now take `&mut TypeEnvironment` and a mutable TIR store. Expression replay also needs mutable expression and const services and can re-enter the TIR store. Separate those lifetimes before moving operand selection to routing.
- Inline child decorator templates have the same need. `items #[I32] = [$before [:[1]]:[2]]` types the edge against the declared receiver. `items #= [$before [:[1]]:[2]]` parses the edge as text before the body infers `[I32]` and asks for the annotation. An inline structural edge must not contribute output evidence. A draft should let a complete edge receive the settled contract without changing text outcomes such as `wrapper #= [$before [:[1]]:[some_string]]` for a `String` body.

### Fixed character slots count insert decorators differently through records

On `06458c197`, HTML-JS dev and release render `BEGINxEND` for the direct and stored applications below, but the projected spelling reports `MOTH-SYNTAX-0016`: an upper bound of 2 exceeds capacity 1.

```moth
wrap #[1 Char] = [:[$slot key]]
fill #String = [$in key, $before "{":[:["x"]]]
fills #= (layer = (inner = (part = fill)))
alias #= fills.layer
actual #[1 Char] = [wrap:[alias.inner.part]]
~[:BEGIN[loop actual |v|:[v]]END]
```

Replace the `actual` definition with `[wrap:[$in key, $before "{":[:["x"]]]]` (direct) or `[wrap:[fill]]` (stored). `$after "}"` shows the same split. Investigate character decorator application and fixed-capacity accounting together so equivalent fills render and prove the same bound.

### Named insert decorators and `$fresh` are not preserved consistently

On `cec3d0272`, `recv #String = [$before "{", $after "}":[$slot key]]` renders `{a}{b}`, `{a}` and `{ ab}` for `[$in key:[a][b]]`, `[$in key:[a]]` and `[$in key:[: [a][b]]]` respectively (with `a` and `b` bound to `"a"` and `"b"` and no layout before the first child). A 24-case oracle found the same output for inline and stored fills, with or without `$fresh` and with or without the insert's own `$before "<", $after ">"`. Routing preserves the receiver's direct-child boundaries but silently drops the named helper's opt-out and its own edges. Evidence: `s18-2-fresh-oracle.log`.

Record projection is different, even without Markdown. With `recv #String = [:[$slot key]]` and `part #String = [$in key, $before "{", $after "}":["x"]]`, direct and stored fills render `x`. A const-record projection renders `{x}`. Adding `$md` gives `<p>x</p>` and `<p>{x}</p>` respectively in both HTML-JS profiles. This is the same spelling inconsistency described by the fixed-character report above, not a special Markdown rule. Evidence: `s18-2-projection-oracle.log`. Decide whether a named helper's directives affect its routed children before changing any lane. Ordered named fills still reject these directives.

### Unmatched integration filters have different list and run exit statuses

On `17eaa6626`, `moth tests --list --case aud_0114_no_such_case` printed that no cases matched and exited 0. `moth tests --case aud_0114_no_such_case --terse` reported a selection error and exited 1 (`src/compiler_tests/integration_test_runner/runner.rs:85-96`). [Testing standards](./developer-docs/style-guide/testing.mtf) describe shared selection but not the exit distinction. Clarify the two outcomes for scripts that use listing to preflight focused runs. The reproduction does not establish that the statuses should agree.

### Integration testing standards leave backend order unspecified

On `17eaa6626`, an isolated fixture with `[backends.html_wasm]` before `[backends.html]` listed `html` first. The expectation loader iterates backend keys in sorted order (`src/compiler_tests/integration_test_runner/expectations.rs:40,187-195`). [Testing standards](./developer-docs/style-guide/testing.mtf) require filters to preserve backend order at line 331 but do not distinguish canonical backend order from authored table order. Clarify that contract before making either interpretation a regression requirement.

### Integration manifests accept metadata the CLI cannot select

On `17eaa6626`, an isolated manifest with `id = "--probe"`, a tag `--tagged` and `contract = "--contracted"` loaded and listed all three values. `--case --probe`, `--tag --tagged` and `--contract --contracted` each exited 1 with a missing-value error. The CLI also accepted a padded ordinary tag argument but found no matches, whereas the unpadded tag selected the case. Compare manifest validation (`src/compiler_tests/integration_test_runner/manifest.rs:54-65,92-135`) with value parsing (`crates/moth-cli/src/cli.rs:770-813`). No registered metadata currently uses a `--` prefix. Decide which values are valid at both boundaries before changing either parser.

### Generic capture treats a body-local record label as a module reference

- Confirmed with `ready #[I32] = [:[$slot]]` followed by `read type T {unused T -> String:`, `held #= (ready = "RD")`, `return held.ready` and `}`. The generic body captures the unrelated module wrapper and reports `MOTH-RULE-0052`.
- The lexical capture closure over-selects bare record labels. Making typed wrappers publishable in syntax Phase 8 can mask this rejection without correcting which bindings the closure selects.

### A typed slot default can reach constant ingestion before its const call completes

- On `8b5243c8b0`, declare `Record = |value I32|`, `number #{this Record -> I32: return this.value}`, `one #{value I32 -> I32: return 3 // value}` and `open #[I32] = [:[$slot key = [one(1)]]]`. Checking this source reports “Unfolded operation reached constant ingestion.” A literal `[$slot key = [3]]` succeeds.
- The unrelated const receiver method enables declaration scheduling. `parse_slot_default` requests a completed value while required calls can still be pending. Complete the declaration-owned default before ingestion, including when a consumer later suppresses it. Do not run unused inline insert payloads to do this.
- An actual `[$slot key = [Record(3).number()]]` can precede the `number` method. Calling the rewriter during default parsing is too early: the signature is available but the executable need not be. Retain the typed occurrence through scheduling, including its exact callees, rather than treating a pending default as absent during composition or capacity proof.

### A required const call can execute in an inactive template branch

- Confirmed on `db667b80b` with an explicitly typed destination. In `@entry.moth`, put `fail #{value I32 -> I32: return 3 // value }` above `items #[I32] = [:[if false:[fail(0)]][7]]`. `moth check --terse` reports `MOTH-RULE-0053` at `3 // value`, but the conditional should emit nothing and `items` should contain only `7`.
- Inspect required source-call completion during template expression intake. It should validate the authored call and defer executing it to the template's selected body.
- Completing only the conditional body late can let a later sibling fail first. Completing the entire template late also needs to preserve open ordered wrappers such as `frame #[I32] = [:[if true:[fail(1)]][$slot]]`. With a local const receiver method the scheduled path rejects this wrapper as nonconstant. Complete selected sites in authored order and retain their results for local composition.

### Read-only iteration can reject rows from repeated splices

- With `wrap #[[I32]] = [:[$slot 1][$slot 1][$slot 2 = [[6]]]]` and `get {flag Bool, row [I32] -> [[I32]]: return [wrap:[if flag:[row]]]}`, add `~[:[loop get(true, [1]) |r|:[loop r |x|:[x]]]]` to `@entry.moth`. The checker reports `MOTH-BORROW-0007` against a generated temporary. Neither loop requests mutable access.
- The slot-free equivalent also fails on base `d67d73cfb`. Replace the wrapper and `get` with a `get` body that defines `captured [[I32]] = [:[if flag:[row]]]` and returns `[..captured, ..captured, [6]]`. Repeated replay legitimately retains the members once. Fix the shared splice and alias reasoning in the borrow validator rather than re-evaluating the control or copying its rows.

### Runtime borrow validation slows sharply with nested ordered constructions

- Confirmed during the V4.3a r3 audit. At depth 12, borrow validation exceeded 1.5 s on base `db667b80b` when the construction had an explicit receiver. AST replay did not account for the slowdown.
- The typed baseline repro in debug `moth check --terse` is `probe {n I64 -> I32:` followed by `items [I64] = [:[:[:[:[:[:[:[:[:[:[:[:[n]]]]]]]]]]]]]`, `return items.length()` and the closing `}`.
- A slot-free probe on `d67d73cfb` shows the same scaling with repeated runtime loops. In `@entry.moth` declare `rows {r [I32], rs [[I32]] -> [[I32]]: return [r, ..rs]}`. In one `~[:...]` body repeat `[loop rows([1, 2], [[3], [4, 5]]) |row|:([loop row |cell|:[cell]])]` two, four or eight times. Isolated debug checks took 167 ms, 1.89 s and more than 6 s, respectively. A larger slot-free fragment used to compare S17 lowering spent 460 ms in borrow convergence and took 570 ms end-to-end on the base compiler. Inspect how returned collection aliases interact with successive loop joins.

The same-source receiverless timings used the following declaration and 100 copies of `f0` with distinct names.

```moth
take {n I64:}
f0 {:
    n = 3
    items = [:[:[:[:[:[:[:[:[:[:[:[:[n]]]]]]]]]]]]]
    take(n)
}
```

| Probe | Base wall time | V4.3a r2 wall time |
| --- | ---: | ---: |
| Const late-width nesting, 3 / 6 / 12 levels | 0.086 / 0.083 / 0.131 s | 0.069 / 0.084 / 0.121 s |
| Const structural controls, 3 / 6 / 12 levels | 0.063 / 0.081 / 0.143 s | 0.055 / 0.059 / 0.076 s |
| Declared ordered body, 2,000 children | 0.066 s | 0.066 s |
| Receiverless body, 2,000 children | 0.076 s | 0.066 s |
| Runtime late-width nesting, 3 / 6 / 12 levels | 0.030 / 0.031 / 0.032 s | 0.033 / 0.074 / >1 s |

The base renders the receiverless probes as text. Those rows compare the same source, not the same result type. Check how nested collection materialisation grows the borrow validator's input on the explicitly typed probe.

### Type names receive generic diagnostics in signatures and optional patterns

- Found in the syntax Phase 4 V4.2 audit. With `Label as [Char]` on the preceding line, `f {x I32 Label:}` reports `MOTH-SYNTAX-0001` (expected a comma). `f {x I32 String:}` reports the same diagnostic. Investigate whether signature parsing can point to the missing `->` or `:` instead.
- After `Label as [Char]` and `value Label? = "x"` on separate lines, an `if value is:` arm `Label => io.line("match")` before an `else` arm reports `MOTH-RULE-0049` and suggests a capture. The same happens with `String` instead of `Label` and no alias declaration. Wrapping either name in capture delimiters fails because the name already denotes a visible type. Investigate suggesting a fresh binding instead.

### Moth editor requires optional type markers to touch the type

- Pre-existing editor mismatch found during the V4.2 review. In `@entry.moth`, put `$config` on one line and `label #[Char] ? = "ok"` on the next. `moth check` accepts it, but Tree-sitter marks the directive as `invalid_source_annotations` and exits 1. Removing the space before `?` makes both accept it.
- Check both the shared optional type rule in `editors/tree-sitter-moth/common/types.js` and the `$config` attachment gate in `editors/tree-sitter-moth/common/scanner.h`. They currently expect an attached `?`.

### All-targets Clippy reports needless borrows in header tests

- Found during the syntax Phase 4 gates. `cargo clippy --all-targets` reports two pre-existing `needless_borrow` lints in `src/compiler_frontend/headers/tests/parse_file_headers_declaration_tests.rs` near lines 985 and 1005. `just clippy` does not lint those test targets, so it stays green.
- Remove the borrows and consider whether `just clippy` should cover test targets.

### Unmatched value bracket reports an internal compiler error

- Found in the V1 value-bracket audit. Both the base and V1 report an internal compiler error for `v = ]` instead of diagnosing the unmatched `]`.
- Investigate the transition from declaration-initializer capture to the expression parser when the first value token is an unmatched closer.

### An unclosed group inside a nested bracket head labels the outer opener

- Found: syntax Phase 4 bracket-head colon ownership audit (V0), confirmed by probe and reproduced on the base without any nested colon. In `[f([g(1], 2):outer]` the end-of-file unclosed-delimiter diagnostic labels the outer `(` after `f` rather than the inner `(` after `g`.
- Investigate the opener selection in the open-construct scan in `src/compiler_frontend/utilities/token_scan.rs` when a nested bracket closes over an unmatched group.

### Map progress row misidentifies the float-key rejection

- Found: Syntax Phase 2 Documentation audit. `docs/docs/progress/@entry.moth` describes the float-key fixtures as target rejections. `moth check tests/cases/hashmap_unsupported_f64_key_rejected/input/@entry.moth --terse` instead reports the frontend `MOTH-SYNTAX-0016-MAP` at `1:5`, before target validation.
- Keep frontend-invalid key types distinct from backend refusal of an otherwise legal map when revising the progress wording.

### The compiler design still shows the retired runtime-fragment spelling once

- Found: Syntax Phase 2 Documentation audit. The stored `$in` paragraph in `docs/compiler-design-overview.md` names `~[...]`, while the surrounding AST finalisation contract and final surface design specify the preceding source `$runtime` directive.
- Align the design paragraph with final syntax; retain the separate Alpha support account until cutover.

### Template handoff validation repeats the slot-application boundary walk

- Found: Syntax Phase 3 Redundancy audit by source trace; no cost measurement. `src/compiler_frontend/ast/module_ast/finalization/normalize_ast.rs` validates slot-application handoffs and then the general runtime handoffs. `src/compiler_frontend/ast/templates/tir/handoff_materialization.rs` rechecks the exact runtime view and root in both walks.
- Check whether the runtime handoff can reuse the validated slot facts without weakening either boundary. Keep this out of operand lowering.

### AST handoff comment assigns output policy ownership to HIR

- Found: Syntax Phase 3 Comments audit by source trace. The comment in `src/compiler_frontend/ast/module_ast/finalization/normalize_ast.rs` above runtime output preparation calls the policy HIR-owned even though AST/TIR prepares the typed output and HIR consumes it.

### JavaScript text may allocate cells on a final named handoff

- Found in the V4.1 r5 storage audit. Each named form below makes four text cells over three iterations. Inline the template or put it directly in the `if` branches and the builder needs no cells. The existing optional-transfer facts do not prove either named handoff, so lowering keeps the conservative storage class to preserve sharing.

```moth
id {value String -> String:
    return value
}
named_call {n I32 -> String:
    out ~= ""
    loop 0 to n:
        new_text = [:x[out]]
        ~out = id(new_text)
    ;
    return out
}
named_branch {n I32, flag Bool -> String:
    out ~= ""
    loop 0 to n:
        new_text = [:x[out]]
        ~out = if flag then new_text else new_text
    ;
    return out
}
~[:[named_call(3)]|[named_branch(3, true)]]
```

Replace the two loop bodies with `~out = id([:x[out]])` and `~out = if flag then [:x[out]] else [:x[out]]`, respectively.

### A call may conservatively keep a map key live across its last use

- A mutable call must preserve a retained map key if the caller or callee may still look it up. The checker does not yet distinguish the order of key observations and writes inside a callee. It therefore rejects `edit(~owned, seed)` below even though `contains` runs before the mutation and the caller never uses the table again. Ordered key-observation summaries could distinguish this from the unsafe reversed order.

```moth
Graph = |text String, table [String = I32]|
edit {graph ~Graph, seed String -> Bool:
    found = graph.table.contains(seed)
    ~graph.text.push('!')
    return found
}
run {seed String -> String:
    key = [..seed]
    graph = Graph(key, [key = 1])
    owned ~= copy graph
    found = edit(~owned, seed)
    return [:[found]/[owned.text]]
}
~[:[run("Hi")]]
```

The checker also assumes a callee may read keys whenever it receives the map. It rejects each call below even though `count` reads only the entry count and `ignore` reads nothing. A helper that only clears the map has the same gap. A per-parameter key-observation summary could rule out those reads without requiring ordering information for these helpers.

```moth
Graph = |text String, table [String = I32]|
count {table [String = I32] -> I32:
    return table.length
}
ignore {table [String = I32]:
}
run {seed String -> I32:
    key = [..seed]
    graph = Graph(key, [key = 1])
    owned ~= copy graph
    ~owned.text.push('!')
    ignore(owned.table)
    return count(owned.table)
}
~[:[run("Hi")]]
```

Remove either call to reproduce the rejection with the other one alone. If you remove `count`, return `0` instead.

### Disjoint edits check unrelated locals when an allocation edge exists

In `transfer/access/conflicts.rs`, `matches_plain_origin` accepts every live plain local with nonempty value roots once the state has any allocation edge. Final borrow validation still runs the full overlap test for each candidate. This is conservative but can make a run of disjoint edits quadratic.

For example, repeat each numbered line below for `0` through `255`, keeping the five groups in order. Include every `readN` in the returned template so the tables stay live through the edits.

```moth
run {seed String -> String:
    key0 = [..seed]
    tab0 = [key0 = 0]
    edit0 ~= [..seed]
    ~edit0.push('!')
    read0 = tab0.contains(seed)
    return [:[read0]]
}
~[:[run("Hi")]]
```

On Darwin arm64 with a debug compiler, 256 text keys produced 66,817 overlap calls and 413 ms in final borrow validation. The scalar-key control produced 769 calls and 64 ms. Non-text edges already trigger the same fallback on `f6fc85d51`: 64 `tabN [[I32]] = [keyN]` bindings, with `keyN [I32] = [seed]`, independent `[I32]` pushes and later `tabN.length()` reads produced 4,161 overlap calls, versus 65 with flat `[I32]` bindings holding scalar keys. Investigate indexing alias candidates by reachable allocation and retaining the existing fallback where provenance is incomplete.

### A local constant accepts a mutable runtime dependency

On `f6fc85d51`, the compiler accepts this local `#` declaration and renders `old?`. The initialiser depends on a runtime binding, so the compiler should reject it rather than fold the binding's old initialiser.

```moth
run {-> String:
    text ~= [:old]
    ~text = "new"
    captured #String = [text:?]
    return captured
}
~[:[run()]]
```

### Const freeze comment conflates access and result type validation

- Found: Syntax Phase 0 Comments audit at `c62a51bbd` (AUD-0091). `freeze_live_values` in `src/compiler_frontend/ast/const_values/const_execution/values.rs` checks live access before staging, but validates ordered result types during staging, before publication.
- Verify: `shared_result_validator_refuses_invalid_live_and_staged_slots_without_publishing` exercises the valid-access, mistyped-result path. Correct the comment in a separate const-execution change; no behavior failure was found.

### Scaffold prompts treat end of input as an answer

- Found: read-only CLI scaffold review on `4c29a006`. Confirmed by source trace; no process-level test was run.
- Where: `TerminalPrompt::ask` and `confirm` in `crates/moth-cli/src/scaffold/prompt.rs`, and the existing-directory menu in `scaffold/target.rs`.
- Observed: both prompt methods discard the byte count returned by `read_line`. End of input looks like an empty line, so the menu can keep prompting and other questions can accept defaults without an answer. The test double errors when its input runs out, masking the difference.
- Verify: check that the real CLI exits promptly when input closes at the menu, and distinguishes end of input from pressing Enter where a default is offered. Separately, consider reporting an invalid yes/no answer rather than silently treating a typo as No.

### “Create a new child folder” can reuse an existing empty folder

- Found: read-only CLI scaffold review on `4c29a006`. Confirmed by source trace.
- Where: the existing-directory menu in `crates/moth-cli/src/scaffold/target.rs`.
- Observed: after validating the folder name, the menu returns the joined child path. An existing empty child does not trigger the non-empty directory warning, so it is reused without confirmation despite the menu promising a new folder.
- Verify: exercise the child-folder option with an existing empty child. Require an explicit reuse choice or reject the existing name.

### Scaffold summaries do not explain why `.gitignore` was skipped

- Found: read-only CLI scaffold review on `4c29a006`. Confirmed by source trace.
- Where: `crates/moth-cli/src/scaffold/files.rs` and the summary in `scaffold/mod.rs`.
- Observed: declining creation, declining an append, and already having the default rules all print `Skipped: .gitignore`. A user cannot tell whether generated output is already ignored or still needs rules.
- Verify: use real scaffold outcomes to test that the summary distinguishes rules already present from rules the user declined to add.

### Duplicate-declaration label wording resolves the primary site per label

- Found: frontend preparation merge QA pass, 2026-12. Read from source; not measured.
- Where: `resolved_labels` in `src/compiler_frontend/compiler_messages/render/subject.rs`.
- Observed: the same-source ordering check for a `PreviousDeclaration` label calls `context.site_position(primary_site)` once per comparable label, rebuilding that site's display path and line geometry, while terminal and dev-server rendering already resolve the primary site before formatting labels.
- Investigate: pass the resolved primary position into label rendering so the wording check does not repeat that work. Measure only if a duplicate-declaration report with many comparable labels becomes common.

### An imported generic body loses its private free const helper

A provider with a private `read_value #|box Box| -> I32` and an exported ordinary generic function calling `read_value(Box(6))` checks locally. Instantiating the generic from a consumer reports `MOTH-RULE-0034` for `read_value`. Reproduced with the pre-Phase 5 compiler. Trace the provider's private free callable binding through generic-body materialisation.

### Required const calls in struct field defaults

A declaration `one #|| -> I32: return 1 ;` succeeds on its own. The field declaration `Box = |n I32 = one()|` reports `MOTH-RULE-0030` at `one()` on the pre-Phase 5 compiler. Compare the timing of struct field default folding with the function parameter default path. The canonical struct contract requires field defaults to evaluate at compile time.

### A const body cannot name a constant-dependent alias or a choice declared later

- Found: reconciliation of the parked Phase 5 notes. Reproduced at `c148b60e4` with `moth check --terse`.
- Observed: with `capacity #I32 = 2`, a const `calculate` whose body declares `xs Items = {1, 2}`, then `result #I32 = calculate()` and finally `Items as {capacity I32}`, the body line reports `MOTH-RULE-0035` "Unknown type name 'Items'". Declaring the alias first renders `2`, and a later `Items as {I32}` checks cleanly because constant-free aliases publish before const bodies run. `Holder::Full(2)` in a const body called by an earlier constant reports `MOTH-RULE-0029` "Unknown variant" when the choice `Holder` is declared later and checks cleanly when it comes first.
- Masked by a signature: when the body also calls a const receiver method whose parameter is typed `items Items`, the same `xs Items` line checks cleanly. Spelling that parameter `{2 I32}` restores `MOTH-RULE-0035` at the line, so acceptance currently depends on whether a prepared signature names the alias.
- Where: a const body's alias use adds no Stage 3 edge (the `SourceTypeAlias` arm in `src/compiler_frontend/headers/constant_dependencies.rs`).
- Open question: `declarations-dependencies-and-ordering.mtf` says function-body references create no ordering edges, while `constant-folding.mtf` gives same-file constants source order. Whether these forward uses are legal is undecided. Post-syntax preparation Task 1 classifies body-related prerequisites but does not settle source legality.

### A const body constructs a later struct against a stale field shell

- Found: reconciliation of the parked Phase 5 notes. Reproduced at `c148b60e4`.
- Observed: `capacity_a #I32 = calculate()`, then `calculate #|| -> I32:` with `cell = Cell({1, 2, 3})` and `return cell.items.length()`, then `k #I32 = 2` and `Cell = |items {k I32}|`. `moth check` is clean and the built page renders `3`, exceeding the fixed capacity. With `k` and `Cell` declared first, the constructor argument reports `MOTH-TYPE-0001`, expecting `{2 I32}`.
- Investigate: the early constructor reads the struct shell before its exact field contract exists. Post-syntax preparation Task 3 requires early and late construction to receive the same exact contract. Add this late-declaration control there.

### A body-local constant calling a const function in a const body is a compiler bug

- Found: reconciliation of the parked Phase 5 notes. Reproduced at `c148b60e4`.
- Observed: with `one #|| -> I32: return 1 ;` declared first, `calculate #|| -> I32:` containing `n #I32 = one()` and `return n`, reached from `result #I32 = calculate()`, fails with `MOTH-INFRA-0001` "Unfolded operation reached constant ingestion" (stage: constant evaluation). The same local in an ordinary function builds.
- Investigate: trace how a body-local `#` initializer with a required const call reaches constant ingestion in `src/compiler_frontend/ast/const_values/store.rs`. It must fold or report a source diagnostic, not an infrastructure failure.

### Folded map literals fail before publication

- On `8b5243c8b0`, `scores #[String = I32] = ["Priya" = 7]`, the explicitly typed empty `[=]` and `Board = |scores [String = I32] = ["Priya" = 7]|` each report `MOTH-RULE-0053`. Exporting `scores` fails at its provider. `hashmap_const_literal_rejected` currently expects rejection rather than the folded values required by the hash map reference.
- Check ordinary constant folding, storage, publication, import and materialisation together. Keep the separate const-function bans on map construction and operations.

### A body-local map constant fails during constant ingestion

- Found: V4.4 audit r7. The current compiler and the saved `tmp/s14-base-moth` baseline both reproduce it.
- Observed: `moth check` reports `MOTH-INFRA-0001` during constant evaluation: “Unfolded operation reached constant ingestion.”

```moth
read {-> [String = I32]:
    value #[String = I32] = ["a" = 4, "b" = 5]
    return value
}

result [String = I32] = read()
```

- Investigate: publish supported folded map values from body-local initialisers through the constant store. On `2070a3cc4`, the empty `[=]` also reaches this failure in both an ordinary function and a const function. Keep the const-function construction refusal on the source diagnostic path. Report unsupported source at the initialiser rather than as an infrastructure failure.

### A body-local constant initialised by a const call fails during constant ingestion

- Found: V4.4 audit r13. The current compiler and the saved `tmp/s14-base-moth` baseline both reproduce it.
- Observed: `MOTH-INFRA-0001` during constant evaluation: “Unfolded operation reached constant ingestion.” Writing `a [I32]` instead of `a #[I32]` renders `BEGIN1END`.

```moth
make #{-> [I32]: return [4]}
probe #{-> I32:
    a #[I32] = make()
    return a.length()
}
~[:BEGIN[probe()]END]
```

- Investigate: fold the const call at the body-local constant boundary and publish its result through the constant store, as for a literal initialiser.

### One exported constant loses allocation identity through two public routes

- Found: V4.4 audit r13. The current compiler and the saved `tmp/s14-base-moth` baseline both reproduce it.
- Observed: `BEGIN1END`. Expected `BEGIN2END`, because both routes name the same constant. Importing `@facade as two` for the second route gives `BEGIN2END`.

```moth
# facade/provider/@mod.moth
$export
word #String = "a"

# facade/@mod.moth
$export
@provider word
$export @origin
@provider word

# @entry.moth
@facade as one
@facade/origin as two
Duo = |left String, right String|
probe #{value Duo -> I32:
    owned ~= copy value
    writer ~= owned.left
    ~writer.push('x')
    return owned.right.length()
}
pair #= Duo(one.word, two.word)
result #= probe(pair)
~[:BEGIN[result]END]
```

- Investigate: key imported folded allocations by the stable constant identity rather than by the public route that projected them.

### Repeated reads of a wide runtime template take longer during AST emission

- Found: V4.4 audit r10. In an ordinary function `render {seed String -> String: ...}`, bind `line` to a text template containing 220 repetitions of `x[seed]`, then return a text template containing 220 `[line]` reads. Render the result of `render("z")` at entry.
- Observed: six alternating warm `moth check --terse` runs per locked debug build with `detailed_timers`, comparing V4.3b (`90439221b`) with V4.4, increased the median from 185.390 ms to 195.020 ms. AST emission rose from 122.104 ms to 130.373 ms; HIR and borrow convergence were essentially unchanged. The one-wide-read and repeated-narrow-read controls rose by 0.420 ms and 0.270 ms respectively in AST emission.
- Investigate: profile repeated wide-template intake and emission to isolate the extra AST work. A separate A/B build bypassing the runtime binding's storage verdict lookup did not recover the cost.

### Borrow diagnostic names an internal HIR temporary

- Found: runtime template helper escape fix final integration audit, 2026-11. Confirmed by a source probe.
- Where: borrow diagnostics that render a compiler-introduced HIR temporary as a user name.
- Observed: `items #= {[:red], [:blue]}` with `out ~= ""` and `loop items |item|: ~out = item` in a function reports `MOTH-BORROW-0003` "Cannot mutably access `out` while shared alias `__hir_tmp_0` is still needed later".
- Recheck: `98ff16c9b` reports `MOTH-BORROW-0007` at the authored `item` in this source shape. Explicit `copy item` checks cleanly. HIR metadata still names compiler temporaries internally. A current source witness reaching the `0003` renderer with that identity remains needed.
- Investigate: whether the loop over a constant collection should borrow at all here, and render compiler temporaries by their authored source expression rather than their internal name.

### Dev server snapshot containment checks and reads symlink targets by name

- Found: dev-server symlink containment fix review, 2026-11. Confirmed by code trace; requires a concurrent writer inside the output root, so stable trees are contained.
- Where: `capture_served_artifacts` in `src/projects/dev_server/build_loop.rs` canonicalises a symlink target, checks it is inside the output root, then reopens the target by path.
- Observed: if capture pauses after verifying a contained alias, the alias is retargeted to another contained file and its former target is replaced by an out-of-root symlink, the reopen publishes the external bytes under the alias's HTTP key. The directory branch also checks and reopens by name. An unowned hard link to an external file is served in both the old and new code; path containment cannot distinguish it.
- Investigate: anchor traversal at the verified output-root handle and open entries beneath it (openat with no-follow semantics, or a capability-style filesystem crate), then read the same handles. This needs platform-specific APIs or a new dependency, so decide the approach before implementing. Decide separately whether hard links to external files are inside the boundary.

### Repeated work in single-file namespace validation

- Found: Core/Builder package namespace and config filename final review, 2026-11.
- Where: `ModuleNamespaceSet::for_single_file` in `src/build_system/create_project_modules/module_namespace/mod.rs` and `single_file_namespace_inventory` / `eligible_child_directories` in `src/build_system/create_project_modules/source_tree_index.rs`.
- Observed: a selected `@entry.moth` or `@mod.moth` builds a `ProjectModuleGraph` and project namespaces only to validate reserved-root claims, then discards them. The registered-prefix collision probe for an ordinary selected file can list the same parent directories again for each registered source package prefix. No user-visible cost has been measured.
- Investigate only if measurements show a material cost. Bounded single-file mode uses the graph and namespaces to validate reserved-root claims, then discards them. Later synthetic traversal resolves dependencies from inventory keys and filesystem facts, so there are no later project namespaces to reuse. For ordinary files, the prefix probe already shares the root listing. Measure repeated listings below that root before grouping prefixes by shared parents.

### Projected alias write targets keep the holder cell as a conservative identity

- Found: borrow-checker projected-alias corrections, 2026-11. Two parts with different origins: the fresh-holder rejection (`holder ~= Pair(...)`) predates this branch, while the value-backed rejection (`holder ~= same_pair(original)`) is a precision regression this branch accepts in exchange for soundness. The baseline accepted it only because its shared-access scan ignored projected write targets, the same gap that made scalar write-through unsound.
- Where: `mutable_alias_write_targets_from_expression` in `src/compiler_frontend/analysis/borrow_checker/transfer/access.rs`. A projected mutable alias targets the union of the holder's designated cells (the pre-correction identity) and the containing allocation roots observed at binding time. A freshly built allocation has no older root: its identity is encoded as the holder cell or as empty provenance, and that identity cannot be transported precisely through joins, whole-binding alias chains, calls or scope exits.
- Observed: `holder ~= Pair({1}, {0}); writer ~= holder.first; ~holder = Pair({2}, {3}); read = holder.first.length(); return read + writer.length()` is rejected with MOTH-BORROW-0003 even though `writer` observes the old allocation and the read observes the replacement. The value-backed form `holder ~= same_pair(original)` is rejected the same way when the rebound holder is read before the final writer read (`mutable_projected_alias_rebound_holder_while_writer_live_rejected`). Allocation-root-only targets accepted unsafe programs wherever the fresh alternative was lost: a join (`mutable_projected_alias_join_fresh_alternative_rejected`), a whole-binding alias transport (`mutable_projected_alias_join_alias_chain_rejected`), a loop back edge (`mutable_projected_alias_loop_back_edge_rejected`) and a scope exit (`mutable_projected_alias_scope_exit_conflict_rejected`). Those rejection cases are now pinned in debug and release. A projection that is only read after the rebind, with no live mutable alias, still passes (`projected_alias_survives_source_rebinding_accepted`).
- Investigate: represent a freshly built allocation as an explicit transported root, for example a generation carried with the projected referent, so targets can stay allocation-rooted through joins, alias chains, calls and scope exits. Then drop the holder-cell union and restore the accepted F1 shape.

### Imported const template helper defaults lack a donor `$in` label

- Resolution: deferred to the [syntax migration bug closure gate](./roadmap/plans/moth-new-syntax-implementation-plan.md#known-bug-report-closure). Preserve the donor directive's diagnostic provenance. Keep open until verified on the migrated compiler.
- Found: runtime template helper escape fix verification, 2026-11. Confirmed by a two-module probe and pre-dates this branch.
- Where: `fold_signature_default` in `src/compiler_frontend/ast/statements/functions.rs` validates the rebuilt default template, and `PublicConstTemplate` in `src/compiler_frontend/folded_value.rs` carries no donor `$in` site. The primary diagnostic correctly points at the importing reference because the stored const insert is legal in its donor, but there is no related label at the authored directive.
- Observed: `helpers/utils.moth` declares `insert #= [$in style: [: red]]`, `helpers/@mod.moth` exports `@utils insert` and `@entry.moth` uses `@helpers insert` as `render |value String = insert| -> String`. The compiler reports one MOTH-SYNTAX-0022 on the `insert` reference in the default at `@entry.moth:3:24`. It does not point to the authored `$in` at `helpers/utils.moth:2:5`.
- Investigate: carry diagnostic provenance for the donor `$in` site on public const templates, separate from semantic equality and fingerprints. Attach it as a related label and keep the primary at the invalid use site. The fallback to the use-site span is correct when no authored site is available.

### JavaScript function symbol construction repeatedly searches identity maps

- Found: 2026-12 audit sweep (AUD-0029 lead). The repeated scans are confirmed, and their cost is unmeasured.
- Where: `build_function_symbols` in `src/backends/js/symbols.rs`.
- Observed: for each emitted function the emitter can scan the public, module-private and generated identity maps. The build boundary supplies stable names for all generated sidecars on supported production paths.
- Investigate: measure symbol construction on a large module before deciding whether to reuse an existing reverse lookup. Preserve stable generated names across module boundaries and the order of fallback name allocation.

### JS structured lowering omits plain `Relational` patterns

- Found: 2026-12 audit sweep (AUD-0029 lead). Confirmed by source trace with unmeasured performance cost.
- Where: the structured-lowering pattern allow-list in `src/backends/js/js_function.rs`.
- Observed: ordinary relational patterns take the dispatcher. Both paths use the same condition lowerer, and the ordinary `match_relational_int` integration case passes.
- Investigate: measure comparable acyclic numeric matches before changing dispatch strategy. Preserve comparison types, guard ordering and fallthrough.

### Cold generic span checks can run before their source owner is available

- Found: follow-up to AUD-0049 during the installed-donor span fix. Confirmed by source trace.
- Where: `generate_hir_with_owner` in `src/compiler_frontend/pipeline.rs` and `ConstraintUniverse::verify` in `src/compiler_frontend/hir/constraint_verification.rs`. The declaring handle can be uninstalled during a cold cross-package build. Stage 0 also assembles final extended-span tables after base semantic compilation.
- Observed by trace: both callers reduce an uninstalled declaring handle to an absent context, then use the requester's source database. The requester's compact IDs cannot identify the donor's source. A live database can also own a source slot before its extended rows are available.
- Investigate: supply the exact declaring source resolver and its extended span tables when HIR and constraint checks consume them. Add a cold cross-package control with donor-authored extended spans. The loaded-donor regression proves the resolver honours an owner once supplied.

### Type display snapshots can render a raw `TypeId(N)`

- Found: 2026-12 audit sweep (AUD-0045 and AUD-0047 leads). A remediation source trace in 2026-12 found no production witness.
- Where: `TypeDisplaySnapshotBuilder::display_top_level` in `compiler_messages/diagnostic_types/type_display_snapshot_builder.rs` records an `UnresolvedTypeId` display record when a capture has no environment or the environment lacks the ID. Capture still rewrites the draft to a valid `TypeDisplayId`, and `display_for_render` in `type_display_snapshot.rs` prints the retained number as `TypeId(N)`.
- Observed: data-layout `Snapshot algorithm` says renderers never fall back to printing an internal numeric ID. Unit tests pin the fallback spelling: `captured_unresolved_type_ids_preserve_their_raw_spelling`, `diagnosed_owner_without_a_type_environment_keeps_unresolved_type_ids`, the snapshot-builder unresolved-root test and the `frontend_pipeline_tests` deferred catch check that compacts a `MOTH-RULE-0051` draft without an environment.
- Trace: production code reaches `prepare_draft` only through the `PreparedDiagnosticBatch` capture APIs and `PreparedFailure::capture_diagnosed`. The traced environment-free production captures hold config, discovery, route, path, capacity, Never-proof cycle and recursive-instantiation drafts. None of those drafts sets a type fact, pending type slot, typed label or substitution. Capture uses each typed draft's owning module or sidecar environment, which seeds builtins and resolves inherited IDs. Integration guards in `compilation_tests` and `package_materialisation_tests` assert no `TypeId(` in published warnings and generated-body failures.
- Next: decide whether to reject an unresolved typed capture or amend the contract to allow the fallback spelling. Any change to the fallback updates the pinned tests. A rejection without a guard proof belongs in the infrastructure lane.

### Diagnostic bag capture can accept an unchecked path table

- Found: 2026-12 audit sweep (AUD-0045 leads). Remediation in 2026-12 moved the three remaining production callers that supplied a path table to `capture_from_bag` onto checked capture.
- Where: the `path_table` parameter of `PreparedDiagnosticBatch::capture_from_bag` in `compiler_messages/prepared_batch.rs`.
- Observed: route publication, package-cycle and module-cycle reporting now capture through `PreparedFailure::capture_diagnosed`, so a pairing failure stays in the infrastructure lane. No production caller supplies a path table to `capture_from_bag`. Seventeen test call sites and one forwarding test helper still do, and the parameter isn't test-gated.
- Investigate: migrate those tests to `capture_with_required_paths` and remove the parameter.

### Some diagnostic family facts have no production reader

- Found: 2026-12 audit sweep (AUD-0047 lead).
- Where: `UnknownNamespaceMember.namespace_kind`/`member_role`, `NestedDependencyTraversal.record_name` and `InvalidDependencyClause.clause_kind`; renderers discard them with `let _ =` in `render/declarations.rs:742` and `render/import_config.rs:1116`, `:1185`.
- Investigate: whether retaining facts only for test assertions is intended family policy.

### Dependency path validation edge cases

- Found: 2026-12 audit sweep (AUD-0051 and AUD-0052 leads, plus a verifier lead). Unverified.
- Where: `resolve_provider_prefix_to_canonical_path` in `src/build_system/create_project_modules/discovery_provider_imports.rs:228-288`; `validate_dependency_case_sensitivity` in `src/compiler_frontend/paths/dependency_resolution.rs:111-184`; source-kind derivation in `src/compiler_frontend/paths/path_resolution.rs:287-303`; `CompileTimePathBase::EntryRoot` in `path_resolution.rs::resolve_path_base` and `discovery_provider_imports.rs`.
- Observed: provider prefixes call only `validate_dependency_boundary`, though the doc claims normal case rules apply. Exact component comparison would likely report a same-depth symlink alias as `CaseMismatch`. A `.moth` candidate symlinked to a non-source file would yield an `InfrastructureFailure` for user-authored layout. `EntryRoot` carries the entry root in one producer and a module root in the other, and the label feeds escape-reason selection.
- Investigate: wrong-case provider prefixes on a case-insensitive filesystem, a symlinked helper and a symlink to a non-source file in test projects, then check the failure-lane contract.

### Completed interfaces rely on producer ordering

- Found: AUD-0056 follow-up, 2026-12. No current incorrect lookup reproduced.
- Where: declaration lookup in `src/compiler_frontend/public_interface/model.rs` uses stable origin order. Closure sorts the completed interface, and the direct `@project` producer sorts its same-module constant origins by name. Publication checks duplicates and explicitly checks ordering for call descriptors.
- Investigate: if another completed producer is introduced, consider checking the stable order at publication without restricting the transient closure input. The external-package helper re-export probe passed through SDK compilation and rendered its aliased value.

### HIR match capture provenance and catch merge inputs

- Found: 2026-12 audit sweep (AUD-0057 leads). The effect on authored diagnostics or merge inputs remains unverified.
- Where: `hir/hir_statement/match_captures.rs` and the catch-success merge in `hir/hir_expression/fallible/catch.rs`.
- Observed: match capture locals retain their names and declaration spans but skip `map_local_source`, `bind_local_origin` and `map_ast_to_hir`. Catch success feeds merge temps directly. `ThenValue` materializes Place-kind results before its merge.
- Investigate: measure the capture metadata difference through an ordinary choice or option diagnostic, and find a fallible protected expression that produces a Place-kind success result. Keep the loop-pruning performance finding AUD-0058-F03 separate.

### Stale comments found outside audited Comments areas

- Found: 2026-12 audit sweep (leads from several Redundancy and Style runs and their verifiers). Each was observed against current code unless marked.
- Where and observed:
  - `src/backends/wasm/hir_to_lir/function.rs:248-249` justifies scanning for blocks by non-compacted ids (unverified).
  - `src/build_system/build.rs:1529-1551` gives `PackageAssembly` an `allow(dead_code)` reason that `src/builder/host_requirements.rs` contradicts.
  - `crates/lappet/src/runtime/resource.rs:169-174` calls a `ResourceTable::get` borrow conflict unreachable; a crate-private host function calling `get` inside `with_access` reaches it and is misreported as `NotLive` (low value).
- Investigate: fix in a Comments task for the owning area, or in the change that next touches each file.

### Raw template whitespace selects decorators only during const folding

- Reproduction: define `box #= [$before "<b>", $after "</b>":[$slot]]` and `card #= [:[$supplied flag:[if true: ]][$slot]]`. Fold `[box:[card:[$in flag:]]]` as a const. Then return `[box:[card:[$in flag:][if show:extra]]]` from a runtime function with a `Bool` parameter and pass `false`.
- Observed: const folding renders `"<b> </b>"`. Runtime rendering produces `""`. The optional `extra` text only forces the runtime path.
- Where: the const fold in `tir/fold/reducer.rs` treats raw body whitespace as emission. The runtime handoff in `tir/handoff_materialization.rs` forwards the whitespace bytes. HIR in `hir/hir_expression/templates/render_append.rs` excludes whitespace-only text from output selection and skips the output-conditioned wrapper.
- Nested variant: publish `nested #= [:[box:[if true: ]][$slot]]` from another module. With a runtime sibling `[if show:extra]` and `show = false`, rendering a local copy produces `""`, but rendering the import produces `"<b> </b>"`. Const publication flattens the nested decorator with its already-selected body. The nested runtime mismatch reproduces unchanged on base `d546a67e2`.
- Next: agree on one rule for both lanes, then verify both direct and nested decorators across imports.

### A Markdown inline code span splits across an empty printed slot

- Reproduction in `@entry.moth`: define ``card #= [$md:Use `a[$slot label]b` here.]`` and `fill #= [$in label:]`, then render `~[:out=[card:[fill]]]`.
- Observed before and during V4.4: the formatter splits and escapes parts of the surrounding Markdown where a selected empty insert occurs. The expected inline span is `<code>ab</code>` inside one paragraph. The Markdown formatter should preserve the enclosing run across the empty splice without changing slot selection or ownership.

### A generic call with a deferred argument can abandon its request inside a wrapper

- Confirmed on V4.2 baseline `db667b80b`. Define `card #= [:<p>[$slot]</p>]`, `ch {n I64 -> Char: return 'a' }`, `keep type T {x T -> T: return x }` and `take {n I64:}`. In a function, write `n = 3`, `out = [card:[:[keep(ch(n))]]]` and `take(n)`. AST construction reports `MOTH-INFRA-0001`: the generic request ticket was abandoned after publication.

### A deferred catch can diagnose its producers in different orders

- Confirmed on V4.2 baseline `db667b80b`. Define `Failure = | detail I32 |`, `Other = | other I32 |`, `load {n I32 -> I32, Failure!: return! Failure(n) }` and `other {n I32 -> I32, Other!: return! Other(n) }`. With a local `n = 3` and `wide #I32 = 7`, `load(n) + other(wide) catch |err| then err.other` reports `MOTH-RULE-0048`. Reversing the operands reports `MOTH-RULE-0051` for incompatible error producers.
- Check the protected producers for incompatibility before using the first producer to type the deferred handler.

### Deferred catch fallbacks can lose their receiving type

- Confirmed on V4.2 baseline `db667b80b` without receiverless template syntax. Define `Failure = | detail I32 |`, `load {arg I32 -> I64, Failure!: return! Failure(arg) }` and `need {n I32:}`. With `n = 3` and a later `need(n)`, `out = [load(n)] catch then []` reports `MOTH-TYPE-0002`. Using `catch |err| then [cast err.detail]` instead reports `MOTH-RULE-0083`. Both pass with an `I32` parameter in place of the local.
- Carry the protected result's collection type to the fallback when it becomes available, without relying on a later use of the recovered value.

### Deferred ordinary collections hide typed catch producers

- Confirmed on V4.2 baseline `db667b80b`. Define `Failure = | detail I32 |` and `load {n I32 -> I32, Failure!: return! Failure(n) }`. Inside a function, follow `n = 3` with `values = [load(n), n] catch |err| then [err.detail]`. `MOTH-RULE-0048` reports that built-in `Error` has no `detail` field.
- Include deferred collection entries in the protected expression's typed-producer walk.

### Mixed numeric literals in a nested collection can depend on order

- Confirmed on V4.2 baseline `db667b80b`. In a function, `out = [:[[3, 2.5]]]` reports `MOTH-TYPE-0001` for the collection element. Reversing the elements to `out = [:[[2.5, 3]]]` clears the nested element mismatch, but the baseline then rejects the ordered value in the outer text template with `MOTH-SYNTAX-0022`. The V4.3a compiler accepts this reversed order.
- Check literal-family joining before the nested collection chooses its element type.

### Bare propagation after a template reports different codes when operands defer

- Confirmed on V4.2 baseline `db667b80b`. Define `Failure = | detail I32 |` and `load {n I32 -> I32, Failure!: return! Failure(n) }`. With an `I32` parameter `n`, `out = [:[load(n)]]!` reports `MOTH-RULE-0051` at the inner unhandled call. With a local unannotated `n = 3` instead, the same suffix reports `MOTH-SYNTAX-0002` at `!`.
- The bare suffix is rejected either way. Check whether a single authored operand-boundary diagnostic can retain the inner error when appropriate without depending on numeric completion.

### Deferred numeric template contributions do not reach an enclosing `catch`

- Reproduction: inside a const function, write `source = [1, 2]`, then `values [I32] = [:[source.get(9)][2]] catch: return 7;`, and otherwise return `values.length()`. Call the function at compile time.
- Observed: `catch` reports `invalid_fallible_handling.catch_on_non_fallible`. The ordinary bracket `[source.get(9), 2]` recovers and returns `7`. Annotating `source [I32]` also lets the colon body recover.
- Where: the unannotated local makes `NumericTemplateIntake` retain the contribution until numeric body-root completion. The enclosing catch is built before that phase and sees no typed failure. Replay currently validates typed failures at the retained contribution, before the enclosing catch can consume them.
