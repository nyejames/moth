# Value slots and typed root destinations

| Status | Current slice | Blockers | Next action |
| --- | --- | --- | --- |
| Queued | None | Qualified syntax and const migration, including provenance and template execution fixes | Reproduce the current grammar and record the case inventory |

Implement [the slot and root design](../../template-value-slots-design.md).
The existing [bracket contract](../../unified-bracket-construction-design.md)
still owns construction, grouping and evaluation wherever the new design
leaves them unchanged. Prove the authoring surface needed by Core HTML
and CSS here. Rework the packages after this milestone.
General per-item computation, new HTML destinations, public SDK reads,
runtime named roots and composition of trait implementations are separate.

Work in order. Start only once the syntax and const qualification gate
has passed. For each slice, add the local and cross-module controls with
the change, run them on both sides of the change and review the diff
before advancing. Keep the status row current. Do not publish syntax
that works only when the wrapper and application share a module.

## 0. Prove the starting point

- [ ] Read [AGENTS.md](../../../AGENTS.md), the routed compiler, build,
  memory and data layout authorities, current support, language references,
  testing and validation rules. Check pending fixes. Mark the roadmap
  bullet active. Keep the revision, feature set and command results locally.
- [ ] Build the CLI and save the manifest inventory from `moth tests --list`
  and `moth tests --audit`. Compare IDs, mode, backend and assertion strength
  at closeout. Extend existing cases where they own the behaviour. Use
  `moth check <project> --terse` and inspect real emitted results as well.
- [ ] Run the five number examples from the design. Compare current explicit
  colon applications with the target forms. Exercise `ordered_named_slot_replay`,
  `typed_slot_publication`, `template_stored_insert_direct_composition`,
  `slot_loop_local` and `slot_loop_publication`. Keep
  `template_settlement_publication`, `slot_loop_ordered_aggregate_fold` and
  `const_function_package_html_css_workload_success` green. Preserve
  zero-trip checking, fallback scope and aggregate order. Confirm current
  refusals before changing expectations. Record the sizes of the slot schema,
  template pieces and folded fragment rows before expanding them.
- [ ] Inventory config with `git ls-files '*@config.moth'` and
  `git grep -n -E '(project|html)[[:space:]]+#=|@config[.]moth'`.
  Include generated Rust source strings, aliases of helper records,
  programmatic builders, invalid examples and projects with no config.
  Save docs routes, asset URLs, output roots and representative diagnostics.
  Preserve behaviour when migrating the thousands of case configs.

## 1. Route whole arguments

Compiler paths start at `src/compiler_frontend/`. Paths under
`template_head_parser/`, `template_control_flow/` and `tir/` are relative
to `ast/templates/`. Explicit `src/` paths start at the repository root.

- [ ] Follow retained bracket roles from header and declaration preparation
  into `ast/templates/template_head_parser/{head_parser,head_expressions,core_directives}.rs`.
  Use existing head-role evidence for open receivers and stored inserts.
  Preserve the ordinary collection and map fast paths. Do not retry token
  parsing, add a lookahead scanner or classify an unknown symbol as a wrapper.
- [ ] Add the one-expression `in` form and argument-bearing wrapper applications
  without a body. Keep the zero-argument colon, ordinary head storage,
  inner spread, mixed heads with a colon and formatter placement. Review
  every caller that currently requires a body before dispatch. Preserve
  comments and newline handling at the retained delimiter boundary.
  Classify a direct insert before treating a comma head as an ordinary
  collection. Keep a colon body distinct from the one-operand form.
- [ ] Publish the whole-operand role in `folded_template.rs` with the local
  representation. Follow projections in `folded_value.rs` and rebuild in
  `tir/public_const_rebuild.rs`. Check inline operands with the receiver
  and stored operands at definition. Compare imported and local helpers
  with defaulted integers and insufficient evidence for `none` and `[]`.
  Keep old text-body reinterpretation outside this change.
- [ ] Reuse `tir/slot_composition/{head_receiver,contributions}.rs` under
  `ast/templates/`. Route whole arguments before element versus splice
  selection. Preserve positional order, direct-child grouping, ordered
  fallback to the default key and immediate-parent routing. Do not turn
  an inserted string into a collection of strings or flatten nested rows.
- [ ] Assert all five integer results element by element. Include a leading
  prefix, mixed head/body, stored insert in a head, explicit empty fill,
  text argument versus character head and a wrapper reached through an alias.
  Reject multiple receivers, missing key or operand, extra head-only operands,
  direct argument spread and a bare unapplied wrapper. Check the exact
  offending token and repair text. Remove blanket colon suggestions for
  newly legal cases.

## 2. Declare and check one value

- [ ] Extend `parse_slot_key` and the direct declaration reader in
  `template_head_parser/core_directives.rs`. Reserve `from,` for an
  omitted key followed by a mandatory type. Test `[from, U32]`,
  `[from, [I32]]`, `[from 1 String]`, `[from name]`, qualified aliases
  and uncased names. Reject a missing type or second head item. Preserve
  bare defaults, loop sources, reserved words and formatter restrictions.
- [ ] Extend the existing `from` reader and `tir/slot_layout.rs`. Give each
  key one receiving mode and canonical type. Reuse type parsing and default
  checking. Keep output type distinct from parameter type. Collect type
  evidence across the definition before deciding guard-only or inferred
  Boolean contracts. Prevent order-dependent inference. Test equal aliases,
  positional and default keys, conflicting reads, duplicate defaults and
  disagreement with a collecting loop.
- [ ] In `route_tir_fill_nodes_against_schema` preserve each insert boundary
  until its receiver is known. Check duplicate and missing supplies before
  expansion. A duplicate points at the second supply with the first and
  declaration as related sites where useful. Keep a stored insert's authored
  origin and use site. A missing input points at the application. Diagnose
  a second child at that child, even when both children have equal values.
- [ ] Feed whole expressions their exact receiving type before literal
  materialisation, including wide integers, options, empty lists and
  constructors. Use existing body construction for a single ordered value.
  Apply normal capacity and element checks. Reject text at a numeric
  receiver, singleton-list coercion and indeterminate scalar multiplicity.
  No dynamic counting, implicit first/last selection or trial conversion.
- [ ] Carry mode, canonical type, default and declaration sites through
  the same published pattern as slice 1. Rebase identities on import.
  Share the value once across reads in const execution and runtime handoff.
  Check effects in authored order even when reads appear in reverse.
  Exercise donor changes to mode and default without editing the consumer.
- [ ] Prove the `single_number` controls, two text pieces versus two inserts,
  one empty list versus missing, a nested row versus a splice, a fixed
  bound, effectful equal arguments and defaults hidden by explicit absence.
  Cover loose positions, a typed default, interleaved named values, repeated
  reads and conditional or loop-controlled fills. Run the same source through
  local and imported wrappers before publishing the feature.

## 3. Optional output, predicates and publication

- [ ] Reuse ordinary template condition and option pattern checking through
  `template_head_parser/control_flow_suffix.rs` and `template_control_flow/`.
  Keep `if from` structural. A predicate reads the actual argument. Resolve
  `is true`, `is false`, `is none` and a present-value capture. Require an
  established optional type for absence and capture. Preserve lexical scope,
  no shadowing and a shared payload. Reject escaping or mutable captures.
- [ ] In the existing body contribution owner choose an exact optional
  element before optional output suppression. Keep zero output distinct
  from an emitted empty value in wrapper activation, capacity proofs and
  fallback selection. Test ordinary interpolation as well as slot reads.
  Compare absent, explicit none, empty text, false, true and an omitted
  present default. Compare a whole optional argument with a present
  body containing absent interpolation. Preserve `none` as a member of
  an optional-element list. Check unconstrained inference separately.
- [ ] Follow `tir/slot_composition/schema.rs`, `tir/preparation.rs`, folding,
  `tir/slot_plan.rs`, `ast/templates/runtime_handoff.rs` and
  `hir/hir_expression/templates/render_append.rs`. Capture once in caller
  order. Replay reads from the same source. A presence-only argument is
  validated and skipped. Test an effect counter, untaken failing branch,
  repeated predicate and read, guard-only call and a capture in a nested
  wrapper. Exercise ordinary borrow validation and required const execution
  separately. Preserve conservative input and project provenance.
- [ ] Extend the shared pattern with predicates, scoped captures and
  resource origins. Update traversal, fingerprints, rebasing and invalidation
  together. No donor-local IDs or executable AST copies. Compare local,
  projected, re-exported and renamed uses. Change only a donor predicate
  or resource and verify consumer refresh.
- [ ] Prove an image with a single URL and multiple style contributions,
  a Boolean button and optional link title through a package facade.
  Inspect actual HTML for spaces, quotes, omitted attributes, empty titles
  and resource placement. Cover JS runtime and both static HTML lanes.
  Preserve accurate HTML-Wasm refusal for unsupported runtime shapes.
  Share the checked predicate and capture representation with later slot
  loops without enabling richer per-item computation here.

## 4. Register typed destinations

- [ ] Replace the name set in `builder_root_slots.rs` with one immutable
  mapping. Use role-specific inventories on the existing capability surface.
  Reuse resolved receiver checking. Keep builder defaults, field domains and
  output policy out of the template parser. Validate invalid and duplicate
  registrations before compilation. Do not add source callbacks.
- [ ] Use a retained direct entry insert to demand a package-defined receiver
  only when needed. Resolve the registered export through the normal provider
  graph. Do not bind an implicit source name. Test a fixture with an exported
  record, its alias, a same-shaped impostor, a missing or private export,
  one scalar, one sequence, a dormant entry and an entryless facade.
- [ ] In `ast/module_ast/emission/emitter.rs` route the retained key at
  `parse_const_template`. Give `check_entry_bracket` in
  `ast/statements/collections.rs` the resolved receiver before constructing
  the template. By `fold_const_template` the compiler has already composed
  the body. Keep ordinary entry text unchanged. Test a wide
  literal, an empty typed sequence and an invalid item at its own span.
- [ ] Follow `FoldedConstTemplateResult` through
  `ast/templates/top_level_templates.rs`, `AstConstTopLevelFragment` and
  `collect_const_top_level_fragments` to publication. Retain the
  structural text fast path. Reuse owned `PublicFoldedValue` graphs for
  other results. Preserve insert order, runtime insertion index, per-element
  sites and allocation sharing. No static payload enters runtime HIR.
- [ ] In `src/build_system/resource_unions.rs` share the structural visit
  from `append_public_folded_value` with `append_const_fragment_resources`.
  Cover active variants, options and repeated references. Deduplicate the
  resource union without deleting output occurrences. Check selected entry
  requirements at selection. Reject authored type errors before activation.
  Exercise `html_builder_root_slot_` cases and stylesheet deduplication.
  Keep production route interpretation and public SDK views out of this slice.

## 5. Replace config records in one cutover

- [ ] Project the existing `src/builder_surface/{definition,config_schema}.rs`
  settings and active `src/builder/config_section.rs` fields into the closed
  config destination set. Validate collisions including automatic output
  roots. Keep section ownership internal where needed by existing consumers.
  Preserve required fields and domain checks. No second field catalogue.
- [ ] In `single_source_compilation/config.rs` extend
  `validate_authored_config_surface` to admit direct named const inserts
  alongside helpers, inputs and exact dependencies. Preserve the separate
  `reject_authored_config_start_body` check for executable statements.
  Supply the bootstrap receiver before folding. Replace record projection
  in `project_authored_config_declarations` and its key-site collector.
  Replace declaration rows in `CompiledConfigSource`
  with ordered supplied fields and their type, key and value sites,
  dependencies and provenance. Return exact package declarations and input
  resolution records separately. Retain the live span owner until the final
  build validation. Do not reuse entry discovery, load provider code, lower
  HIR or create fake anonymous records to satisfy the old adapter.
- [ ] Update `src/build_system/project_config/validation.rs` and
  `src/build_system/create_project_modules/config_boundary.rs`.
  Apply defaults once.
  Keep field-level dependencies through templates, optional omission, const
  calls and helpers. Reject fixed-field input dependencies even when equal
  to a literal. Verify `project_name` publishes `@project.name`. Compare
  fingerprints and invalidation for omitted, explicit and overridden values.
  Preserve independent dependency configurations, canonical package identity,
  library exclusions, output containment and failed-build diagnostics.
- [ ] Migrate shipped projects, docs, CLI scaffolds, SDK fixture, benchmarks,
  all test inputs and generated strings together. Convert `project` and active
  builder fields using the design table. Where a later setting reads
  `project.version` or another removed section field, bind its source once
  in a helper and use that helper in both inserts. Preserve `$config`
  names, input precedence and fixed-field dependency checks through aliases,
  projections and aggregate helpers. Keep existing `@project` consumers.
  Preserve intentional invalid cases and their actual reason. Remove record-name extraction, stale tests,
  forwarding APIs and old advice. Search for unresolved record forms and
  account for each survivor. Do not change the syntax qualification cases
  until their prerequisite fixes have landed.
- [ ] Extend `create_project_modules_config_tests`, config service and
  validation tests. Cover absence, dependent defaults, explicit `none` for
  each diagnostic limit, an empty library list, exact installed builds,
  input overrides and CLI spelling, helper-name collisions, unknown keys,
  duplicate sites, old record diagnostics, symlink handling, malformed
  dependencies, files, unnamed fragments, inactive builder keys and runtime
  refusals. Compare check, build, dev rebuild, direct SDK and scaffold results.
  Exercise typed infrastructure failure separately from invalid source.
  Rebuild after a failing override. Verify no stale errors or stale
  settings survive and the last good output remains intact on failure.

## 6. Documentation and integration

- [ ] Update the focused template, directive, option, collection, constant,
  project structure and builder references at their owning cutovers.
  Reconcile the bracket and surface designs, build bootstrap, compiler
  handoffs, syntax highlighting, formatter, cheatsheet, Core examples and
  diagnostics. Replace stale colon and record requirements. Keep general
  slot-loop limits explicit. Link shared decisions instead of copying them.
- [ ] Run focused tests per slice, `just validate` at integration boundaries
  and the applicable feature and final gates from the
  [validation guide](../../developer-docs/style-guide/validation.mtf).
  Compare the case inventory and actual docs output with the baseline.
  Check that no output, access validation or failure coverage disappeared.
  Record supported targets in both progress matrices. Update the index for
  moved owners and mark affected audit coverage stale.

## Final Slice review

- [ ] Review the full diff and adjacent producers and consumers. Trace a
  stored value, a conditional attribute, an ordered collection, a typed
  entry and a fixed config setting end to end. Verify diagnostics and
  provenance after source release. Check no duplicated parsing, copied
  pattern trees, record compatibility path or new per-element registry
  remains. Compare storage changes against the baseline.
- [ ] Record the exact validation evidence and unresolved target restrictions.
  Hand the proven wrapper cases to Core HTML and CSS. Retire this plan and
  its roadmap entry together once the permanent references own the design.
