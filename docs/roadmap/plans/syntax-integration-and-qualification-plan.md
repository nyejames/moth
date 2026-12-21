# Finish the syntax and const migration

| Status | Current slice | Blockers | Next action |
| --- | --- | --- | --- |
| Active | 2B. Default scope | None | Reconcile ordinary slot default diagnostic with `ordinary_text_defaults_check_guard_only_payloads_before_folding` |

This is the last integration checkpoint before merging `moth-new-syntax` into
`main`. Finish the supported grammar, Custom Types, MON, typed templates,
declaration preparation and required const execution together. The integration suite
passed despite the failures below. Each correction needs a failing witness on the
old implementation and a passing control that rules out a blanket fix.

The existing source grammar, typed expression store, declaration scheduler,
portable patterns and interpreter are prerequisites already in place. Keep the
current Alpha spellings. New constraint syntax, structured comments, expanded
slot loops, closure execution, Channels, editor activation, physical memory
planning and general Wasm collection support stay outside this checkpoint.

## 0. Establish the baseline

- [ ] Read [AGENTS.md](../../../AGENTS.md), the routed language and memory
  references, compiler and build contracts, testing and validation guidance.
  Check [current support](../../docs/progress/@entry.moth), the
  [bug queue](../../bug-reports.md), existing findings and parallel changes.
  Record the actual revision, merge base, worktree state, compiler features,
  pinned Rust and Node versions and worker limits in local notes. Work on the
  syntax branch. Keep generated probes in `./tmp`.
- [ ] Build the current CLI with `cargo build --locked -p moth-cli --bin moth`.
  Run `target/debug/moth tests --list` and `target/debug/moth tests --audit`
  from this checkout. Save the inventory locally before changing expectations.
  Compare manifest IDs and expanded backend, profile, mode, contract, role and
  assertion strength. The cutover had 3,827 IDs and 4,460 outcomes. The review
  counted 3,842 and 4,475 with no lost backend or changed mode. Explain every
  later removal, weaker assertion or transfer of coverage. For historical
  witness IDs and measurements use
  `git show 73e4af1dc:docs/roadmap/evidence/syntax-corpus.md`. Its preparation
  handoff predates the later fixes. Use the live tests for current behaviour.
- [ ] Replay each example below with `moth check <project> --terse` and the
  relevant build or runtime path. Confirm exact source sites, outputs and
  owner before editing. Where a fix has already landed, verify its regression
  and record the superseding change. Use the reproductions here and in the tracked
  bug queue. No external handover files are required.

Use one commit per coherent correction with its regression. Prefer extending
the existing primary case or harness. Run the narrowest relevant tests first,
then `just validate` at integration boundaries. Mark the roadmap bullet active
at startup. Keep the status row current.
Review each slice before taking the next. Remove resolved queue entries in
the fixing commit. Record independent discoveries separately.

Unless otherwise stated, compiler paths start at `src/compiler_frontend/`.

## 1. Preserve project dependencies through compile-time execution

### 1A. Fixed settings

In `@config.moth` use the following declarations. Install the same exact
build under each library with different exported markers.

```moth
@renderer::2027.2

$config
flag #Bool = true

libraries #= if flag then ["packages"] else ["vendor"]
project #= (name = "app", package_libraries = libraries)
```

- [ ] Demonstrate that changing only `--input flag=true` to `--input flag=false`
  can select different markers. Both must diagnose the forbidden dependency
  before package selection. Repeat for `name`, fixed compiler budgets and the
  error limits listed in [project configuration](../../docs/project-structure/project-config.mtf).
  Keep direct and aliased input controls, fixed constant choices and a legal
  configurable sibling in the same record.
- [ ] Trace the condition through `ast/const_values/const_execution/execute.rs`
  (`execute_if`, match and guard selection), `execute_const_value_block` in
  `mod.rs`, freeze, result publication and `single_source_compilation/config.rs`
  in the frontend. Preserve selector and payload dependencies through
  nested branches, calls, projections and multiple results where admitted.
  Check equal branch results
  and a branch with an unselected failing expression. Never execute skipped
  work to recover dependencies or taint every field of the record.
- [ ] Keep field policy in `src/build_system/project_config/validation.rs`.
  Extend its validation tests and
  `src/build_system/tests/create_project_modules_config_tests.rs`
  (`package_libraries_reject_wrong_elements_and_indirect_config_inputs`).
  Require the owning config diagnostic, field and input evidence. Verify
  check/build agreement and that a failed rebuild preserves the last good output.

### 1B. Private dependency project facts

- [ ] In an installed `renderer::2027.2` package, put `@project name` and
  `value #{ -> String: return name }` in `helper.moth`. In `@package.moth`
  import `@helper value` and put `$export` above
  `rendered #{ -> String: return value() }`. Import `@renderer rendered` in
  the app and emit `[:DONOR=[rendered()]]`. The broken build emits
  `DONOR=renderer`. The ordinary function control reports `MOTH-RULE-0086`.
- [ ] Follow `public_interface/direct_projection.rs` from parameter defaults
  through the compiler's existing declaration, captured dependency and
  implementation summaries. Trace the external facade checks in
  `src/build_system/build.rs`. A const or generic body may have no runtime
  reachability edge. Preserve direct and transitive project dependencies in
  the published facts needed for validation. Keep stable origins through
  aliases, re-exports, methods, generated instances and fingerprinting.
  Do not add runtime symbols, instantiate every generic, scan source in Stage 0
  or publish a failed module.
- [ ] Extend `src/build_system/tests/build_assembly_tests.rs` and the package
  materialisation harness. Cover an unused export, direct and indirect reads,
  a generic, an imported const helper, a re-export and the ordinary control.
  A private unreferenced helper and an independent exported callable stay legal.
  Verify the public boundary and related donor sites, including after an edit.

**Exit.** Neither input selection nor a missing runtime body bypasses package
policy. Both failure paths give source diagnostics. Unaffected publications
and unrelated configuration fields keep their identities.

## 2. Repair template preparation and folding

Read [slot routing](../../docs/templates/template-slots.mtf),
[template control flow](../../docs/templates/template-control-flow.mtf) and
[constant templates](../../docs/constants/const-templates.mtf). Paths below
are relative to `src/compiler_frontend/ast/`.

### 2A. Ordered intermediate output

```moth
cells #String = [loop from [String] |s|:<[s]>]
[cells, loop 0 to 2 |i|:[:x[i]]]
```

- [ ] Reproduce `MOTH-INFRA-0001` with "ordered membership crossed execution lanes".
  Both this application and `[cells:[loop 0 to 2 |i|:[:x[i]]]]` must emit
  `<x0><x1>`. Keep the wrapper around the completed aggregate once. This is
  an ordinary loop sharing a wrapper head. It grants no new slot-loop grammar.
- [ ] Trace `templates/tir/slot_composition/helpers.rs` where `AggregateOutput`
  is recorded in the loop head separately from ordered captures. Reconcile
  `fold_prepared_template` and `fold_child_view` in `templates/tir/fold/reducer.rs`
  with the actual intermediate shape used by `templates/tir/fold/control_flow.rs`.
  Use one budget decision. Preserve existing live executor accounting,
  nested budget restoration, source order, identity checks and exact limits.
  Never swallow the internal error or allocate an unmetered result.
- [ ] Cover root and nested applications, local and imported wrappers, constant
  and runtime bounds, zero trips, selected empty output, repeated captures,
  fixed capacity and exact versus exceeded limits. Check HTML and folded
  HTML-Wasm output and keep the separate runtime target refusal.

### 2B. Default scope

```moth
render {
    outside I32 -> [I32]
:
    return [[:[1][from = [outside]]]:]
}
```

- [ ] This currently reaches "Constant reference has no folded binding".
  Inspect `ScopeContext::directive_operand_scope` in `module_ast/scope_context.rs`
  and the constant lookup in `const_values/store.rs`. Exclude unavailable
  runtime parameters and locals at the owning scope or semantic check before
  folding. Keep legitimate declaration calls, local constants and ordinary
  style directive operands working. Preserve the store invariant.
- [ ] Assert a source diagnostic at the unavailable reference for mutable and
  immutable locals and parameters, including a supplied fill, an unused
  declaration and zero trips. Keep `[3]`, a local `#I32` and an eligible
  const call as controls. Compare text and ordered receivers. Remove the
  corresponding ordinary-slot-default queue entry.

### 2C. Completed const applications

```moth
cells #String = [:X[from]]

render #{
    text String -> String
:
    return [cells:[text]]
}

[:[render("hi")]]
```

- [ ] The application currently gives `MOTH-RULE-0053`. Adding `, if true`
  to the head or replacing the parameter with a literal succeeds. Require
  `Xhi` for both head shapes. Compare `allow_runtime_plans` at the two
  receiver paths in `templates/create_template_node.rs`. Share the rule
  before creating a runtime plan. Verify the composed view, bindings and
  classification in `templates/tir/preparation.rs` and
  `const_values/const_execution/execute.rs::fold_template_with_bindings`.
  Keep the single live TIR fold. Preserve the refusal of open helpers as values.
- [ ] Exercise default, positional and named `in` contributions, an ordered
  result, slot loops, local/imported and re-exported wrappers, two calls with
  different arguments, skipped calls and a runtime-only argument. Strengthen
  `const_function_package_html_css_workload_success` with the original nested
  application inside the const helper. Keep its exact marker order, repeated
  styles, two receiver results, stepped indices and tracked asset assertions.
  Check that ordinary free and receiver calls remain HIR calls. Retire the
  wrapper queue entry only after the original named case passes.

**Exit.** All three witnesses and adjacent negative controls pass through the
normal preparation and execution owners. A bad source never becomes a compiler
bug. Ordinary runtime work stays available where supported.

## 3. Keep caller validation independent of inferred divergence

```moth
load {-> I32: assert(false, "pending")}

n = load()
items ~= [1]
view = items
~items.push(n)
io.line([:[view.length()]])
```

- [ ] Reproduce acceptance with the placeholder and `MOTH-BORROW-0007` at the
  push with `return 1`. Both ordinary calls require the check. The conflict
  is statically missed even though the placeholder cannot execute the push.
  See [return contracts](../../docs/functions/returns-and-multiple-values.mtf)
  and [borrow validation](../../developer-docs/memory-management/borrow-validation/borrow-validation.mtf).
- [ ] Under `src/compiler_frontend/analysis/borrow_checker/`, follow typed
  and sparse lane capture through `transfer/access/call.rs`, immediate
  publication, the `stats.diverges` early return in `transfer.rs` and invoke
  successors in `engine.rs`. Separate unsolved summaries, proven absence of
  a returning execution, unknown result provenance and declared Never.
  Preserve the summary fixed point. Validate ordinary HIR continuations
  conservatively without inventing a fresh result, marking a real completion
  reachable in the summary or dropping an argument, write or error check.
- [ ] Cover local and imported calls, generated callers, recursion, an endless
  loop, fallible `!` and catch paths. Include a result that might alias an
  argument. Require the correct push site and a passing last-use neighbour.
  Keep a valid explicit `-> !` terminal and prove no fallthrough was added.
  Retain the existing non-returning recursive summary test. Exercise both
  development and release and the forwarded observer before/after-write
  controls in the [activation baseline](../evidence/syntax-activation-baseline.md).
- [ ] Run focused borrow, return-alias, generated convergence and public
  summary tests. Compare cold and reused results and run `just boracle`.
  Resolve any disagreement with the executable reference before closeout.
  This does not activate paused research or the wider checker redesign.

## 4. Finish Custom Type and control-flow parity

- [ ] **Direct common fields.** `Holder = (n I32: Plain)` followed by
  `answer #I32 = Holder::Plain(2).n` reports `MOTH-RULE-0053`. Naming the
  intermediate value first works. Trace the projection gate and recursion in
  `ast/field_access/field_member.rs` against
  `ast/expressions/custom_type_constructor.rs` and `ast/const_values/store.rs`.
  Reuse common-field resolution for both constructor shapes. Preserve complete
  constructor evaluation, declaration identity, provenance and payload privacy.
  Assert 2 for direct, named, nested, default and imported uses. Reject a
  payload-only dot read and keep a failing sibling checked. Compare runtime and
  interpreted paths with [constant values](../../docs/constants/constant-custom-values.mtf).
- [ ] **Irrefutable predicates.** For `Point = (x I32)`, the body
  `if p is |x| { return x }` of `fetch {p Point -> I32: ...}` currently
  reports `MOTH-RULE-0055`. A full match with `case |x|: return x` succeeds.
  Trace `ast/statements/branching.rs::build_predicate_match`, the synthetic
  break in `loops.rs` and `control_flow_exits.rs`. Carry the resolved
  common-only fact through the existing match representation. Never infer it
  from pipe syntax. Exercise field-only and variant-bearing subjects and a
  single subject evaluation. Preserve guarded, tag and option fallthrough,
  real breaks and the required fallback on single-predicate value matches.
  Check [exhaustiveness](../../docs/branching/patterns-and-exhaustiveness.mtf).
- [ ] Recheck the nested option match with both inner arms, later outer arm,
  fallback and malformed closer. Execute `match_relational_int`,
  `match_relational_guard` and `custom_type_pattern_hosts` on HTML. Keep
  reachable unsupported Wasm shapes behind the target gate. The existing JS
  dispatcher fallback alone is no evidence of a wrong result.

## 5. Restore diagnostic order and current syntax

```moth
take #{value I32 -> I32: return value}
Box = (n I32 = take(wrong = bad([])))
broken #I32 = 1 // 0
bad #{items [broken I32] -> I32: return 1}
```

- [ ] The nested capacity currently masks the invalid label. Require
  `MOTH-RULE-0054` at `wrong` before the division. Correcting only the label
  must expose the division. Correcting both must pass. Compare a direct
  constant operand, a nested capacity cycle and a parameter default.
  Inspect `require_default_contracts_and_types` in
  `ast/module_ast/environment/const_declaration_schedule.rs`.
  Request nested contracts only after argument admission while retaining
  full validation of every authored default. Avoid a second argument parser.
- [ ] Replay the [mixed multi-bind witness](../../bug-reports.md#mixed-multi-bind-slots-complete-an-inferred-slot-before-an-earlier-explicit-slot)
  with locally inferred `value = 1`. Require the first explicit producer's
  failure before the later inferred one. Repair each independently. Check
  `resolve_multi_bind_slot` and `finish_multi_routes` in
  `ast/statements/numeric_body_completion.rs`. Preserve both progress records
  across waits, one evaluation per producer and all reads before write-back.
  Test reversed slot kinds and a successful pair before removing the entry.
- [ ] Contrast inline and extended operand sites in non-default module
  constants with reversed declaration order. Keep the existing large-span
  default regression. Establish a failing comparison before changing Stage 3.
  If confirmed, carry authored order from the existing occurrence owner.
  Otherwise record the exact limit of the evidence in the existing queue entry.
- [ ] Reproduce `Point = (x I32, (y I32))` and an unexpected body pipe.
  Remove retired field delimiter advice in `compiler_messages/render/syntax.rs`.
  Check the reason producer in `declaration_syntax/signature_members.rs`
  and the applicable trait and callable forms. A missing optional present arm
  must not suggest `case /name/:` in terse mode. Keep the pipe-delimited
  record format intact. Put pipe examples in full guidance when needed.
  Test full, terse and structured output for code, site and usable advice.

## 6. Remove duplication in the owning slices

- [ ] In `src/compiler_frontend/module_dependencies.rs`, replace the repeated
  header scans for scheduling with one decision. Test no trigger, const
  functions, field defaults, Custom Type prerequisites and capacity aliases.
  In `ast/module_ast/environment/type_resolution.rs`, compare both
  `RequireContract` and `ResolveContract` paths. Share identical lookup and
  refresh work. Preserve the runtime directive-operand wait and distinct
  body/default completion.
- [ ] Remove checks after the `has_default` early return in
  `ast/statements/match_exhaustiveness.rs`. Use its existing option facts
  for duplicate detection where the guard semantics match. Keep unknown,
  duplicate, guarded and exhaustive cases separate in tests.
- [ ] In `crates/moth-mon/src/reader.rs`, share the variant/field path and
  byte charges across accepted, duplicate and unknown fields. Preserve exact
  budget failures, path restoration and distinct record and variant errors.
  Exercise nested paths and exact/one-over limits. Compare the two receiver
  walks in `ast/templates/tir/public_const_rebuild.rs` before sharing anything. Local and
  portable identity conversion have different obligations.
- [ ] Search for surviving superseded branches, wrappers, copied registries
  and profile-sensitive semantic decisions. Prefer deletion and data flow
  changes to new abstractions. Record a reason to retain any challenged
  duplication whose ownership differs. Do not claim an unmeasured speedup.

## 7. Qualify the integrated corpus

Use the [test policy](../../developer-docs/style-guide/testing.mtf).
Preserve the strongest existing primary assertion. Use registered cases for
observable behaviour, subsystem tests for private invariants and the existing
multi-module harness for publication, reload and failure recovery. Verify every
filter selects real cases. Do not convert a semantic failure to a parse failure
or weaken an exact output to acceptance.

| Boundary | Existing witnesses and required comparisons |
| --- | --- |
| Declaration readiness | Replay all eight D1 controls and both D2 calls in the [semantic catalogue](../evidence/frontend-preparation-semantic-rules.md). Sibling and post-child reuse pass. Forward, self, escape and collision cases remain errors. The supplied re-entry returns 1. Omission alone cycles. Check selected receiver chain, bridge and alias results against the real capacity cycle. Both early and late fixed `Buffer` operands retain 65535. |
| Structure and publication | Keep `braced_nested_option_match_paths`, `typed_slot_publication`, `template_settlement_publication`, `template_stored_insert_direct_composition` and `template_stored_wrapper_reexport`. Reject ordinary helper escapes, including dormant generics, returns, arguments, operators, sequences and maps. Check imported, re-exported and projected invalid defaults at consumer and donor plus the wrong receiver. Keep flat literals out of TIR. |
| Evaluation and storage | Exercise shared and independent const graphs, explicit copy, mutable alias invalidation, selected calls, catches, named argument order, receiver-once and multi-result identity. Check signed steps, empty input with zero step, Unicode, overshoot, mutation, break and continue. Keep map construction as a distinct unsupported const-body control. Replay [both C5 workloads](../../../benchmarks/const-execution/README.md) at the default 16 MiB. Each prints `660026`. |
| Text, MON and packages | Run lexical, codec, public API and `mon_syntax_parity` suites. Compare empty maps, defaults, contextual variants, quoted retired delimiters, duplicate keys and string identity. Exercise Core HTML/CSS, Builder Web, Markdown versus template files, resources at two depths and a fresh CLI HTML scaffold on both targets. Keep deferred syntax and target refusals explicit. |
| Profiles and rebuilds | Compare clean build, write and live serve in development and release. Change a field default, hidden child, slot capacity, private generic wrapper dependency and exported slot default. Verify direct and re-exported readers and exact JS output. Break a bound, private nominal exposure and inactive import in turn. Preserve last good files and recover after each repair. Live reload does not prove persistent cache reuse. |

- [ ] Reconcile every row against the final manifest and inventory. Compare
  successful output, warnings, failure kinds, sites and target coverage.
  Keep [preparation decisions](../evidence/frontend-preparation-findings.md#task-6-closure)
  intact. The rejected whole-body and collection-item/map-key experiments
  are closed. Avoid reintroducing their probes or any retired syntax path.
- [ ] Repeat matched measurements for `ordered_named_slot_replay`, nested
  construction, template stress, generic scaling and representative ordinary,
  imported, scalar and multi-result const workloads. Compare the same build,
  flags, workers, warmup and samples. Use `just bench-frontend-check` and
  existing timers/counters for attribution. Compare AST row growth, live
  allocations, peak memory where available, borrow convergence, drop cost
  and emitted script bytes. Check repeated JS support per generated function.
  Include collection, bound, pattern, constant-chain, import, repeated-slot
  and malformed controls from the activation baseline. Record the diagnostic
  and absence of output for malformed input.
  Historical samples and replacement C5 inputs are different populations.
  Keep raw data local. Resolve material new regressions. Record a measured
  residual with its owner in the existing queue or production tracker.
  Do not restart deferred borrow optimisations.
- [ ] Check retired forms at their original syntax owners. Include braced
  callables, arm boundaries, region labels, entry fragments, reserved names
  in Moth and quoted data in MON. Regenerate benchmark inputs in scratch and
  compare them with the tracked sources. Compile representative README and
  Getting Started examples. Check generated routes and links under the
  configured site prefix. Keep editor recognition separate from execution.

## 8. Close on the actual merge candidate

- [ ] Reconcile the Stage 4 text in [compiler design](../../compiler-design-overview.md)
  about local const calls, slot defaults and conditional initialisers with the
  delivered behaviour. Check routed language and build references, both
  progress matrices, the orphan forward alias/variant queue heading and
  obsolete links to retired plans in the audit log, production borrow tracker
  and Boracle references. Update only affected status, index and
  stale audit rows. Keep historical reports intact. Fix incidental whitespace
  in touched prose without normalising significant fixture whitespace.
- [ ] Request independent correctness and architecture review of the cumulative
  diff and fixes. Verify the original witnesses again. Resolve every in-scope
  defect. Record outstanding unrelated issues with an owner. Give the next
  roadmap entry an accurate prerequisite state. Delete this plan and its
  roadmap bullet together in the completion change.
- [ ] On the resulting tree use the [validation rules](../../developer-docs/style-guide/validation.mtf).
  Run the full integration inventory and suite, required feature lanes,
  `just boracle`, `moth build docs --release` and `just validate-full`.
  Inspect generated pages, routes and assets. Run socket and Git tests in a
  capable environment. Rerun invalidated gates after fixes. A partial rerun
  or a passing earlier tree cannot certify the final tree. Keep heavy jobs
  serial. On a constrained host set `CARGO_BUILD_JOBS=1`,
  `RUST_TEST_THREADS=1`, `MOTH_TEST_THREADS=1` and `RAYON_NUM_THREADS=1`.
- [ ] Report the tested tree, commands, exact counts, performance comparison,
  failures, exclusions and merge recommendation. Requalify any different
  integration tree before landing on main. Leave merging to the owner.

## Slice review

Review the real diff and adjacent callers after every slice and at retirement.
Check single ownership, stable identities, source failure lanes, no skipped
checks and no duplicate parsing or execution. Remove displaced paths. Confirm
each witness would detect the original error and its passing neighbour still
works. Check support claims, queue cleanup, validation evidence and branch
state. Stop at any unresolved contract conflict and name the decision needed.
